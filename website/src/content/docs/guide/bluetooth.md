---
title: Bluetooth
description: Pairing and connecting devices through BlueZ, headset audio, sending and receiving files, and a phone's internet.
---

The Bluetooth page drives BlueZ, so `bluetoothctl` keeps working alongside it. It needs the
Bluetooth service running; when it isn't, the page says so and gives the command that starts it
(`sudo systemctl enable --now bluetooth`).

![The Bluetooth page: your devices with their batteries, the devices nearby, and a mouse's details](../../../assets/screenshots/bluetooth.png)

## Pairing and connecting

The page looks for devices nearby while it's open, and stops when you leave it. Pairing says first how the device pairs: both screens show a code to compare, you type a
code on a keyboard, an older device takes a fixed PIN, or there's no code at all (put headphones
in pairing mode first).

A paired device's details have **Connect** or **Disconnect**, its battery level while it's
connected, a new name for it, and **Forget**. **Trusted** lets it connect and use its services
without asking; **Blocked** refuses every connection from it.

## Audio

A connected headset or speaker shows a choice between **High quality** (A2DP), **Headset** (HFP,
with its microphone on) and **Off**, as far as it offers them. That choice is PipeWire's, so it needs PipeWire's
PulseAudio service (`pipewire-pulse`); it's the card's profile on the Sound page, and a change made
there or in another app shows here too. Volumes and outputs are on the [Sound](/guide/sound/) page.

## Files

**Send files…** on a device that takes files connects to it and sends them, with their progress;
**Cancel** stops it, also while it's still connecting. When a paired device
sends you a file, Lituus asks whether to accept it, and saves it in your Downloads folder. Files from
devices that aren't paired with this computer are refused. **Always accept files from** that device
skips the question next time, for files up to 1 GB; a file whose size the device doesn't give is
still asked about, and one that comes larger than the device said is stopped. It's also a switch
in the device's details,
**Always accept files**, to turn it on or off there; forgetting the device turns it off. Files go
through BlueZ's `obexd` (part of `bluez` on Arch, `bluez-obexd` on Debian and Ubuntu); without it,
**Send files…** and **Always accept files** are greyed out, and the page updates by itself once
it's installed.

## A phone's internet

For a phone that shares its connection over Bluetooth, **Use the phone's internet** connects to it
through NetworkManager. Turn on Bluetooth tethering on the phone and connect it first.

## The adapter

The gear at the top, beside the **Bluetooth** switch, opens the adapter's settings: its name (what
other devices see when they look for this computer), **Visible** (whether they can find it now,
with the time it has left) and **Visible for** (3 minutes, or always), and whether new devices can
ask to pair. They apply when you press **Save**. The command palette's **Visible to other devices**
switch does the same as Visible. With airplane mode or a hardware switch blocking
the radio, the page offers to unblock it.
