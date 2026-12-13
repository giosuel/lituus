---
title: Accessibility
description: Larger text, high contrast, less motion and the cursor size; Hyprland's zoom with its keys; and the Orca screen reader.
---

The Accessibility page has three cards: **Seeing**, **Zoom** and **Screen reader**. Text size, high
contrast and the apps' animations go to gsettings, which GTK and the other apps that read GNOME's
keys follow. Qt's text size, Hyprland's animations, the zoom and the page's keys go to Lituus's own
file (see [Hyprland](/guide/hyprland/#lituuss-own-file)). The top of the page shows the zoom in
use, what's turned on, and whether the screen reader is on.

Without gsettings, **Text size** and **High contrast** are greyed out, and **Reduce motion** turns
off only Hyprland's animations. Until your config loads Lituus's file, the page says **Your Hyprland
config doesn't load Lituus's file yet**: "Reduce motion, the zoom and their keys are lost when
Hyprland restarts." **Set up…** adds the line that loads it.

![The Accessibility page: text size, high contrast, less motion and the cursor size, Hyprland's zoom, and the screen reader](../../../assets/screenshots/accessibility.png)

## Seeing

- **Text size**: 100 % to 200 %, for GTK and Qt apps' text, without changing the screens' scale.
  GTK apps get it as gsettings' `text-scaling-factor` (`1.25` for 125 %). For Qt apps, Lituus sets
  `QT_FONT_DPI` in its file (`120` for 125 %), which Qt apps read when they start; at 100 % the
  line is left out.
- **High contrast**: GTK apps' high-contrast style, gsettings' `high-contrast` in
  `org.gnome.desktop.a11y.interface`.
- **Reduce motion**: turns off Hyprland's animations, at once and in Lituus's file, and apps' own,
  through gsettings' `enable-animations`. Turned off again, it turns Hyprland's animations back on.
- **Cursor size**: the same setting as on [Appearance](/guide/appearance/#where-the-cursor-goes),
  which says where it goes.

Repeat keys and their speed are on [Input › Keyboard](/guide/input/#keyboard). Hyprland has no
sticky or slow keys.

## Zoom

**Zoom** magnifies the screen around the pointer, from 1× to 4×, with Hyprland's cursor zoom
(`cursor:zoom_factor`). It changes as you drag the slider, and is saved a moment after you stop.

**Zoom in** (<kbd>Super</kbd> <kbd>=</kbd>) and **Zoom out** (<kbd>Super</kbd> <kbd>-</kbd>) change
it by 0.5 a press, from anywhere; they run `lituus --zoom in` and `lituus --zoom out`. A zoom from
the keys isn't saved: when Hyprland restarts, it's back to the one set on the page.

## Screen reader

**Screen reader** starts or stops Orca, which reads out apps that support it: GTK, Qt, Firefox.
Lituus starts it the way Hyprland starts programs, so it keeps running when Lituus closes, and
sets gsettings' `screen-reader-enabled` (in `org.gnome.desktop.a11y.applications`), which apps
read to know a screen reader is on. **Turn on and off** is the key that does the same from
anywhere: <kbd>Super</kbd> <kbd>Alt</kbd> <kbd>S</kbd>, which runs `lituus --screen-reader`.
Lituus doesn't start Orca when you log in.

When Orca isn't installed (no `orca` on your `PATH`), the card says "Orca isn't installed." and its
switch and key are greyed out. Lituus doesn't install it for you. The page checks again each time
you open it.

## The keys

The three keys (**Zoom in**, **Zoom out** and the screen reader's **Turn on and off**) are
Lituus's, in its own file, and come with it once your Hyprland config loads that file, whether you
use this page or not. Each has a switch beside it: turned off, Lituus's file doesn't bind that key,
and it's yours to use for something else. When your own config uses one of the keys too, its row
says where ("Your config uses Super = too: hyprland.lua, line 212"): both would run, so turn one of
them off. [Shortcuts](/guide/input/#shortcuts) lists the three as Lituus's, each with its switch,
which works as here.

## Lituus's own file

The page's part of `~/.config/hypr/lituus.lua`, with 125 % text, Reduce motion and a 1.5× zoom:

```lua
-- Written by Lituus (Accessibility). Change it in Lituus: text size, motion, zoom and the screen reader.
hl.env("QT_FONT_DPI", "120")
hl.config({ animations = { enabled = false } })
hl.config({ cursor = { zoom_factor = 1.5 } })
hl.bind("SUPER + equal", hl.dsp.exec_cmd("lituus --zoom in"))
hl.bind("SUPER + minus", hl.dsp.exec_cmd("lituus --zoom out"))
hl.bind("SUPER + ALT + S", hl.dsp.exec_cmd("lituus --screen-reader"))
```

In `lituus.conf` they're `env = QT_FONT_DPI,120`, `animations:enabled = false`,
`cursor:zoom_factor = 1.5` and `bind = SUPER, equal, exec, lituus --zoom in`. Lituus writes the
part as soon as your Hyprland config loads Lituus's file, so the keys work from then on, and again
each time you change the text size, high contrast, reduce motion, the zoom or a key's switch. A key
turned off has no line.

The choices are also kept in the `[accessibility]` section of `~/.config/lituus/config.toml`
(`text`, `contrast`, `reduce_motion`, `zoom`, and `zoom_in_key`, `zoom_out_key` and `reader_key`
for the keys). When the page opens, it shows what gsettings and Hyprland have now, so a change made
elsewhere shows up.

To undo, set things back: 100 %, the switches off, 1×. The part then has only the keys that are
on.
