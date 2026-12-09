//! Start at login (Settings › General): the line in Lituus's own file that starts it in the
//! background as Hyprland starts, in a part of its own, and where the user's own config starts it
//! already, if it does. Only a bare `lituus` or `lituus --background` starts it: a bind that runs
//! Lituus doesn't, and nor do `lituus --quick` and the like, which do one thing and leave.

use std::path::{Path, PathBuf};

use crate::binds::{Config, lua_string, parse_conf, parse_lua};
use crate::config::{ConfigFile, same_file, same_lines, section};
use crate::rules::hyprlang_text;

/// The part of Lituus's file with the line: Settings › General writes it.
pub const START_SECTION: &str = "General";

/// The Flatpak's ID (`flatpak run ch.giosuel.Lituus`), which is also the name of the command
/// Flatpak puts on PATH for it.
const APP_ID: &str = "ch.giosuel.Lituus";

/// How `lituus` (how Lituus is started: `lituus`, its own path, `flatpak run ch.giosuel.Lituus`)
/// starts without a window: `lituus --background`.
pub fn background_command(lituus: &str) -> String {
    format!("{lituus} --background")
}

/// The line that runs `command` as Hyprland starts: `exec-once = …`, or in Lua
/// `hl.on("hyprland.start", function() hl.exec_cmd(…) end)`.
pub fn start_line(command: &str, lua: bool) -> String {
    if lua {
        format!("hl.on(\"hyprland.start\", function() hl.exec_cmd({}) end)", lua_string(command))
    } else {
        format!("exec-once = {}", hyprlang_text(command))
    }
}

/// The part as Lituus writes it: the header, and the line that runs `command` if there's one.
fn part(command: Option<&str>, lua: bool) -> String {
    let comment = if lua { "--" } else { "#" };
    let mut text = format!("{comment} Written by Lituus ({START_SECTION}). Change it in Lituus: start at login.\n");
    if let Some(command) = command {
        text.push_str(&start_line(command, lua));
        text.push('\n');
    }
    text
}

impl ConfigFile {
    /// The command Lituus's own file starts it with at login (its General part), as written:
    /// `lituus --background`, or the path of another Lituus (an AppImage moved since). None: it
    /// doesn't.
    pub fn start_command(&self) -> Option<String> {
        let text = self.read_section(START_SECTION)?;
        let path = self.path();
        let config = if self.lua { parse_lua(&text, &path) } else { parse_conf(&text, &path) };
        config.execs.into_iter().map(|e| e.command).find(|c| starts_lituus(c))
    }

    /// Whether Lituus's own file starts it at login (`start_command`).
    pub fn starts_at_login(&self) -> bool {
        self.start_command().is_some()
    }

    /// Writes the General part: on, with the line that starts `lituus` (as `background_command`
    /// takes it) at login; off, with only its header. The other parts are kept. Off with no part
    /// there writes nothing.
    pub fn set_start_at_login(&self, lituus: &str, on: bool) -> std::io::Result<()> {
        if !on && section(&lituus_fs::read_or_empty(&self.path())?, START_SECTION).is_none() {
            return Ok(());
        }
        let command = on.then(|| background_command(lituus));
        self.write_section(START_SECTION, &part(command.as_deref(), self.lua))
    }

    /// Where the user's own config starts Lituus at login: the file and line (from 1) of the
    /// `exec-once` or the `hl.exec_cmd`, in the main config or any file it loads in turn. Lituus's
    /// own file doesn't count (`start_command`), and nor do binds or lines in comments. None: it
    /// doesn't.
    pub fn started_at(&self) -> Option<(PathBuf, usize)> {
        self.started_in(&crate::binds::read(&self.dir, self.lua))
    }

    /// `started_at`, in a config read already.
    pub fn started_in(&self, config: &Config) -> Option<(PathBuf, usize)> {
        let own = self.path();
        config
            .execs
            .iter()
            .find(|e| !same_file(&e.file, &own) && starts_lituus(&e.command))
            .map(|e| (e.file.clone(), e.line))
    }
}

/// The General part of a hyprlang file (lituus.conf) as Lua, for when Hyprland moves to
/// hyprland.lua (R2-4): starting this Lituus (`lituus`) if it started one, which may have been
/// another (`start_command`). None when it has a line Lituus doesn't write there.
pub fn start_conf_to_lua(text: &str, lituus: &str) -> Option<String> {
    let execs = parse_conf(text, Path::new("lituus.conf")).execs;
    let was = match execs.as_slice() {
        [] => None,
        [exec] if starts_lituus(&exec.command) => Some(exec.command.as_str()),
        _ => return None,
    };
    let now = was.map(|_| background_command(lituus));
    same_lines(text, &part(was, false)).then(|| part(now.as_deref(), true))
}

/// Whether the shell command `command` starts Lituus to stay: a bare `lituus` or
/// `lituus --background`, by any of its names (a path to it, its AppImage, the Flatpak), also
/// through `env`, `uwsm app --`, `sh -c` and the like, or after another command
/// (`sleep 2 && lituus`). Not `lituus --quick` and the like, and not `lituus-cli`.
pub fn starts_lituus(command: &str) -> bool {
    // hyprlang's rules for the window it opens: `exec-once = [workspace 2 silent] lituus`.
    let command = command.trim_start();
    let command = match command.strip_prefix('[') {
        Some(rest) => rest.split_once(']').map_or("", |(_, c)| c),
        None => command,
    };
    simple_commands(command).iter().any(|words| runs_lituus(&without_redirections(words)))
}

/// A shell command line's simple commands, each as its words: split at `;`, `&`, `|` and line
/// breaks outside quotes (so at `&&` and `||` too), with the quotes and backslashes taken out, up
/// to a `#` comment. `2>&1` and `&>` stay words.
fn simple_commands(line: &str) -> Vec<Vec<String>> {
    fn end(word: &mut Option<String>, commands: &mut [Vec<String>]) {
        if let Some(w) = word.take() {
            commands.last_mut().expect("there's always one").push(w);
        }
    }
    let mut commands = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut chars = line.chars().peekable();
    let mut prev = ' ';
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let w = word.get_or_insert_default();
                w.extend(chars.by_ref().take_while(|c| *c != '\''));
            }
            '"' => {
                let w = word.get_or_insert_default();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' if chars.peek().is_some_and(|n| "\"\\$`".contains(*n)) => w.extend(chars.next()),
                        c => w.push(c),
                    }
                }
            }
            '\\' => {
                if let Some(n) = chars.next().filter(|n| *n != '\n') {
                    word.get_or_insert_default().push(n);
                }
            }
            '#' if word.is_none() => break,
            '&' if prev == '>' || chars.peek() == Some(&'>') => word.get_or_insert_default().push(c),
            ';' | '&' | '|' | '\n' => {
                end(&mut word, &mut commands);
                commands.push(Vec::new());
            }
            c if c.is_whitespace() => end(&mut word, &mut commands),
            c => word.get_or_insert_default().push(c),
        }
        prev = c;
    }
    end(&mut word, &mut commands);
    commands.retain(|c| !c.is_empty());
    commands
}

/// The words without the shell's redirections: `> log`, `>>log`, `2>&1`, `&>/dev/null`.
fn without_redirections(words: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut words = words.iter().map(String::as_str);
    while let Some(w) = words.next() {
        let op = w.trim_start_matches(|c: char| c.is_ascii_digit());
        let op = op.strip_prefix('&').filter(|o| o.starts_with('>')).unwrap_or(op);
        if !op.starts_with(['>', '<']) {
            out.push(w);
        } else if op.trim_start_matches(['>', '<', '&', '|']).is_empty() {
            // `>`, `2>`, `&>`: the file is the next word.
            words.next();
        }
    }
    out
}

/// Whether a simple command runs Lituus to stay: through the launchers it may be started with,
/// with no arguments but `--background`.
fn runs_lituus(words: &[&str]) -> bool {
    let mut words = words;
    loop {
        let Some((&first, rest)) = words.split_first() else { return false };
        words = match base_name(first) {
            _ if is_assignment(first) => rest,
            "env" | "nohup" | "setsid" | "exec" => skip_options(rest),
            "uwsm" if rest.first() == Some(&"app") => launched(&rest[1..]),
            "uwsm-app" | "app2unit" => launched(rest),
            "sh" | "bash" | "dash" | "zsh" => {
                return matches!(rest, ["-c", command, ..] if starts_lituus(command));
            }
            "flatpak" => {
                let Some(rest) = rest.strip_prefix(&["run"]) else { return false };
                let Some((&id, args)) = skip_options(rest).split_first() else { return false };
                return (id == APP_ID || id.strip_prefix(APP_ID).is_some_and(|b| b.starts_with("//")))
                    && background_only(args);
            }
            name => return is_lituus(name) && background_only(rest),
        };
    }
}

/// No arguments but `--background`: one that does a thing and leaves isn't a start.
fn background_only(args: &[&str]) -> bool {
    args.iter().all(|a| *a == "--background")
}

/// Lituus's own names: `lituus` (on PATH or a path to it), the command Flatpak puts on PATH, and
/// its AppImage as releases name it (`Lituus-0.9.0-x86_64.AppImage`) or renamed `Lituus.AppImage`.
fn is_lituus(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let appimage = lower.strip_suffix(".appimage").is_some_and(|stem| {
        stem == "lituus"
            || stem.strip_prefix("lituus-").is_some_and(|rest| {
                rest.starts_with(|c: char| c.is_ascii_digit())
                    || rest.starts_with("x86_64")
                    || rest.starts_with("aarch64")
            })
    });
    name == "lituus" || name == APP_ID || appimage
}

/// What a launcher (`uwsm app`, `app2unit`) starts: what follows `--`, or the words themselves when
/// there are no options; nothing when it has options Lituus doesn't read.
fn launched<'a>(words: &'a [&'a str]) -> &'a [&'a str] {
    match words.iter().position(|w| *w == "--") {
        Some(at) => &words[at + 1..],
        None if words.first().is_some_and(|w| w.starts_with('-')) => &[],
        None => words,
    }
}

/// The words after the options (`-f`, `--user`).
fn skip_options<'a>(words: &'a [&'a str]) -> &'a [&'a str] {
    let options = words.iter().take_while(|w| w.starts_with('-')).count();
    &words[options..]
}

/// `NAME=value`, as the shell takes it before a command.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The file name of a command's path: `lituus` for `/opt/lituus/lituus`.
fn base_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lituus-hypr-autostart-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_start_line_in_each_syntax() {
        assert_eq!(
            start_line("lituus --background", true),
            "hl.on(\"hyprland.start\", function() hl.exec_cmd(\"lituus --background\") end)"
        );
        assert_eq!(start_line("lituus --background", false), "exec-once = lituus --background");
        assert_eq!(background_command("flatpak run ch.giosuel.Lituus"), "flatpak run ch.giosuel.Lituus --background");
        // A path as the shell takes it, quoted: escaped for Lua, and its `#` kept in hyprlang.
        let command = background_command("'/home/me/Apps #2/Lituus.AppImage'");
        assert_eq!(
            start_line(&command, true),
            "hl.on(\"hyprland.start\", function() hl.exec_cmd(\"'/home/me/Apps #2/Lituus.AppImage' --background\") end)"
        );
        assert_eq!(start_line(&command, false), "exec-once = '/home/me/Apps ##2/Lituus.AppImage' --background");
    }

    #[test]
    fn what_starts_lituus() {
        for command in [
            "lituus",
            "lituus --background",
            "  lituus   --background  ",
            "/opt/lituus/lituus --background",
            "/usr/bin/lituus",
            "flatpak run ch.giosuel.Lituus --background",
            "flatpak run --user ch.giosuel.Lituus",
            "flatpak run ch.giosuel.Lituus//stable --background",
            "/var/lib/flatpak/exports/bin/ch.giosuel.Lituus --background",
            "uwsm app -- lituus --background",
            "uwsm app -s b -- lituus",
            "uwsm-app -- /opt/lituus/lituus --background",
            "app2unit -- lituus --background",
            "uwsm app lituus",
            "'/home/me/My Apps/Lituus-0.9.0-x86_64.AppImage' --background",
            "/home/me/Applications/Lituus.AppImage",
            "\"/home/me/My Apps/lituus\" --background",
            "/home/me/My\\ Apps/lituus --background",
            "GDK_BACKEND=wayland lituus --background",
            "env RUST_LOG=info lituus --background",
            "sleep 2 && lituus --background",
            "waybar & lituus --background",
            "nm-applet; lituus",
            "[workspace 2 silent] lituus --background",
            "lituus --background > /tmp/lituus.log 2>&1",
            "lituus --background &> /dev/null",
            "lituus --background >>/tmp/lituus.log",
            "sh -c 'sleep 1; lituus --background'",
            "lituus --background # at login",
        ] {
            assert!(starts_lituus(command), "{command}");
        }
        for command in [
            "",
            "lituus-cli",
            "lituus-cli --background",
            "/opt/lituus/lituus-cli",
            "lituus --quick",
            "lituus --toggle-wifi",
            "lituus --zoom in",
            "lituus --lid",
            "lituus --background --quick",
            "flatpak run ch.giosuel.Lituus --quick",
            "flatpak run org.example.Other",
            "flatpak ch.giosuel.Lituus",
            "waybar",
            "notify-send lituus",
            "echo lituus --background",
            "kitty -e lituus",
            "# lituus --background",
            "'lituus --background'",
            "/home/me/lituus-notes.AppImage",
            "uwsm app -s b lituus-cli",
            "sh -c 'lituus --quick'",
            "[workspace 2 silent lituus",
        ] {
            assert!(!starts_lituus(command), "{command}");
        }
    }

    #[test]
    fn lituuss_own_file_starts_it_in_a_part_of_its_own() {
        for lua in [true, false] {
            let d = dir(if lua { "own-lua" } else { "own-conf" });
            let f = ConfigFile::new(&d, lua);
            // Off with nothing there: no file made.
            f.set_start_at_login("lituus", false).unwrap();
            assert!(!f.path().exists());
            assert!(!f.starts_at_login());
            let comment = if lua { "--" } else { "#" };
            let displays = format!("{comment} Written by Lituus (Displays).\n{comment} mine\n");
            f.write_section("Displays", &displays).unwrap();
            f.set_start_at_login("/opt/lituus/lituus", true).unwrap();
            assert_eq!(f.start_command().as_deref(), Some("/opt/lituus/lituus --background"));
            assert!(f.starts_at_login());
            assert_eq!(
                f.read().unwrap(),
                format!(
                    "{displays}\n{comment} Written by Lituus (General). Change it in Lituus: start at login.\n{}\n",
                    start_line("/opt/lituus/lituus --background", lua)
                )
            );
            // Another page writing its part keeps this one, and the other way round.
            f.write_section("Displays", &displays.replace("mine", "changed")).unwrap();
            assert!(f.starts_at_login());
            f.set_start_at_login("lituus", true).unwrap();
            assert_eq!(f.start_command().as_deref(), Some("lituus --background"));
            assert!(f.read_section("Displays").unwrap().contains("changed"));
            // Off: the header stays, the line goes.
            f.set_start_at_login("lituus", false).unwrap();
            assert!(!f.starts_at_login());
            assert_eq!(
                f.read_section(START_SECTION).as_deref(),
                Some(&*format!("{comment} Written by Lituus (General). Change it in Lituus: start at login.\n"))
            );
            assert!(f.read_section("Displays").is_some());
            // A path the shell needs quoted reads back as written.
            f.set_start_at_login("'/home/me/My Apps #2/Lituus.AppImage'", true).unwrap();
            assert_eq!(f.start_command().as_deref(), Some("'/home/me/My Apps #2/Lituus.AppImage' --background"));
            // Lituus's file isn't the user's own config.
            assert_eq!(f.started_at(), None);
            std::fs::remove_dir_all(&d).unwrap();
        }
    }

    /// A file there that can't be read isn't taken as one without the part.
    #[test]
    fn off_in_a_file_that_cant_be_read_is_an_error() {
        let d = dir("own-unreadable");
        let f = ConfigFile::new(&d, true);
        std::fs::write(f.path(), b"-- Written by Lituus (General).\n-- caf\xe9\n").unwrap();
        assert!(f.set_start_at_login("lituus", false).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// hyprlang: an `exec-once` or `exec` that starts Lituus, in any file the config sources;
    /// not a bind, a comment, a file it doesn't source, or Lituus's own file.
    #[test]
    fn where_the_users_hyprlang_config_starts_it() {
        let d = dir("users-conf");
        let f = ConfigFile::new(&d, false);
        std::fs::create_dir_all(d.join("conf")).unwrap();
        let main = d.join("hyprland.conf");
        let autostart = d.join("conf/autostart.conf");
        std::fs::write(
            &main,
            format!(
                "$lituus = /opt/lituus/lituus\nbind = SUPER, N, exec, lituus\nbindl = , switch:on:Lid Switch, exec, lituus --lid\n\
                 source = ./conf/autostart.conf\nsource = {}\n",
                f.path().display()
            ),
        )
        .unwrap();
        std::fs::write(
            &autostart,
            "exec-once = waybar\n# exec-once = lituus --background\nexec-once = lituus --quick\n",
        )
        .unwrap();
        assert_eq!(f.started_at(), None);
        // Lituus's own line is its own, not the user's.
        f.set_start_at_login("lituus", true).unwrap();
        assert_eq!(f.started_at(), None);
        std::fs::write(&autostart, "exec-once = waybar\nexec-once = uwsm app -- lituus --background\n").unwrap();
        assert_eq!(f.started_at(), Some((autostart.clone(), 2)));
        std::fs::write(&autostart, "exec = lituus\n").unwrap();
        assert_eq!(f.started_at(), Some((autostart.clone(), 1)));
        // Its variables are put in.
        std::fs::write(&autostart, "\nexec-once = $lituus --background\n").unwrap();
        assert_eq!(f.started_at(), Some((autostart.clone(), 2)));
        // A file the config doesn't source doesn't count.
        std::fs::write(&autostart, "").unwrap();
        std::fs::write(d.join("conf/old.conf"), "exec-once = lituus --background\n").unwrap();
        assert_eq!(f.started_at(), None);
        // Nor does a line in a block.
        std::fs::write(&autostart, "general {\n    exec-once = lituus\n}\nexec-shutdown = lituus\n").unwrap();
        assert_eq!(f.started_at(), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Lua: an `hl.exec_cmd` that starts Lituus at the top of a file or in
    /// `hl.on("hyprland.start", …)`, in any file the config requires; not a bind's command, a
    /// function for another event, a comment, or Lituus's own file.
    #[test]
    fn where_the_users_lua_config_starts_it() {
        let d = dir("users-lua");
        let f = ConfigFile::new(&d, true);
        let main = d.join("hyprland.lua");
        let autostart = d.join("autostart.lua");
        std::fs::write(&main, "require(\"autostart\")\nrequire(\"lituus\")\n").unwrap();
        let cases: [(&str, Option<usize>); 11] = [
            (
                "hl.on(\"hyprland.start\", function()\n  hl.exec_cmd(\"waybar\")\n  hl.exec_cmd(\"lituus --background\")\nend)\n",
                Some(3),
            ),
            ("hl.exec_cmd(\"waybar\")\nhl.exec_cmd(\"lituus\")\n", Some(2)),
            (
                "local lituus = \"/opt/lituus/lituus\"\nhl.on(\"hyprland.start\", function() hl.exec_cmd(lituus .. \" --background\") end)\n",
                Some(2),
            ),
            ("for _, app in ipairs({ \"waybar\", \"lituus --background\" }) do\n  hl.exec_cmd(app)\nend\n", Some(2)),
            ("hl.bind(\"SUPER + N\", hl.dsp.exec_cmd(\"lituus\"))\n", None),
            ("hl.bind(\"SUPER + N\", function() hl.exec_cmd(\"lituus\") end)\n", None),
            (
                "hl.on(\"hyprland.start\", function()\n  hl.bind(\"SUPER + N\", function() hl.exec_cmd(\"lituus\") end)\nend)\n",
                None,
            ),
            ("hl.on(\"window.open\", function() hl.exec_cmd(\"lituus --background\") end)\n", None),
            ("-- hl.exec_cmd(\"lituus --background\")\n--[[\nhl.exec_cmd(\"lituus\")\n]]\n", None),
            ("hl.on(\"hyprland.start\", function() hl.exec_cmd(\"lituus --toggle-wifi\") end)\n", None),
            (
                "local function start() hl.exec_cmd(\"lituus\") end\nhl.on(\"hyprland.start\", function() hl.exec_cmd(\"waybar\") end)\n",
                None,
            ),
        ];
        for (text, line) in cases {
            std::fs::write(&autostart, text).unwrap();
            assert_eq!(f.started_at(), line.map(|l| (autostart.clone(), l)), "{text}");
        }
        // Lituus's own line is its own, not the user's.
        std::fs::write(&autostart, "").unwrap();
        f.set_start_at_login("lituus", true).unwrap();
        assert!(f.starts_at_login());
        assert_eq!(f.started_at(), None);
        // A file the config doesn't require doesn't count.
        std::fs::write(d.join("old.lua"), "hl.exec_cmd(\"lituus --background\")\n").unwrap();
        assert_eq!(f.started_at(), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Hyprland's own example config starts nothing; with its autostart example uncommented and a
    /// line for Lituus, it starts Lituus there.
    #[test]
    fn the_default_config_with_its_autostart_example() {
        let d = dir("default");
        let f = ConfigFile::new(&d, true);
        let default = include_str!("../tests/fixtures/default.lua");
        std::fs::write(f.main_path(), default).unwrap();
        assert_eq!(f.started_at(), None);
        let lines: Vec<String> = default
            .lines()
            .enumerate()
            .map(|(i, l)| match i + 1 {
                45..=49 => l.trim_start_matches("-- ").replace("nm-applet", "lituus --background"),
                _ => l.to_owned(),
            })
            .collect();
        std::fs::write(f.main_path(), lines.join("\n")).unwrap();
        let config = crate::binds::read(&d, true);
        let commands: Vec<(&str, usize)> = config.execs.iter().map(|e| (e.command.as_str(), e.line)).collect();
        assert_eq!(commands, [("kitty", 46), ("lituus --background", 47), ("waybar & hyprpaper & firefox", 48)]);
        assert_eq!(f.started_in(&config), Some((f.main_path(), 47)));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// When Hyprland moves to hyprland.lua, the part starts this Lituus in Lua, whichever one it
    /// started; one with a line Lituus doesn't write there is left to the user.
    #[test]
    fn the_hyprlang_part_as_lua() {
        let on = part(Some("/old/place/Lituus.AppImage --background"), false);
        assert_eq!(start_conf_to_lua(&on, "lituus"), Some(part(Some("lituus --background"), true)));
        let off = part(None, false);
        assert_eq!(start_conf_to_lua(&off, "lituus"), Some(part(None, true)));
        assert_eq!(start_conf_to_lua(&format!("{on}exec-once = waybar\n"), "lituus"), None);
        assert_eq!(start_conf_to_lua(&format!("{off}monitor = , preferred, auto, 1\n"), "lituus"), None);
        assert_eq!(start_conf_to_lua(&format!("{off}exec-once = waybar\n"), "lituus"), None);
        // The Lua part reads back as on.
        let d = dir("to-lua");
        let f = ConfigFile::new(&d, true);
        f.write_section(START_SECTION, &start_conf_to_lua(&on, "lituus").unwrap()).unwrap();
        assert_eq!(f.start_command().as_deref(), Some("lituus --background"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
