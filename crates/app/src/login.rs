//! Settings › General's Start at login (M16, D-102), and Set up…'s step for it: the line that
//! starts Lituus in the background as Hyprland starts, written into a part of Lituus's own file
//! ("General"), never into the user's config. Where the user's own config starts Lituus already,
//! the switch is on and says where; Lituus doesn't take that line out, the user does.

use std::path::{Path, PathBuf};

use lituus_hypr::{ConfigFile, Hyprland};

use crate::{MainWindow, StartAtLogin, update};

/// What Start at login found, read off the UI thread (the user's config, every file it loads).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Login {
    /// Hyprland runs: without it there's nothing to start Lituus with.
    pub running: bool,
    /// Hyprland's config loads Lituus's file: without that, a line there is never read.
    pub loaded: bool,
    /// Lituus's own file starts it (its General part).
    pub own: bool,
    /// Where the user's own config starts Lituus: the file and line.
    pub theirs: Option<(PathBuf, usize)>,
    pub lua: bool,
    /// Lituus's file, as the note names it ("~/.config/hypr/lituus.lua").
    pub file: String,
    /// The config's folder, to name the user's file from it ("hyprland.conf, line 42").
    pub dir: PathBuf,
    /// Turning it on or off failed: said under the switch.
    pub error: Option<String>,
    /// In the Flatpak, which can't reach Hyprland's config.
    pub flatpak: bool,
}

impl Login {
    /// Lituus starts at login, by its own line or the user's.
    pub fn on(&self) -> bool {
        self.own || self.theirs.is_some()
    }
}

/// Reads it all: the user's config and Lituus's file.
pub(crate) fn read() -> Login {
    let running = Hyprland::from_env().is_ok();
    let file = crate::setup::file();
    let config = lituus_hypr::read_binds(&file.dir, file.lua);
    Login {
        running,
        loaded: file.loaded_in(&config).is_some(),
        own: file.starts_at_login(),
        theirs: file.started_in(&config),
        lua: file.lua,
        file: crate::setup::shorten_home(&file.path().display().to_string(), &crate::setup::home()),
        dir: file.dir.clone(),
        error: None,
        flatpak: crate::openconnect::in_flatpak(),
    }
}

/// The switch, the line and the note under it.
pub(crate) fn view(login: &Login) -> StartAtLogin {
    // Lituus's line, unless it has nothing to do with it: no Hyprland, or the user's own line only.
    let line = if login.flatpak || !login.running || (!login.own && login.theirs.is_some()) {
        String::new()
    } else {
        lituus_hypr::start_line(&lituus_hypr::background_command(crate::setup::command()), login.lua)
    };
    let theirs = login.theirs.as_ref().map(|at| crate::setup::lines_named(&login.dir, std::slice::from_ref(at)));
    let (enabled, note, needs_setup) = if let Some(error) = &login.error {
        (login.running, error.clone(), false)
    } else if login.flatpak {
        // The sandbox can't reach Hyprland's config: the line goes in the user's own.
        let line = lituus_hypr::start_line(&lituus_hypr::background_command(crate::setup::command()), login.lua);
        (false, format!("The Flatpak can't write Hyprland's config: add {line} to yours."), false)
    } else if !login.running {
        (false, "With Hyprland: it isn't running.".to_owned(), false)
    } else if let (false, Some(at)) = (login.own, &theirs) {
        // Theirs only: Lituus doesn't edit the user's config, so the switch stays on.
        (false, format!("Your config starts Lituus: {at}. To turn it off, take that line out."), false)
    } else if !login.loaded && !login.own {
        (false, "Hyprland doesn't load Lituus's file yet, so a line there wouldn't be read.".to_owned(), true)
    } else {
        let mut note = format!("In Lituus's file, {}", login.file);
        if let Some(at) = &theirs {
            note.push_str(&format!(". Your config starts it too: {at}"));
        }
        (true, note, false)
    };
    StartAtLogin { on: login.on(), enabled, line: line.into(), note: note.into(), needs_setup }
}

/// Reads it again off the UI thread (Settings opened, Set up… done, the switch turned), and
/// shows it.
pub(crate) fn refresh(weak: &slint::Weak<MainWindow>) {
    refresh_then(weak, None);
}

/// `refresh`, with what went wrong before it, if anything, said under the switch.
fn refresh_then(weak: &slint::Weak<MainWindow>, error: Option<String>) {
    let weak = weak.clone();
    std::thread::spawn(move || {
        let login = Login { error, ..read() };
        let w = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| update(&w, |app| app.login = login));
    });
}

/// The switch: Lituus's own line on or off, written off the UI thread.
pub(crate) fn toggle(weak: &slint::Weak<MainWindow>) {
    let on = crate::APP.with(|app| !app.borrow().login.own);
    let weak = weak.clone();
    std::thread::spawn(move || {
        let error = set(on).err();
        refresh_then(&weak, error);
    });
}

/// Lituus's line starts another Lituus than this one (the AppImage was moved, the tarball
/// unpacked elsewhere, or it was put on PATH since): written again for this one, so the next
/// login starts one that's there, as Power's lid bind is (`power::rewrite_stale_binds`). Whether
/// it was written.
pub(crate) fn rewrite_stale(file: &ConfigFile, lituus: &str) -> bool {
    file.start_command().is_some_and(|command| command != lituus_hypr::background_command(lituus))
        && file.set_start_at_login(lituus, true).is_ok()
}

/// Turns Lituus's own line on or off. The user's own line isn't touched.
pub(crate) fn set(on: bool) -> Result<(), String> {
    set_in(&crate::setup::file(), crate::setup::command(), on)
}

fn set_in(file: &ConfigFile, lituus: &str, on: bool) -> Result<(), String> {
    file.set_start_at_login(lituus, on).map_err(|e| {
        let name = file.path().file_name().map(Path::new).map(|p| p.display().to_string()).unwrap_or_default();
        format!("Couldn't write {name}: {e}.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login() -> Login {
        Login {
            running: true,
            loaded: true,
            lua: false,
            file: "~/.config/hypr/lituus.conf".into(),
            dir: PathBuf::from("/home/me/.config/hypr"),
            ..Login::default()
        }
    }

    #[test]
    fn the_switch_and_its_note() {
        // Off, and Lituus's file loaded: the switch works and names the file.
        let v = view(&login());
        assert!(!v.on && v.enabled && !v.needs_setup, "{v:?}");
        assert_eq!(v.note, "In Lituus's file, ~/.config/hypr/lituus.conf");
        assert!(v.line.starts_with("exec-once = ") && v.line.ends_with(" --background"), "{}", v.line);

        // The user's config starts it: on, greyed out, and where.
        let theirs = Login { theirs: Some(("/home/me/.config/hypr/hyprland.conf".into(), 42)), ..login() };
        let v = view(&theirs);
        assert!(v.on && !v.enabled && v.line.is_empty(), "{v:?}");
        assert_eq!(v.note, "Your config starts Lituus: hyprland.conf, line 42. To turn it off, take that line out.");

        // Both: Lituus's own can still be turned off.
        let v = view(&Login { own: true, ..theirs });
        assert!(v.on && v.enabled, "{v:?}");
        assert!(v.note.ends_with("Your config starts it too: hyprland.conf, line 42"), "{}", v.note);

        // Not loaded: Set up… first.
        let v = view(&Login { loaded: false, ..login() });
        assert!(!v.enabled && v.needs_setup, "{v:?}");

        // No Hyprland: nothing to start it with.
        let v = view(&Login { running: false, ..login() });
        assert!(!v.enabled && !v.needs_setup && v.line.is_empty(), "{v:?}");

        // The Flatpak: the line to add by hand.
        let v = view(&Login { flatpak: true, running: false, ..login() });
        assert!(
            !v.enabled
                && v.line.is_empty()
                && v.note.starts_with("The Flatpak can't write Hyprland's config: add exec-once = "),
            "{v:?}"
        );

        // Lua.
        let v = view(&Login { lua: true, ..login() });
        assert!(v.line.starts_with("hl.on(\"hyprland.start\", function() hl.exec_cmd("), "{}", v.line);
    }

    #[test]
    fn set_writes_and_takes_out_lituus_own_line() {
        let dir = std::env::temp_dir().join(format!("lituus-login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = ConfigFile::new(&dir, false);
        set_in(&file, "lituus", true).unwrap();
        assert_eq!(file.start_command().as_deref(), Some("lituus --background"));
        assert!(!rewrite_stale(&file, "lituus"), "already this one");
        assert!(rewrite_stale(&file, "/opt/Lituus.AppImage"));
        assert_eq!(file.start_command().as_deref(), Some("/opt/Lituus.AppImage --background"));
        set_in(&file, "lituus", false).unwrap();
        assert!(!file.starts_at_login());
        assert!(!rewrite_stale(&file, "lituus"), "off stays off");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
