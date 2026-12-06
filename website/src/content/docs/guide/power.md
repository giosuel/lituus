---
title: Power
description: The power profile, the battery and its charge limit, when the screens dim, lock and sleep (hypridle), what the lid and the power button do, and the batteries of mice and headsets.
---

The Power page reads the batteries from UPower, the profile from power-profiles-daemon, and how
systemd-logind handles the lid and the power button. Each is read on its own, so one that's
missing only affects its part. Without power-profiles-daemon, the profiles are greyed out and the
page says it isn't installed. Without UPower, the top of the page says "UPower isn't installed",
and there's no battery and no lid. What happens when you're idle is hypridle's, in
`~/.config/hypr/hypridle.conf`. On a desktop there's no **Battery** card and no lid; the rest
works on any computer.

The top of the page shows the battery's charge and what it's doing ("On battery · 3 h left",
"Plugged in, not charging", "Plugged in"), or "Plugged in" without a battery. Beside it are the profiles
power-profiles-daemon offers, such as **Power saver**, **Balanced** and **Performance**. When the
daemon holds performance back, the page says why: the laptop is on a lap, or it's hot.

![The Power page: the battery at 72 %, the power profile, the charge limit, the idle times, and what the lid and the power button do](../../../assets/screenshots/power.png)

## Battery

**Health** is what the battery holds when full now, against what it held new ("91 % · 52.1 of 57
Wh"). **Charge cycles** says "Not known" when the battery doesn't report them. When UPower says
the laptop can limit charging, **Limit charging to 80 %** turns that on or off. The percentage is
the one UPower reports; it isn't set here.

A laptop with two batteries (some ThinkPads) shows both together at the top, as UPower adds them
up, with each one's charge under it, since one drains before the other. The card has each one's
health and charge cycles, and the charge limit goes on or off for both.

## When idle

**Dim the screens**, **Lock**, **Turn the screens off** and **Suspend** each happen after a time
you choose, from 1 minute to 2 hours, or **Never**. **Dim the screens** is there only when the
computer has a backlight: it lowers it to 10 % with `brightnessctl`, and brings it back when you
return.

When hypridle isn't installed, the card says so, and its times and the Lock card are greyed out
until it is.

Lituus writes these to `hypridle.conf` (a new one if you have none), then starts hypridle again,
since it reads its file only when it starts.

A `hypridle.conf` from your dotfiles isn't changed: the card shows its times without letting you
change them. **Set up…** has a step for it, **Lituus manages hypridle.conf**: your file is kept as
`hypridle.conf.bak` (or `.bak.1` and on), and Lituus writes its own, which does what yours does.
Your own commands stay as they are (a listener that hibernates goes on hibernating, and its row
says **Hibernate**), and so do the listeners Lituus doesn't show, such as one that sends a
notification or turns off the keyboard's backlight, and `general`'s other options (comments
between them are left out). What you change on the page is written Lituus's way. To go
back, put the `.bak` copy back in its place.

## Lock

**Lock before suspending** locks the screen before the computer sleeps. **Lock screen** chooses
among the ones installed of hyprlock, swaylock and gtklock. Both are kept in `hypridle.conf` too.

With none of them installed, and no lock command of your own in `hypridle.conf`, nothing could
lock: the card says so, the **Lock** time and **Lock before suspending** are greyed out, the lid
doesn't offer **Lock**, and Lituus writes no lock to `hypridle.conf`.

## When the lid is closed

On a laptop, **On battery**, **Plugged in** and **With an external screen** each choose
**Suspend**, **Lock** or **Nothing**. Until you choose, the page shows what systemd-logind does now,
and Lituus writes nothing.

Your choices go to the `[power]` section of `~/.config/lituus/config.toml`, and a bind on the lid
switch goes to the Power part of Lituus's own file (`~/.config/hypr/lituus.lua`, or `lituus.conf`
with a `hyprland.conf`). The bind runs `lituus --lid`, which checks whether another screen is
connected and whether it's on battery, then suspends (`systemctl suspend`), locks
(`loginctl lock-session`) or does nothing. With **Nothing** in all three, there's no bind.

## When the power button is pressed

**Power button** chooses **Suspend**, **Power off** or **Nothing**: a bind on the power key that
runs `systemctl suspend` or `systemctl poweroff`. Both binds work on the lock screen too. Lituus
has Hyprland read its config again after each choice, so they apply at once.

They take effect only while your Hyprland config loads Lituus's file. Until it does, the page says
so, and **Set up…** adds the line ([Hyprland](/guide/hyprland/#lituuss-own-file)).

While systemd-logind still handles the lid or the power key itself, each card's footer says so.
Lituus doesn't change that: add `HandleLidSwitch=ignore`, `HandleLidSwitchExternalPower=ignore`
and `HandleLidSwitchDocked=ignore` (the lid) or `HandlePowerKey=ignore` (the button) under
`[Login]` in `/etc/systemd/logind.conf.d/lituus.conf`, then run
`sudo systemctl kill -s HUP systemd-logind` so it reads the file. Restarting logind would end
your session.

## Batteries

The batteries UPower knows besides the laptop's own: mice, keyboards, headsets and the like, each
with its charge and how it's connected (Bluetooth, a Logitech receiver, USB), or "Charging".
