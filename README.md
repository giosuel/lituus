<div align="center">

<img src="packaging/linux/icons/ch.giosuel.Lituus.svg" alt="" width="96">

# Lituus

**The settings app for Hyprland and other desktops that don't come with one.**<br>
<sub>Written in Rust · NetworkManager, BlueZ, PipeWire, CUPS and Hyprland underneath</sub>

[![CI](https://img.shields.io/github/actions/workflow/status/giosuel/lituus/ci.yml?branch=main&style=flat-square&label=CI&logo=githubactions&logoColor=white)](https://github.com/giosuel/lituus/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/giosuel/lituus?style=flat-square&color=8e4ec6&include_prereleases)](https://github.com/giosuel/lituus/releases)
[![License: AGPL-3.0](https://img.shields.io/github/license/giosuel/lituus?style=flat-square&color=3e63dd)](LICENSE)
[![Powered by Rust](https://img.shields.io/badge/powered_by-Rust-dea584?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Slint](https://img.shields.io/badge/UI-Slint-2379f4?style=flat-square)](https://slint.dev)
[![Hyprland ready](https://img.shields.io/badge/Hyprland-ready-58e1ff?style=flat-square&logo=hyprland&logoColor=white)](https://lituus.app/guide/hyprland/)

[**Website**](https://lituus.app/) · [**Install**](#install) · [**Guide**](https://lituus.app/guide/window/) · [**Releases**](https://github.com/giosuel/lituus/releases)

</div>

---

One window for your network, Bluetooth, sound, displays, input, power, printers, appearance,
wallpaper, night light, apps, system, date and language, and accessibility. It works through the
services you already run (NetworkManager, BlueZ, PipeWire, CUPS, systemd), so their own tools
keep working next to it. Every page is in the [guide](https://lituus.app/guide/window/).

## Install

- **Any distribution**: `curl -fsSL https://lituus.app/install.sh | sh` installs the latest
  AppImage for you alone, with `lituus` in `~/.local/bin` and in your app launcher. Run it again
  to update.
- **Arch Linux**: `yay -S lituus-bin` (prebuilt) or `yay -S lituus` (from source), from the AUR.
- **Debian, Ubuntu, Fedora, openSUSE**: the `.deb` or `.rpm` from the
  [latest release](https://github.com/giosuel/lituus/releases).

Packages are for x86-64 and ARM64, and Lituus needs NetworkManager. The Flatpak, building from
source and what each page needs are on [Installing](https://lituus.app/install/).

## Hyprland

Load Lituus's own file at the very end of your config:

```lua
-- ~/.config/hypr/hyprland.lua
require("lituus")
```

Pages that change Hyprland's settings write them to `~/.config/hypr/lituus.lua`, never to your
config, and **Set up…** adds the line for you if it's missing. A keybind and a window rule are
optional; they're on the [Hyprland](https://lituus.app/guide/hyprland/) page.

<table>
<tr>
<td width="50%"><a href="website/src/assets/screenshots/network.png"><img src="website/src/assets/screenshots/network.png" alt="Lituus on its Wi-Fi page: the sidebar with its pages, the network you're on, the networks in range, and the details of the connected one"></a></td>
<td width="50%"><a href="website/src/assets/screenshots/displays.png"><img src="website/src/assets/screenshots/displays.png" alt="Displays: a laptop's screen and a monitor dragged into place, and the laptop screen's resolution, refresh rate and scale"></a></td>
</tr>
</table>

## Development

`cargo build --release` builds it, with [Rust](https://rustup.rs) and fontconfig's development
files. `scripts/test.sh` runs every test, including those against mock NetworkManager and BlueZ
services and a private PipeWire. The rest is on [Development](https://lituus.app/development/).

## License

[AGPL-3.0-or-later](LICENSE). The bundled fonts, Inter and JetBrains Mono, are under the
[SIL Open Font License](crates/app/ui/fonts).
