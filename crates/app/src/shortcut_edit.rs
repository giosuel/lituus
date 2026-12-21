//! The shortcut dialog's actions, each made into a Hyprland dispatcher and read back from one,
//! and the keys it records. What Lituus keeps in its file is lituus_hypr's (`parts::shortcuts`).

use lituus_hypr::{Action, Bind, Flags, LuaValue as Value};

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

/// An action as the dialog compares it: the same however it's written (a float that toggles
/// with or without saying so, a workspace's number as text, a table's fields in any order).
fn normal(action: &Action) -> Action {
    let Action::Dispatcher { name, args } = action else { return action.clone() };
    let value = |(k, v): &(Option<String>, Value)| {
        let v = match (k.as_deref(), v) {
            (Some("workspace"), Value::Text(t)) => workspace_value(t),
            _ => v.clone(),
        };
        (k.clone(), v)
    };
    let mut args: Vec<Value> = args
        .iter()
        .map(|a| match a {
            Value::Table(fields) => {
                let mut fields: Vec<_> = fields.iter().map(value).collect();
                fields.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Table(fields)
            }
            Value::Text(t) if name == "exec_cmd" => Value::Text(t.trim().to_owned()),
            other => other.clone(),
        })
        .collect();
    match name.as_str() {
        "window.float" if args.is_empty() => args = table(vec![("action", Value::Text("toggle".into()))]),
        "workspace.toggle_special" if args == [Value::Text(String::new())] => args.clear(),
        _ => {}
    }
    Action::Dispatcher { name: name.clone(), args }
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
        let dir_index =
            field("direction").map(|d| text_of(&d)).and_then(|d| DIRECTIONS.iter().position(|(_, h)| *h == d));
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
            // Only a direction the dialog has: another one (Lua's "d", say) keeps the action as it
            // is, rather than showing it, and saving it, as Left.
            "window.move" | "focus" if dir_index.is_some() => {
                form.direction = dir_index.unwrap_or(0);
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
        // Only an action the form gives back as it is: one with more than the dialog carries
        // (Lua's `window` for another window than the one in focus, `monitor`, `group_aware`,
        // whatever Hyprland adds next) is kept "As in your config", so that new keys or a
        // description don't drop the rest.
        if form.kind.is_some() && normal(&form.action()) != normal(&bind.action) {
            form.kind = None;
        }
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
    use lituus_hypr::{parse_conf, parse_lua};
    use std::path::Path;

    fn bind(lua: &str) -> Bind {
        parse_lua(lua, Path::new("hyprland.lua")).binds.remove(0)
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

    /// The dialog keeps an action it doesn't offer as it is: hyprlang's `movewindow, mon:+1` was
    /// read as a direction it isn't, shown as Left, and saving the dialog (with new keys, say)
    /// wrote `movewindow, l`. A Lua direction the dialog doesn't have isn't Left either.
    #[test]
    fn the_dialog_keeps_an_action_it_doesnt_offer() {
        let b = parse_conf("bind = SUPER SHIFT, M, movewindow, mon:+1\n", Path::new("hyprland.conf")).binds.remove(0);
        let form = Form::of(&b);
        assert_eq!(form.action(), b.action);
        assert_eq!(form.bind(&b).to_conf().as_deref(), Some("bind = SUPER SHIFT, M, movewindow, mon:+1"));
        let l = bind(r#"hl.bind("SUPER + J", hl.dsp.window.move({ direction = "d" }))"#);
        assert_eq!(Form::of(&l).action(), l.action);
    }
}
