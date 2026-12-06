---
title: Date & language
description: The time zone, the time from the internet or set by hand, and the language and formats, for the whole system through systemd.
---

The Date & language page talks to systemd over the system bus: systemd-timedated for the time
zone and the clock, systemd-timesyncd for the time from the internet, and systemd-localed for the
language and the formats. They come with systemd and start when asked. When timedated doesn't
answer, the page says **systemd-timedated isn't running**.

Everything on this page is the computer's, for every user, so every change asks for your password
through polkit. That needs a [polkit agent](/guide/hyprland/#a-polkit-agent) running. Without one,
the page starts with **No password prompt is running** and everything on it is greyed out.
Hyprland's agent is hyprpolkitagent; any other will do too, such as polkit-gnome, KDE's,
lxqt-policykit, soteria or COSMIC's. When the password isn't given, the page says "The
password wasn't given, so nothing changed."

The top of the page shows the time, the date and the time zone, and whether the clock is
"synced", "not synced yet" or "set by hand". The sidebar shows the time too, and it turns with
the minute. The page is read again each time it's opened, and when timedated or localed says
something changed, also when it was changed with `timedatectl` or `localectl`.

![The Date & language page: the time set automatically, the time zone, the language and formats with a preview](../../../assets/screenshots/date-language.png)

## Date and time

- **Set automatically**: the time from the internet, through systemd-timesyncd. Without
  timesyncd, the row says "systemd-timesyncd isn't installed" and the switch is greyed out.
- **Time zone**: opens the list of time zones (tzdata's, and UTC), each with its offset now
  ("UTC+1"). Search it for a city, a region or `UTC+1`. The row shows the zone's abbreviation and
  offset, and when the clocks change next ("CET, UTC+1; clocks go forward on 29 March"). systemd
  keeps the time zone as `/etc/localtime`.
- **Date** and **Time**: while **Set automatically** is on, they're only shown. Turn it off to
  type them: the date as `2026-11-25` (or `25.11.2026`), the time as `14:32`, then
  <kbd>Enter</kbd>. They're the date and time in the time zone above.

## Language and formats

- **Language**: menus and messages in apps. Lituus sets it as `LANG`.
- **Formats**: dates, times, numbers and money. Lituus sets `LC_TIME`, `LC_NUMERIC`,
  `LC_MONETARY`, `LC_MEASUREMENT` and `LC_PAPER` to the one you choose, or takes them out again
  when you choose the language's own. Other settings, such as `LC_MESSAGES`, stay as they are.

The lists have the locales generated on this computer (`localectl list-locales`), named with
iso-codes: a language as "English (United Kingdom)", formats as "Switzerland (German)". Without
iso-codes, they're listed as `en_GB.UTF-8`.

Below them, the formats in use show today's date, the time, a number (1234.56) and an amount of
money (12.50), so you can see what apps will write.

Apps use the language and the formats after your next login. localed keeps them in
`/etc/locale.conf`.

## Undoing a change

Lituus keeps no copy of the earlier settings: to undo a change, choose the earlier time zone,
language or formats again, or turn **Set automatically** back on.
