#!/usr/bin/env bash
# lituus-print against a real cupsd: CUPS in an Arch container with virtual driverless printers
# (ippeveprinter), its socket shared with the host. Run with --userns=keep-id, so cupsd sees the
# host's uid on the socket, as PeerCred needs: the host's user is an admin while it's in wheel.
#
#   scripts/cups-test.sh            crates/print/tests/cups.rs, as an admin, as a plain user, as a
#                                   plain user through the real cups-pk-helper, and with no printers
#   scripts/cups-test.sh up DIR     start it and leave it running; then CUPS_SERVER=DIR/cups.sock
#                                   (and DBUS_SYSTEM_BUS_ADDRESS=unix:path=DIR/system_bus_socket);
#                                   PUBLISH=1 also puts the virtual printer on 127.0.0.1:8631
#   scripts/cups-test.sh down DIR   stop it
#   scripts/cups-test.sh ci         the same tests in CI's Arch container, as root, as a plain user
#                                   and through cups-pk-helper
#
# The image (localhost/lituus-cups-test:2) is made on first use; `podman rmi
# localhost/lituus-cups-test:2` removes it.
set -euo pipefail
cd "$(dirname "$0")/.."
# :2 has cups-pk-helper and polkit.
image=localhost/lituus-cups-test:2
me=$(id -un)
# The container the commands run in; none in CI, which is the container.
c=""

inside() { # script [env assignments...]
  local script=$1
  shift
  if [ -n "$c" ]; then
    local envs=()
    for e in "$@"; do envs+=(-e "$e"); done
    podman exec "${envs[@]}" "$c" sh -euc "$script"
  else
    env "$@" sh -euc "$script"
  fi
}

build_image() {
  podman image exists "$image" && return
  podman rm -f lituus-cups-build >/dev/null 2>&1 || true
  podman run --name lituus-cups-build docker.io/library/archlinux:latest \
    pacman -Syu --noconfirm --needed cups cups-filters cups-pdf dbus cups-pk-helper polkit >/dev/null
  podman commit -q lituus-cups-build "$image" >/dev/null
  podman rm lituus-cups-build >/dev/null
}

# cupsd listening on /lituus/cups.sock too, a system bus at /lituus/system_bus_socket, and a
# virtual printer on port 8631.
start_cups() {
  inside '
    grep -q "^Listen /lituus/cups.sock" /etc/cups/cupsd.conf || echo "Listen /lituus/cups.sock" >> /etc/cups/cupsd.conf
    mkdir -p /run/dbus
    # The Arch image has the launch helper of the bus as root:root 4710 instead of root:dbus 4110
    # (pacman -Qkk dbus says so), and pacman -S --needed leaves it so. The bus runs as dbus and
    # then can not start cups-pk-helper ("Permission denied"). Set what the package says.
    chown root:dbus /usr/lib/dbus-daemon-launch-helper
    chmod 4110 /usr/lib/dbus-daemon-launch-helper
    sed -i "s|<listen>.*</listen>|<listen>unix:path=/lituus/system_bus_socket</listen>|" /usr/share/dbus-1/system.conf
    dbus-daemon --system --fork
    ln -sf /lituus/system_bus_socket /run/dbus/system_bus_socket
    cupsd
    mkdir -p /tmp/ippeve
    (setsid ippeveprinter -2 -k -d /tmp/ippeve -p 8631 -n localhost -r off -M Lituus -m "Virtual Duplex" \
      -f application/pdf,image/pwg-raster,image/urf,image/jpeg -s 20,10 "Virtual Duplex" >/tmp/ippeve.log 2>&1 &)
    for _ in $(seq 100); do
      [ -S /lituus/cups.sock ] && (exec 3<>/dev/tcp/127.0.0.1/8631) 2>/dev/null && exit 0
      sleep 0.1
    done
    echo "cupsd or ippeveprinter did not start" >&2
    exit 1
  '
}

# The other way to change printers, for real: cups-pk-helper (started by the bus on its first
# call) asks polkitd, which says yes to the user "plain" as it would after their password; there
# is no agent here to ask for one. The same tests then go through it (LITUUS_CUPS_WAY=helper), so
# both ways are held to what cupsd ends up with, not to which calls were made.
start_helper() {
  inside '
    id plain >/dev/null 2>&1 || useradd -m plain
    mkdir -p /etc/polkit-1/rules.d
    cat > /etc/polkit-1/rules.d/00-lituus-test.rules <<RULE
polkit.addRule(function(action, subject) {
    if (action.id.indexOf("org.opensuse.cupspkhelper.mechanism.") == 0 && subject.user == "plain") {
        return polkit.Result.YES;
    }
});
RULE
    has_polkit() {
      dbus-send --system --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus \
        org.freedesktop.DBus.NameHasOwner string:org.freedesktop.PolicyKit1 2>/dev/null | grep -q "boolean true"
    }
    has_polkit || (setsid /usr/lib/polkit-1/polkitd --no-debug >/dev/null 2>&1 &)
    for _ in $(seq 100); do
      has_polkit && exit 0
      sleep 0.1
    done
    echo "polkitd did not start" >&2
    exit 1
  '
}

# The printers the tests expect: Virtual (driverless, the default), Held (jobs wait), PDF (cups-pdf),
# Spare (to remove), Toner (paused with a reason and refusing jobs, to resume), Failing (a job that
# can't be sent: nothing listens on port 9, so CUPS stops the printer after a second), and two whose
# PPDs name the defaults as vendors do: Canon (Ghostscript's BJC-600: OutputMode, ColorModel
# DeviceGray) and Vendor (pxlmono's PPD with its Duplex named JCLDuplex, and its duplexer installed).
reset_printers() {
  inside '
    for p in $(lpstat -e 2>/dev/null); do lpadmin -x "$p"; done
    lpadmin -p Virtual -E -v ipp://localhost:8631/ipp/print -m everywhere -D "Virtual Duplex" -L "Lab"
    lpadmin -p Held -E -v ipp://localhost:8631/ipp/print -m everywhere -D "Held printer"
    cupsdisable Held
    lpadmin -p PDF -E -v cups-pdf:/ -m CUPS-PDF_opt.ppd -D "Print to PDF" 2>/dev/null
    lpadmin -p Spare -E -v ipp://localhost:8631/ipp/print -m everywhere
    lpadmin -p Toner -E -v ipp://localhost:8631/ipp/print -m everywhere
    # In this order: cupsreject without a reason sets the message to "Rejecting Jobs".
    cupsreject Toner
    cupsdisable -r "Swapping the toner" Toner
    lpadmin -p Failing -E -v "socket://127.0.0.1:9/?contimeout=1" -o printer-error-policy=stop-printer 2>/dev/null
    lpadmin -p Canon -E -v ipp://localhost:8631/ipp/print -P /usr/share/ghostscript/lib/cbjc600.ppd -D "Canon BJC-600" 2>/dev/null
    sed -E "s/\*(Default)?Duplex/*\1JCLDuplex/g" /usr/share/ppd/cupsfilters/pxlmono.ppd >/tmp/vendor.ppd
    lpadmin -p Vendor -E -v ipp://localhost:8631/ipp/print -P /tmp/vendor.ppd -D "Vendor duplex" -o OptionDuplex=True 2>/dev/null
    lpadmin -d Virtual
    cancel -a -x 2>/dev/null || true
    echo "Invoice" | lp -d Failing -t invoice.txt >/dev/null
  '
}

# No printers at all, as on a system where none was ever added.
no_printers() {
  inside 'for p in $(lpstat -e 2>/dev/null); do lpadmin -x "$p"; done'
}

# Puts the user in wheel (CUPS's SystemGroup on Arch) or takes them out of it.
admin() { # user on|off
  inside '
    awk -F: -v u="$U" -v on="$ON" "BEGIN { OFS = \":\" }
      \$1 == \"wheel\" { n = split(\$4, a, \",\"); s = \"\"
        for (i = 1; i <= n; i++) if (a[i] != u && a[i] != \"\") s = s == \"\" ? a[i] : s \",\" a[i]
        if (on == \"on\") s = s == \"\" ? u : s \",\" u
        \$4 = s }
      { print }" /etc/group > /tmp/group
    cat /tmp/group > /etc/group
  ' U="$1" ON="$2"
}

up() {
  local dir=$1
  c="lituus-cups-$(basename "$dir")"
  build_image
  mkdir -p "$dir"
  chmod 755 "$dir"
  # PUBLISH=1: the virtual printer also on the host's 127.0.0.1:8631, for adding it by its address.
  local publish=()
  [ "${PUBLISH:-0}" = 1 ] && publish=(-p 127.0.0.1:8631:8631)
  podman run -d --rm --name "$c" --memory 1500m --userns=keep-id --user 0 "${publish[@]}" -v "$dir:/lituus" "$image" sleep infinity >/dev/null
  start_cups
  admin "$me" on
  reset_printers
  echo "cupsd is up: CUPS_SERVER=$dir/cups.sock DBUS_SYSTEM_BUS_ADDRESS=unix:path=$dir/system_bus_socket"
}

down() {
  local dir=$1
  podman rm -f "lituus-cups-$(basename "$dir")" >/dev/null 2>&1 || true
  # The sockets belong to the container's root: removed as that user.
  podman unshare rm -rf "$dir"
}

case "${1:-test}" in
  up) up "$2" ;;
  down) down "$2" ;;
  test)
    shift || true
    dir=$(mktemp -d /tmp/lituus-cups.XXXXXX)
    trap 'down "$dir"' EXIT
    up "$dir"
    export LITUUS_CUPS_SOCKET="$dir/cups.sock"
    LITUUS_CUPS_ADMIN=1 cargo test -p lituus-print --test cups "$@" -- --test-threads 1
    reset_printers
    admin "$me" off
    LITUUS_CUPS_ADMIN=0 cargo test -p lituus-print --test cups "$@" -- --test-threads 1
    # Through cups-pk-helper, as the container's plain user: the helper asks polkit about its
    # caller's process, which must be one the container can see, so the tests run in it. (Arch's
    # glibc is at least the host's, so the host's build runs there.)
    reset_printers
    start_helper
    bin=$(cargo test -p lituus-print --test cups --no-run --message-format=json |
      sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -1)
    install -m 755 "$bin" "$dir/cups-tests"
    podman exec "$c" runuser -u plain -- env LITUUS_CUPS_SOCKET=/lituus/cups.sock LITUUS_CUPS_ADMIN=0 \
      LITUUS_CUPS_WAY=helper /lituus/cups-tests "$@" --test-threads 1
    no_printers
    LITUUS_CUPS_EMPTY=1 cargo test -p lituus-print --test cups "$@" no_printers
    ;;
  ci)
    # As root in CI's container: root is one of CUPS's admins; "plain" isn't.
    mkdir -p /lituus
    start_cups
    reset_printers
    export LITUUS_CUPS_SOCKET=/lituus/cups.sock
    LITUUS_CUPS_ADMIN=1 cargo test --locked -p lituus-print --test cups -- --test-threads 1
    reset_printers
    id plain >/dev/null 2>&1 || useradd -m plain
    bin=$(cargo test --locked -p lituus-print --test cups --no-run --message-format=json |
      sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -1)
    install -m 755 "$bin" /tmp/cups-tests
    runuser -u plain -- env LITUUS_CUPS_SOCKET=/lituus/cups.sock LITUUS_CUPS_ADMIN=0 /tmp/cups-tests --test-threads 1
    # The plain user again, through cups-pk-helper: changes must now work, and leave cupsd as
    # the socket's way leaves it.
    reset_printers
    start_helper
    runuser -u plain -- env LITUUS_CUPS_SOCKET=/lituus/cups.sock LITUUS_CUPS_ADMIN=0 LITUUS_CUPS_WAY=helper \
      /tmp/cups-tests --test-threads 1
    no_printers
    LITUUS_CUPS_EMPTY=1 /tmp/cups-tests no_printers
    ;;
  *) echo "usage: $0 [test [cargo args] | up DIR | down DIR | ci]" >&2; exit 2 ;;
esac
