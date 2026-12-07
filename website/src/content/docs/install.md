---
title: Installing
description: Packages for Arch (AUR), Debian and Ubuntu, Fedora and openSUSE, the AppImage, the Flatpak, Nix, and building from source.
---

Every release has packages for x86-64 and ARM64 Linux on its
[GitHub release page](https://github.com/giosuel/lituus/releases). They're built on Debian 12,
so they run on Debian 12, Ubuntu 22.04, and anything newer.

Every package needs NetworkManager. The rest depends on the pages you use, and most pages say
when something they need is missing or not running:

- **OpenVPN** needs NetworkManager's OpenVPN plugin: `networkmanager-openvpn` (Arch),
  `network-manager-openvpn` (Debian, Ubuntu), `NetworkManager-openvpn` (Fedora).
- **Cisco AnyConnect** (and the other VPNs OpenConnect speaks, such as GlobalProtect) needs
  NetworkManager's OpenConnect plugin with its sign-in window, which also shows Microsoft 365 and
  other web sign-ins: `networkmanager-openconnect` (Arch), `network-manager-openconnect-gnome`
  (Debian, Ubuntu), `NetworkManager-openconnect-gnome` (Fedora). Web sign-ins need openconnect
  9.00 and NetworkManager-openconnect 1.2.10 or newer.
- **Bluetooth** needs BlueZ with its service running. Sending and receiving files needs its
  `obexd`, which is part of `bluez` on Arch and `bluez-obexd` on Debian and Ubuntu.
- **Sound**, and a Bluetooth headset's choice between high quality and headset, need PipeWire's
  PulseAudio service, `pipewire-pulse`.
- **Displays, Keyboard, Mouse & touchpad and Shortcuts** need Hyprland, and so do parts of other
  pages: Night light, what the lid and the power button do, the cursor's size for Hyprland, and
  Accessibility's zoom, animations and keys. See [Without Hyprland](/guide/hyprland/#without-hyprland).
- **Power** shows the profile with power-profiles-daemon and the batteries with UPower; the idle
  times need hypridle (and `brightnessctl` to dim the screens), and locking needs hyprlock,
  swaylock or gtklock. See [Power](/guide/power/).
- **Printers** needs CUPS, with Avahi to find printers on the network and cups-pk-helper for users
  who aren't CUPS's admins. See [Printers](/guide/printers/#who-can-change-printers).
- **Appearance** writes through gsettings (part of GLib: `glib2` on Arch, `libglib2.0-bin` on Debian
  and Ubuntu), which needs the desktop's settings (`gsettings-desktop-schemas`) and dconf to keep
  them (`dconf` on Arch, `dconf-gsettings-backend` on Debian and Ubuntu); without gsettings, only
  GTK's `settings.ini` files change.
- **Wallpaper** needs awww (0.12 or newer) or hyprpaper (0.8 or newer).
- **Night light** needs hyprsunset, which runs only on Hyprland.
- **The default terminal** on Default apps is `xdg-terminal-exec`'s. Websites added as apps need
  a Chromium-based browser.
- **Renaming the computer** goes through systemd-hostnamed, and asks for an admin password through
  a polkit agent, as connections shared with all users do. **Date & language** does the same through
  systemd-timedated and systemd-localed; the time from the internet needs systemd-timesyncd.
- **Accessibility** needs gsettings (as Appearance does) for the text size and contrast, Hyprland
  for the zoom and reduced motion, and Orca for the screen reader.
- **Choosing files** (certificates, `.conf` and `.ovpn` files, files to send) opens your desktop's
  file dialog through the XDG desktop portal. On Hyprland that's `xdg-desktop-portal-gtk` (or
  `-kde`) next to `xdg-desktop-portal-hyprland`. Without one, type the path instead.
- **Passwords "for me only"** go to GNOME Keyring, KWallet or another Secret Service keyring.

## Arch Linux (AUR)

```sh
paru -S lituus-bin   # the prebuilt binary
paru -S lituus       # or built from source
```

## Debian, Ubuntu

```sh
sudo apt install ./lituus_<version>-1_amd64.deb   # arm64.deb on ARM
```

## Fedora, openSUSE

```sh
sudo dnf install ./lituus-<version>-1.x86_64.rpm      # Fedora; aarch64.rpm on ARM
sudo zypper install ./lituus-<version>-1.x86_64.rpm   # openSUSE
```

## AppImage

Runs on most distributions without installing anything:

```sh
chmod +x Lituus-<version>-x86_64.AppImage   # aarch64.AppImage on ARM
./Lituus-<version>-x86_64.AppImage
```

To keep it, put it on your `PATH` as `lituus`, as the keybinds and the bar examples on these
pages run `lituus`:

```sh
install -Dm755 Lituus-<version>-x86_64.AppImage ~/.local/bin/lituus
```

The binds Lituus writes to Hyprland itself (the lid, the zoom and screen-reader keys) call the
AppImage wherever it is, and follow it when you move it: Lituus writes them again when it starts.

## Flatpak

A bundle for x86-64. The freedesktop runtime it needs comes from Flathub, so add Flathub first if
you haven't (`flatpak remote-add --if-not-exists --user flathub https://dl.flathub.org/repo/flathub.flatpakrepo`):

```sh
flatpak install --user ./Lituus-<version>-linux-x64.flatpak
flatpak run ch.giosuel.Lituus
```

In the sandbox, Lituus may talk to NetworkManager, BlueZ, PipeWire, CUPS (with Avahi and
cups-pk-helper), your keyring, the notification daemon and the tray, and read your colour files;
nothing else of your home folder but `~/.cups`. It can't reach Hyprland, your Hyprland config, the
wallpaper programs, your apps' desktop files or your package managers, so the Flatpak is for
Network, Bluetooth, Sound and Printers: Displays, Input, Power, Appearance, Wallpaper, Night light,
Apps, Default apps, Date & language, Accessibility and System's updates need one of the other
packages. A few more
things work differently there:

- The settings are in `~/.var/app/ch.giosuel.Lituus/config/lituus/config.toml`.
- The hotspot can't list the devices connected to it.
- Bluetooth can't send or receive files: the sandbox can't reach obexd, BlueZ's file service.
- Lituus can't see whether NetworkManager's OpenVPN plugin is installed; without it, OpenVPN
  connections fail when they're saved or started. WireGuard needs no plugin.
- Lituus can't open Cisco AnyConnect's sign-in window, which is part of NetworkManager's plugin,
  outside the sandbox. It connects anyway and leaves signing in to GNOME Shell or nm-applet, if
  one of them runs; otherwise use one of the other packages for AnyConnect.
- Certificates you pick in the editor should be in `~/.local/share/lituus/certificates`, where
  NetworkManager can read them.
- With Hyprland, start it with `hl.exec_cmd("flatpak run ch.giosuel.Lituus --background")` in
  `hyprland.lua` (`exec-once = flatpak run ch.giosuel.Lituus --background` in `hyprland.conf`), and
  write `flatpak run ch.giosuel.Lituus` wherever these pages write `lituus`: in keybinds
  (`… --quick`) and in your bar.

The full list is in [`packaging/flatpak/`](https://github.com/giosuel/lituus/tree/main/packaging/flatpak).

## Nix

The repository is a flake:

```sh
nix run github:giosuel/lituus            # try it
nix profile install github:giosuel/lituus
nix run github:giosuel/lituus/v0.5.0     # a particular release
```

On NixOS or with home-manager, add `github:giosuel/lituus` as an input and use its
`packages.${system}.default` or `overlays.default`. For OpenVPN and Cisco AnyConnect, add
`networking.networkmanager.plugins = [ pkgs.networkmanager-openvpn pkgs.networkmanager-openconnect ];`.

## Tarball

`Lituus-<version>-linux-x64.tar.gz` (or `-arm64`) holds the `lituus` binary, plus the desktop
file, AppStream metainfo and icon under `packaging/linux/`, for packagers. Used as it is, put
`lituus` on your `PATH` for your own keybinds, as for the AppImage.

## From source

You need [Rust](https://rustup.rs) and fontconfig's development files (`libfontconfig1-dev` on
Debian and Ubuntu, `fontconfig-devel` on Fedora).

```sh
git clone https://github.com/giosuel/lituus
cd lituus
cargo build --release
install -Dm755 target/release/lituus ~/.local/bin/lituus   # on your PATH, for your keybinds
```

To check your downloads against the `SHA256SUMS` attached to the release:

```sh
sha256sum -c --ignore-missing SHA256SUMS
```
