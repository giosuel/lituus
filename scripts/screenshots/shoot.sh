#!/usr/bin/env bash
# The screenshots of the README, the website and the store listing: Lituus at 1440 × 900, drawn at
# twice the size (2880 × 1800 pixels), under Xvfb, against services made up for it:
# - NetworkManager, BlueZ, hostnamed, timedated, localed, UPower, power-profiles-daemon and logind,
#   mocked by scripts/mock-nm.sh;
# - a stand-in Hyprland (fake-hyprland.py) with a laptop's screen, a monitor, keyboards and mice;
# - a private PipeWire with speakers, the monitor's sound and two apps playing;
# - a laptop's system files (os-release, DMI, CPU, memory, drives) laid over the real ones with
#   bwrap, for the System page; and pictures and apps made in assets.py and apps/;
# - with CUPS=1, scripts/cups-test.sh's cupsd (podman) with three printers.
#
#   scripts/screenshots/shoot.sh BIN OUTDIR [NAME...]   # every screenshot without names
#
# NAME is one of the names in `shots` below. Needs Xvfb, openbox, xdotool, ImageMagick (import),
# bwrap, rsvg-convert, dbus-daemon, python-dbusmock ($LITUUS_PYTHON names a python with it), and
# PipeWire with WirePlumber and pipewire-pulse. DISPLAY_NUMBER sets the X display (140).
#
# HOLD=1 keeps it all running after the screenshots (none without names), for a person or an agent
# to drive with xdotool: OUTDIR/env has what to source for that (DISPLAY, the window, the buses).
# Touching OUTDIR/restart starts Lituus again (the file goes once it's back); OUTDIR/stop ends it.
# SIZE (2880x1800) and SCALE (2) set the window's size in pixels and Slint's scale factor.
set -euo pipefail
here=$(dirname "$(readlink -f "$0")")
repo=$(dirname "$(dirname "$here")")
bin=$(readlink -f "${1:?the lituus binary}")
mkdir -p "${2:?a folder for the screenshots}"
out=$(readlink -f "$2")
shift 2
D=:${DISPLAY_NUMBER:-140}
size=${SIZE:-2880x1800}
python=${LITUUS_PYTHON:-python3}
[ -e "/tmp/.X11-unix/X${D#:}" ] && { echo "display $D is taken: set DISPLAY_NUMBER" >&2; exit 1; }

# Short: socket paths must fit in 108 bytes.
R=$(mktemp -d /tmp/lss.XXXXXX)
pids=()
cups=""
# A process and everything under it, deepest first.
tree() { local c; for c in $(ps -o pid= --ppid "$1" 2>/dev/null); do tree "$c"; done; echo "$1"; }
# Ends a process and everything under it, and waits until they're gone (5 s at most, then
# SIGKILL): Lituus has to quit while its display is still there, since an X11 client whose
# display goes away can hang in exit() and outlive the script.
killtree() {
  local all
  all=$(tree "$1" | paste -sd,)
  kill ${all//,/ } 2>/dev/null || true
  for _ in $(seq 50); do
    ps -o stat= -p "$all" 2>/dev/null | grep -qv '^Z' || return 0
    sleep 0.1
  done
  kill -9 ${all//,/ } 2>/dev/null || true
}
cleanup() {
  # The newest first: Lituus, then what it uses, Xvfb last.
  local i
  for ((i = ${#pids[@]} - 1; i >= 0; i--)); do killtree "${pids[i]}"; done
  [ -n "$cups" ] && "$repo/scripts/cups-test.sh" down "$cups" >/dev/null 2>&1
  rm -rf "${R:?}"
}
trap cleanup EXIT
start() { "$@" >>"$R/log" 2>&1 & pids+=($!); }

# --- The home folder ---------------------------------------------------------------------------
home=$R/home
mkdir -p "$home/.config/hypr" "$home/.config/lituus" "$home/.local/share/applications" "$home/Pictures/Wallpapers" "$home/Downloads"
{
  cat "$repo/crates/hypr/tests/fixtures/default.lua"
  echo
  # Without its start at login: Lituus's own file starts it (Settings › General).
  sed '/^hl.on("hyprland.start"/,/^end)/d' "$repo/extras/hyprland.lua"
  echo
  echo 'require("lituus")'
} >"$home/.config/hypr/hyprland.lua"
printf '%s\n' '-- Written by Lituus (General). Change it in Lituus: start at login.' \
  'hl.on("hyprland.start", function() hl.exec_cmd("lituus --background") end)' >"$home/.config/hypr/lituus.lua"
cat >"$home/.config/hypr/hypridle.conf" <<'EOF'
# Written by Lituus (Power). Lituus rewrites this file; your own copy is hypridle.conf.bak.

general {
    lock_cmd = pidof hyprlock || hyprlock
    before_sleep_cmd = loginctl lock-session
    after_sleep_cmd = hyprctl dispatch dpms on
}

listener {
    timeout = 120
    on-timeout = brightnessctl -s set 10
    on-resume = brightnessctl -r
}

listener {
    timeout = 300
    on-timeout = loginctl lock-session
}

listener {
    timeout = 360
    on-timeout = hyprctl dispatch dpms off
    on-resume = hyprctl dispatch dpms on
}

listener {
    timeout = 1800
    on-timeout = systemctl suspend
}
EOF
"$python" -I "$here/assets.py" wallpapers "$R/wallpapers"
(cd "$R/wallpapers" && find . -name '*.svg' | while read -r f; do
  mkdir -p "$home/Pictures/Wallpapers/$(dirname "$f")"
  rsvg-convert "$f" -o "$home/Pictures/Wallpapers/${f%.svg}.png"
done)
# Apps: the made-up ones, a copy of btop's that starts it in the terminal (Changed) and htop
# hidden (Hidden by you); which apps open what.
# bwrap puts them in /usr/share (below), so the pages show the usual places.
share=$R/share
mkdir -p "$share/applications" "$share/icons"
cp "$here"/apps/*.desktop "$share/applications/"
cp -r /usr/share/icons/hicolor/scalable/apps "$share/icons/"
"$python" -I "$here/assets.py" icons "$share/icons/apps"
sed 's/^Exec=btop$/Exec=terminal -e btop/; s/^Terminal=true$/Terminal=false/' "$here/apps/btop.desktop" >"$home/.local/share/applications/btop.desktop"
{ cat "$here/apps/htop.desktop"; echo "NoDisplay=true"; } >"$home/.local/share/applications/htop.desktop"
cat >"$home/.config/mimeapps.list" <<'EOF'
[Default Applications]
x-scheme-handler/http=browser.desktop
x-scheme-handler/https=browser.desktop
text/html=browser.desktop
text/plain=text-editor.desktop
text/markdown=text-editor.desktop
text/x-python=gvim.desktop
image/png=image-viewer.desktop
image/jpeg=image-viewer.desktop
application/pdf=org.gnome.Papers.desktop
video/mp4=videos.desktop
audio/mpeg=music.desktop
audio/flac=music.desktop
inode/directory=org.gnome.Nautilus.desktop
EOF
echo "terminal.desktop" >"$home/.config/xdg-terminals.list"
# A picture on each monitor, and Night light on.
cat >"$home/.config/hypr/hyprpaper.conf" <<EOF
# Lituus writes the wallpaper blocks in this file; the rest of it is yours.
wallpaper {
    monitor = eDP-1
    path = $home/Pictures/Wallpapers/dunes.png
    fit_mode = cover
}
wallpaper {
    monitor = DP-1
    path = $home/Pictures/Wallpapers/Nature/alps.png
    fit_mode = cover
}
EOF
cat >"$home/.config/lituus/config.toml" <<'EOF'
[night_light]
enabled = true
EOF
cat >"$home/.config/user-dirs.dirs" <<'EOF'
XDG_DOWNLOAD_DIR="$HOME/Downloads"
XDG_PICTURES_DIR="$HOME/Pictures"
EOF

# --- Programs the pages look for ---------------------------------------------------------------
# Daemons keep running under their own name (the pages look for them by name); the rest do
# nothing. Every Exec of the apps is here, or Apps would say it's missing.
fake=$R/bin
mkdir -p "$fake"
# Lituus on PATH as packages put it, so the lines it writes say `lituus`.
ln -s "$bin" "$fake/lituus"
for p in hyprsunset hypridle; do printf '#!/bin/sh\nwhile :; do sleep 3600; done\n' >"$fake/$p"; done
# Date & language looks for a polkit agent by its command line.
printf '#!/bin/bash\nexec -a hyprpolkitagent sleep infinity\n' >"$fake/hyprpolkitagent"
for p in hyprlock brightnessctl orca xdg-terminal-exec browser terminal nautilus text-editor gvim image-viewer \
  papers videos music blender calculator camera weather maps btop htop; do
  printf '#!/bin/sh\nexit 0\n' >"$fake/$p"
done
printf '#!/bin/sh\necho "hyprpaper v0.8.5"\n' >"$fake/hyprpaper"
printf '#!/bin/sh\necho "bluetoothctl: 5.79"\n' >"$fake/bluetoothctl"
# hyprpaper's pictures, as `hyprctl hyprpaper listactive` gives them.
cat >"$fake/hyprctl" <<EOF
#!/bin/sh
[ "\$1 \$2" = "hyprpaper listactive" ] || exit 0
echo "eDP-1: $home/Pictures/Wallpapers/dunes.png"
echo "DP-1: $home/Pictures/Wallpapers/Nature/alps.png"
EOF
# System: the laptop's drive, as `df -B1 --output=source,fstype,size,used,target` prints it.
cat >"$fake/df" <<'EOF'
#!/bin/sh
printf 'Filesystem Type 1B-blocks Used Mounted on\n'
printf '/dev/nvme0n1p2 btrfs 1022903713792 412316860416 /\n'
printf '/dev/nvme0n1p2 btrfs 1022903713792 412316860416 /home\n'
printf '/dev/nvme0n1p1 vfat 1071624192 196083712 /boot\n'
EOF
# System's updates: an Arch laptop with 14 to install.
printf '#!/bin/sh\necho "Pacman v7.0.0"\n' >"$fake/pacman"
cat >"$fake/checkupdates" <<'EOF'
#!/bin/sh
for p in firefox 133.0-1 linux 6.12.4.arch1-1 linux-firmware 20241210-1 mesa 1:24.3.1-1 pipewire 1:1.2.7-1 \
  wireplumber 0.5.7-1 hyprland 0.57.1-1 hyprlock 0.6.1-1 kitty 0.38.0-1 openssl 3.4.0-1 python 3.13.1-1 \
  systemd 257-1 vulkan-radeon 1:24.3.1-1 xdg-desktop-portal 1.18.4-1; do
  [ -z "${name:-}" ] && { name=$p; continue; }
  echo "$name 1.0-1 -> $p"; name=
done
EOF
chmod +x "$fake"/*
# The system's own programs, but no other distribution's package managers.
sysbin=$R/sysbin
mkdir -p "$sysbin"
for f in /usr/local/bin/* /usr/bin/*; do
  case ${f##*/} in
    apt | apt-get | snap | flatpak | dnf | zypper | xbps-install | paru | yay | pacman | checkupdates | bluetoothctl | df) ;;
    *) [ -e "$sysbin/${f##*/}" ] || ln -s "$f" "$sysbin/${f##*/}" ;;
  esac
done

# --- The laptop's system files (bwrap lays them over the real ones for Lituus alone) -----------
sys=$R/sys
mkdir -p "$sys/dmi" "$sys/pci/0000:c4:00.0" "$sys/net/wlp1s0/device" "$sys/net/wlp1s0/wireless" \
  "$sys/block/nvme0n1/device" "$sys/power/BAT0" "$sys/backlight/amdgpu_bl1" "$sys/sbin"
# A laptop's screen can dim (Power).
echo 255 >"$sys/backlight/amdgpu_bl1/max_brightness"; echo 180 >"$sys/backlight/amdgpu_bl1/brightness"
cat >"$sys/os-release" <<'EOF'
NAME="Arch Linux"
PRETTY_NAME="Arch Linux"
ID=arch
BUILD_ID=rolling
ANSI_COLOR="38;2;23;147;209"
HOME_URL="https://archlinux.org/"
LOGO=archlinux-logo
EOF
while read -r f v; do echo "$v" >"$sys/dmi/$f"; done <<'EOF'
sys_vendor LENOVO
product_name 21KCCTO1WW
product_version ThinkPad T14s Gen 5
board_vendor LENOVO
board_name 21KCCTO1WW
chassis_type 10
bios_vendor LENOVO
bios_version R2LET32W (1.13 )
bios_date 09/12/2025
EOF
{
  for i in $(seq 0 15); do
    printf 'processor\t: %s\nvendor_id\t: AuthenticAMD\nmodel name\t: AMD Ryzen 7 PRO 8840U w/ Radeon 780M Graphics\ncpu cores\t: 8\n\n' "$i"
  done
} >"$sys/cpuinfo"
grep -v '^MemTotal' /proc/meminfo >"$sys/meminfo.rest"
{ echo "MemTotal:       31458304 kB"; cat "$sys/meminfo.rest"; } >"$sys/meminfo"
cat >"$sys/udev-dmi" <<'EOF'
E:MEMORY_ARRAY_NUM_DEVICES=2
E:MEMORY_DEVICE_0_SIZE=17179869184
E:MEMORY_DEVICE_0_TYPE=LPDDR5
E:MEMORY_DEVICE_0_SPEED_MTS=6400
E:MEMORY_DEVICE_1_SIZE=17179869184
E:MEMORY_DEVICE_1_TYPE=LPDDR5
E:MEMORY_DEVICE_1_SPEED_MTS=6400
EOF
pci=$sys/pci/0000:c4:00.0
echo 0x030000 >"$pci/class"; echo 0x1002 >"$pci/vendor"; echo 0x1900 >"$pci/device"
echo 0x17aa >"$pci/subsystem_vendor"; echo 0x2329 >"$pci/subsystem_device"; echo 1 >"$pci/boot_vga"
echo 536870912 >"$pci/mem_info_vram_total"; ln -s ../../bus/pci/drivers/amdgpu "$pci/driver"
echo 0x14c3 >"$sys/net/wlp1s0/device/vendor"; echo 0x0616 >"$sys/net/wlp1s0/device/device"
ln -s ../../../bus/pci/drivers/mt7921e "$sys/net/wlp1s0/device/driver"
echo "SAMSUNG MZVL21T0HDLU-00BL2" >"$sys/block/nvme0n1/device/model"; echo 2000409264 >"$sys/block/nvme0n1/size"
# Partitions are folders in their drive's, with a `partition` file.
for n in 1 2; do
  mkdir -p "$sys/block/nvme0n1/nvme0n1p$n"
  echo "$n" >"$sys/block/nvme0n1/nvme0n1p$n/partition"
  ln -s "nvme0n1/nvme0n1p$n" "$sys/block/nvme0n1p$n"
done
echo "93784.21 512.00" >"$sys/uptime"
echo "6.12.4-arch1-1" >"$sys/osrelease"
printf '\006\000\000\000\001' >"$sys/secureboot"
while read -r f v; do echo "$v" >"$sys/power/BAT0/$f"; done <<'EOF'
type Battery
manufacturer Sunwoda
model_name 5B11F3
capacity 72
energy_full 52100000
energy_full_design 57000000
cycle_count 312
status Discharging
EOF
touch "$sys/sbin/cupsd"
laptop=(bwrap --dev-bind / /
  --ro-bind "$sys/os-release" /etc/os-release
  --ro-bind "$sys/dmi" /sys/class/dmi/id
  --ro-bind "$sys/cpuinfo" /proc/cpuinfo
  --ro-bind "$sys/meminfo" /proc/meminfo
  --ro-bind "$sys/pci" /sys/bus/pci/devices
  --ro-bind "$sys/net" /sys/class/net
  --ro-bind "$sys/block" /sys/class/block
  --ro-bind "$sys/power" /sys/class/power_supply
  --ro-bind "$sys/backlight" /sys/class/backlight
  --ro-bind "$sys/uptime" /proc/uptime
  --ro-bind "$sys/osrelease" /proc/sys/kernel/osrelease
  --tmpfs /sys/firmware --dir /sys/firmware/efi --dir /sys/firmware/efi/efivars
  --ro-bind "$sys/secureboot" /sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c
  --ro-bind "$share/applications" /usr/share/applications
  --ro-bind "$share/icons/apps" /usr/share/icons/hicolor/scalable/apps)
[ -e /run/udev/data/+dmi:id ] && laptop+=(--ro-bind "$sys/udev-dmi" /run/udev/data/+dmi:id)
[ -e /usr/lib/os-release ] && laptop+=(--ro-bind "$sys/os-release" /usr/lib/os-release)

# --- Printers (CUPS=1) -------------------------------------------------------------------------
cups_env=()
if [ "${CUPS:-0}" = 1 ]; then
  cups=$R/cups
  # The virtual printer on 127.0.0.1:8631 too, under two printers' names, so Lituus finds them.
  PUBLISH=1 "$repo/scripts/cups-test.sh" up "$cups" >/dev/null
  podman exec "lituus-cups-$(basename "$cups")" sh -euc '
    echo "127.0.0.1 laserjet.local pixma.local" >>/etc/hosts
    for p in $(lpstat -e); do lpadmin -x "$p"; done
    lpadmin -p LaserJet -E -v ipp://laserjet.local:8631/ipp/print -m everywhere -D "HP LaserJet Pro M404dn" -L "Office"
    lpadmin -p PIXMA -E -v ipp://pixma.local:8631/ipp/print -m everywhere -D "Canon PIXMA TS5350" -L "Living room"
    lpadmin -p PDF -E -v cups-pdf:/ -m CUPS-PDF_opt.ppd -D "Print to PDF" 2>/dev/null
    lpadmin -d LaserJet
  '
  { cat /etc/hosts; echo "127.0.0.1 laserjet.local pixma.local"; } >"$sys/hosts"
  laptop+=(--overlay-src /usr/sbin --tmp-overlay /usr/sbin --ro-bind "$sys/sbin/cupsd" /usr/sbin/cupsd --ro-bind "$sys/hosts" /etc/hosts)
  cups_env=(CUPS_SERVER="$cups/cups.sock")
fi

# --- Hyprland, PipeWire, the display -----------------------------------------------------------
run=$R/run
mkdir -p "$run/hypr/fake" && chmod 700 "$run"
start env FAKE_BINDS="$repo/crates/hypr/tests/fixtures/binds.json" FAKE_CONFIG="$home/.config/hypr/hyprland.lua" \
  python3 -I "$here/fake-hyprland.py" "$run/hypr/fake" "$here/monitors.json" "$here/devices.json"
for _ in $(seq 100); do [ -S "$run/hypr/fake/.socket.sock" ] && break; sleep 0.05; done
touch "$run/hypr/fake/.hyprpaper.sock"

cat >"$R/bus.conf" <<EOF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=$R/bus</listen>
  <auth>EXTERNAL</auth>
  <policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
</busconfig>
EOF
start dbus-daemon --config-file="$R/bus.conf" --nofork --nopidfile
for _ in $(seq 100); do [ -S "$R/bus" ] && break; sleep 0.05; done
pw=(env XDG_RUNTIME_DIR="$run" PIPEWIRE_RUNTIME_DIR="$run" PULSE_RUNTIME_PATH="$run/pulse" XDG_CONFIG_HOME="$R/pwconfig"
  XDG_STATE_HOME="$R/pwstate" DBUS_SESSION_BUS_ADDRESS="unix:path=$R/bus")
start "${pw[@]}" pipewire
for _ in $(seq 100); do [ -S "$run/pipewire-0" ] && break; sleep 0.05; done
start "${pw[@]}" wireplumber
start "${pw[@]}" pipewire-pulse
for _ in $(seq 100); do [ -S "$run/pulse/native" ] && break; sleep 0.05; done
node() {
  "${pw[@]}" pw-cli create-node adapter "{ factory.name=support.null-audio-sink node.name=$1 node.description=\"$2\" media.class=$3 audio.position=[FL FR] object.linger=true }" >/dev/null
}
node speakers "Built-in Speakers" Audio/Sink
node monitor "DELL U2723QE" Audio/Sink
node mic "Built-in Microphone" Audio/Source/Virtual
sleep 1
play() { # app icon media
  start "${pw[@]}" pw-cat --playback --raw --format s16 --rate 48000 --channels 2 --target speakers \
    -P "{ application.name=\"$1\" application.icon_name=\"$2\" media.name=\"$3\" }" /dev/zero
}
play "Web" browser "Morning jazz – live stream"
play "Music" music "Ambient Works"

start Xvfb "$D" -screen 0 3000x2000x24 -nolisten tcp
until DISPLAY=$D xdpyinfo >/dev/null 2>&1; do sleep 0.1; done
start env DISPLAY="$D" openbox --sm-disable
# A polkit agent (Date & language asks for one).
start "$fake/hyprpolkitagent"
sleep 0.5

# --- Lituus --------------------------------------------------------------------------------------
cd "$repo"
lituus() {
  start env -u WAYLAND_DISPLAY HOME="$home" XDG_CONFIG_HOME= XDG_DATA_HOME= XDG_CACHE_HOME= XDG_RUNTIME_DIR="$run" \
    HYPRLAND_INSTANCE_SIGNATURE=fake PATH="$fake:$sysbin" XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=Hyprland XDG_DATA_DIRS=/usr/local/share:/usr/share DISPLAY="$D" \
    SLINT_SCALE_FACTOR="${SCALE:-2}" NO_AT_BRIDGE=1 DBUS_SESSION_BUS_ADDRESS="unix:path=$R/bus" PULSE_SERVER="unix:$run/pulse/native" \
    TZ=Europe/Zurich LANG=en_US.UTF-8 MOCK_POWER=1 MOCK_NM_ADDRESS_FILE="$R/mockbus" LITUUS_PYTHON="$python" "${cups_env[@]}" \
    scripts/mock-nm.sh "${laptop[@]}" "$bin"
  for _ in $(seq 150); do DISPLAY=$D xdotool search --name '^Lituus$' >/dev/null 2>&1 && break; sleep 0.2; done
  wid=$(DISPLAY=$D xdotool search --name '^Lituus$' | head -1)
  lituus_pid=${pids[-1]}
  # A current NetworkManager, as System lists it.
  gdbus call --address "$(cat "$R/mockbus")" -d org.freedesktop.NetworkManager -o /org/freedesktop/NetworkManager \
    -m org.freedesktop.DBus.Mock.UpdateProperties org.freedesktop.NetworkManager "{'Version': <'1.50.0'>}" >/dev/null || true
}
lituus
x() { DISPLAY=$D xdotool "$@"; }
sleep 3
x windowfocus --sync "$wid" 2>/dev/null || true
x windowsize "$wid" "${size%x*}" "${size#*x}"
x windowmove "$wid" 0 0
sleep 1.5
# Slint starts with a stale Alt under Xvfb until the first real key.
x key shift

# --- The screenshots -----------------------------------------------------------------------------
# Opens a page with the palette, then clicks the page's title, so no focus ring shows.
page() {
  x key ctrl+k
  sleep 0.6
  x type --delay 30 -- "$1"
  sleep 0.6
  x key Return
  sleep "${2:-2.5}"
  x mousemove 1200 130 click 1
  x mousemove 2870 1790
  sleep 0.8
}
shot() { DISPLAY=$D import -window "$wid" "$out/$1.png"; echo "$out/$1.png"; }
shots() {
  case "$1" in
    network) page "Wi-Fi" ;;
    wired) page "Wired" ;;
    vpn) page "VPN" ;;
    bluetooth) page "Bluetooth" ;;
    displays) page "Displays" ;;
    sound) page "Sound" ;;
    keyboard) page "Keyboard" ;;
    mouse) page "Mouse & touchpad" ;;
    shortcuts) page "Shortcuts" ;;
    power) page "Power" ;;
    printers) page "Printers" ;;
    appearance) page "Appearance" ;;
    wallpaper) page "Wallpaper" 5 ;;
    night-light) page "Night light" ;;
    apps)
      # The apps you changed, and the first of them.
      page "Apps" 4
      x mousemove 810 610 click 1
      sleep 1
      x mousemove 690 840 click 1
      sleep 1.5
      x mousemove 2870 1790
      ;;
    default-apps) page "Default apps" 4 ;;
    system) page "System" 4 ;;
    date-language) page "Date & language" ;;
    accessibility) page "Accessibility" ;;
    settings)
      # A dialog over the page (D-102), at General: no click on the page, which would close it.
      x key ctrl+k
      sleep 0.6
      x type --delay 30 -- "Settings"
      sleep 0.6
      x key Return
      sleep 2.5
      x mousemove 2870 1790
      sleep 0.8
      ;;
    palette)
      page "Wi-Fi"
      x key ctrl+k
      sleep 0.6
      x type --delay 30 -- "dark"
      sleep 1.2
      ;;
    quick | quick-*)
      # The quick popup, as `lituus --quick` from a keybind or the bar shows it: quick is its
      # overview, quick-wifi (and -vpn, -bluetooth, -sound, -microphone) a page of it, and
      # quick-wifi-password the Wi-Fi page asking for Aster Café's password in its row.
      local page="${1#quick}"
      page="${page#-}"
      page="${page%-password}"
      env DBUS_SESSION_BUS_ADDRESS="unix:path=$R/bus" DISPLAY="$D" HOME="$home" XDG_RUNTIME_DIR="$run" "$bin" --quick $page >>"$R/log" 2>&1 || true
      sleep 2.5
      local q
      q=$(DISPLAY=$D xdotool search --name '^Lituus quick$' | head -1)
      if [ "$1" = quick-wifi-password ]; then
        # Aster Café's Connect, the second network (at SCALE 2).
        x mousemove --window "$q" 632 264 click 1
        sleep 1.2
        x mousemove --window "$q" 10 10
        sleep 0.5
      fi
      DISPLAY=$D import -window "$q" "$out/$1.png"
      echo "$out/$1.png"
      env DBUS_SESSION_BUS_ADDRESS="unix:path=$R/bus" DISPLAY="$D" HOME="$home" XDG_RUNTIME_DIR="$run" "$bin" --quick $page >>"$R/log" 2>&1 || true
      sleep 0.5
      return 0
      ;;
    *) echo "no screenshot called $1" >&2; return 1 ;;
  esac
  shot "$1"
  [ "$1" = palette ] && { x key Escape; sleep 0.5; }
  return 0
}
all=(network bluetooth displays sound keyboard mouse shortcuts power printers appearance wallpaper
  night-light apps default-apps system date-language accessibility settings palette quick)
[ "${CUPS:-0}" = 1 ] || all=("${all[@]/printers/}")
names=("$@")
[ ${#names[@]} -gt 0 ] || [ "${HOLD:-0}" = 1 ] || names=("${all[@]}")
for name in "${names[@]}"; do
  [ -z "$name" ] || shots "$name"
done

# --- HOLD=1: kept running --------------------------------------------------------------------------
[ "${HOLD:-0}" = 1 ] || exit 0
hold_env() {
  cat >"$out/env" <<EOF
export DISPLAY=$D WID=$wid
export LITUUS_HOME=$home LITUUS_BIN=$bin LITUUS_LOG=$R/log
export XDG_RUNTIME_DIR=$run DBUS_SESSION_BUS_ADDRESS=unix:path=$R/bus PULSE_SERVER=unix:$run/pulse/native
export HYPRLAND_INSTANCE_SIGNATURE=fake MOCK_SYSTEM_BUS=$(cat "$R/mockbus" 2>/dev/null)
${cups:+export CUPS_SERVER=$cups/cups.sock}
EOF
}
hold_env
echo "Holding: source $out/env; touch $out/restart to start Lituus again, $out/stop to end"
until [ -e "$out/stop" ]; do
  if [ -e "$out/restart" ]; then
    killtree "$lituus_pid"
    sleep 1
    lituus
    sleep 3
    x windowfocus --sync "$wid" 2>/dev/null || true
    x windowsize "$wid" "${size%x*}" "${size#*x}"
    x windowmove "$wid" 0 0
    x key shift
    hold_env
    rm -f "$out/restart"  # gone once Lituus is back
  fi
  sleep 1
done
rm -f "$out/stop"
