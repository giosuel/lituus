//! Changing shortcuts: what Lituus keeps in the Shortcuts part of its file (the config's binds it
//! changes or turns off, and binds of its own), and the edit dialog's actions, each made into a
//! Hyprland dispatcher and read back from one.
//!
//! Lituus never edits the user's config. It overrides a bind with `hl.unbind` and, for a change,
//! a new `hl.bind` on the same keys; that only takes effect when Lituus's file loads after the
//! config's binds (the page says so when it doesn't).

use std::path::Path;

use lituus_hypr::{
    Action, Bind, Flags, LuaValue as Value, conf_keys, hyprlang_text, lua_string, normalized_keys, parse_conf,
    parse_lua,
};

/// The name of Lituus's part of its file.
pub const SECTION: &str = "Shortcuts";

/// One thing in Lituus's part.
#[derive(Clone, Debug, PartialEq)]
pub enum Mine {
    /// The config's binds on `keys` are unbound, and `bind` takes their place (none: they're
    /// turned off).
    Over { keys: String, bind: Option<Bind> },
    /// A bind of Lituus's own; turned off, it stays in the file as a comment.
    Added { bind: Bind, on: bool },
}

impl Mine {
    /// The keys, as Hyprland compares them.
    pub fn keys(&self) -> String {
        match self {
            Mine::Over { keys, .. } => normalized_keys(keys),
            Mine::Added { bind, .. } => normalized_keys(&bind.keys()),
        }
    }
}

/// How a turned-off bind of Lituus's own is kept: commented out, after this (Lua, hyprlang).
const OFF: &str = "-- Off: ";
const OFF_CONF: &str = "# Off: ";

/// Lituus's part, read back: an unbind with a bind on the same keys after it is a change; an
/// unbind alone turns the config's bind off; any other bind is Lituus's own.
pub fn parse(text: &str, file: &Path, lua: bool) -> Vec<Mine> {
    let read = |t: &str| if lua { parse_lua(t, file) } else { parse_conf(t, file) };
    let config = read(text);
    let mut binds: Vec<Option<Bind>> = config.binds.into_iter().map(Some).collect();
    let mut mine = Vec::new();
    for u in &config.unbinds {
        let keys = normalized_keys(&u.keys);
        let bind = binds
            .iter_mut()
            .find(|b| b.as_ref().is_some_and(|b| normalized_keys(&b.keys()) == keys))
            .and_then(Option::take);
        mine.push(Mine::Over { keys: u.keys.clone(), bind });
    }
    mine.extend(binds.into_iter().flatten().map(|bind| Mine::Added { bind, on: true }));
    for line in text.lines() {
        if let Some(off) = line.trim().strip_prefix(if lua { OFF } else { OFF_CONF }) {
            mine.extend(read(off).binds.into_iter().map(|bind| Mine::Added { bind, on: false }));
        }
    }
    mine
}

/// The text of Lituus's part for these in hyprlang (lituus.conf, before Hyprland 0.55).
fn conf_text(mine: &[Mine]) -> String {
    let mut out = String::from(
        "# Written by Lituus (Shortcuts). Change it in Lituus.\n\
         # Your config's shortcuts that Lituus changes or turns off, then its own. They take effect\n\
         # when this file is sourced after your shortcuts.\n",
    );
    for m in mine {
        if let Mine::Over { keys, bind } = m {
            out.push('\n');
            out.push_str(&format!("unbind = {}\n", conf_keys(keys)));
            if let Some(b) = bind
                && let Some(line) = b.to_conf()
            {
                // A hyprlang bind has no submap of its own: the lines around it say which, or it
                // would take its keys everywhere (a resize submap's Escape or arrows).
                if b.submap.is_empty() {
                    out.push_str(&format!("{line}\n"));
                } else {
                    out.push_str(&format!("submap = {}\n{line}\nsubmap = reset\n", hyprlang_text(&b.submap)));
                }
            }
        }
    }
    let own: Vec<String> = mine
        .iter()
        .filter_map(|m| match m {
            Mine::Added { bind, on } => bind.to_conf().map(|l| if *on { l } else { format!("{OFF_CONF}{l}") }),
            Mine::Over { .. } => None,
        })
        .collect();
    if !own.is_empty() {
        out.push('\n');
        for l in own {
            out.push_str(&l);
            out.push('\n');
        }
    }
    out
}

/// The text of Lituus's part for these: the overrides first, then Lituus's own; Lua, or
/// hyprlang before Hyprland 0.55.
pub fn text(mine: &[Mine], lua: bool) -> String {
    if !lua {
        return conf_text(mine);
    }
    let mut out = String::from(
        "-- Written by Lituus (Shortcuts). Change it in Lituus.\n\
         -- Your config's shortcuts that Lituus changes or turns off, then its own. They take effect\n\
         -- when this file loads after your shortcuts.\n",
    );
    for m in mine {
        if let Mine::Over { keys, bind } = m {
            out.push('\n');
            out.push_str(&format!("hl.unbind({})\n", lua_string(keys)));
            if let Some(lua) = bind.as_ref().and_then(Bind::to_lua) {
                out.push_str(&lua);
                out.push('\n');
            }
        }
    }
    let own: Vec<String> = mine
        .iter()
        .filter_map(|m| match m {
            Mine::Added { bind, on } => bind.to_lua().map(|lua| if *on { lua } else { format!("{OFF}{lua}") }),
            Mine::Over { .. } => None,
        })
        .collect();
    if !own.is_empty() {
        out.push('\n');
        for lua in own {
            out.push_str(&lua);
            out.push('\n');
        }
    }
    out
}

/// Lituus's part of lituus.conf as Lua, for when Hyprland moves to hyprland.lua (R2-4): read back
/// and written again. None when a line isn't one `text` writes, or a bind Lua can't take.
pub fn conf_to_lua(conf: &str, file: &Path) -> Option<String> {
    let mine = parse(conf, file, false);
    let lua_too = mine.iter().all(|m| match m {
        Mine::Over { bind: Some(bind), .. } | Mine::Added { bind, .. } => bind.to_lua().is_some(),
        Mine::Over { bind: None, .. } => true,
    });
    (lua_too && lituus_hypr::same_lines(conf, &conf_text(&mine))).then(|| text(&mine, true))
}

// ---- the dialog's actions ----------------------------------------------------------------------

/// What an action needs besides itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    None,
    Command,
    /// A workspace; moving a window to one also asks whether to follow it.
    Workspace,
    Direction,
    Special,
}

/// The actions the dialog offers, as (id, label, what it needs).
pub const KINDS: [(&str, &str, Field); 22] = [
    ("command", "Run a command", Field::Command),
    ("close", "Close window", Field::None),
    ("kill", "Force-quit the app", Field::None),
    ("float", "Float or tile window", Field::None),
    ("fullscreen", "Fullscreen", Field::None),
    ("maximise", "Maximise", Field::None),
    ("pin", "Pin to every workspace", Field::None),
    ("pseudo", "Pseudotile window", Field::None),
    ("center", "Centre window", Field::None),
    ("split", "Switch split direction", Field::None),
    ("move-ws", "Move window to workspace", Field::Workspace),
    ("move-dir", "Move window in a direction", Field::Direction),
    ("drag", "Move window by dragging", Field::None),
    ("resize", "Resize window by dragging", Field::None),
    ("go-ws", "Go to workspace", Field::Workspace),
    ("next-ws", "Next workspace", Field::None),
    ("prev-ws", "Previous workspace", Field::None),
    ("special", "Show a special workspace", Field::Special),
    ("focus-dir", "Focus in a direction", Field::Direction),
    ("group", "Group or ungroup windows", Field::None),
    ("exit", "Exit Hyprland", Field::None),
    ("reload", "Reload the config", Field::None),
];

/// The directions, as the dialog names them and Hyprland takes them.
pub const DIRECTIONS: [(&str, &str); 4] = [("Left", "left"), ("Right", "right"), ("Up", "up"), ("Down", "down")];

/// The edit dialog's form.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    /// An index into KINDS; `None` keeps the config's own action (`keep`), one the dialog
    /// doesn't offer.
    pub kind: Option<usize>,
    pub keep: Option<Action>,
    pub command: String,
    pub workspace: String,
    pub follow: bool,
    pub direction: usize,
    pub special: String,
    pub description: String,
    pub flags: Flags,
}

impl Default for Form {
    fn default() -> Self {
        Form {
            kind: Some(0),
            keep: None,
            command: String::new(),
            workspace: "1".into(),
            follow: true,
            direction: 0,
            special: "magic".into(),
            description: String::new(),
            flags: Flags::default(),
        }
    }
}

fn kind_index(id: &str) -> Option<usize> {
    KINDS.iter().position(|(k, _, _)| *k == id)
}

fn table(fields: Vec<(&str, Value)>) -> Vec<Value> {
    vec![Value::Table(fields.into_iter().map(|(k, v)| (Some(k.to_owned()), v)).collect())]
}

fn workspace_value(text: &str) -> Value {
    let text = text.trim();
    text.parse::<i64>().map_or_else(|_| Value::Text(text.to_owned()), Value::Int)
}

fn text_of(v: &Value) -> String {
    match v {
        Value::Text(t) => t.clone(),
        Value::Int(i) => i.to_string(),
        _ => String::new(),
    }
}

impl Form {
    /// The form for a bind: its action as one of the dialog's, or kept as it is.
    pub fn of(bind: &Bind) -> Form {
        let mut form = Form { description: bind.description.clone(), flags: bind.flags.clone(), ..Form::default() };
        let Action::Dispatcher { name, args } = &bind.action else {
            form.kind = None;
            form.keep = Some(bind.action.clone());
            return form;
        };
        let field = |f: &str| bind.action.field(f).cloned();
        let text = bind.action.text().unwrap_or_default().to_owned();
        let only_toggle = |f: &str| field(f).is_none_or(|v| v == Value::Text("toggle".into()));
        let id = match name.as_str() {
            "exec_cmd" if args.len() == 1 => {
                form.command = text;
                "command"
            }
            "window.close" => "close",
            "window.kill" => "kill",
            "window.float" if only_toggle("action") => "float",
            "window.fullscreen" if args.is_empty() => "fullscreen",
            "window.fullscreen"
                if field("mode") == Some(Value::Text("maximized".into())) && field("action").is_none() =>
            {
                "maximise"
            }
            "window.pin" => "pin",
            "window.pseudo" => "pseudo",
            "window.center" => "center",
            "layout" if text == "togglesplit" => "split",
            "window.drag" => "drag",
            "window.resize" if args.is_empty() => "resize",
            "window.move" if field("workspace").is_some() => {
                form.workspace = text_of(&field("workspace").unwrap_or(Value::Unknown));
                form.follow = field("follow") != Some(Value::Bool(false));
                "move-ws"
            }
            "window.move" | "focus" if field("direction").is_some() => {
                let d = text_of(&field("direction").unwrap_or(Value::Unknown));
                form.direction = DIRECTIONS.iter().position(|(_, h)| *h == d).unwrap_or(0);
                if name == "focus" { "focus-dir" } else { "move-dir" }
            }
            "focus" if field("workspace") == Some(Value::Text("e+1".into())) => "next-ws",
            "focus" if field("workspace") == Some(Value::Text("e-1".into())) => "prev-ws",
            "focus" if field("workspace").is_some() && field("on_current_monitor").is_none() => {
                form.workspace = text_of(&field("workspace").unwrap_or(Value::Unknown));
                "go-ws"
            }
            "workspace.toggle_special" if args.len() <= 1 => {
                form.special = text;
                "special"
            }
            "group.toggle" => "group",
            "exit" => "exit",
            "reload_config" => "reload",
            _ => "",
        };
        form.kind = kind_index(id);
        if form.kind.is_none() {
            form.keep = Some(bind.action.clone());
        }
        form
    }

    /// What the form's action needs.
    pub fn field(&self) -> Field {
        self.kind.map_or(Field::None, |k| KINDS[k].2)
    }

    /// Dragging with the mouse: Hyprland takes no other option with it.
    pub fn mouse(&self) -> bool {
        self.kind.is_some_and(|k| matches!(KINDS[k].0, "drag" | "resize"))
    }

    /// Why the form can't be saved, if it can't.
    pub fn problem(&self) -> Option<&'static str> {
        match self.field() {
            Field::Command if self.command.trim().is_empty() => Some("Type the command to run"),
            Field::Workspace if self.workspace.trim().is_empty() => Some("Type a workspace"),
            Field::Special if self.special.trim().is_empty() => Some("Type the special workspace's name"),
            _ => None,
        }
    }

    /// The action the form makes.
    pub fn action(&self) -> Action {
        let Some(k) = self.kind else { return self.keep.clone().unwrap_or(Action::Unread) };
        let dsp = |name: &str, args: Vec<Value>| Action::Dispatcher { name: name.to_owned(), args };
        let dir = Value::Text(DIRECTIONS[self.direction.min(3)].1.to_owned());
        match KINDS[k].0 {
            "command" => dsp("exec_cmd", vec![Value::Text(self.command.trim().to_owned())]),
            "close" => dsp("window.close", vec![]),
            "kill" => dsp("window.kill", vec![]),
            "float" => dsp("window.float", table(vec![("action", Value::Text("toggle".into()))])),
            "fullscreen" => dsp("window.fullscreen", vec![]),
            "maximise" => dsp("window.fullscreen", table(vec![("mode", Value::Text("maximized".into()))])),
            "pin" => dsp("window.pin", vec![]),
            "pseudo" => dsp("window.pseudo", vec![]),
            "center" => dsp("window.center", vec![]),
            "split" => dsp("layout", vec![Value::Text("togglesplit".into())]),
            "move-ws" => {
                let mut fields = vec![("workspace", workspace_value(&self.workspace))];
                if !self.follow {
                    fields.push(("follow", Value::Bool(false)));
                }
                dsp("window.move", table(fields))
            }
            "move-dir" => dsp("window.move", table(vec![("direction", dir)])),
            "drag" => dsp("window.drag", vec![]),
            "resize" => dsp("window.resize", vec![]),
            "go-ws" => dsp("focus", table(vec![("workspace", workspace_value(&self.workspace))])),
            "next-ws" => dsp("focus", table(vec![("workspace", Value::Text("e+1".into()))])),
            "prev-ws" => dsp("focus", table(vec![("workspace", Value::Text("e-1".into()))])),
            "special" => dsp("workspace.toggle_special", vec![Value::Text(self.special.trim().to_owned())]),
            "focus-dir" => dsp("focus", table(vec![("direction", dir)])),
            "group" => dsp("group.toggle", vec![]),
            "exit" => dsp("exit", vec![]),
            _ => dsp("reload_config", vec![]),
        }
    }

    /// The options as Hyprland takes them: a mouse drag has no others, and a bind that repeats
    /// can't run on release.
    pub fn flags(&self) -> Flags {
        let mut f = self.flags.clone();
        f.mouse = self.mouse();
        if f.mouse {
            f.repeating = false;
            f.release = false;
            f.locked = false;
            f.long_press = false;
        }
        if f.repeating {
            f.release = false;
            f.long_press = false;
        }
        f
    }

    /// The bind the form makes on `like`'s keys.
    pub fn bind(&self, like: &Bind) -> Bind {
        Bind {
            action: self.action(),
            flags: self.flags(),
            description: self.description.trim().to_owned(),
            ..like.clone()
        }
    }
}

// ---- recording keys ----------------------------------------------------------------------------

/// A modifier key, by the text Slint gives it, as Hyprland names it.
pub fn modifier(text: &str) -> Option<&'static str> {
    Some(match text.chars().next()? {
        '\u{10}' | '\u{15}' => "SHIFT",
        '\u{11}' | '\u{16}' => "CTRL",
        '\u{12}' => "ALT",
        '\u{13}' => "MOD5",
        '\u{17}' | '\u{18}' => "SUPER",
        _ => return None,
    })
}

/// The keysym Hyprland binds a key by, from the text Slint gives the key and the layout in use: a
/// character by the key that types it on that layout (see keymap.rs), letters in capitals, keys
/// without a character by their names ("Return", "left", "F5"). Without the layout, as `keysym`.
pub fn key_by_layout(text: &str, keymap: Option<&crate::keymap::Keymap>) -> Option<String> {
    let mut chars = text.chars();
    let c = chars.next()?;
    if chars.next().is_some() || c.is_control() || c == ' ' || ('\u{F700}'..='\u{F8FF}').contains(&c) {
        return keysym(text);
    }
    match keymap.and_then(|k| k.key_name(c)) {
        Some(name) if name.len() == 1 && name.chars().all(|n| n.is_ascii_alphabetic()) => {
            Some(name.to_ascii_uppercase())
        }
        Some(name) => Some(name),
        None => keysym(text),
    }
}

/// The keysym Hyprland binds a key by, from the text Slint gives the key: letters in capitals,
/// keys without a character by their names ("Return", "left", "F5"). Hyprland matches the key's
/// symbol without Shift, so a shifted symbol is named by its key, as on a US layout (Shift+1 is
/// "1"). None for a key Lituus can't name.
pub fn keysym(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let named = match c {
        '\n' | '\r' => "Return",
        '\t' => "Tab",
        '\u{8}' => "BackSpace",
        '\u{7f}' | '\u{F728}' => "Delete",
        ' ' => "space",
        '\u{F700}' => "up",
        '\u{F701}' => "down",
        '\u{F702}' => "left",
        '\u{F703}' => "right",
        '\u{F727}' => "Insert",
        '\u{F729}' => "Home",
        '\u{F72B}' => "End",
        '\u{F72C}' => "Prior",
        '\u{F72D}' => "Next",
        '\u{F72E}' | '\u{F738}' => "Print",
        '\u{F730}' => "Pause",
        '\u{F735}' => "Menu",
        '\u{F704}'..='\u{F71B}' => return Some(format!("F{}", c as u32 - 0xF704 + 1)),
        'a'..='z' | 'A'..='Z' => return Some(c.to_ascii_uppercase().to_string()),
        '0'..='9' => return Some(c.to_string()),
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.to_owned());
    }
    const SYMBOLS: [(char, &str); 32] = [
        ('!', "1"),
        ('@', "2"),
        ('#', "3"),
        ('$', "4"),
        ('%', "5"),
        ('^', "6"),
        ('&', "7"),
        ('*', "8"),
        ('(', "9"),
        (')', "0"),
        ('-', "minus"),
        ('_', "minus"),
        ('=', "equal"),
        ('+', "equal"),
        ('[', "bracketleft"),
        ('{', "bracketleft"),
        (']', "bracketright"),
        ('}', "bracketright"),
        ('\\', "backslash"),
        ('|', "backslash"),
        (';', "semicolon"),
        (':', "semicolon"),
        ('\'', "apostrophe"),
        ('"', "apostrophe"),
        (',', "comma"),
        ('<', "comma"),
        ('.', "period"),
        ('>', "period"),
        ('/', "slash"),
        ('?', "slash"),
        ('`', "grave"),
        ('~', "grave"),
    ];
    SYMBOLS.iter().find(|(s, _)| *s == c).map(|(_, name)| (*name).to_owned())
}

/// The modifiers Slint says are held ("C", "A", "S", "M" for Control, Alt, Shift and Meta), in
/// the order Hyprland's configs usually write them.
pub fn held(flags: &str) -> Vec<String> {
    [('M', "SUPER"), ('C', "CTRL"), ('A', "ALT"), ('S', "SHIFT")]
        .iter()
        .filter(|(f, _)| flags.contains(*f))
        .map(|(_, m)| (*m).to_owned())
        .collect()
}

/// The modifiers of a recorded shortcut: those Slint says are held (`flags`), and AltGr (MOD5),
/// which Slint's flags don't have, when its key was pressed (`pressed`: the modifier keys pressed
/// while listening). AltGr comes with Slint's Alt flag on some systems; then Alt counts only if
/// its own key was pressed too.
pub fn recorded(flags: &str, pressed: &[String]) -> Vec<String> {
    let altgr = pressed.iter().any(|p| p == "MOD5");
    let mut mods = held(flags);
    if altgr && !pressed.iter().any(|p| p == "ALT") {
        mods.retain(|m| m != "ALT");
    }
    if altgr {
        mods.push("MOD5".to_owned());
    }
    mods
}

/// The submap Lituus makes while it listens for keys (`PAUSE`): Hyprland keeps its Esc bind,
/// which isn't a shortcut of the user's.
pub const LISTENING: &str = "lituus-listening";

/// Lua that pauses Hyprland's own shortcuts while Lituus listens for keys: a submap whose one bind,
/// Esc, leaves it. The keys pressed reach Lituus and run nothing; Esc reaches Lituus too (the bind
/// doesn't consume it), and brings Hyprland's shortcuts back even if Lituus went away meanwhile.
/// `RESUME` leaves the submap.
pub const PAUSE: &str = "hl.define_submap(\"lituus-listening\", function() \
                         hl.bind(\"Escape\", hl.dsp.submap(\"reset\"), { non_consuming = true }) end) \
                         hl.dispatch(hl.dsp.submap(\"lituus-listening\"))";
pub const RESUME: &str = "hl.dispatch(hl.dsp.submap(\"reset\"))";
/// The same for hyprlang, as one batch of hyprctl requests.
pub const PAUSE_CONF: &str = "[[BATCH]]keyword submap lituus-listening;keyword bindn ,Escape,submap,reset;\
                              keyword submap reset;dispatch submap lituus-listening";
pub const RESUME_CONF: &str = "dispatch submap reset";

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn bind(lua: &str) -> Bind {
        parse_lua(lua, Path::new("hyprland.lua")).binds.remove(0)
    }

    #[test]
    fn the_part_reads_back_as_written() {
        let close = bind(r#"hl.bind("SUPER + Q", hl.dsp.window.close())"#);
        let firefox = bind(r#"hl.bind("SUPER + B", hl.dsp.exec_cmd("firefox"), { description = "Browser" })"#);
        let mine = vec![
            Mine::Over {
                keys: "SUPER + D".into(),
                bind: Some(bind(r#"hl.bind("SUPER + D", hl.dsp.exec_cmd("fuzzel"))"#)),
            },
            Mine::Over { keys: "SUPER + J".into(), bind: None },
            Mine::Added { bind: firefox.clone(), on: true },
            Mine::Added { bind: close.clone(), on: false },
        ];
        let written = text(&mine, true);
        assert!(written.contains("hl.unbind(\"SUPER + J\")\n"), "{written}");
        assert!(written.contains("-- Off: hl.bind(\"SUPER + Q\", hl.dsp.window.close())"), "{written}");
        let file = PathBuf::from("lituus.lua");
        let again = parse(&written, &file, true);
        // The same in hyprlang.
        let conf = text(&mine, false);
        assert!(conf.contains("unbind = SUPER, J\n") && conf.contains("# Off: bind = SUPER, Q, killactive,"), "{conf}");
        let from_conf = parse(&conf, &PathBuf::from("lituus.conf"), false);
        let strip = |m: &[Mine]| -> Vec<(String, Option<Action>, bool)> {
            m.iter()
                .map(|m| match m {
                    Mine::Over { keys, bind } => (keys.clone(), bind.as_ref().map(|b| b.action.clone()), true),
                    Mine::Added { bind, on } => (bind.keys(), Some(bind.action.clone()), *on),
                })
                .collect()
        };
        assert_eq!(strip(&again), strip(&mine));
        assert_eq!(strip(&from_conf), strip(&mine));
        assert_eq!(again[0].keys(), "super+d");
    }

    /// hyprlang's binds have no submap of their own: a changed bind of a submap is written between
    /// `submap = …` and `submap = reset`, so it stays in its submap instead of taking its keys
    /// everywhere (Escape, the arrows), and reads back in it.
    #[test]
    fn a_changed_bind_of_a_submap_stays_in_it_in_hyprlang() {
        let mut right = bind(r#"hl.bind("right", hl.dsp.exec_cmd("kitty"))"#);
        right.submap = "resize".into();
        let mine = vec![Mine::Over { keys: "right".into(), bind: Some(right) }];
        let conf = text(&mine, false);
        assert!(
            conf.contains("unbind = , right\nsubmap = resize\nbind = , right, exec, kitty\nsubmap = reset\n"),
            "{conf}"
        );
        let back = parse(&conf, &PathBuf::from("lituus.conf"), false);
        match &back[..] {
            [Mine::Over { bind: Some(b), .. }] => assert_eq!(b.submap, "resize"),
            other => panic!("{other:?}"),
        }
        // Lua says it in the bind's options.
        let lua = text(&mine, true);
        assert!(lua.contains(r#"hl.bind("right", hl.dsp.exec_cmd("kitty"), { submap = "resize" })"#), "{lua}");
    }

    /// Each of the dialog's actions, made and read back, is the same action.
    #[test]
    fn the_actions_read_back() {
        let like = bind(r#"hl.bind("SUPER + X", hl.dsp.exit())"#);
        for (k, (id, _, _)) in KINDS.iter().enumerate() {
            let form = Form {
                kind: Some(k),
                command: "kitty".into(),
                workspace: "3".into(),
                follow: false,
                direction: 2,
                ..Form::default()
            };
            let made = form.bind(&like);
            let again = Form::of(&made);
            assert_eq!(again.kind, Some(k), "{id}: {:?}", made.action);
            assert_eq!(again.action(), made.action, "{id}");
        }
        // An action the dialog doesn't offer is kept.
        let swallow = bind(r#"hl.bind("SUPER + W", hl.dsp.window.toggle_swallow())"#);
        let form = Form::of(&swallow);
        assert_eq!((form.kind, form.action()), (None, swallow.action.clone()));
    }

    #[test]
    fn keys_as_hyprland_names_them() {
        let key = |k: slint::platform::Key| keysym(&slint::SharedString::from(k));
        assert_eq!(keysym("q").as_deref(), Some("Q"));
        assert_eq!(keysym("!").as_deref(), Some("1"));
        assert_eq!(keysym("/").as_deref(), Some("slash"));
        assert_eq!(key(slint::platform::Key::Return).as_deref(), Some("Return"));
        assert_eq!(key(slint::platform::Key::LeftArrow).as_deref(), Some("left"));
        assert_eq!(key(slint::platform::Key::F5).as_deref(), Some("F5"));
        assert_eq!(key(slint::platform::Key::PageDown).as_deref(), Some("Next"));
        assert_eq!(keysym("ä"), None);
        assert_eq!(modifier(&slint::SharedString::from(slint::platform::Key::Meta)), Some("SUPER"));
        assert_eq!(modifier("q"), None);
        assert_eq!(held("SMC"), ["SUPER", "CTRL", "SHIFT"]);
        // AltGr (it comes with Alt's flag on some systems) is MOD5, and Alt only with its own key.
        let mods = |p: &[&str]| p.iter().map(|m| (*m).to_owned()).collect::<Vec<_>>();
        assert_eq!(recorded("MA", &mods(&["SUPER", "MOD5"])), ["SUPER", "MOD5"]);
        assert_eq!(recorded("M", &mods(&["SUPER", "MOD5"])), ["SUPER", "MOD5"]);
        assert_eq!(recorded("MA", &mods(&["SUPER", "ALT", "MOD5"])), ["SUPER", "ALT", "MOD5"]);
        assert_eq!(recorded("MA", &mods(&["SUPER", "ALT"])), ["SUPER", "ALT"]);
    }

    #[test]
    fn options_hyprland_takes_together() {
        let form = Form {
            kind: kind_index("drag"),
            flags: Flags { repeating: true, locked: true, ..Flags::default() },
            ..Form::default()
        };
        assert_eq!(form.flags(), Flags { mouse: true, ..Flags::default() });
        let form = Form { flags: Flags { repeating: true, release: true, ..Flags::default() }, ..Form::default() };
        assert_eq!(form.flags(), Flags { repeating: true, ..Flags::default() });
        assert_eq!(Form::default().problem(), Some("Type the command to run"));
    }
}
