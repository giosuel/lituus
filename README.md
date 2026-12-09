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

<img src="website/src/assets/screenshots/network.png" alt="Lituus on its Wi-Fi page: the sidebar with its pages, the network you're on, the networks in range, and the details of the connected one" width="880">

</div>

---

Running Hyprland, and reaching for `nmtui`, `bluetoothctl`, `pavucontrol` and a text editor for
`monitor =` lines? Lituus is the settings window those desktops are missing, in one native app:
network, Bluetooth, displays, sound, input, power and printers, your apps' look, wallpaper and
night light, apps and default apps, your system, date and language, and accessibility. It drives the services you already have
(NetworkManager, BlueZ, PipeWire, CUPS, systemd and Hyprland), so their own tools keep working
alongside it, and it keeps its Hyprland settings in a file of its own, never in your config.

## What it does

<table>
<tr>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/network/">Network</a></b><br>Wi-Fi, wired and VPNs: WireGuard, OpenVPN, Cisco AnyConnect with web sign-in, a hotspot, and an editor for every setting.</td>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/bluetooth/">Bluetooth</a></b><br>Pairing, batteries, headset audio, sending and receiving files, and a phone's internet.</td>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/sound/">Sound</a></b><br>Outputs and inputs, a volume per app and where it plays, and sound cards' profiles.</td>
</tr>
<tr>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/displays/">Displays</a></b><br>Drag monitors into place; modes, scale, HDR and VRR that go back by themselves unless you keep them; workspaces and profiles.</td>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/input/">Input</a></b><br>Keyboard layouts, Compose and key repeat; mice and touchpads; Hyprland's shortcuts in words.</td>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/power/">Power</a></b><br>The power profile, the battery's health and charge limit, idle times with hypridle, the lid and the power button.</td>
</tr>
<tr>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/printers/">Printers</a></b><br>CUPS's printers and queues, their default options, and printers found on the network added in one click.</td>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/appearance/">Appearance</a></b><br>Your apps' style, dark or light, their theme, icons, cursor and fonts.</td>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/wallpaper/">Wallpaper</a></b><br>Pictures on each monitor with awww or hyprpaper, favourites, a slideshow and a command after each change.</td>
</tr>
<tr>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/night-light/">Night light</a></b><br>Warmer screens from sunset to sunrise, at set times or all the time, with hyprsunset.</td>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/apps/">Apps</a> and <a href="https://lituus.giosuel.io/guide/default-apps/">default apps</a></b><br>What your launcher shows and how each app starts; which app opens links, files and the terminal.</td>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/system/">System</a></b><br>Hardware, storage and distribution, package updates for pacman, the AUR, DNF, APT and more, and the computer's name.</td>
</tr>
<tr>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/date-language/">Date & language</a></b><br>The time zone, the time from the internet or by hand, the language and formats.</td>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/accessibility/">Accessibility</a></b><br>Larger text, high contrast, less motion, Hyprland's zoom and the Orca screen reader.</td>
<td width="33%" valign="top"><b><a href="https://lituus.giosuel.io/guide/window/">Made for tiling desktops</a></b><br><kbd>Ctrl</kbd> <kbd>K</kbd> finds any page, setting or action; a tray icon with a quick popup; colours from your wallpaper.</td>
</tr>
</table>

<table>
<tr>
<td width="50%"><a href="website/src/assets/screenshots/displays.png"><img src="website/src/assets/screenshots/displays.png" alt="Displays: a laptop's screen and a monitor dragged into place, and the laptop screen's resolution, refresh rate and scale"></a></td>
<td width="50%"><a href="website/src/assets/screenshots/sound.png"><img src="website/src/assets/screenshots/sound.png" alt="Sound: the speakers' volume, the output and input, and two apps playing, each with its own volume and output"></a></td>
</tr>
<tr>
<td><a href="website/src/assets/screenshots/power.png"><img src="website/src/assets/screenshots/power.png" alt="Power: the battery at 72 %, the power profile, the charge limit, the idle times and what the lid and the power button do"></a></td>
<td><a href="website/src/assets/screenshots/palette.png"><img src="website/src/assets/screenshots/palette.png" alt="The command palette (Ctrl K) over the window: &quot;dark&quot; finds Lituus's own Mode and built-in theme, and the Appearance and Settings pages"></a></td>
</tr>
<tr>
<td><a href="website/src/assets/screenshots/wallpaper.png"><img src="website/src/assets/screenshots/wallpaper.png" alt="Wallpaper: the two monitors with their pictures, a folder of landscapes, and how the pictures are shown"></a></td>
<td><a href="website/src/assets/screenshots/apps.png"><img src="website/src/assets/screenshots/apps.png" alt="Apps: the apps you edited, and btop's details with what you changed in it"></a></td>
</tr>
</table>

Every page is in the [guide](https://lituus.giosuel.io/guide/window/), with what it changes and
where.

## Install

- **Any distribution**: `curl -fsSL https://lituus.giosuel.io/install.sh | sh` installs the
  latest AppImage for you alone, with `lituus` in `~/.local/bin` and in your app launcher. Run it
  again to update.
- **Arch Linux**: `paru -S lituus-bin` (prebuilt) or `paru -S lituus` (from source), from the AUR.
- **Debian, Ubuntu, Fedora, openSUSE**: the `.deb` or `.rpm` from the
  [latest release](https://github.com/giosuel/lituus/releases).
- **Flatpak**: the bundle from the same release, for Network, Bluetooth (without sending files),
  Sound and Printers only: the sandbox can't reach Hyprland or your files.

Every package is for x86-64 and ARM64 (the Flatpak for x86-64). Lituus needs NetworkManager; what
each page needs besides (BlueZ, PipeWire, Hyprland, CUPS, hypridle, …) and the exact commands are on
the website's [Installing](https://lituus.giosuel.io/install/) page. To build it yourself, with
[Rust](https://rustup.rs) and fontconfig's development files:

```sh
git clone https://github.com/giosuel/lituus && cd lituus
cargo build --release
install -Dm755 target/release/lituus ~/.local/bin/lituus
```

## Hyprland

Lituus is a normal window with the class `ch.giosuel.Lituus`. Give it a keybind, and load its own
file at the very end of your config:

```lua
-- ~/.config/hypr/hyprland.lua
hl.bind("SUPER + N", hl.dsp.exec_cmd("lituus"))

require("lituus")   -- at the very end: what Lituus's pages set for Hyprland
```

**Set up…** on the pages that need that last line adds it for you, after asking, and starts
Lituus in the background at login from its own file (**Start at login** in Settings). Lituus's file
brings three keys of its own: <kbd>Super</kbd> <kbd>=</kbd> and <kbd>Super</kbd> <kbd>-</kbd>
zoom, <kbd>Super</kbd> <kbd>Alt</kbd> <kbd>S</kbd> turns the screen reader on and off; turn each
off on Accessibility if you use those keys yourself. Lituus places the quick popup under the tray
icon itself. The window rule that floats the window, and the same for `hyprland.conf` (with the
popup's rules), are in [`extras/`](extras/) and on the website's
[Hyprland](https://lituus.giosuel.io/guide/hyprland/) page.

## Development

```sh
scripts/test.sh
```

runs every test, including those against mock NetworkManager and BlueZ services and a private
PipeWire, and
`scripts/mock-nm.sh target/debug/lituus` runs the app against the mocks. The crates, CI, the
two-week rule for dependencies, versions, releasing and the screenshots are on the website's
[Development](https://lituus.giosuel.io/development/) page.

## License

[AGPL-3.0-or-later](LICENSE). The bundled fonts, Inter and JetBrains Mono, are under the
[SIL Open Font License](crates/app/ui/fonts).
