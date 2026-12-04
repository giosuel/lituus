#!/usr/bin/env bash
# Runs a command against a mock NetworkManager on a private bus, with the networks from the
# mockups (connected to "Lumen Home", a few others in range, an unplugged Ethernet port), a mock
# BlueZ with the mockups' Bluetooth devices (MOCK_BLUEZ=0 leaves it out), a mock hostnamed,
# timedated and localed (MOCK_POWER=1 adds UPower, power-profiles-daemon and logind, MOCK_AVAHI=1 a
# mock Avahi with two printers):
#   scripts/mock-nm.sh lituus-cli list
#   scripts/mock-nm.sh target/debug/lituus
# The command sees the mock as its system bus; the real one is never touched. Needs dbus-daemon
# and python-dbusmock ($LITUUS_PYTHON picks the interpreter that has it).
#
# The mock also has an AgentManager, so Lituus's secret agent registers, and a method that
# makes it ask for a password the way NetworkManager does when one is missing or wrong:
#   MOCK_NM_ADDRESS_FILE=/tmp/bus scripts/mock-nm.sh target/debug/lituus &
#   gdbus call --address "$(cat /tmp/bus)" -d org.freedesktop.NetworkManager \
#     -o /org/freedesktop/NetworkManager -m org.freedesktop.DBus.Mock.Test.AskForPassword 'Aster Café' 1
# (flags: 1 to ask, 3 to say the last password was wrong). The mock BlueZ asks Lituus's pairing
# agent the same way, with a method of the agent (RequestConfirmation, RequestPinCode, …) and its
# arguments after the device's address:
#   gdbus call --address "$(cat /tmp/bus)" -d org.bluez -o / \
#     -m org.freedesktop.DBus.Mock.Test.AskAgent RequestConfirmation 'AA:42:7C:11:9E:01' '[<uint32 482913>]'
set -euo pipefail
[ $# -gt 0 ] || { echo "usage: mock-nm.sh COMMAND [ARGS...]" >&2; exit 2; }
if [ -z "${MOCK_NM_INSIDE:-}" ]; then
  # A private bus that dbus-run-session removes again when the command exits. The command keeps
  # the real session bus (if any), so nothing it asks for (the desktop portal, say) starts there.
  MOCK_NM_INSIDE=1 MOCK_NM_SESSION="${DBUS_SESSION_BUS_ADDRESS:-}" exec dbus-run-session -- "$0" "$@"
fi
python="${LITUUS_PYTHON:-python3}"
"$python" -m dbusmock --session --template networkmanager >"${MOCK_NM_LOG:-/dev/null}" 2>&1 &
mock=$!
trap 'kill $mock 2>/dev/null' EXIT
for _ in $(seq 100); do
  gdbus introspect --session -d org.freedesktop.NetworkManager -o /org/freedesktop/NetworkManager >/dev/null 2>&1 && break
  sleep 0.05
done
call() { gdbus call --session -d org.freedesktop.NetworkManager -o /org/freedesktop/NetworkManager -m "org.freedesktop.DBus.Mock.$1" "${@:2}" | sed -n "s/^('\(.*\)',)$/\1/p"; }
psk=256 # NM_802_11_AP_SEC_KEY_MGMT_PSK, the only kind the mock knows
wifi=$(call AddWiFiDevice wlan0 wlp2s0 100)
home=$(call AddAccessPoint "$wifi" home5 "Lumen Home" 3C:A6:2F:11:8E:20 2 5180 866000 78 $psk)
call AddAccessPoint "$wifi" home24 "Lumen Home" 3C:A6:2F:11:8E:21 2 2437 144000 64 $psk >/dev/null
call AddAccessPoint "$wifi" cafe "Aster Café" 08:96:AD:3E:71:C2 2 2412 54000 61 $psk >/dev/null
call AddAccessPoint "$wifi" library "Bibliothek-Free" 0A:11:22:33:44:55 2 5200 300000 40 0 >/dev/null
call AddAccessPoint "$wifi" neighbour "Nachbar_5G" 7E:22:41:90:0B:13 2 5745 400000 22 $psk >/dev/null
connection=$(call AddWiFiConnection "$wifi" home "Lumen Home" wpa-psk)
call AddActiveConnection "['$wifi']" "$connection" "$home" home 2 >/dev/null
call AddEthernetDevice eth0 enp3s0 20 >/dev/null
gdbus call --session -d org.freedesktop.NetworkManager -o /org/freedesktop/NetworkManager -m org.freedesktop.DBus.Mock.AddObject \
  /org/freedesktop/NetworkManager/AgentManager org.freedesktop.NetworkManager.AgentManager '@a{sv} {}' \
  "[('RegisterWithCapabilities', 'su', '', ''), ('Unregister', '', '', '')]" >/dev/null
# AskForPassword(ssid, flags): calls GetSecrets on whichever bus name serves the agent.
ask='
import dbus
for name in self.connection.list_names():
    if not name.startswith(":") or name == self.connection.get_unique_name():
        continue
    try:
        agent = self.connection.get_object(name, "/org/freedesktop/NetworkManager/SecretAgent", introspect=False)
        dbus.Interface(agent, "org.freedesktop.DBus.Introspectable").Introspect(timeout=1)
    except dbus.exceptions.DBusException:
        continue
    settings = {
        "connection": {"id": args[0], "uuid": "mock-" + args[0], "type": "802-11-wireless"},
        "802-11-wireless": {"ssid": dbus.ByteArray(args[0].encode())},
        "802-11-wireless-security": {"key-mgmt": "wpa-psk", "psk-flags": dbus.UInt32(1)},
    }
    agent.GetSecrets(dbus.Dictionary(settings, signature="sa{sv}"), dbus.ObjectPath("/org/freedesktop/NetworkManager/Settings/99"),
        "802-11-wireless-security", dbus.Array([], signature="s"), dbus.UInt32(args[1]),
        dbus_interface="org.freedesktop.NetworkManager.SecretAgent", timeout=180,
        reply_handler=lambda s, self=self: self.log("agent answered " + str(dict(s))),
        error_handler=lambda e, self=self: self.log("agent refused: " + e.get_dbus_name()))
'
gdbus call --session -d org.freedesktop.NetworkManager -o /org/freedesktop/NetworkManager -m org.freedesktop.DBus.Mock.AddMethod \
  org.freedesktop.DBus.Mock.Test AskForPassword su '' "$ask" >/dev/null
if [ "${MOCK_BLUEZ:-1}" != 0 ]; then
  "$python" -m dbusmock --session --template bluez5 >>"${MOCK_NM_LOG:-/dev/null}" 2>&1 &
  bluez=$!
  trap 'kill $mock $bluez 2>/dev/null' EXIT
  for _ in $(seq 100); do
    gdbus introspect --session -d org.bluez -o / >/dev/null 2>&1 && break
    sleep 0.05
  done
  bz() { gdbus call --session -d org.bluez -o "$1" -m "$2" "${@:3}" | sed -n "s/^('\(.*\)',)$/\1/p"; }
  bz / org.bluez.Mock.AddAdapter hci0 thinkpad-x1 >/dev/null
  # The mock's StartDiscovery needs a filter set first; BlueZ's doesn't.
  bz /org/bluez/hci0 org.bluez.Adapter1.SetDiscoveryFilter '{}' >/dev/null
  # The mock's Connect and Disconnect don't change Connected; these do.
  connect='self.UpdateProperties("org.bluez.Device1", {"Connected": dbus.Boolean(True)})'
  disconnect='self.UpdateProperties("org.bluez.Device1", {"Connected": dbus.Boolean(False)})'
  # device ADDRESS NAME ICON PAIRED CONNECTED RSSI BATTERY UUIDS
  device() {
    local path
    path=$(bz / org.bluez.Mock.AddDevice hci0 "$1" "$2")
    gdbus call --session -d org.bluez -o "$path" -m org.freedesktop.DBus.Mock.UpdateProperties org.bluez.Device1 \
      "{'Icon': <'$3'>, 'Paired': <$4>, 'Connected': <$5>, 'RSSI': <int16 $6>, 'UUIDs': <@as [$8]>}" >/dev/null
    [ "$7" != - ] && gdbus call --session -d org.bluez -o "$path" -m org.freedesktop.DBus.Mock.AddProperties \
      org.bluez.Battery1 "{'Percentage': <byte $7>}" >/dev/null
    gdbus call --session -d org.bluez -o "$path" -m org.freedesktop.DBus.Mock.AddMethod org.bluez.Device1 Connect '' '' "$connect" >/dev/null
    gdbus call --session -d org.bluez -o "$path" -m org.freedesktop.DBus.Mock.AddMethod org.bluez.Device1 Disconnect '' '' "$disconnect" >/dev/null
  }
  u() { printf "'0000%s-0000-1000-8000-00805f9b34fb'," "$@" | sed 's/,$//'; }
  device AA:42:7C:11:9E:01 "Sony WH-1000XM5" audio-headphones true true -60 82 "$(u 110b 111e 110e 180f)"
  device AA:42:7C:11:9E:02 "MX Master 3S" input-mouse true true -55 64 "$(u 1812 180f)"
  device AA:42:7C:11:9E:03 "Pixel 8" phone true false -65 - "$(u 1116 1105 110a 111f 112f)"
  device AA:42:7C:11:9E:04 "JBL Flip 6" audio-card true false -70 - "$(u 110b 110e)"
  device D4:3A:7F:21:C8:05 "MX Keys S" input-keyboard false false -58 - "$(u 1812 180f 180a)"
  device 3C:28:6D:9A:44:E1 "Pixel 7a" phone false false -72 - "$(u 1116 1105 110a 111f)"
  device 00:1E:7C:4F:2A:10 "CARKIT-4F2A" audio-card false false -84 - "$(u 110b 111f)"
  # AskAgent(method, address, arguments): calls the pairing agent as BlueZ does.
  ask_agent='
import dbus
path = "/org/bluez/hci0/dev_" + args[1].replace(":", "_")
for name in self.connection.list_names():
    if not name.startswith(":") or name == self.connection.get_unique_name():
        continue
    try:
        agent = self.connection.get_object(name, "/ch/giosuel/Lituus/BluetoothAgent", introspect=False)
        dbus.Interface(agent, "org.freedesktop.DBus.Introspectable").Introspect(timeout=1)
    except dbus.exceptions.DBusException:
        continue
    # The arguments arrive as variants; type(a)(a) unwraps them, so they go out as u, q or s.
    agent.get_dbus_method(args[0], "org.bluez.Agent1")(dbus.ObjectPath(path), *[type(a)(a) for a in args[2]], timeout=180,
        reply_handler=lambda *r, self=self: self.log("agent answered " + str(r)),
        error_handler=lambda e, self=self: self.log("agent refused: " + e.get_dbus_name()))
'
  gdbus call --session -d org.bluez -o / -m org.freedesktop.DBus.Mock.AddMethod \
    org.freedesktop.DBus.Mock.Test AskAgent ssav '' "$ask_agent" >/dev/null
fi
# A systemd-hostnamed that keeps the names it's given (MOCK_HOSTNAMED=0 leaves it out), for
# renaming the computer on the System page.
if [ "${MOCK_HOSTNAMED:-1}" != 0 ]; then
  "$python" -m dbusmock --session org.freedesktop.hostname1 /org/freedesktop/hostname1 org.freedesktop.hostname1 \
    >>"${MOCK_NM_LOG:-/dev/null}" 2>&1 &
  hostnamed=$!
  trap 'kill $mock ${bluez:-} $hostnamed 2>/dev/null' EXIT
  for _ in $(seq 100); do
    gdbus introspect --session -d org.freedesktop.hostname1 -o /org/freedesktop/hostname1 >/dev/null 2>&1 && break
    sleep 0.05
  done
  hn() { gdbus call --session -d org.freedesktop.hostname1 -o /org/freedesktop/hostname1 -m "$@" >/dev/null; }
  hn org.freedesktop.DBus.Mock.AddProperties org.freedesktop.hostname1 \
    "{'Hostname': <'thinkpad-x1'>, 'StaticHostname': <'thinkpad-x1'>, 'PrettyHostname': <''>}"
  hn org.freedesktop.DBus.Mock.AddMethod org.freedesktop.hostname1 SetStaticHostname sb '' \
    'self.UpdateProperties("org.freedesktop.hostname1", {"StaticHostname": args[0], "Hostname": args[0]})'
  hn org.freedesktop.DBus.Mock.AddMethod org.freedesktop.hostname1 SetPrettyHostname sb '' \
    'self.UpdateProperties("org.freedesktop.hostname1", {"PrettyHostname": args[0]})'
fi
# systemd-timedated (python-dbusmock's template) and a localed that keeps the locale it's given
# (MOCK_DATE=0 leaves them out), for Date & language.
if [ "${MOCK_DATE:-1}" != 0 ]; then
  "$python" -m dbusmock --session --template timedated -p '{"Timezone": "Europe/Zurich"}' \
    >>"${MOCK_NM_LOG:-/dev/null}" 2>&1 &
  timedated=$!
  "$python" -m dbusmock --session org.freedesktop.locale1 /org/freedesktop/locale1 org.freedesktop.locale1 \
    >>"${MOCK_NM_LOG:-/dev/null}" 2>&1 &
  localed=$!
  trap 'kill $mock ${bluez:-} ${hostnamed:-} $timedated $localed 2>/dev/null' EXIT
  for _ in $(seq 100); do
    gdbus introspect --session -d org.freedesktop.locale1 -o /org/freedesktop/locale1 >/dev/null 2>&1 \
      && gdbus introspect --session -d org.freedesktop.timedate1 -o /org/freedesktop/timedate1 >/dev/null 2>&1 && break
    sleep 0.05
  done
  lc() { gdbus call --session -d org.freedesktop.locale1 -o /org/freedesktop/locale1 -m "$@" >/dev/null; }
  lc org.freedesktop.DBus.Mock.AddProperties org.freedesktop.locale1 "{'Locale': <['LANG=en_US.UTF-8']>}"
  lc org.freedesktop.DBus.Mock.AddMethod org.freedesktop.locale1 SetLocale asb '' \
    'self.UpdateProperties("org.freedesktop.locale1", {"Locale": dbus.Array(args[0], signature="s")})'
fi
# MOCK_AVAHI=1: a mock Avahi with two printers on the "network" (the Printers page's Add dialog):
# a driverless Canon and an old laser that needs a driver.
if [ "${MOCK_AVAHI:-0}" = 1 ]; then
  "$python" -m dbusmock --session org.freedesktop.Avahi / org.freedesktop.Avahi.Server >>"${MOCK_NM_LOG:-/dev/null}" 2>&1 &
  avahi=$!
  trap 'kill $mock ${bluez:-} ${hostnamed:-} ${timedated:-} ${localed:-} $avahi 2>/dev/null' EXIT
  for _ in $(seq 100); do
    gdbus introspect --session -d org.freedesktop.Avahi -o / >/dev/null 2>&1 && break
    sleep 0.05
  done
  "$python" - <<'PY'
import dbus
bus = dbus.SessionBus()
mock = dbus.Interface(bus.get_object("org.freedesktop.Avahi", "/"), "org.freedesktop.DBus.Mock")
item = "self.EmitSignal('org.freedesktop.Avahi.ServiceBrowser', 'ItemNew', 'iisssu', [2, 0, %r, '_ipp._tcp', 'local', dbus.UInt32(0)])"
start = "if self.__dbus_object_path__ == '/b/ipp':\n    " + "\n    ".join(item % n for n in ["Canon TS5300 series", "Old Laser"]) + \
    "\nself.EmitSignal('org.freedesktop.Avahi.ServiceBrowser', 'AllForNow', '', [])"
for path in ["/b/ipp", "/b/ipps"]:
    mock.AddObject(path, "org.freedesktop.Avahi.ServiceBrowser", {}, [("Start", "", "", start)])
mock.AddMethod("org.freedesktop.Avahi.Server", "ServiceBrowserPrepare", "iissu", "o",
               "ret = dbus.ObjectPath('/b/ipp' if args[2] == '_ipp._tcp' else '/b/ipps')")
mock.AddMethod("org.freedesktop.Avahi.Server", "ResolveService", "iisssiu", "iissssisqaayu",
               "txt = [b'ty=Canon TS5300 series', b'URF=V1.4', b'UUID=c1'] if args[2].startswith('Canon') else [b'ty=Old Laser', b'pdl=application/postscript']\n"
               "ret = (args[0], args[1], args[2], args[3], args[4], args[2].split()[0].lower() + '.local', 0, '192.168.1.50', dbus.UInt16(631), "
               "[dbus.ByteArray(t) for t in txt], dbus.UInt32(0))")
PY
fi
# MOCK_POWER=1: UPower with a laptop's battery and a mouse's, power-profiles-daemon, and logind's
# lid and power-button handling, for the Power page (scripts/screenshots/shoot.sh).
if [ "${MOCK_POWER:-0}" = 1 ]; then
  power=""
  for template in upower power_profiles_daemon logind; do
    "$python" -m dbusmock --session --template "$template" >>"${MOCK_NM_LOG:-/dev/null}" 2>&1 &
    power="$power $!"
  done
  trap 'kill $mock ${bluez:-} ${hostnamed:-} ${timedated:-} ${localed:-} ${avahi:-} $power 2>/dev/null' EXIT
  for name in org.freedesktop.UPower net.hadess.PowerProfiles org.freedesktop.login1; do
    for _ in $(seq 100); do
      gdbus call --session -d org.freedesktop.DBus -o /org/freedesktop/DBus -m org.freedesktop.DBus.NameHasOwner "$name" \
        2>/dev/null | grep -q true && break
      sleep 0.05
    done
  done
  "$python" - <<'PY'
import dbus
bus = dbus.SessionBus()
mock = "org.freedesktop.DBus.Mock"
upower = dbus.Interface(bus.get_object("org.freedesktop.UPower", "/org/freedesktop/UPower"), mock)


def props(path, values):
    """The template's own properties through SetDeviceProperties, newer ones added to the object."""
    device = dbus.Interface(bus.get_object("org.freedesktop.UPower", path), mock)
    for name, value in values.items():
        try:
            device.AddProperty("org.freedesktop.UPower.Device", name, value)
        except dbus.DBusException:
            upower.SetDeviceProperties(dbus.ObjectPath(path), {name: value})


battery = upower.AddDischargingBattery("mock_BAT0", "5B11F3", 72.0, dbus.Int64(13200))
props(battery, {"NativePath": "BAT0", "EnergyFull": 52.1, "EnergyFullDesign": 57.0, "ChargeCycles": dbus.Int32(312),
                "ChargeThresholdSupported": True, "ChargeThresholdEnabled": True, "ChargeEndThreshold": dbus.UInt32(80)})
mouse = upower.AddDischargingBattery("mock_mouse", "MX Master 3S", 64.0, dbus.Int64(0))
props(mouse, {"Type": dbus.UInt32(5), "PowerSupply": False, "NativePath": "hidpp_battery_0"})
logind = dbus.Interface(bus.get_object("org.freedesktop.login1", "/org/freedesktop/login1"), mock)
for name, value in [("HandleLidSwitch", "suspend"), ("HandleLidSwitchExternalPower", "suspend"),
                    ("HandleLidSwitchDocked", "ignore"), ("HandlePowerKey", "poweroff")]:
    logind.AddProperty("org.freedesktop.login1.Manager", name, value)
PY
fi
mock_bus="$DBUS_SESSION_BUS_ADDRESS"
[ -n "${MOCK_NM_ADDRESS_FILE:-}" ] && echo "$mock_bus" > "$MOCK_NM_ADDRESS_FILE"
if [ -n "$MOCK_NM_SESSION" ]; then export DBUS_SESSION_BUS_ADDRESS="$MOCK_NM_SESSION"; else unset DBUS_SESSION_BUS_ADDRESS; fi
DBUS_SYSTEM_BUS_ADDRESS="$mock_bus" "$@"
