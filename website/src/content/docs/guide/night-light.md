---
title: Night light
description: Warmer screens at night through hyprsunset, from sunset to sunrise, at fixed times or all the time, and how warm.
---

The Night light page warms the screens through Hyprland's **hyprsunset**. When it isn't
installed, the page says **hyprsunset isn't installed** and its settings are greyed out. Install it
with your package manager, and the page updates by itself. Lituus never installs it itself.

When hyprsunset is installed but not running, Lituus starts it, as Hyprland's `exec` does: when
Lituus starts with Night light on, and with each change on the page. If it quits at once, the
page says **hyprsunset didn't keep running** and suggests starting it in a terminal (`hyprsunset`)
to see why.

The top of the page says what Night light does now ("On until 07:12", "Off until 17:07", or "On"
when it's on all the time), with the temperature. The **Night light** switch next to it turns it
on and off.

![The Night light page: on until sunrise at 4000 K, the colour, and the schedule from the time zone's sunset and sunrise](../../../assets/screenshots/night-light.png)

## Colour

**Temperature** goes from **Daylight** (6500 K) on the left to **Warmer** (2500 K) on the right,
in steps of 100 K; it starts at 4000 K. Moving it shows the colour for a few seconds, also by day
or with Night light off, and then the screens go back to what the schedule has them show.

## Schedule

**Turn on** has three choices:

- **Sunset to sunrise**: on from sunset until sunrise where you are. **Location** is
  **From time zone** (your time zone's main city, from tzdata's
  `/usr/share/zoneinfo/zone.tab`, such as "Europe/Zurich · 47.4° N, 8.5° E") or **Manual**:
  a **Latitude and longitude** in degrees, south and west below zero (up to 90° and 180°). The
  line under the title names the place the times are for. The time zone is the one in
  `TZ`, else the one `/etc/localtime` points to; it's changed on
  [Date & language](/guide/date-language/). A zone with no place (UTC) says "The time zone has no
  place: choose Manual to enter one".
- **Fixed times**: **From** and **To**, typed as `21:00` and `07:00` (the defaults). A **To**
  earlier than **From** goes over midnight.
- **All the time**: on day and night. The schedule you had stays, for when you choose it again.

A typed value takes effect on <kbd>Enter</kbd> or when you leave the field.

**Tonight** shows when it turns on and off today. Where the sun doesn't set or rise that day, it
says so, and Night light stays off.

Sunset and sunrise move a little every day. Lituus writes the new times while it runs (in the
tray, or with `lituus --background`; see
[Why start it in the background](/guide/hyprland/#why-start-it-in-the-background)).

## What Lituus writes

hyprsunset reads its schedule from `~/.config/hypr/hyprsunset.conf` when it starts. Lituus writes
that file with each change: one profile at the time it turns on, with the temperature, and one at
the time it turns off, with the screens' own colours. All the time is one profile with the
temperature; off is one profile with the screens' own colours all day. The first line says Lituus
wrote the file. When you have one of your own, Lituus first copies it to `hyprsunset.conf.bak` (or
`.bak.1` and on, if that name is taken).

Since hyprsunset reads the file only when it starts, Lituus starts it again after a change
(through `systemctl --user` when hyprsunset runs as a service). That shows the screens' own colours
for a moment, so when they're warm before and after the change, Lituus changes the colour at once
through `hyprctl hyprsunset`, and starts hyprsunset again later, when it can't be seen, or when
Lituus quits.

Night light doesn't use [Lituus's own Hyprland file](/guide/hyprland/#lituuss-own-file), so it
needs no **Set up…**. The page's choices are kept in the `[night_light]` section of
`~/.config/lituus/config.toml`.

## In the quick popup

While hyprsunset is installed, the [quick popup](/guide/window/#the-tray-icon-and-the-quick-popup)
has a **Night light** row above **Airplane mode**: what it does now and the temperature ("On until
07:12 · 4000 K"), and a switch that does what the page's does.
