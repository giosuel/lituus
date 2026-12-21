//! Set up… (D-44; the whole setup in one go since K6): the changes Lituus makes once to files of
//! the user's, after asking, each kept as a .bak first. The line loading Lituus's file at the end
//! of the user's Hyprland config (Hyprland then reads its config again), and hypridle.conf taken
//! over for the Power page. The pages that need a step not done show Set up….

use std::path::{Path, PathBuf};

use lituus_hypr::parts::{self, Carried};
use lituus_hypr::{ConfigFile, Hyprland, config_dir, reads_lua};
use slint::{ComponentHandle, Model};

use crate::{CarriedNote, CarriedNotes, MainWindow, Setup, SetupStep, model, update};

pub fn connect(window: &MainWindow) {
    let weak = window.as_weak();
    window.global::<Setup>().on_open(move || open(&weak));
    let weak = window.as_weak();
    window.global::<Setup>().on_toggle(move |id| toggle(&weak, &id));
    let weak = window.as_weak();
    window.global::<Setup>().on_confirm(move || confirm(&weak));
    let weak = window.as_weak();
    window.global::<Setup>().on_dismiss_carried(move |field| {
        if let Some(window) = weak.upgrade() {
            dismiss_carried(&window, &field);
        }
    });
}

/// Lua or hyprlang as the Hyprland running reads its config, as every page decides.
pub(crate) fn file() -> ConfigFile {
    let version = Hyprland::from_env().and_then(|h| h.version()).ok();
    ConfigFile::new(config_dir(), reads_lua(version.as_ref(), &config_dir()))
}

/// How the binds Lituus writes start it (the lid's `lituus --lid`, Accessibility's keys, Start
/// at login): `lituus` when that's this Lituus on Hyprland's PATH; otherwise its own path, which
/// is the AppImage file or the binary wherever it was unpacked; `flatpak run` in the Flatpak.
/// Found once per run.
///
/// The PATH is Hyprland's, which runs the binds, never this process's: a Lituus started from a
/// terminal has what the shell's rc file adds (`~/.local/bin`, where the install script puts
/// it), and a Hyprland started by a display manager doesn't, so `lituus` there finds nothing.
/// When Hyprland's can't be read (no Hyprland here, or its environment isn't readable), the
/// full path, which works with any PATH.
pub(crate) fn command() -> &'static str {
    static COMMAND: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    COMMAND.get_or_init(|| {
        command_for(
            std::env::var_os("FLATPAK_ID").is_some(),
            std::env::var_os("APPIMAGE").map(PathBuf::from),
            std::env::current_exe().ok(),
            on_path(Hyprland::from_env().ok().and_then(|h| h.started_with("PATH"))),
        )
    })
}

/// The `lituus` a PATH finds, if any.
fn on_path(path: Option<std::ffi::OsString>) -> Option<PathBuf> {
    std::env::split_paths(&path?).map(|d| d.join("lituus")).find(|p| p.is_file())
}

fn command_for(flatpak: bool, appimage: Option<PathBuf>, exe: Option<PathBuf>, on_path: Option<PathBuf>) -> String {
    if flatpak {
        return "flatpak run ch.giosuel.Lituus".into();
    }
    // Linux calls a binary replaced while it runs (by a package upgrade) "… (deleted)".
    let exe = exe.map(|e| match e.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(s) => PathBuf::from(s),
        None => e,
    });
    let Some(own) = appimage.or(exe) else { return "lituus".into() };
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    if on_path.is_some_and(|p| real(&p) == real(&own)) {
        return "lituus".into();
    }
    shell_word(&own.to_string_lossy())
}

/// A path as one word for the shell that runs Hyprland's `exec`: as it is when it's plain.
fn shell_word(text: &str) -> String {
    if !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+,:@%".contains(c)) {
        text.to_owned()
    } else {
        lituus_system::terminal::quote(text)
    }
}

/// Hyprland runs and its config doesn't load Lituus's file: what pages write there is lost when
/// it restarts.
pub(crate) fn not_loaded() -> bool {
    Hyprland::from_env().is_ok() && !file().loaded()
}

/// Loading Lituus's file brings Accessibility's keys: said before, so they're no surprise (D-115,
/// S-416).
const KEYS_BROUGHT: &str = "It brings three keys of Lituus's: Super = and Super - zoom, Super Alt S turns the screen \
                            reader on and off. Turn each off on Accessibility.";

/// The steps as they are now: Hyprland's line, and hypridle.conf when there's one.
fn steps() -> Vec<SetupStep> {
    let file = file();
    let main = shorten_home(&file.main_path().display().to_string(), &home());
    let backup = file.backup_path().file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (comment, line) = file.load_lines();
    let loaded = file.loaded();
    let exists = file.main_path().exists();
    let text = if loaded {
        format!("{main} loads Lituus's file.")
    } else if !exists {
        // Nothing for Lituus to add it to (U1-4): where the line goes instead.
        format!(
            "There's no config at {main} for Lituus to add it to. If yours is somewhere else, copy this line to its end. {KEYS_BROUGHT}"
        )
    } else {
        format!(
            "Added at the end of {main}, after your own settings and shortcuts, so Lituus's come last. Your file is kept as {backup}; Hyprland reads its config again after. {KEYS_BROUGHT}"
        )
    };
    let mut steps = vec![SetupStep {
        id: "hyprland".into(),
        title: "Hyprland loads Lituus's settings".into(),
        text: text.into(),
        comment: comment.into(),
        line: line.into(),
        done: loaded,
        chosen: !loaded && exists,
        waits: false,
    }];
    if let Some(needed) = crate::power::idle_needs_takeover() {
        let backup = crate::power::idle_backup().file_name().unwrap_or_default().to_string_lossy().into_owned();
        steps.push(SetupStep {
            id: "hypridle".into(),
            title: "Lituus manages hypridle.conf".into(),
            text: if needed {
                format!(
                    "For the Power page's idle times and lock screen: Lituus writes its own, which does what yours does. Yours is kept as {backup}."
                )
            } else {
                "The Power page's idle times and lock screen are Lituus's to change.".to_owned()
            }
            .into(),
            done: !needed,
            chosen: needed,
            ..SetupStep::default()
        });
    }
    steps.push(login_step(&file));
    with_waits(steps)
}

/// Start Lituus when you log in (M16, D-102): the line in Lituus's own file, on by default.
fn login_step(file: &ConfigFile) -> SetupStep {
    let config = lituus_hypr::read_binds(&file.dir, file.lua);
    let theirs = file.started_in(&config);
    let done = file.starts_at_login() || theirs.is_some();
    let text = match (&theirs, file.starts_at_login()) {
        (_, true) => "Lituus starts in the background when you log in. Turn it off in Settings › General.".to_owned(),
        (Some(at), false) => {
            format!("Your config starts Lituus: {}.", lines_named(&file.dir, std::slice::from_ref(at)))
        }
        (None, false) => "In the background, so the tray icon, the quick popup and the wallpaper slideshow are there from the start. One line in Lituus's own file; turn it off again in Settings › General.".to_owned(),
    };
    let own = shorten_home(&file.path().display().to_string(), &home());
    SetupStep {
        id: "login".into(),
        title: "Start Lituus when you log in".into(),
        text: text.into(),
        comment: format!("{} {own}", if file.lua { "--" } else { "#" }).into(),
        line: lituus_hypr::start_line(&lituus_hypr::background_command(command()), file.lua).into(),
        done,
        chosen: !done,
        waits: false,
    }
}

/// Start at login waits for Hyprland's load line: its line goes into Lituus's file, which is read
/// only once Hyprland loads it.
fn with_waits(steps: Vec<SetupStep>) -> Vec<SetupStep> {
    let unloaded = steps.iter().any(|s| s.id == "hyprland" && !s.done && !s.chosen);
    steps.into_iter().map(|s| if s.id == "login" { SetupStep { waits: unloaded && !s.done, ..s } } else { s }).collect()
}

fn show_steps(setup: &Setup<'_>, steps: Vec<SetupStep>) {
    setup.set_ready(ready(&steps));
    setup.set_steps(model(steps));
}

/// Some step is chosen, not done, and not waiting for another.
fn ready(steps: &[SetupStep]) -> bool {
    steps.iter().any(|s| s.chosen && !s.done && !s.waits)
}

fn open(weak: &slint::Weak<MainWindow>) {
    let weak = weak.clone();
    std::thread::spawn(move || {
        let steps = steps();
        let _ = weak.upgrade_in_event_loop(move |window| {
            let setup = window.global::<Setup>();
            show_steps(&setup, steps);
            setup.set_error("".into());
            setup.set_working(false);
            setup.set_shown(true);
        });
    });
}

/// A step's switch.
fn toggle(weak: &slint::Weak<MainWindow>, id: &str) {
    let Some(window) = weak.upgrade() else { return };
    let setup = window.global::<Setup>();
    let steps: Vec<SetupStep> = setup
        .get_steps()
        .iter()
        .map(|s| if s.id == id && !s.done && !s.waits { SetupStep { chosen: !s.chosen, ..s } } else { s })
        .collect();
    show_steps(&setup, with_waits(steps));
}

/// Set up: the chosen steps, Hyprland's first. What failed is said in the dialog, which stays open
/// with the steps done ticked; when all went well, it closes.
fn confirm(weak: &slint::Weak<MainWindow>) {
    let Some(window) = weak.upgrade() else { return };
    let setup = window.global::<Setup>();
    let chosen: Vec<String> =
        setup.get_steps().iter().filter(|s| s.chosen && !s.done && !s.waits).map(|s| s.id.to_string()).collect();
    setup.set_working(true);
    setup.set_error("".into());
    let weak = weak.clone();
    std::thread::spawn(move || {
        let mut errors = Vec::new();
        if chosen.iter().any(|c| c == "hyprland")
            && let Err(e) = add_load_line()
        {
            errors.push(e);
        }
        // After the load line: Lituus's file is read from then on.
        if chosen.iter().any(|c| c == "login")
            && let Err(e) = crate::login::set(true)
        {
            errors.push(e);
        }
        let idle = chosen.iter().any(|c| c == "hypridle");
        let w = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| {
            update(&w, |app| {
                if idle && let Err(e) = crate::power::take_over_idle(&mut app.power) {
                    errors.push(e);
                }
                crate::power::read_files(&mut app.power, &crate::config::load(&crate::config::path()));
                app.appearance.reread = true;
                // Accessibility writes its keys once Lituus's file is loaded (T-153), and its
                // banner goes.
                app.access.reread = true;
            });
            crate::input::refresh(&w);
            crate::displays::refresh(&w);
            crate::shortcuts::refresh(&w);
            crate::login::refresh(&w);
            let w2 = w.clone();
            std::thread::spawn(move || {
                let steps = steps();
                let _ = w2.upgrade_in_event_loop(move |window| {
                    let setup = window.global::<Setup>();
                    setup.set_working(false);
                    if errors.is_empty() {
                        setup.set_shown(false);
                    } else {
                        setup.set_error(errors.join(" ").into());
                    }
                    show_steps(&setup, steps);
                });
            });
        });
    });
}

/// The line at the end of the user's Hyprland config, and Hyprland reading it again. If Hyprland
/// then can't read the config (a hyprland.lua that ends in `return`, R2-4), the line is taken
/// back, Hyprland reads it again as it was, and what it said is said.
fn add_load_line() -> Result<(), String> {
    let file = file();
    let main = shorten_home(&file.main_path().display().to_string(), &home());
    let hyprland = Hyprland::from_env();
    // Errors there already aren't the line's.
    let before = hyprland.as_ref().ok().and_then(|h| h.config_errors().ok()).unwrap_or_default();
    // Added once: after a reload that failed, Set up only reloads again.
    let added = if file.loaded() { None } else { Some(file.add_load_line()) };
    let backup = added.transpose().map_err(|e| format!("Couldn't add it to {main}: {e}."))?;
    let reloaded = hyprland.and_then(|h| h.request("reload").map(|_| h)).map_err(|e| {
        format!("Added to {main}, but Hyprland didn't reload: {e}. It loads Lituus's file the next time it starts.")
    })?;
    let new: Vec<String> =
        reloaded.config_errors().unwrap_or_default().into_iter().filter(|e| !before.contains(e)).collect();
    if new.is_empty() {
        return Ok(());
    }
    let said = new.join(" ");
    let Some(backup) = backup else {
        return Err(format!("Hyprland reports an error in its config: {said}"));
    };
    match file.take_back_load_line(&backup) {
        Ok(true) => {
            let _ = reloaded.request("reload");
            Err(format!(
                "Hyprland couldn't read {main} with Lituus's line at its end, so Lituus took the line out again. Hyprland said: {said}"
            ))
        }
        _ => Err(format!(
            "Hyprland couldn't read {main} with Lituus's line at its end: {said} Your config as it was is in {}.",
            shorten_home(&backup.display().to_string(), &home())
        )),
    }
}

/// Hyprland read its config again (`configreloaded`), or Lituus just found it: the errors it
/// reports in Lituus's file, each on the page whose part has its line, in that page's notice
/// about Lituus's file. Hyprland reads a page's save by itself, so this is where the page learns
/// that Hyprland couldn't (R2-4). A notice that said so goes once the part reads.
pub(crate) fn config_reloaded(weak: &slint::Weak<MainWindow>) {
    let Ok(errors) = Hyprland::from_env().and_then(|h| h.config_errors()) else { return };
    let file = file();
    let text = std::fs::read_to_string(file.path()).unwrap_or_default();
    let found = parts::errors_by_page(&errors, &file.path(), &text);
    let _ = weak.upgrade_in_event_loop(move |window| show_errors(&window, &found));
}

thread_local! {
    /// The pages whose notice says Hyprland couldn't read their part (`config_reloaded`).
    static ERROR_SHOWN: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Hyprland's errors in Lituus's file (`parts::errors_by_page`) on their pages.
fn show_errors(window: &MainWindow, found: &[(Option<String>, String)]) {
    let setup = window.global::<Setup>();
    let mut notes = setup.get_carried();
    ERROR_SHOWN.with(|shown| {
        let mut shown = shown.borrow_mut();
        for (page, field) in PARTS {
            let errors: Vec<&str> =
                found.iter().filter(|(p, _)| p.as_deref() == Some(page)).map(|(_, e)| e.as_str()).collect();
            if !errors.is_empty() {
                // "line 12: expected a dispatcher", without a full stop of its own.
                let said: Vec<&str> = errors.iter().map(|e| e.trim_end_matches('.')).collect();
                let text = format!(
                    "Hyprland reports an error in this page's part of Lituus's file, {}. A change here writes the part again.",
                    said.join("; ")
                );
                set_note(&mut notes, field, CarriedNote { tone: "warn".into(), text: text.into() });
                if !shown.contains(&field) {
                    shown.push(field);
                }
            } else if let Some(i) = shown.iter().position(|f| *f == field) {
                shown.remove(i);
                set_note(&mut notes, field, CarriedNote::default());
            }
        }
    });
    setup.set_carried(notes);
}

// ---- moving to hyprland.lua --------------------------------------------------------------------

/// The pages with a part in Lituus's file, and where each one's notice is (CarriedNotes).
const PARTS: [(&str, &str); 6] = [
    (parts::DISPLAYS, "displays"),
    (parts::INPUT, "input"),
    (parts::shortcuts::SECTION, "shortcuts"),
    (parts::power::SECTION, "power"),
    (parts::cursor::SECTION, "look"),
    (parts::access::SECTION, "access"),
];

/// Hyprland moved from hyprland.conf to hyprland.lua (0.55 and later, R2-4): lituus.conf comes
/// over to lituus.lua (`parts::carry_over`), and each page whose part it was says so. Only once
/// Hyprland says which version it is: a hyprland.lua written ahead of an upgrade isn't read yet.
/// Before the pages read their parts.
pub(crate) fn carry_over(window: &MainWindow) {
    let Ok(version) = Hyprland::from_env().and_then(|h| h.version()) else { return };
    let dir = config_dir();
    if !reads_lua(Some(&version), &dir) {
        return;
    }
    if let Some(carried) = parts::carry_over(&dir, command()) {
        window.global::<Setup>().set_carried(notes(&carried));
    }
}

/// What each page says about it, on the page whose part it was.
fn notes(carried: &Carried) -> CarriedNotes {
    let mut notes = CarriedNotes::default();
    for (page, field) in PARTS {
        let note = if let Some(e) = &carried.error {
            CarriedNote {
                tone: "warn".into(),
                text: format!(
                    "Hyprland now reads hyprland.lua, and Lituus couldn't carry its settings over from lituus.conf. {e}"
                )
                .into(),
            }
        } else if carried.kept.iter().any(|k| k == page) {
            CarriedNote {
                tone: "warn".into(),
                text: "Hyprland now reads hyprland.lua, so this page's settings in lituus.conf no longer apply, and Lituus couldn't carry them over to lituus.lua: lituus.conf has lines in them Lituus didn't write. They stay in lituus.conf; set them again here."
                    .into(),
            }
        } else if let Some((_, left)) = carried.without.iter().find(|(p, _)| p == page) {
            let kept = match &carried.backup {
                Some(b) => format!(" lituus.conf is kept as {}.", b.file_name().unwrap_or_default().to_string_lossy()),
                None => String::new(),
            };
            CarriedNote {
                tone: "warn".into(),
                text: format!(
                    "Hyprland now reads hyprland.lua: this page's settings came over from lituus.conf to lituus.lua, except what Hyprland's Lua has no form for, so your config's own shortcuts on those keys apply again: {}. Set them again here.{kept}",
                    left.join("; ")
                )
                .into(),
            }
        } else if carried.done.iter().any(|d| d == page) {
            let kept = match &carried.backup {
                Some(b) => format!(" lituus.conf is kept as {}.", b.file_name().unwrap_or_default().to_string_lossy()),
                None => String::new(),
            };
            CarriedNote {
                tone: "info".into(),
                text: format!("Hyprland now reads hyprland.lua: this page's settings came over from lituus.conf to lituus.lua.{kept}").into(),
            }
        } else {
            continue;
        };
        set_note(&mut notes, field, note);
    }
    notes
}

fn set_note(notes: &mut CarriedNotes, field: &str, note: CarriedNote) {
    match field {
        "displays" => notes.displays = note,
        "input" => notes.input = note,
        "shortcuts" => notes.shortcuts = note,
        "power" => notes.power = note,
        "look" => notes.look = note,
        _ => notes.access = note,
    }
}

/// A page's notice about it, closed: it's said once.
fn dismiss_carried(window: &MainWindow, field: &str) {
    let setup = window.global::<Setup>();
    let mut notes = setup.get_carried();
    set_note(&mut notes, field, CarriedNote::default());
    setup.set_carried(notes);
}

/// Lines of the user's config, for a notice: "monitors.lua, line 4", named from the config's
/// folder `dir` (or with `~` for one outside it); the first three, and how many more.
pub(crate) fn lines_named(dir: &Path, at: &[(PathBuf, usize)]) -> String {
    let name = |f: &Path| {
        f.strip_prefix(dir)
            .map_or_else(|_| shorten_home(&f.display().to_string(), &home()), |p| p.display().to_string())
    };
    let mut named: Vec<String> = at.iter().take(3).map(|(f, l)| format!("{}, line {l}", name(f))).collect();
    if at.len() > 3 {
        named.push(format!("{} more", at.len() - 3));
    }
    match named.len() {
        0 | 1 => named.concat(),
        n => format!("{} and {}", named[..n - 1].join("; "), named[n - 1]),
    }
}

pub(crate) fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// "/home/me/.config/hypr/hyprland.lua" → "~/.config/hypr/hyprland.lua".
pub(crate) fn shorten_home(path: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => format!("~{rest}"),
        _ => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lituus-setup-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Set up…'s Start at login waits for Hyprland's load line while that one is off, and not
    /// once it's done.
    #[test]
    fn start_at_login_waits_for_the_load_line() {
        let step =
            |id: &str, done: bool, chosen: bool| SetupStep { id: id.into(), done, chosen, ..SetupStep::default() };
        let waits = |hyprland: SetupStep| {
            with_waits(vec![hyprland, step("login", false, true)]).iter().find(|s| s.id == "login").unwrap().waits
        };
        assert!(!waits(step("hyprland", false, true)));
        assert!(waits(step("hyprland", false, false)));
        assert!(!waits(step("hyprland", true, false)));
        // Waiting, it isn't made: Set up has nothing to do.
        let steps = with_waits(vec![step("hyprland", false, false), step("login", false, true)]);
        assert!(!ready(&steps));
    }

    /// Accessibility writes its keys by itself once Lituus's file loads (T-153). With its part
    /// left in lituus.conf (edited by hand), it doesn't: that would count as set again, and
    /// lituus.conf would go to .bak with the user's lines after one notice. The notice stays at
    /// every start until the user sets the page again; only then does lituus.conf go.
    #[test]
    fn a_part_left_in_lituus_conf_isnt_written_over_by_itself() {
        use lituus_hypr::parts::{access, carry_over};
        let d = dir("carry-access");
        let edited = access::part(&access::Settings { zoom: 1.5, ..Default::default() }, false, "lituus")
            + "cursor:no_hardware_cursors = true\n";
        std::fs::write(d.join("lituus.conf"), &edited).unwrap();
        std::fs::write(d.join("hyprland.lua"), "require(\"lituus\")\n").unwrap();
        let file = ConfigFile::new(&d, true);
        for _ in 0..3 {
            let carried = carry_over(&d, "lituus").unwrap();
            assert_eq!(carried.kept, [access::SECTION]);
            assert_eq!(carried.backup, None);
            assert_eq!(notes(&carried).access.tone, "warn");
            // The page's start.
            assert!(!crate::accessibility::write_keys(&file, &crate::accessibility::Choices::default(), "lituus"));
            assert_eq!(file.read_section(access::SECTION), None);
            assert_eq!(std::fs::read_to_string(d.join("lituus.conf")).unwrap(), edited);
        }
        // The user sets the page again: its part is written, and lituus.conf goes.
        let part = crate::accessibility::part(&crate::accessibility::Choices::default(), true, "lituus");
        file.write_section(access::SECTION, &part).unwrap();
        let carried = carry_over(&d, "lituus").unwrap();
        assert!(carried.kept.is_empty());
        assert_eq!(carried.backup, Some(d.join("lituus.conf.bak")));
        assert_eq!(std::fs::read_to_string(d.join("lituus.conf.bak")).unwrap(), edited);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Each page whose part came over says so once, and says where lituus.conf went; a page whose
    /// part stayed in lituus.conf says that, and only it.
    #[test]
    fn the_pages_say_what_came_over() {
        let all = Carried {
            done: PARTS.map(|(page, _)| page.to_owned()).to_vec(),
            backup: Some(PathBuf::from("/c/lituus.conf.bak")),
            ..Carried::default()
        };
        let n = notes(&all);
        assert_eq!(n.displays.tone, "info");
        assert!(n.access.text.ends_with("lituus.conf is kept as lituus.conf.bak."), "{}", n.access.text);
        let some = Carried {
            done: ["Shortcuts", "Power", "Appearance", "Accessibility"].map(str::to_owned).to_vec(),
            kept: vec!["Input".into()],
            ..Carried::default()
        };
        let n = notes(&some);
        assert_eq!(n.input.tone, "warn");
        assert!(n.input.text.contains("They stay in lituus.conf"), "{}", n.input.text);
        assert_eq!(n.displays.text, "");
        assert_eq!(n.shortcuts.tone, "info");
        assert!(!n.shortcuts.text.contains(".bak"), "{}", n.shortcuts.text);
        let left = Carried {
            done: vec!["Shortcuts".into()],
            without: vec![("Shortcuts".into(), vec!["ALT + Tab: cyclenext visible".into()])],
            ..Carried::default()
        };
        let n = notes(&left);
        assert_eq!(n.shortcuts.tone, "warn");
        assert!(n.shortcuts.text.contains("ALT + Tab: cyclenext visible"), "{}", n.shortcuts.text);
    }

    /// An error Hyprland reports in a page's part of Lituus's file is said on that page, and goes
    /// once the part reads; another page's notice stays as it was (R2-4).
    #[test]
    fn hyprlands_errors_in_lituus_file_are_said_on_their_page() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        let carried = Carried { done: vec!["Power".into()], ..Carried::default() };
        window.global::<Setup>().set_carried(notes(&carried));
        let power = window.global::<Setup>().get_carried().power;
        let error = "line 4: attempt to call a nil value (field 'nothing')".to_owned();
        show_errors(&window, &[(Some("Shortcuts".into()), error.clone()), (None, "line 1: x".into())]);
        let n = window.global::<Setup>().get_carried();
        assert_eq!(n.shortcuts.tone, "warn");
        assert_eq!(
            n.shortcuts.text,
            "Hyprland reports an error in this page's part of Lituus's file, line 4: attempt to call a nil value (field 'nothing'). A change here writes the part again."
        );
        assert_eq!(n.power, power);
        assert_eq!(n.displays.text, "");
        // Read without an error: the notice goes, the other stays.
        show_errors(&window, &[]);
        let n = window.global::<Setup>().get_carried();
        assert_eq!(n.shortcuts.text, "");
        assert_eq!(n.power, power);
    }

    #[test]
    fn set_up_does_something_only_with_a_step_chosen_and_not_done() {
        let step = |done, chosen| SetupStep { done, chosen, ..SetupStep::default() };
        assert!(ready(&[step(true, false), step(false, true)]));
        assert!(!ready(&[step(true, true), step(false, false)]));
        assert!(!ready(&[]));
    }

    /// The binds call `lituus` when that's this Lituus, and its own path otherwise (T-195).
    #[test]
    fn the_binds_call_this_lituus() {
        let p = |s: &str| Some(PathBuf::from(s));
        // Installed by a package, or put on PATH by hand.
        assert_eq!(command_for(false, None, p("/usr/bin/lituus"), p("/usr/bin/lituus")), "lituus");
        // Upgraded while it runs.
        assert_eq!(command_for(false, None, p("/usr/bin/lituus (deleted)"), p("/usr/bin/lituus")), "lituus");
        // Unpacked somewhere else, with no lituus on PATH, or another one there.
        assert_eq!(command_for(false, None, p("/opt/lituus/lituus"), None), "/opt/lituus/lituus");
        assert_eq!(command_for(false, None, p("/opt/lituus/lituus"), p("/usr/bin/lituus")), "/opt/lituus/lituus");
        // An AppImage: the file, not the binary inside its mount, and quoted for the shell.
        assert_eq!(
            command_for(false, p("/home/me/Apps/Lituus 0.5.AppImage"), p("/tmp/.mount_Lit/usr/bin/lituus"), None),
            "'/home/me/Apps/Lituus 0.5.AppImage'"
        );
        assert_eq!(
            command_for(
                false,
                p("/home/me/.local/bin/lituus"),
                p("/tmp/.mount_Lit/usr/bin/lituus"),
                p("/home/me/.local/bin/lituus")
            ),
            "lituus"
        );
        assert_eq!(command_for(false, None, p("/home/me/it's/lituus"), None), r"'/home/me/it'\''s/lituus'");
        assert_eq!(command_for(true, None, p("/app/bin/lituus"), None), "flatpak run ch.giosuel.Lituus");
        assert_eq!(command_for(false, None, None, None), "lituus");
    }

    /// `lituus` by name only when Hyprland's PATH finds this Lituus; with no PATH of Hyprland's
    /// to ask, the full path (R4-4).
    #[test]
    fn the_binds_call_lituus_by_name_only_on_hyprlands_path() {
        let d = std::env::temp_dir().join(format!("lituus-on-path-{}", std::process::id()));
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("lituus"), "").unwrap();
        let own = Some(bin.join("lituus"));
        let path = |dirs: &[&Path]| Some(std::env::join_paths(dirs).unwrap());
        assert_eq!(on_path(path(&[Path::new("/nonexistent"), &bin])), own);
        assert_eq!(command_for(false, None, own.clone(), on_path(path(&[&bin]))), "lituus");
        // Not on Hyprland's PATH, or no Hyprland to ask: the full path, whatever this process's
        // own PATH has.
        let full = bin.join("lituus").to_string_lossy().into_owned();
        assert_eq!(command_for(false, None, own.clone(), on_path(path(&[Path::new("/nonexistent")]))), full);
        assert_eq!(command_for(false, None, own, on_path(None)), full);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_home_folder_is_a_tilde() {
        assert_eq!(shorten_home("/home/me/.config/hypr/hyprland.lua", "/home/me"), "~/.config/hypr/hyprland.lua");
        assert_eq!(shorten_home("/home/me/.config/hypr/hyprland.lua", "/home/me/"), "~/.config/hypr/hyprland.lua");
        // Another folder whose name starts the same isn't in it.
        assert_eq!(
            shorten_home("/home/me2/.config/hypr/hyprland.lua", "/home/me"),
            "/home/me2/.config/hypr/hyprland.lua"
        );
        assert_eq!(shorten_home("/etc/hypr/hyprland.conf", "/home/me"), "/etc/hypr/hyprland.conf");
        // No home, or / as home: nothing to shorten.
        assert_eq!(shorten_home("/home/me/x", ""), "/home/me/x");
        assert_eq!(shorten_home("/home/me/x", "/"), "/home/me/x");
    }
}
