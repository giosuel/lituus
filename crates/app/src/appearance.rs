//! The Appearance page (D-57, S-176): how other apps look. The style (gsettings' color-scheme), the
//! GTK 3 theme, the icons, the cursor and the fonts, read from gsettings (GTK's settings.ini without
//! it) and written to both; the cursor also to XCursor's default theme, and to Hyprland, live and in
//! Lituus's own file. Lituus's own colours are on Settings.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use lituus_xdg::Dirs;
use slint::SharedString;

use crate::{AppearanceView, HeroInfo, MainWindow, model, update};

const SCHEMA: &str = "org.gnome.desktop.interface";
/// The styles, as color-scheme says them, in the page's order.
const SCHEMES: [&str; 3] = ["default", "prefer-dark", "prefer-light"];
const CURSOR_SIZES: [u32; 6] = [16, 24, 32, 48, 64, 96];
/// The themes GTK 3 has built in (in its resources, not in a themes folder).
const GTK_BUILT_IN: [&str; 2] = ["Adwaita", "HighContrast"];
const FONT_SIZES: [u32; 9] = [8, 9, 10, 11, 12, 13, 14, 16, 18];
/// Lituus's section of its Hyprland file.
const SECTION: &str = "Appearance";

/// What the apps look like now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub scheme: String,
    pub gtk: String,
    pub icons: String,
    pub cursor: String,
    pub cursor_size: u32,
    pub font: String,
    pub font_size: u32,
    pub mono: String,
    pub mono_size: u32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            scheme: "default".into(),
            gtk: "Adwaita".into(),
            icons: "Adwaita".into(),
            cursor: "Adwaita".into(),
            cursor_size: 24,
            font: "Cantarell".into(),
            font_size: 11,
            mono: "Monospace".into(),
            mono_size: 11,
        }
    }
}

/// What's installed to choose from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Installed {
    pub gtk: Vec<String>,
    pub icons: Vec<String>,
    pub cursors: Vec<String>,
    pub fonts: Vec<String>,
    pub monos: Vec<String>,
}

#[derive(Default)]
pub struct State {
    pub look: Option<Look>,
    pub installed: Installed,
    /// gsettings is there (it's how GTK 4 and libadwaita apps, Firefox and others read the style).
    pub gsettings: bool,
    /// Hyprland runs and its config doesn't load Lituus's file, where the cursor goes.
    pub not_loaded: bool,
    pub error: Option<String>,
    /// The page was opened: read the look and what's installed again (a theme installed while
    /// Lituus runs in the background shows up).
    pub reread: bool,
    /// The thread that writes the changes, one after the other (`coalesce`).
    pub(crate) writer: Option<mpsc::Sender<Write>>,
}

/// A change to write: the look before it and after it (`writes` gives the keys that differ).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Write {
    before: Look,
    after: Look,
    gsettings: bool,
}

/// `first` with the changes waiting behind it, as one: from the first one's `before` to the last
/// one's `after`, so every key any of them changed is written, with its newest value. A thread per
/// change wrote them in no order, and settings.ini (read, changed, written) could lose a key or end
/// on an older value than the page shows (R9-5).
fn coalesce(first: Write, waiting: impl IntoIterator<Item = Write>) -> Write {
    waiting.into_iter().fold(first, |w, newer| Write { before: w.before, ..newer })
}

/// Reads the look and what's installed, off the window's thread (fc-list takes a moment).
pub fn spawn(weak: slint::Weak<MainWindow>) {
    std::thread::spawn(move || {
        let (look, gsettings) = read_look();
        let installed = read_installed(&Dirs::from_env(), &home());
        let not_loaded = crate::setup::not_loaded();
        let weak2 = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| {
            update(&weak2, |app| {
                app.appearance.look = Some(look);
                app.appearance.installed = installed;
                app.appearance.gsettings = gsettings;
                app.appearance.not_loaded = not_loaded;
            })
        });
    });
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn gsettings_get(key: &str) -> Option<String> {
    let out = std::process::Command::new("gsettings").args(["get", SCHEMA, key]).output().ok()?;
    out.status.success().then(|| unquote(String::from_utf8_lossy(&out.stdout).trim()))
}

/// A GVariant's text without its quotes ('Adwaita' → Adwaita; uint32 24 → 24).
fn unquote(value: &str) -> String {
    let v = value.strip_prefix("uint32 ").unwrap_or(value);
    match v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        Some(inner) => inner.replace("\\'", "'").replace("\\\\", "\\"),
        None => v.to_owned(),
    }
}

/// "Inter 11" → ("Inter", 11); a name without a size keeps `fallback`.
fn split_font(font: &str, fallback: u32) -> (String, u32) {
    match font.rsplit_once(' ') {
        Some((family, size)) if size.parse::<f32>().is_ok() => {
            (family.trim().to_owned(), size.parse::<f32>().map_or(fallback, |s| s.round() as u32))
        }
        _ => (font.trim().to_owned(), fallback),
    }
}

/// The look, from gsettings when it's there, else from GTK 3's settings.ini; and whether gsettings is.
fn read_look() -> (Look, bool) {
    let mut look = Look::default();
    let gsettings = gsettings_get("gtk-theme").is_some();
    if gsettings {
        let get = |k: &str| gsettings_get(k).unwrap_or_default();
        look.scheme =
            Some(get("color-scheme")).filter(|s| SCHEMES.contains(&s.as_str())).unwrap_or_else(|| "default".into());
        look.gtk = get("gtk-theme");
        look.icons = get("icon-theme");
        look.cursor = get("cursor-theme");
        look.cursor_size = get("cursor-size").parse().unwrap_or(24);
        (look.font, look.font_size) = split_font(&get("font-name"), 11);
        (look.mono, look.mono_size) = split_font(&get("monospace-font-name"), 11);
    } else if let Ok(text) = std::fs::read_to_string(home().join(".config/gtk-3.0/settings.ini")) {
        let ini = |k: &str| ini_get(&text, k);
        look.gtk = ini("gtk-theme-name").unwrap_or(look.gtk);
        look.icons = ini("gtk-icon-theme-name").unwrap_or(look.icons);
        look.cursor = ini("gtk-cursor-theme-name").unwrap_or(look.cursor);
        look.cursor_size = ini("gtk-cursor-theme-size").and_then(|s| s.parse().ok()).unwrap_or(24);
        if let Some(f) = ini("gtk-font-name") {
            (look.font, look.font_size) = split_font(&f, 11);
        }
        if ini("gtk-application-prefer-dark-theme").as_deref() == Some("1") {
            look.scheme = "prefer-dark".into();
        }
    }
    (look, gsettings)
}

fn ini_get(text: &str, key: &str) -> Option<String> {
    let mut in_settings = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_settings = line == "[Settings]";
        } else if in_settings
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == key
        {
            return Some(v.trim().trim_matches('"').to_owned());
        }
    }
    None
}

/// A value on one line: a control character (a line break among them) becomes a space.
fn one_line(value: &str) -> String {
    value.replace(char::is_control, " ")
}

/// `text` (a settings.ini) with these keys set under [Settings], everything else kept.
fn ini_set(text: &str, values: &[(&str, String)]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut done = vec![false; values.len()];
    let mut in_settings = false;
    let mut saw_settings = false;
    let flush = |out: &mut Vec<String>, done: &mut Vec<bool>| {
        for (i, (k, v)) in values.iter().enumerate() {
            if !done[i] {
                out.push(format!("{k}={}", one_line(v)));
                done[i] = true;
            }
        }
    };
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            if in_settings {
                flush(&mut out, &mut done);
            }
            in_settings = t == "[Settings]";
            saw_settings |= in_settings;
            out.push(line.to_owned());
            continue;
        }
        if in_settings
            && let Some((k, _)) = t.split_once('=')
            && let Some(i) = values.iter().position(|(key, _)| *key == k.trim())
        {
            out.push(format!("{}={}", values[i].0, one_line(&values[i].1)));
            done[i] = true;
            continue;
        }
        out.push(line.to_owned());
    }
    if !saw_settings {
        out.push("[Settings]".into());
    }
    flush(&mut out, &mut done);
    out.join("\n") + "\n"
}

/// The themes and fonts installed, by name, sorted, each once.
pub fn read_installed(dirs: &Dirs, home: &Path) -> Installed {
    let roots = |sub: &str, dot: &str| -> Vec<PathBuf> {
        let mut r = vec![dirs.data_home.join(sub), home.join(dot)];
        r.extend(dirs.data_dirs.iter().map(|d| d.join(sub)));
        r
    };
    let names = |roots: &[PathBuf], keep: &dyn Fn(&Path) -> bool| -> Vec<String> {
        let mut out: Vec<String> = roots
            .iter()
            .filter_map(|r| std::fs::read_dir(r).ok())
            .flatten()
            .flatten()
            .filter(|e| keep(&e.path()))
            .filter_map(|e| e.file_name().into_string().ok())
            // A folder name with a line break would end up in settings.ini, index.theme and
            // lituus.conf as a line of its own (`exec = …`; the Fable review's S2-1).
            .filter(|n| n != "default" && n != "hicolor" && !n.contains(char::is_control))
            .collect();
        out.sort_by_key(|n| n.to_lowercase());
        out.dedup();
        out
    };
    let themes = roots("themes", ".themes");
    let icons = roots("icons", ".icons");
    // A GTK 3 theme has a gtk.css; Default and Emacs have only key bindings (gtk-keys.css). GTK 3's
    // own themes are built into it, with no folder: without them in the list there was no way
    // back to Adwaita once another theme was chosen (R7-3).
    let mut gtk = names(&themes, &|p| p.join("gtk-3.0/gtk.css").is_file());
    gtk.extend(GTK_BUILT_IN.iter().map(|t| (*t).to_owned()));
    gtk.sort_by_key(|n| n.to_lowercase());
    gtk.dedup();
    Installed {
        gtk,
        icons: names(&icons, &|p| {
            std::fs::read_to_string(p.join("index.theme")).is_ok_and(|t| {
                t.lines().any(|l| l.trim().strip_prefix("Directories=").is_some_and(|d| !d.trim().is_empty()))
            })
        }),
        cursors: names(&icons, &|p| {
            p.join("cursors").is_dir() || p.join("hyprcursors").is_dir() || p.join("manifest.hl").is_file()
        }),
        fonts: fonts(&[]),
        monos: fonts(&[":spacing=100"]),
    }
}

fn fonts(pattern: &[&str]) -> Vec<String> {
    let Ok(out) = std::process::Command::new("fc-list").args(pattern).args(["--format", "%{family[0]}\n"]).output()
    else {
        return Vec::new();
    };
    let mut families: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect();
    families.sort_by_key(|f| f.to_lowercase());
    families.dedup();
    families
}

/// A choice on the page: (verb, its place in the list). The look is written off the window's thread
/// (gsettings is a program per key), and an error comes back to the page.
pub fn act(weak: &slint::Weak<MainWindow>, state: &mut State, verb: &str, value: i32) {
    let Some(before) = state.look.clone() else { return };
    let mut look = before.clone();
    let i = value.max(0) as usize;
    let pick = |list: &[String]| list.get(i).cloned();
    match verb {
        "dismiss" => {
            state.error = None;
            return;
        }
        "scheme" => look.scheme = SCHEMES.get(i).map(|s| (*s).to_owned()).unwrap_or(look.scheme),
        "gtk" => look.gtk = pick(&with(&state.installed.gtk, &look.gtk)).unwrap_or(look.gtk),
        "icons" => look.icons = pick(&with(&state.installed.icons, &look.icons)).unwrap_or(look.icons),
        "cursor" => look.cursor = pick(&with(&state.installed.cursors, &look.cursor)).unwrap_or(look.cursor),
        "cursor-size" => {
            look.cursor_size = with_n(&CURSOR_SIZES, look.cursor_size).get(i).copied().unwrap_or(look.cursor_size)
        }
        "font" => look.font = pick(&with(&state.installed.fonts, &look.font)).unwrap_or(look.font),
        // Only gsettings keeps it: settings.ini has no monospace key (T-154).
        "mono" if state.gsettings => look.mono = pick(&with(&state.installed.monos, &look.mono)).unwrap_or(look.mono),
        "font-size" => look.font_size = with_n(&FONT_SIZES, look.font_size).get(i).copied().unwrap_or(look.font_size),
        _ => return,
    }
    if look == before {
        return;
    }
    state.look = Some(look.clone());
    let write = Write { before, after: look, gsettings: state.gsettings };
    let writer = state.writer.get_or_insert_with(|| {
        let (tx, rx) = mpsc::channel::<Write>();
        let weak = weak.clone();
        std::thread::spawn(move || {
            while let Ok(first) = rx.recv() {
                let w = coalesce(first, rx.try_iter());
                if let Err(e) = apply(&w, &home(), gsettings_set) {
                    let weak2 = weak.clone();
                    let _ = weak.upgrade_in_event_loop(move |_| update(&weak2, |app| app.appearance.error = Some(e)));
                }
            }
        });
        tx
    });
    let _ = writer.send(write);
}

/// Keys with their values, to write.
type Keys = Vec<(&'static str, String)>;

/// What a change writes: the gsettings keys and the settings.ini keys whose values it changes, with
/// their new values. Only those: the rest of the look was read when the page (or Lituus, in the
/// tray) opened, and another tool may have changed it since (darkman's style, nwg-look's theme); a
/// look written whole put that back (R7-1).
fn writes(before: &Look, after: &Look) -> (Keys, Keys) {
    fn changed(pairs: Vec<(&'static str, String, String)>) -> Keys {
        pairs.into_iter().filter(|(_, b, a)| b != a).map(|(k, _, a)| (k, a)).collect()
    }
    let font = |l: &Look| format!("{} {}", l.font, l.font_size);
    let mono = |l: &Look| format!("{} {}", l.mono, l.mono_size);
    let dark = |l: &Look| if l.scheme == "prefer-dark" { "1" } else { "0" }.to_owned();
    let (b, a) = (before, after);
    let keys = changed(vec![
        ("color-scheme", b.scheme.clone(), a.scheme.clone()),
        ("gtk-theme", b.gtk.clone(), a.gtk.clone()),
        ("icon-theme", b.icons.clone(), a.icons.clone()),
        ("cursor-theme", b.cursor.clone(), a.cursor.clone()),
        ("cursor-size", b.cursor_size.to_string(), a.cursor_size.to_string()),
        ("font-name", font(b), font(a)),
        ("monospace-font-name", mono(b), mono(a)),
    ]);
    let ini = changed(vec![
        ("gtk-theme-name", b.gtk.clone(), a.gtk.clone()),
        ("gtk-icon-theme-name", b.icons.clone(), a.icons.clone()),
        ("gtk-cursor-theme-name", b.cursor.clone(), a.cursor.clone()),
        ("gtk-cursor-theme-size", b.cursor_size.to_string(), a.cursor_size.to_string()),
        ("gtk-font-name", font(b), font(a)),
        ("gtk-application-prefer-dark-theme", dark(b), dark(a)),
    ]);
    (keys, ini)
}

/// Sets a key through gsettings, given as GVariant text; whether it worked.
fn gsettings_set(key: &str, text: &str) -> bool {
    std::process::Command::new("gsettings").args(["set", SCHEMA, key, text]).status().is_ok_and(|s| s.success())
}

/// Writes what a change changed (`writes`): to gsettings (when it's there, through
/// `set`), GTK 3's and 4's settings.ini under `home`, and for the cursor XCursor's default theme and
/// Hyprland (live, and in Lituus's file). Each place is written even when another failed (an old
/// schema without color-scheme kept settings.ini and the cursor from being written; R9-7), and the
/// failures come back together.
fn apply(w: &Write, home: &Path, set: impl Fn(&str, &str) -> bool) -> Result<(), String> {
    let (before, look) = (&w.before, &w.after);
    let (keys, values) = writes(before, look);
    let mut errors: Vec<String> = Vec::new();
    if w.gsettings {
        let mut failed: Vec<&str> = Vec::new();
        for (key, value) in &keys {
            // cursor-size is a number; the others are strings, as GVariant text.
            let text = if *key == "cursor-size" {
                value.clone()
            } else {
                format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
            };
            if !set(key, &text) {
                failed.push(*key);
            }
        }
        if !failed.is_empty() {
            errors.push(format!("Couldn't set {} through gsettings.", failed.join(", ")));
        }
    }
    for version in ["gtk-3.0", "gtk-4.0"] {
        // GTK 4 reads only some of them; the theme it takes from the style.
        let keep: Vec<(&str, String)> =
            values.iter().filter(|(k, _)| version == "gtk-3.0" || *k != "gtk-theme-name").cloned().collect();
        if keep.is_empty() {
            continue;
        }
        let path = home.join(".config").join(version).join("settings.ini");
        // A file that's there but can't be read (or isn't UTF-8) is left as it is, not written over
        // as if it were empty (the Fable review's S2-6).
        let text = match lituus_fs::read_or_empty(&path) {
            Ok(text) => text,
            Err(e) => {
                errors.push(format!("Couldn't read {}: {e}.", path.display()));
                continue;
            }
        };
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")));
        if let Err(e) = lituus_fs::write_atomic(&path, ini_set(&text, &keep)) {
            errors.push(format!("Couldn't write {}: {e}.", path.display()));
        }
    }
    if before.cursor != look.cursor || before.cursor_size != look.cursor_size {
        // X apps (XWayland) take the default cursor theme's Inherits.
        let path = home.join(".icons/default/index.theme");
        if let Ok(text) = lituus_fs::read_or_empty(&path) {
            let _ = std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")));
            let _ = lituus_fs::write_atomic(&path, inherits(&text, &look.cursor));
        }
        let file = crate::setup::file();
        if let Err(e) = file.write_section(SECTION, &cursor_part(look, file.lua)) {
            errors.push(format!("Couldn't save the cursor for Hyprland: {e}."));
        }
        if let Ok(hypr) = lituus_hypr::Hyprland::from_env() {
            let _ = hypr.request(&format!("setcursor {} {}", one_line(&look.cursor), look.cursor_size));
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join(" ")) }
}

/// The default cursor theme's index.theme, inheriting `theme`.
fn inherits(text: &str, theme: &str) -> String {
    let theme = one_line(theme);
    if text.trim().is_empty() {
        return format!("[Icon Theme]\nInherits={theme}\n");
    }
    let mut found = false;
    let mut out: Vec<String> = text
        .lines()
        .map(|l| {
            if l.trim().starts_with("Inherits=") {
                found = true;
                format!("Inherits={theme}")
            } else {
                l.to_owned()
            }
        })
        .collect();
    if !found {
        out.push(format!("Inherits={theme}"));
    }
    out.join("\n") + "\n"
}

/// The cursor for Hyprland and the apps it starts, in Lituus's file.
pub fn cursor_part(look: &Look, lua: bool) -> String {
    let vars = [
        ("XCURSOR_THEME", look.cursor.clone()),
        ("XCURSOR_SIZE", look.cursor_size.to_string()),
        ("HYPRCURSOR_THEME", look.cursor.clone()),
        ("HYPRCURSOR_SIZE", look.cursor_size.to_string()),
    ];
    let comment = if lua { "--" } else { "#" };
    let mut lines = vec![format!("{comment} Written by Lituus ({SECTION}). Change it in Lituus: the cursor.")];
    for (k, v) in vars {
        lines.push(if lua {
            format!("hl.env({}, {})", lituus_hypr::lua_string(k), lituus_hypr::lua_string(&v))
        } else {
            format!("env = {k},{}", lituus_hypr::hyprlang_text(&v))
        });
    }
    lines.join("\n") + "\n"
}

/// The page's part of lituus.conf as Lua, for when Hyprland moves to hyprland.lua (R2-4): the
/// cursor it names, written again. None for a part `cursor_part` didn't write.
pub fn conf_to_lua(text: &str) -> Option<String> {
    let env = |name: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix("env = ")?.strip_prefix(name)?.strip_prefix(',').map(str::to_owned))
    };
    let look = Look {
        cursor: env("XCURSOR_THEME")?.replace("##", "#"),
        cursor_size: env("XCURSOR_SIZE")?.parse().ok()?,
        ..Look::default()
    };
    lituus_hypr::same_lines(text, &cursor_part(&look, false)).then(|| cursor_part(&look, true))
}

/// The cursor sizes to choose from ("24") and the one in use, for Accessibility, which shares it.
pub fn cursor_choices(state: &State) -> (Vec<String>, i32) {
    let Some(look) = &state.look else { return (Vec::new(), -1) };
    let sizes = with_n(&CURSOR_SIZES, look.cursor_size);
    let at = sizes.iter().position(|s| *s == look.cursor_size).map_or(-1, |i| i as i32);
    (sizes.iter().map(u32::to_string).collect(), at)
}

/// A list with `current` in it, so a choice that isn't installed (or wasn't found) still shows.
fn with(list: &[String], current: &str) -> Vec<String> {
    let mut l = list.to_vec();
    if !current.is_empty() && !l.iter().any(|x| x == current) {
        l.insert(0, current.to_owned());
    }
    l
}

fn with_n(list: &[u32], current: u32) -> Vec<u32> {
    let mut l = list.to_vec();
    if !l.contains(&current) {
        l.push(current);
        l.sort_unstable();
    }
    l
}

fn s(text: impl AsRef<str>) -> SharedString {
    SharedString::from(text.as_ref())
}

fn scheme_name(scheme: &str) -> &'static str {
    match scheme {
        "prefer-dark" => "Dark",
        "prefer-light" => "Light",
        _ => "Default",
    }
}

/// The sidebar's status: the style.
pub fn status(state: &State) -> String {
    state.look.as_ref().map(|l| scheme_name(&l.scheme).to_owned()).unwrap_or_default()
}

pub fn view(state: &State) -> AppearanceView {
    let mut v = AppearanceView { error: s(state.error.clone().unwrap_or_default()), ..AppearanceView::default() };
    let Some(look) = &state.look else {
        v.state = s("loading");
        return v;
    };
    v.state = s("list");
    v.not_loaded = state.not_loaded;
    v.gsettings = state.gsettings;
    v.sub = s("How your apps look · Lituus's own colours are in Settings");
    v.hero = HeroInfo {
        icon: s("palette"),
        name: s(scheme_name(&look.scheme)),
        meta: s(format!("{} · {} · {}", look.gtk, look.icons, look.cursor)),
        tone: s("accent"),
        detail: s(format!("{} {} · {}", look.font, look.font_size, look.mono)),
    };
    v.scheme = SCHEMES.iter().position(|x| *x == look.scheme).map_or(0, |i| i as i32);
    let list = |l: &[String], current: &str| {
        let l = with(l, current);
        let at = l.iter().position(|x| x == current).map_or(-1, |i| i as i32);
        (model(l.iter().map(s).collect()), at)
    };
    (v.gtk_themes, v.gtk) = list(&state.installed.gtk, &look.gtk);
    (v.icon_themes, v.icons) = list(&state.installed.icons, &look.icons);
    (v.cursor_themes, v.cursor) = list(&state.installed.cursors, &look.cursor);
    (v.fonts, v.font) = list(&state.installed.fonts, &look.font);
    (v.monos, v.mono) = list(&state.installed.monos, &look.mono);
    let sizes = |l: &[u32], current: u32| {
        let l = with_n(l, current);
        let at = l.iter().position(|x| *x == current).map_or(0, |i| i as i32);
        (model(l.iter().map(|n| s(n.to_string())).collect()), at)
    };
    (v.cursor_sizes, v.cursor_size) = sizes(&CURSOR_SIZES, look.cursor_size);
    (v.font_sizes, v.font_size) = sizes(&FONT_SIZES, look.font_size);
    v.font_family = s(&look.font);
    v.mono_family = s(&look.mono);
    v
}

pub fn render(window: &MainWindow, state: &State) {
    window.set_appearance(view(state));
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    #[test]
    fn gsettings_values_and_fonts_are_read() {
        assert_eq!(unquote("'Adwaita'"), "Adwaita");
        assert_eq!(unquote("'It\\'s'"), "It's");
        assert_eq!(unquote("uint32 24"), "24");
        assert_eq!(split_font("Inter 11", 10), ("Inter".into(), 11));
        assert_eq!(split_font("JetBrains Mono 10.5", 10), ("JetBrains Mono".into(), 11));
        assert_eq!(split_font("Monospace", 10), ("Monospace".into(), 10));
    }

    #[test]
    fn settings_ini_keeps_what_it_doesnt_set() {
        let text = "[Settings]\ngtk-theme-name=Adwaita\ngtk-enable-animations=true\n\n[Other]\nx=1\n";
        let out = ini_set(
            text,
            &[("gtk-theme-name", "adw-gtk3-dark".into()), ("gtk-icon-theme-name", "Papirus-Dark".into())],
        );
        assert_eq!(ini_get(&out, "gtk-theme-name").as_deref(), Some("adw-gtk3-dark"));
        assert_eq!(ini_get(&out, "gtk-icon-theme-name").as_deref(), Some("Papirus-Dark"));
        assert_eq!(ini_get(&out, "gtk-enable-animations").as_deref(), Some("true"));
        assert!(out.contains("[Other]\nx=1"), "{out}");
        // No file yet: a [Settings] section.
        assert_eq!(ini_set("", &[("gtk-font-name", "Inter 11".into())]), "[Settings]\ngtk-font-name=Inter 11\n");
    }

    #[test]
    fn the_default_cursor_inherits_the_chosen_one() {
        assert_eq!(inherits("", "Bibata"), "[Icon Theme]\nInherits=Bibata\n");
        assert_eq!(
            inherits("[Icon Theme]\nName=Default\nInherits=Adwaita\n", "Bibata"),
            "[Icon Theme]\nName=Default\nInherits=Bibata\n"
        );
    }

    #[test]
    fn the_cursor_goes_to_hyprland_in_its_language() {
        let look = Look { cursor: "Bibata-Modern-Ice".into(), cursor_size: 32, ..Look::default() };
        let lua = cursor_part(&look, true);
        assert!(lua.starts_with("-- Written by Lituus (Appearance)."), "{lua}");
        assert!(
            lua.contains(r#"hl.env("XCURSOR_THEME", "Bibata-Modern-Ice")"#)
                && lua.contains(r#"hl.env("HYPRCURSOR_SIZE", "32")"#),
            "{lua}"
        );
        let conf = cursor_part(&look, false);
        assert!(
            conf.contains("env = XCURSOR_THEME,Bibata-Modern-Ice") && conf.contains("env = HYPRCURSOR_SIZE,32"),
            "{conf}"
        );
    }

    /// A theme's name from outside stays on its line in every file it goes to (the Fable
    /// review's S2-1).
    #[test]
    fn a_theme_name_stays_on_its_line() {
        let look = Look { cursor: "Evil #1\nexec = touch /tmp/pwned".into(), cursor_size: 24, ..Look::default() };
        let conf = cursor_part(&look, false);
        assert!(!conf.lines().any(|l| l.starts_with("exec")), "{conf}");
        assert!(conf.contains("env = XCURSOR_THEME,Evil ##1 exec = touch /tmp/pwned"), "{conf}");
        assert_eq!(inherits("", &look.cursor).lines().count(), 2);
        let ini = ini_set("[Settings]\n", &[("gtk-cursor-theme-name", look.cursor.clone())]);
        assert_eq!(ini.lines().count(), 2, "{ini}");
        let home = std::env::temp_dir().join(format!("lituus-themes-{}", std::process::id()));
        for name in ["Fine", "Evil\nexec = x"] {
            std::fs::create_dir_all(home.join(".icons").join(name).join("cursors")).unwrap();
        }
        let dirs = Dirs { data_home: home.join("data"), data_dirs: Vec::new(), ..Dirs::default() };
        assert_eq!(read_installed(&dirs, &home).cursors, ["Fine"]);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn installed_themes_are_found_by_what_they_have() {
        let root = std::env::temp_dir().join(format!("lituus-appearance-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data = root.join("share");
        let mk = |p: &str| std::fs::create_dir_all(data.join(p)).unwrap();
        mk("themes/adw-gtk3-dark/gtk-3.0");
        std::fs::write(data.join("themes/adw-gtk3-dark/gtk-3.0/gtk.css"), "").unwrap();
        mk("themes/Openbox-only/openbox-3");
        mk("themes/Emacs/gtk-3.0");
        std::fs::write(data.join("themes/Emacs/gtk-3.0/gtk-keys.css"), "").unwrap();
        mk("icons/Papirus-Dark");
        std::fs::write(data.join("icons/Papirus-Dark/index.theme"), "[Icon Theme]\nDirectories=16x16/apps\n").unwrap();
        mk("icons/Bibata-Modern-Ice/cursors");
        std::fs::write(data.join("icons/Bibata-Modern-Ice/index.theme"), "[Icon Theme]\nInherits=x\n").unwrap();
        mk("icons/hicolor");
        let dirs = Dirs {
            data_home: data.clone(),
            data_dirs: vec![],
            config_home: root.join("config"),
            config_dirs: vec![],
            desktops: vec![],
        };
        let found = read_installed(&dirs, &root);
        // GTK 3's own themes have no folder (they're built into it), and are offered all the same:
        // without them there was no way back to Adwaita once another theme was chosen (R7-3).
        assert_eq!(found.gtk, ["adw-gtk3-dark", "Adwaita", "HighContrast"]);
        assert_eq!(found.icons, ["Papirus-Dark"]);
        assert_eq!(found.cursors, ["Bibata-Modern-Ice"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_view_keeps_a_choice_that_isnt_installed() {
        let state = State {
            look: Some(Look { scheme: "prefer-dark".into(), gtk: "Custom".into(), ..Look::default() }),
            installed: Installed { gtk: vec!["Adwaita".into(), "adw-gtk3-dark".into()], ..Installed::default() },
            gsettings: true,
            ..State::default()
        };
        let v = view(&state);
        assert_eq!((v.hero.name.as_str(), v.scheme), ("Dark", 1));
        assert_eq!(v.gtk_themes.row_count(), 3);
        assert_eq!(v.gtk_themes.row_data(v.gtk as usize).unwrap(), "Custom");
        assert_eq!(status(&state), "Dark");
    }

    /// A change writes only what it changes. The rest of the look was read when the page (or
    /// Lituus, in the tray) opened, and another tool may have changed it since: written whole, a
    /// new cursor size put back the style darkman had switched and the theme nwg-look had set
    /// (R7-1).
    #[test]
    fn a_change_writes_only_what_it_changes() {
        let before = Look { font: "Inter".into(), font_size: 11, ..Look::default() };
        let bigger_text = Look { font_size: 12, ..before.clone() };
        let (keys, ini) = writes(&before, &bigger_text);
        assert_eq!(keys, [("font-name", "Inter 12".to_owned())]);
        assert_eq!(ini, [("gtk-font-name", "Inter 12".to_owned())]);
        let dark = Look { scheme: "prefer-dark".into(), ..before.clone() };
        let (keys, ini) = writes(&before, &dark);
        assert_eq!(keys, [("color-scheme", "prefer-dark".to_owned())]);
        assert_eq!(ini, [("gtk-application-prefer-dark-theme", "1".to_owned())]);
        let bigger_cursor = Look { cursor_size: 32, ..before.clone() };
        let (keys, ini) = writes(&before, &bigger_cursor);
        assert_eq!(keys, [("cursor-size", "32".to_owned())]);
        assert_eq!(ini, [("gtk-cursor-theme-size", "32".to_owned())]);
        let (keys, ini) = writes(&before, &before);
        assert!(keys.is_empty() && ini.is_empty());
    }

    /// Changes in a row are written by one thread, in turn; the ones waiting go as one, from the
    /// first one's look before to the last one's after, so no key one of them changed is lost and
    /// the newest value is the one written (R9-5).
    #[test]
    fn changes_waiting_are_written_as_one() {
        let start = Look::default();
        let dark = Look { scheme: "prefer-dark".into(), ..start.clone() };
        let dark_12 = Look { font_size: 12, ..dark.clone() };
        let dark_13 = Look { font_size: 13, ..dark_12.clone() };
        let write =
            |before: &Look, after: &Look| Write { before: before.clone(), after: after.clone(), gsettings: true };
        let w = coalesce(write(&start, &dark), [write(&dark, &dark_12), write(&dark_12, &dark_13)]);
        assert_eq!(w, write(&start, &dark_13));
        let (keys, _) = writes(&w.before, &w.after);
        assert_eq!(keys, [("color-scheme", "prefer-dark".to_owned()), ("font-name", format!("{} 13", start.font))]);
        // A change taken back before it was written writes nothing.
        let w = coalesce(write(&start, &dark), [write(&dark, &start)]);
        assert_eq!(writes(&w.before, &w.after), (vec![], vec![]));
        // Alone, a change is itself.
        assert_eq!(coalesce(write(&start, &dark), []), write(&start, &dark));
    }

    /// A gsettings key that can't be set (an old schema without color-scheme) doesn't keep
    /// settings.ini from being written; the failure is reported (R9-7).
    #[test]
    fn a_failing_gsettings_key_doesnt_stop_the_rest() {
        let home = std::env::temp_dir().join(format!("lituus-appearance-apply-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let before = Look::default();
        let after = Look { scheme: "prefer-dark".into(), gtk: "adw-gtk3-dark".into(), ..before.clone() };
        let set = std::cell::RefCell::new(Vec::new());
        let result = apply(&Write { before, after, gsettings: true }, &home, |key: &str, text: &str| {
            set.borrow_mut().push(format!("{key} {text}"));
            key != "color-scheme"
        });
        assert_eq!(*set.borrow(), ["color-scheme 'prefer-dark'", "gtk-theme 'adw-gtk3-dark'"]);
        assert_eq!(result, Err("Couldn't set color-scheme through gsettings.".to_owned()));
        let gtk3 = std::fs::read_to_string(home.join(".config/gtk-3.0/settings.ini")).unwrap();
        assert_eq!(ini_get(&gtk3, "gtk-theme-name").as_deref(), Some("adw-gtk3-dark"));
        assert_eq!(ini_get(&gtk3, "gtk-application-prefer-dark-theme").as_deref(), Some("1"));
        let gtk4 = std::fs::read_to_string(home.join(".config/gtk-4.0/settings.ini")).unwrap();
        assert_eq!(ini_get(&gtk4, "gtk-theme-name"), None);
        assert_eq!(ini_get(&gtk4, "gtk-application-prefer-dark-theme").as_deref(), Some("1"));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_monospace_font_needs_gsettings() {
        // Without gsettings it would be saved nowhere: the choice is turned down (T-154).
        let look = Look { mono: "JetBrains Mono".into(), ..Look::default() };
        let mut state = State {
            look: Some(look.clone()),
            installed: Installed { monos: vec!["Fira Mono".into(), "JetBrains Mono".into()], ..Installed::default() },
            ..State::default()
        };
        act(&slint::Weak::default(), &mut state, "mono", 0);
        assert_eq!(state.look.as_ref(), Some(&look));
    }
}
