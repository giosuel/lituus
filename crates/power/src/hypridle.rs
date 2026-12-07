//! hypridle's configuration (~/.config/hypr/hypridle.conf): what happens after how long idle.
//! Anyone's file is read, by what its listeners run; only a file Lituus wrote is written again.
//! Taking over someone else's (the dotfiles') is the page's to ask, and keeps a .bak.

/// How the first line of a file Lituus wrote starts: what tells it from someone else's
/// (`lituus_fs::owner`). The rest of the line may change; earlier versions said where the copy was.
pub const MARK: &str = "# Written by Lituus (Power).";

/// The first line of a file Lituus writes. The copy of the user's own has the first free name
/// (`lituus_fs::backup_name`), and there may be none: the line says so.
pub const HEADER: &str = "# Written by Lituus (Power). Lituus rewrites this file; a hypridle.conf of yours that was here before is kept next to it as hypridle.conf.bak (or .bak.1, .bak.2, …).";

/// What hypridle does when idle. Times in seconds; `None` is never.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Idle {
    pub dim: Option<u32>,
    pub lock: Option<u32>,
    pub screens_off: Option<u32>,
    pub suspend: Option<u32>,
    /// Lock before the computer sleeps (before_sleep_cmd).
    pub lock_before_sleep: bool,
    /// The lock screen lock_cmd starts, of `LOCKERS`: "hyprlock", "swaylock", "gtklock". Empty
    /// when it starts none of them (one of the user's own, or there's no lock_cmd); then `write`
    /// writes the file's own lock_cmd, or none.
    pub locker: String,
    /// What the file does that the page doesn't show, written back as the file has it (R7-5).
    pub own: Own,
}

/// The parts of a hypridle.conf that aren't Lituus's: its own commands, and what the page doesn't
/// model at all. `write` keeps them, so taking over someone's file changes only what's changed on
/// the page: a listener that hibernates goes on hibernating.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Own {
    /// The lines of the dim, lock, screens-off and suspend listeners besides their timeout, when
    /// they aren't what Lituus writes (`brightnessctl -s set 30`, `systemctl hibernate`).
    listeners: [Option<Vec<String>>; 4],
    lock_cmd: Option<String>,
    before_sleep_cmd: Option<String>,
    /// general's other lines: after_sleep_cmd, ignore_dbus_inhibit, inhibit_sleep…
    general: Vec<String>,
    /// Lines outside any block (hyprlang's `$variables`, `source`).
    top: Vec<String>,
    /// Listeners it doesn't recognise (and a second of a kind), and other blocks, whole.
    blocks: Vec<String>,
}

/// The lock screens Lituus knows how to start, best first.
pub const LOCKERS: [&str; 3] = ["hyprlock", "swaylock", "gtklock"];

/// What Lituus writes: before sleeping, and after.
const LOCK_SESSION: &str = "loginctl lock-session";
const AFTER_SLEEP: &str = "after_sleep_cmd = hyprctl dispatch dpms on";

/// One `name { key = value … }` block of the file.
#[derive(Debug, Default)]
struct Block {
    name: String,
    /// Its keys as the file writes them (`##` for `#`); a nested block's are left out.
    keys: Vec<(String, String)>,
    /// Its lines between the braces, as the file has them, indented anew.
    lines: Vec<String>,
}

impl Block {
    /// A key's value, unescaped.
    fn get(&self, key: &str) -> Option<String> {
        self.raw(key).map(|v| v.replace("##", "#"))
    }

    /// A key's value as the file writes it.
    fn raw(&self, key: &str) -> Option<&str> {
        self.keys.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// The block as it's written back.
    fn text(&self) -> String {
        let mut out = format!("{} {{\n", self.name);
        for line in &self.lines {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("}\n");
        out
    }
}

/// The top-level blocks, and the lines outside any block.
fn blocks(text: &str) -> (Vec<Block>, Vec<String>) {
    let mut out: Vec<Block> = Vec::new();
    let mut top = Vec::new();
    let mut depth = 0usize;
    for raw in text.lines() {
        // `##` is hyprlang's escaped `#`.
        let line = strip_comment(raw);
        let line = line.trim();
        let kept = raw.trim();
        if depth == 0 {
            if let Some(name) = line.strip_suffix('{') {
                depth = 1;
                out.push(Block { name: name.trim().to_owned(), ..Block::default() });
            } else if !line.is_empty() {
                top.push(kept.to_owned());
            }
            continue;
        }
        let Some(block) = out.last_mut() else { continue };
        if line.ends_with('{') {
            block.lines.push(format!("{}{kept}", "    ".repeat(depth)));
            depth += 1;
            continue;
        }
        if line == "}" {
            depth -= 1;
            if depth > 0 {
                block.lines.push(format!("{}{kept}", "    ".repeat(depth)));
            }
            continue;
        }
        if kept.is_empty() {
            continue;
        }
        block.lines.push(format!("{}{kept}", "    ".repeat(depth)));
        if depth == 1
            && let Some((k, v)) = line.split_once('=')
        {
            block.keys.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    (out, top)
}

fn strip_comment(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '#' {
            if chars.peek() == Some(&'#') {
                chars.next();
                out.push_str("##");
                continue;
            }
            break;
        }
        out.push(c);
    }
    out
}

/// A block's line is its own, not a nested block's (`Block::lines` indents by depth).
fn depth_one(line: &str) -> bool {
    line.starts_with("    ") && !line.starts_with("     ")
}

/// A line's key, if it's `key = value`.
fn key(line: &str) -> Option<&str> {
    let (k, _) = line.split_once('=')?;
    let k = k.trim();
    (!k.starts_with('#')).then_some(k)
}

/// What a listener's command does, by what it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Dim,
    Lock,
    ScreensOff,
    Suspend,
}

impl Action {
    const ALL: [Self; 4] = [Self::Dim, Self::Lock, Self::ScreensOff, Self::Suspend];

    /// What Lituus writes in its listener, besides the timeout.
    fn lines(self) -> Vec<String> {
        let (on, resume) = match self {
            Self::Dim => ("brightnessctl -s set 10%", Some("brightnessctl -r")),
            Self::Lock => (LOCK_SESSION, None),
            Self::ScreensOff => ("hyprctl dispatch dpms off", Some("hyprctl dispatch dpms on")),
            Self::Suspend => ("systemctl suspend", None),
        };
        let mut lines = vec![format!("    on-timeout = {on}")];
        lines.extend(resume.map(|r| format!("    on-resume = {r}")));
        lines
    }
}

fn action(command: &str) -> Option<Action> {
    let c = command.to_lowercase();
    if c.contains("dpms off") || c.contains("dpms, off") {
        Some(Action::ScreensOff)
    } else if c.contains("suspend") || c.contains("hibernate") || c.contains("hybrid-sleep") {
        Some(Action::Suspend)
    } else if c.contains("lock-session") || LOCKERS.iter().any(|l| c.contains(l)) {
        Some(Action::Lock)
    } else if c.contains("brightnessctl") || c.contains("light -") || c.contains("dim") {
        Some(Action::Dim)
    } else {
        None
    }
}

/// The lock screen of `LOCKERS` a lock_cmd starts, or "".
fn locker_in(command: &str) -> &'static str {
    LOCKERS.iter().find(|l| command.contains(*l)).copied().unwrap_or("")
}

/// Lituus's lock_cmd for a lock screen.
fn lock_cmd(locker: &str) -> String {
    format!("pidof {locker} || {locker}")
}

impl Idle {
    fn time(&self, action: Action) -> Option<u32> {
        match action {
            Action::Dim => self.dim,
            Action::Lock => self.lock,
            Action::ScreensOff => self.screens_off,
            Action::Suspend => self.suspend,
        }
    }

    fn timeout(&mut self, action: Action) -> &mut Option<u32> {
        match action {
            Action::Dim => &mut self.dim,
            Action::Lock => &mut self.lock,
            Action::ScreensOff => &mut self.screens_off,
            Action::Suspend => &mut self.suspend,
        }
    }

    /// What the suspend listener does, for its row: "Suspend", or "Hibernate" when the file's
    /// own command hibernates (rather than calling it suspending, R7-5).
    pub fn sleep_label(&self) -> &'static str {
        let command = self.own.listeners[Action::Suspend as usize]
            .iter()
            .flatten()
            .find_map(|l| l.trim().strip_prefix("on-timeout"))
            .unwrap_or_default()
            .to_lowercase();
        if command.contains("suspend-then-hibernate") {
            "Suspend, then hibernate"
        } else if command.contains("hibernate") {
            "Hibernate"
        } else {
            "Suspend"
        }
    }

    /// The file's lock_cmd is its own and starts none of the lock screens Lituus knows (waylock,
    /// a script): Lituus can't tell whether it locks, and keeps it.
    pub fn own_locker(&self) -> bool {
        self.own.lock_cmd.as_deref().is_some_and(|c| locker_in(c).is_empty())
    }

    /// Nothing that locks: no lock time, no lock before sleeping, no lock_cmd (for a computer
    /// without a lock screen, R8-4).
    pub fn without_lock(self) -> Self {
        let mut own = self.own;
        own.listeners[Action::Lock as usize] = None;
        own.lock_cmd = None;
        Self { lock: None, lock_before_sleep: false, locker: String::new(), own, ..self }
    }
}

/// The settings in a hypridle.conf, and what else it has, to be kept.
pub fn parse(text: &str) -> Idle {
    let mut idle = Idle::default();
    let (blocks, top) = blocks(text);
    idle.own.top = top;
    let mut general_seen = false;
    for block in blocks {
        if block.name == "general" && !general_seen {
            general_seen = true;
            if let Some(cmd) = block.raw("lock_cmd") {
                idle.locker = locker_in(cmd).to_owned();
                if cmd != lock_cmd(&idle.locker) {
                    idle.own.lock_cmd = Some(cmd.to_owned());
                }
            }
            if let Some(cmd) = block.raw("before_sleep_cmd") {
                idle.lock_before_sleep = action(&cmd.replace("##", "#")) == Some(Action::Lock);
                if cmd != LOCK_SESSION {
                    idle.own.before_sleep_cmd = Some(cmd.to_owned());
                }
            }
            // The rest of general, but for the two above (each once, as hyprlang keeps the last).
            idle.own.general = block
                .lines
                .iter()
                .filter(|l| {
                    !(depth_one(l) && matches!(key(l), Some("lock_cmd" | "before_sleep_cmd")))
                        && l.trim() != AFTER_SLEEP
                })
                .cloned()
                .collect();
            continue;
        }
        let known = (block.name == "listener")
            .then(|| block.get("timeout").and_then(|t| t.parse::<u32>().ok()))
            .flatten()
            .zip(block.get("on-timeout").as_deref().and_then(action));
        match known {
            // The first listener of each kind is the page's; hypridle runs them all anyway.
            Some((timeout, kind)) if idle.time(kind).is_none() => {
                *idle.timeout(kind) = Some(timeout);
                let rest: Vec<String> =
                    block.lines.iter().filter(|l| !(depth_one(l) && key(l) == Some("timeout"))).cloned().collect();
                if rest != kind.lines() {
                    idle.own.listeners[kind as usize] = Some(rest);
                }
            }
            _ => idle.own.blocks.push(block.text()),
        }
    }
    idle
}

/// Lituus's hypridle.conf for these settings, with what the file had of its own (`Idle::own`).
/// Lituus's dim lowers the backlight (brightnessctl), so it's written only when the computer has
/// one, or when the file dims its own way.
pub fn write(idle: &Idle, backlight: bool) -> String {
    let own = &idle.own;
    let mut out = format!("{HEADER}\n\n");
    for line in &own.top {
        out.push_str(line);
        out.push('\n');
    }
    if !own.top.is_empty() {
        out.push('\n');
    }
    out.push_str("general {\n");
    // The file's own lock_cmd as long as it starts the lock screen chosen; else Lituus's, if one
    // is chosen. Without either, none: nothing would lock.
    let lock = match &own.lock_cmd {
        Some(cmd) if locker_in(cmd) == idle.locker => Some(cmd.clone()),
        _ if LOCKERS.contains(&idle.locker.as_str()) => Some(lock_cmd(&idle.locker)),
        _ => None,
    };
    if let Some(cmd) = lock {
        out.push_str(&format!("    lock_cmd = {cmd}\n"));
    }
    // The file's own before_sleep_cmd, locking first when that's turned on here.
    let before = match &own.before_sleep_cmd {
        Some(cmd) if (action(&cmd.replace("##", "#")) == Some(Action::Lock)) == idle.lock_before_sleep => {
            Some(cmd.clone())
        }
        Some(cmd) if idle.lock_before_sleep => Some(format!("{LOCK_SESSION}; {cmd}")),
        Some(cmd) => cmd.strip_prefix(&format!("{LOCK_SESSION}; ")).map(str::to_owned),
        None => idle.lock_before_sleep.then(|| LOCK_SESSION.to_owned()),
    };
    if let Some(cmd) = before {
        out.push_str(&format!("    before_sleep_cmd = {cmd}\n"));
    }
    // Lituus's after_sleep_cmd (the screens on again), unless the file has its own.
    if !own.general.iter().any(|l| depth_one(l) && key(l) == Some("after_sleep_cmd")) {
        out.push_str(&format!("    {AFTER_SLEEP}\n"));
    }
    for line in &own.general {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("}\n");
    for kind in Action::ALL {
        let Some(t) = idle.time(kind) else { continue };
        let lines = own.listeners[kind as usize].clone();
        if kind == Action::Dim && !backlight && lines.is_none() {
            continue;
        }
        out.push_str(&format!("\nlistener {{\n    timeout = {t}\n"));
        for line in lines.unwrap_or_else(|| kind.lines()) {
            out.push_str(&line);
            out.push('\n');
        }
        out.push_str("}\n");
    }
    for block in &own.blocks {
        out.push('\n');
        out.push_str(block);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ML4W's hypridle.conf, as the owner has it.
    const ML4W: &str = "# Hypridle
general {
    lock_cmd = pidof hyprlock || hyprlock       # avoid starting multiple hyprlock instances.
    before_sleep_cmd = loginctl lock-session    # lock before suspend.
    after_sleep_cmd = hyprctl dispatch dpms on  # to avoid having to press a key twice to turn on the display.
}

# Screenlock
listener {
    timeout = 600                                 # in seconds
    on-timeout = loginctl lock-session            # command to run when timeout has passed
    # on-resume = notify-send \"Welcome back!\"   # command to run when activity is detected after timeout has fired.
}

# dpms
listener {
    timeout = 660                                 # in seconds
    on-timeout = hyprctl dispatch dpms off        # screen off when timeout has passed
    on-resume = hyprctl dispatch dpms on          # screen on when activity is detected after timeout has fired.
}

# Suspend
listener {
    timeout = 1800                                # in seconds
    on-timeout = systemctl suspend                # command to run when timeout has passed
}
";

    #[test]
    fn the_dotfiles_file_is_read() {
        let idle = parse(ML4W);
        assert_eq!(idle.dim, None);
        assert_eq!(idle.lock, Some(600));
        assert_eq!(idle.screens_off, Some(660));
        assert_eq!(idle.suspend, Some(1800));
        assert!(idle.lock_before_sleep);
        assert_eq!(idle.locker, "hyprlock");
    }

    #[test]
    fn lituus_writes_what_it_reads_back() {
        let idle = Idle {
            dim: Some(300),
            lock: Some(600),
            screens_off: Some(900),
            suspend: None,
            lock_before_sleep: true,
            locker: "hyprlock".into(),
            own: Own::default(),
        };
        let text = write(&idle, true);
        assert!(text.starts_with(HEADER) && HEADER.starts_with(MARK));
        assert_eq!(parse(&text), idle);
        // Without a backlight there's nothing to dim.
        assert_eq!(parse(&write(&idle, false)).dim, None);
        // Never suspending writes no listener for it.
        assert!(!text.contains("systemctl suspend"));
    }

    #[test]
    fn unknown_listeners_and_nested_blocks_are_kept_but_not_shown() {
        let text = "listener {\n timeout = 60\n on-timeout = notify-send hi\n}\nlistener {\n timeout = 120\n inner {\n timeout = 5\n }\n on-timeout = loginctl lock-session\n}\n";
        let idle = parse(text);
        assert_eq!(idle.lock, Some(120));
        assert_eq!((idle.dim, idle.screens_off, idle.suspend), (None, None, None));
        let written = write(&idle, true);
        assert!(written.contains("listener {\n    timeout = 60\n    on-timeout = notify-send hi\n}\n"), "{written}");
        assert!(written.contains("    inner {\n        timeout = 5\n    }\n"), "{written}");
        // A command with an escaped # keeps it.
        let text = "general {\n lock_cmd = swaylock -c ##000000\n}\n";
        assert_eq!(parse(text).locker, "swaylock");
        assert!(write(&parse(text), false).contains("lock_cmd = swaylock -c ##000000\n"));
    }

    /// Someone's own file, taken over: what each listener runs, the lines Lituus doesn't know,
    /// general's other options and the listeners it doesn't recognise all stay; hibernating isn't
    /// turned into suspending (R7-5).
    const OWN: &str = "$lock = hyprlock --grace 5
general {
    lock_cmd = pidof hyprlock || $lock
    before_sleep_cmd = playerctl pause
    after_sleep_cmd = hyprctl dispatch dpms on && brightnessctl -r
    ignore_dbus_inhibit = true
    inhibit_sleep = 3
}

listener {
    timeout = 150
    on-timeout = brightnessctl -s set 30
    on-resume = brightnessctl -r
}

listener {
    timeout = 160
    on-timeout = brightnessctl -sd rgb:kbd_backlight set 0
    on-resume = brightnessctl -rd rgb:kbd_backlight
}

listener {
    timeout = 300
    on-timeout = loginctl lock-session
    on-resume = notify-send \"Welcome back\"
    ignore_inhibit = false
}

listener {
    timeout = 1800
    on-timeout = systemctl hibernate
}
";

    #[test]
    fn a_taken_over_file_keeps_what_it_does() {
        let mine = parse(OWN);
        assert_eq!((mine.dim, mine.lock, mine.suspend), (Some(150), Some(300), Some(1800)));
        assert_eq!(mine.sleep_label(), "Hibernate");
        assert!(!mine.lock_before_sleep);
        let text = write(&mine, true);
        for kept in [
            "$lock = hyprlock --grace 5\n",
            "    lock_cmd = pidof hyprlock || $lock\n",
            "    before_sleep_cmd = playerctl pause\n",
            "    after_sleep_cmd = hyprctl dispatch dpms on && brightnessctl -r\n",
            "    ignore_dbus_inhibit = true\n    inhibit_sleep = 3\n",
            "    timeout = 150\n    on-timeout = brightnessctl -s set 30\n",
            "    timeout = 160\n    on-timeout = brightnessctl -sd rgb:kbd_backlight set 0\n",
            "    on-resume = notify-send \"Welcome back\"\n    ignore_inhibit = false\n",
            "    timeout = 1800\n    on-timeout = systemctl hibernate\n",
        ] {
            assert!(text.contains(kept), "{kept:?} in {text}");
        }
        assert!(!text.contains("systemctl suspend") && !text.contains("set 10%"), "{text}");
        assert_eq!(text.matches("after_sleep_cmd").count(), 1, "{text}");
        // Read back, it's the same; a time changed on the page keeps the command.
        let again = parse(&text);
        assert_eq!(again, mine);
        let later = parse(&write(&Idle { suspend: Some(3600), ..again }, true));
        assert_eq!((later.suspend, later.sleep_label()), (Some(3600), "Hibernate"));
        // Locking before sleep is added to the file's own command, and taken off again.
        let locking = write(&Idle { lock_before_sleep: true, ..mine.clone() }, true);
        assert!(locking.contains("before_sleep_cmd = loginctl lock-session; playerctl pause\n"), "{locking}");
        let unlocking = write(&Idle { lock_before_sleep: false, ..parse(&locking) }, true);
        assert!(unlocking.contains("before_sleep_cmd = playerctl pause\n"), "{unlocking}");
        // Another lock screen chosen on the page: Lituus's lock_cmd for it.
        let sway = write(&Idle { locker: "swaylock".into(), ..mine }, true);
        assert!(sway.contains("lock_cmd = pidof swaylock || swaylock\n"), "{sway}");
        assert_eq!(
            parse("listener {\n timeout = 9\n on-timeout = systemctl suspend-then-hibernate\n}\n").sleep_label(),
            "Suspend, then hibernate"
        );
    }

    /// Without a lock screen nothing is written that would lock (R8-4); a lock_cmd of the user's
    /// own that Lituus doesn't know is theirs to judge.
    #[test]
    fn without_a_lock_screen_nothing_locks() {
        let idle = Idle { lock: Some(300), lock_before_sleep: true, locker: "hyprlock".into(), ..Idle::default() };
        let text = write(&idle.clone().without_lock(), true);
        assert!(!text.contains("lock_cmd") && !text.contains("lock-session"), "{text}");
        assert!(!idle.own_locker());
        let waylock = parse("general {\n lock_cmd = waylock -fork-on-lock\n}\n");
        assert!(waylock.own_locker());
        assert_eq!(waylock.locker, "");
        assert!(write(&waylock, false).contains("lock_cmd = waylock -fork-on-lock\n"));
        // A lock_cmd that starts a lock screen Lituus knows isn't one of the user's own.
        assert!(!parse("general {\n lock_cmd = hyprlock --grace 5\n}\n").own_locker());
    }
}
