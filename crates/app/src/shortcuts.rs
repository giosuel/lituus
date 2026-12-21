//! The Shortcuts page (Input › Shortcuts): the binds in the user's Hyprland config, in groups and
//! in words ("Close window", "Go to workspace 3"), with the keys and the file and line each comes
//! from. Hyprland's own list (`hyprctl binds`) says which are in effect, and has the binds made
//! while it runs. A shortcut is changed in a dialog, or turned off with its switch: Lituus writes
//! that to its own file (shortcut_edit.rs) and applies it at once with `hyprctl eval`.

use std::path::{Path, PathBuf};

use lituus_hypr::{
    Action, Bind, BindConfig, ConfigFile, Hyprland, LiveBind, LuaValue as Value, config_dir, lua_string, modifier_bit,
    normalized_keys, read_binds, reads_lua,
};
use slint::{ModelRc, SharedString, VecModel};

use crate::keymap::Keymap;
use crate::shortcut_edit::{self, DIRECTIONS, Field, Form, KINDS, Mine, SECTION};
use crate::{HeroInfo, Hint, MainWindow, ShortcutDialog, ShortcutRow, ShortcutsRows, ShortcutsView, rows, update};

#[derive(Default)]
pub struct State {
    pub not_running: bool,
    /// Read at least once.
    read: bool,
    pub error: Option<String>,
    /// The user's config, without Lituus's own file.
    config: BindConfig,
    /// What Lituus's part of its file changes and adds.
    mine: Vec<Mine>,
    /// The binds other pages wrote to Lituus's file (Accessibility's keys, Power's lid), with the
    /// page: listed as Lituus's, changed on that page (D-115, S-417).
    lituus: Vec<(Bind, String)>,
    /// Accessibility's three keys turned off there (main.rs keeps this in step): one isn't in
    /// Lituus's file, and is listed here with its switch off, to be turned on again (S-417).
    pub access_off: [bool; 3],
    /// Where the config loads Lituus's file: the file and line of its `require("lituus")`.
    loads: Option<(PathBuf, usize)>,
    /// The config's binds that run after Lituus's file (file, line), in any file
    /// (`ConfigFile::later_in`): Lituus's changes to their keys don't hold.
    late: Vec<(PathBuf, usize)>,
    /// What Hyprland has now; `None` when it couldn't say.
    live: Option<Vec<LiveBind>>,
    hypr: Option<Hyprland>,
    /// Hyprland's own shortcuts are paused while the dialog listens for keys.
    paused: bool,
    /// The keyboard layout in use, read when the dialog starts listening: keys are named by it.
    keymap: Option<Keymap>,
    pub query: String,
    pub dialog: Option<Dialog>,
    /// The bind of Lituus's own about to be deleted (an index into `mine`), once confirmed.
    pub deleting: Option<usize>,
    /// Why the last change couldn't be saved or applied.
    message: Option<String>,
    /// Where Hyprland's config is, if not the usual place (tests).
    hypr_dir: Option<PathBuf>,
    /// Hyprland reads a Lua config, as `reads_lua` decides for every page.
    lua: bool,
}

impl State {
    fn dir(&self) -> PathBuf {
        self.hypr_dir.clone().unwrap_or_else(config_dir)
    }

    /// The config is Lua (Hyprland 0.55 and later, with a hyprland.lua); else hyprlang.
    fn lua(&self) -> bool {
        self.lua
    }

    fn file(&self) -> ConfigFile {
        ConfigFile::new(self.dir(), self.lua())
    }

    /// There's a config Lituus can add its part to: Lua's, or hyprlang's (lituus.conf).
    fn editable(&self) -> bool {
        self.file().main_path().exists()
    }

    /// What Lituus's part does to the config's bind `b`. Nothing for a bind whose keys Lituus
    /// didn't read: it can't be unbound by them.
    fn over(&self, b: &Bind) -> Option<&Option<Bind>> {
        if b.key.is_empty() {
            return None;
        }
        let keys = normalized_keys(&b.keys());
        self.mine.iter().find_map(|m| match m {
            Mine::Over { bind, .. } if m.keys() == keys => Some(bind),
            _ => None,
        })
    }
}

/// What a row or the dialog is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// One of the config's binds (an index into `config.binds`).
    Config(usize),
    /// One of Lituus's own (an index into `mine`).
    Added(usize),
    /// A shortcut being added.
    New,
}

impl Target {
    fn id(self) -> String {
        match self {
            Target::Config(i) => format!("c{i}"),
            Target::Added(i) => format!("a{i}"),
            Target::New => "n".into(),
        }
    }

    fn parse(id: &str) -> Option<Target> {
        let n = id.get(1..)?.parse().ok()?;
        match id.as_bytes().first()? {
            b'c' => Some(Target::Config(n)),
            b'a' => Some(Target::Added(n)),
            _ => None,
        }
    }
}

/// The edit dialog: what it's about, and the form. `unread`: a config bind Lituus can't read,
/// which can only be kept or turned off, or replaced by a new one on its keys (`replacing`).
#[derive(Clone, Debug, PartialEq)]
pub struct Dialog {
    pub target: Target,
    pub form: Form,
    pub unread: bool,
    pub replacing: bool,
    pub use_on: bool,
    /// New keys: (modifiers, key), as recorded.
    pub keys: Option<(Vec<String>, String)>,
    /// Listening for the keys, with these modifiers held so far.
    pub listening: bool,
    pub held: Vec<String>,
    /// A key Lituus couldn't name was pressed.
    pub unnamed: bool,
    /// The keys are taken, and the user chose to replace what has them.
    pub replace: bool,
}

impl Dialog {
    fn new(target: Target, form: Form) -> Dialog {
        Dialog {
            target,
            form,
            unread: false,
            replacing: false,
            use_on: true,
            keys: None,
            listening: false,
            held: Vec::new(),
            unnamed: false,
            replace: false,
        }
    }
}

/// What was read, on a thread: the config, Lituus's file, Hyprland's binds, and whether the
/// config is Lua.
pub type Read = Result<(BindConfig, Option<String>, Option<Vec<LiveBind>>, Hyprland, bool), lituus_hypr::Error>;

/// Reads the config's binds and Hyprland's (on a thread: the files and the socket may take a
/// moment). Also from the thread that follows Hyprland's events.
pub fn refresh(weak: &slint::Weak<MainWindow>) {
    let weak = weak.clone();
    std::thread::spawn(move || {
        let read = read(&config_dir());
        let _ = weak.clone().upgrade_in_event_loop(move |_| update(&weak, move |app| loaded(&mut app.shortcuts, read)));
    });
}

fn read(dir: &Path) -> Read {
    let h = Hyprland::from_env()?;
    let lua = reads_lua(h.version().ok().as_ref(), dir);
    let own = ConfigFile::new(dir, lua).read();
    Ok((read_binds(dir, lua), own, h.binds().ok(), h, lua))
}

pub fn loaded(state: &mut State, read: Read) {
    state.read = true;
    match read {
        Ok((mut config, text, live, hypr, lua)) => {
            state.lua = lua;
            // Lituus's own file is read as its part, not as the user's binds; the other pages'
            // binds in it are Lituus's.
            let own = state.file().path();
            let text = text.unwrap_or_default();
            state.lituus = config
                .binds
                .iter()
                .filter(|b| lituus_hypr::same_file(&b.file, &own))
                .filter_map(|b| Some((b.clone(), lituus_hypr::page_at(&text, b.line).filter(|p| p != SECTION)?)))
                .collect();
            let section = lituus_hypr::section(&text, SECTION);
            // The same file however the config names it (`./lituus.lua`, through a link).
            config.binds.retain(|b| !lituus_hypr::same_file(&b.file, &own));
            config.unbinds.retain(|u| !lituus_hypr::same_file(&u.file, &own));
            let lua = state.lua();
            // Where the config loads Lituus's file, as every page asks it (`loaded_at`).
            state.loads = state.file().loaded_in(&config);
            state.late = state.file().later_in(&config).binds.iter().map(|b| (b.file.clone(), b.line)).collect();
            state.mine = section.map(|t| shortcut_edit::parse(&t, &own, lua)).unwrap_or_default();
            state.config = config;
            state.live = live;
            state.hypr = Some(hypr);
            state.not_running = false;
            state.error = None;
        }
        Err(lituus_hypr::Error::NotRunning) => state.not_running = true,
        Err(e) => state.error = Some(e.to_string()),
    }
}

/// Lituus's part of lituus.lua has a submap's bind as Lituus 0.6.0 and before wrote it, with an
/// option `hl.bind` doesn't have (`shortcut_edit::stale`), so the bind took its keys everywhere:
/// the part is written again, the bind inside its submap, as Power's lid bind is when it calls
/// another Lituus (`power::rewrite_stale_binds`). Whether it was written.
pub(crate) fn rewrite_stale(file: &ConfigFile) -> bool {
    if !file.lua {
        return false;
    }
    let Some(old) = file.read_section(SECTION).filter(|old| shortcut_edit::stale(old, &file.path())) else {
        return false;
    };
    let mine = in_file_order(shortcut_edit::parse(&old, &file.path(), true));
    file.write_section(SECTION, &shortcut_edit::text(&mine, true)).is_ok()
}

/// Lituus's part becomes `mine`: written to its file and applied with `lua` (none: Hyprland
/// reads its config again, for a bind of the config's Lituus can't write itself), on a thread.
fn change(weak: Option<&slint::Weak<MainWindow>>, state: &mut State, mine: Vec<Mine>, lua: Option<String>) {
    state.mine = in_file_order(mine);
    state.message = None;
    let lua_config = state.lua();
    let text = shortcut_edit::text(&state.mine, lua_config);
    let file = state.file();
    let hypr = state.hypr.clone();
    let Some(weak) = weak.cloned() else {
        // Tests: written at once, nothing applied.
        if let Err(e) = file.write_section(SECTION, &text) {
            state.message = Some(format!("Couldn't save the change: {e}."));
        }
        return;
    };
    let dir = state.dir();
    std::thread::spawn(move || {
        let done =
            file.write_section(SECTION, &text).map_err(|e| format!("Couldn't save the change: {e}.")).and_then(|()| {
                let Some(h) = hypr else { return Ok(()) };
                // hyprlang: Hyprland reads its config again, with lituus.conf.
                match &lua {
                    Some(lua) if lua_config => h.eval(lua),
                    _ => h.request("reload").map(|_| ()),
                }
                .map_err(|e| format!("Saved, but Hyprland didn't take it: {e}."))
            });
        let read = read(&dir);
        let _ = weak.clone().upgrade_in_event_loop(move |_| {
            update(&weak, move |app| {
                loaded(&mut app.shortcuts, read);
                app.shortcuts.message = done.err();
            })
        });
    });
}

/// Lituus's part in the order it reads back from its file (`shortcut_edit::parse`): the
/// overrides, then its own that are on, then those that are off. Rows, the dialog and Delete
/// point at its own by their place here, which mustn't change when the file is read again.
fn in_file_order(mut mine: Vec<Mine>) -> Vec<Mine> {
    mine.sort_by_key(|m| match m {
        Mine::Over { .. } => 0,
        Mine::Added { on: true, .. } => 1,
        Mine::Added { on: false, .. } => 2,
    });
    mine
}

/// Another of the config's binds is on the keys of bind `i`: Hyprland's unbind takes every
/// bind on them, so Lituus can't change or turn off one alone.
fn shares_keys(state: &State, i: usize) -> bool {
    let Some(b) = state.config.binds.get(i) else { return false };
    let keys = normalized_keys(&b.keys());
    state.config.binds.iter().enumerate().any(|(j, o)| j != i && normalized_keys(&o.keys()) == keys)
}

/// The Lua that brings back the config's binds on `keys` (none when one can't be written: then
/// Hyprland reads its config again).
fn restore_lua(state: &State, keys: &str) -> Option<String> {
    let norm = normalized_keys(keys);
    let mut lua = vec![format!("hl.unbind({})", lua_string(keys))];
    for b in state.config.binds.iter().filter(|b| normalized_keys(&b.keys()) == norm) {
        lua.push(b.to_lua()?);
    }
    Some(lua.join(" "))
}

/// Lituus's part with the config's bind `b` changed to `bind` (none: turned off), and the Lua
/// that does it now.
fn with_over(state: &State, b: &Bind, bind: Option<Bind>) -> (Vec<Mine>, Option<String>) {
    let keys = b.keys();
    let norm = normalized_keys(&keys);
    let mut mine: Vec<Mine> =
        state.mine.iter().filter(|m| !matches!(m, Mine::Over { .. } if m.keys() == norm)).cloned().collect();
    let mut lua = format!("hl.unbind({})", lua_string(&keys));
    if let Some(l) = bind.as_ref().and_then(Bind::to_lua) {
        lua = format!("{lua} {l}");
    }
    mine.push(Mine::Over { keys, bind });
    (mine, Some(lua))
}

/// Lituus's part without its change to the config's bind `b`, and the Lua that brings it back.
fn without_over(state: &State, b: &Bind) -> (Vec<Mine>, Option<String>) {
    let norm = normalized_keys(&b.keys());
    let mine = state.mine.iter().filter(|m| !matches!(m, Mine::Over { .. } if m.keys() == norm)).cloned().collect();
    (mine, restore_lua(state, &b.keys()))
}

// ---- in words ----------------------------------------------------------------------------------

/// The groups, in the order the page lists them.
const GROUPS: [&str; 9] =
    ["Apps", LITUUS, "Windows", "Workspaces", "Focus", "Media keys", "Screenshots", "Session", "Other"];
/// The group of the binds other pages wrote to Lituus's file.
const LITUUS: &str = "Lituus's";

/// A bind's action in words: its group, what it does, and a detail (the command it runs, or the
/// workspace's name); `mono` when the detail is a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Described {
    pub group: &'static str,
    pub title: String,
    pub detail: String,
    pub mono: bool,
}

fn described(group: &'static str, title: impl Into<String>) -> Described {
    Described { group, title: title.into(), detail: String::new(), mono: false }
}

/// Apps known by another name than their command's.
const APPS: [(&str, &str); 14] = [
    ("nautilus", "Files"),
    ("thunar", "Files"),
    ("nemo", "Files"),
    ("pcmanfm", "Files"),
    ("hyprlauncher", "the app launcher"),
    ("fuzzel", "the app launcher"),
    ("wofi", "the app launcher"),
    ("rofi", "the app launcher"),
    ("tofi", "the app launcher"),
    ("walker", "the app launcher"),
    ("anyrun", "the app launcher"),
    ("google-chrome-stable", "Chrome"),
    ("code", "VS Code"),
    ("org.gnome.Nautilus", "Files"),
];

/// What a command does, for the ones every config has (the volume keys, the media keys, the
/// screen locker), else "Open Kitty" for an app on its own, else "Run a command".
fn command(cmd: &str) -> Described {
    let c = cmd.trim();
    let words: Vec<&str> = c.split_whitespace().collect();
    let first = words.first().copied().unwrap_or_default();
    let program = first.rsplit('/').next().unwrap_or(first);
    let has = |w: &str| words.contains(&w);
    let media = |title: &str| described("Media keys", title);
    let mut d = match program {
        "wpctl" | "pactl" | "pamixer" if c.contains("mute") || has("-t") => {
            if c.contains("SOURCE") || c.contains("source") {
                media("Mute the microphone")
            } else {
                media("Mute or unmute")
            }
        }
        "amixer" if has("toggle") || has("mute") => media("Mute or unmute"),
        "wpctl" | "pactl" | "pamixer" | "amixer" => media(match way(program, &words) {
            Some(true) => "Turn the volume up",
            Some(false) => "Turn the volume down",
            None => "Set the volume",
        }),
        "playerctl" => media(match words.iter().rev().find(|w| !w.starts_with('-')).copied().unwrap_or_default() {
            "play-pause" => "Play or pause",
            "play" => "Play",
            "pause" => "Pause",
            "next" => "Next track",
            "previous" => "Previous track",
            "stop" => "Stop playing",
            _ => "Control what's playing",
        }),
        "brightnessctl" | "light" | "xbacklight" => media(match way(program, &words) {
            Some(true) => "Make the screen brighter",
            Some(false) => "Dim the screen",
            None => "Set the screen's brightness",
        }),
        "grim" | "grimblast" | "hyprshot" | "flameshot" | "satty" | "slurp" => {
            described("Screenshots", "Take a screenshot")
        }
        "hyprlock" | "swaylock" | "gtklock" => described("Session", "Lock the screen"),
        "loginctl" if has("lock-session") => described("Session", "Lock the screen"),
        "wlogout" | "nwg-bar" => described("Session", "Power menu"),
        "hyprpicker" => described("Apps", "Pick a colour"),
        // Lituus's own keys (Accessibility's, Power's lid), whichever Lituus they call.
        _ if c.ends_with(" --zoom in") => described("Other", "Zoom in"),
        _ if c.ends_with(" --zoom out") => described("Other", "Zoom out"),
        _ if c.ends_with(" --screen-reader") => described("Other", "Turn the screen reader on or off"),
        _ if c.ends_with(" --lid") => described("Session", "Lock or suspend when the lid closes"),
        "systemctl" if has("suspend") => described("Session", "Suspend"),
        "systemctl" if has("poweroff") => described("Session", "Power off"),
        _ if c.contains("hyprshutdown") || c.contains("hl.dsp.exit") => described("Session", "Exit Hyprland"),
        _ if words.len() <= 2 && !c.contains(['|', ';', '&', '$', '`']) && !program.is_empty() => {
            let name = APPS
                .iter()
                .find(|(cmd, _)| *cmd == program)
                .map_or_else(|| capitalised(program), |(_, name)| (*name).to_owned());
            described("Apps", format!("Open {name}"))
        }
        _ => described("Apps", "Run a command"),
    };
    d.detail = c.to_owned();
    d.mono = true;
    d
}

/// Which way a volume or brightness command goes: up (`Some(true)`), down, or neither (a level set
/// outright, or something not understood). Each program says it its own way, and the same flag
/// means different things in two of them (`-d` is pamixer's "decrease" and brightnessctl's
/// device), so the flags are the program's own:
///
/// - pamixer: `-i`/`--increase`, `-d`/`--decrease`; `--set-volume` sets.
/// - light: `-A` adds, `-U` subtracts, `-T` multiplies (up when more than 1); `-S` sets.
/// - xbacklight: `-inc`, `-dec`; `-set` sets; also `+10` and `-10`.
/// - pactl (`+5%`, `-5%`), wpctl and amixer (`5%+`, `5%-`, amixer's `2dB+`), brightnessctl
///   (either): the amount's sign. Without one, the level is set outright.
///
/// Flags that take a value (a device, a sink, a limit) are skipped with it, so it isn't read as
/// the amount.
fn way(program: &str, words: &[&str]) -> Option<bool> {
    let (up, down, valued): (&[&str], &[&str], &[&str]) = match program {
        "pamixer" => {
            (&["-i", "--increase"], &["-d", "--decrease"], &["--sink", "--source", "--set-volume", "--set-limit"])
        }
        "light" => (&["-A"], &["-U"], &["-S", "-s"]),
        "xbacklight" => (&["-inc"], &["-dec"], &["-set", "-time", "-steps", "-fps", "-display", "-ctrl"]),
        "brightnessctl" => (&[], &[], &["-d", "--device", "-c", "--class"]),
        "wpctl" => (&[], &[], &["-l", "--limit"]),
        "amixer" => (&[], &[], &["-c", "--card", "-D", "--device"]),
        "pactl" => (&[], &[], &["-s", "--server", "-n", "--client-name"]),
        _ => (&[], &[], &[]),
    };
    let mut rest = words.iter().skip(1);
    while let Some(&w) = rest.next() {
        if up.contains(&w) {
            return Some(true);
        }
        if down.contains(&w) {
            return Some(false);
        }
        if program == "light" && w == "-T" {
            return rest.next().and_then(|f| f.parse::<f64>().ok()).and_then(|f| (f != 1.0).then_some(f > 1.0));
        }
        if valued.contains(&w) {
            rest.next();
            continue;
        }
        // An amount: digits, maybe with a point, then % or dB, with a sign before or after.
        let amount = w.trim_start_matches(['+', '-']).trim_end_matches(['+', '-']);
        let number = amount.strip_suffix('%').or_else(|| amount.strip_suffix("dB")).unwrap_or(amount);
        if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit() || c == '.') {
            continue;
        }
        if w.starts_with('+') || w.ends_with('+') {
            return Some(true);
        }
        if w.starts_with('-') || w.ends_with('-') {
            return Some(false);
        }
    }
    None
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::Text(t) => Some(t.clone()),
        Value::Int(i) => Some(i.to_string()),
        _ => None,
    }
}

/// A workspace in words: "workspace 3", "the next workspace", "the scratchpad".
fn workspace(w: &Value) -> String {
    let w = text_of(w).unwrap_or_default();
    match w.as_str() {
        "e+1" | "r+1" | "m+1" | "+1" => "the next workspace".to_owned(),
        "e-1" | "r-1" | "m-1" | "-1" => "the previous workspace".to_owned(),
        "previous" => "the workspace before".to_owned(),
        "empty" => "an empty workspace".to_owned(),
        "special" | "special:magic" | "special:scratchpad" => "the scratchpad".to_owned(),
        _ => match w.strip_prefix("special:") {
            Some(name) => format!("the special workspace {name}"),
            None => match w.strip_prefix("name:") {
                Some(name) => format!("workspace {name}"),
                None => format!("workspace {w}"),
            },
        },
    }
}

/// A direction in words; none for one Lituus doesn't know, which isn't called "below".
fn direction(d: &str) -> Option<&'static str> {
    match d {
        "left" | "l" => Some("on the left"),
        "right" | "r" => Some("on the right"),
        "up" | "u" | "t" => Some("above"),
        "down" | "d" | "b" => Some("below"),
        _ => None,
    }
}

/// What a bind does, in words.
pub fn describe(bind: &Bind) -> Described {
    let name = match &bind.action {
        Action::Dispatcher { name, .. } => name,
        // A hyprlang dispatcher Lituus has no words (and no Lua) for: by its name, as written.
        Action::Hyprlang { dispatcher, arg } => {
            return with_description(
                bind,
                Described {
                    group: "Other",
                    title: capitalised(dispatcher),
                    detail: format!("{dispatcher} {arg}").trim_end().to_owned(),
                    mono: true,
                },
            );
        }
        Action::Unread => {
            return Described {
                group: "Other",
                title: if bind.description.is_empty() { "Set in your config".into() } else { bind.description.clone() },
                detail: "Lua code Lituus doesn't read".into(),
                mono: false,
            };
        }
    };
    let field = |f: &str| bind.action.field(f);
    let text = bind.action.text().unwrap_or_default();
    let d = match name.as_str() {
        "exec_cmd" | "exec_raw" => command(text),
        "window.close" => described("Windows", "Close window"),
        "window.kill" => described("Windows", "Force-quit the app"),
        "window.float" => described(
            "Windows",
            match field("action").and_then(Value::as_text) {
                Some("enable") | Some("on") => "Float window",
                Some("disable") | Some("off") => "Tile window",
                _ => "Float or tile window",
            },
        ),
        "window.fullscreen" => described(
            "Windows",
            match field("mode").and_then(Value::as_text) {
                Some("maximized") | Some("maximize") => "Maximise",
                _ => "Fullscreen",
            },
        ),
        "window.pseudo" => described("Windows", "Pseudotile window"),
        "window.pin" => described("Windows", "Pin to every workspace"),
        "window.center" => described("Windows", "Centre window"),
        "window.drag" => described("Windows", "Move window by dragging"),
        "window.resize" if bind.flags.mouse => described("Windows", "Resize window by dragging"),
        "window.resize" => described("Windows", "Resize window"),
        "window.swap" => described("Windows", "Swap windows"),
        "window.cycle_next" => described("Windows", "Next window"),
        "window.move" => match (
            field("workspace"),
            field("direction").and_then(Value::as_text).and_then(direction),
            field("monitor").and_then(text_of),
        ) {
            (Some(w), _, _) => described("Workspaces", format!("Move window to {}", workspace(w))),
            (None, Some(dir), _) => described("Windows", format!("Move window {}", dir.trim_start_matches("on the "))),
            (None, None, Some(m)) => described("Windows", format!("Move window to monitor {m}")),
            _ => described("Windows", "Move window"),
        },
        "layout" if text == "togglesplit" => described("Windows", "Switch split direction"),
        "layout" => Described { group: "Windows", title: "Layout".into(), detail: text.to_owned(), mono: true },
        "group.toggle" => described("Windows", "Group or ungroup windows"),
        "group.next" => described("Windows", "Next window in the group"),
        "group.prev" => described("Windows", "Previous window in the group"),
        "group.lock" | "group.lock_active" => described("Windows", "Lock the group"),
        "focus" => match (field("workspace"), field("direction").and_then(Value::as_text), field("monitor")) {
            (Some(w), _, _) => described("Workspaces", format!("Go to {}", workspace(w))),
            (None, Some(dir), _) => match direction(dir) {
                Some(dir) => described("Focus", format!("Focus the window {dir}")),
                None => described("Focus", "Focus"),
            },
            (None, None, Some(m)) => described("Focus", format!("Focus monitor {}", text_of(m).unwrap_or_default())),
            _ if field("last").is_some() || field("urgent_or_last").is_some() => {
                described("Focus", "Focus the last window")
            }
            _ => described("Focus", "Focus"),
        },
        "workspace.toggle_special" => {
            let special = if text.is_empty() { "special".into() } else { format!("special:{text}") };
            described("Workspaces", format!("Show {}", workspace(&Value::Text(special))))
        }
        "workspace.rename" => described("Workspaces", "Rename workspace"),
        "workspace.move" => described("Workspaces", "Move workspace to a monitor"),
        "exit" => described("Session", "Exit Hyprland"),
        "reload_config" => described("Session", "Reload the config"),
        "submap" if text == "reset" => described("Session", "Leave the submap"),
        "submap" => described("Session", format!("Go to submap {text}")),
        "dpms" => described("Session", "Turn the screens off or on"),
        "global" => {
            Described { group: "Other", title: "An app's own shortcut".into(), detail: text.to_owned(), mono: true }
        }
        other => {
            // The dispatcher's name, readable: "window.toggle_swallow" → "Toggle swallow".
            let last = other.rsplit('.').next().unwrap_or(other).replace('_', " ");
            Described { group: "Other", title: capitalised(&last), detail: format!("hl.dsp.{other}"), mono: true }
        }
    };
    // For another window than the one in focus (`window.close({ window = "class:mpv" })`): which.
    let d = match field("window").and_then(text_of) {
        Some(w) if d.detail.is_empty() => Described { detail: format!("Window {w}"), mono: true, ..d },
        _ => d,
    };
    with_description(bind, d)
}

/// A description of the user's own says it best; what the bind runs stays below it.
fn with_description(bind: &Bind, mut d: Described) -> Described {
    if !bind.description.is_empty() {
        if d.detail.is_empty() {
            d.detail = d.title.clone();
            d.mono = false;
        }
        d.title = bind.description.clone();
    }
    d
}

/// A key's name on its key cap: "Super", "←", "Volume up", "Left button".
pub fn key_name(key: &str) -> String {
    let lower = key.to_lowercase();
    let named = match lower.as_str() {
        "super" | "win" | "logo" | "mod4" | "meta" => "Super",
        "super_l" => "Left Super",
        "super_r" => "Right Super",
        "shift" | "shift_l" | "shift_r" => "Shift",
        "ctrl" | "control" | "ctrl_l" | "ctrl_r" | "control_l" | "control_r" => "Ctrl",
        "alt" | "mod1" | "alt_l" => "Alt",
        "alt_r" | "mod5" => "AltGr",
        "caps" => "Caps Lock",
        "mod2" => "Num Lock",
        "left" => "←",
        "right" => "→",
        "up" => "↑",
        "down" => "↓",
        "return" | "enter" => "Enter",
        "space" => "Space",
        "escape" => "Esc",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "print" => "Print",
        "comma" => ",",
        "period" => ".",
        "minus" => "-",
        "equal" => "=",
        "plus" => "+",
        "slash" => "/",
        "backslash" => "\\",
        "semicolon" => ";",
        "apostrophe" => "'",
        "grave" => "`",
        "bracketleft" => "[",
        "bracketright" => "]",
        "xf86audioraisevolume" => "Volume up",
        "xf86audiolowervolume" => "Volume down",
        "xf86audiomute" => "Mute",
        "xf86audiomicmute" => "Mic mute",
        "xf86audioplay" => "Play",
        "xf86audiopause" => "Pause",
        "xf86audionext" => "Next track",
        "xf86audioprev" => "Previous track",
        "xf86audiostop" => "Stop",
        "xf86monbrightnessup" => "Brightness up",
        "xf86monbrightnessdown" => "Brightness down",
        "xf86calculator" => "Calculator",
        "mouse:272" => "Left button",
        "mouse:273" => "Right button",
        "mouse:274" => "Middle button",
        "mouse_down" => "Scroll down",
        "mouse_up" => "Scroll up",
        "mouse_left" => "Scroll left",
        "mouse_right" => "Scroll right",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_owned();
    }
    if let Some(code) = lower.strip_prefix("code:") {
        return format!("Key {code}");
    }
    if let Some(button) = lower.strip_prefix("mouse:") {
        return format!("Button {button}");
    }
    if let Some(rest) = key.strip_prefix("XF86") {
        return rest.to_owned();
    }
    // A symbol by what it types: "adiaeresis" is Ä, "ampersand" &.
    if key.chars().count() > 1
        && let Some(c) = crate::keymap::character(key)
    {
        return c.to_uppercase().collect();
    }
    if key.chars().count() == 1 { key.to_uppercase() } else { capitalised(key) }
}

/// The key caps of a bind: each modifier, then the key (each key of a chord).
pub fn caps(bind: &Bind) -> Vec<String> {
    bind.mods.iter().map(|m| key_name(m)).chain(bind.key.split(" + ").filter(|k| !k.is_empty()).map(key_name)).collect()
}

fn options(bind: &Bind) -> Vec<&'static str> {
    let f = &bind.flags;
    let mut o = Vec::new();
    if f.mouse {
        o.push("Mouse drag");
    }
    if f.repeating {
        o.push("Repeats");
    }
    if f.locked {
        o.push("On the lock screen");
    }
    if f.release {
        o.push("On release");
    }
    if f.long_press {
        o.push("Long press");
    }
    o
}

/// "hyprland.lua · line 12", with the path from the config folder (or from home).
fn from(bind: &Bind, dir: &Path) -> String {
    let file = bind
        .file
        .strip_prefix(dir)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| shorten_home(&bind.file.display().to_string()));
    if bind.end_line > bind.line {
        format!("{file} · lines {}–{}", bind.line, bind.end_line)
    } else {
        format!("{file} · line {}", bind.line)
    }
}

/// Which lines of its file a bind is on: "line 12", "lines 85–87".
fn lines(bind: &Bind) -> String {
    if bind.end_line > bind.line {
        format!("lines {}–{}", bind.line, bind.end_line)
    } else {
        format!("line {}", bind.line)
    }
}

fn shorten_home(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => format!("~{}", &path[home.len()..]),
        _ => path.to_owned(),
    }
}

// ---- the page ----------------------------------------------------------------------------------

fn s(text: impl AsRef<str>) -> SharedString {
    SharedString::from(text.as_ref())
}

fn strings(items: Vec<String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items.into_iter().map(SharedString::from).collect::<Vec<_>>()))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn has_list(state: &State) -> bool {
    state.read && !state.not_running && state.error.is_none()
}

/// The keys that work on the page: the search field's.
pub fn keys(state: &State) -> Vec<Hint> {
    if has_list(state) { vec![Hint::new("/", "Search")] } else { Vec::new() }
}

/// The sidebar's count: the shortcuts the page lists, as its title and hero count them.
pub fn status(state: &State) -> String {
    let n = if has_list(state) { entries(state).len() } else { 0 };
    if n > 0 { n.to_string() } else { String::new() }
}

/// The main key: the modifier most of the listed shortcuts use, and how many use it.
fn main_key(entries: &[Entry]) -> Option<(String, usize)> {
    // Reversed, so a tie goes to the key that comes first on key caps (Super).
    MODMASK
        .iter()
        .rev()
        .map(|(bit, name)| (key_name(name), entries.iter().filter(|e| e.mods & bit != 0).count()))
        .filter(|(_, n)| *n > 0)
        .max_by_key(|(_, n)| *n)
}

/// A bind's modifiers as `hyprctl binds`' modmask.
fn modmask(mods: &[String]) -> u32 {
    mods.iter().filter_map(|m| modifier_bit(m)).fold(0, |mask, bit| mask | bit)
}

/// The modifiers in `hyprctl binds`' modmask, in the order key caps show them.
const MODMASK: [(u32, &str); 8] =
    [(64, "SUPER"), (4, "CTRL"), (8, "ALT"), (1, "SHIFT"), (128, "MOD5"), (2, "CAPS"), (16, "MOD2"), (32, "MOD3")];

/// What Lituus did to a row: changed, added, turned off.
const CHANGED: &str = "Changed in Lituus";
const ADDED: &str = "Added in Lituus";
const TURNED_OFF: &str = "Turned off in Lituus";

struct Entry {
    target: Option<Target>,
    /// One of Lituus's, set on this page ("Accessibility"): a click opens it.
    page: Option<String>,
    /// One of Accessibility's keys (`accessibility::KEYS`): its switch works as there.
    key: Option<usize>,
    group: String,
    caps: Vec<String>,
    /// Its modifiers, as `hyprctl binds`' modmask.
    mods: u32,
    d: Described,
    options: String,
    from: String,
    /// What Lituus did to it, if anything.
    marker: &'static str,
    on: bool,
    unread: bool,
    warn: bool,
}

/// How many of Hyprland's binds are on `b`'s keys; `None` when Hyprland couldn't say.
fn live_count(state: &State, b: &Bind) -> Option<usize> {
    state.live.as_ref().map(|live| live.iter().filter(|l| l.matches(b)).count())
}

fn entries(state: &State) -> Vec<Entry> {
    let dir = state.dir();
    let mut entries: Vec<Entry> = Vec::new();
    for (i, b) in state.config.binds.iter().enumerate() {
        let over = state.over(b);
        let shown = match over {
            Some(Some(new)) => new,
            _ => b,
        };
        let d = describe(shown);
        let mut options: Vec<&str> = options(shown);
        let count = live_count(state, b);
        // In effect: Hyprland has it (once, when Lituus changed it), or doesn't, when it's off.
        let in_effect = match (over, count) {
            (_, None) => true,
            (Some(None), Some(n)) => n == 0,
            (Some(Some(_)), Some(n)) => n == 1,
            (None, Some(n)) => n > 0,
        };
        let marker = match over {
            Some(Some(_)) => CHANGED,
            Some(None) => TURNED_OFF,
            None => "",
        };
        if !in_effect {
            options.push("Not in effect now");
        }
        // One of Lituus's on the same keys: both run (D-115).
        let keys = lituus_hypr::normalized_keys(&shown.keys());
        let also = state
            .lituus
            .iter()
            .find(|(l, _)| l.submap == shown.submap && lituus_hypr::normalized_keys(&l.keys()) == keys)
            .map(|(l, _)| format!("Lituus's {} runs too", caps(l).join(" ")));
        let options: Vec<&str> = options.into_iter().chain(also.as_deref()).collect();
        entries.push(Entry {
            page: None,
            key: None,
            target: Some(Target::Config(i)),
            group: if b.submap.is_empty() { d.group.to_owned() } else { format!("Submap {}", b.submap) },
            caps: caps(b),
            mods: modmask(&shown.mods),
            unread: shown.action == Action::Unread,
            d,
            options: options.join(" · "),
            from: from(b, &dir),
            marker,
            on: !matches!(over, Some(None)),
            warn: !in_effect || also.is_some(),
        });
    }
    for (i, m) in state.mine.iter().enumerate() {
        let Mine::Added { bind, on } = m else { continue };
        let d = describe(bind);
        let in_effect = !on || live_count(state, bind).is_none_or(|n| n == 1);
        let mut options = options(bind);
        if !in_effect {
            options.push("Not in effect now");
        }
        entries.push(Entry {
            page: None,
            key: None,
            target: Some(Target::Added(i)),
            group: d.group.to_owned(),
            caps: caps(bind),
            mods: modmask(&bind.mods),
            unread: false,
            d,
            options: options.join(" · "),
            from: from(bind, &dir),
            marker: ADDED,
            on: *on,
            warn: !in_effect,
        });
    }
    let mut own = Vec::new();
    for (bind, page) in &state.lituus {
        let d = describe(bind);
        let key = access_key(bind);
        own.push(Entry {
            target: None,
            page: Some(page.clone()),
            key,
            group: LITUUS.into(),
            caps: caps(bind),
            mods: modmask(&bind.mods),
            unread: false,
            d,
            options: options(bind).join(" · "),
            from: format!("Set on {page} ›"),
            marker: "",
            on: key.is_none_or(|k| !state.access_off[k]),
            warn: false,
        });
    }
    // Accessibility's keys turned off aren't in Lituus's file: listed off, to be turned on here
    // (when the config loads the file; otherwise none of them is listed).
    for (k, key) in crate::accessibility::KEYS.iter().enumerate() {
        if state.loads.is_none() || !state.access_off[k] || state.lituus.iter().any(|(b, _)| access_key(b) == Some(k)) {
            continue;
        }
        let d = command(&format!("{} {}", crate::setup::command(), key.args));
        own.push(Entry {
            target: None,
            page: Some("Accessibility".into()),
            key: Some(k),
            group: LITUUS.into(),
            caps: key.caps.iter().map(|c| (*c).to_owned()).collect(),
            mods: modmask(&key.mods.split(' ').map(str::to_owned).collect::<Vec<_>>()),
            unread: false,
            d,
            options: String::new(),
            from: "Set on Accessibility ›".into(),
            marker: "",
            on: false,
            warn: false,
        });
    }
    // Accessibility's keys in their order, one that's off among them; then the others (Power's).
    own.sort_by_key(|e| e.key.unwrap_or(usize::MAX));
    entries.extend(own);
    // What Hyprland has that neither the config nor Lituus's file has: made while it runs
    // (hyprctl eval, a plugin).
    let known = |l: &LiveBind| {
        state.config.binds.iter().any(|b| l.matches(b))
            || state.lituus.iter().any(|(b, _)| l.matches(b))
            || state.mine.iter().any(|m| match m {
                Mine::Added { bind, .. } | Mine::Over { bind: Some(bind), .. } => l.matches(bind),
                Mine::Over { bind: None, .. } => false,
            })
    };
    // The submap Lituus makes while it listens for keys isn't a shortcut.
    for l in state.live.iter().flatten().filter(|l| !known(l) && l.submap != shortcut_edit::LISTENING) {
        let mods = MODMASK.iter().filter(|(bit, _)| l.modmask & bit != 0).map(|(_, m)| key_name(m));
        let caps = mods.chain(std::iter::once(key_name(&l.key))).collect();
        let title =
            if l.description.is_empty() { "Made while Hyprland runs".to_owned() } else { l.description.clone() };
        let detail =
            l.dispatcher.strip_prefix("HL.Dispatcher(").and_then(|d| d.strip_suffix(')')).unwrap_or(&l.dispatcher);
        entries.push(Entry {
            target: None,
            page: None,
            key: None,
            group: "Not in your config".into(),
            caps,
            mods: l.modmask,
            d: Described { group: "Other", title, detail: detail.to_owned(), mono: true },
            options: String::new(),
            from: "Gone when Hyprland restarts".into(),
            marker: "",
            on: true,
            unread: false,
            warn: false,
        });
    }
    entries
}

/// Which of Accessibility's keys a bind of Lituus's file is, by what it runs.
fn access_key(bind: &Bind) -> Option<usize> {
    let text = bind.action.text()?;
    crate::accessibility::KEYS.iter().position(|k| text.trim_end().ends_with(&format!(" {}", k.args)))
}

/// A page's sidebar id, from its name in Lituus's file ("Accessibility", "Date & language").
fn page_id(page: &str) -> String {
    page.to_lowercase().replace(" & ", "-").replace(' ', "-")
}

fn group_order(group: &str) -> usize {
    GROUPS.iter().position(|g| *g == group).unwrap_or(if group.starts_with("Submap") {
        GROUPS.len()
    } else {
        GROUPS.len() + 1
    })
}

fn matches(e: &Entry, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    q.is_empty()
        || [&e.d.title, &e.d.detail, &e.group, &e.from, &e.marker.to_owned()]
            .iter()
            .any(|t| t.to_lowercase().contains(&q))
        || e.caps.join(" + ").to_lowercase().contains(&q)
}

/// The changes in Lituus's part that Hyprland's config would undo when it loads again: the
/// overridden binds that run after Lituus's file, in the file that loads it or any other.
fn loads_too_early(state: &State) -> Vec<&Bind> {
    state
        .config
        .binds
        .iter()
        .filter(|b| state.over(b).is_some() && state.late.iter().any(|(f, l)| *f == b.file && *l == b.line))
        .collect()
}

/// The page, and its lists apart (`rows`).
pub fn view(state: &State) -> (ShortcutsView, Rows) {
    let mut r = Rows::default();
    let mut v = ShortcutsView::default();
    if !has_list(state) {
        if state.not_running {
            v.state = s("not-running");
            v.empty_title = s("Hyprland isn't running");
            v.empty_text = s("The shortcuts are Hyprland's. Open Lituus inside a Hyprland session.");
        } else {
            v.state = s("loading");
            v.empty_title = s(state.error.clone().unwrap_or_else(|| "Reading your shortcuts…".into()));
        }
        return (v, r);
    }
    v.state = s("list");
    v.editable = state.editable();
    let mut entries = entries(state);
    let total = entries.len();
    let changed = entries.iter().filter(|e| !e.marker.is_empty()).count();
    let not_in_effect = entries.iter().filter(|e| e.warn).count();
    let mut sub = plural(total, "shortcut", "shortcuts");
    if changed > 0 {
        sub += &format!(" · {changed} changed in Lituus");
    }
    if not_in_effect > 0 {
        sub += &format!(" · {not_in_effect} not in effect");
    }
    v.sub = s(sub);
    let dir = state.dir();
    let config = state.file().main_path();
    v.hero = match main_key(&entries) {
        Some((key, n)) => HeroInfo {
            icon: s("keyboard"),
            name: s(format!("{key} is your main key")),
            meta: s(format!("{n} of {} use it", plural(total, "shortcut", "shortcuts"))),
            tone: s("accent"),
            detail: s(shorten_home(&config.display().to_string())),
        },
        // Without a config at all, "has none" sent people looking for one (U1-4).
        None if !config.exists() => HeroInfo {
            icon: s("keyboard"),
            name: s("No shortcuts yet"),
            meta: s(format!("There's no Hyprland config at {}", shorten_home(&config.display().to_string()))),
            tone: s("faint"),
            detail: s(""),
        },
        None => HeroInfo {
            icon: s("keyboard"),
            name: s("No shortcuts yet"),
            meta: s("Your Hyprland config has none"),
            tone: s("faint"),
            detail: s(shorten_home(&config.display().to_string())),
        },
    };
    // Lituus's part only works when the config loads it, after its shortcuts.
    let file = state.file();
    v.load_line = s(file.load_line());
    if !state.mine.is_empty() && state.loads.is_none() {
        v.not_loaded = true;
    } else if let (Some((f, line)), early) = (&state.loads, loads_too_early(state))
        && !early.is_empty()
    {
        let name = f.strip_prefix(&dir).map_or_else(|_| f.display().to_string(), |p| p.display().to_string());
        v.banner_title = s(format!(
            "{} here {} take effect",
            plural(early.len(), "change", "changes"),
            if early.len() == 1 { "doesn't" } else { "don't" }
        ));
        v.banner_text = s(if early.iter().all(|b| b.file == *f) {
            format!(
                "{name} loads Lituus's file on line {line}, before your shortcuts, so your config's versions still run as well. \
                 Move the line to the end of {name}."
            )
        } else {
            // In a file loaded after it (a binds.lua required later).
            let at: Vec<(PathBuf, usize)> = early.iter().map(|b| (b.file.clone(), b.line)).collect();
            format!(
                "{name} loads Lituus's file on line {line}, before your shortcuts at {}, so your config's versions still run as well. \
                 Move the line after them.",
                crate::setup::lines_named(&dir, &at)
            )
        });
    }
    v.message = s(state.message.clone().unwrap_or_default());
    entries.retain(|e| matches(e, &state.query));
    // Stable: in each group, in the config's order; going to workspaces before moving windows
    // to them, which a config's loop makes in turn.
    entries.sort_by_key(|e| (group_order(&e.group), e.d.title.starts_with("Move window to")));
    let mut rows = Vec::new();
    let mut last = None;
    for e in &entries {
        if last != Some(&e.group) {
            let note = if e.group == LITUUS { "Set on Lituus's pages, in its own file; change them there" } else { "" };
            rows.push(ShortcutRow { label: s(e.group.to_uppercase()), detail: s(note), ..Default::default() });
            last = Some(&e.group);
        }
        let shown_from = if e.marker.is_empty() { e.from.clone() } else { e.marker.to_owned() };
        rows.push(ShortcutRow {
            label: s(""),
            id: s(match (&e.target, &e.page) {
                (Some(t), _) => t.id(),
                // Accessibility's keys by their number: "page:accessibility:0".
                (None, Some(page)) => match e.key {
                    Some(k) => format!("page:{}:{k}", page_id(page)),
                    None => format!("page:{}", page_id(page)),
                },
                (None, None) => String::new(),
            }),
            link: e.page.is_some(),
            page_switch: e.key.is_some(),
            keys: strings(e.caps.clone()),
            title: s(&e.d.title),
            detail: s(&e.d.detail),
            mono: e.d.mono,
            options: s(&e.options),
            from: s(&shown_from),
            marker: !e.marker.is_empty(),
            summary: s([e.d.detail.as_str(), &e.options, &shown_from]
                .into_iter()
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" · ")),
            on: e.on,
            can_restore: e.marker == CHANGED,
            can_delete: e.marker == ADDED,
            unread: e.unread,
            warn: e.warn,
        });
    }
    v.count = s(if state.query.trim().is_empty() {
        String::new()
    } else if entries.is_empty() {
        "No shortcut matches".to_owned()
    } else {
        plural(entries.len(), "shortcut matches", "shortcuts match")
    });
    r.rows = rows;
    v.query = s(&state.query);
    if let Some(d) = &state.dialog {
        v.dialog = dialog_view(state, d, &mut r);
    }
    if let Some(Mine::Added { bind, .. }) = state.deleting.and_then(|i| state.mine.get(i)) {
        v.deleting = s(format!("Delete {}?", caps(bind).join(" + ")));
        v.deleting_text = s(format!(
            "{} goes away and {} does nothing again. It was added in Lituus, so your config doesn't have it.",
            describe(bind).title,
            caps(bind).join(" + ")
        ));
    }
    (v, r)
}

/// The config's own text of a bind: its lines in the file.
fn snippet(b: &Bind) -> String {
    let text = std::fs::read_to_string(&b.file).unwrap_or_default();
    let lines: Vec<&str> =
        text.lines().skip(b.line.saturating_sub(1)).take(b.end_line.max(b.line) - b.line + 1).collect();
    // As indented in the file, less the indent they share.
    let indent =
        lines.iter().filter(|l| !l.trim().is_empty()).map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
    lines.iter().map(|l| l.get(indent..).unwrap_or(l.trim())).collect::<Vec<_>>().join("\n")
}

/// The bind the dialog began with, on the keys it has now: the config's, Lituus's own, or a new
/// one (no keys yet).
fn base(state: &State, d: &Dialog) -> Option<Bind> {
    let mut bind = match d.target {
        Target::Config(i) => state.config.binds.get(i)?.clone(),
        Target::Added(i) => match state.mine.get(i)? {
            Mine::Added { bind, .. } => bind.clone(),
            Mine::Over { .. } => return None,
        },
        Target::New => Bind {
            mods: Vec::new(),
            key: String::new(),
            action: Action::Unread,
            flags: Default::default(),
            description: String::new(),
            file: state.file().path(),
            line: 0,
            end_line: 0,
            submap: String::new(),
            submap_reset: String::new(),
        },
    };
    if let Some((mods, key)) = &d.keys {
        bind.mods = mods.clone();
        bind.key = key.clone();
    }
    Some(bind)
}

/// What already has `keys` (other than `except`): one of the config's binds Lituus didn't turn
/// off, or one of Lituus's own that's on.
fn taken(state: &State, keys: &str, except: Target) -> Option<Target> {
    let norm = normalized_keys(keys);
    let config = state.config.binds.iter().enumerate().find(|(i, b)| {
        Target::Config(*i) != except && normalized_keys(&b.keys()) == norm && !matches!(state.over(b), Some(None))
    });
    if let Some((i, _)) = config {
        return Some(Target::Config(i));
    }
    state.mine.iter().enumerate().find_map(|(i, m)| match m {
        Mine::Added { bind, on: true } if Target::Added(i) != except && normalized_keys(&bind.keys()) == norm => {
            Some(Target::Added(i))
        }
        _ => None,
    })
}

/// The dialog's keys are new (recorded, and not the ones it began with).
fn keys_changed(state: &State, d: &Dialog) -> bool {
    let Some((mods, key)) = &d.keys else { return false };
    let was = match d.target {
        Target::Config(i) => state.config.binds.get(i).map(Bind::keys),
        Target::Added(i) => match state.mine.get(i) {
            Some(Mine::Added { bind, .. }) => Some(bind.keys()),
            _ => None,
        },
        Target::New => None,
    };
    let now = mods.iter().map(String::as_str).chain(std::iter::once(key.as_str())).collect::<Vec<_>>().join(" + ");
    was.is_none_or(|w| normalized_keys(&w) != normalized_keys(&now))
}

/// What has the dialog's new keys, if anything does.
fn conflict(state: &State, d: &Dialog) -> Option<Target> {
    if !keys_changed(state, d) {
        return None;
    }
    taken(state, &base(state, d)?.keys(), d.target)
}

/// The dialog's form is the bind it began with: saving it changes nothing of Lituus's.
fn unchanged(state: &State, d: &Dialog) -> bool {
    let Target::Config(i) = d.target else { return false };
    let Some(b) = state.config.binds.get(i) else { return false };
    let new = d.form.bind(b);
    d.unread && !d.replacing || new.action == b.action && new.flags == b.flags && new.description == b.description
}

/// Why the dialog can't be saved yet.
fn problem(state: &State, d: &Dialog) -> Option<&'static str> {
    if d.listening {
        return Some("Press the new shortcut, or Esc");
    }
    if let Target::Config(i) = d.target {
        // Unbinding it would take the wrong keys, or every bind on its keys.
        if state.config.binds.get(i).is_some_and(|b| b.key.is_empty()) {
            return Some("Lituus can't read its keys");
        }
        let restores = d.use_on && !keys_changed(state, d) && unchanged(state, d);
        if shares_keys(state, i) && !restores {
            return Some("Another shortcut in your config has these keys");
        }
    }
    if d.target == Target::New && d.keys.is_none() {
        return Some("Choose the keys and an action to save");
    }
    if conflict(state, d).is_some() && !d.replace {
        return Some("These keys are taken");
    }
    if d.unread && !d.replacing { None } else { d.form.problem() }
}

/// A target's bind in words, and where it is: for the conflict banner.
fn described_target(state: &State, t: Target) -> (String, String) {
    let dir = state.dir();
    match t {
        Target::Config(i) => {
            let b = &state.config.binds[i];
            let shown = match state.over(b) {
                Some(Some(new)) => new,
                _ => b,
            };
            (describe(shown).title, format!("From your config, {}.", from(b, &dir)))
        }
        Target::Added(i) => match state.mine.get(i) {
            Some(Mine::Added { bind, .. }) => (describe(bind).title, "Added in Lituus.".into()),
            _ => (String::new(), String::new()),
        },
        Target::New => (String::new(), String::new()),
    }
}

/// The dialog, and its lists of actions and directions (in `r`).
fn dialog_view(state: &State, d: &Dialog, r: &mut Rows) -> ShortcutDialog {
    let dir = state.dir();
    let Some(bind) = base(state, d) else { return ShortcutDialog::default() };
    let config_bind = match d.target {
        Target::Config(i) => state.config.binds.get(i),
        _ => None,
    };
    let f = &d.form;
    let mut v = ShortcutDialog { open: true, unread: d.unread && !d.replacing, ..Default::default() };
    v.keys = strings(caps(&bind));
    v.keys_label = s(caps(&bind).join(" + "));
    v.has_keys = !bind.key.is_empty();
    v.listening = d.listening;
    v.held = strings(d.held.iter().map(|m| key_name(m)).collect());
    v.listen_note = s(if d.unnamed {
        "Lituus can't name that key; press another"
    } else if d.held.is_empty() {
        "Hold the modifiers, then press a key"
    } else {
        "Now press a key"
    });
    if let Some(t) = conflict(state, d) {
        let (title, place) = described_target(state, t);
        v.conflict_title = s(format!("{} is already {title}", caps(&bind).join(" + ")));
        v.conflict_text = s(if d.replace { format!("{place} Saving replaces it.") } else { place });
        v.conflict_open = !d.replace;
    }
    let over = config_bind.and_then(|b| state.over(b));
    // Under the keys, when there's something to say about them.
    let config_index = match d.target {
        Target::Config(i) => Some(i),
        _ => None,
    };
    v.note = s(if d.target == Target::New {
        "It works as soon as you save it"
    } else if config_bind.is_some_and(|b| b.key.is_empty()) {
        "Lituus can't change it: your config makes its keys with Lua code Lituus doesn't read"
    } else if config_index.is_some_and(|i| shares_keys(state, i)) {
        "Hyprland turns off every shortcut on these keys at once, so Lituus can't change just this one"
    } else if d.unread && !d.replacing {
        "Lituus can't change it: your config makes it with Lua code Lituus doesn't read"
    } else if d.replacing {
        "Saving turns the one in your config off"
    } else {
        ""
    });
    v.title = s(if d.target == Target::New {
        "Add a shortcut".to_owned()
    } else if d.unread && !d.replacing {
        "Set in your config".to_owned()
    } else if d.replacing {
        "Replace the shortcut".to_owned()
    } else {
        describe(&f.bind(&bind)).title
    });
    // The actions: the config's own first when the dialog doesn't offer it.
    let mut kinds: Vec<String> = Vec::new();
    if let Some(keep) = &f.keep {
        kinds.push(format!("As in your config: {}", describe(&Bind { action: keep.clone(), ..bind.clone() }).title));
    }
    kinds.extend(KINDS.iter().map(|(_, label, _)| (*label).to_owned()));
    let offset = usize::from(f.keep.is_some());
    r.kinds = kinds.into_iter().map(SharedString::from).collect();
    v.kind = f.kind.map_or(0, |k| k + offset) as i32;
    v.field = s(match f.field() {
        Field::None => "",
        Field::Command => "command",
        Field::Workspace => "workspace",
        Field::Direction => "direction",
        Field::Special => "special",
    });
    v.follow_shown = f.kind.is_some_and(|k| KINDS[k].0 == "move-ws");
    v.command = s(&f.command);
    v.workspace = s(&f.workspace);
    v.follow = f.follow;
    r.directions = DIRECTIONS.iter().map(|(label, _)| SharedString::from(*label)).collect();
    v.direction = f.direction as i32;
    v.special = s(&f.special);
    v.description = s(&f.description);
    let flags = f.flags();
    v.locked = flags.locked;
    v.repeating = flags.repeating;
    v.release = flags.release;
    v.apps = flags.non_consuming;
    v.mouse = f.mouse();
    v.release_note = s(if v.mouse {
        "Not with a mouse drag"
    } else if flags.repeating {
        "Can't while it repeats"
    } else {
        "Instead of when the keys go down"
    });
    v.mouse_note = s("Not with a mouse drag");
    v.problem = s(problem(state, d).unwrap_or_default());
    // Where it comes from.
    let mine = shorten_home(&state.file().path().display().to_string());
    match (d.target, config_bind) {
        (Target::Config(_), Some(b)) => {
            if matches!(over, Some(Some(_))) {
                v.source = s(format!("{CHANGED}, saved in {mine}"));
                v.source_note = s(format!("Your config's version, {}:", from(b, &dir)));
                v.can_restore = !d.unread;
            } else {
                v.source = s(format!("{}, {}", shorten_home(&b.file.display().to_string()), lines(b)));
                v.source_under = s(if d.unread && !d.replacing {
                    "Change it there, or replace it here."
                } else if d.replacing {
                    "Saving turns this one off; the line stays as it is."
                } else if matches!(over, Some(None)) {
                    "Turned off in Lituus; the line stays as it is."
                } else {
                    "A change is saved in Lituus's file; this line stays as it is."
                });
            }
            v.snippet = s(snippet(b));
        }
        (Target::New, _) => v.source = s(format!("Saved in {mine}")),
        _ => v.source = s(format!("{ADDED}, saved in {mine}")),
    }
    v.use_on = d.use_on;
    v.use_shown = d.target != Target::New;
    v.use_hint = s(if matches!(d.target, Target::Added(_)) {
        "Off: Hyprland ignores it; Lituus keeps it"
    } else {
        "Off: Hyprland ignores it; your config keeps it"
    });
    v
}

/// Opens the dialog for a row.
fn open(state: &mut State, target: Target) {
    let (bind, unread, use_on) = match target {
        Target::Config(i) => {
            let Some(b) = state.config.binds.get(i) else { return };
            let over = state.over(b).cloned();
            let shown = match &over {
                Some(Some(new)) => new.clone(),
                _ => b.clone(),
            };
            (shown, b.action == Action::Unread && !matches!(over, Some(Some(_))), !matches!(over, Some(None)))
        }
        Target::Added(i) => match state.mine.get(i) {
            Some(Mine::Added { bind, on }) => (bind.clone(), false, *on),
            _ => return,
        },
        Target::New => return,
    };
    state.dialog = Some(Dialog { unread, use_on, ..Dialog::new(target, Form::of(&bind)) });
}

/// Saves the dialog.
fn save(weak: Option<&slint::Weak<MainWindow>>, state: &mut State) {
    let Some(d) = state.dialog.clone() else { return };
    if problem(state, &d).is_some() {
        return;
    }
    close(state);
    if d.target == Target::New || keys_changed(state, &d) {
        return save_keys(weak, state, &d);
    }
    match d.target {
        Target::Config(i) => {
            let Some(b) = state.config.binds.get(i).cloned() else { return };
            let new = d.form.bind(&b);
            // The config's own version again (or one Lituus can't read, kept): nothing of
            // Lituus's left.
            let same = unchanged(state, &d);
            let (mine, lua) = if !d.use_on {
                with_over(state, &b, None)
            } else if same {
                without_over(state, &b)
            } else {
                with_over(state, &b, Some(new))
            };
            if mine != state.mine {
                change(weak, state, mine, lua);
            }
        }
        Target::Added(i) => {
            let Some(Mine::Added { bind, .. }) = state.mine.get(i).cloned() else { return };
            let new = d.form.bind(&bind);
            let on = d.use_on;
            let mut mine = state.mine.clone();
            mine[i] = Mine::Added { bind: new.clone(), on };
            let lua = format!(
                "hl.unbind({}) {}",
                lua_string(&bind.keys()),
                if on { new.to_lua().unwrap_or_default() } else { String::new() }
            );
            change(weak, state, mine, Some(lua));
        }
        Target::New => {}
    }
}

/// Saves a shortcut on new keys: added, or one of the config's (turned off on its old keys) or
/// Lituus's own moved to them. What had the keys is replaced: a bind of the config's is changed
/// to this one, one of Lituus's own goes.
fn save_keys(weak: Option<&slint::Weak<MainWindow>>, state: &mut State, d: &Dialog) {
    let Some(base) = base(state, d) else { return };
    let mut new = d.form.bind(&base);
    new.file = state.file().path();
    new.line = 0;
    new.end_line = 0;
    let mut lua = Vec::new();
    let conflict = conflict(state, d);
    // Lituus's own that go: the dialog's own (it moves) and the one it replaces.
    let gone: Vec<usize> = [d.target, conflict.unwrap_or(Target::New)]
        .iter()
        .filter_map(|t| match t {
            Target::Added(i) => Some(*i),
            _ => None,
        })
        .collect();
    if let Target::Added(i) = d.target
        && let Some(Mine::Added { bind, .. }) = state.mine.get(i)
    {
        lua.push(format!("hl.unbind({})", lua_string(&bind.keys())));
    }
    let mut mine: Vec<Mine> =
        state.mine.iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, m)| m.clone()).collect();
    // One of the config's binds is turned off on its old keys.
    if let Target::Config(i) = d.target {
        let Some(b) = state.config.binds.get(i) else { return };
        let norm = normalized_keys(&b.keys());
        mine.retain(|m| !matches!(m, Mine::Over { .. } if m.keys() == norm));
        mine.push(Mine::Over { keys: b.keys(), bind: None });
        lua.push(format!("hl.unbind({})", lua_string(&b.keys())));
    }
    // The config's bind on the new keys becomes this one.
    let mut placed = false;
    if let Some(Target::Config(j)) = conflict {
        let Some(b) = state.config.binds.get(j) else { return };
        let norm = normalized_keys(&b.keys());
        mine.retain(|m| !matches!(m, Mine::Over { .. } if m.keys() == norm));
        mine.push(Mine::Over {
            keys: b.keys(),
            bind: d.use_on.then(|| Bind { mods: b.mods.clone(), key: b.key.clone(), ..new.clone() }),
        });
        placed = true;
    }
    if !placed {
        mine.push(Mine::Added { bind: new.clone(), on: d.use_on });
    }
    lua.push(format!("hl.unbind({})", lua_string(&new.keys())));
    if d.use_on {
        lua.push(new.to_lua().unwrap_or_default());
    }
    change(weak, state, mine, Some(lua.join(" ")));
}

/// The dialog closes; Hyprland's shortcuts work again if they were paused.
fn close(state: &mut State) {
    state.dialog = None;
    pause(state, false);
}

/// The layout of Hyprland's main keyboard now (it may have switched since the last time); the one
/// read before if Hyprland doesn't say.
fn read_keymap(state: &mut State) {
    if let Some(keymap) =
        state.hypr.as_ref().and_then(|h| h.devices().ok()).and_then(|d| d.main_keyboard().and_then(Keymap::of))
    {
        state.keymap = Some(keymap);
    }
}

/// Pauses Hyprland's own shortcuts while the dialog listens for keys, or lets them work again.
fn pause(state: &mut State, on: bool) {
    if state.paused == on {
        return;
    }
    state.paused = on;
    let lua = state.lua();
    if let Some(h) = &state.hypr {
        let done = match (lua, on) {
            (true, true) => h.eval(shortcut_edit::PAUSE),
            (true, false) => h.eval(shortcut_edit::RESUME),
            (false, true) => h.request(shortcut_edit::PAUSE_CONF).map(|_| ()),
            (false, false) => h.request(shortcut_edit::RESUME_CONF).map(|_| ()),
        };
        if let Err(e) = done {
            state.message = Some(format!("Hyprland's shortcuts couldn't be paused: {e}."));
        }
    }
}

/// The row's switch: the config's bind or Lituus's own turned off, or on again.
fn toggle(weak: Option<&slint::Weak<MainWindow>>, state: &mut State, target: Target) {
    match target {
        Target::Config(i) => {
            let Some(b) = state.config.binds.get(i).cloned() else { return };
            // Turning it off unbinds its keys: refused when they aren't known, or when another of
            // the config's binds is on them too, which would go with it.
            let (mine, lua) = if matches!(state.over(&b), Some(None)) {
                without_over(state, &b)
            } else if b.key.is_empty() {
                state.message = Some(
                    "Lituus can't turn this one off: your config makes its keys with Lua code Lituus doesn't read."
                        .into(),
                );
                return;
            } else if shares_keys(state, i) {
                state.message = Some(format!(
                    "Your config has more than one shortcut on {}, and Hyprland turns them off together. \
                     Change them in your config.",
                    caps(&b).join(" + ")
                ));
                return;
            } else {
                with_over(state, &b, None)
            };
            change(weak, state, mine, lua);
        }
        Target::Added(i) => {
            let Some(Mine::Added { bind, on }) = state.mine.get(i).cloned() else { return };
            let mut mine = state.mine.clone();
            mine[i] = Mine::Added { bind: bind.clone(), on: !on };
            let lua =
                if on { format!("hl.unbind({})", lua_string(&bind.keys())) } else { bind.to_lua().unwrap_or_default() };
            change(weak, state, mine, Some(lua));
        }
        Target::New => {}
    }
}

/// The dialog's form, changed by one of its controls.
fn edit(state: &mut State, verb: &str, arg: &str) {
    let Some(d) = &mut state.dialog else { return };
    let f = &mut d.form;
    match verb {
        "d-kind" => {
            let i: usize = arg.parse().unwrap_or(0);
            let offset = usize::from(f.keep.is_some());
            f.kind = if i < offset { None } else { Some(i - offset).filter(|k| *k < KINDS.len()) };
        }
        "d-command" => f.command = arg.to_owned(),
        "d-workspace" => f.workspace = arg.to_owned(),
        "d-special" => f.special = arg.to_owned(),
        "d-direction" => f.direction = arg.parse().unwrap_or(0),
        "d-follow" => f.follow = !f.follow,
        "d-description" => f.description = arg.to_owned(),
        "d-flag" => match arg {
            "locked" => f.flags.locked = !f.flags.locked,
            "repeating" => f.flags.repeating = !f.flags.repeating,
            "release" => f.flags.release = !f.flags.release,
            "apps" => f.flags.non_consuming = !f.flags.non_consuming,
            _ => {}
        },
        "d-use" => d.use_on = !d.use_on,
        "d-replace" => {
            d.replacing = true;
            f.kind = Some(0);
            f.keep = None;
        }
        _ => {}
    }
}

pub fn act(weak: &slint::Weak<MainWindow>, state: &mut State, verb: &str, arg: &str) {
    act_with(Some(weak), state, verb, arg);
}

fn act_with(weak: Option<&slint::Weak<MainWindow>>, state: &mut State, verb: &str, arg: &str) {
    let target = Target::parse(arg);
    match verb {
        "query" => state.query = arg.to_owned(),
        "refresh" => {
            if let Some(weak) = weak {
                refresh(weak);
            }
        }
        "open" if state.editable() => {
            if let Some(t) = target {
                open(state, t);
            }
        }
        "toggle" if state.editable() => {
            if let Some(t) = target {
                toggle(weak, state, t);
            }
        }
        "restore" => {
            if let Some(Target::Config(i)) = target
                && let Some(b) = state.config.binds.get(i).cloned()
            {
                let (mine, lua) = without_over(state, &b);
                change(weak, state, mine, lua);
            }
        }
        "delete" => {
            if let Some(Target::Added(i)) = target {
                state.deleting = Some(i);
            }
        }
        "delete-yes" => {
            if let Some(i) = state.deleting.take()
                && let Some(Mine::Added { bind, .. }) = state.mine.get(i).cloned()
            {
                let mut mine = state.mine.clone();
                mine.remove(i);
                change(weak, state, mine, Some(format!("hl.unbind({})", lua_string(&bind.keys()))));
            }
        }
        "delete-no" => state.deleting = None,
        "d-save" => save(weak, state),
        "d-cancel" => close(state),
        "add" if state.editable() => {
            state.dialog = Some(Dialog { listening: true, ..Dialog::new(Target::New, Form::default()) });
            read_keymap(state);
            pause(state, true);
        }
        "d-listen" => {
            if let Some(d) = &mut state.dialog {
                d.listening = true;
                d.held.clear();
                d.unnamed = false;
                read_keymap(state);
                pause(state, true);
            }
        }
        // A key pressed while listening: its text and the modifiers held ("MS": Meta and Shift).
        "d-key" => {
            let (text, flags) = arg.split_once('\t').unwrap_or((arg, ""));
            let key = shortcut_edit::key_by_layout(text, state.keymap.as_ref());
            let Some(d) = &mut state.dialog else { return };
            if let Some(m) = shortcut_edit::modifier(text) {
                if !d.held.iter().any(|h| h == m) {
                    d.held.push(m.to_owned());
                }
                return;
            }
            match key {
                Some(key) => {
                    d.keys = Some((shortcut_edit::recorded(flags, &d.held), key));
                    d.listening = false;
                    d.held.clear();
                    d.replace = false;
                    pause(state, false);
                }
                None => d.unnamed = true,
            }
        }
        "d-key-up" => {
            if let Some(d) = &mut state.dialog
                && let Some(m) = shortcut_edit::modifier(arg)
            {
                d.held.retain(|h| h != m);
            }
        }
        // Esc while listening: the keys stay as they were.
        "d-stop" => {
            if let Some(d) = &mut state.dialog {
                d.listening = false;
                d.held.clear();
                pause(state, false);
            }
        }
        "d-clear" => {
            if let Some(d) = &mut state.dialog {
                d.keys = None;
                d.held.clear();
                d.replace = false;
            }
        }
        "d-replace-keys" => {
            if let Some(d) = &mut state.dialog {
                d.replace = true;
            }
        }
        "d-restore" => {
            // The form takes the config's version; Save puts it back.
            if let Some(d) = &mut state.dialog
                && let Target::Config(i) = d.target
                && let Some(b) = state.config.binds.get(i)
            {
                d.form = Form::of(b);
            }
        }
        _ if verb.starts_with("d-") => edit(state, verb, arg),
        _ => {}
    }
}

thread_local! {
    /// The rows, and the dialog's lists of actions and directions (`rows`): the window renders
    /// again now and then (a network's signal, a device), and a row (or the open list) built again
    /// between a click's press and its release lost the click.
    static ROWS: rows::List<ShortcutRow> = rows::List::default();
    static KINDS_SHOWN: rows::List<SharedString> = rows::List::default();
    static DIRECTIONS_SHOWN: rows::List<SharedString> = rows::List::default();
}

/// The page's lists (`rows`), apart from its view.
#[derive(Debug, Default)]
pub struct Rows {
    /// The shortcuts and their groups' labels.
    pub rows: Vec<ShortcutRow>,
    /// The dialog's actions and directions.
    pub kinds: Vec<SharedString>,
    pub directions: Vec<SharedString>,
}

/// Binds the page's lists, once.
pub fn bind_rows(window: &MainWindow) {
    let g = slint::ComponentHandle::global::<ShortcutsRows>(window);
    ROWS.with(|l| g.set_rows(rows::model(l)));
    KINDS_SHOWN.with(|l| g.set_kinds(rows::model(l)));
    DIRECTIONS_SHOWN.with(|l| g.set_directions(rows::model(l)));
}

/// The page, while it's open.
pub fn render(window: &MainWindow, state: &State) {
    let (v, r) = view(state);
    window.set_shortcuts(v);
    ROWS.with(|l| rows::show(l, r.rows));
    KINDS_SHOWN.with(|l| rows::show(l, r.kinds));
    DIRECTIONS_SHOWN.with(|l| rows::show(l, r.directions));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lituus-shortcuts-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// What the page reads from the config in `d`, for a Hyprland of `version`.
    fn read_at(d: &Path, version: Option<&lituus_hypr::Version>, live: Option<Vec<LiveBind>>) -> Read {
        let lua = reads_lua(version, d);
        Ok((read_binds(d, lua), ConfigFile::new(d, lua).read(), live, Hyprland::at(d), lua))
    }

    fn state_with(name: &str, config: &str, live: Option<&str>) -> (State, PathBuf) {
        let d = dir(name);
        std::fs::write(d.join("hyprland.lua"), config).unwrap();
        let mut state = State { hypr_dir: Some(d.clone()), ..Default::default() };
        let live = live.map(|l| serde_json::from_str(l).unwrap());
        loaded(&mut state, read_at(&d, None, live));
        (state, d)
    }

    fn titles(r: &Rows) -> Vec<String> {
        r.rows.iter().map(|r| if r.label.is_empty() { r.title.to_string() } else { format!("# {}", r.label) }).collect()
    }

    /// Hyprland 0.57's example config, in words and in groups.
    #[test]
    fn the_default_config_in_words() {
        let (state, d) = state_with(
            "default",
            include_str!("../../hypr/tests/fixtures/default.lua"),
            Some(include_str!("../../hypr/tests/fixtures/binds.json")),
        );
        let (v, rows) = view(&state);
        assert_eq!(v.state, "list");
        // Its 48, and the one made with hyprctl eval (Super + Shift + B), counted the same everywhere.
        assert_eq!(v.sub, "49 shortcuts");
        assert_eq!(status(&state), "49");
        assert_eq!(v.hero.name, "Super is your main key");
        assert_eq!(v.hero.meta, "39 of 49 shortcuts use it");
        let t = titles(&rows);
        let at = |s: &str| t.iter().position(|x| x == s).unwrap_or_else(|| panic!("{s}: {t:?}"));
        for (title, group) in [
            ("Open Kitty", "# APPS"),
            ("Open Dolphin", "# APPS"),
            ("Open the app launcher", "# APPS"),
            ("Close window", "# WINDOWS"),
            ("Float or tile window", "# WINDOWS"),
            ("Switch split direction", "# WINDOWS"),
            ("Move window by dragging", "# WINDOWS"),
            ("Go to workspace 10", "# WORKSPACES"),
            ("Move window to the scratchpad", "# WORKSPACES"),
            ("Show the scratchpad", "# WORKSPACES"),
            ("Go to the next workspace", "# WORKSPACES"),
            ("Focus the window on the left", "# FOCUS"),
            ("Turn the volume up", "# MEDIA KEYS"),
            ("Mute the microphone", "# MEDIA KEYS"),
            ("Make the screen brighter", "# MEDIA KEYS"),
            ("Previous track", "# MEDIA KEYS"),
            ("Exit Hyprland", "# SESSION"),
            ("Open Firefox", "# NOT IN YOUR CONFIG"),
        ] {
            let i = at(title);
            let label = t[..i].iter().rev().find(|x| x.starts_with("# ")).unwrap();
            assert_eq!(label, group, "{title}");
        }
        use slint::Model;
        let row = |title: &str| rows.rows.iter().find(|r| r.title == title).unwrap();
        let ws10 = row("Go to workspace 10");
        assert_eq!(ws10.keys.iter().collect::<Vec<_>>(), ["Super", "0"]);
        assert_eq!(ws10.from, "hyprland.lua · line 288");
        let volume = row("Turn the volume up");
        assert_eq!(volume.keys.iter().collect::<Vec<_>>(), ["Volume up"]);
        assert_eq!(volume.options, "Repeats · On the lock screen");
        assert!(volume.mono && volume.detail.starts_with("wpctl set-volume"));
        assert_eq!(row("Move window by dragging").keys.iter().collect::<Vec<_>>(), ["Super", "Left button"]);
        assert_eq!(row("Open Firefox").keys.iter().collect::<Vec<_>>(), ["Super", "Shift", "B"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The binds other pages wrote to Lituus's file (Accessibility's keys, Power's lid) are
    /// Lituus's, with the page that sets them, which a click opens; no longer "made while
    /// Hyprland runs". The user's own bind on the same keys says Lituus's runs too (D-115, S-417).
    #[test]
    fn lituus_keys_are_listed_as_lituus_own() {
        let d = dir("lituus-own");
        std::fs::write(
            d.join("hyprland.lua"),
            "hl.bind(\"SUPER + Q\", hl.dsp.window.close())\nhl.bind(\"SUPER + equal\", hl.dsp.exec_cmd(\"wl-zoom\"))\n\
             require(\"lituus\")\n",
        )
        .unwrap();
        let file = ConfigFile::new(&d, true);
        let keys = crate::accessibility::Choices { keys: [true, true, false], ..Default::default() };
        file.write_section("Accessibility", &crate::accessibility::part(&keys, true, "lituus")).unwrap();
        file.write_section(
            "Power",
            "-- Written by Lituus (Power). Change it in Lituus: the lid and the power button.\n\
             hl.bind(\"switch:on:Lid Switch\", hl.dsp.exec_cmd(\"lituus --lid\"), { locked = true })\n",
        )
        .unwrap();
        let live = r#"[{"modmask": 64, "key": "Q"}, {"modmask": 64, "key": "equal"}, {"modmask": 64, "key": "equal"},
                       {"modmask": 64, "key": "minus"}]"#;
        // The screen reader's key is off on Accessibility: not in the file, listed off.
        let mut state = State { hypr_dir: Some(d.clone()), access_off: [false, false, true], ..Default::default() };
        loaded(&mut state, read_at(&d, None, Some(serde_json::from_str(live).unwrap())));
        let (_, rows) = view(&state);
        let t = titles(&rows);
        assert!(!t.iter().any(|x| x == "# NOT IN YOUR CONFIG"), "{t:?}");
        let lituus = t.iter().position(|x| x == "# LITUUS'S").unwrap_or_else(|| panic!("{t:?}"));
        assert_eq!(
            t[lituus + 1..lituus + 5],
            ["Zoom in", "Zoom out", "Turn the screen reader on or off", "Lock or suspend when the lid closes"],
            "{t:?}"
        );
        // Accessibility's keys have their switch, which works as there; Power's lid has none.
        let zoom = row(&rows, "Zoom in");
        assert_eq!(
            (zoom.id.as_str(), zoom.from.as_str(), zoom.link, zoom.page_switch, zoom.on),
            ("page:accessibility:0", "Set on Accessibility ›", true, true, true)
        );
        let reader = row(&rows, "Turn the screen reader on or off");
        assert_eq!((reader.id.as_str(), reader.on, reader.keys.row_count()), ("page:accessibility:2", false, 3));
        let lid = row(&rows, "Lock or suspend when the lid closes");
        assert_eq!((lid.id.as_str(), lid.page_switch), ("page:power", false));
        use slint::Model;
        let group = rows.rows.iter().find(|r| r.label == "LITUUS'S").unwrap();
        assert_eq!(group.detail, "Set on Lituus's pages, in its own file; change them there");
        // The user's Super =: both run.
        let theirs = row(&rows, "Open Wl-zoom");
        assert!(theirs.warn && theirs.options.ends_with("Lituus's Super = runs too"), "{theirs:?}");
        assert!(!row(&rows, "Close window").warn);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn search_and_what_isnt_in_effect() {
        let (mut state, d) = state_with(
            "search",
            "hl.bind(\"SUPER + Q\", hl.dsp.window.close())\nhl.bind(\"SUPER + T\", function() end)\n\
             if false then\n  hl.bind(\"SUPER + X\", hl.dsp.exit())\nend\n",
            Some(r#"[{"modmask": 64, "key": "Q"}, {"modmask": 64, "key": "T"}]"#),
        );
        let (v, rows) = view(&state);
        assert_eq!(v.sub, "3 shortcuts · 1 not in effect");
        let exit = rows.rows.iter().find(|r| r.title == "Exit Hyprland").unwrap();
        assert!(exit.warn && exit.options == "Not in effect now");
        assert_eq!(exit.summary, "Not in effect now · hyprland.lua · line 4");
        let unread = rows.rows.iter().find(|r| r.unread).unwrap();
        assert_eq!((unread.title.as_str(), unread.from.as_str()), ("Set in your config", "hyprland.lua · line 2"));
        state.query = "close".into();
        assert_eq!(titles(&view(&state).1), ["# WINDOWS", "Close window"]);
        state.query = "super + t".into();
        assert_eq!(view(&state).0.count, "1 shortcut matches");
        state.query = "nothing like it".into();
        assert_eq!(view(&state).0.count, "No shortcut matches");
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn row(r: &Rows, title: &str) -> ShortcutRow {
        r.rows.iter().find(|row| row.title == title).cloned().unwrap_or_else(|| panic!("{title}: {:?}", titles(r)))
    }

    /// Reads the page again, as after Hyprland applied the change (without the live list).
    fn reread(state: &mut State, d: &Path) {
        let query = std::mem::take(&mut state.query);
        loaded(state, read_at(d, None, None));
        state.query = query;
    }

    /// Changing a bind of the config: Lituus's part unbinds it and binds the new one, the row says
    /// so, and Back to your config's version takes it away again.
    #[test]
    fn changing_a_shortcut() {
        let config = "local mainMod = \"SUPER\"\nhl.bind(mainMod .. \" + D\", hl.dsp.exec_cmd(\"kitty\"))\n\
                      hl.bind(mainMod .. \" + J\", hl.dsp.layout(\"togglesplit\"))\nrequire(\"lituus\")\n";
        let (mut state, d) = state_with("change", config, None);
        let id = row(&view(&state).1, "Open Kitty").id.to_string();
        act_with(None, &mut state, "open", &id);
        let dv = view(&state).0.dialog;
        assert!(dv.open && !dv.unread);
        assert_eq!((dv.field.as_str(), dv.command.as_str(), dv.note.as_str()), ("command", "kitty", ""));
        assert!(dv.source.ends_with("hyprland.lua, line 2") && dv.use_shown, "{}", dv.source);
        assert_eq!(dv.snippet, "hl.bind(mainMod .. \" + D\", hl.dsp.exec_cmd(\"kitty\"))");
        act_with(None, &mut state, "d-command", "fuzzel");
        act_with(None, &mut state, "d-flag", "locked");
        act_with(None, &mut state, "d-description", "Open the app launcher");
        act_with(None, &mut state, "d-save", "");
        assert!(state.dialog.is_none());
        let written = state.file().read_section(SECTION).unwrap();
        assert!(
            written.contains("hl.unbind(\"SUPER + D\")\nhl.bind(\"SUPER + D\", hl.dsp.exec_cmd(\"fuzzel\"), { locked = true, description = \"Open the app launcher\" })"),
            "{written}"
        );
        reread(&mut state, &d);
        let (v, rows) = view(&state);
        let r = row(&rows, "Open the app launcher");
        assert_eq!((r.from.as_str(), r.marker, r.can_restore), ("Changed in Lituus", true, true));
        assert_eq!(v.sub, "2 shortcuts · 1 changed in Lituus");
        // Lituus's file loads after the config's binds: no banner.
        assert_eq!(v.banner_title, "");
        act_with(None, &mut state, "restore", &r.id);
        reread(&mut state, &d);
        assert!(state.mine.is_empty());
        assert_eq!(row(&view(&state).1, "Open Kitty").from, "hyprland.lua · line 2");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The switch turns a bind off, and on again; with Lituus's file loaded before the binds, the
    /// banner says the change doesn't take effect.
    #[test]
    fn turning_one_off_and_the_load_order() {
        let config = "require(\"lituus\")\nhl.bind(\"SUPER + J\", hl.dsp.layout(\"togglesplit\"))\n";
        let (mut state, d) = state_with("off", config, None);
        let id = row(&view(&state).1, "Switch split direction").id.to_string();
        act_with(None, &mut state, "toggle", &id);
        reread(&mut state, &d);
        let (v, rows) = view(&state);
        let r = row(&rows, "Switch split direction");
        assert_eq!((r.on, r.from.as_str()), (false, "Turned off in Lituus"));
        assert_eq!(v.banner_title, "1 change here doesn't take effect");
        assert!(v.banner_text.starts_with("hyprland.lua loads Lituus's file on line 1"), "{}", v.banner_text);
        act_with(None, &mut state, "toggle", &id);
        reread(&mut state, &d);
        assert!(row(&view(&state).1, "Switch split direction").on);
        assert!(state.mine.is_empty());
        // The dialog's Enabled switch does the same when it's saved.
        act_with(None, &mut state, "open", &id);
        act_with(None, &mut state, "d-use", "");
        act_with(None, &mut state, "d-save", "");
        reread(&mut state, &d);
        assert!(!row(&view(&state).1, "Switch split direction").on);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A bind in a file the config loads after Lituus's (R6-5): it runs later too, and the banner
    /// names where it is. Before, only binds in the file with the load line counted.
    #[test]
    fn a_bind_in_a_file_loaded_later_wins_too() {
        let (mut state, d) = state_with("later-file", "require(\"lituus\")\nrequire(\"binds\")\n", None);
        std::fs::write(d.join("binds.lua"), "hl.bind(\"SUPER + J\", hl.dsp.layout(\"togglesplit\"))\n").unwrap();
        reread(&mut state, &d);
        let id = row(&view(&state).1, "Switch split direction").id.to_string();
        act_with(None, &mut state, "toggle", &id);
        reread(&mut state, &d);
        let v = view(&state).0;
        assert_eq!(v.banner_title, "1 change here doesn't take effect");
        assert!(v.banner_text.contains("before your shortcuts at binds.lua, line 1"), "{}", v.banner_text);
        // Loaded before Lituus's file: Lituus's change holds.
        std::fs::write(d.join("hyprland.lua"), "require(\"binds\")\nrequire(\"lituus\")\n").unwrap();
        reread(&mut state, &d);
        assert_eq!(view(&state).0.banner_title, "");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A hyprlang config (Hyprland before 0.55): Lituus's part goes to lituus.conf, sourced at the
    /// end, as `unbind`/`bind` lines, and reads back the same.
    #[test]
    fn a_hyprlang_config() {
        let d = dir("hyprlang");
        std::fs::write(
            d.join("hyprland.conf"),
            "$mainMod = SUPER\nbind = $mainMod, J, togglesplit,\nbind = $mainMod, Q, exec, kitty\nsource = ./lituus.conf\n",
        )
        .unwrap();
        let mut state = State { hypr_dir: Some(d.clone()), ..Default::default() };
        let version = lituus_hypr::Version { version: "0.54.3".into(), ..Default::default() };
        loaded(&mut state, read_at(&d, Some(&version), None));
        assert!(state.editable());
        let id = row(&view(&state).1, "Switch split direction").id.to_string();
        act_with(None, &mut state, "toggle", &id);
        reread(&mut state, &d);
        let written = std::fs::read_to_string(d.join("lituus.conf")).unwrap();
        assert!(
            written.contains("# Written by Lituus (Shortcuts)") && written.contains("unbind = SUPER, J\n"),
            "{written}"
        );
        let (v, rows) = view(&state);
        assert_eq!(row(&rows, "Switch split direction").from, "Turned off in Lituus");
        // Loaded on line 4, after the binds: nothing to warn about.
        assert_eq!(state.loads, Some((d.join("hyprland.conf"), 4)));
        assert_eq!(v.banner_title, "");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A bind made by Lua Lituus doesn't read: kept, turned off, or replaced by a new one.
    #[test]
    fn a_bind_lituus_cant_read() {
        let config = "hl.bind(\"SUPER + T\", function() end)\n";
        let (mut state, d) = state_with("unread", config, None);
        let id = row(&view(&state).1, "Set in your config").id.to_string();
        act_with(None, &mut state, "open", &id);
        assert!(view(&state).0.dialog.unread);
        act_with(None, &mut state, "d-replace", "");
        let dv = view(&state).0.dialog;
        assert!(!dv.unread && dv.title == "Replace the shortcut");
        // A command to run is needed before it saves.
        act_with(None, &mut state, "d-save", "");
        assert!(state.dialog.is_some());
        act_with(None, &mut state, "d-command", "foot");
        act_with(None, &mut state, "d-save", "");
        reread(&mut state, &d);
        // Not loaded by the config: the page says so.
        let (v, rows) = view(&state);
        assert!(v.not_loaded);
        assert_eq!(row(&rows, "Open Foot").from, "Changed in Lituus");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// On a Swiss keyboard Shift+1 types "+": the shortcut is Super + Shift + 1, as Hyprland
    /// matches it. ä is a key of its own there, and shows as Ä.
    #[test]
    fn keys_by_the_layout_in_use() {
        let (mut state, d) = state_with("layout", "require(\"lituus\")\n", None);
        act_with(None, &mut state, "add", "");
        state.keymap = Keymap::new("ch", "", "");
        let keys = |state: &State| state.dialog.as_ref().and_then(|d| d.keys.clone());
        act_with(None, &mut state, "d-key", "+\tMS");
        assert_eq!(keys(&state), Some((vec!["SUPER".to_owned(), "SHIFT".to_owned()], "1".to_owned())));
        act_with(None, &mut state, "d-listen", "");
        act_with(None, &mut state, "d-key", "ä\tM");
        assert_eq!(keys(&state), Some((vec!["SUPER".to_owned()], "adiaeresis".to_owned())));
        assert_eq!(key_name("adiaeresis"), "Ä");
        act_with(None, &mut state, "d-listen", "");
        act_with(None, &mut state, "d-key", "z\tM");
        assert_eq!(keys(&state).unwrap().1, "Z");
        // Super + AltGr + 2 types "@" there: AltGr is MOD5 (it came with Alt's flag), the key is 2.
        act_with(None, &mut state, "d-listen", "");
        let altgr = SharedString::from(slint::platform::Key::AltGr);
        act_with(None, &mut state, "d-key", &format!("{altgr}\tMA"));
        act_with(None, &mut state, "d-key", "@\tMA");
        assert_eq!(keys(&state), Some((vec!["SUPER".to_owned(), "MOD5".to_owned()], "2".to_owned())));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Adding a shortcut: its keys pressed (Hyprland's own paused meanwhile), an action, saved as
    /// Lituus's own; keys that are taken are replaced only when asked.
    #[test]
    fn adding_a_shortcut() {
        use slint::Model;
        let config = "hl.bind(\"SUPER + Q\", hl.dsp.window.close())\nrequire(\"lituus\")\n";
        let (mut state, d) = state_with("add", config, None);
        act_with(None, &mut state, "add", "");
        assert!(state.paused);
        let dv = view(&state).0.dialog;
        assert!(dv.listening && dv.title == "Add a shortcut");
        let meta = SharedString::from(slint::platform::Key::Meta);
        act_with(None, &mut state, "d-key", &format!("{meta}\tM"));
        assert_eq!(view(&state).0.dialog.listen_note, "Now press a key");
        act_with(None, &mut state, "d-key", "q\tM");
        assert!(!state.paused);
        // Super + Q is Close window: Save waits until it's replaced or other keys are chosen.
        let dv = view(&state).0.dialog;
        assert_eq!(dv.conflict_title, "Super + Q is already Close window");
        assert_eq!(dv.problem, "These keys are taken");
        act_with(None, &mut state, "d-listen", "");
        act_with(None, &mut state, "d-key", "B\tMS");
        let dv = view(&state).0.dialog;
        assert_eq!((dv.conflict_title.as_str(), dv.problem.as_str()), ("", "Type the command to run"));
        act_with(None, &mut state, "d-command", "firefox");
        act_with(None, &mut state, "d-save", "");
        reread(&mut state, &d);
        let r = row(&view(&state).1, "Open Firefox");
        assert_eq!((r.from.as_str(), r.can_delete), ("Added in Lituus", true));
        assert_eq!(r.keys.iter().collect::<Vec<_>>(), ["Super", "Shift", "B"]);
        // Then on Super + Q after all, replacing Close window.
        act_with(None, &mut state, "open", &r.id);
        act_with(None, &mut state, "d-listen", "");
        act_with(None, &mut state, "d-key", "Q\tM");
        act_with(None, &mut state, "d-replace-keys", "");
        assert_eq!(view(&state).0.dialog.problem, "");
        act_with(None, &mut state, "d-save", "");
        reread(&mut state, &d);
        let (_, rows) = view(&state);
        assert_eq!(row(&rows, "Open Firefox").from, "Changed in Lituus");
        assert!(titles(&rows).iter().all(|t| t != "Close window"), "{:?}", titles(&rows));
        // Lituus's own went with the move; the config's Super + Q is changed instead.
        assert!(state.mine.iter().all(|m| matches!(m, Mine::Over { .. })), "{:?}", state.mine);
        // Delete is only for Lituus's own: back to the config's version instead.
        let id = row(&rows, "Open Firefox").id.to_string();
        act_with(None, &mut state, "restore", &id);
        reread(&mut state, &d);
        assert!(state.mine.is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Shortcuts lists the config Hyprland reads and writes the file the other pages write: one
    /// decision for all (`reads_lua`), by Hyprland's version and the config there.
    #[test]
    fn shortcuts_and_the_other_pages_agree_on_lua_or_hyprlang() {
        let version = |v: &str| lituus_hypr::Version { version: v.into(), ..Default::default() };
        // Hyprland 0.54 with a hyprland.lua written ahead of the upgrade: it reads hyprland.conf.
        let d = dir("two-ways-054");
        std::fs::write(d.join("hyprland.conf"), "bind = SUPER, Q, killactive,\n").unwrap();
        std::fs::write(d.join("hyprland.lua"), "hl.bind(\"SUPER + J\", hl.dsp.layout(\"togglesplit\"))\n").unwrap();
        let mut state = State { hypr_dir: Some(d.clone()), ..Default::default() };
        loaded(&mut state, read_at(&d, Some(&version("0.54.2")), None));
        assert_eq!(state.file(), ConfigFile::new(&d, false));
        assert_eq!(titles(&view(&state).1), ["# WINDOWS", "Close window"]);
        assert_eq!(view(&state).0.hero.detail, d.join("hyprland.conf").display().to_string());
        // Hyprland 0.56 and only a hyprland.conf: its old parser reads that. (0.57 has none.)
        std::fs::remove_file(d.join("hyprland.lua")).unwrap();
        loaded(&mut state, read_at(&d, Some(&version("0.56.2")), None));
        assert_eq!(state.file(), ConfigFile::new(&d, false));
        let id = row(&view(&state).1, "Close window").id.to_string();
        act_with(None, &mut state, "toggle", &id);
        assert!(std::fs::read_to_string(d.join("lituus.conf")).unwrap().contains("unbind = SUPER, Q\n"));
        assert!(!d.join("lituus.lua").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A command from a name Lituus followed (a global of another file) is written as it is; one
    /// it didn't follow isn't written as `nil`: the bind is unread, and Hyprland reloads instead.
    #[test]
    fn a_command_lituus_didnt_read_isnt_written_as_nil() {
        let config = "require(\"vars\")\nlocal browser = os.getenv(\"BROWSER\") or \"firefox\"\n\
                      hl.bind(\"SUPER + Return\", hl.dsp.exec_cmd(terminal))\n\
                      hl.bind(\"SUPER + B\", hl.dsp.exec_cmd(browser))\nrequire(\"lituus\")\n";
        let (mut state, d) = state_with("nil", config, None);
        std::fs::write(d.join("vars.lua"), "terminal = \"kitty\"\n").unwrap();
        reread(&mut state, &d);
        let (_, rows) = view(&state);
        assert_eq!(row(&rows, "Open Kitty").from, "hyprland.lua · line 3");
        let unread = row(&rows, "Set in your config");
        assert!(unread.unread);
        let [kitty, browser] = [0, 1].map(|i| state.config.binds[i].keys());
        assert_eq!(
            restore_lua(&state, &kitty).as_deref(),
            Some("hl.unbind(\"SUPER + Return\") hl.bind(\"SUPER + Return\", hl.dsp.exec_cmd(\"kitty\"))")
        );
        assert_eq!(restore_lua(&state, &browser), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A bind whose keys Lituus didn't read can't be turned off or changed: `hl.unbind("")`
    /// would unbind nothing, and every other such row would show as off.
    #[test]
    fn a_bind_without_keys_cant_be_turned_off() {
        let config = "local mod = os.getenv(\"MOD\")\nhl.bind(mod .. \" + Q\", hl.dsp.window.close())\n\
                      hl.bind(mod .. \" + M\", hl.dsp.exit())\nrequire(\"lituus\")\n";
        let (mut state, d) = state_with("nokeys", config, None);
        let id = row(&view(&state).1, "Close window").id.to_string();
        act_with(None, &mut state, "toggle", &id);
        assert_eq!(state.file().read_section(SECTION), None);
        assert!(state.message.as_deref().is_some_and(|m| m.contains("can't turn this one off")));
        reread(&mut state, &d);
        assert!(row(&view(&state).1, "Close window").on && row(&view(&state).1, "Exit Hyprland").on);
        // The dialog shows it, and doesn't save.
        act_with(None, &mut state, "open", &id);
        act_with(None, &mut state, "d-use", "");
        assert_eq!(view(&state).0.dialog.problem, "Lituus can't read its keys");
        act_with(None, &mut state, "d-save", "");
        assert_eq!(state.file().read_section(SECTION), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Two binds on the same keys (press and release): Hyprland's unbind takes both, so one
    /// isn't turned off or changed alone, and nothing is written.
    #[test]
    fn one_of_two_binds_on_the_same_keys_isnt_turned_off_alone() {
        let config = "hl.bind(\"mouse:276\", hl.dsp.exec_cmd(\"mic on\"))\n\
                      hl.bind(\"mouse:276\", hl.dsp.exec_cmd(\"mic off\"), { release = true })\nrequire(\"lituus\")\n";
        let (mut state, d) = state_with("pair", config, None);
        act_with(None, &mut state, "toggle", "c0");
        assert!(state.message.as_deref().is_some_and(|m| m.contains("turns them off together")), "{:?}", state.message);
        reread(&mut state, &d);
        let (_, rows) = view(&state);
        let on = |id: &str| rows.rows.iter().find(|r| r.id == id).unwrap().on;
        assert!(on("c0") && on("c1"));
        assert_eq!(state.file().read_section(SECTION), None);
        // Changing one: the dialog says why it can't.
        act_with(None, &mut state, "open", "c0");
        assert_eq!(view(&state).0.dialog.problem, "");
        act_with(None, &mut state, "d-command", "mic toggle");
        assert_eq!(view(&state).0.dialog.problem, "Another shortcut in your config has these keys");
        act_with(None, &mut state, "d-save", "");
        assert_eq!(state.file().read_section(SECTION), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The submap Lituus makes while it listens for keys isn't listed as a shortcut.
    #[test]
    fn the_listening_submap_isnt_a_shortcut() {
        let (state, d) = state_with(
            "pause",
            "hl.bind(\"SUPER + Q\", hl.dsp.window.close())\n",
            Some(
                r#"[{"modmask": 64, "key": "Q"}, {"modmask": 0, "key": "Escape", "submap": "lituus-listening", "dispatcher": "submap", "arg": "reset"}]"#,
            ),
        );
        let (v, rows) = view(&state);
        assert_eq!(v.sub, "1 shortcut");
        assert!(titles(&rows).iter().all(|t| t != "# NOT IN YOUR CONFIG"), "{:?}", titles(&rows));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Lituus's own shortcuts keep their rows when the file is read back after a change: the
    /// part is kept in the file's order, so the same row doesn't point at another one after.
    #[test]
    fn rows_of_lituus_own_stay_put_when_read_back() {
        let (mut state, d) = state_with("order", "require(\"lituus\")\n", None);
        let firefox = shortcut_edit::Mine::Added {
            bind: lituus_hypr::parse_lua(r#"hl.bind("SUPER + B", hl.dsp.exec_cmd("firefox"))"#, &d).binds.remove(0),
            on: true,
        };
        let foot = shortcut_edit::Mine::Added {
            bind: lituus_hypr::parse_lua(r#"hl.bind("SUPER + T", hl.dsp.exec_cmd("foot"))"#, &d).binds.remove(0),
            on: true,
        };
        change(None, &mut state, vec![firefox, foot], None);
        reread(&mut state, &d);
        let ids = |state: &State| -> Vec<(String, String)> {
            view(state)
                .1
                .rows
                .iter()
                .filter(|r| !r.id.is_empty())
                .map(|r| (r.id.to_string(), r.title.to_string()))
                .collect()
        };
        act_with(None, &mut state, "toggle", "a0");
        let before = ids(&state);
        reread(&mut state, &d);
        assert_eq!(ids(&state), before);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn not_running() {
        let mut state = State::default();
        loaded(&mut state, Err(lituus_hypr::Error::NotRunning));
        assert_eq!(view(&state).0.state, "not-running");
        assert!(keys(&state).is_empty());
    }

    #[test]
    fn key_names() {
        assert_eq!(key_name("XF86AudioMicMute"), "Mic mute");
        assert_eq!(key_name("code:10"), "Key 10");
        assert_eq!(key_name("q"), "Q");
        assert_eq!(key_name("Return"), "Enter");
        assert_eq!(key_name("XF86Launch1"), "Launch1");
        assert_eq!(command("nautilus --new-window").title, "Open Files");
        assert_eq!(command("grim -g \"$(slurp)\" - | wl-copy").group, "Screenshots");
        assert_eq!(command("notify-send hi | tee x").title, "Run a command");
    }

    /// The volume and brightness keys say which way they go, as each program writes it: pactl's
    /// "+5%", pamixer's -i, light's -A and xbacklight's -inc were all "Turn the volume down" or
    /// "Dim the screen". A flag of one program means something else in another: brightnessctl's
    /// -d names a device, and isn't "down" as pamixer's is (the second review's R9-1).
    #[test]
    fn volume_and_brightness_say_which_way_they_go() {
        let volume = [
            ("wpctl set-volume -l 1.5 @DEFAULT_AUDIO_SINK@ 5%+", "Turn the volume up"),
            ("wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-", "Turn the volume down"),
            ("wpctl set-volume @DEFAULT_AUDIO_SINK@ 0.4", "Set the volume"),
            ("pactl set-sink-volume @DEFAULT_SINK@ +5%", "Turn the volume up"),
            ("pactl -- set-sink-volume 0 -5%", "Turn the volume down"),
            ("pactl set-sink-volume @DEFAULT_SINK@ 50%", "Set the volume"),
            ("pamixer -i 5", "Turn the volume up"),
            ("pamixer --increase 5", "Turn the volume up"),
            ("pamixer -d 5", "Turn the volume down"),
            ("pamixer --sink 3 --decrease 5", "Turn the volume down"),
            ("pamixer --set-volume 40", "Set the volume"),
            ("amixer -q sset Master 3%+", "Turn the volume up"),
            ("amixer -D pulse sset Master 2dB-", "Turn the volume down"),
            ("amixer -c 1 sset Master 5%+ unmute", "Turn the volume up"),
            ("amixer sset Master 80%", "Set the volume"),
            ("brightnessctl -e4 -n2 set 5%+", "Make the screen brighter"),
            ("brightnessctl set +10%", "Make the screen brighter"),
            ("brightnessctl set 10%-", "Dim the screen"),
            ("brightnessctl set -10%", "Dim the screen"),
            ("brightnessctl -d intel_backlight set 5%+", "Make the screen brighter"),
            ("brightnessctl -d '*::kbd_backlight' set 10%-", "Dim the screen"),
            ("brightnessctl --device=amdgpu_bl0 set 10%+", "Make the screen brighter"),
            ("brightnessctl -d 2 set 40%", "Set the screen's brightness"),
            ("light -A 5", "Make the screen brighter"),
            ("light -s sysfs/backlight/auto -U 5", "Dim the screen"),
            ("light -T 1.5", "Make the screen brighter"),
            ("light -T 0.5", "Dim the screen"),
            ("light -S 40", "Set the screen's brightness"),
            ("xbacklight -inc 10", "Make the screen brighter"),
            ("xbacklight -dec 10", "Dim the screen"),
            ("xbacklight -10", "Dim the screen"),
            ("xbacklight -set 50", "Set the screen's brightness"),
            ("/usr/bin/pamixer -i 5", "Turn the volume up"),
        ];
        for (cmd, title) in volume {
            assert_eq!(command(cmd).title, title, "{cmd}");
        }
        // Mute stays mute.
        assert_eq!(command("pactl set-sink-mute @DEFAULT_SINK@ toggle").title, "Mute or unmute");
        assert_eq!(command("wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle").title, "Mute or unmute");
        assert_eq!(command("pamixer --default-source -t").title, "Mute the microphone");
        assert_eq!(command("amixer sset Master toggle").title, "Mute or unmute");
    }

    /// hyprlang's `movewindow, mon:+1` moves the window to a monitor, not below; nor is a
    /// direction Lituus doesn't know "below".
    #[test]
    fn a_window_moved_to_a_monitor_isnt_moved_below() {
        let conf = |line: &str| lituus_hypr::parse_conf(line, Path::new("hyprland.conf")).binds.remove(0);
        assert_eq!(describe(&conf("bind = SUPER SHIFT, M, movewindow, mon:+1\n")).title, "Move window to monitor +1");
        assert_eq!(describe(&conf("bind = SUPER SHIFT, J, movewindow, d\n")).title, "Move window below");
        let lua = |text: &str| lituus_hypr::parse_lua(text, Path::new("hyprland.lua")).binds.remove(0);
        assert_eq!(describe(&lua(r#"hl.bind("SUPER + X", hl.dsp.focus({ direction = "sideways" }))"#)).title, "Focus");
    }
}
