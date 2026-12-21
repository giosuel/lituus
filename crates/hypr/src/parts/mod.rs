//! Lituus's own Hyprland file, part by part: what each page writes there, in Lua and in hyprlang,
//! and each part of a lituus.conf written for hyprlang as Lua, for when Hyprland moves to
//! hyprland.lua (`carry_over`). Shortcuts, Power, the cursor (Appearance) and Accessibility are
//! here; Displays' part is `rules::file`, Input's `InputSettings::file` and Start at login's
//! `ConfigFile::set_start_at_login`. They're all in this crate, with the parsers, so that the
//! check with a real Hyprland (tests/verify.rs) runs on what they write.

pub mod access;
pub mod cursor;
pub mod power;
pub mod shortcuts;

use std::path::{Path, PathBuf};

use crate::autostart::{START_SECTION, start_conf_to_lua};
use crate::binds::lua_string;
use crate::config::{ConfigFile, same_lines, section, sections_of};
use crate::input::InputSettings;
use crate::rules::hyprlang_text;

/// The names of Displays' and Input's parts.
pub const DISPLAYS: &str = "Displays";
pub const INPUT: &str = "Input";

/// How a bind calling `lituus` with `args` reads in Lituus's file.
fn exec_text(lua: bool, lituus: &str, args: &str) -> String {
    let command = format!("{lituus} {args}");
    if lua { format!("exec_cmd({})", lua_string(&command)) } else { format!("exec, {}", hyprlang_text(&command)) }
}

/// Whether a part as written (`text`, in Lua or not) has a bind calling a Lituus with `args`, and
/// not this one (`lituus`): the AppImage was moved, the tarball unpacked elsewhere, or it was put
/// on PATH since (T-195). Its page writes it again.
pub fn calls_another(text: &str, lua: bool, lituus: &str, args: &str) -> bool {
    text.contains(&format!(" {args}")) && !text.contains(&exec_text(lua, lituus, args))
}

/// The Lituus a bind in a part of lituus.conf calls with `args`, as `exec_text` wrote it then:
/// `lituus`, or a path (an AppImage since moved). None when no bind there calls one.
pub(crate) fn called_in_conf(text: &str, args: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (_, command) = line.split_once(", exec, ")?;
        Some(command.trim_end().strip_suffix(args)?.strip_suffix(' ')?.replace("##", "#"))
    })
}

/// One page's part of lituus.conf (`page`; `conf` is lituus.conf) as Lua, by that page's writers,
/// its binds calling `lituus`, and the lines Lua has no form for, left out (Shortcuts'); None when
/// Lituus can't tell all it does.
pub fn conf_to_lua(page: &str, text: &str, conf: &Path, lituus: &str) -> Option<(String, Vec<String>)> {
    if page == shortcuts::SECTION {
        return shortcuts::conf_to_lua(text, conf);
    }
    let lua = match page {
        DISPLAYS => crate::rules::conf_to_lua(text),
        INPUT => {
            let settings = InputSettings::parse(text, false);
            same_lines(text, &settings.file(false)).then(|| settings.file(true))
        }
        power::SECTION => power::conf_to_lua(text, lituus),
        cursor::SECTION => cursor::conf_to_lua(text),
        access::SECTION => access::conf_to_lua(text, lituus),
        START_SECTION => start_conf_to_lua(text, lituus),
        _ => None,
    };
    lua.map(|lua| (lua, Vec::new()))
}

/// What carrying lituus.conf over to lituus.lua did: the parts written to lituus.lua, the parts
/// left in lituus.conf (Lituus can't tell all they do), and where lituus.conf went.
#[derive(Debug, Default, PartialEq)]
pub struct Carried {
    pub done: Vec<String>,
    /// Parts that came over without some of their lines, which Lua has no form for: the page,
    /// and what was left out (a shortcut's keys and dispatcher). Also in `done`.
    pub without: Vec<(String, Vec<String>)>,
    pub kept: Vec<String>,
    pub backup: Option<PathBuf>,
    pub error: Option<String>,
}

/// Hyprland moved from hyprland.conf to hyprland.lua (0.55 and later, R2-4): what Lituus had in
/// lituus.conf in the config folder `dir` (monitors, input, shortcuts, the lid, the cursor, the
/// zoom keys) would be left unread. Each page's part comes over to lituus.lua once, written by the
/// same page's writer for Lua, its binds starting Lituus calling `lituus`, unless lituus.lua has
/// that part already (written since). Once every part of it is over, lituus.conf is kept as
/// lituus.conf.bak and goes; a part Lituus can't carry over (it has lines Lituus doesn't write)
/// stays in lituus.conf, and its page says so each time, rather than it being dropped. None:
/// there's no lituus.conf.
pub fn carry_over(dir: &Path, lituus: &str) -> Option<Carried> {
    let conf = ConfigFile::new(dir, false).path();
    let text = match std::fs::read_to_string(&conf) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            return Some(Carried { error: Some(format!("Couldn't read lituus.conf: {e}.")), ..Carried::default() });
        }
    };
    let lua = ConfigFile::new(dir, true);
    let mut carried = Carried::default();
    let had = match lituus_fs::read_or_empty(&lua.path()) {
        Ok(had) => had,
        Err(e) => {
            carried.error = Some(format!("Couldn't read lituus.lua: {e}."));
            return Some(carried);
        }
    };
    let mut own_lines = false;
    for (page, part) in sections_of(&text) {
        let Some(page) = page else {
            // Lines before the first part: Set up…'s comment, or the user's own.
            own_lines |= !same_lines(&part, "");
            continue;
        };
        if section(&had, &page).is_some() {
            continue;
        }
        match conf_to_lua(&page, &part, &conf, lituus) {
            Some((lua_part, left)) => {
                if let Err(e) = lua.write_section(&page, &lua_part) {
                    carried.error = Some(format!("Couldn't write lituus.lua: {e}."));
                    return Some(carried);
                }
                if !left.is_empty() {
                    carried.without.push((page.clone(), left));
                }
                carried.done.push(page);
            }
            None => carried.kept.push(page),
        }
    }
    if carried.kept.is_empty() && !own_lines {
        match lituus_fs::back_up(&conf).and_then(|backup| std::fs::remove_file(&conf).map(|()| backup)) {
            Ok(backup) => carried.backup = Some(backup),
            Err(e) => carried.error = Some(format!("Couldn't keep lituus.conf as a copy: {e}.")),
        }
    }
    Some(carried)
}

/// Whether lituus.conf, next to a hyprland.lua, still has the page's part and lituus.lua doesn't:
/// one Lituus couldn't carry over, which only the user resolves, by setting the page again. A
/// write a page makes by itself leaves it alone, or lituus.conf would go to .bak with it.
pub fn left_in_conf(dir: &Path, page: &str) -> bool {
    ConfigFile::new(dir, false).read_section(page).is_some() && ConfigFile::new(dir, true).read_section(page).is_none()
}

/// The line (from 1) of Lituus's file `file` an error Hyprland reports is on
/// (`Hyprland::config_errors`): `…/lituus.lua:12: …` from Lua, also after
/// `require("lituus"): `, and `… lituus.conf at line 12: …` from hyprlang. None: it's in
/// another file.
pub fn line_of(error: &str, file: &Path) -> Option<usize> {
    located(error, file).map(|(line, _)| line)
}

/// The line of `file` an error is on (`line_of`), and what Hyprland says about it after the
/// file's path and the line.
fn located<'a>(error: &'a str, file: &Path) -> Option<(usize, &'a str)> {
    let name = file.file_name()?.to_str()?;
    error.match_indices(name).find_map(|(at, _)| {
        // The file's own name, not one ending in it (`my-lituus.lua`).
        if !error[..at].chars().next_back().is_none_or(|c| matches!(c, '/' | ' ' | '"' | '.')) {
            return None;
        }
        let rest = &error[at + name.len()..];
        let line = rest.strip_prefix(':').or_else(|| rest.strip_prefix(" at line "))?;
        let end = line.find(|c: char| !c.is_ascii_digit()).unwrap_or(line.len());
        let said = line[end..].trim_start_matches(':').trim();
        Some((line[..end].parse().ok()?, said))
    })
}

/// The errors Hyprland reports in Lituus's file `file` (its text `text`), each with the page
/// whose part its line is in ("Shortcuts"; an error before the first part has none), and as a
/// page says it: "line 12: expected a dispatcher", without the file's path.
pub fn errors_by_page(errors: &[String], file: &Path, text: &str) -> Vec<(Option<String>, String)> {
    errors
        .iter()
        .filter_map(|e| {
            let (line, said) = located(e, file)?;
            Some((crate::config::page_at(text, line), format!("line {line}: {said}")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lituus.conf as Lituus writes it for hyprlang, with a part from each page and Set up…'s
    /// first line.
    const CONF: &str = include_str!("../../tests/fixtures/lituus.conf");

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lituus-parts-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Hyprland's errors, as 0.57.2 and hyprlang word them, by the part their line is in.
    #[test]
    fn errors_in_lituus_file_by_page() {
        let file = Path::new("/home/me/.config/hypr/lituus.lua");
        assert_eq!(line_of("/home/me/.config/hypr/lituus.lua:12: hl.bind: expected a dispatcher", file), Some(12));
        assert_eq!(line_of("require(\"lituus\"): /hy/p/lituus.lua:1: attempt to call a nil value", file), Some(1));
        assert_eq!(line_of("...nfig/hypr/lituus.lua:3: x", file), Some(3));
        assert_eq!(line_of("/home/me/.config/hypr/hyprland.lua:5: <eof> expected near 'require'", file), None);
        assert_eq!(line_of("/home/me/my-lituus.lua:5: x", file), None);
        assert_eq!(line_of("lituus.lua: no line", file), None);
        let conf = Path::new("/c/lituus.conf");
        assert_eq!(line_of("Config error in file /c/lituus.conf at line 7: invalid dispatcher", conf), Some(7));
        let text = "-- Lituus's file: its pages add their settings here.\n\n\
                    -- Written by Lituus (Shortcuts). Change it in Lituus.\n\
                    hl.bind(\"SUPER + Q\", hl.dsp.nothing())\n\
                    -- Written by Lituus (Power). Change it in Lituus: the lid and the power button.\n\
                    hl.bind(\"XF86PowerOff\", nope)\n";
        let errors = [
            "/c/lituus.lua:4: attempt to call a nil value (field 'nothing')".to_owned(),
            "/c/lituus.lua:6: hl.bind: expected a dispatcher".to_owned(),
            "/c/lituus.lua:1: first line".to_owned(),
            "/c/hyprland.lua:2: the user's own".to_owned(),
        ];
        let found = errors_by_page(&errors, Path::new("/c/lituus.lua"), text);
        let pages: Vec<Option<&str>> = found.iter().map(|(p, _)| p.as_deref()).collect();
        assert_eq!(pages, [Some("Shortcuts"), Some("Power"), None]);
        assert_eq!(found[1].1, "line 6: hl.bind: expected a dispatcher");
        let conf = errors_by_page(
            &["Config error in file /c/lituus.conf at line 7: invalid dispatcher".to_owned()],
            Path::new("/c/lituus.conf"),
            "",
        );
        assert_eq!(conf[0].1, "line 7: invalid dispatcher");
    }

    /// Start at login's part comes over to lituus.lua too, starting this Lituus.
    #[test]
    fn start_at_login_comes_over_to_lua() {
        let d = dir("carry-login");
        let conf = ConfigFile::new(&d, false);
        conf.set_start_at_login("/old/Lituus.AppImage", true).unwrap();
        let carried = carry_over(&d, "lituus").unwrap();
        assert_eq!((carried.done.as_slice(), carried.kept.len()), (["General".to_owned()].as_slice(), 0));
        let lua = ConfigFile::new(&d, true);
        assert_eq!(lua.start_command().as_deref(), Some("lituus --background"));
        assert!(!d.join("lituus.conf").exists());
    }

    /// Moving to hyprland.lua (R2-4): every part of lituus.conf comes over to lituus.lua, written
    /// by its page's Lua writer, and Hyprland gets from it what it got from lituus.conf: the same
    /// monitors, input options, devices and binds. lituus.conf is kept as lituus.conf.bak.
    #[test]
    fn lituus_conf_comes_over_to_lua() {
        let d = dir("carry");
        std::fs::write(d.join("lituus.conf"), CONF).unwrap();
        std::fs::write(d.join("hyprland.conf"), "source = ./lituus.conf\n").unwrap();
        let before = made(&d, false);
        let carried = carry_over(&d, "lituus").unwrap();
        assert_eq!(carried.error, None);
        assert_eq!(carried.done, ["Displays", "Input", "Shortcuts", "Power", "Appearance", "Accessibility"]);
        assert!(carried.kept.is_empty());
        assert_eq!(carried.backup, Some(d.join("lituus.conf.bak")));
        assert_eq!(std::fs::read_to_string(d.join("lituus.conf.bak")).unwrap(), CONF);
        assert!(!d.join("lituus.conf").exists());
        let lua = std::fs::read_to_string(d.join("lituus.lua")).unwrap();
        for line in [
            "hl.monitor({ output = \"desc:Dell Inc. DELL U2720Q 5KC0R83\", mode = \"3840x2160@60\", position = \"0x0\", scale = \"1.5\", transform = 0, bitdepth = 8, cm = \"srgb\", disabled = false })",
            "hl.monitor({ output = \"eDP-1\", mode = \"2880x1800@120\", position = \"2560x0\", scale = \"2\", transform = 1, bitdepth = 8, cm = \"hdr\", vrr = 1, disabled = false, reserved_area = { top = 30, right = 0, bottom = 0, left = 0 } })",
            "hl.monitor({ output = \"HDMI-A-1\", disabled = true })",
            "hl.workspace_rule({ workspace = \"2\", monitor = \"eDP-1\" })",
            "-- Profile: Desk",
            "        kb_variant = \",intl\",",
            "            tap_to_click = true,",
            "    name = \"logitech-mx-master-3s\",",
            "hl.unbind(\"SUPER + Q\")",
            "hl.unbind(\"SUPER + J\")",
            "-- Off: hl.bind(\"SUPER + B\", hl.dsp.exec_cmd(\"firefox\"))",
            "hl.bind(\"switch:on:Lid Switch\", hl.dsp.exec_cmd(\"lituus --lid\"), { locked = true })",
            "hl.env(\"XCURSOR_SIZE\", \"24\")",
            "hl.env(\"QT_FONT_DPI\", \"120\")",
            "hl.config({ cursor = { zoom_factor = 1.5 } })",
            "hl.bind(\"SUPER + ALT + S\", hl.dsp.exec_cmd(\"lituus --screen-reader\"))",
        ] {
            assert!(lua.lines().any(|l| l == line), "no {line} in\n{lua}");
        }
        std::fs::write(d.join("hyprland.lua"), "require(\"lituus\")\n").unwrap();
        assert_eq!(made(&d, true), before);
        // Each page reads its part back as it wrote it.
        let file = ConfigFile::new(&d, true);
        let input = file.read_section("Input").unwrap();
        assert_eq!(crate::InputSettings::parse(&input, true).file(true), input);
        let shortcuts = file.read_section("Shortcuts").unwrap();
        let mine = shortcuts::parse(&shortcuts, &file.path(), true);
        assert_eq!(mine.len(), 5, "{mine:?}");
        assert!(
            lua.contains("hl.define_submap(\"resize\", function() hl.bind(\"escape\", hl.dsp.submap(\"reset\")) end)"),
            "{lua}"
        );
        // Once: there's no lituus.conf now.
        assert_eq!(carry_over(&d, "lituus"), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A part with a line Lituus doesn't write (an edit by hand) isn't carried over half: it stays
    /// in lituus.conf, which stays, and its page says so each time until it's set again. A part
    /// lituus.lua has already (written since) isn't replaced by the old one.
    #[test]
    fn a_part_it_cant_carry_over_stays_and_is_said() {
        let d = dir("carry-kept");
        let edited = CONF.replace("    repeat_rate = 33\n", "    repeat_rate = 33\n    follow_mouse = 2\n");
        std::fs::write(d.join("lituus.conf"), &edited).unwrap();
        let newer = "-- Written by Lituus (Displays). Change it in Lituus: edits made here are overwritten.\n\nhl.monitor({ output = \"DP-1\", disabled = true })\n";
        ConfigFile::new(&d, true).write_section("Displays", newer).unwrap();
        let carried = carry_over(&d, "lituus").unwrap();
        assert_eq!(carried.done, ["Shortcuts", "Power", "Appearance", "Accessibility"]);
        assert_eq!(carried.kept, ["Input"]);
        assert_eq!((carried.backup.as_ref(), carried.error.as_ref()), (None, None));
        assert_eq!(std::fs::read_to_string(d.join("lituus.conf")).unwrap(), edited);
        let file = ConfigFile::new(&d, true);
        assert_eq!(file.read_section("Displays").as_deref(), Some(newer));
        assert_eq!(file.read_section("Input"), None);
        // The next start: nothing more comes over, and Input still says so.
        let again = carry_over(&d, "lituus").unwrap();
        assert!(again.done.is_empty());
        assert_eq!(again.kept, ["Input"]);
        // Once the page has written its part for Lua, lituus.conf has nothing left to carry over.
        file.write_section("Input", &crate::InputSettings::default().file(true)).unwrap();
        let last = carry_over(&d, "lituus").unwrap();
        assert!(last.done.is_empty() && last.kept.is_empty());
        assert_eq!(last.backup, Some(d.join("lituus.conf.bak")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Lines of the user's own in lituus.conf, before any page's part, aren't Lituus's to carry
    /// over or to move away: lituus.conf stays.
    #[test]
    fn own_lines_keep_lituus_conf() {
        let d = dir("carry-own");
        let conf = format!("$mod = SUPER\n{CONF}");
        std::fs::write(d.join("lituus.conf"), &conf).unwrap();
        let carried = carry_over(&d, "lituus").unwrap();
        assert_eq!(carried.done.len(), 6);
        assert_eq!(carried.backup, None);
        assert_eq!(std::fs::read_to_string(d.join("lituus.conf")).unwrap(), conf);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Binds in lituus.conf that call another Lituus (an AppImage since moved, quoted, with a `#`
    /// in its path) are still Lituus's: the Power and Accessibility parts come over, and in
    /// lituus.lua they call this one (T-195).
    #[test]
    fn binds_calling_another_lituus_come_over_calling_this_one() {
        let d = dir("carry-moved");
        let old = crate::hyprlang_text("'/home/me/Apps #1/Lituus.AppImage'");
        let conf = CONF.replace("exec, lituus --", &format!("exec, {old} --"));
        assert_eq!(called_in_conf(&conf, "--lid").as_deref(), Some("'/home/me/Apps #1/Lituus.AppImage'"));
        std::fs::write(d.join("lituus.conf"), &conf).unwrap();
        let carried = carry_over(&d, "/opt/lituus/lituus").unwrap();
        assert_eq!(carried.done.len(), 6, "{carried:?}");
        assert!(carried.kept.is_empty());
        let lua = std::fs::read_to_string(d.join("lituus.lua")).unwrap();
        for line in [
            "hl.bind(\"switch:on:Lid Switch\", hl.dsp.exec_cmd(\"/opt/lituus/lituus --lid\"), { locked = true })",
            "hl.bind(\"SUPER + equal\", hl.dsp.exec_cmd(\"/opt/lituus/lituus --zoom in\"))",
            "hl.bind(\"SUPER + ALT + S\", hl.dsp.exec_cmd(\"/opt/lituus/lituus --screen-reader\"))",
        ] {
            assert!(lua.lines().any(|l| l == line), "no {line} in\n{lua}");
        }
        assert!(!lua.contains("AppImage"), "{lua}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// What Hyprland makes of a config, as the readers see it: the settings Lituus's pages write
    /// (once each, with their values) and the binds, with no file or line.
    fn made(dir: &Path, lua: bool) -> (Vec<String>, Vec<String>) {
        let config = crate::read_binds(dir, lua);
        // A monitor by its output: its fields are written with defaults in Lua, and hyprlang keeps
        // the reserved room on a line of its own (`Set::undoes` compares them).
        let mut settings: Vec<String> = config
            .settings
            .iter()
            .map(|s| match &s.what {
                crate::Set::Monitor(output, _) => format!("Monitor {output}"),
                what => format!("{what:?}"),
            })
            .collect();
        settings.sort();
        settings.dedup();
        let mut binds: Vec<String> = config
            .binds
            .iter()
            .map(|b| format!("{} {:?} {} {} [{}]", b.keys(), b.action, b.flags.locked, b.description, b.submap))
            .collect();
        binds.sort();
        (settings, binds)
    }
}
