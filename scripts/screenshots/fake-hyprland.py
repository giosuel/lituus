#!/usr/bin/env python3
"""A stand-in Hyprland for the screenshots (scripts/screenshots/shoot.sh): answers .socket.sock as
Hyprland 0.57 does with the monitors, keyboards and mice of MONITORS.json and DEVICES.json, applies
`eval hl.monitor({...})`, `hl.config({ input = ... })` and `hl.device({...})`, `getoption input:...`
and `switchxkblayout`, and sends events on .socket2.sock.
Usage: fake-hyprland.py DIR MONITORS.json DEVICES.json
(FAKE_BINDS: `hyprctl binds -j` to start with; FAKE_CONFIG: a hyprland.lua whose literal binds are added.)"""
import json
import os
import re
import socket
import subprocess
import sys
import threading
import xml.etree.ElementTree as ET

d, fixture, devices_fixture = sys.argv[1], sys.argv[2], sys.argv[3]
os.makedirs(d, exist_ok=True)
monitors = json.load(open(fixture))
devices = json.loads(open(devices_fixture).read().replace('"active_layout_index": none', '"active_layout_index": null'))
options = {"kb_layout": "us,de", "kb_variant": ",", "kb_options": "grp:win_space_toggle,compose:ralt", "repeat_rate": 25,
           "repeat_delay": 600, "numlock_by_default": False, "sensitivity": 0.0, "accel_profile": "",
           "natural_scroll": False, "scroll_factor": 1.0, "left_handed": False, "scroll_method": "",
           "touchpad.natural_scroll": False, "touchpad.tap_to_click": True, "touchpad.disable_while_typing": True,
           "touchpad.clickfinger_behavior": False}
device_blocks = {}
names = {}
try:
    for layout in ET.parse("/usr/share/X11/xkb/rules/evdev.xml").getroot().iter("layout"):
        item = layout.find("configItem")
        names[(item.findtext("name"), "")] = item.findtext("description")
        for v in layout.iter("variant"):
            vi = v.find("configItem")
            names[(item.findtext("name"), vi.findtext("name"))] = vi.findtext("description")
except Exception:
    pass


def lua_table(s, i):
    """The Lua table literal at s[i] ('{'): (dict, index after it)."""
    out = {}
    i += 1
    while True:
        while s[i] in " \n\t,;":
            i += 1
        if s[i] == "}":
            return out, i + 1
        m = re.match(r"\[?\"?([\w.-]+)\"?\]?\s*=\s*", s[i:])
        key = m.group(1)
        i += m.end()
        if s[i] == "{":
            val, i = lua_table(s, i)
        elif s[i] in "\"'":
            q = s[i]
            j = i + 1
            buf = ""
            while s[j] != q:
                if s[j] == "\\":
                    j += 1
                buf += s[j]
                j += 1
            val, i = buf, j + 1
        else:
            m = re.match(r"[^,;}\s]+", s[i:])
            raw = m.group(0)
            i += m.end()
            val = True if raw == "true" else False if raw == "false" else float(raw)
        out[key] = val


def keyboards_follow():
    layouts = options["kb_layout"].split(",")
    variants = (options["kb_variant"].split(",") + [""] * 8)[:len(layouts)]
    for k in devices["keyboards"]:
        k["layout"], k["variant"], k["options"] = options["kb_layout"], options["kb_variant"], options["kb_options"]
        # A new keymap starts at its first layout.
        k["active_layout_index"] = 0
        k["active_keymap"] = names.get((layouts[0], variants[0]), layouts[0])


def eval_input(req):
    for m in re.finditer(r"hl\.config\(", req):
        t, _ = lua_table(req, m.end())
        for k, v in t.get("input", {}).items():
            if isinstance(v, dict):
                for k2, v2 in v.items():
                    options[f"{k}.{k2}"] = v2
            else:
                options[k] = v
        keyboards_follow()
    for m in re.finditer(r"hl\.device\(", req):
        t, _ = lua_table(req, m.end())
        device_blocks[t.get("name")] = t


BINDS = json.load(open(os.environ["FAKE_BINDS"])) if os.environ.get("FAKE_BINDS") else []
MODS = {"SHIFT": 1, "CAPS": 2, "CTRL": 4, "CONTROL": 4, "ALT": 8, "MOD2": 16, "MOD3": 32, "SUPER": 64, "WIN": 64, "MOD5": 128}


def split_keys(keys):
    parts = [p.strip() for p in keys.split("+") if p.strip()]
    mask = sum(MODS.get(p.upper(), 0) for p in parts)
    return mask, " + ".join(p for p in parts if p.upper() not in MODS)


def eval_binds(req):
    """hl.unbind and hl.bind, as Hyprland does them to its list."""
    if os.environ.get("FAKE_LOG"):
        with open(os.environ["FAKE_LOG"], "a") as f:
            f.write(req + "\n")
    for m in re.finditer(r'hl\.(unbind|bind)\("([^"]*)"(?:,\s*hl\.dsp\.([\w.]+))?', req):
        mask, key = split_keys(m.group(2))
        if m.group(1) == "unbind":
            BINDS[:] = [b for b in BINDS if not (b["modmask"] == mask and b["key"].lower() == key.lower())]
        else:
            desc = re.search(r'description = "([^"]*)"', req[m.end():].split("hl.bind(")[0])
            BINDS.append({"modmask": mask, "key": key, "dispatcher": f"HL.Dispatcher({(m.group(3) or '').split('.')[-1]})",
                          "description": desc.group(1) if desc else "", "keycode": 0, "submap": ""})


def getoption(name):
    name = name.split(" ", 1)[1]
    key = name.removeprefix("input:").replace(":", ".").replace("-", "_")
    if key not in options:
        return "no such option"
    v = options[key]
    if isinstance(v, bool):
        return json.dumps({"option": name, "bool": v, "set": True})
    if isinstance(v, str):
        return json.dumps({"option": name, "str": v or "[[EMPTY]]", "set": True})
    if key in ("repeat_rate", "repeat_delay"):
        return json.dumps({"option": name, "int": int(v), "set": True})
    return '{"option": "%s", "float": %f, "set": true }' % (name, v)
log = open(os.path.join(d, "requests.log"), "a")


def fields(table):
    out = {}
    for m in re.finditer(r'(\w+)\s*=\s*("((?:[^"\\]|\\.)*)"|\{[^}]*\}|[^,}]+)', table):
        k, raw, s = m.group(1), m.group(2).strip(), m.group(3)
        out[k] = s if s is not None else raw
    return out


def apply(f):
    out = f.get("output", "")
    for m in monitors:
        if out in (m["name"], "desc:" + m["description"]):
            if f.get("disabled") == "true":
                m["disabled"] = True
                continue
            if f.get("disabled") == "false":
                m["disabled"] = False
            if "mode" in f:
                size, _, rate = f["mode"].partition("@")
                w, h = size.split("x")
                m["width"], m["height"] = int(w), int(h)
                if rate:
                    m["refreshRate"] = float(rate)
            if "position" in f:
                x, y = f["position"].split("x")
                m["x"], m["y"] = int(x), int(y)
            if "scale" in f:
                m["scale"] = float(f["scale"])
            if "transform" in f:
                m["transform"] = int(f["transform"])
            if "bitdepth" in f:
                m["currentFormat"] = "XRGB2101010" if f["bitdepth"] == "10" else "XRGB8888"
            if "cm" in f:
                m["colorManagementPreset"] = f["cm"]
            if "vrr" in f:
                m["vrr"] = f["vrr"] != "0"
            if "sdrbrightness" in f:
                m["sdrBrightness"] = float(f["sdrbrightness"])
            if "sdrsaturation" in f:
                m["sdrSaturation"] = float(f["sdrsaturation"])
            if "mirror" in f:
                target = [o for o in monitors if f["mirror"] in (o["name"], "desc:" + o["description"])]
                m["mirrorOf"] = str(target[0]["id"]) if target else "none"
            return "ok"
    return "ok"


clients = []
unplugged = {}


def broadcast(line):
    for c in list(clients):
        try:
            c.sendall((line + "\n").encode())
        except OSError:
            clients.remove(c)


def answer(req):
    if req.startswith("fake-remove "):
        name = req.split()[1]
        for m in list(monitors):
            if m["name"] == name:
                monitors.remove(m)
                unplugged[name] = m
                broadcast(f"monitorremovedv2>>{m['id']},{name},{m['description']}")
        return "ok"
    if req.startswith("fake-add "):
        name = req.split()[1]
        if name in unplugged:
            m = unplugged.pop(name)
            monitors.append(m)
            broadcast(f"monitoraddedv2>>{m['id']},{name},{m['description']}")
        return "ok"
    log.write(req + "\n")
    log.flush()
    if req == "j/monitors all":
        return json.dumps(monitors)
    if req == "j/workspaces":
        return json.dumps([{"id": 1, "name": "1", "monitor": "DP-1", "monitorID": 1, "windows": 2}])
    if req == "j/devices":
        return json.dumps(devices)
    if req.startswith("j/getoption "):
        return getoption(req[2:])
    if req.startswith("switchxkblayout"):
        layouts = options["kb_layout"].split(",")
        variants = (options["kb_variant"].split(",") + [""] * 8)[:len(layouts)]
        for k in devices["keyboards"]:
            i = ((k["active_layout_index"] or 0) + 1) % len(layouts)
            k["active_layout_index"] = i
            k["active_keymap"] = names.get((layouts[i], variants[i]), layouts[i])
        broadcast(f"activelayout>>at-translated-set-2-keyboard,{devices['keyboards'][0]['active_keymap']}")
        return "ok"
    if req == "j/binds":
        return json.dumps(BINDS)
    if req == "reload":
        return "ok"
    if req == "j/version":
        return json.dumps({"version": "0.57.0", "tag": "v0.57.0"})
    if req.startswith("dispatch "):
        # Hyprland 0.57 with a Lua config: `dispatch X` is `return hl.dispatch(X)`, so hyprlang's
        # dispatchers are refused (src/ipc/s1/Commands.cpp, dispatchRequest).
        rest = req[len("dispatch "):]
        return f'[string "return hl.dispatch({rest})"]:1: \')\' expected near \'{rest.split()[-1]}\'\n\n → Note: dispatch in lua is a shorthand for hl.dispatch(...), your syntax might need to be updated.'
    if req.startswith("eval "):
        # hl.dispatch(hl.dsp.exec_cmd("cmd")): started as Hyprland's exec does, on its own.
        for cmd in re.findall(r'hl\.dispatch\(hl\.dsp\.exec_cmd\("((?:[^"\\]|\\.)*)"\)\)', req):
            subprocess.Popen(["sh", "-c", cmd], start_new_session=True, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        eval_binds(req)
        for t in re.findall(r"hl\.monitor\(\{(.*?)\}\)", req, re.S):
            apply(fields(t))
        eval_input(req)
        return "ok"
    if req.startswith("notify"):
        return "ok"
    return "unknown request"


def serve(path, handler):
    if os.path.exists(path):
        os.remove(path)
    s = socket.socket(socket.AF_UNIX)
    s.bind(path)
    s.listen(8)
    while True:
        c, _ = s.accept()
        threading.Thread(target=handler, args=(c,), daemon=True).start()


def request(c):
    data = c.recv(65536).decode()
    c.sendall(answer(data).encode())
    c.close()


def events(c):
    clients.append(c)


# FAKE_CONFIG: the binds the config writes out literally, as Hyprland made them at its start.
if os.environ.get("FAKE_CONFIG"):
    eval_binds(open(os.environ["FAKE_CONFIG"]).read())
threading.Thread(target=serve, args=(os.path.join(d, ".socket2.sock"), events), daemon=True).start()
serve(os.path.join(d, ".socket.sock"), request)
