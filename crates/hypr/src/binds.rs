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
}

/// What a bind does.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// A dispatcher, by its Lua name below `hl.dsp` ("window.close", "exec_cmd", "focus"), with its
    /// arguments; hyprlang's dispatchers are named the same way where Lua has one.
    Dispatcher { name: String, args: Vec<Value> },
    /// A Lua function, or something Lituus can't read.
    Unread,
}

impl Action {
    /// The first argument as text (a command, a layout message).
    pub fn text(&self) -> Option<&str> {
        match self {
            Action::Dispatcher { args, .. } => args.first().and_then(Value::as_text),
            Action::Unread => None,
        }
    }

    /// A field of the first argument, when it's a table (`{ workspace = 3 }`).
    pub fn field(&self, name: &str) -> Option<&Value> {
        match self {
            Action::Dispatcher { args, .. } => args.first().and_then(|a| a.field(name)),
            Action::Unread => None,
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
        if !self.submap.is_empty() {
            opts.push(format!("submap = {}", lua_string(&self.submap)));
        }
        let opts = if opts.is_empty() { String::new() } else { format!(", {{ {} }}", opts.join(", ")) };
        Some(format!("hl.bind({}, {action}{opts})", lua_string(&self.keys())))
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Set {
    /// The rule's output: a connector or "desc:…".
    Monitor(String),
    /// An `input` option, as `InputSettings::from_fields` names it: "kb_layout",
    /// "touchpad.tap_to_click".
    Input(String),
    /// A device's option: the device's name, the option ("sensitivity").
    Device(String, String),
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
    /// The dispatcher as Lua writes it, `hl.dsp.window.close()`; none for what Lituus can't read.
    pub fn to_lua(&self) -> Option<String> {
        match self {
            Action::Dispatcher { name, args } => Some(Value::Dispatcher(name.clone(), args.clone()).to_lua()),
            Action::Unread => None,
        }
    }
}

impl Action {
    /// The dispatcher and its argument as hyprlang writes them (`killactive`, `exec` "kitty");
    /// none for what Lituus can't write.
    pub fn to_conf(&self) -> Option<(String, String)> {
        let Action::Dispatcher { name, args } = self else { return None };
        let text = || self.text().unwrap_or_default().to_owned();
        let field = |k: &str| self.field(k).map(value_text);
        let short = |d: String| match d.as_str() {
            "left" => "l".to_owned(),
            "right" => "r".to_owned(),
            "up" => "u".to_owned(),
            "down" => "d".to_owned(),
            _ => d,
        };
        let (d, a): (&str, String) = match name.as_str() {
            "exec_cmd" => ("exec", text()),
            "exec_raw" => ("execr", text()),
            "window.close" => ("killactive", String::new()),
            "window.kill" => ("forcekillactive", String::new()),
            "window.float" => ("togglefloating", String::new()),
            "window.fullscreen" => {
                ("fullscreen", if field("mode").as_deref() == Some("maximized") { "1".into() } else { String::new() })
            }
            "window.pseudo" => ("pseudo", String::new()),
            "window.pin" => ("pin", String::new()),
            "window.center" => ("centerwindow", String::new()),
            "window.drag" => ("movewindow", String::new()),
            "window.resize" => ("resizewindow", String::new()),
            "window.move" => match (field("workspace"), field("direction")) {
                (Some(w), _) if field("follow").as_deref() == Some("false") => ("movetoworkspacesilent", w),
                (Some(w), _) => ("movetoworkspace", w),
                (None, Some(dir)) => ("movewindow", short(dir)),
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
            "reload_config" => ("exec", "hyprctl reload".into()),
            "exit" => ("exit", String::new()),
            other if !other.contains('.') && args.len() <= 1 => (other, text()),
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
    submap: String,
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
            submap: String::new(),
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
        // A submap's binds: its name before the function with them is read.
        if path.as_deref() == Some("hl.define_submap") && self.is_sym("(") {
            let save = self.pos;
            self.pos += 1;
            let name = self.expr(limit).as_text().map(str::to_owned);
            self.pos = save;
            let outer = std::mem::replace(&mut self.submap, name.unwrap_or_default());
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
        const KNOWN: [&str; 9] =
            ["repeating", "locked", "release", "long_press", "mouse", "non_consuming", "description", "desc", "submap"];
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
        let submap = opts
            .and_then(|o| o.field("submap"))
            .and_then(Value::as_text)
            .map_or_else(|| self.submap.clone(), str::to_owned);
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
        });
    }
}

/// What an `hl.monitor`, `hl.config` or `hl.device` call sets of what Lituus's pages write.
fn lua_settings(call: &str, table: &Value) -> Vec<Set> {
    let Value::Table(fields) = table else { return Vec::new() };
    match call {
        "hl.monitor" => {
            table.field("output").and_then(Value::as_text).map(|o| Set::Monitor(o.to_owned())).into_iter().collect()
        }
        "hl.device" => {
            let Some(name) = table.field("name").and_then(Value::as_text) else { return Vec::new() };
            fields
                .iter()
                .filter_map(|(k, _)| k.as_deref().filter(|k| *k != "name"))
                .map(|k| Set::Device(name.to_owned(), k.to_owned()))
                .collect()
        }
        _ => {
            let Some(Value::Table(input)) = table.field("input") else { return Vec::new() };
            let mut out = Vec::new();
            for (k, v) in input {
                let Some(k) = k else { continue };
                match v {
                    Value::Table(inner) => out.extend(
                        inner.iter().filter_map(|(k2, _)| k2.as_ref()).map(|k2| Set::Input(format!("{k}.{k2}"))),
                    ),
                    _ => out.push(Set::Input(k.clone())),
                }
            }
            out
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
    let (name, args) = match dispatcher.trim() {
        "exec" => ("exec_cmd", text(arg)),
        "execr" => ("exec_raw", text(arg)),
        "killactive" | "closewindow" => ("window.close", Vec::new()),
        "forcekillactive" | "killwindow" => ("window.kill", Vec::new()),
        "togglefloating" => ("window.float", table("action", Value::Text("toggle".into()))),
        "fullscreen" => (
            "window.fullscreen",
            if arg.trim() == "1" { table("mode", Value::Text("maximized".into())) } else { Vec::new() },
        ),
        "pseudo" => ("window.pseudo", Vec::new()),
        "pin" => ("window.pin", Vec::new()),
        "centerwindow" => ("window.center", Vec::new()),
        "workspace" => ("focus", table("workspace", number_or_text(arg))),
        "movefocus" => ("focus", table("direction", direction(arg))),
        "focusmonitor" => ("focus", table("monitor", Value::Text(arg.trim().into()))),
        "movetoworkspace" => ("window.move", table("workspace", number_or_text(arg))),
        "movetoworkspacesilent" => (
            "window.move",
            vec![Value::Table(vec![
                (Some("workspace".to_owned()), number_or_text(arg)),
                (Some("follow".to_owned()), Value::Bool(false)),
            ])],
        ),
        "movewindow" if mouse => ("window.drag", Vec::new()),
        "resizewindow" if mouse => ("window.resize", Vec::new()),
        "movewindow" => ("window.move", table("direction", direction(arg))),
        "togglespecialworkspace" => {
            ("workspace.toggle_special", text(if arg.trim().is_empty() { "special" } else { arg.trim() }))
        }
        "togglesplit" => ("layout", text("togglesplit")),
        "layoutmsg" => ("layout", text(arg.trim())),
        "togglegroup" => ("group.toggle", Vec::new()),
        "exit" => ("exit", Vec::new()),
        "submap" => ("submap", text(arg.trim())),
        "dpms" => ("dpms", text(arg.trim())),
        "global" => ("global", text(arg.trim())),
        "pass" => ("pass", text(arg.trim())),
        other => {
            let args = if arg.trim().is_empty() { Vec::new() } else { text(arg.trim()) };
            return Action::Dispatcher { name: other.to_owned(), args };
        }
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
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut submap = String::new();
    // The blocks the line is in ("input", "touchpad"), and the device block's name and options.
    let mut blocks: Vec<String> = Vec::new();
    let mut device: Option<(String, Vec<(String, usize)>)> = None;
    let is_device = |b: &str| b == "device" || b.starts_with("device:");
    for (i, raw) in text.lines().enumerate() {
        let line = conf_line(raw);
        let trimmed = line.trim();
        if let Some(block) = trimmed.strip_suffix('{').filter(|b| !b.contains('=')).map(str::trim) {
            if is_device(block) {
                // `device:name {` before Hyprland 0.38.
                device = Some((block.strip_prefix("device:").unwrap_or_default().trim().to_owned(), Vec::new()));
            }
            blocks.push(block.to_owned());
            continue;
        }
        if trimmed == "}" {
            if blocks.pop().is_some_and(|b| is_device(&b))
                && let Some((name, options)) = device.take()
                && !name.is_empty()
            {
                config.settings.extend(options.into_iter().map(|(option, line)| Setting {
                    what: Set::Device(name.clone(), option),
                    file: path.to_path_buf(),
                    line,
                }));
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
        if let Some((device_name, options)) = device.as_mut() {
            if name == "name" {
                *device_name = value;
            } else {
                options.push((name.replace('-', "_"), i + 1));
            }
            continue;
        }
        if let Some(what) = conf_setting(&blocks, name, &value) {
            config.settings.push(Setting { what, file: path.to_path_buf(), line: i + 1 });
            continue;
        }
        match name {
            "source" => {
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
            "submap" => submap = if value == "reset" { String::new() } else { value.clone() },
            _ if blocks.is_empty() && is_conf_exec(name) => {
                config.execs.push(Exec { command: value, file: path.to_path_buf(), line: i + 1 });
            }
            _ => {
                if let Some(b) = conf_bind(name, &value, path, i + 1, &submap) {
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
/// monitor's rule (`monitor = DP-1, …`, or `output` in a `monitorv2` block) or an `input` option,
/// in a block or as `input:touchpad:tap-to-click`.
fn conf_setting(blocks: &[String], name: &str, value: &str) -> Option<Set> {
    let path: Vec<&str> = blocks.iter().map(String::as_str).chain(name.split(':')).map(str::trim).collect();
    match path.as_slice() {
        ["monitor"] => {
            let output = value.split(',').next().unwrap_or_default().trim();
            // A rule without an output is for the monitors no rule names.
            (!output.is_empty()).then(|| Set::Monitor(output.to_owned()))
        }
        ["monitorv2", "output"] => Some(Set::Monitor(value.to_owned())),
        ["input", rest @ ..] if !rest.is_empty() => Some(Set::Input(rest.join(".").replace('-', "_"))),
        _ => None,
    }
}

/// A `bind… = MODS, KEY, dispatcher, arg` line (`bindd` with a description before the
/// dispatcher), as a bind.
fn conf_bind(name: &str, value: &str, path: &Path, line: usize, submap: &str) -> Option<Bind> {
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
        submap: submap.to_owned(),
    })
}

/// The binds, unbinds and `exec…` lines in hyprlang `text` (a part of Lituus's file), as if it
/// were `file`; its `source`s and variables aren't followed, its `submap =` lines are. Unbinds'
/// keys are written as Lua writes them.
pub fn parse_conf(text: &str, file: &Path) -> Config {
    let mut config = Config::default();
    let mut submap = String::new();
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
            submap = if value == "reset" { String::new() } else { value.to_owned() };
        } else if is_conf_exec(name) {
            config.execs.push(Exec { command: value.to_owned(), file: file.to_path_buf(), line: i + 1 });
        } else if let Some(b) = conf_bind(name, value, file, i + 1, &submap) {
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
        assert_eq!((binds[5].submap.as_str(), dispatcher(&binds[5]).0), ("resize", "resizeactive"));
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
        };
        assert_eq!(
            b.to_lua().unwrap(),
            r#"hl.bind("SUPER + D", hl.dsp.exec_cmd("rofi -show \"drun\""), { locked = true, description = "Open the app launcher" })"#
        );
        std::fs::remove_dir_all(&d).unwrap();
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
}
