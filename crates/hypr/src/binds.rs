//! Keyboard shortcuts: the binds in the user's Hyprland config, read from its files with the file
//! and line each is on (Lua's `hl.bind(…)` calls, hyprlang's `bind = …` lines), and the binds
//! Hyprland has now (`hyprctl binds`), which say nothing of where they come from.
//!
//! Lua isn't run, only read: `local` strings, numbers and tables, `..`, numeric `for` loops (the
//! workspace binds) and `ipairs`/`pairs` loops over a table it knows, `require` (also through
//! `pcall`) of the config folder's files and `hl.define_submap` are followed; a bind whose keys or
//! action depend on anything else is still listed, as unread.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A bind in the config.
#[derive(Clone, Debug, PartialEq)]
pub struct Bind {
    /// The modifiers, upper-cased as written: "SUPER", "SHIFT". Empty when unread.
    pub mods: Vec<String>,
    /// The key as written: "Q", "left", "XF86AudioMute", "mouse:272", "code:10"; several for a
    /// chord ("A + B"). Empty when Lituus can't read it.
    pub key: String,
    pub action: Action,
    pub flags: Flags,
    pub description: String,
    pub file: PathBuf,
    pub line: usize,
    /// The call's last line, when it takes more than one.
    pub end_line: usize,
    /// The submap it's in; empty for the usual binds.
    pub submap: String,
    /// A one-shot submap's: the submap any of its binds goes back to (`hl.define_submap("resize",
    /// "reset", …)`, hyprlang's `submap = resize, reset`); empty for none.
    pub submap_reset: String,
}

/// What a bind does.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// A dispatcher, by its Lua name below `hl.dsp` ("window.close", "exec_cmd", "focus"), with its
    /// arguments; hyprlang's dispatchers are named the same way where Lua has one.
    Dispatcher { name: String, args: Vec<Value> },
    /// A hyprlang dispatcher Lituus has no Lua for (`resizeactive`, `cyclenext`, `swapwindow`),
    /// with its argument as written. It goes back into hyprlang as it is, and can't be written
    /// in Lua (`to_lua` gives none): `hl.dsp` has no field of that name, and a call of one is an
    /// error that stops the rest of the file from loading.
    Hyprlang { dispatcher: String, arg: String },
    /// A Lua function, or something Lituus can't read.
    Unread,
}

impl Action {
    /// The first argument as text (a command, a layout message).
    pub fn text(&self) -> Option<&str> {
        match self {
            Action::Dispatcher { args, .. } => args.first().and_then(Value::as_text),
            Action::Hyprlang { arg, .. } => (!arg.is_empty()).then_some(arg.as_str()),
            Action::Unread => None,
        }
    }

    /// A field of the first argument, when it's a table (`{ workspace = 3 }`).
    pub fn field(&self, name: &str) -> Option<&Value> {
        match self {
            Action::Dispatcher { args, .. } => args.first().and_then(|a| a.field(name)),
            Action::Hyprlang { .. } | Action::Unread => None,
        }
    }
}

/// The bind's options that change what it does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub repeating: bool,
    /// It works on the lock screen too.
    pub locked: bool,
    pub release: bool,
    pub long_press: bool,
    /// A mouse drag (moving or resizing a window).
    pub mouse: bool,
    /// The window in focus gets the keys too.
    pub non_consuming: bool,
    /// hyprlang's other letters (`bindp`'s "p"), kept as they are.
    pub letters: String,
    /// Lua's other options (`{ dont_inhibit = true }`), as written, kept as they are.
    pub options: Vec<(String, String)>,
}

/// A value in a Lua expression, as far as Lituus follows it.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Table(Vec<(Option<String>, Value)>),
    /// A name below `hl` ("hl.dsp.window"), not called yet.
    Path(String),
    /// A dispatcher, called: `hl.dsp.window.close()`.
    Dispatcher(String, Vec<Value>),
    Function,
    Unknown,
}

impl Value {
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }

    /// Text as Lua's `..` makes it of a string or number.
    fn concat_text(&self) -> Option<String> {
        match self {
            Value::Text(t) => Some(t.clone()),
            Value::Int(i) => Some(i.to_string()),
            Value::Float(f) => Some(if f.fract() == 0.0 { format!("{f:.1}") } else { f.to_string() }),
            _ => None,
        }
    }

    pub fn field(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Table(fields) => fields.iter().find(|(k, _)| k.as_deref() == Some(name)).map(|(_, v)| v),
            _ => None,
        }
    }

    fn truthy(&self) -> bool {
        matches!(self, Value::Bool(true))
    }

    /// Lituus didn't follow it, or something in it: a name it doesn't know, a function.
    fn unknown(&self) -> bool {
        match self {
            Value::Unknown | Value::Function => true,
            Value::Table(fields) => fields.iter().any(|(_, v)| v.unknown()),
            Value::Dispatcher(_, args) => args.iter().any(Value::unknown),
            _ => false,
        }
    }
}

/// Modifier names Hyprland takes, and the bit each sets in `hyprctl binds`' modmask.
const MODIFIERS: [(&str, u32); 16] = [
    ("SHIFT", 1),
    ("CAPS", 2),
    ("CTRL", 4),
    ("CONTROL", 4),
    ("ALT", 8),
    ("MOD1", 8),
    ("MOD2", 16),
    ("MOD3", 32),
    ("SUPER", 64),
    ("WIN", 64),
    ("LOGO", 64),
    ("MOD4", 64),
    ("META", 64),
    ("MOD5", 128),
    ("SHIFT_L", 1),
    ("SHIFT_R", 1),
];

/// A modifier's bit, for its name (sided ones too: "SUPER_L").
pub fn modifier_bit(name: &str) -> Option<u32> {
    let upper = name.trim().to_uppercase();
    let base = upper.strip_suffix("_L").or_else(|| upper.strip_suffix("_R")).unwrap_or(&upper);
    MODIFIERS.iter().find(|(n, _)| *n == base || *n == upper).map(|(_, bit)| *bit)
}

impl Bind {
    /// The keys as `hl.bind` takes them: "SUPER + SHIFT + Q".
    pub fn keys(&self) -> String {
        self.mods.iter().map(String::as_str).chain(std::iter::once(self.key.as_str())).collect::<Vec<_>>().join(" + ")
    }

    /// The bind as Lua writes it: `hl.bind("SUPER + Q", hl.dsp.window.close(), { locked = true })`;
    /// none when its action can't be written.
    ///
    /// A submap's bind is made inside its submap's function, on one line:
    /// `hl.define_submap("resize", function() hl.bind(…) end)`. `hl.bind` has no option that
    /// names a submap, and ignores an option it doesn't know: written as `{ submap = "resize" }`
    /// (Lituus 0.6.0 and before), the bind was a global one and took its keys (a resize submap's
    /// arrows, Escape) from every app. Defining a submap again adds to it: Hyprland keeps the
    /// binds it has (checked with Hyprland 0.57.2, `tests/verify.rs`).
    pub fn to_lua(&self) -> Option<String> {
        let action = self.action.to_lua()?;
        let f = &self.flags;
        let mut opts: Vec<String> = [
            ("repeating", f.repeating),
            ("locked", f.locked),
            ("release", f.release),
            ("long_press", f.long_press),
            ("mouse", f.mouse),
            ("non_consuming", f.non_consuming),
        ]
        .iter()
        .filter(|(_, on)| *on)
        .map(|(name, _)| format!("{name} = true"))
        .chain(f.options.iter().map(|(name, value)| format!("{name} = {value}")))
        .collect();
        if !self.description.is_empty() {
            opts.push(format!("description = {}", lua_string(&self.description)));
        }
        let opts = if opts.is_empty() { String::new() } else { format!(", {{ {} }}", opts.join(", ")) };
        let bind = format!("hl.bind({}, {action}{opts})", lua_string(&self.keys()));
        Some(match (self.submap.as_str(), self.submap_reset.as_str()) {
            ("", _) => bind,
            (submap, "") => format!("hl.define_submap({}, function() {bind} end)", lua_string(submap)),
            (submap, reset) => {
                format!("hl.define_submap({}, {}, function() {bind} end)", lua_string(submap), lua_string(reset))
            }
        })
    }

    /// The bind as hyprlang writes it: `bindl = SUPER, Q, killactive,`; none when its action
    /// can't be written, or it's a chord.
    pub fn to_conf(&self) -> Option<String> {
        if self.key.contains('+') && self.key.trim() != "+" {
            return None;
        }
        let (dispatcher, arg) = self.action.to_conf()?;
        let f = &self.flags;
        let mut letters = String::new();
        for (on, l) in [
            (f.locked, 'l'),
            (f.repeating, 'e'),
            (f.release, 'r'),
            (f.long_press, 'o'),
            (f.mouse, 'm'),
            (f.non_consuming, 'n'),
            (!self.description.is_empty(), 'd'),
        ] {
            if on {
                letters.push(l);
            }
        }
        letters.push_str(&f.letters);
        // A lone `#` starts a comment in hyprlang; `##` is one. A line break would start a line
        // of its own.
        let text = crate::rules::hyprlang_text;
        let desc = if self.description.is_empty() {
            String::new()
        } else {
            format!("{}, ", text(&self.description.replace(',', " ")))
        };
        let arg = text(&arg);
        Some(
            format!("bind{letters} = {}, {}, {desc}{dispatcher}, {arg}", text(&self.mods.join(" ")), text(&self.key))
                .trim_end()
                .to_owned(),
        )
    }

    /// The modifiers as `hyprctl binds` reports them.
    pub fn modmask(&self) -> u32 {
        self.mods.iter().filter_map(|m| modifier_bit(m)).fold(0, |mask, bit| mask | bit)
    }
}

/// Splits Lua's keys ("SUPER + SHIFT + Q") into the modifiers and the key.
fn split_lua_keys(keys: &str) -> (Vec<String>, String) {
    let parts: Vec<&str> = keys.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    let mods = parts.iter().take_while(|p| modifier_bit(p).is_some()).map(|p| p.to_uppercase()).collect::<Vec<_>>();
    let key = parts[mods.len()..].join(" + ");
    // "SUPER + +" binds the plus key.
    let key = if key.is_empty() && keys.trim_end().ends_with("+ +") { "+".to_owned() } else { key };
    (mods, key)
}

/// hyprlang's modifiers, written any way it takes them ("SUPER_SHIFT", "SUPER SHIFT", "$mainMod").
fn split_conf_mods(mods: &str) -> Vec<String> {
    let mut found = Vec::new();
    for part in mods.split(['_', ' ', '&', '+']).filter(|p| !p.is_empty()) {
        if modifier_bit(part).is_some() {
            found.push(part.to_uppercase());
        }
    }
    found
}

/// An `hl.unbind("SUPER + Q")`: the binds on those keys made before it go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unbind {
    pub keys: String,
    pub file: PathBuf,
    pub line: usize,
}

/// What a config makes: its binds and unbinds, the settings Lituus's pages also write and the
/// commands it runs as Hyprland starts, in the order they run, and where it loads each file:
/// Lua's `require`s and hyprlang's `source`s.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub binds: Vec<Bind>,
    pub unbinds: Vec<Unbind>,
    pub settings: Vec<Setting>,
    pub requires: Vec<Require>,
    pub sources: Vec<Source>,
    pub execs: Vec<Exec>,
}

/// A command the config runs as Hyprland starts: hyprlang's `exec-once` (and `exec`, `execr`,
/// `execr-once`) lines, Lua's `hl.exec_cmd(…)` at the top of a file or in an
/// `hl.on("hyprland.start", function() … end)`. Not a bind's command, which runs on a key. With
/// the file and line it's on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exec {
    /// As the shell gets it: hyprlang's `##` read as `#`, Lua's string read.
    pub command: String,
    pub file: PathBuf,
    pub line: usize,
}

/// A `require("name")` (also through `pcall`): the module's name, the file and line of the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Require {
    pub name: String,
    pub file: PathBuf,
    pub line: usize,
    pub before: Ran,
}

/// A `source = …`: the file named (`~`, variables and patterns put in), the file and line of the
/// `source`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub target: PathBuf,
    pub file: PathBuf,
    pub line: usize,
    pub before: Ran,
}

/// How far the config had run at a line: the binds and settings it had made before it (indices
/// into `Config::binds` and `Config::settings`). What the loaded file and the lines after it make
/// comes after these.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ran {
    pub binds: usize,
    pub settings: usize,
}

/// A setting in the config of the kind Lituus's pages write too: a monitor's rule (`hl.monitor`,
/// `monitor =`), an `input` option (`hl.config({ input = … })`, `input { … }`, `input:…`), or a
/// device's (`hl.device`, `device { … }`). With the file and line it's on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    pub what: Set,
    pub file: PathBuf,
    pub line: usize,
}

/// What a setting sets, and to what: each value as `setting_value` makes it, so the pages compare
/// a later line with Lituus's own (R7-3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Set {
    /// A monitor's rule: its output (a connector or "desc:…"), and the fields it gives, by their
    /// Lua names ("mode", "scale", "reserved_area.top").
    Monitor(String, Vec<(String, String)>),
    /// An `input` option, as `InputSettings::from_fields` names it ("kb_layout",
    /// "touchpad.tap_to_click"), and its value.
    Input(String, String),
    /// A device's option: the device's name, the option ("sensitivity"), and its value.
    Device(String, String, String),
}

impl Set {
    /// What it sets, without the value: the monitor's output, "kb_layout", "mouse:sensitivity".
    pub fn target(&self) -> String {
        match self {
            Set::Monitor(output, _) => output.clone(),
            Set::Input(option, _) => option.clone(),
            Set::Device(name, option, _) => format!("{name}:{option}"),
        }
    }

    /// Whether this one, run after `mine` (Lituus's for the same option, device option or
    /// monitor; for a monitor, all its rules' fields together), undoes some of what `mine` sets.
    /// A monitor rule with Lua is merged into the rule Hyprland has, so only the fields it gives
    /// count; a hyprlang one replaces the rule, but not the room `addreserved` keeps, which only
    /// such a line changes.
    pub fn undoes(&self, mine: &Set, lua: bool) -> bool {
        match (self, mine) {
            (Set::Monitor(_, later), Set::Monitor(_, mine)) => {
                let field = |fields: &[(String, String)], k: &str| {
                    fields
                        .iter()
                        .find(|(f, _)| f == k)
                        .map(|(_, v)| v.clone())
                        .or_else(|| MONITOR_DEFAULTS.iter().find(|(f, _)| *f == k).map(|(_, v)| (*v).to_owned()))
                };
                // hyprlang keeps a monitor's reserved room apart from its rule (`addreserved`).
                let reserved = |k: &str| k.starts_with("reserved_area.");
                if lua || later.iter().all(|(k, _)| reserved(k)) {
                    later.iter().any(|(k, v)| field(mine, k).is_some_and(|m| m != *v))
                } else {
                    later
                        .iter()
                        .chain(mine)
                        .filter(|(k, _)| !reserved(k))
                        .any(|(k, _)| field(later, k) != field(mine, k))
                }
            }
            (Set::Input(a, v), Set::Input(b, w)) => a == b && v != w,
            (Set::Device(n, a, v), Set::Device(m, b, w)) => n == m && a == b && v != w,
            _ => false,
        }
    }
}

/// A monitor rule's fields as Hyprland has them when a rule doesn't give them, as Lituus's rules
/// write them (`MonitorRule::lua`): a rule is the same with or without them.
const MONITOR_DEFAULTS: [(&str, &str); 4] = [("transform", "0"), ("bitdepth", "8"), ("cm", "srgb"), ("disabled", "0")];

/// A setting's value as the pages compare it: what Hyprland reads the same is the same text.
/// Quotes go, words for true and false are 1 and 0, and numbers are as Rust prints them
/// (`1.50` and `"1.5"` are `1.5`; `3840x2160@60.000` is `3840x2160@60`).
pub fn setting_value(value: &str) -> String {
    let v = value.trim().trim_matches('"').trim();
    match v.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" => return "1".to_owned(),
        "false" | "no" | "off" => return "0".to_owned(),
        _ => {}
    }
    let mut out = String::new();
    let mut number = String::new();
    let flush = |number: &mut String, out: &mut String| {
        match number.parse::<f64>() {
            Ok(n) if number != "-" && number != "." => out.push_str(&n.to_string()),
            _ => out.push_str(number),
        }
        number.clear();
    };
    let chars: Vec<char> = v.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let starts_negative = c == '-' && number.is_empty() && chars.get(i + 1).is_some_and(char::is_ascii_digit);
        if c.is_ascii_digit() || (c == '.' && !number.is_empty()) || starts_negative {
            number.push(c);
        } else {
            flush(&mut number, &mut out);
            out.push(c);
        }
    }
    flush(&mut number, &mut out);
    out
}

/// A value Lituus can't tell: the same as none.
const UNKNOWN: &str = "\u{1}unknown";

/// A Lua value as `setting_value` has it; a table's fields come apart (`fields`).
fn lua_value_text(v: &Value) -> Option<String> {
    match v {
        Value::Text(t) => Some(setting_value(t)),
        Value::Int(i) => Some(i.to_string()),
        Value::Float(f) => Some(setting_value(&f.to_string())),
        Value::Bool(b) => Some(if *b { "1" } else { "0" }.to_owned()),
        _ => None,
    }
}

/// A Lua table's fields with their values (`lua_value_text`), a table in it as `outer.inner`;
/// `skip` aren't taken.
fn lua_fields(fields: &[(Option<String>, Value)], skip: &[&str]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (k, v) in fields {
        let Some(k) = k.as_deref().filter(|k| !skip.contains(k)) else { continue };
        match v {
            Value::Table(inner) => {
                out.extend(lua_fields(inner, &[]).into_iter().map(|(k2, v)| (format!("{k}.{k2}"), v)))
            }
            // A value it can't tell (a name it doesn't follow) may be anything.
            _ => out.push((k.to_owned(), lua_value_text(v).unwrap_or_else(|| UNKNOWN.to_owned()))),
        }
    }
    out
}

/// A hyprlang `monitor = OUTPUT, …` line's output and fields, by their Lua names:
/// `disable`, `addreserved, TOP, BOTTOM, LEFT, RIGHT`, or `MODE, POSITION, SCALE` and pairs
/// (`transform, 1`). None for a rule without an output (the one for monitors no rule names).
fn conf_monitor(value: &str) -> Option<(String, Vec<(String, String)>)> {
    let parts: Vec<&str> = value.split(',').map(str::trim).collect();
    let output = (*parts.first()?).to_owned();
    if output.is_empty() {
        return None;
    }
    let rest = &parts[1..];
    let mut fields = Vec::new();
    match rest.first().copied() {
        Some("disable" | "disabled") => fields.push(("disabled".to_owned(), "1".to_owned())),
        Some("addreserved") => {
            for (k, v) in ["top", "bottom", "left", "right"].iter().zip(&rest[1..]) {
                fields.push((format!("reserved_area.{k}"), setting_value(v)));
            }
        }
        _ => {
            for (k, v) in ["mode", "position", "scale"].iter().zip(rest) {
                fields.push(((*k).to_owned(), setting_value(v)));
            }
            for pair in rest.get(3..).unwrap_or_default().chunks(2) {
                if let [k, v] = pair {
                    fields.push((conf_monitor_field(k), setting_value(v)));
                }
            }
        }
    }
    Some((output, fields))
}

/// A field of a hyprlang monitor rule (also in a `monitorv2` block) by its Lua name.
fn conf_monitor_field(name: &str) -> String {
    match name {
        "sdrbrightness" => "sdr_brightness".to_owned(),
        "sdrsaturation" => "sdr_saturation".to_owned(),
        n => n.replace('-', "_"),
    }
}

impl Config {
    fn ran(&self) -> Ran {
        Ran { binds: self.binds.len(), settings: self.settings.len() }
    }
}

/// The binds in the config in `dir`: hyprland.lua and the files it requires (`lua`, as the
/// Hyprland running reads it: `reads_lua`), or hyprland.conf and the files it sources.
pub fn read(dir: &Path, lua: bool) -> Config {
    if lua {
        let mut reader = LuaReader::new(dir.to_path_buf(), true);
        reader.file(&dir.join("hyprland.lua"));
        reader.config
    } else {
        let mut config = Config::default();
        let mut vars = HashMap::new();
        read_conf(&dir.join("hyprland.conf"), &mut vars, &mut config, &mut Vec::new());
        config
    }
}

/// The binds, unbinds and commands run at start in Lua `text` (a part of Lituus's file), as if
/// it were `file`; its `require`s aren't followed.
pub fn parse_lua(text: &str, file: &Path) -> Config {
    let mut reader = LuaReader::new(PathBuf::new(), false);
    reader.text(text, file);
    reader.config
}

/// Keys as Hyprland compares them in `hl.unbind`: without spaces, in lower case.
pub fn normalized_keys(keys: &str) -> String {
    keys.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase()
}

/// A Lua string literal.
pub fn lua_string(text: &str) -> String {
    crate::rules::lua_string(text)
}

/// The text of a Lua string literal (`"resize"`, as `lua_string` writes it); none for anything
/// else.
pub fn lua_text(literal: &str) -> Option<String> {
    match tokens(literal).as_slice() {
        [(Tok::Text(text), _)] => Some(text.clone()),
        _ => None,
    }
}

impl Value {
    /// The value as Lua writes it.
    pub fn to_lua(&self) -> String {
        match self {
            Value::Text(t) => lua_string(t),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => f.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Table(fields) => {
                let items: Vec<String> = fields
                    .iter()
                    .map(|(k, v)| match k {
                        Some(k) if k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => {
                            format!("{k} = {}", v.to_lua())
                        }
                        Some(k) => format!("[{}] = {}", lua_string(k), v.to_lua()),
                        None => v.to_lua(),
                    })
                    .collect();
                if items.is_empty() { "{}".into() } else { format!("{{ {} }}", items.join(", ")) }
            }
            Value::Path(p) => p.clone(),
            Value::Dispatcher(name, args) => {
                format!("hl.dsp.{name}({})", args.iter().map(Value::to_lua).collect::<Vec<_>>().join(", "))
            }
            Value::Function | Value::Unknown => "nil".into(),
        }
    }
}

impl Action {
    /// The dispatcher as Lua writes it, `hl.dsp.window.close()`; none for what Lituus can't read,
    /// and for a hyprlang dispatcher it has no Lua for.
    pub fn to_lua(&self) -> Option<String> {
        match self {
            Action::Dispatcher { name, args } => Some(Value::Dispatcher(name.clone(), args.clone()).to_lua()),
            Action::Hyprlang { .. } | Action::Unread => None,
        }
    }
}

impl Action {
    /// The dispatcher and its argument as hyprlang writes them (`killactive`, `exec` "kitty");
    /// none for what Lituus can't write.
    pub fn to_conf(&self) -> Option<(String, String)> {
        let (name, args) = match self {
            Action::Dispatcher { name, args } => (name, args),
            Action::Hyprlang { dispatcher, arg } => return Some((dispatcher.clone(), arg.clone())),
            Action::Unread => return None,
        };
        let text = || self.text().unwrap_or_default().to_owned();
        let field = |k: &str| self.field(k).map(value_text);
        let short = |d: String| match d.as_str() {
            "left" => "l".to_owned(),
            "right" => "r".to_owned(),
            "up" => "u".to_owned(),
            "down" => "d".to_owned(),
            _ => d,
        };
        // The window a dispatcher is for, where hyprlang's takes one: `closewindow, class:mpv`.
        let window = field("window");
        // One hyprlang's can't name: none (in the window in focus, it would do something else).
        let in_focus = || window.is_none().then(String::new);
        let (d, a): (&str, String) = match name.as_str() {
            "exec_cmd" => ("exec", text()),
            "exec_raw" => ("execr", text()),
            "window.close" if window.is_some() => ("closewindow", window?),
            "window.close" => ("killactive", String::new()),
            "window.kill" if window.is_some() => ("killwindow", window?),
            "window.kill" => ("forcekillactive", String::new()),
            "window.float" => match field("action").as_deref() {
                None | Some("toggle") => ("togglefloating", window.unwrap_or_default()),
                Some("enable" | "on") => ("setfloating", window.unwrap_or_default()),
                Some("disable" | "off") => ("settiled", window.unwrap_or_default()),
                Some(_) => return None,
            },
            "window.fullscreen" => (
                "fullscreen",
                match field("mode").as_deref() {
                    _ if window.is_some() || field("action").is_some_and(|a| a != "toggle") => return None,
                    Some("maximized") => "1".into(),
                    None | Some("fullscreen") => String::new(),
                    Some(_) => return None,
                },
            ),
            "window.pseudo" => ("pseudo", window.unwrap_or_default()),
            "window.pin" => ("pin", window.unwrap_or_default()),
            "window.center" => ("centerwindow", in_focus()?),
            "window.drag" => ("movewindow", String::new()),
            "window.resize" if args.is_empty() => ("resizewindow", String::new()),
            "window.resize" => match (field("x"), field("y"), field("relative").as_deref()) {
                _ if window.is_some() => return None,
                (Some(x), Some(y), Some("true")) => ("resizeactive", format!("{x} {y}")),
                (Some(x), Some(y), None | Some("false")) => ("resizeactive", format!("exact {x} {y}")),
                _ => return None,
            },
            "window.cycle_next" => (
                "cyclenext",
                match (field("next").as_deref(), field("tiled").as_deref(), field("floating").as_deref()) {
                    _ if window.is_some() => return None,
                    (None | Some("true"), None, None) => String::new(),
                    (Some("false"), None, None) => "prev".into(),
                    (None, Some("true"), None) => "tiled".into(),
                    (None, None, Some("true")) => "floating".into(),
                    _ => return None,
                },
            ),
            "window.swap" => ("swapwindow", format!("{}{}", short(field("direction")?), in_focus()?)),
            // `movetoworkspace, 3,class:mpv`: a window other than the one in focus.
            "window.move" => match (field("workspace"), field("direction"), field("monitor")) {
                (Some(w), _, _) => {
                    let w = match &window {
                        Some(window) => format!("{w},{window}"),
                        None => w,
                    };
                    (
                        if field("follow").as_deref() == Some("false") {
                            "movetoworkspacesilent"
                        } else {
                            "movetoworkspace"
                        },
                        w,
                    )
                }
                (None, Some(dir), None) => ("movewindow", format!("{}{}", short(dir), in_focus()?)),
                (None, None, Some(m)) => ("movewindow", format!("mon:{m}{}", in_focus()?)),
                _ => return None,
            },
            "focus" => match (field("workspace"), field("direction"), field("monitor")) {
                (Some(w), _, _) => ("workspace", w),
                (_, Some(dir), _) => ("movefocus", short(dir)),
                (_, _, Some(m)) => ("focusmonitor", m),
                _ => return None,
            },
            "workspace.toggle_special" => ("togglespecialworkspace", text()),
            "layout" if text() == "togglesplit" => ("togglesplit", String::new()),
            "layout" => ("layoutmsg", text()),
            "group.toggle" => ("togglegroup", String::new()),
            "pass" => ("pass", window.unwrap_or_else(text)),
            "reload_config" => ("exec", "hyprctl reload".into()),
            "exit" => ("exit", String::new()),
            "dpms" => match (field("action"), field("monitor")) {
                (Some(a), Some(m)) => ("dpms", format!("{a} {m}")),
                (Some(a), None) => ("dpms", a),
                (None, Some(m)) => ("dpms", format!("toggle {m}")),
                (None, None) => ("dpms", String::new()),
            },
            // The same in both, with text: `hl.dsp.submap("resize")` is `submap, resize`.
            "submap" | "global" => (name.as_str(), text()),
            // Any other Lua name isn't hyprlang's: `hl.dsp.window.tag(…)` has no hyprlang form
            // Lituus knows.
            _ => return None,
        };
        Some((d.to_owned(), a))
    }
}

fn value_text(v: &Value) -> String {
    match v {
        Value::Text(t) => t.clone(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        Value::Bool(b) => b.to_string(),
        other => other.to_lua(),
    }
}

// ---- Lua ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Name(String),
    Text(String),
    Num(f64, bool),
    Sym(&'static str),
}

const SYMBOLS: [&str; 28] = [
    "...", "..", "==", "~=", "<=", ">=", "//", "::", ".", "+", "-", "*", "/", "%", "^", "#", "<", ">", "=", "(", ")",
    "{", "}", "[", "]", ";", ":", ",",
];

/// Lua's tokens with the line each starts on; comments dropped.
fn tokens(text: &str) -> Vec<(Tok, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    // `[[`, `[==[`: the number of `=`, if a long bracket starts at i.
    let long_open = |i: usize| -> Option<usize> {
        if chars.get(i) != Some(&'[') {
            return None;
        }
        let eq = chars[i + 1..].iter().take_while(|c| **c == '=').count();
        (chars.get(i + 1 + eq) == Some(&'[')).then_some(eq)
    };
    // The text of a long bracket from i, and where it ends.
    let long_body = |i: usize, eq: usize| -> (String, usize) {
        let close: Vec<char> =
            std::iter::once(']').chain(std::iter::repeat_n('=', eq)).chain(std::iter::once(']')).collect();
        let start = i + eq + 2;
        let mut j = start;
        while j < chars.len() && chars[j..].iter().take(close.len()).ne(close.iter()) {
            j += 1;
        }
        let body: String = chars[start..j.min(chars.len())].iter().collect();
        (body.strip_prefix('\n').map(str::to_owned).unwrap_or(body), (j + close.len()).min(chars.len()))
    };
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else if c == '-' && chars.get(i + 1) == Some(&'-') {
            if let Some(eq) = long_open(i + 2) {
                let (_, end) = long_body(i + 2, eq);
                line += chars[i..end].iter().filter(|c| **c == '\n').count();
                i = end;
            } else {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
        } else if let Some(eq) = long_open(i) {
            let (body, end) = long_body(i, eq);
            out.push((Tok::Text(body.clone()), line));
            line += chars[i..end].iter().filter(|c| **c == '\n').count();
            i = end;
        } else if c == '"' || c == '\'' {
            let start = line;
            let mut s = String::new();
            i += 1;
            while i < chars.len() && chars[i] != c {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 1;
                    // Every escape Lua 5.4 has: one read as its letter would be written back as that
                    // letter when the bind is changed (the Fable review's C2-10).
                    match chars[i] {
                        'n' => s.push('\n'),
                        'r' => s.push('\r'),
                        't' => s.push('\t'),
                        'a' => s.push('\u{7}'),
                        'b' => s.push('\u{8}'),
                        'f' => s.push('\u{c}'),
                        'v' => s.push('\u{b}'),
                        '\n' => {
                            s.push('\n');
                            line += 1;
                        }
                        // \ddd: a byte by its number.
                        '0'..='9' => {
                            let digits: String = chars[i..].iter().take(3).take_while(|c| c.is_ascii_digit()).collect();
                            s.extend(digits.parse::<u32>().ok().and_then(char::from_u32));
                            i += digits.len() - 1;
                        }
                        // \xXX: a byte by its two hex digits.
                        'x' => {
                            let hex: String = chars[i + 1..].iter().take(2).collect();
                            match u32::from_str_radix(&hex, 16).ok().filter(|_| hex.len() == 2).and_then(char::from_u32)
                            {
                                Some(c) => {
                                    s.push(c);
                                    i += 2;
                                }
                                None => s.push('x'),
                            }
                        }
                        // \u{XXX}: a character by its number.
                        'u' if chars.get(i + 1) == Some(&'{') => {
                            let end = chars[i + 2..].iter().position(|c| *c == '}');
                            let found = end.and_then(|end| {
                                let hex: String = chars[i + 2..i + 2 + end].iter().collect();
                                u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32).map(|c| (c, end))
                            });
                            match found {
                                Some((c, end)) => {
                                    s.push(c);
                                    i += 2 + end;
                                }
                                None => s.push('u'),
                            }
                        }
                        // \z: the spaces and line breaks after it are left out.
                        'z' => {
                            while i + 1 < chars.len() && chars[i + 1].is_whitespace() {
                                if chars[i + 1] == '\n' {
                                    line += 1;
                                }
                                i += 1;
                            }
                        }
                        other => s.push(other),
                    }
                } else {
                    if chars[i] == '\n' {
                        line += 1;
                    }
                    s.push(chars[i]);
                }
                i += 1;
            }
            i += 1;
            out.push((Tok::Text(s), start));
        } else if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let start = i;
            if c == '0' && matches!(chars.get(i + 1), Some('x' | 'X')) {
                i += 2;
                while i < chars.len() && chars[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let hex: String = chars[start + 2..i].iter().collect();
                out.push((Tok::Num(i64::from_str_radix(&hex, 16).unwrap_or(0) as f64, true), line));
                continue;
            }
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric()
                    || chars[i] == '.'
                    || ((chars[i] == '-' || chars[i] == '+') && matches!(chars[i - 1], 'e' | 'E')))
            {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            let int = !text.contains(['.', 'e', 'E']);
            out.push((Tok::Num(text.parse().unwrap_or(0.0), int), line));
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push((Tok::Name(chars[start..i].iter().collect()), line));
        } else if let Some(sym) = SYMBOLS.iter().find(|s| chars[i..].iter().take(s.len()).copied().eq(s.chars())) {
            out.push((Tok::Sym(sym), line));
            i += sym.len();
        } else {
            i += 1;
        }
    }
    out
}

struct LuaReader {
    dir: PathBuf,
    seen: Vec<PathBuf>,
    config: Config,
    /// Reads the files `require` names.
    follow: bool,
    /// The global names set so far, in any file: a `terminal = "kitty"` in vars.lua is there
    /// for the binds in binds.lua.
    globals: HashMap<String, Value>,
}

/// One file's tokens being read, with the names it has set.
struct Chunk<'a> {
    reader: &'a mut LuaReader,
    file: PathBuf,
    toks: Vec<(Tok, usize)>,
    pos: usize,
    vars: Vec<HashMap<String, Value>>,
    /// The submap whose function is being read, and the one it goes back to (see `Bind`).
    submap: (String, String),
    /// What's read here runs as Hyprland starts: the file's top level, or the function of an
    /// `hl.on("hyprland.start", …)`; not a bind's function.
    at_start: bool,
    /// The arguments of an `hl.on("hyprland.start", …)` are being read: a function there runs at
    /// start.
    start_handler: bool,
}

impl LuaReader {
    fn new(dir: PathBuf, follow: bool) -> Self {
        LuaReader { dir, seen: Vec::new(), config: Config::default(), follow, globals: HashMap::new() }
    }

    fn file(&mut self, path: &Path) {
        let Ok(canonical) = path.canonicalize() else { return };
        if self.seen.contains(&canonical) {
            return;
        }
        self.seen.push(canonical);
        let Ok(text) = std::fs::read_to_string(path) else { return };
        self.text(&text, path);
    }

    fn text(&mut self, text: &str, path: &Path) {
        let toks = tokens(text);
        let len = toks.len();
        let mut chunk = Chunk {
            reader: self,
            file: path.to_path_buf(),
            toks,
            pos: 0,
            vars: vec![HashMap::new()],
            submap: Default::default(),
            at_start: true,
            start_handler: false,
        };
        chunk.block(len);
    }

    /// `require("monitors")`: monitors.lua (or monitors/init.lua) in the config folder.
    fn require(&mut self, name: &str, from: &Path, line: usize) {
        let before = self.config.ran();
        self.config.requires.push(Require { name: name.to_owned(), file: from.to_path_buf(), line, before });
        if !self.follow {
            return;
        }
        let rel = name.replace('.', "/");
        for candidate in [self.dir.join(format!("{rel}.lua")), self.dir.join(&rel).join("init.lua")] {
            if candidate.exists() {
                self.file(&candidate);
                return;
            }
        }
    }
}

const OPENERS: [&str; 4] = ["function", "if", "do", "repeat"];
const CLOSERS: [&str; 2] = ["end", "until"];

impl Chunk<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|(t, _)| t)
    }

    fn peek_at(&self, n: usize) -> Option<&Tok> {
        self.toks.get(self.pos + n).map(|(t, _)| t)
    }

    fn line(&self) -> usize {
        self.toks.get(self.pos).or(self.toks.last()).map_or(1, |(_, l)| *l)
    }

    fn is_sym(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Sym(x)) if *x == s)
    }

    fn is_name(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Name(x)) if x == s)
    }

    fn eat_sym(&mut self, s: &str) -> bool {
        let found = self.is_sym(s);
        if found {
            self.pos += 1;
        }
        found
    }

    fn eat_name(&mut self, s: &str) -> bool {
        let found = self.is_name(s);
        if found {
            self.pos += 1;
        }
        found
    }

    fn name(&mut self) -> Option<String> {
        match self.peek() {
            Some(Tok::Name(n)) => {
                let n = n.clone();
                self.pos += 1;
                Some(n)
            }
            _ => None,
        }
    }

    fn get(&self, name: &str) -> Value {
        for scope in self.vars.iter().rev() {
            if let Some(v) = scope.get(name) {
                return v.clone();
            }
        }
        if let Some(v) = self.reader.globals.get(name) {
            return v.clone();
        }
        if name == "hl" { Value::Path("hl".into()) } else { Value::Unknown }
    }

    fn set_local(&mut self, name: String, v: Value) {
        self.vars.last_mut().expect("there's always a scope").insert(name, v);
    }

    fn set(&mut self, name: String, v: Value) {
        for scope in self.vars.iter_mut().rev() {
            if let Some(slot) = scope.get_mut(&name) {
                *slot = v;
                return;
            }
        }
        self.reader.globals.insert(name, v);
    }

    /// Where the block from here ends: the token after its `end` (or `until`), or `limit`.
    fn block_end(&self, limit: usize) -> usize {
        let mut depth = 1;
        let mut i = self.pos;
        while i < limit {
            if let Tok::Name(n) = &self.toks[i].0 {
                if OPENERS.contains(&n.as_str()) {
                    depth += 1;
                } else if CLOSERS.contains(&n.as_str()) {
                    depth -= 1;
                    if depth == 0 {
                        return i;
                    }
                }
            }
            i += 1;
        }
        limit
    }

    /// Reads statements up to `limit` (a token index).
    fn block(&mut self, limit: usize) {
        while self.pos < limit {
            let before = self.pos;
            self.statement(limit);
            if self.pos == before {
                self.pos += 1;
            }
        }
        self.pos = limit;
    }

    fn statement(&mut self, limit: usize) {
        match self.peek() {
            Some(Tok::Name(n)) if n == "local" => {
                self.pos += 1;
                if self.eat_name("function") {
                    let name = self.name();
                    if let Some(name) = name {
                        self.set_local(name, Value::Function);
                    }
                    self.function_body(limit);
                    return;
                }
                let mut names = Vec::new();
                while let Some(n) = self.name() {
                    names.push(n);
                    // `<const>`, `<close>`.
                    if self.eat_sym("<") {
                        self.name();
                        self.eat_sym(">");
                    }
                    if !self.eat_sym(",") {
                        break;
                    }
                }
                let values = if self.eat_sym("=") { self.expr_list(limit) } else { Vec::new() };
                for (i, n) in names.into_iter().enumerate() {
                    self.set_local(n, values.get(i).cloned().unwrap_or(Value::Unknown));
                }
            }
            Some(Tok::Name(n)) if n == "for" => {
                self.pos += 1;
                self.for_loop(limit);
            }
            Some(Tok::Name(n)) if n == "function" => {
                self.pos += 1;
                // function a.b:c(…)
                while self.name().is_some() && (self.eat_sym(".") || self.eat_sym(":")) {}
                self.function_body(limit);
            }
            Some(Tok::Name(n)) if n == "while" || n == "if" || n == "elseif" || n == "until" || n == "return" => {
                self.pos += 1;
                self.expr(limit);
                self.eat_name("then");
                self.eat_name("do");
            }
            Some(Tok::Name(n)) if ["do", "then", "else", "end", "repeat", "break", "goto"].contains(&n.as_str()) => {
                self.pos += 1;
            }
            Some(Tok::Name(_)) | Some(Tok::Sym("(")) => {
                let start = self.pos;
                let target = self.suffixed(limit);
                if self.is_sym("=") || self.is_sym(",") {
                    // a = …, or a, b = …: only a plain name is kept.
                    let single = self.pos == start + 1;
                    let name = match &self.toks[start].0 {
                        Tok::Name(n) if single => Some(n.clone()),
                        _ => None,
                    };
                    while self.eat_sym(",") {
                        self.suffixed(limit);
                    }
                    if self.eat_sym("=") {
                        let values = self.expr_list(limit);
                        if let Some(name) = name {
                            self.set(name, values.into_iter().next().unwrap_or(Value::Unknown));
                        }
                    }
                }
                let _ = target;
            }
            _ => self.pos += 1,
        }
    }

    fn function_body(&mut self, limit: usize) {
        // The parameters, then the body, read in place: binds made in a function (one that runs
        // at start, say) are listed where they're written.
        if self.eat_sym("(") {
            let mut params = Vec::new();
            while !self.eat_sym(")") && self.pos < limit {
                if let Some(n) = self.name() {
                    params.push(n);
                } else {
                    self.pos += 1;
                }
            }
            let end = self.block_end(limit);
            // Only `hl.on("hyprland.start", …)`'s own function runs at start, not one in it.
            let (at_start, start_handler) = (self.at_start, self.start_handler);
            self.at_start = at_start && start_handler;
            self.start_handler = false;
            self.vars.push(params.into_iter().map(|p| (p, Value::Unknown)).collect());
            self.block(end);
            self.vars.pop();
            self.at_start = at_start;
            self.start_handler = start_handler;
            self.eat_name("end");
        }
    }

    fn for_loop(&mut self, limit: usize) {
        let first = self.name();
        if self.eat_sym("=") {
            let from = self.expr(limit);
            self.eat_sym(",");
            let to = self.expr(limit);
            let step = if self.eat_sym(",") { self.expr(limit) } else { Value::Int(1) };
            self.eat_name("do");
            let body = self.pos;
            let end = self.block_end(limit);
            let ints = match (from, to, step) {
                (Value::Int(a), Value::Int(b), Value::Int(s)) if s != 0 => Some((a, b, s)),
                _ => None,
            };
            match (first, ints) {
                // Each time round, up to 100 (one per workspace is the usual).
                (Some(var), Some((a, b, s))) => {
                    let mut i = a;
                    let mut count = 0;
                    while (s > 0 && i <= b || s < 0 && i >= b) && count < 100 {
                        self.pos = body;
                        self.vars.push(HashMap::from([(var.clone(), Value::Int(i))]));
                        self.block(end);
                        self.vars.pop();
                        i += s;
                        count += 1;
                    }
                }
                (var, _) => {
                    self.pos = body;
                    self.vars.push(var.into_iter().map(|v| (v, Value::Unknown)).collect());
                    self.block(end);
                    self.vars.pop();
                }
            }
            self.pos = end;
            self.eat_name("end");
        } else {
            // for k, v in ipairs(t) / pairs(t): each time round, up to 100, when `t` is a table
            // the reader knows (`for _, m in ipairs({ "binds", "lituus" }) do require(m) end`);
            // otherwise once, with what it goes through unknown.
            let mut names: Vec<String> = first.into_iter().collect();
            while self.eat_sym(",") {
                names.extend(self.name());
            }
            self.eat_name("in");
            let rounds = self.pairs(limit);
            self.eat_name("do");
            let body = self.pos;
            let end = self.block_end(limit);
            let rounds = rounds.unwrap_or_else(|| vec![(Value::Unknown, Value::Unknown)]);
            for (key, value) in rounds.into_iter().take(100) {
                self.pos = body;
                let mut scope = HashMap::new();
                for (name, v) in names.iter().zip([key, value]) {
                    scope.insert(name.clone(), v);
                }
                for name in names.iter().skip(2) {
                    scope.insert(name.clone(), Value::Unknown);
                }
                self.vars.push(scope);
                self.block(end);
                self.vars.pop();
            }
            self.pos = end;
            self.eat_name("end");
        }
    }

    /// What a generic `for` goes through: `ipairs(t)`'s (index, value) pairs, or `pairs(t)`'s
    /// (key, value), for a table the reader knows; `None` for anything else (read, not followed).
    fn pairs(&mut self, limit: usize) -> Option<Vec<(Value, Value)>> {
        let ipairs = self.is_name("ipairs") && self.get("ipairs") == Value::Unknown;
        let pairs = self.is_name("pairs") && self.get("pairs") == Value::Unknown;
        if !(ipairs || pairs) || !matches!(self.peek_at(1), Some(Tok::Sym("("))) {
            self.expr_list(limit);
            return None;
        }
        self.pos += 1;
        let Some(Value::Table(fields)) = self.args(limit).into_iter().next() else { return None };
        let mut index = 0;
        let mut out = Vec::new();
        for (key, value) in fields {
            match key {
                None => {
                    index += 1;
                    out.push((Value::Int(index), value));
                }
                Some(key) if pairs => out.push((Value::Text(key), value)),
                Some(_) => {}
            }
        }
        Some(out)
    }

    fn expr_list(&mut self, limit: usize) -> Vec<Value> {
        let mut values = vec![self.expr(limit)];
        while self.eat_sym(",") {
            values.push(self.expr(limit));
        }
        values
    }

    fn expr(&mut self, limit: usize) -> Value {
        self.binary(limit, 0)
    }

    /// Binary operators by precedence (Lua's, low to high); only `..` and arithmetic are worked
    /// out.
    fn binary(&mut self, limit: usize, level: usize) -> Value {
        const LEVELS: [&[&str]; 7] = [
            &["or"],
            &["and"],
            &["<", ">", "<=", ">=", "~=", "=="],
            &[".."],
            &["+", "-"],
            &["*", "/", "//", "%"],
            &["^"],
        ];
        if level == LEVELS.len() {
            return self.unary(limit);
        }
        let mut left = self.binary(limit, level + 1);
        loop {
            if self.pos >= limit {
                return left;
            }
            let op = match self.peek() {
                Some(Tok::Sym(s)) if LEVELS[level].contains(s) => *s,
                Some(Tok::Name(n)) if LEVELS[level].contains(&n.as_str()) => {
                    LEVELS[level].iter().find(|o| **o == n).expect("found")
                }
                _ => return left,
            };
            self.pos += 1;
            // `..` and `^` are right-associative.
            let right = if op == ".." || op == "^" { self.binary(limit, level) } else { self.binary(limit, level + 1) };
            left = arith(op, left, right);
        }
    }

    fn unary(&mut self, limit: usize) -> Value {
        if self.eat_sym("-") {
            return match self.unary(limit) {
                Value::Int(i) => Value::Int(-i),
                Value::Float(f) => Value::Float(-f),
                _ => Value::Unknown,
            };
        }
        if self.eat_name("not") || self.eat_sym("#") {
            self.unary(limit);
            return Value::Unknown;
        }
        self.suffixed(limit)
    }

    fn primary(&mut self, limit: usize) -> Value {
        let Some(tok) = self.peek().cloned() else { return Value::Unknown };
        match tok {
            Tok::Text(t) => {
                self.pos += 1;
                Value::Text(t)
            }
            Tok::Num(n, int) => {
                self.pos += 1;
                if int { Value::Int(n as i64) } else { Value::Float(n) }
            }
            Tok::Name(n) => match n.as_str() {
                "true" | "false" => {
                    self.pos += 1;
                    Value::Bool(n == "true")
                }
                "nil" => {
                    self.pos += 1;
                    Value::Unknown
                }
                "function" => {
                    self.pos += 1;
                    self.function_body(limit);
                    Value::Function
                }
                _ if is_keyword(&n) => Value::Unknown,
                _ => {
                    self.pos += 1;
                    self.get(&n)
                }
            },
            Tok::Sym("(") => {
                self.pos += 1;
                let v = self.expr(limit);
                self.eat_sym(")");
                v
            }
            Tok::Sym("{") => self.table(limit),
            Tok::Sym("...") => {
                self.pos += 1;
                Value::Unknown
            }
            Tok::Sym(_) => Value::Unknown,
        }
    }

    fn table(&mut self, limit: usize) -> Value {
        self.eat_sym("{");
        let mut fields = Vec::new();
        while self.pos < limit && !self.eat_sym("}") {
            if self.eat_sym("[") {
                let key = self.expr(limit);
                self.eat_sym("]");
                self.eat_sym("=");
                let v = self.expr(limit);
                fields.push((key.as_text().map(str::to_owned), v));
            } else if matches!(self.peek(), Some(Tok::Name(_))) && matches!(self.peek_at(1), Some(Tok::Sym("="))) {
                let key = self.name();
                self.pos += 1;
                let v = self.expr(limit);
                fields.push((key, v));
            } else {
                let before = self.pos;
                let v = self.expr(limit);
                if self.pos == before {
                    self.pos += 1;
                }
                fields.push((None, v));
            }
            if !self.eat_sym(",") {
                self.eat_sym(";");
            }
        }
        Value::Table(fields)
    }

    /// A name or `(…)` with what follows it: `.field`, `[key]`, calls.
    fn suffixed(&mut self, limit: usize) -> Value {
        let line = self.line();
        // `require(…)`, and `pcall(require, …)`, unless the config named something else so: which
        // of the call's arguments is the module's name.
        let builtin = |c: &Self, at: usize, name: &str| {
            matches!(c.peek_at(at), Some(Tok::Name(n)) if n == name) && c.get(name) == Value::Unknown
        };
        let require = if builtin(self, 0, "require") {
            Some(0)
        } else if builtin(self, 0, "pcall")
            && matches!(self.peek_at(1), Some(Tok::Sym("(")))
            && builtin(self, 2, "require")
            && matches!(self.peek_at(3), Some(Tok::Sym(",")))
        {
            Some(1)
        } else {
            None
        };
        let mut v = self.primary(limit);
        let mut plain = true;
        while self.pos < limit {
            if self.is_sym(".") {
                // `..` is its own token, so a lone `.` is always a field.
                self.pos += 1;
                let field = self.name().unwrap_or_default();
                v = match v {
                    Value::Path(p) => Value::Path(format!("{p}.{field}")),
                    Value::Table(_) => v.field(&field).cloned().unwrap_or(Value::Unknown),
                    _ => Value::Unknown,
                };
            } else if self.eat_sym("[") {
                self.expr(limit);
                self.eat_sym("]");
                v = Value::Unknown;
            } else if self.eat_sym(":") {
                self.name();
                self.args(limit);
                v = Value::Unknown;
            } else if self.is_sym("(") || self.is_sym("{") || matches!(self.peek(), Some(Tok::Text(_))) {
                v = self.call(v, require.filter(|_| plain), line, limit);
            } else {
                break;
            }
            plain = false;
        }
        v
    }

    fn args(&mut self, limit: usize) -> Vec<Value> {
        match self.peek() {
            Some(Tok::Text(t)) => {
                let t = t.clone();
                self.pos += 1;
                vec![Value::Text(t)]
            }
            Some(Tok::Sym("{")) => vec![self.table(limit)],
            Some(Tok::Sym("(")) => {
                self.pos += 1;
                let mut args = Vec::new();
                while self.pos < limit && !self.eat_sym(")") {
                    let before = self.pos;
                    args.push(self.expr(limit));
                    if !self.eat_sym(",") && self.pos == before {
                        self.pos += 1;
                    }
                }
                args
            }
            _ => Vec::new(),
        }
    }

    /// `require`: the call is `require`'s (or `pcall`'s of `require`), and which argument is the
    /// module's name.
    fn call(&mut self, callee: Value, require: Option<usize>, line: usize, limit: usize) -> Value {
        let path = match &callee {
            Value::Path(p) => Some(p.clone()),
            _ => None,
        };
        // A submap's binds: its name, and a one-shot submap's reset name, before the function with
        // them is read (`hl.define_submap(name[, reset], function)`).
        if path.as_deref() == Some("hl.define_submap") && self.is_sym("(") {
            let save = self.pos;
            self.pos += 1;
            let name = self.expr(limit).as_text().map(str::to_owned).unwrap_or_default();
            let mut reset = String::new();
            // Not the function itself: reading it here would make its binds outside the submap.
            if self.is_sym(",") && !matches!(self.peek_at(1), Some(Tok::Name(n)) if n == "function") {
                self.pos += 1;
                let second = self.expr(limit);
                if self.is_sym(",") {
                    reset = second.as_text().unwrap_or_default().to_owned();
                }
            }
            self.pos = save;
            let outer = std::mem::replace(&mut self.submap, (name, reset));
            self.args(limit);
            self.submap = outer;
            return Value::Unknown;
        }
        // What runs as Hyprland starts: the event's name before its function is read.
        if path.as_deref() == Some("hl.on") && self.is_sym("(") {
            let save = self.pos;
            self.pos += 1;
            let start = self.expr(limit).as_text() == Some("hyprland.start");
            self.pos = save;
            let outer = std::mem::replace(&mut self.start_handler, start);
            self.args(limit);
            self.start_handler = outer;
            return Value::Unknown;
        }
        let args = self.args(limit);
        let end_line = self.toks.get(self.pos.saturating_sub(1)).map_or(line, |(_, l)| *l);
        match path.as_deref() {
            Some("hl.bind") => {
                self.bind(&args, line, end_line);
                Value::Unknown
            }
            Some("hl.unbind") => {
                if let Some(Value::Text(keys)) = args.first() {
                    self.reader.config.unbinds.push(Unbind { keys: keys.clone(), file: self.file.clone(), line });
                }
                Value::Unknown
            }
            Some("hl.exec_cmd") => {
                if self.at_start
                    && let Some(Value::Text(command)) = args.first()
                {
                    self.reader.config.execs.push(Exec { command: command.clone(), file: self.file.clone(), line });
                }
                Value::Unknown
            }
            Some(p @ ("hl.monitor" | "hl.config" | "hl.device")) => {
                let made = lua_settings(p, args.first().unwrap_or(&Value::Unknown));
                let file = self.file.clone();
                self.reader.config.settings.extend(made.into_iter().map(|what| Setting {
                    what,
                    file: file.clone(),
                    line,
                }));
                Value::Unknown
            }
            Some(p) if p.starts_with("hl.dsp.") => Value::Dispatcher(p["hl.dsp.".len()..].to_owned(), args),
            _ => {
                if let Some(Value::Text(name)) = require.and_then(|at| args.get(at)) {
                    let from = self.file.clone();
                    self.reader.require(name, &from, line);
                }
                Value::Unknown
            }
        }
    }

    fn bind(&mut self, args: &[Value], line: usize, end_line: usize) {
        let (mods, key) = match args.first() {
            Some(Value::Text(keys)) => split_lua_keys(keys),
            _ => (Vec::new(), String::new()),
        };
        let opts = args.get(2);
        // A bind with an argument or option Lituus didn't follow can't be written again: it
        // would come out with `nil` in its place. It's listed as unread.
        let action = match args.get(1) {
            Some(Value::Dispatcher(name, a)) if !a.iter().chain(opts).any(Value::unknown) => {
                Action::Dispatcher { name: name.clone(), args: a.clone() }
            }
            _ => Action::Unread,
        };
        let flag = |name: &str| opts.and_then(|o| o.field(name)).is_some_and(Value::truthy);
        // Any other is kept as written, `{ submap = "resize" }` too: Hyprland has no such option,
        // and its bind is a global one (Lituus 0.6.0 wrote it so, see `parts::shortcuts::unstale`).
        const KNOWN: [&str; 8] =
            ["repeating", "locked", "release", "long_press", "mouse", "non_consuming", "description", "desc"];
        let options = match opts {
            Some(Value::Table(fields)) => fields
                .iter()
                .filter_map(|(k, v)| {
                    k.as_ref().filter(|k| !KNOWN.contains(&k.as_str())).map(|k| (k.clone(), v.to_lua()))
                })
                .collect(),
            _ => Vec::new(),
        };
        let flags = Flags {
            repeating: flag("repeating"),
            locked: flag("locked"),
            release: flag("release"),
            long_press: flag("long_press"),
            mouse: flag("mouse"),
            non_consuming: flag("non_consuming"),
            letters: String::new(),
            options,
        };
        let description = opts
            .and_then(|o| o.field("description").or_else(|| o.field("desc")))
            .and_then(Value::as_text)
            .unwrap_or_default()
            .to_owned();
        let (submap, submap_reset) = self.submap.clone();
        self.reader.config.binds.push(Bind {
            mods,
            key,
            action,
            flags,
            description,
            file: self.file.clone(),
            line,
            end_line,
            submap,
            submap_reset,
        });
    }
}

/// What an `hl.monitor`, `hl.config` or `hl.device` call sets of what Lituus's pages write.
fn lua_settings(call: &str, table: &Value) -> Vec<Set> {
    let Value::Table(fields) = table else { return Vec::new() };
    match call {
        "hl.monitor" => table
            .field("output")
            .and_then(Value::as_text)
            .map(|o| Set::Monitor(o.to_owned(), lua_fields(fields, &["output"])))
            .into_iter()
            .collect(),
        "hl.device" => {
            let Some(name) = table.field("name").and_then(Value::as_text) else { return Vec::new() };
            lua_fields(fields, &["name"]).into_iter().map(|(k, v)| Set::Device(name.to_owned(), k, v)).collect()
        }
        _ => {
            let Some(Value::Table(input)) = table.field("input") else { return Vec::new() };
            lua_fields(input, &[]).into_iter().map(|(k, v)| Set::Input(k, v)).collect()
        }
    }
}

fn is_keyword(n: &str) -> bool {
    matches!(
        n,
        "and"
            | "break"
            | "do"
            | "else"
            | "elseif"
            | "end"
            | "for"
            | "goto"
            | "if"
            | "in"
            | "local"
            | "not"
            | "or"
            | "repeat"
            | "return"
            | "then"
            | "until"
            | "while"
    )
}

fn arith(op: &str, a: Value, b: Value) -> Value {
    if op == ".." {
        return match (a.concat_text(), b.concat_text()) {
            (Some(a), Some(b)) => Value::Text(a + &b),
            _ => Value::Unknown,
        };
    }
    let num = |v: &Value| match v {
        Value::Int(i) => Some(*i as f64),
        Value::Float(f) => Some(*f),
        Value::Text(t) => t.trim().parse().ok(),
        _ => None,
    };
    let ints = matches!((&a, &b), (Value::Int(_), Value::Int(_)));
    let (Some(x), Some(y)) = (num(&a), num(&b)) else { return Value::Unknown };
    let int = |f: f64| if ints { Value::Int(f as i64) } else { Value::Float(f) };
    match op {
        "+" => int(x + y),
        "-" => int(x - y),
        "*" => int(x * y),
        "/" => Value::Float(x / y),
        "//" if y != 0.0 => int((x / y).floor()),
        "%" if y != 0.0 => int(x - (x / y).floor() * y),
        "^" => Value::Float(x.powf(y)),
        _ => Value::Unknown,
    }
}

// ---- hyprlang ----------------------------------------------------------------------------------

/// hyprlang's dispatchers that Lua names otherwise, and the argument Lua would give them.
fn conf_action(dispatcher: &str, arg: &str, mouse: bool) -> Action {
    let text = |s: &str| vec![Value::Text(s.to_owned())];
    let table = |k: &str, v: Value| vec![Value::Table(vec![(Some(k.to_owned()), v)])];
    let number_or_text =
        |s: &str| s.trim().parse::<i64>().map_or_else(|_| Value::Text(s.trim().to_owned()), Value::Int);
    let direction = |s: &str| {
        Value::Text(
            match s.trim() {
                "l" => "left",
                "r" => "right",
                "u" | "t" => "up",
                "d" | "b" => "down",
                other => other,
            }
            .to_owned(),
        )
    };
    let fields = |pairs: &[(&str, Value)]| {
        vec![Value::Table(pairs.iter().map(|(k, v)| (Some((*k).to_owned()), v.clone())).collect())]
    };
    let number = |s: &str| -> Option<Value> {
        s.parse::<i64>()
            .map(Value::Int)
            .ok()
            .or_else(|| s.parse::<f64>().ok().filter(|f| f.is_finite()).map(Value::Float))
    };
    // An argument goes into the Lua form's own field (`closewindow, class:mpv` is
    // `window.close({ window = "class:mpv" })`, as Hyprland 0.55 to 0.57 take it), or the
    // dispatcher stays the hyprlang one it is (the last arm), written back as it was read: never
    // the Lua form without its argument, which does something else.
    let arg = arg.trim();
    let none = arg.is_empty();
    let window = |name: &'static str| (name, if none { Vec::new() } else { table("window", Value::Text(arg.into())) });
    let is_direction = matches!(arg, "l" | "r" | "u" | "t" | "d" | "b" | "left" | "right" | "up" | "down");
    let words: Vec<&str> = arg.split_whitespace().collect();
    let (name, args) = match dispatcher.trim() {
        "exec" => ("exec_cmd", text(arg)),
        "execr" => ("exec_raw", text(arg)),
        "killactive" if none => ("window.close", Vec::new()),
        "closewindow" => window("window.close"),
        "forcekillactive" if none => ("window.kill", Vec::new()),
        "killwindow" => window("window.kill"),
        "togglefloating" | "setfloating" | "settiled" => {
            let action = match dispatcher.trim() {
                "setfloating" => "enable",
                "settiled" => "disable",
                _ => "toggle",
            };
            let mut f = vec![("action", Value::Text(action.into()))];
            if !none {
                f.push(("window", Value::Text(arg.into())));
            }
            ("window.float", fields(&f))
        }
        "fullscreen" if matches!(arg, "" | "0" | "1") => {
            ("window.fullscreen", if arg == "1" { table("mode", Value::Text("maximized".into())) } else { Vec::new() })
        }
        "pseudo" => window("window.pseudo"),
        "pin" => window("window.pin"),
        // `centerwindow, 1` keeps the reserved area free: Lua's `window.center` has no such field.
        "centerwindow" if none => ("window.center", Vec::new()),
        "movewindow" if !mouse && words.len() == 1 && arg.starts_with("mon:") => {
            ("window.move", table("monitor", Value::Text(arg["mon:".len()..].into())))
        }
        // Pixels: "10 -10" by so much, "exact 800 600" to that size. Not a percentage.
        "resizeactive" => match words.as_slice() {
            ["exact", x, y] if number(x).is_some() && number(y).is_some() => (
                "window.resize",
                fields(&[("x", number(x).unwrap()), ("y", number(y).unwrap()), ("relative", Value::Bool(false))]),
            ),
            [x, y] if number(x).is_some() && number(y).is_some() => (
                "window.resize",
                fields(&[("x", number(x).unwrap()), ("y", number(y).unwrap()), ("relative", Value::Bool(true))]),
            ),
            _ => return Action::Hyprlang { dispatcher: "resizeactive".into(), arg: arg.into() },
        },
        "cyclenext" => match arg {
            "" => ("window.cycle_next", Vec::new()),
            "prev" => ("window.cycle_next", table("next", Value::Bool(false))),
            "tiled" => ("window.cycle_next", table("tiled", Value::Bool(true))),
            "floating" => ("window.cycle_next", table("floating", Value::Bool(true))),
            _ => return Action::Hyprlang { dispatcher: "cyclenext".into(), arg: arg.into() },
        },
        "swapwindow" if is_direction => ("window.swap", table("direction", direction(arg))),
        // `hl.dsp.dpms` takes its action and monitor in a table: given text, it toggles.
        "dpms" => match words.as_slice() {
            [] => ("dpms", Vec::new()),
            [action] if matches!(*action, "on" | "off" | "toggle") => {
                ("dpms", table("action", Value::Text((*action).into())))
            }
            [action, monitor] if matches!(*action, "on" | "off" | "toggle") => (
                "dpms",
                fields(&[("action", Value::Text((*action).into())), ("monitor", Value::Text((*monitor).into()))]),
            ),
            _ => return Action::Hyprlang { dispatcher: "dpms".into(), arg: arg.into() },
        },
        "workspace" => ("focus", table("workspace", number_or_text(arg))),
        "movefocus" if is_direction => ("focus", table("direction", direction(arg))),
        "focusmonitor" => ("focus", table("monitor", Value::Text(arg.into()))),
        // `movetoworkspace, 3,class:mpv` moves another window than the one in focus.
        "movetoworkspace" | "movetoworkspacesilent" => {
            let (workspace, window) = match arg.split_once(',') {
                Some((w, window)) => (w, Some(window.trim())),
                None => (arg, None),
            };
            let mut f = vec![("workspace", number_or_text(workspace))];
            if dispatcher.trim() == "movetoworkspacesilent" {
                f.push(("follow", Value::Bool(false)));
            }
            f.extend(window.map(|w| ("window", Value::Text(w.into()))));
            ("window.move", fields(&f))
        }
        "movewindow" if mouse => ("window.drag", Vec::new()),
        "resizewindow" if mouse => ("window.resize", Vec::new()),
        "movewindow" if is_direction => ("window.move", table("direction", direction(arg))),
        "togglespecialworkspace" => ("workspace.toggle_special", text(if none { "special" } else { arg })),
        "togglesplit" => ("layout", text("togglesplit")),
        "layoutmsg" => ("layout", text(arg)),
        "togglegroup" => ("group.toggle", Vec::new()),
        "exit" => ("exit", Vec::new()),
        "submap" => ("submap", text(arg)),
        "global" => ("global", text(arg)),
        // `hl.dsp.pass` takes the window in a table; with text it's an error.
        "pass" => ("pass", table("window", Value::Text(arg.into()))),
        // No Lua name Lituus knows (`hl.dsp.focuswindow` isn't one), or an argument Lua's form
        // has no field for.
        other => return Action::Hyprlang { dispatcher: other.to_owned(), arg: arg.to_owned() },
    };
    Action::Dispatcher { name: name.to_owned(), args }
}

/// hyprlang's `$name = value` variables put in.
fn substitute(text: &str, vars: &HashMap<String, String>) -> String {
    let mut names: Vec<&String> = vars.keys().collect();
    // The longest first, so $mainModShift isn't read as $mainMod + "Shift".
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    let mut out = text.to_owned();
    for n in names {
        out = out.replace(&format!("${n}"), &vars[n]);
    }
    out
}

fn expand_home(path: &str, dir: &Path) -> PathBuf {
    let path = path.trim();
    if let Some(rest) = path.strip_prefix("~/") {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(rest)
    } else if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        dir.join(path)
    }
}

/// A hyprlang line without its comment: a lone `#` starts one, `##` is a literal `#`.
fn conf_line(raw: &str) -> String {
    let line = raw.replace("##", "\u{0}");
    line.split('#').next().unwrap_or_default().replace('\u{0}', "#")
}

/// The files a `source` names: the one, or those a pattern in it matches (`*`, `?`, `[…]`),
/// sorted, as Hyprland's glob(3) gives them.
fn sourced(path: &Path) -> Vec<PathBuf> {
    if !path.to_string_lossy().contains(['*', '?', '[']) {
        return vec![path.to_path_buf()];
    }
    let mut found = vec![PathBuf::new()];
    for part in path.components() {
        let name = part.as_os_str().to_string_lossy();
        if !name.contains(['*', '?', '[']) {
            found.iter_mut().for_each(|p| p.push(part));
            continue;
        }
        let pattern: Vec<char> = name.chars().collect();
        let mut next = Vec::new();
        for dir in &found {
            let Ok(entries) =
                std::fs::read_dir(if dir.as_os_str().is_empty() { Path::new(".") } else { dir.as_path() })
            else {
                continue;
            };
            let mut names: Vec<String> =
                entries.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            for n in names {
                // As glob(3): a leading dot is matched only by one in the pattern.
                let chars: Vec<char> = n.chars().collect();
                if (!n.starts_with('.') || name.starts_with('.')) && wildcard(&pattern, &chars) {
                    next.push(dir.join(&n));
                }
            }
        }
        found = next;
    }
    found.retain(|p| p.exists());
    found
}

/// `name` matches the shell pattern `pattern`: `*`, `?` and `[…]` (`[!…]` for none of them).
fn wildcard(pattern: &[char], name: &[char]) -> bool {
    match pattern.first() {
        None => name.is_empty(),
        Some('*') => (0..=name.len()).any(|k| wildcard(&pattern[1..], &name[k..])),
        Some('?') => !name.is_empty() && wildcard(&pattern[1..], &name[1..]),
        Some('[') if pattern.iter().skip(2).any(|c| *c == ']') => {
            let close = pattern.iter().skip(2).position(|c| *c == ']').map_or(0, |p| p + 2);
            let (negate, set) = match pattern[1] {
                '!' | '^' => (true, &pattern[2..close]),
                _ => (false, &pattern[1..close]),
            };
            let Some(&c) = name.first() else { return false };
            let mut hit = false;
            let mut k = 0;
            while k < set.len() {
                if k + 2 < set.len() && set[k + 1] == '-' {
                    hit |= (set[k]..=set[k + 2]).contains(&c);
                    k += 3;
                } else {
                    hit |= set[k] == c;
                    k += 1;
                }
            }
            hit != negate && wildcard(&pattern[close + 1..], &name[1..])
        }
        Some(p) => name.first() == Some(p) && wildcard(&pattern[1..], &name[1..]),
    }
}

fn read_conf(path: &Path, vars: &mut HashMap<String, String>, config: &mut Config, seen: &mut Vec<PathBuf>) {
    let Ok(canonical) = path.canonicalize() else { return };
    if seen.contains(&canonical) {
        return;
    }
    seen.push(canonical);
    let Ok(text) = std::fs::read_to_string(path) else { return };
    conf_text(&text, path, vars, config, Some(seen));
}

/// The settings hyprlang `text` (a part of Lituus's file) makes, as if it were `file`; its
/// `source` lines aren't followed.
fn conf_settings(text: &str, file: &Path) -> Vec<Setting> {
    let mut config = Config::default();
    conf_text(text, file, &mut HashMap::new(), &mut config, None);
    config.settings
}

/// The settings a part of Lituus's file makes (`text`, in Lua or hyprlang, as if it were
/// `file`): what a later line of the user's config is compared with (`Set::undoes`).
pub fn settings_in(text: &str, file: &Path, lua: bool) -> Vec<Setting> {
    if lua { parse_lua(text, file).settings } else { conf_settings(text, file) }
}

/// A `device { … }` block being read: the device's name, and its options with their values and
/// lines.
struct DeviceBlock {
    name: String,
    options: Vec<(String, String, usize)>,
}

/// A `monitorv2 { … }` block being read: its output with its line, and its other fields.
#[derive(Default)]
struct MonitorBlock {
    output: Option<(String, usize)>,
    fields: Vec<(String, String)>,
}

/// Reads the hyprlang `text` of `path` into `config`, and the files its `source` lines name
/// with `seen` (the files read so far); without, they aren't read.
fn conf_text(
    text: &str,
    path: &Path,
    vars: &mut HashMap<String, String>,
    config: &mut Config,
    mut seen: Option<&mut Vec<PathBuf>>,
) {
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut submap: (String, String) = Default::default();
    // The blocks the line is in ("input", "touchpad"), and the device or monitorv2 block.
    let mut blocks: Vec<String> = Vec::new();
    let mut device: Option<DeviceBlock> = None;
    let mut monitor: Option<MonitorBlock> = None;
    let is_device = |b: &str| b == "device" || b.starts_with("device:");
    for (i, raw) in text.lines().enumerate() {
        let line = conf_line(raw);
        let trimmed = line.trim();
        if let Some(block) = trimmed.strip_suffix('{').filter(|b| !b.contains('=')).map(str::trim) {
            if is_device(block) {
                // `device:name {` before Hyprland 0.38.
                let name = block.strip_prefix("device:").unwrap_or_default().trim().to_owned();
                device = Some(DeviceBlock { name, options: Vec::new() });
            } else if block == "monitorv2" {
                monitor = Some(MonitorBlock::default());
            }
            blocks.push(block.to_owned());
            continue;
        }
        if trimmed == "}" {
            match blocks.pop() {
                Some(b) if is_device(&b) => {
                    if let Some(DeviceBlock { name, options }) = device.take()
                        && !name.is_empty()
                    {
                        config.settings.extend(options.into_iter().map(|(option, value, line)| Setting {
                            what: Set::Device(name.clone(), option, value),
                            file: path.to_path_buf(),
                            line,
                        }));
                    }
                }
                Some(b) if b == "monitorv2" => {
                    if let Some(MonitorBlock { output: Some((output, line)), fields }) = monitor.take() {
                        config.settings.push(Setting {
                            what: Set::Monitor(output, fields),
                            file: path.to_path_buf(),
                            line,
                        });
                    }
                }
                _ => {}
            }
            continue;
        }
        let Some((name, value)) = line.split_once('=') else { continue };
        let (name, value) = (name.trim(), value.trim());
        if let Some(var) = name.strip_prefix('$') {
            let value = substitute(value, vars);
            vars.insert(var.to_owned(), value);
            continue;
        }
        let value = substitute(value, vars);
        if let Some(block) = device.as_mut() {
            if name == "name" {
                block.name = value;
            } else {
                block.options.push((name.replace('-', "_"), setting_value(&value), i + 1));
            }
            continue;
        }
        if let Some(block) = monitor.as_mut().filter(|_| blocks.last().is_some_and(|b| b == "monitorv2")) {
            if name == "output" {
                block.output = Some((value, i + 1));
            } else {
                block.fields.push((conf_monitor_field(name), setting_value(&value)));
            }
            continue;
        }
        if let Some(what) = conf_setting(&blocks, name, &value) {
            config.settings.push(Setting { what, file: path.to_path_buf(), line: i + 1 });
            continue;
        }
        match name {
            "source" => {
                let Some(seen) = seen.as_deref_mut() else { continue };
                // Noted also when the file isn't there (yet), or was read before.
                for target in sourced(&expand_home(&value, dir)) {
                    let before = config.ran();
                    config.sources.push(Source {
                        target: target.clone(),
                        file: path.to_path_buf(),
                        line: i + 1,
                        before,
                    });
                    read_conf(&target, vars, config, seen);
                }
            }
            "submap" => submap = conf_submap(&value),
            _ if blocks.is_empty() && is_conf_exec(name) => {
                config.execs.push(Exec { command: value, file: path.to_path_buf(), line: i + 1 });
            }
            _ => {
                if let Some(b) = conf_bind(name, &value, path, i + 1, (&submap.0, &submap.1)) {
                    config.binds.push(b);
                }
            }
        }
    }
}

/// hyprlang's keywords that run a command as Hyprland starts (`exec` and `execr` also when it
/// reads its config again); not `exec-shutdown`.
fn is_conf_exec(name: &str) -> bool {
    matches!(name, "exec-once" | "exec" | "execr-once" | "execr")
}

/// What a hyprlang line `name = value` in `blocks` sets of what Lituus's pages write: a
/// monitor's rule (`monitor = DP-1, …`; a `monitorv2` block is read as a whole) or an `input`
/// option, in a block or as `input:touchpad:tap-to-click`.
fn conf_setting(blocks: &[String], name: &str, value: &str) -> Option<Set> {
    let path: Vec<&str> = blocks.iter().map(String::as_str).chain(name.split(':')).map(str::trim).collect();
    match path.as_slice() {
        // A rule without an output is for the monitors no rule names.
        ["monitor"] => conf_monitor(value).map(|(output, fields)| Set::Monitor(output, fields)),
        ["input", rest @ ..] if !rest.is_empty() => {
            Some(Set::Input(rest.join(".").replace('-', "_"), setting_value(value)))
        }
        _ => None,
    }
}

/// A `bind… = MODS, KEY, dispatcher, arg` line (`bindd` with a description before the
/// dispatcher), as a bind.
/// The submap a hyprlang `submap = resize[, reset]` line starts, and the one it goes back to
/// (see `Bind::submap_reset`); `submap = reset` ends it.
fn conf_submap(value: &str) -> (String, String) {
    let (name, reset) = value.split_once(',').unwrap_or((value, ""));
    match name.trim() {
        "reset" => Default::default(),
        name => (name.to_owned(), reset.trim().to_owned()),
    }
}

fn conf_bind(name: &str, value: &str, path: &Path, line: usize, submap: (&str, &str)) -> Option<Bind> {
    let letters = name.strip_prefix("bind")?;
    if !letters.chars().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    let described = letters.contains('d');
    let mut fields = value.splitn(if described { 5 } else { 4 }, ',').map(str::trim);
    let mods = split_conf_mods(fields.next().unwrap_or_default());
    let key = fields.next().unwrap_or_default().to_owned();
    let description = if described { fields.next().unwrap_or_default().to_owned() } else { String::new() };
    let dispatcher = fields.next().unwrap_or_default();
    let arg = fields.next().unwrap_or_default();
    let mouse = letters.contains('m');
    Some(Bind {
        mods,
        key,
        action: conf_action(dispatcher, arg, mouse),
        flags: Flags {
            repeating: letters.contains('e'),
            locked: letters.contains('l'),
            release: letters.contains('r'),
            long_press: letters.contains('o'),
            mouse,
            non_consuming: letters.contains('n'),
            letters: letters.chars().filter(|c| !"elromnd".contains(*c)).collect(),
            options: Vec::new(),
        },
        description,
        file: path.to_path_buf(),
        line,
        end_line: line,
        submap: submap.0.to_owned(),
        submap_reset: submap.1.to_owned(),
    })
}

/// The binds, unbinds and `exec…` lines in hyprlang `text` (a part of Lituus's file), as if it
/// were `file`; its `source`s and variables aren't followed, its `submap =` lines are. Unbinds'
/// keys are written as Lua writes them.
pub fn parse_conf(text: &str, file: &Path) -> Config {
    let mut config = Config::default();
    let mut submap: (String, String) = Default::default();
    for (i, raw) in text.lines().enumerate() {
        let line = conf_line(raw);
        let Some((name, value)) = line.split_once('=') else { continue };
        let (name, value) = (name.trim(), value.trim());
        if name == "unbind" {
            let mut fields = value.splitn(2, ',').map(str::trim);
            let mods = split_conf_mods(fields.next().unwrap_or_default());
            let key = fields.next().unwrap_or_default();
            let keys = mods.iter().map(String::as_str).chain(std::iter::once(key)).collect::<Vec<_>>().join(" + ");
            config.unbinds.push(Unbind { keys, file: file.to_path_buf(), line: i + 1 });
        } else if name == "submap" {
            submap = conf_submap(value);
        } else if is_conf_exec(name) {
            config.execs.push(Exec { command: value.to_owned(), file: file.to_path_buf(), line: i + 1 });
        } else if let Some(b) = conf_bind(name, value, file, i + 1, (&submap.0, &submap.1)) {
            config.binds.push(b);
        }
    }
    config
}

/// Lua's keys ("SUPER + SHIFT + Q") as hyprlang's `MODS, KEY`: "SUPER SHIFT, Q".
pub fn conf_keys(keys: &str) -> String {
    let (mods, key) = split_lua_keys(keys);
    format!("{}, {key}", mods.join(" "))
}

// ---- Hyprland now ------------------------------------------------------------------------------

/// A bind as `hyprctl binds` reports it: no file or line, and for Lua no readable action.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct LiveBind {
    pub modmask: u32,
    pub key: String,
    pub keycode: i64,
    pub submap: String,
    pub description: String,
    pub dispatcher: String,
    pub arg: String,
    pub mouse: bool,
    pub locked: bool,
    pub release: bool,
    pub repeat: bool,
}

impl LiveBind {
    /// The same bind as one read from the config: the modifiers, and the key (keysym names are
    /// matched without case, as Hyprland does).
    pub fn matches(&self, bind: &Bind) -> bool {
        self.modmask == bind.modmask()
            && self.submap == bind.submap
            && (self.key.eq_ignore_ascii_case(&bind.key)
                || bind.key.strip_prefix("code:").and_then(|c| c.parse::<i64>().ok()) == Some(self.keycode))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lua's escapes read as Lua reads them, so a changed bind is written back as it was (the
    /// Fable review's C2-10).
    #[test]
    fn lua_escapes_read_as_lua_reads_them() {
        let toks = tokens("\"a\\x41\\u{48}\\z\n   b\\65\\a\" 'x'");
        assert_eq!(toks[0].0, Tok::Text("aAHbA\u{7}".into()));
        assert_eq!(toks[1], (Tok::Text("x".into()), 2));
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lituus-hypr-binds-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn dispatcher(b: &Bind) -> (&str, &[Value]) {
        match &b.action {
            Action::Dispatcher { name, args } => (name, args),
            Action::Hyprlang { dispatcher, .. } => (dispatcher, &[]),
            Action::Unread => ("", &[]),
        }
    }

    /// Hyprland 0.57's own example config.
    #[test]
    fn reads_the_default_config() {
        let d = dir("default");
        std::fs::write(d.join("hyprland.lua"), include_str!("../tests/fixtures/default.lua")).unwrap();
        let binds = read(&d, true).binds;
        assert_eq!(binds.len(), 48, "{binds:#?}");
        let first = &binds[0];
        assert_eq!((first.mods.as_slice(), first.key.as_str(), first.line), (&["SUPER".to_owned()][..], "Q", 268));
        assert_eq!(dispatcher(first), ("exec_cmd", &[Value::Text("kitty".into())][..]));
        // Assigned to a local: still a bind.
        assert_eq!(dispatcher(&binds[1]), ("window.close", &[][..]));
        // The loop: 1 to 9, then 0 for workspace 10.
        let ws: Vec<&Bind> = binds.iter().filter(|b| b.line == 288).collect();
        assert_eq!(ws.len(), 10);
        assert_eq!(ws.iter().map(|b| b.key.as_str()).collect::<String>(), "1234567890");
        assert_eq!(ws[9].action.field("workspace"), Some(&Value::Int(10)));
        let moved: Vec<&Bind> = binds.iter().filter(|b| b.line == 289).collect();
        assert_eq!(moved[0].mods, ["SUPER", "SHIFT"]);
        let drag = binds.iter().find(|b| b.key == "mouse:272").unwrap();
        assert!(drag.flags.mouse);
        assert_eq!(dispatcher(drag).0, "window.drag");
        let volume = binds.iter().find(|b| b.key == "XF86AudioRaiseVolume").unwrap();
        assert!(volume.flags.locked && volume.flags.repeating && volume.mods.is_empty());
        assert_eq!(volume.action.text(), Some("wpctl set-volume -l 1 @DEFAULT_AUDIO_SINK@ 5%+"));
        assert_eq!(
            binds.iter().find(|b| b.key == "V").unwrap().action.field("action"),
            Some(&Value::Text("toggle".into()))
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn follows_requires_submaps_and_reads_what_it_can() {
        let d = dir("lua");
        std::fs::write(
            d.join("hyprland.lua"),
            r#"local mod = "SUPER"
local apps = { term = "foot" }
require("binds")
hl.bind(mod .. " + T", function() hl.dispatch(hl.dsp.exec_cmd("foot")) end) -- a function
hl.bind(
    mod .. " + B",
    hl.dsp.exec_cmd("firefox"),
    { description = "Browser" }
)
hl.define_submap("resize", function()
    hl.bind("right", hl.dsp.window.resize({ x = 10, y = 0 }), { repeating = true })
    hl.bind("escape", hl.dsp.submap("reset"))
end)
--[[ hl.bind("SUPER + X", hl.dsp.exit()) ]]
"#,
        )
        .unwrap();
        std::fs::write(d.join("binds.lua"), "hl.bind('ALT + code:10', hl.dsp.focus({ workspace = 1 }))\n").unwrap();
        let binds = read(&d, true).binds;
        let keys: Vec<(&str, usize, &str)> =
            binds.iter().map(|b| (b.key.as_str(), b.line, b.submap.as_str())).collect();
        assert_eq!(
            keys,
            [("code:10", 1, ""), ("T", 4, ""), ("B", 5, ""), ("right", 11, "resize"), ("escape", 12, "resize")]
        );
        assert_eq!(binds[0].file, d.join("binds.lua"));
        assert_eq!(binds[1].action, Action::Unread);
        assert_eq!((binds[2].description.as_str(), binds[2].end_line), ("Browser", 9));
        assert!(binds[3].flags.repeating);
        assert_eq!(binds[0].modmask(), 8);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn writes_hyprlang_and_reads_it_back() {
        let lua = "hl.bind(\"SUPER + Q\", hl.dsp.window.close(), { locked = true })\n\
                   hl.bind(\"SUPER + SHIFT + 3\", hl.dsp.window.move({ workspace = 3, follow = false }))\n\
                   hl.bind(\"SUPER + B\", hl.dsp.exec_cmd(\"firefox --new-window\"), { description = \"Browser\" })\n\
                   hl.bind(\"SUPER + left\", hl.dsp.focus({ direction = \"left\" }))\n";
        let binds = parse_lua(lua, Path::new("x.lua")).binds;
        let conf: Vec<String> = binds.iter().map(|b| b.to_conf().unwrap()).collect();
        assert_eq!(
            conf,
            [
                "bindl = SUPER, Q, killactive,",
                "bind = SUPER SHIFT, 3, movetoworkspacesilent, 3",
                "bindd = SUPER, B, Browser, exec, firefox --new-window",
                "bind = SUPER, left, movefocus, l",
            ]
        );
        let text = format!("unbind = SUPER, J\n{}\n", conf.join("\n"));
        let back = parse_conf(&text, Path::new("lituus.conf"));
        assert_eq!(back.unbinds[0].keys, "SUPER + J");
        assert_eq!(
            back.binds.iter().map(|b| b.action.clone()).collect::<Vec<_>>(),
            binds.iter().map(|b| b.action.clone()).collect::<Vec<_>>()
        );
        assert_eq!(back.binds[2].description, "Browser");
        assert_eq!(conf_keys("SUPER + SHIFT + Q"), "SUPER SHIFT, Q");
    }

    #[test]
    fn reads_hyprlang() {
        let d = dir("conf");
        std::fs::write(
            d.join("hyprland.conf"),
            "$mainMod = SUPER # the main key\n\
             bind = $mainMod, Q, exec, kitty\n\
             bind = $mainMod SHIFT, 2, movetoworkspace, 2\n\
             source = ./more.conf\n\
             bindel = , XF86AudioRaiseVolume, exec, wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%+\n\
             bindm = $mainMod, mouse:272, movewindow\n\
             submap = resize\n\
             binde = , right, resizeactive, 10 0\n\
             submap = reset\n",
        )
        .unwrap();
        std::fs::write(d.join("more.conf"), "bindd = SUPER_SHIFT, B, Browser, exec, firefox\n").unwrap();
        let binds = read(&d, false).binds;
        assert_eq!(binds.len(), 6);
        assert_eq!(dispatcher(&binds[0]), ("exec_cmd", &[Value::Text("kitty".into())][..]));
        assert_eq!(binds[1].mods, ["SUPER", "SHIFT"]);
        assert_eq!(binds[1].action.field("workspace"), Some(&Value::Int(2)));
        assert_eq!(
            (binds[2].description.as_str(), binds[2].file.file_name().unwrap().to_str()),
            ("Browser", Some("more.conf"))
        );
        assert!(binds[3].flags.locked && binds[3].flags.repeating);
        assert_eq!(dispatcher(&binds[4]).0, "window.drag");
        assert_eq!((binds[5].submap.as_str(), dispatcher(&binds[5]).0), ("resize", "window.resize"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn matches_what_hyprland_reports() {
        let live: Vec<LiveBind> = serde_json::from_str(include_str!("../tests/fixtures/binds.json")).unwrap();
        let d = dir("live");
        std::fs::write(d.join("hyprland.lua"), include_str!("../tests/fixtures/default.lua")).unwrap();
        let binds = read(&d, true).binds;
        let unmatched: Vec<&LiveBind> = live.iter().filter(|l| !binds.iter().any(|b| l.matches(b))).collect();
        assert_eq!(unmatched.len(), 1, "{unmatched:?}");
        assert_eq!(unmatched[0].key, "B");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Every bind of the example config, written back as Lua and read again, is the same bind.
    #[test]
    fn writes_binds_as_lua() {
        let d = dir("write");
        std::fs::write(d.join("hyprland.lua"), include_str!("../tests/fixtures/default.lua")).unwrap();
        for b in read(&d, true).binds {
            let lua = b.to_lua().unwrap();
            let again = parse_lua(&lua, Path::new("x.lua")).binds;
            assert_eq!(again.len(), 1, "{lua}");
            assert_eq!(
                (&again[0].mods, &again[0].key, &again[0].action, &again[0].flags),
                (&b.mods, &b.key, &b.action, &b.flags),
                "{lua}"
            );
        }
        let b = Bind {
            mods: vec!["SUPER".into()],
            key: "D".into(),
            action: Action::Dispatcher {
                name: "exec_cmd".into(),
                args: vec![Value::Text("rofi -show \"drun\"".into())],
            },
            flags: Flags { locked: true, ..Flags::default() },
            description: "Open the app launcher".into(),
            file: PathBuf::new(),
            line: 0,
            end_line: 0,
            submap: String::new(),
            submap_reset: String::new(),
        };
        assert_eq!(
            b.to_lua().unwrap(),
            r#"hl.bind("SUPER + D", hl.dsp.exec_cmd("rofi -show \"drun\""), { locked = true, description = "Open the app launcher" })"#
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A hyprlang dispatcher Lituus has no Lua for, or with an argument Lua's form has no field
    /// for, isn't written in Lua under its hyprlang name: `hl.dsp.resizeactive("10% 0")` calls a
    /// field `hl.dsp` doesn't have, an error that stops the rest of lituus.lua from loading
    /// (Hyprland 0.57.2). It goes back into hyprlang as it was. `pass` takes its window in a table.
    #[test]
    fn a_hyprlang_dispatcher_without_a_lua_name_isnt_written_in_lua() {
        let conf = "binde = , right, resizeactive, 10% 0\nbind = ALT, Tab, cyclenext, visible\nbind = SUPER, F10, pass, class:^(obs)$\n";
        let binds = parse_conf(conf, Path::new("x.conf")).binds;
        assert_eq!(binds[0].to_lua(), None);
        assert_eq!(binds[1].to_lua(), None);
        assert_eq!(binds[0].to_conf().as_deref(), Some("binde = , right, resizeactive, 10% 0"));
        assert_eq!(binds[1].to_conf().as_deref(), Some("bind = ALT, Tab, cyclenext, visible"));
        assert_eq!(binds[0].action.text(), Some("10% 0"));
        assert_eq!(
            binds[2].to_lua().as_deref(),
            Some(r#"hl.bind("SUPER + F10", hl.dsp.pass({ window = "class:^(obs)$" }))"#)
        );
        assert_eq!(binds[2].to_conf().as_deref(), Some("bind = SUPER, F10, pass, class:^(obs)$"));
    }

    /// A submap's bind is written inside its submap's function: `hl.bind` has no `submap` option
    /// and ignores one, so the bind would be a global one (what Hyprland makes of it is checked
    /// in tests/verify.rs). It reads back in its submap, and so does the form Lituus 0.6.0 wrote,
    /// so that its part is written again as it was meant.
    #[test]
    fn a_submaps_bind_is_written_inside_its_submap() {
        let conf = "submap = resize\nbinde = , right, exec, notify-send wider\nsubmap = reset\n";
        let bind = parse_conf(conf, Path::new("x.conf")).binds.remove(0);
        assert_eq!(bind.submap, "resize");
        let lua = bind.to_lua().unwrap();
        assert!(!lua.contains("submap ="), "hl.bind has no such option: {lua}");
        assert!(lua.starts_with(r#"hl.define_submap("resize", function() hl.bind("right", "#), "{lua}");
        assert!(lua.ends_with(", { repeating = true }) end)"), "{lua}");
        let again = parse_lua(&lua, Path::new("x.lua")).binds;
        assert_eq!(again.len(), 1, "{lua}");
        assert_eq!((&again[0].submap, &again[0].action, &again[0].flags), (&bind.submap, &bind.action, &bind.flags));
        assert_eq!(again[0].to_lua().unwrap(), lua);
        // As Lituus 0.6.0 and before wrote it: Hyprland has no such option, and makes a global
        // bind of it. So does Lituus, and it keeps the option as written (Lituus's own part reads
        // it as it was meant: `parts::shortcuts::unstale`).
        let old = r#"hl.bind("escape", hl.dsp.submap("reset"), { submap = "resize" })"#;
        let read = parse_lua(old, Path::new("x.lua")).binds;
        assert_eq!(read[0].submap, "");
        assert_eq!(read[0].to_lua().as_deref(), Some(old));
    }

    /// A one-shot submap goes back to its reset submap after any of its binds; Hyprland keeps
    /// that per bind, so a bind written again keeps it, in Lua and in hyprlang.
    #[test]
    fn a_one_shot_submaps_bind_keeps_where_it_goes_back_to() {
        let lua = r#"hl.define_submap("open", "reset", function()
    hl.bind("F", hl.dsp.exec_cmd("firefox"))
end)
hl.define_submap("plain", function() hl.bind("G", hl.dsp.exec_cmd("gimp")) end)
"#;
        let binds = parse_lua(lua, Path::new("x.lua")).binds;
        let at = |b: &Bind| (b.submap.clone(), b.submap_reset.clone());
        assert_eq!(at(&binds[0]), ("open".into(), "reset".into()));
        assert_eq!(at(&binds[1]), ("plain".into(), String::new()));
        let again = binds[0].to_lua().unwrap();
        assert_eq!(
            again,
            r#"hl.define_submap("open", "reset", function() hl.bind("F", hl.dsp.exec_cmd("firefox")) end)"#
        );
        assert_eq!(at(&parse_lua(&again, Path::new("x.lua")).binds[0]), at(&binds[0]));
        let conf = parse_conf(
            "submap = open, reset\nbind = , F, exec, firefox\nsubmap = reset\nbind = , G, exec, gimp\n",
            Path::new("x.conf"),
        )
        .binds;
        assert_eq!(at(&conf[0]), ("open".into(), "reset".into()));
        assert_eq!(at(&conf[1]), (String::new(), String::new()));
    }

    #[test]
    fn reads_unbinds_and_requires() {
        let c = parse_lua(
            "hl.unbind(\"SUPER + Q\")\nrequire(\"lituus\")\nhl.bind(\"SUPER + Q\", hl.dsp.exit())\n",
            Path::new("l.lua"),
        );
        assert_eq!(c.unbinds, [Unbind { keys: "SUPER + Q".into(), file: "l.lua".into(), line: 1 }]);
        let at = |c: &Config| c.requires.iter().map(|r| (r.name.clone(), r.file.clone(), r.line)).collect::<Vec<_>>();
        assert_eq!(at(&c), [("lituus".to_owned(), PathBuf::from("l.lua"), 2)]);
        // Nothing ran before it but the unbind.
        assert_eq!(c.requires[0].before, Ran { binds: 0, settings: 0 });
        assert_eq!(c.binds.len(), 1);
        // Through pcall, and by a name from a table the config goes through.
        let c = parse_lua("pcall(require, \"lituus\")\n", Path::new("l.lua"));
        assert_eq!(at(&c), [("lituus".to_owned(), PathBuf::from("l.lua"), 1)]);
        let c = parse_lua(
            "local mods = { \"binds\", \"lituus\" }\nfor _, m in ipairs(mods) do\n  require(m)\nend\n\
             for name, keys in pairs({ term = \"SUPER + T\" }) do hl.bind(keys, hl.dsp.exec_cmd(name)) end\n",
            Path::new("l.lua"),
        );
        let names: Vec<&str> = c.requires.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["binds", "lituus"]);
        assert!(c.requires.iter().all(|r| r.line == 3));
        assert_eq!(c.binds.len(), 1);
        // Something the reader doesn't know is gone through once, as before.
        let c = parse_lua("for _, m in ipairs(list()) do require(m) end\n", Path::new("l.lua"));
        assert!(c.requires.is_empty());
        assert_eq!(normalized_keys("SUPER + q"), normalized_keys("super+Q"));
    }

    /// hyprlang takes a lone `#` as a comment; a literal one is written `##`, and read back.
    #[test]
    fn a_hash_survives_hyprlang() {
        let lua = "hl.bind(\"SUPER + C\", hl.dsp.exec_cmd(\"swaybg -c #202020\"), { description = \"Grey #2\" })";
        let b = parse_lua(lua, Path::new("x.lua")).binds.remove(0);
        let line = b.to_conf().unwrap();
        assert_eq!(line, "bindd = SUPER, C, Grey ##2, exec, swaybg -c ##202020");
        let back = parse_conf(&format!("{line} # a comment"), Path::new("lituus.conf")).binds.remove(0);
        assert_eq!(back.action.text(), Some("swaybg -c #202020"));
        assert_eq!(back.description, "Grey #2");
    }

    /// A bind with an argument, an option or keys Lituus didn't follow is unread: written
    /// again, it would have `nil` in their place. Globals of another required file are followed.
    #[test]
    fn what_lituus_doesnt_follow_is_unread() {
        let d = dir("unknown");
        std::fs::write(
            d.join("hyprland.lua"),
            "require(\"vars\")\nlocal term = os.getenv(\"TERMINAL\") or \"kitty\"\n\
             hl.bind(\"SUPER + Return\", hl.dsp.exec_cmd(term))\n\
             hl.bind(\"SUPER + T\", hl.dsp.exec_cmd(terminal))\n\
             hl.bind(mainMod .. \" + Q\", hl.dsp.window.close())\n\
             hl.bind(\"SUPER + L\", hl.dsp.exit(), { locked = isLaptop })\n",
        )
        .unwrap();
        std::fs::write(d.join("vars.lua"), "terminal = \"kitty\"\nlocal mainMod = \"SUPER\"\n").unwrap();
        let binds = read(&d, true).binds;
        assert_eq!(binds[0].action, Action::Unread);
        assert_eq!(binds[0].to_lua(), None);
        assert_eq!(binds[1].action.text(), Some("kitty"));
        // vars.lua's own local isn't the config's.
        assert_eq!((binds[2].key.as_str(), binds[2].action.to_lua().as_deref()), ("", Some("hl.dsp.window.close()")));
        assert_eq!(binds[3].action, Action::Unread);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Bind options Lituus doesn't know stay when it writes the bind again.
    #[test]
    fn flags_lituus_doesnt_know_stay() {
        let c = parse_conf("bindp = SUPER, F9, exec, obs-cli record toggle\n", Path::new("x.conf"));
        assert_eq!(c.binds[0].to_conf().as_deref(), Some("bindp = SUPER, F9, exec, obs-cli record toggle"));
        let lua = r#"hl.bind("SUPER + F9", hl.dsp.exec_cmd("obs"), { locked = true, dont_inhibit = true })"#;
        let b = parse_lua(lua, Path::new("x.lua")).binds.remove(0);
        assert_eq!(b.to_lua().as_deref(), Some(lua));
    }

    /// A hyprlang dispatcher that Lua names otherwise keeps an argument Lua's form doesn't carry:
    /// `movewindow, mon:+1` isn't a direction, nor is `closewindow, class:mpv` the window in focus.
    /// Read as the Lua form, the argument was lost, and the bind written back (changed or turned
    /// on again in lituus.conf) did something else: `movewindow, l`, `killactive`.
    #[test]
    fn a_hyprlang_dispatchers_argument_is_kept() {
        for line in [
            "bind = SUPER SHIFT, M, movewindow, mon:+1",
            "bind = SUPER, X, closewindow, class:mpv",
            "bind = SUPER, K, killwindow, title:^(Firefox)$",
            "bind = SUPER, V, togglefloating, class:mpv",
            "bind = SUPER, C, centerwindow, 1",
            "bind = SUPER, P, pin, class:mpv",
            "bind = SUPER, O, pseudo, class:mpv",
            "bind = SUPER, F, fullscreen, 2",
            "bind = SUPER, M, movetoworkspace, 3,class:mpv",
            "bind = SUPER, N, movetoworkspacesilent, name:mail",
            "binde = , right, resizeactive, 10 -10",
            "bind = SUPER, R, resizeactive, exact 800 600",
            "bind = ALT, Tab, cyclenext,",
            "bind = ALT SHIFT, Tab, cyclenext, prev",
            "bind = SUPER CTRL, left, swapwindow, l",
            "bind = SUPER, T, settiled, class:mpv",
            "bindl = , F12, dpms, off eDP-1",
            "bindl = , F11, dpms, on",
        ] {
            let b = parse_conf(&format!("{line}\n"), Path::new("x.conf")).binds.remove(0);
            assert_eq!(b.to_conf().as_deref(), Some(line), "{:?}", b.action);
            // In Lua too, read back as the same bind, where Lua has a form for it.
            if let Some(lua) = b.to_lua() {
                let again = parse_lua(&lua, Path::new("x.lua")).binds.remove(0);
                assert_eq!(again.to_conf().as_deref(), Some(line), "{lua}");
            }
        }
        // Into the Lua form's own fields, as Hyprland 0.55 to 0.57 take them.
        let lua = |line: &str| parse_conf(line, Path::new("x.conf")).binds.remove(0).action.to_lua();
        for (line, want) in [
            ("bind = SUPER, X, closewindow, class:mpv", r#"hl.dsp.window.close({ window = "class:mpv" })"#),
            ("bind = SUPER SHIFT, M, movewindow, mon:+1", r#"hl.dsp.window.move({ monitor = "+1" })"#),
            (
                "bind = SUPER, M, movetoworkspace, 3,class:mpv",
                r#"hl.dsp.window.move({ workspace = 3, window = "class:mpv" })"#,
            ),
            ("binde = , right, resizeactive, 10 -10", "hl.dsp.window.resize({ x = 10, y = -10, relative = true })"),
            ("bind = ALT SHIFT, Tab, cyclenext, prev", "hl.dsp.window.cycle_next({ next = false })"),
            ("bind = SUPER CTRL, left, swapwindow, l", r#"hl.dsp.window.swap({ direction = "left" })"#),
            ("bindl = , F12, dpms, off eDP-1", r#"hl.dsp.dpms({ action = "off", monitor = "eDP-1" })"#),
        ] {
            assert_eq!(lua(&format!("{line}\n")).as_deref(), Some(want), "{line}");
        }
        // With the arguments Lua's form has, they're still read as it.
        let lua = |line: &str| parse_conf(line, Path::new("x.conf")).binds.remove(0).action.to_lua();
        assert_eq!(
            lua("bind = SUPER SHIFT, left, movewindow, l\n").as_deref(),
            Some(r#"hl.dsp.window.move({ direction = "left" })"#)
        );
        assert_eq!(lua("bind = SUPER, C, killactive,\n").as_deref(), Some("hl.dsp.window.close()"));
        assert_eq!(
            lua("bind = SUPER, F, fullscreen, 1\n").as_deref(),
            Some(r#"hl.dsp.window.fullscreen({ mode = "maximized" })"#)
        );
    }

    /// A carriage return pasted into a description or command is escaped, and read back.
    #[test]
    fn a_carriage_return_is_escaped() {
        assert!(!lua_string("a\rb").contains('\r'));
        let b = parse_lua(r#"hl.bind("SUPER + C", hl.dsp.exec_cmd("a\rb\009c"))"#, Path::new("x.lua")).binds.remove(0);
        assert_eq!(b.action.text(), Some("a\rb\tc"));
        assert_eq!(parse_lua(&b.to_lua().unwrap(), Path::new("x.lua")).binds[0].action, b.action);
    }

    /// A `--[[ … ]]` comment on one line keeps the count of lines.
    #[test]
    fn a_long_comment_on_one_line_keeps_the_count_of_lines() {
        let c = parse_lua("--[[ a note ]]\nhl.bind(\"SUPER + Q\", hl.dsp.exit())\n", Path::new("x.lua"));
        assert_eq!(c.binds[0].line, 2);
        let c = parse_lua("--[[ a\nnote ]]\nhl.bind(\"SUPER + Q\", hl.dsp.exit())\n", Path::new("x.lua"));
        assert_eq!(c.binds[0].line, 3);
        let c = parse_lua("--[[\nnote\n]]\nhl.bind(\"SUPER + Q\", hl.dsp.exit())\n", Path::new("x.lua"));
        assert_eq!(c.binds[0].line, 4);
    }

    /// hyprlang's `source` takes a pattern, as Hyprland's glob does.
    #[test]
    fn follows_a_source_with_a_glob() {
        let d = dir("glob");
        std::fs::create_dir_all(d.join("conf.d")).unwrap();
        std::fs::write(d.join("hyprland.conf"), "source = ./conf.d/*.conf\n").unwrap();
        std::fs::write(d.join("conf.d/b.conf"), "bind = SUPER, Q, killactive,\n").unwrap();
        std::fs::write(d.join("conf.d/a.conf"), "$mainMod = SUPER\nbind = $mainMod, W, exit,\n").unwrap();
        std::fs::write(d.join("conf.d/.hidden.conf"), "bind = SUPER, H, exit,\n").unwrap();
        std::fs::write(d.join("conf.d/c.txt"), "bind = SUPER, T, exit,\n").unwrap();
        let keys: Vec<String> = read(&d, false).binds.iter().map(Bind::keys).collect();
        assert_eq!(keys, ["SUPER + W", "SUPER + Q"]);
        let w = |p: &str, n: &str| wildcard(&p.chars().collect::<Vec<_>>(), &n.chars().collect::<Vec<_>>());
        assert!(w("[a-c]?.conf", "b1.conf") && !w("[!a-c]*", "b") && w("*", "") && !w("?", ""));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn keys() {
        assert_eq!(split_lua_keys("SUPER + SHIFT + Q"), (vec!["SUPER".into(), "SHIFT".into()], "Q".into()));
        assert_eq!(split_lua_keys("XF86AudioMute"), (vec![], "XF86AudioMute".into()));
        assert_eq!(split_lua_keys("super_l + A + B"), (vec!["SUPER_L".into()], "A + B".into()));
        assert_eq!(split_conf_mods("SUPER_SHIFT"), ["SUPER", "SHIFT"]);
        assert_eq!(modifier_bit("ctrl"), Some(4));
    }

    /// What a later line is compared with (R7-3): each value as Hyprland reads it.
    #[test]
    fn values_as_hyprland_reads_them() {
        assert_eq!(setting_value("\"1.50\""), "1.5");
        assert_eq!(setting_value("true"), "1");
        assert_eq!(setting_value("Off"), "0");
        assert_eq!(setting_value("3840x2160@60.000"), "3840x2160@60");
        assert_eq!(setting_value("-1920x0"), "-1920x0");
        assert_eq!(setting_value("-0.25"), "-0.25");
        assert_eq!(setting_value("1.18.1"), "1.18.1");
        assert_eq!(setting_value("grp:win_space_toggle,ctrl:nocaps"), "grp:win_space_toggle,ctrl:nocaps");
        assert_eq!(setting_value(",intl"), ",intl");
    }

    /// Lituus's own parts read to the same settings in Lua and in hyprlang, so a later line in
    /// either is compared with the same values; and a later one that sets them the same doesn't
    /// undo them, one that sets something else does (R7-3).
    #[test]
    fn lituus_parts_read_alike_in_both_languages() {
        use crate::input::{Device, DeviceSettings, InputSettings, MouseSettings};
        let file = Path::new("lituus.lua");
        let sorted = |text: &str, lua: bool| {
            let mut sets: Vec<Set> = settings_in(text, file, lua).into_iter().map(|s| s.what).collect();
            sets.sort_by_key(|s| format!("{s:?}"));
            sets
        };
        let mut input = InputSettings::default();
        input.keyboard.repeat_rate = 33;
        input.keyboard.numlock = true;
        input.mouse.sensitivity = -0.25;
        input.touchpad.tap_to_click = false;
        input.devices.push(Device {
            name: "logitech-mx-master-3s".into(),
            settings: DeviceSettings::Mouse(MouseSettings { sensitivity: 0.4, ..MouseSettings::default() }),
        });
        let lua = sorted(&input.file(true), true);
        assert_eq!(lua, sorted(&input.file(false), false));
        assert!(lua.contains(&Set::Input("numlock_by_default".into(), "1".into())), "{lua:?}");
        assert!(lua.contains(&Set::Device("logitech-mx-master-3s".into(), "sensitivity".into(), "0.4".into())));

        let all: Vec<crate::model::Monitor> =
            serde_json::from_str(include_str!("../tests/fixtures/monitors.json")).unwrap();
        let mut rules: Vec<crate::rules::MonitorRule> =
            all.iter().map(|m| crate::rules::MonitorRule::from_monitor(m, &all)).collect();
        rules[1].vrr = Some(1);
        rules[2].transform = 1;
        rules[2].reserved = [40, 0, 0, 0];
        let by_output = |sets: Vec<Setting>| {
            let mut rules: Vec<(String, Vec<(String, String)>)> = Vec::new();
            for s in sets {
                let Set::Monitor(output, fields) = s.what else { continue };
                match rules.iter_mut().find(|(o, _)| *o == output) {
                    Some((_, all)) => all.extend(fields),
                    None => rules.push((output, fields)),
                }
            }
            rules
        };
        let lua = by_output(settings_in(&crate::rules::file(true, None, &rules, &[]), file, true));
        let conf = by_output(settings_in(&crate::rules::file(false, None, &rules, &[]), file, false));
        assert_eq!(lua.len(), rules.len());
        for ((output, lua), (_, conf)) in lua.iter().zip(&conf) {
            let (lua, conf) = (Set::Monitor(output.clone(), lua.clone()), Set::Monitor(output.clone(), conf.clone()));
            assert!(!lua.undoes(&conf, true) && !conf.undoes(&lua, false), "{lua:?}\n{conf:?}");
        }
        // Lua: a later rule gives only what it changes.
        let (output, mine) = &lua[2];
        let mine = Set::Monitor(output.clone(), mine.clone());
        let later = |fields: &[(&str, &str)]| {
            Set::Monitor(output.clone(), fields.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect())
        };
        assert!(!later(&[("transform", "1")]).undoes(&mine, true));
        assert!(later(&[("transform", "0")]).undoes(&mine, true));
        assert!(!later(&[("sdr_min_luminance", "0.005")]).undoes(&mine, true));
        assert!(later(&[("reserved_area.top", "0")]).undoes(&mine, true));
        // hyprlang: a later rule replaces it, but not the room it reserves.
        let conf_mine = Set::Monitor(output.clone(), conf[2].1.clone());
        let Set::Monitor(_, same) = &conf_mine else { unreachable!() };
        let main: Vec<(&str, &str)> =
            same.iter().filter(|(k, _)| !k.starts_with("reserved")).map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert!(!later(&main).undoes(&conf_mine, false));
        assert!(later(&main[..3]).undoes(&conf_mine, false), "transform 1 is lost");
        assert!(later(&[("reserved_area.top", "10")]).undoes(&conf_mine, false));
    }

    /// A `monitorv2` block is one rule, with its fields.
    #[test]
    fn a_monitorv2_block_is_one_rule() {
        let text = "monitorv2 {\n  output = DP-1\n  mode = 2560x1440@144\n  sdrbrightness = 1.2\n}\n";
        let sets: Vec<Set> = settings_in(text, Path::new("hyprland.conf"), false).into_iter().map(|s| s.what).collect();
        assert_eq!(
            sets,
            [Set::Monitor(
                "DP-1".into(),
                vec![("mode".into(), "2560x1440@144".into()), ("sdr_brightness".into(), "1.2".into())]
            )]
        );
    }
}
