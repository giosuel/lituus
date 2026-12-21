---
title: Hyprland
description: Window rules and keybinds, starting Lituus at login, the file Lituus writes to Hyprland's config folder, Set up…, and the polkit agent.
---

Lituus's window has the class (Wayland app ID) `ch.giosuel.Lituus`, so window rules can match
it. It's a normal window rather than a popup, so you decide where it goes. Ready-made files are in
the repository's [`extras/`](https://github.com/giosuel/lituus/tree/main/extras) folder.

## Lituus's own file

Displays, Keyboard, Mouse & touchpad and Shortcuts keep what you change in a file of Lituus's own,
next to your config, and never edit your config. So do [Power](/guide/power/) (the lid and the
power button), [Appearance](/guide/appearance/#where-the-cursor-goes) (the cursor) and
[Accessibility](/guide/accessibility/#lituuss-own-file) (Qt's text size, animations, the zoom and
its keys):

- With `hyprland.lua` (Hyprland 0.55 and newer), the file is `~/.config/hypr/lituus.lua`, and the
  line that loads it is `require("lituus")`.
- With `hyprland.conf`, the file is `~/.config/hypr/lituus.conf`, and the line that loads it is
  `source = ~/.config/hypr/lituus.conf`.

Each page writes only its own part of the file. The line goes at the end of your config, after
your own settings and shortcuts, so Lituus's come last: a shortcut changed on the Shortcuts page
only takes effect when Lituus's file loads after the bind it replaces. A monitor, input setting or
shortcut that your config sets again later (further down, or in a file it loads after Lituus's)
wins over Lituus's at every start; Displays, Keyboard, Mouse & touchpad and Shortcuts then name
that line.

Until your config has the line, those pages say **Your Hyprland config doesn't load Lituus's file
yet**: what you change applies at once, but is lost when Hyprland restarts. **Set up…** on that
notice adds the line for you. It shows the line and the file first, keeps a copy of your config as
`hyprland.lua.bak` (or `.bak.1` and on, if that name is taken), adds the line at the end, and has
Hyprland reload. A config that's a link into your dotfiles stays a link. This is the only time
Lituus writes to your config, and only after you confirm.

When you move from `hyprland.conf` to `hyprland.lua`, Lituus carries its settings over the next
time it starts: each page's part of `lituus.conf` is written to `lituus.lua` the way that page
writes it for Lua, and `lituus.conf` is kept as `lituus.conf.bak`. Each page says what came over.
A part with lines Lituus didn't write (changed by hand) isn't carried over: it stays in
`lituus.conf`, and its page says to set it again. Your new `hyprland.lua` still needs the line
`require("lituus")`; **Set up…** adds it.

**Set up…** also offers to start Lituus when you log in, on by default: the line goes into
Lituus's own file, so this step needs the first one, and is greyed out while that one is off. It's
the same as **Start at login** in [Settings › General](/guide/settings/#general), where you turn it
off again.

Once your config loads Lituus's file, three keys from [Accessibility](/guide/accessibility/#the-keys)
work too, whether you use that page or not: <kbd>Super</kbd> <kbd>=</kbd> and
<kbd>Super</kbd> <kbd>-</kbd> zoom in and out, and <kbd>Super</kbd> <kbd>Alt</kbd> <kbd>S</kbd>
turns the screen reader on and off. **Set up…** says so before it adds the line. Each has a switch
on Accessibility: turned off, Lituus's file doesn't bind it, and the key is yours. When your own
config uses one of them too, its row there says where (both would run), and so does Shortcuts,
which lists the three as Lituus's.

The binds Lituus writes run `lituus` when that's the one on your `PATH`, as packages put it, and
otherwise Lituus where it is, such as an AppImage in your downloads; they follow it when it moves.
Your own keybinds need `lituus` on your `PATH`: see [Installing](/install/#appimage).

## Without Hyprland

Displays, Keyboard, Mouse & touchpad and Shortcuts work through Hyprland. When it isn't running
(on another desktop, say), they're greyed out in the sidebar, and a tooltip says why.

Other pages stay open, but some of their settings work only on Hyprland:

- **Night light**: hyprsunset runs only on Hyprland.
- **Power**: what the lid and the power button do (they're Hyprland binds).
- **Appearance**: the cursor for Hyprland itself; apps still get theirs.
- **Accessibility**: the zoom and its keys, and Reduce motion's animations.
- **Wallpaper**: hyprpaper is found through Hyprland; awww works on other Wayland desktops too.

Network, Bluetooth, Sound, Printers, Apps, Default apps, System and Date & language work on any
desktop.

## The Lua config (Hyprland 0.55 and newer)

```lua
-- ~/.config/hypr/hyprland.lua
local lituus = [[^(ch\.giosuel\.Lituus)$]]

hl.window_rule({
    match = { class = lituus, title = "^(Lituus)$" },
    float = true,
    size = "1200 760",
    center = true,
})

hl.bind("SUPER + N", hl.dsp.exec_cmd("lituus"))
hl.bind("SUPER + SHIFT + N", hl.dsp.exec_cmd("lituus --quick"))
hl.bind("XF86WLAN", hl.dsp.exec_cmd("lituus --toggle-wifi"))

-- At the very end: what Lituus's pages set for Hyprland.
require("lituus")
```

The quick popup needs no rule: Lituus sets its own, which opens it under the tray icon you
clicked, next to the bar, wherever the bar is. Opened with a key, it goes in the corner by the
bar. It lines up with your windows' outer gap (`gaps_out`).

## hyprland.conf

```ini
# ~/.config/hypr/hyprland.conf, Hyprland 0.53 and newer
windowrule = float on, match:class ^(ch\.giosuel\.Lituus)$, match:title ^(Lituus)$
windowrule = size 1200 760, match:class ^(ch\.giosuel\.Lituus)$, match:title ^(Lituus)$
windowrule = center on, match:class ^(ch\.giosuel\.Lituus)$, match:title ^(Lituus)$
windowrule = float on, match:class ^(ch\.giosuel\.Lituus)$, match:title ^(Lituus quick)$
windowrule = pin on, match:class ^(ch\.giosuel\.Lituus)$, match:title ^(Lituus quick)$
windowrule = move (monitor_w-window_w-12) 52, match:class ^(ch\.giosuel\.Lituus)$, match:title ^(Lituus quick)$

bind = SUPER, N, exec, lituus
bind = SUPER SHIFT, N, exec, lituus --quick
bind = , XF86WLAN, exec, lituus --toggle-wifi

# At the very end: what Lituus's pages set for Hyprland.
source = ~/.config/hypr/lituus.conf
```

These keys run `lituus` with Hyprland's `PATH`, the one it got at login. If `lituus` isn't on
it, write its full path (`~/.local/bin/lituus` after the install script). The keys Lituus
writes itself use the full path when they have to.

Lituus can't set the quick popup's rule live with hyprland.conf, so the last three rules place
it: in the top right corner under the bar. To open it at the pointer instead, use
`move (cursor_x-(window_w*0.5)) (cursor_y+12)`.

On Hyprland 0.48 to 0.52 the rules are written the other way round, for example
`windowrule = float, class:^(ch\.giosuel\.Lituus)$, title:^(Lituus)$` (all of them are in `extras/hyprland.conf`); before 0.48 they're `windowrulev2`.

## Why start it in the background

**Start at login**, in [Settings › General](/guide/settings/#general) or as a step of **Set up…**,
starts Lituus with `lituus --background` from Lituus's own file, so your config doesn't need a line
for it. If you'd rather keep that in your own config, `exec-once = lituus --background` (with Lua,
`hl.exec_cmd("lituus --background")` in `hl.on("hyprland.start", function() … end)`) does the
same, and Settings then says where it is.

`lituus --background` starts Lituus without a window, and it keeps running when you close the
window. That matters for a few things that happen while no window is open:

- Passwords you keep "for me only" are in your keyring, and NetworkManager asks Lituus for them
  whenever it connects, including right after you log in.
- Display profiles that switch by themselves do so when you plug monitors in.
- With awww, the wallpaper slideshow is run by Lituus.
- Night light's sunset and sunrise move a little every day, and Lituus writes the new times.
- A device that sends a file or asks to pair brings the window up, so you can answer.

Running `lituus` (from the keybind) opens the window of the one that's already running. See
[The window](/guide/window/) for the tray icon and the quick popup.

## A polkit agent

NetworkManager asks polkit before changing connections that are shared with all users, and
renaming the computer on the System page asks too, as does every change on the
[Date & language](/guide/date-language/) page, and changing printers when you aren't CUPS's
admin ([Printers](/guide/printers/#who-can-change-printers)). On Hyprland that needs a polkit agent running,
for example:

```ini
exec-once = systemctl --user start hyprpolkitagent
```

Connections stored only for your user don't need it. When an action does, Lituus says so
instead of failing silently.
