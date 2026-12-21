//! The Shortcuts part of Lituus's file: the config's binds Lituus changes or turns off, and binds
//! of its own, each made into a Hyprland bind and read back from one.
//!
//! Lituus never edits the user's config. It overrides a bind with `hl.unbind` and, for a change,
//! a new `hl.bind` on the same keys; that only takes effect when Lituus's file loads after the
//! config's binds (the page says so when it doesn't).

use std::path::Path;

use crate::binds::{Bind, conf_keys, lua_string, lua_text, normalized_keys, parse_conf, parse_lua};
use crate::config::same_lines;
use crate::rules::hyprlang_text;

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
    parse_marked(text, file, lua).0
}

/// `parse`, and whether a bind had the submap option of Lituus 0.6.0 (`unstale`).
fn parse_marked(text: &str, file: &Path, lua: bool) -> (Vec<Mine>, bool) {
    let mut marked = false;
    let mut read = |t: &str| {
        let mut config = if lua { parse_lua(t, file) } else { parse_conf(t, file) };
        for b in &mut config.binds {
            marked |= unstale(b);
        }
        config
    };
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
    (mine, marked)
}

/// Lituus 0.6.0 and before put a submap's bind in its submap with an option `hl.bind` doesn't
/// have: `hl.bind("right", …, { submap = "resize" })`. Hyprland ignores it, so the bind was a
/// global one and took its keys (a resize submap's arrows, Escape) from every app. Only Lituus
/// wrote it, in its own part, so there it's read as it was meant: the bind is put in its submap,
/// and `text` writes it inside the submap's function. Whether the bind had it.
fn unstale(bind: &mut Bind) -> bool {
    let Some(i) = bind.flags.options.iter().position(|(k, _)| k == "submap") else { return false };
    let (_, name) = bind.flags.options.remove(i);
    if let Some(name) = lua_text(&name) {
        bind.submap = name;
    }
    true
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
                match (b.submap.as_str(), b.submap_reset.as_str()) {
                    ("", _) => out.push_str(&format!("{line}\n")),
                    (submap, "") => {
                        out.push_str(&format!("submap = {}\n{line}\nsubmap = reset\n", hyprlang_text(submap)))
                    }
                    (submap, reset) => out.push_str(&format!(
                        "submap = {}, {}\n{line}\nsubmap = reset\n",
                        hyprlang_text(submap),
                        hyprlang_text(reset)
                    )),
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

/// Lituus's part of lituus.lua has a bind as Lituus 0.6.0 and before wrote a submap's, with an
/// option `hl.bind` doesn't have (`unstale`): it's to be written again.
pub fn stale(text: &str, file: &Path) -> bool {
    parse_marked(text, file, true).1
}

/// Lituus's part of lituus.conf as Lua, for when Hyprland moves to hyprland.lua (R2-4): read back
/// and written again, bind by bind. A bind Lua has no form for (a hyprlang dispatcher Hyprland's
/// Lua doesn't have, or an argument its Lua form can't take) is left out, and so is the unbind
/// it came with, so the config's own bind on its keys stays as it is: written in Lua anyway, it
/// would be an error that stops the rest of lituus.lua from loading. The part, and the binds left
/// out, as `SUPER + U: resizeactive 10% 0`. None when a line isn't one `text` writes.
pub fn conf_to_lua(conf: &str, file: &Path) -> Option<(String, Vec<String>)> {
    let mine = parse(conf, file, false);
    if !same_lines(conf, &conf_text(&mine)) {
        return None;
    }
    let mut left = Vec::new();
    let mine: Vec<Mine> = mine
        .into_iter()
        .filter(|m| match m {
            Mine::Over { bind: Some(bind), .. } | Mine::Added { bind, .. } if bind.to_lua().is_none() => {
                let (dispatcher, arg) = bind.action.to_conf().unwrap_or_default();
                left.push(format!("{}: {dispatcher} {arg}", bind.keys()).trim_end().to_owned());
                false
            }
            _ => true,
        })
        .collect();
    Some((text(&mine, true), left))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binds::Action;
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
        // Lua makes it inside the submap's function: `hl.bind` has no option for the submap, and
        // ignores one (the bind would take the Right key everywhere). It reads back in it.
        let lua = text(&mine, true);
        assert!(
            lua.contains(
                "hl.unbind(\"right\")\nhl.define_submap(\"resize\", function() hl.bind(\"right\", hl.dsp.exec_cmd(\"kitty\")) end)\n"
            ),
            "{lua}"
        );
        let stale = |text: &str| stale(text, Path::new("lituus.lua"));
        assert!(!stale(&lua));
        match &parse(&lua, &PathBuf::from("lituus.lua"), true)[..] {
            [Mine::Over { bind: Some(b), .. }] => assert_eq!(b.submap, "resize"),
            other => panic!("{other:?}"),
        }
        // As Lituus 0.6.0 and before wrote it: read as it was meant, and written again (also one
        // that's turned off).
        let old = "-- Written by Lituus (Shortcuts). Change it in Lituus.\n\nhl.unbind(\"right\")\n\
                   hl.bind(\"right\", hl.dsp.exec_cmd(\"kitty\"), { submap = \"resize\" })\n";
        assert!(stale(old));
        assert!(stale("-- Off: hl.bind(\"up\", hl.dsp.exec_cmd(\"kitty\"), { locked = true, submap = \"resize\" })\n"));
        assert!(!stale("hl.bind(\"SUPER + T\", hl.dsp.exec_cmd(\"echo 'submap = \\\"x\\\"'\"))\n"));
        assert_eq!(text(&parse(old, &PathBuf::from("lituus.lua"), true), true), lua);
        // A one-shot submap's bind keeps where it goes back to, in hyprlang too.
        let mut once = bind(r#"hl.bind("F", hl.dsp.exec_cmd("firefox"))"#);
        (once.submap, once.submap_reset) = ("open".into(), "reset".into());
        let mine = vec![Mine::Over { keys: "F".into(), bind: Some(once) }];
        let conf = text(&mine, false);
        assert!(conf.contains("submap = open, reset\nbind = , F, exec, firefox\nsubmap = reset\n"), "{conf}");
        match &parse(&conf, &PathBuf::from("lituus.conf"), false)[..] {
            [Mine::Over { bind: Some(b), .. }] => assert_eq!((&*b.submap, &*b.submap_reset), ("open", "reset")),
            other => panic!("{other:?}"),
        }
    }

    /// A lituus.conf whose changed bind runs a hyprlang dispatcher Lua has no form for
    /// (`cyclenext, visible`) comes over to Lua without it: `hl.dsp.cyclenext("visible")` is an
    /// error there, and the rest of lituus.lua wouldn't load. Its page names it
    /// (`parts::carry_over`); the other binds come over.
    #[test]
    fn a_part_with_a_hyprlang_only_dispatcher_isnt_carried_over_to_lua() {
        let file = PathBuf::from("lituus.conf");
        let conf = "# Written by Lituus (Shortcuts). Change it in Lituus.\n\nunbind = ALT, Tab\nbind = ALT, Tab, cyclenext, visible\n";
        // Read and written back as it is in hyprlang.
        assert!(same_lines(conf, &text(&parse(conf, &file, false), false)));
        let (lua, left) = conf_to_lua(conf, &file).unwrap();
        assert_eq!(left, ["ALT + Tab: cyclenext visible"]);
        // Neither it nor its unbind: ALT + Tab stays as the config has it.
        assert!(!lua.contains("Tab"), "{lua}");
        assert!(parse(&lua, Path::new("lituus.lua"), true).is_empty(), "{lua}");
        // The others come over.
        let both = format!("{conf}\nunbind = SUPER, Q\nbind = SUPER, Q, closewindow, class:mpv\n");
        let (lua, left) = conf_to_lua(&both, &file).unwrap();
        assert_eq!(left.len(), 1);
        assert!(
            lua.contains(
                "hl.unbind(\"SUPER + Q\")\nhl.bind(\"SUPER + Q\", hl.dsp.window.close({ window = \"class:mpv\" }))\n"
            ),
            "{lua}"
        );
        let fine = "# Written by Lituus (Shortcuts). Change it in Lituus.\n\nunbind = ALT, Tab\nbind = SUPER, Tab, exec, rofi -show window\n";
        assert_eq!(conf_to_lua(fine, &file).map(|(_, left)| left), Some(Vec::new()));
    }
}
