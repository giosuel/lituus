---
title: Appearance
description: How your apps look, dark or light, with their GTK theme, icons, cursor and fonts, written to gsettings, GTK's settings.ini and Hyprland.
---

The Appearance page sets how your apps look: their style (dark or light), the GTK theme, the icons,
the cursor and the fonts. It writes them where apps read them: gsettings
(`org.gnome.desktop.interface`), which GTK 4 and libadwaita apps, Firefox and others read; GTK's
own `settings.ini`, for GTK 3 and GTK 4; and for the cursor, XCursor's default theme and Hyprland.
Lituus's own colours aren't here: they're on its [Settings](/guide/settings/#appearance) page.

When gsettings isn't there (or GNOME's settings for it, `gsettings-desktop-schemas`, aren't), the
page says "gsettings isn't installed, so the style and the monospace font can't be set; Lituus
writes GTK 3's and 4's settings.ini instead", greys out
**Monospace**, and shows what's in use from `~/.config/gtk-3.0/settings.ini`.

![The Appearance page: the style, the themes for apps, icons and the cursor, and the fonts with a preview](../../../assets/screenshots/appearance.png)

## The style

**Default**, **Dark** and **Light**, at the top right, set the apps' style: gsettings'
`color-scheme` (`default`, `prefer-dark` or `prefer-light`), and
`gtk-application-prefer-dark-theme` in both `settings.ini` files (`1` for Dark, `0` otherwise).
GTK 4 apps take their theme from the style. Beside it, the top of the page shows the theme, icons,
cursor and fonts in use.

## Themes

- **Apps (GTK)**: the theme of GTK 3 apps (gsettings' `gtk-theme`, and `gtk-theme-name` in GTK 3's
  `settings.ini`). The list has the themes with a GTK 3 style (a `gtk-3.0/gtk.css`) in
  `~/.local/share/themes`, `~/.themes` and `/usr/share/themes`, and the two GTK 3 has built
  in, Adwaita and HighContrast.
- **Icons**: the icon theme (`icon-theme`, `gtk-icon-theme-name`), from `~/.local/share/icons`,
  `~/.icons` and `/usr/share/icons`.
- **Cursor**: for Hyprland (hyprcursor) and for apps (XCursor). Both kinds of theme are listed:
  those with a `cursors` folder (XCursor), and those with a `hyprcursors` folder or a
  `manifest.hl` (hyprcursor).
- **Cursor size**: 16 to 96. It's the same setting as **Cursor size** on
  [Accessibility](/guide/accessibility/).

A theme or font in use that isn't found still shows, at the top of its list. The lists are read
again each time you open the page, so a theme you've just installed shows up.

### Where the cursor goes

A new cursor or cursor size goes to gsettings (`cursor-theme`, `cursor-size`), both `settings.ini`
files (`gtk-cursor-theme-name`, `gtk-cursor-theme-size`), and also:

- `~/.icons/default/index.theme`, whose `Inherits=` line is the cursor X apps (through XWayland)
  use. Lituus changes only that line and keeps the rest of the file.
- Hyprland, at once (as `hyprctl setcursor` does), and the Appearance part of Lituus's own file,
  for Hyprland and the apps it starts:

```lua
-- Written by Lituus (Appearance). Change it in Lituus: the cursor.
hl.env("XCURSOR_THEME", "Bibata-Modern-Ice")
hl.env("XCURSOR_SIZE", "24")
hl.env("HYPRCURSOR_THEME", "Bibata-Modern-Ice")
hl.env("HYPRCURSOR_SIZE", "24")
```

With a `hyprland.conf`, the file is `lituus.conf` and the lines are
`env = XCURSOR_THEME,Bibata-Modern-Ice` and so on. Until your config loads Lituus's file, the
page says **Your Hyprland config doesn't load Lituus's file yet**: "The cursor goes back to
Hyprland's own when Hyprland restarts." **Set up…** adds the line that loads it: see
[Hyprland](/guide/hyprland/#lituuss-own-file).

## Fonts

- **Interface**: any font family installed (as `fc-list` lists them); gsettings' `font-name`, and
  `gtk-font-name` in both `settings.ini` files.
- **Monospace**: the fonts whose letters all have the same width; gsettings'
  `monospace-font-name` only, so it's greyed out without gsettings.
- **Size**: of the interface font, 8 to 18. The monospace font keeps its own size.

Below them, a line in each font shows how they look.

## What Lituus writes

Each change writes only what it changes, so a setting another tool changed since the page
opened stays as that tool set it. The keys are:

- gsettings, `org.gnome.desktop.interface`: `color-scheme`, `gtk-theme`, `icon-theme`,
  `cursor-theme`, `cursor-size`, `font-name` and `monospace-font-name`.
- `~/.config/gtk-3.0/settings.ini`: `gtk-theme-name`, `gtk-icon-theme-name`,
  `gtk-cursor-theme-name`, `gtk-cursor-theme-size`, `gtk-font-name` and
  `gtk-application-prefer-dark-theme`, under `[Settings]`.
- `~/.config/gtk-4.0/settings.ini`: the same, without `gtk-theme-name`.

A change of cursor also writes `~/.icons/default/index.theme` and the Appearance part of
`~/.config/hypr/lituus.lua` (or `lituus.conf`).

In `settings.ini`, Lituus changes only those keys and keeps the rest of the file; with no file, it
makes one. Nothing goes to `config.toml`: the page reads what's in use each time it opens.
Changes made in quick succession are written one after the other, in the order you made them.
When a write fails, the others are still made, and the page says which failed, for example
"Couldn't set color-scheme through gsettings."

Hyprland's cursor changes at once. Apps that are already open may keep the old look until you
start them again.

There's no reset: to undo a change, choose the old theme, font or size again. Without the
Appearance part of Lituus's file, the cursor goes back to Hyprland's own when Hyprland restarts.
