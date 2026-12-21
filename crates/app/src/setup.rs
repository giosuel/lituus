//! Set up… (D-44; the whole setup in one go since K6): the changes Lituus makes once to files of
//! the user's, after asking, each kept as a .bak first. The line loading Lituus's file at the end
//! of the user's Hyprland config (Hyprland then reads its config again), and hypridle.conf taken
//! over for the Power page. The pages that need a step not done show Set up….

use std::path::{Path, PathBuf};

use lituus_hypr::{ConfigFile, Hyprland, config_dir, reads_lua, same_lines, section, sections_of};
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

/// How a bind calling `lituus` with `args` reads in Lituus's file, to tell whether a part
/// written before still calls this Lituus.
pub(crate) fn exec_text(lua: bool, lituus: &str, args: &str) -> String {
    let command = format!("{lituus} {args}");
    if lua {
        format!("exec_cmd({})", lituus_hypr::lua_string(&command))
    } else {
        format!("exec, {}", lituus_hypr::hyprlang_text(&command))
    }
}

/// The Lituus a bind in a part of lituus.conf calls with `args`, as `exec_text` wrote it then:
/// `lituus`, or a path (an AppImage since moved). None when no bind there calls one.
pub(crate) fn called_in_conf(text: &str, args: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (_, command) = line.split_once(", exec, ")?;
        Some(command.trim_end().strip_suffix(args)?.strip_suffix(' ')?.replace("##", "#"))
    })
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

/// The line at the end of the user's Hyprland config, and Hyprland reading it again.
fn add_load_line() -> Result<(), String> {
    let file = file();
    let main = shorten_home(&file.main_path().display().to_string(), &home());
    // Added once: after a reload that failed, Set up only reloads again.
    let added = if file.loaded() { Ok(()) } else { file.add_load_line().map(|_| ()) };
    added.map_err(|e| format!("Couldn't add it to {main}: {e}.")).and_then(|()| {
        Hyprland::from_env().and_then(|h| h.request("reload")).map(|_| ()).map_err(|e| {
            format!("Added to {main}, but Hyprland didn't reload: {e}. It loads Lituus's file the next time it starts.")
        })
    })
}

// ---- moving to hyprland.lua --------------------------------------------------------------------

/// The pages with a part in Lituus's file, and where each one's notice is (CarriedNotes).
const PARTS: [(&str, &str); 6] = [
    ("Displays", "displays"),
    ("Input", "input"),
    ("Shortcuts", "shortcuts"),
    ("Power", "power"),
    ("Appearance", "look"),
    ("Accessibility", "access"),
];

/// What carrying lituus.conf over to lituus.lua did: the parts written to lituus.lua, the parts
/// left in lituus.conf (Lituus can't tell all they do), and where lituus.conf went.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Carried {
    pub done: Vec<String>,
    /// Parts that came over without some of their lines, which Lua has no form for: the page,
    /// and what was left out (a shortcut's keys and dispatcher). Also in `done`.
    pub without: Vec<(String, Vec<String>)>,
    pub kept: Vec<String>,
    pub backup: Option<PathBuf>,
    pub error: Option<String>,
}

/// Hyprland moved from hyprland.conf to hyprland.lua (0.55 and later, R2-4): what Lituus had in
/// lituus.conf (monitors, input, shortcuts, the lid, the cursor, the zoom keys) would be left
/// unread. Each page's part comes over to lituus.lua once, written by the same page's writer
/// for Lua, unless lituus.lua has that part already (written since). Once every part of it is
/// over, lituus.conf is kept as lituus.conf.bak and goes; a part Lituus can't carry over (it has
/// lines Lituus doesn't write) stays in lituus.conf, and its page says so each time, rather
/// than it being dropped. Only once Hyprland says which version it is: a hyprland.lua written
/// ahead of an upgrade isn't read yet. Before the pages read their parts.
pub(crate) fn carry_over(window: &MainWindow) {
    let Ok(version) = Hyprland::from_env().and_then(|h| h.version()) else { return };
    let dir = config_dir();
    if !reads_lua(Some(&version), &dir) {
        return;
    }
    if let Some(carried) = carry_over_in(&dir, command()) {
        window.global::<Setup>().set_carried(notes(&carried));
    }
}

/// `carry_over` in the config folder `dir`, with the binds that start Lituus calling `lituus`
/// (`command`); None: there's no lituus.conf.
fn carry_over_in(dir: &Path, lituus: &str) -> Option<Carried> {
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
        match part_to_lua(&page, &part, &conf, lituus) {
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
pub(crate) fn left_in_conf(dir: &Path, page: &str) -> bool {
    ConfigFile::new(dir, false).read_section(page).is_some() && ConfigFile::new(dir, true).read_section(page).is_none()
}

/// One page's part of lituus.conf as Lua, by that page's writers, its binds calling `lituus`, and
/// the lines Lua has no form for, left out (Shortcuts'); None when Lituus can't tell all it does.
fn part_to_lua(page: &str, text: &str, conf: &Path, lituus: &str) -> Option<(String, Vec<String>)> {
    if page == "Shortcuts" {
        return crate::shortcut_edit::conf_to_lua(text, conf);
    }
    let lua = match page {
        "Displays" => lituus_hypr::conf_to_lua(text),
        "Input" => {
            let settings = lituus_hypr::InputSettings::parse(text, false);
            same_lines(text, &settings.file(false)).then(|| settings.file(true))
        }
        "Power" => crate::power::conf_to_lua(text, lituus),
        "Appearance" => crate::appearance::conf_to_lua(text),
        "Accessibility" => crate::accessibility::conf_to_lua(text, lituus),
        // Start at login: it has no notice of its own (PARTS); a part Lituus can't carry over
        // stays in lituus.conf like any other.
        lituus_hypr::START_SECTION => lituus_hypr::start_conf_to_lua(text, lituus),
        _ => None,
    };
    lua.map(|lua| (lua, Vec::new()))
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

    /// A lituus.conf as Lituus writes it for hyprlang, with a part from each page and Set up…'s
    /// first line.
    const CONF: &str = "# Lituus's file: its pages add their settings here.

# Written by Lituus (Displays). Change it in Lituus: edits made here are overwritten.
# Profile: Desk

monitor = desc:Dell Inc. DELL U2720Q 5KC0R83, 3840x2160@60, 0x0, 1.5
monitor = eDP-1, 2880x1800@120, 2560x0, 2, transform, 1, cm, hdr, vrr, 1
monitor = eDP-1, addreserved, 30, 0, 0, 0
monitor = HDMI-A-1, disable

workspace = 1, monitor:desc:Dell Inc. DELL U2720Q 5KC0R83, default:true, persistent:true
workspace = 2, monitor:eDP-1

# Written by Lituus (Input). Change it in Lituus: edits made here are overwritten.

input {
    kb_layout = ch,us
    kb_variant = ,intl
    kb_options = grp:win_space_toggle
    repeat_rate = 33
    repeat_delay = 280
    numlock_by_default = true
    sensitivity = -0.25
    accel_profile = flat
    natural_scroll = false
    scroll_factor = 1
    left_handed = false
    scroll_method = 2fg
    touchpad {
        natural_scroll = true
        tap-to-click = true
        disable_while_typing = true
        clickfinger_behavior = false
    }
}

device {
    name = logitech-mx-master-3s
    sensitivity = 0.4
    accel_profile = adaptive
    natural_scroll = false
    scroll_factor = 1
    left_handed = false
}

# Written by Lituus (Shortcuts). Change it in Lituus.
# Your config's shortcuts that Lituus changes or turns off, then its own. They take effect
# when this file is sourced after your shortcuts.

unbind = SUPER, Q
bind = SUPER, Q, exec, kitty

unbind = SUPER, J

unbind = , escape
submap = resize
bind = , escape, submap, reset
submap = reset

bind = SUPER ALT, T, exec, foot
# Off: bind = SUPER, B, exec, firefox

# Written by Lituus (Power). Change it in Lituus: the lid and the power button.
bindl = , switch:on:Lid Switch, exec, lituus --lid
bindl = , XF86PowerOff, exec, systemctl suspend

# Written by Lituus (Appearance). Change it in Lituus: the cursor.
env = XCURSOR_THEME,Bibata-Modern-Ice
env = XCURSOR_SIZE,24
env = HYPRCURSOR_THEME,Bibata-Modern-Ice
env = HYPRCURSOR_SIZE,24

# Written by Lituus (Accessibility). Change it in Lituus: text size, motion, zoom and the screen reader.
env = QT_FONT_DPI,120
animations:enabled = false
cursor:zoom_factor = 1.5
bind = SUPER, equal, exec, lituus --zoom in
bind = SUPER, minus, exec, lituus --zoom out
bind = SUPER ALT, S, exec, lituus --screen-reader
";

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lituus-setup-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// What Hyprland makes of a config, as the readers see it: the settings Lituus's pages write
    /// (once each) and the binds, with no file or line.
    fn made(dir: &Path, lua: bool) -> (Vec<String>, Vec<String>) {
        let config = lituus_hypr::read_binds(dir, lua);
        let mut settings: Vec<String> = config.settings.iter().map(|s| format!("{:?}", s.what)).collect();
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

    /// Start at login's part comes over to lituus.lua too, starting this Lituus.
    #[test]
    fn start_at_login_comes_over_to_lua() {
        let d = dir("carry-login");
        let conf = ConfigFile::new(&d, false);
        conf.set_start_at_login("/old/Lituus.AppImage", true).unwrap();
        let carried = carry_over_in(&d, "lituus").unwrap();
        assert_eq!((carried.done.as_slice(), carried.kept.len()), (["General".to_owned()].as_slice(), 0));
        let lua = ConfigFile::new(&d, true);
        assert_eq!(lua.start_command().as_deref(), Some("lituus --background"));
        assert!(!d.join("lituus.conf").exists());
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

    /// Moving to hyprland.lua (R2-4): every part of lituus.conf comes over to lituus.lua, written
    /// by its page's Lua writer, and Hyprland gets from it what it got from lituus.conf: the same
    /// monitors, input options, devices and binds. lituus.conf is kept as lituus.conf.bak.
    #[test]
    fn lituus_conf_comes_over_to_lua() {
        let d = dir("carry");
        std::fs::write(d.join("lituus.conf"), CONF).unwrap();
        std::fs::write(d.join("hyprland.conf"), "source = ./lituus.conf\n").unwrap();
        let before = made(&d, false);
        let carried = carry_over_in(&d, "lituus").unwrap();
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
        assert_eq!(lituus_hypr::InputSettings::parse(&input, true).file(true), input);
        let shortcuts = file.read_section("Shortcuts").unwrap();
        let mine = crate::shortcut_edit::parse(&shortcuts, &file.path(), true);
        assert_eq!(mine.len(), 5, "{mine:?}");
        assert!(
            lua.contains("hl.define_submap(\"resize\", function() hl.bind(\"escape\", hl.dsp.submap(\"reset\")) end)"),
            "{lua}"
        );
        // Once: there's no lituus.conf now.
        assert_eq!(carry_over_in(&d, "lituus"), None);
        let n = notes(&carried);
        assert_eq!(n.displays.tone, "info");
        assert!(n.access.text.ends_with("lituus.conf is kept as lituus.conf.bak."), "{}", n.access.text);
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
        let carried = carry_over_in(&d, "lituus").unwrap();
        assert_eq!(carried.done, ["Shortcuts", "Power", "Appearance", "Accessibility"]);
        assert_eq!(carried.kept, ["Input"]);
        assert_eq!((carried.backup.as_ref(), carried.error.as_ref()), (None, None));
        assert_eq!(std::fs::read_to_string(d.join("lituus.conf")).unwrap(), edited);
        let file = ConfigFile::new(&d, true);
        assert_eq!(file.read_section("Displays").as_deref(), Some(newer));
        assert_eq!(file.read_section("Input"), None);
        let n = notes(&carried);
        assert_eq!(n.input.tone, "warn");
        assert!(n.input.text.contains("They stay in lituus.conf"), "{}", n.input.text);
        assert_eq!(n.displays.text, "");
        assert_eq!(n.shortcuts.tone, "info");
        assert!(!n.shortcuts.text.contains(".bak"), "{}", n.shortcuts.text);
        // The next start: nothing more comes over, and Input still says so.
        let again = carry_over_in(&d, "lituus").unwrap();
        assert!(again.done.is_empty());
        assert_eq!(again.kept, ["Input"]);
        // Once the page has written its part for Lua, lituus.conf has nothing left to carry over.
        file.write_section("Input", &lituus_hypr::InputSettings::default().file(true)).unwrap();
        let last = carry_over_in(&d, "lituus").unwrap();
        assert!(last.done.is_empty() && last.kept.is_empty());
        assert_eq!(last.backup, Some(d.join("lituus.conf.bak")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Accessibility writes its keys by itself once Lituus's file loads (T-153). With its part
    /// left in lituus.conf (edited by hand), it doesn't: that would count as set again, and
    /// lituus.conf would go to .bak with the user's lines after one notice. The notice stays at
    /// every start until the user sets the page again; only then does lituus.conf go.
    #[test]
    fn a_part_left_in_lituus_conf_isnt_written_over_by_itself() {
        let d = dir("carry-access");
        let edited =
            CONF.replace("cursor:zoom_factor = 1.5\n", "cursor:zoom_factor = 1.5\ncursor:no_hardware_cursors = true\n");
        std::fs::write(d.join("lituus.conf"), &edited).unwrap();
        std::fs::write(d.join("hyprland.lua"), "require(\"lituus\")\n").unwrap();
        let file = ConfigFile::new(&d, true);
        for _ in 0..3 {
            let carried = carry_over_in(&d, "lituus").unwrap();
            assert_eq!(carried.kept, ["Accessibility"]);
            assert_eq!(carried.backup, None);
            assert_eq!(notes(&carried).access.tone, "warn");
            // The page's start.
            assert!(!crate::accessibility::write_keys(&file, &crate::accessibility::Choices::default(), "lituus"));
            assert_eq!(file.read_section("Accessibility"), None);
            assert_eq!(std::fs::read_to_string(d.join("lituus.conf")).unwrap(), edited);
        }
        // The user sets the page again: its part is written, and lituus.conf goes.
        let part = crate::accessibility::part(&crate::accessibility::Choices::default(), true, "lituus");
        file.write_section("Accessibility", &part).unwrap();
        let carried = carry_over_in(&d, "lituus").unwrap();
        assert!(carried.kept.is_empty());
        assert_eq!(carried.backup, Some(d.join("lituus.conf.bak")));
        assert_eq!(std::fs::read_to_string(d.join("lituus.conf.bak")).unwrap(), edited);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Lines of the user's own in lituus.conf, before any page's part, aren't Lituus's to carry
    /// over or to move away: lituus.conf stays.
    #[test]
    fn own_lines_keep_lituus_conf() {
        let d = dir("carry-own");
        let conf = format!("$mod = SUPER\n{CONF}");
        std::fs::write(d.join("lituus.conf"), &conf).unwrap();
        let carried = carry_over_in(&d, "lituus").unwrap();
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
        let old = lituus_hypr::hyprlang_text("'/home/me/Apps #1/Lituus.AppImage'");
        let conf = CONF.replace("exec, lituus --", &format!("exec, {old} --"));
        assert_eq!(called_in_conf(&conf, "--lid").as_deref(), Some("'/home/me/Apps #1/Lituus.AppImage'"));
        std::fs::write(d.join("lituus.conf"), &conf).unwrap();
        let carried = carry_over_in(&d, "/opt/lituus/lituus").unwrap();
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
