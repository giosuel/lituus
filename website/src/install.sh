#!/bin/sh
# Installs Lituus's AppImage for you alone, without root:
#
#   curl -fsSL https://lituus.giosuel.io/install.sh | sh
#
# The AppImage goes to ~/.local/bin/lituus, with a launcher entry and its icon in ~/.local/share.
# Run it again to update. The website fills in the latest release's version when it's built
# (src/pages/install.sh.js); the download is checked against the release's SHA256SUMS.
#
# Everything is in main, called on the last line, so a download cut short runs nothing.

set -eu

version='@VERSION@'
release="https://github.com/giosuel/lituus/releases/download/v$version"
app_id=ch.giosuel.Lituus

say() { printf '%s\n' "$*"; }
fail() {
  printf 'Lituus was not installed: %s\n' "$*" >&2
  exit 1
}
# A path under the home folder, as ~/…, for the messages.
short() {
  # shellcheck disable=SC2088 # a literal ~ for the reader
  case $1 in
    "$HOME"/*) printf '~/%s' "${1#"$HOME"/}" ;;
    *) printf '%s' "$1" ;;
  esac
}

main() {
  [ "$(uname -s)" = Linux ] || fail "Lituus runs on Linux only."
  case $(uname -m) in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) fail "there's a Lituus for x86-64 and ARM64, not for $(uname -m)." ;;
  esac
  for tool in curl sha256sum mktemp; do
    command -v "$tool" >/dev/null 2>&1 || fail "it needs $tool."
  done
  [ -n "${HOME:-}" ] || fail "HOME isn't set."

  bin=${XDG_BIN_HOME:-$HOME/.local/bin}
  data=${XDG_DATA_HOME:-$HOME/.local/share}
  appimage="Lituus-$version-$arch.AppImage"
  target="$bin/lituus"

  mkdir -p "$bin" "$data/applications" "$data/icons"
  # Downloaded next to the old one, so the swap below is a rename: overwriting the file of a
  # Lituus that's running fails, while a rename leaves it running from the old file.
  part="$bin/.lituus-$version.part"
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp" "$part"' EXIT
  trap 'exit 130' INT TERM HUP

  say "Downloading Lituus $version for $arch…"
  if [ -t 2 ]; then progress=--progress-bar; else progress=-sS; fi
  curl -fL "$progress" -o "$part" "$release/$appimage" || fail "the download failed."
  curl -fsSL -o "$tmp/SHA256SUMS" "$release/SHA256SUMS" || fail "SHA256SUMS couldn't be downloaded."
  expected=$(awk -v f="$appimage" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
  [ -n "$expected" ] || fail "SHA256SUMS doesn't list $appimage."
  actual=$(sha256sum "$part" | cut -d ' ' -f 1)
  [ "$actual" = "$expected" ] || fail "the download doesn't match its checksum in SHA256SUMS."
  chmod 755 "$part"

  # The launcher entry and the icon, from the AppImage itself (this needs no FUSE).
  share="$tmp/squashfs-root/usr/share"
  (cd "$tmp" && "$part" --appimage-extract 'usr/share/applications/*' >/dev/null &&
    "$part" --appimage-extract 'usr/share/icons/hicolor/*' >/dev/null) ||
    fail "the AppImage couldn't be read."
  [ -f "$share/applications/$app_id.desktop" ] && [ -d "$share/icons/hicolor" ] ||
    fail "the AppImage has no launcher entry or icon."
  # Launchers don't always have ~/.local/bin on their PATH, so the entry runs the full path.
  # A path launchers would need quoted keeps plain `lituus`.
  case $target in
    *[!A-Za-z0-9/._+-]*) exec=lituus ;;
    *) exec=$target ;;
  esac
  sed "s|^Exec=lituus|Exec=$exec|" "$share/applications/$app_id.desktop" >"$tmp/$app_id.desktop"

  was_installed=false
  [ -e "$target" ] && was_installed=true
  mv -f "$part" "$target"
  mv -f "$tmp/$app_id.desktop" "$data/applications/$app_id.desktop"
  cp -R "$share/icons/hicolor" "$data/icons/"
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q "$data/applications" 2>/dev/null || true
  fi

  say "Lituus $version is installed: $(short "$target")"

  case ":$PATH:" in
    *":$bin:"*)
      found=$(command -v lituus 2>/dev/null || true)
      if [ -n "$found" ] && [ "$found" != "$target" ]; then
        say ""
        say "Note: \`lituus\` runs $found, which comes before $(short "$bin") on your PATH."
      fi
      ;;
    *)
      say ""
      say "$(short "$bin") isn't on your PATH, so \`lituus\` won't be found by name. To add it:"
      case $bin in
        "$HOME"/*) path_bin="\$HOME/${bin#"$HOME"/}" ;;
        *) path_bin=$bin ;;
      esac
      shell=${SHELL:-sh}
      case ${shell##*/} in
        fish) say "  fish_add_path $(short "$bin")" ;;
        zsh) say "  echo 'export PATH=\"$path_bin:\$PATH\"' >> ~/.zshrc" ;;
        *) say "  echo 'export PATH=\"$path_bin:\$PATH\"' >> ~/.bashrc" ;;
      esac
      ;;
  esac

  if ! command -v fusermount3 >/dev/null 2>&1 && ! command -v fusermount >/dev/null 2>&1; then
    say ""
    say "AppImages need FUSE to start: install your distribution's fuse3 package."
  fi

  if $was_installed && command -v pgrep >/dev/null 2>&1 && pgrep -u "$(id -u)" -x lituus >/dev/null 2>&1; then
    say ""
    say "Lituus is running: quit it from its tray icon and start it again to use $version."
  elif ! $was_installed; then
    say ""
    say "Next, give it a window rule and its keys: https://lituus.giosuel.io/quick-start/"
  fi
}

main "$@"
