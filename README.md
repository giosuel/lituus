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
[![Hyprland ready](https://img.shields.io/badge/Hyprland-ready-58e1ff?style=flat-square&logo=hyprland&logoColor=white)](https://lituus.giosuel.io/guide/hyprland/)

[**Website**](https://lituus.giosuel.io/) · [**Install**](#install) · [**Guide**](https://lituus.giosuel.io/guide/window/) · [**Releases**](https://github.com/giosuel/lituus/releases)

<img src="website/src/assets/screenshots/network.png" alt="Lituus on its Wi-Fi page: the sidebar with every page, the network you're on, the networks in range, and the details of the connected one" width="880">

</div>

---

Running Hyprland, and reaching for `nmtui`, `bluetoothctl`, `pavucontrol` and a text editor for
`monitor =` lines? Lituus is the settings window those desktops are missing, in one native app:
network, Bluetooth, displays, sound, input, power and printers, your apps' look, wallpaper and
night light, apps and default apps, and your system. It drives the services you already have
(NetworkManager, BlueZ, PipeWire, CUPS, systemd and Hyprland), so their own tools keep working
alongside it, and it keeps its Hyprland settings in a file of its own, never in your config.

## What it does

| | | |
|---|---|---|
| **[Network](https://lituus.giosuel.io/guide/network/)**<br>Wi-Fi, wired and VPNs: WireGuard, OpenVPN, Cisco AnyConnect with web sign-in, a hotspot, and an editor for every setting. | **[Bluetooth](https://lituus.giosuel.io/guide/bluetooth/)**<br>Pairing, batteries, headset audio, sending and receiving files, and a phone's internet. | **[Sound](https://lituus.giosuel.io/guide/sound/)**<br>Outputs and inputs, a volume per app and where it plays, and sound cards' profiles. |
| **[Displays](https://lituus.giosuel.io/guide/displays/)**<br>Drag monitors into place; modes, scale, HDR and VRR that go back by themselves unless you keep them; workspaces and profiles. | **[Input](https://lituus.giosuel.io/guide/input/)**<br>Keyboard layouts, Compose and key repeat; mice and touchpads; Hyprland's shortcuts in words. | **[Power](https://lituus.giosuel.io/guide/power/)**<br>The power profile, the battery's health and charge limit, idle times with hypridle, the lid and the power button. |
| **[Printers](https://lituus.giosuel.io/guide/printers/)**<br>CUPS's printers and queues, their default options, and printers found on the network added in one click. | **[Appearance](https://lituus.giosuel.io/guide/appearance/)**<br>Your apps' style, dark or light, their theme, icons, cursor and fonts. | **[Wallpaper](https://lituus.giosuel.io/guide/wallpaper/)**<br>Pictures on each monitor with awww or hyprpaper, favourites, a slideshow and a command after each change. |
| **[Night light](https://lituus.giosuel.io/guide/night-light/)**<br>Warmer screens from sunset to sunrise, at set times or all the time, with hyprsunset. | **[Apps](https://lituus.giosuel.io/guide/apps/) and [default apps](https://lituus.giosuel.io/guide/default-apps/)**<br>What your launcher shows and how each app starts; which app opens links, files and the terminal. | **[System](https://lituus.giosuel.io/guide/system/)**<br>Hardware, storage and distribution, package updates for pacman, the AUR, DNF, APT and more, and the computer's name. |
| **[Date & language](https://lituus.giosuel.io/guide/date-language/)**<br>The time zone, the time from the internet or by hand, the language and formats. | **[Accessibility](https://lituus.giosuel.io/guide/accessibility/)**<br>Larger text, high contrast, less motion, Hyprland's zoom and the Orca screen reader. | **[Made for tiling desktops](https://lituus.giosuel.io/guide/window/)**<br><kbd>Ctrl</kbd> <kbd>K</kbd> finds any page, setting or action; a tray icon with a quick popup; colours from your wallpaper. |

<table>
<tr>
<td width="50%"><a href="website/src/assets/screenshots/displays.png"><img src="website/src/assets/screenshots/displays.png" alt="Displays: a laptop's screen and a monitor dragged into place, and the laptop screen's resolution, refresh rate and scale"></a></td>
<td width="50%"><a href="website/src/assets/screenshots/sound.png"><img src="website/src/assets/screenshots/sound.png" alt="Sound: the speakers' volume, the output and input, and two apps playing, each with its own volume and output"></a></td>
</tr>
<tr>
<td><a href="website/src/assets/screenshots/power.png"><img src="website/src/assets/screenshots/power.png" alt="Power: the battery at 72 %, the power profile, the charge limit, the idle times and what the lid and the power button do"></a></td>
<td><a href="website/src/assets/screenshots/palette.png"><img src="website/src/assets/screenshots/palette.png" alt="The command palette (Ctrl K) over the window, finding the dark mode setting and the pages about it"></a></td>
</tr>
<tr>
<td><a href="website/src/assets/screenshots/wallpaper.png"><img src="website/src/assets/screenshots/wallpaper.png" alt="Wallpaper: the two monitors with their pictures, a folder of landscapes, and how the pictures are shown"></a></td>
<td><a href="website/src/assets/screenshots/apps.png"><img src="website/src/assets/screenshots/apps.png" alt="Apps: the apps you changed, and btop's details with the changes from the package's file"></a></td>
</tr>
</table>

Every page is in the [guide](https://lituus.giosuel.io/guide/window/), with what it changes and
where.

## Install

- **Arch Linux**: `paru -S lituus-bin` (prebuilt) or `paru -S lituus` (from source), from the AUR.
- **Debian, Ubuntu, Fedora, openSUSE**: the `.deb` or `.rpm` from the
  [latest release](https://github.com/giosuel/lituus/releases).
- **Any distribution**: the AppImage from the same release.
- **Flatpak**: the bundle from the same release, for Network, Bluetooth, Sound and Printers only:
  the sandbox can't reach Hyprland or your files.
- **Nix**: `nix run github:giosuel/lituus`.

Every package is for x86-64 and ARM64 (the Flatpak for x86-64). Lituus needs NetworkManager; what
each page needs besides (BlueZ, PipeWire, Hyprland, CUPS, hypridle, …) and the exact commands are on
the website's [Installing](https://lituus.giosuel.io/install/) page. To build it yourself:

```sh
git clone https://github.com/giosuel/lituus && cd lituus
cargo build --release
```

## Hyprland

Lituus is a normal window with the class `ch.giosuel.Lituus`. Start it in the background at login,
give it a keybind, and load its own file at the very end of your config:

```lua
-- ~/.config/hypr/hyprland.lua
hl.on("hyprland.start", function() hl.exec_cmd("lituus --background") end)
hl.bind("SUPER + N", hl.dsp.exec_cmd("lituus"))

require("lituus")   -- at the very end: what Lituus's pages set for Hyprland
```

**Set up…** on the pages that need that last line adds it for you, after asking. The window
rules that float the window and place the quick popup, and the same for `hyprland.conf`, are in
[`extras/`](extras/) and on the website's [Hyprland](https://lituus.giosuel.io/guide/hyprland/)
page.

## Development

```sh
scripts/test.sh
```

runs every test, including those against mock NetworkManager, BlueZ and PipeWire services, and
`scripts/mock-nm.sh target/debug/lituus` runs the app against the mocks. The crates, CI, the
two-week rule for dependencies, versions, releasing and the screenshots are on the website's
[Development](https://lituus.giosuel.io/development/) page.

## License

[AGPL-3.0-or-later](LICENSE). The bundled fonts, Inter and JetBrains Mono, are under the
[SIL Open Font License](crates/app/ui/fonts).
