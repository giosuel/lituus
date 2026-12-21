//! The Accessibility page (D-58, S-185): text size, high contrast, reduce motion and the cursor
//! size (Appearance's); Hyprland's cursor zoom, with Super + = and Super + -; the Orca screen
//! reader, with Super + Alt + S. Text size, contrast and motion go to gsettings (GTK, and the apps
//! that read GNOME's keys); Qt's text size, motion, the zoom and the binds to Lituus's Hyprland
//! file; the binds run `lituus --zoom in|out` and `lituus --screen-reader`. Each key has a switch:
//! off, Lituus's file doesn't bind it, and the key is left to the user (D-115, S-415).

use std::process::Command;

use slint::SharedString;

use crate::{AccessView, HeroInfo, MainWindow, model, update};

const SECTION: &str = "Accessibility";
const INTERFACE: &str = "org.gnome.desktop.interface";
const A11Y: &str = "org.gnome.desktop.a11y.interface";
const APPLICATIONS: &str = "org.gnome.desktop.a11y.applications";
/// Text sizes, in percent of the toolkits' own.
pub const TEXT_SIZES: [u32; 6] = [100, 110, 125, 150, 175, 200];
/// The zoom's range and a key's step.
pub const ZOOM_MIN: f64 = 1.0;
pub const ZOOM_MAX: f64 = 4.0;
pub const ZOOM_STEP: f64 = 0.5;

/// One of the page's keys (Zoom in, Zoom out, the screen reader's Turn on and off).
pub struct Key {
    /// As Lua writes it, and as hyprlang does (modifiers, key).
    pub lua: &'static str,
    pub mods: &'static str,
    pub key: &'static str,
    /// As the page shows it.
    pub caps: &'static [&'static str],
    /// What it runs: `lituus` and these.
    pub args: &'static str,
}

/// The page's keys, in the order of `Choices::keys`.
pub const KEYS: [Key; 3] = [
    Key { lua: "SUPER + equal", mods: "SUPER", key: "equal", caps: &["Super", "="], args: "--zoom in" },
    Key { lua: "SUPER + minus", mods: "SUPER", key: "minus", caps: &["Super", "-"], args: "--zoom out" },
    Key { lua: "SUPER + ALT + S", mods: "SUPER ALT", key: "S", caps: &["Super", "Alt", "S"], args: "--screen-reader" },
];

/// The choices, as config.toml's [accessibility] keeps them.
#[derive(Clone, Debug, PartialEq)]
pub struct Choices {
    /// Percent.
    pub text: u32,
    pub contrast: bool,
    pub reduce_motion: bool,
    pub zoom: f64,
    /// Which of `KEYS` Lituus's file binds.
    pub keys: [bool; 3],
}

impl Default for Choices {
    fn default() -> Self {
        Self { text: 100, contrast: false, reduce_motion: false, zoom: 1.0, keys: [true; 3] }
    }
}

#[derive(Default)]
pub struct State {
    pub loaded: bool,
    /// As saved (config.toml and Lituus's file), with what gsettings has now.
    pub choices: Choices,
    /// Hyprland's zoom now, when the keys (Super =, Super -) made it other than the one saved:
    /// the page shows it, but never saves it.
    pub live_zoom: Option<f64>,
    /// gsettings is there.
    pub gsettings: bool,
    pub orca: bool,
    /// Orca runs.
    pub reader: bool,
    /// Hyprland runs and doesn't load Lituus's file.
    pub not_loaded: bool,
    /// Where the user's own config binds each of `KEYS` too ("hyprland.lua, line 212"); empty
    /// when it doesn't.
    pub clashes: [String; 3],
    /// Lituus's file, as the page names it ("~/.config/hypr/lituus.lua").
    pub file: String,
    pub error: Option<String>,
    /// The page was opened: read it again.
    pub reread: bool,
    /// Counts the zoom slider's moves: the file is written after the last.
    pub(crate) moves: u64,
}

// ---- reading -------------------------------------------------------------------------------------

thread_local! {
    /// The desktop's text size, which Lituus's own text follows (Type.scale): 1.0 is 100 %.
    pub static TEXT_SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

/// gsettings' text-scaling-factor as Lituus uses it: within what the Text size list offers, and
/// a little around it.
fn text_scale(value: &str) -> Option<f32> {
    let f = value.trim().parse::<f32>().ok()?;
    (f.is_finite() && f > 0.0).then(|| f.clamp(0.5, 3.0))
}

/// Reads the text size now, and again whenever it changes (here or anywhere else), and draws
/// Lituus's text at it: Slint doesn't read GNOME's setting, so without this Lituus stayed at
/// 100 % when the page made everything else larger (the owner, 2026-12-01). dconf says on the
/// session bus when one of GNOME's interface settings changes; no process is left running when
/// Lituus quits. Without gsettings, it stays 100 %.
pub fn follow_text_size(weak: slint::Weak<MainWindow>) {
    let show = move |scale: f32| {
        let _ = weak.upgrade_in_event_loop(move |window| {
            if TEXT_SCALE.get() != scale {
                TEXT_SCALE.set(scale);
                crate::apply_theme(&window);
            }
        });
    };
    std::thread::spawn(move || {
        let read = || gsettings_get(INTERFACE, "text-scaling-factor").and_then(|v| text_scale(&v));
        let mut last = read();
        if let Some(scale) = last {
            show(scale);
        }
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        runtime.block_on(async move {
            let Ok(conn) = zbus::Connection::session().await else { return };
            let Ok(rule) = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface("ca.desrt.dconf.Writer")
                .and_then(|r| r.member("Notify"))
                .map(|r| r.build())
            else {
                return;
            };
            let Ok(mut changes) = zbus::MessageStream::for_match_rule(rule, &conn, Some(16)).await else { return };
            while let Some(Ok(message)) = futures_util::StreamExt::next(&mut changes).await {
                let Ok((prefix, _, _)) = message.body().deserialize::<(String, Vec<String>, String)>() else {
                    continue;
                };
                if !prefix.starts_with("/org/gnome/desktop/interface/") {
                    continue;
                }
                let now = read();
                if now != last {
                    last = now;
                    show(now.unwrap_or(1.0));
                }
            }
        });
    });
}

/// What the page reads when it opens.
pub struct Read {
    /// config.toml's choices, with what gsettings has now (a change made elsewhere shows up).
    pub choices: Choices,
    pub gsettings: bool,
    /// Hyprland's zoom now.
    pub live_zoom: Option<f64>,
    pub orca: bool,
    pub reader: bool,
    pub not_loaded: bool,
    pub clashes: [String; 3],
    pub file: String,
}

/// Where the user's own config (`config`, without Lituus's file) binds each of `KEYS`: the files
/// and lines, named from the config's folder `dir`. Both binds run when one does.
pub fn clashes(config: &lituus_hypr::BindConfig, own: &std::path::Path, dir: &std::path::Path) -> [String; 3] {
    KEYS.map(|k| {
        let keys = lituus_hypr::normalized_keys(k.lua);
        let at: Vec<(std::path::PathBuf, usize)> = config
            .binds
            .iter()
            .filter(|b| {
                !lituus_hypr::same_file(&b.file, own)
                    && b.submap.is_empty()
                    && lituus_hypr::normalized_keys(&b.keys()) == keys
            })
            .map(|b| (b.file.clone(), b.line))
            .collect();
        if at.is_empty() { String::new() } else { crate::setup::lines_named(dir, &at) }
    })
}

/// Reads the page on a thread: gsettings's keys, the zoom Hyprland has now, Orca.
pub fn spawn(weak: slint::Weak<MainWindow>) {
    std::thread::spawn(move || {
        let config = crate::config::load(&crate::config::path()).accessibility;
        let gsettings = gsettings_get(INTERFACE, "text-scaling-factor").is_some();
        let mut choices = Choices {
            text: config.text,
            contrast: config.contrast,
            reduce_motion: config.reduce_motion,
            zoom: config.zoom,
            keys: [config.zoom_in_key, config.zoom_out_key, config.reader_key],
        };
        if gsettings {
            if let Some(f) = gsettings_get(INTERFACE, "text-scaling-factor").and_then(|v| v.parse::<f64>().ok()) {
                choices.text = nearest_text((f * 100.0).round() as u32);
            }
            choices.contrast = gsettings_get(A11Y, "high-contrast").as_deref() == Some("true");
            choices.reduce_motion = gsettings_get(INTERFACE, "enable-animations").as_deref() == Some("false");
        }
        let file = crate::setup::file();
        if write_keys(&file, &choices, crate::setup::command())
            && let Ok(hypr) = lituus_hypr::Hyprland::from_env()
        {
            let _ = hypr.request("reload");
        }
        let config = lituus_hypr::read_binds(&file.dir, file.lua);
        // After the keys were written: Hyprland has read the file again.
        let read = Read {
            choices,
            gsettings,
            live_zoom: live_zoom(),
            orca: crate::power::installed("orca"),
            reader: !crate::power::pids("orca").is_empty(),
            not_loaded: crate::setup::not_loaded(),
            clashes: clashes(&config, &file.path(), &file.dir),
            file: lituus_xdg::shorten_home(&file.path()),
        };
        let w = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| update(&w, |app| loaded(&mut app.access, read)));
    });
}

/// The page read. The zoom it saves stays config.toml's: Hyprland's, when the keys made it
/// another, only shows (`live_zoom`). Taken for the page's own, it was saved with the next
/// change of anything else on the page, though a zoom from the keys isn't saved.
fn loaded(state: &mut State, read: Read) {
    state.live_zoom = read.live_zoom.filter(|z| zoom_text(*z) != zoom_text(read.choices.zoom));
    state.choices = read.choices;
    state.gsettings = read.gsettings;
    state.orca = read.orca;
    state.reader = read.reader;
    state.not_loaded = read.not_loaded;
    state.clashes = read.clashes;
    state.file = read.file;
    state.loaded = true;
    // Read again: a note from before (Orca missing) may no longer hold.
    state.error = None;
}

/// The zoom the page shows: Hyprland's from the keys, else the one saved.
fn shown_zoom(state: &State) -> f64 {
    state.live_zoom.unwrap_or(state.choices.zoom)
}

/// The page's keys (Super =, Super -, Super Alt S) go to Lituus's file as soon as Hyprland loads
/// it, with the choices as they are. They came with the first change on the page, though the page
/// shows them from the start (T-153). They're written again when they call another Lituus (the
/// AppImage was moved, say; T-195). Not while lituus.conf still has the page's part that couldn't
/// be carried over to lituus.lua (R2-4): written here, it would count as set again, and the
/// user's own lines in it would go to lituus.conf.bak after one notice. Whether they were written
/// now.
pub(crate) fn write_keys(file: &lituus_hypr::ConfigFile, choices: &Choices, lituus: &str) -> bool {
    let stale = |old: &str| {
        KEYS.iter().any(|k| {
            old.contains(&format!(" {}", k.args)) && !old.contains(&crate::setup::exec_text(file.lua, lituus, k.args))
        })
    };
    file.loaded()
        && file.read_section(SECTION).is_none_or(|old| stale(&old))
        && !(file.lua && crate::setup::left_in_conf(&file.dir, SECTION))
        && file.write_section(SECTION, &part(choices, file.lua, lituus)).is_ok()
}

fn gsettings_get(schema: &str, key: &str) -> Option<String> {
    let out = Command::new("gsettings").args(["get", schema, key]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn gsettings_set(schema: &str, key: &str, value: &str) -> bool {
    Command::new("gsettings").args(["set", schema, key, value]).status().is_ok_and(|s| s.success())
}

/// The text size listed nearest to `percent`.
fn nearest_text(percent: u32) -> u32 {
    *TEXT_SIZES.iter().min_by_key(|t| t.abs_diff(percent)).unwrap_or(&100)
}

/// Hyprland's cursor zoom now.
fn live_zoom() -> Option<f64> {
    let hypr = lituus_hypr::Hyprland::from_env().ok()?;
    match hypr.option("cursor:zoom_factor").ok()?? {
        lituus_hypr::Value::Number(f) => Some(f),
        _ => None,
    }
}

// ---- writing -------------------------------------------------------------------------------------

/// The zoom, clamped and on a step of 0.1 ("1.5").
fn zoom_text(z: f64) -> String {
    let z = (z.clamp(ZOOM_MIN, ZOOM_MAX) * 10.0).round() / 10.0;
    if z.fract() == 0.0 { format!("{z:.0}") } else { format!("{z:.1}") }
}

/// Qt's font DPI for a text size: 96 at 100 %.
fn qt_dpi(text: u32) -> u32 {
    96 * text / 100
}

/// Lituus's part of the Hyprland config: Qt's text size, animations off, the zoom, and the binds.
/// `lituus` is how the keys start Lituus (setup::command).
pub fn part(c: &Choices, lua: bool, lituus: &str) -> String {
    let comment = if lua { "--" } else { "#" };
    let mut lines = vec![format!(
        "{comment} Written by Lituus ({SECTION}). Change it in Lituus: text size, motion, zoom and the screen reader."
    )];
    if c.text != 100 {
        let dpi = qt_dpi(c.text).to_string();
        lines.push(if lua {
            format!("hl.env(\"QT_FONT_DPI\", {})", lituus_hypr::lua_string(&dpi))
        } else {
            format!("env = QT_FONT_DPI,{dpi}")
        });
    }
    if c.reduce_motion {
        lines.push(if lua {
            "hl.config({ animations = { enabled = false } })".into()
        } else {
            "animations:enabled = false".into()
        });
    }
    if c.zoom > ZOOM_MIN {
        let z = zoom_text(c.zoom);
        lines.push(if lua {
            format!("hl.config({{ cursor = {{ zoom_factor = {z} }} }})")
        } else {
            format!("cursor:zoom_factor = {z}")
        });
    }
    for k in KEYS.iter().zip(c.keys).filter_map(|(k, on)| on.then_some(k)) {
        let command = format!("{lituus} {}", k.args);
        lines.push(if lua {
            format!(
                "hl.bind({}, hl.dsp.exec_cmd({}))",
                lituus_hypr::lua_string(k.lua),
                lituus_hypr::lua_string(&command)
            )
        } else {
            format!("bind = {}, {}, exec, {}", k.mods, k.key, lituus_hypr::hyprlang_text(&command))
        });
    }
    lines.join("\n") + "\n"
}

/// The page's part of lituus.conf as Lua, for when Hyprland moves to hyprland.lua (R2-4): the
/// choices it holds, written again. Its keys may call another Lituus than this one (`lituus`):
/// the part is told by that one, and calls this one in Lua (T-195). None for a part `part`
/// didn't write.
pub fn conf_to_lua(text: &str, lituus: &str) -> Option<String> {
    let value = |name: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(name)?.trim_start().strip_prefix('=').map(|v| v.trim().to_owned()))
    };
    let text_size = match value("env") {
        Some(env) => {
            let dpi: u32 = env.strip_prefix("QT_FONT_DPI,")?.parse().ok()?;
            *TEXT_SIZES.iter().find(|t| qt_dpi(**t) == dpi)?
        }
        None => 100,
    };
    // The keys that are on, and the Lituus they call; with none on, there's none to tell.
    let called = KEYS.map(|k| crate::setup::called_in_conf(text, k.args));
    let choices = Choices {
        text: text_size,
        reduce_motion: value("animations:enabled").is_some(),
        zoom: value("cursor:zoom_factor").map_or(Some(ZOOM_MIN), |z| z.parse().ok())?,
        keys: called.clone().map(|c| c.is_some()),
        ..Choices::default()
    };
    let was = called.into_iter().flatten().next().unwrap_or_else(|| lituus.to_owned());
    lituus_hypr::same_lines(text, &part(&choices, false, &was)).then(|| part(&choices, true, lituus))
}

/// Hyprland's zoom now, live (not in the file).
fn set_live_zoom(z: f64) -> Result<(), String> {
    let hypr = lituus_hypr::Hyprland::from_env().map_err(|e| e.to_string())?;
    let lua = crate::setup::file().lua;
    let z = zoom_text(z);
    if lua {
        hypr.eval(&format!("hl.config({{ cursor = {{ zoom_factor = {z} }} }})")).map_err(|e| e.to_string())
    } else {
        hypr.keyword("cursor:zoom_factor", &z).map_err(|e| e.to_string())
    }
}

/// Hyprland's animations now, live.
fn set_live_animations(on: bool) -> Result<(), String> {
    let hypr = lituus_hypr::Hyprland::from_env().map_err(|e| e.to_string())?;
    if crate::setup::file().lua {
        hypr.eval(&format!("hl.config({{ animations = {{ enabled = {on} }} }})")).map_err(|e| e.to_string())
    } else {
        hypr.keyword("animations:enabled", if on { "1" } else { "0" }).map_err(|e| e.to_string())
    }
}

/// `lituus --zoom in|out`, from the binds: one step, live.
pub fn zoom_key(direction: &str) {
    let now = live_zoom().unwrap_or(ZOOM_MIN);
    let next = if direction == "out" { now - ZOOM_STEP } else { now + ZOOM_STEP };
    let _ = set_live_zoom(next.clamp(ZOOM_MIN, ZOOM_MAX));
}

/// `lituus --screen-reader`, from the bind: Orca on or off.
pub fn reader_key() {
    let on = crate::power::pids("orca").is_empty();
    set_reader(on);
}

/// Orca started or stopped, and GNOME's key that says so (apps read it).
fn set_reader(on: bool) {
    let _ = gsettings_set(APPLICATIONS, "screen-reader-enabled", if on { "true" } else { "false" });
    if on {
        crate::power::start("orca");
    } else {
        for pid in crate::power::pids("orca") {
            let _ = Command::new("kill").arg(pid.to_string()).status();
        }
    }
}

/// Writes the choices: config.toml, gsettings, Hyprland live and Lituus's file; on a thread.
/// (Hyprland reads its config again when the file changes, so a slider being dragged writes it
/// once, after the last move: see `act`.)
fn apply(weak: &slint::Weak<MainWindow>, before: Choices, after: Choices, gsettings: bool) {
    // One write of the file for the four.
    let _ = crate::config::set_all(
        &crate::config::path(),
        "accessibility",
        [
            ("text", toml_edit::Value::from(i64::from(after.text))),
            ("contrast", toml_edit::Value::from(after.contrast)),
            ("reduce_motion", toml_edit::Value::from(after.reduce_motion)),
            ("zoom", toml_edit::Value::from(after.zoom)),
            ("zoom_in_key", toml_edit::Value::from(after.keys[0])),
            ("zoom_out_key", toml_edit::Value::from(after.keys[1])),
            ("reader_key", toml_edit::Value::from(after.keys[2])),
        ],
    );
    let weak = weak.clone();
    std::thread::spawn(move || {
        let mut errors = Vec::new();
        if gsettings {
            if after.text != before.text
                && !gsettings_set(INTERFACE, "text-scaling-factor", &format!("{:.2}", f64::from(after.text) / 100.0))
            {
                errors.push("Couldn't set the text size through gsettings.");
            }
            if after.contrast != before.contrast && !gsettings_set(A11Y, "high-contrast", &after.contrast.to_string()) {
                errors.push("Couldn't set high contrast through gsettings.");
            }
            if after.reduce_motion != before.reduce_motion
                && !gsettings_set(INTERFACE, "enable-animations", &(!after.reduce_motion).to_string())
            {
                errors.push("Couldn't set the apps' animations through gsettings.");
            }
        }
        if after.reduce_motion != before.reduce_motion {
            let _ = set_live_animations(!after.reduce_motion);
        }
        if after.zoom != before.zoom {
            let _ = set_live_zoom(after.zoom);
        }
        let file = crate::setup::file();
        let written = file.write_section(SECTION, &part(&after, file.lua, crate::setup::command())).is_ok();
        if !written {
            errors.push("Couldn't save the change in Lituus's Hyprland file.");
        }
        let w = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| update(&w, |app| applied(&mut app.access, written, &errors)));
        // Shortcuts lists the keys as the file has them now.
        if written {
            crate::shortcuts::refresh(&weak);
        }
    });
}

/// `apply` is done: `written`, Lituus's file was written, and Hyprland reads it again (when the
/// file changes), and with it the zoom saved: a zoom from the keys is gone, and the page no longer
/// shows it.
fn applied(state: &mut State, written: bool, errors: &[&str]) {
    if written {
        state.live_zoom = None;
    }
    if !errors.is_empty() {
        state.error = Some(errors.join(" "));
    }
}

/// What a click on the page does: (verb, number).
pub fn act(weak: &slint::Weak<MainWindow>, state: &mut State, verb: &str, value: f32) {
    let before = state.choices.clone();
    let mut after = before.clone();
    match verb {
        "dismiss" | "copied" => {
            state.error = None;
            return;
        }
        "text" => after.text = TEXT_SIZES.get(value.max(0.0) as usize).copied().unwrap_or(after.text),
        "contrast" => after.contrast = !after.contrast,
        "key" => {
            let Some(on) = after.keys.get_mut(value.max(0.0) as usize) else { return };
            *on = !*on;
        }
        "motion" => after.reduce_motion = !after.reduce_motion,
        // Live at once; saved, and in Lituus's file, after the last move.
        "zoom" => {
            let z = (f64::from(value) * 10.0).round() / 10.0;
            if z == shown_zoom(state) {
                return;
            }
            // Set on the page: saved, the keys' zoom no longer apart.
            state.live_zoom = None;
            state.choices.zoom = z;
            std::thread::spawn(move || {
                let _ = set_live_zoom(z);
            });
            state.moves += 1;
            let ticket = state.moves;
            let weak = weak.clone();
            let gsettings = state.gsettings;
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(700));
                let w = weak.clone();
                let _ = weak.upgrade_in_event_loop(move |_| {
                    update(&w, |app| {
                        if app.access.moves == ticket {
                            let now = app.access.choices.clone();
                            apply(&w, now.clone(), now, gsettings);
                        }
                    })
                });
            });
            return;
        }
        "reader" => {
            if !state.orca {
                state.error = Some("Orca isn't installed.".into());
                return;
            }
            // From whether Orca runs now: its key may have started or stopped it meanwhile.
            let on = crate::power::pids("orca").is_empty();
            state.reader = on;
            std::thread::spawn(move || set_reader(on));
            return;
        }
        _ => return,
    }
    if after == before {
        return;
    }
    state.choices = after.clone();
    apply(weak, before, after, state.gsettings);
}

// ---- the page ------------------------------------------------------------------------------------

fn s(text: impl AsRef<str>) -> SharedString {
    SharedString::from(text.as_ref())
}

/// The sidebar's status.
pub fn status(state: &State) -> String {
    if shown_zoom(state) > ZOOM_MIN {
        "zoom".into()
    } else if state.reader {
        "reader".into()
    } else {
        String::new()
    }
}

pub fn view(state: &State, appearance: &crate::appearance::State) -> AccessView {
    let mut v = AccessView { error: s(state.error.clone().unwrap_or_default()), ..AccessView::default() };
    if !state.loaded {
        v.state = s("loading");
        return v;
    }
    let c = &state.choices;
    let zoom = shown_zoom(state);
    v.state = s("list");
    v.sub = s("Seeing, zoom and the screen reader");
    let mut on = Vec::new();
    if c.text > 100 {
        on.push("Larger text");
    }
    if c.contrast {
        on.push("High contrast");
    }
    if c.reduce_motion {
        on.push("Reduced motion");
    }
    let on = on.join(" · ").to_lowercase();
    v.hero = HeroInfo {
        icon: s("access"),
        name: s(if zoom > ZOOM_MIN { format!("Zoom {}×", zoom_text(zoom)) } else { "No zoom".into() }),
        meta: s(if on.is_empty() { "Nothing turned on".to_owned() } else { capitalised(&on) }),
        tone: s(if on.is_empty() && zoom <= ZOOM_MIN { "muted" } else { "accent" }),
        detail: s(if state.reader { "screen reader on" } else { "screen reader off" }),
    };
    v.gsettings = state.gsettings;
    v.texts = model(TEXT_SIZES.iter().map(|t| s(format!("{t} %"))).collect());
    v.text = TEXT_SIZES.iter().position(|t| *t == c.text).map_or(0, |i| i as i32);
    v.contrast = c.contrast;
    v.motion = c.reduce_motion;
    v.zoom = zoom as f32;
    v.zoom_text = s(format!("{}×", zoom_text(zoom)));
    v.orca = state.orca;
    v.reader = state.reader;
    v.not_loaded = state.not_loaded;
    v.keys_on = model(c.keys.to_vec());
    // Only while Lituus's key is on: off, the user's own runs alone.
    v.clashes = model(
        state
            .clashes
            .iter()
            .zip(KEYS.iter().zip(c.keys))
            .map(|(at, (k, on))| {
                s(if on && !at.is_empty() {
                    format!("Your config uses {} too: {at}", k.caps.join(" "))
                } else {
                    String::new()
                })
            })
            .collect(),
    );
    v.keys_note = s(format!(
        "The three keys are Lituus's, in its own file ({}); Shortcuts lists them as Lituus's. Turn one off to leave \
         its key to you.",
        if state.file.is_empty() { "lituus.lua" } else { &state.file }
    ));
    let (sizes, at) = crate::appearance::cursor_choices(appearance);
    v.cursor_sizes = model(sizes.iter().map(s).collect());
    v.cursor_size = at;
    v
}

fn capitalised(text: &str) -> String {
    let mut c = text.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

pub fn render(window: &MainWindow, state: &State, appearance: &crate::appearance::State) {
    window.set_access(view(state, appearance));
}

#[cfg(test)]
mod tests {
    use slint::Model as _;

    use super::*;

    /// gsettings' value, as `get` prints it, becomes Lituus's text size; anything else is left
    /// alone (the size stays as it is).
    #[test]
    fn the_text_size_is_read_as_gsettings_prints_it() {
        assert_eq!(text_scale("1.25"), Some(1.25));
        assert_eq!(text_scale("1.5\n"), Some(1.5));
        assert_eq!(text_scale("10.0"), Some(3.0));
        assert_eq!(text_scale("0.0"), None);
        assert_eq!(text_scale("nan"), None);
        assert_eq!(text_scale("No such key"), None);
    }

    /// Lituus's text and the controls with text in them grow with the text size; icon buttons
    /// don't. Drawn again at once, in the popup too.
    #[test]
    fn lituus_text_follows_the_text_size() {
        use slint::ComponentHandle;
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        let (ty, size) = (window.global::<crate::Type>(), window.global::<crate::Size>());
        assert_eq!((ty.get_body(), size.get_button(), size.get_icon_button()), (13.0, 34.0, 32.0));
        TEXT_SCALE.set(1.5);
        crate::apply_theme(&window);
        assert_eq!((ty.get_body(), ty.get_page_title(), size.get_button()), (19.5, 45.0, 42.0));
        assert_eq!(size.get_icon_button(), 32.0);
        TEXT_SCALE.set(1.0);
    }

    #[test]
    fn lituus_file_part_in_both_languages() {
        let c = Choices { text: 125, contrast: true, reduce_motion: true, zoom: 1.5, ..Choices::default() };
        let lua = part(&c, true, "lituus");
        assert!(lua.starts_with("-- Written by Lituus (Accessibility)."), "{lua}");
        assert!(lua.contains("hl.env(\"QT_FONT_DPI\", \"120\")"), "{lua}");
        assert!(lua.contains("hl.config({ animations = { enabled = false } })"), "{lua}");
        assert!(lua.contains("hl.config({ cursor = { zoom_factor = 1.5 } })"), "{lua}");
        assert!(lua.contains(r#"hl.bind("SUPER + equal", hl.dsp.exec_cmd("lituus --zoom in"))"#), "{lua}");
        assert!(lua.contains(r#"hl.bind("SUPER + ALT + S", hl.dsp.exec_cmd("lituus --screen-reader"))"#), "{lua}");
        let conf = part(&c, false, "lituus");
        assert!(conf.contains("env = QT_FONT_DPI,120") && conf.contains("animations:enabled = false"), "{conf}");
        assert!(
            conf.contains("cursor:zoom_factor = 1.5") && conf.contains("bind = SUPER, minus, exec, lituus --zoom out"),
            "{conf}"
        );
        // Nothing turned on: only the binds.
        let plain = part(&Choices::default(), true, "lituus");
        assert!(
            !plain.contains("QT_FONT_DPI") && !plain.contains("animations") && !plain.contains("zoom_factor"),
            "{plain}"
        );
    }

    /// A key turned off isn't in Lituus's file: the key is the user's again (D-115). Its part of
    /// lituus.conf is still told as Lituus's when Hyprland moves to Lua, whichever keys are on.
    #[test]
    fn a_key_turned_off_isnt_bound() {
        let c = Choices { keys: [true, false, false], ..Choices::default() };
        let lua = part(&c, true, "lituus");
        assert!(lua.contains("--zoom in") && !lua.contains("--zoom out") && !lua.contains("--screen-reader"), "{lua}");
        let conf = part(&Choices { keys: [false, true, true], ..Choices::default() }, false, "/opt/Lituus.AppImage");
        assert!(
            !conf.contains("--zoom in")
                && conf.contains("bind = SUPER ALT, S, exec, /opt/Lituus.AppImage --screen-reader")
        );
        assert_eq!(
            conf_to_lua(&conf, "lituus"),
            Some(part(&Choices { keys: [false, true, true], ..Choices::default() }, true, "lituus"))
        );
        let none = Choices { zoom: 2.0, keys: [false; 3], ..Choices::default() };
        let conf = part(&none, false, "lituus");
        assert!(!conf.contains("bind"), "{conf}");
        assert_eq!(conf_to_lua(&conf, "lituus"), Some(part(&none, true, "lituus")));
    }

    /// Where the user's own config binds one of the keys too, the page says so while Lituus's
    /// key is on: both would run. Lituus's own file and submaps don't count.
    #[test]
    fn a_key_the_users_config_uses_too_is_noted() {
        let dir = std::path::Path::new("/home/me/.config/hypr");
        let lua = |file: &str, text: &str| lituus_hypr::parse_lua(text, &dir.join(file)).binds;
        let mut config = lituus_hypr::BindConfig::default();
        config.binds.extend(lua(
            "hyprland.lua",
            "hl.bind(\"SUPER + equal\", hl.dsp.exec_cmd(\"wl-zoom\"))\n\
             hl.define_submap(\"resize\", function()\n  hl.bind(\"SUPER + minus\", hl.dsp.exec_cmd(\"x\"))\nend)\n",
        ));
        config.binds.extend(lua("lituus.lua", "hl.bind(\"SUPER + equal\", hl.dsp.exec_cmd(\"lituus --zoom in\"))\n"));
        config.binds.extend(lua("keys.lua", "\n\n\nhl.bind(\"SUPER + ALT + s\", hl.dsp.exec_cmd(\"orca\"))\n"));
        let found = clashes(&config, &dir.join("lituus.lua"), dir);
        assert_eq!(found, ["hyprland.lua, line 1".to_owned(), String::new(), "keys.lua, line 4".to_owned()]);
        let mut state =
            State { loaded: true, clashes: found, file: "~/.config/hypr/lituus.lua".into(), ..State::default() };
        state.choices.keys = [true, true, false];
        let v = view(&state, &crate::appearance::State::default());
        let clashes: Vec<String> = v.clashes.iter().map(String::from).collect();
        assert_eq!(clashes, ["Your config uses Super = too: hyprland.lua, line 1", "", ""]);
        assert!(v.keys_note.contains("(~/.config/hypr/lituus.lua)"), "{}", v.keys_note);
    }

    #[test]
    fn the_keys_are_written_once_hyprland_loads_lituus_file() {
        let dir = std::env::temp_dir().join(format!("lituus-access-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = lituus_hypr::ConfigFile::new(&dir, true);
        let choices = Choices::default();
        // Not loaded: nothing is written, as before Set up….
        std::fs::write(dir.join("hyprland.lua"), "hl.config({})\n").unwrap();
        assert!(!write_keys(&file, &choices, "lituus"));
        assert!(file.read().is_none());
        // Loaded: the keys, without a change on the page, and only once.
        std::fs::write(dir.join("hyprland.lua"), "hl.config({})\nrequire(\"lituus\")\n").unwrap();
        assert!(write_keys(&file, &choices, "lituus"));
        let text = file.read_section(SECTION).unwrap();
        assert!(text.contains("lituus --zoom in") && text.contains("lituus --screen-reader"), "{text}");
        assert!(!write_keys(&file, &Choices { zoom: 2.0, ..Choices::default() }, "lituus"), "already there");
        assert!(!file.read().unwrap().contains("zoom_factor"));
        // Lituus moved: the keys call it where it is now (T-195).
        assert!(write_keys(&file, &choices, "'/home/me/Lituus x.AppImage'"));
        let text = file.read_section(SECTION).unwrap();
        assert!(text.contains("Lituus x.AppImage' --zoom in") && !text.contains("\"lituus --zoom in"), "{text}");
        assert!(!write_keys(&file, &choices, "'/home/me/Lituus x.AppImage'"), "written once");
        // With Zoom in turned off, a move is still seen by the other keys, and the key stays off.
        let off = Choices { keys: [false, true, true], ..Choices::default() };
        file.write_section(SECTION, &part(&off, true, "'/home/me/Lituus x.AppImage'")).unwrap();
        assert!(write_keys(&file, &off, "lituus"));
        let text = file.read_section(SECTION).unwrap();
        assert!(text.contains("\"lituus --zoom out") && !text.contains("--zoom in"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A zoom from the keys (Super =) shows on the page but isn't saved: the page took
    /// Hyprland's zoom for its own when it opened, so the next change of anything else on it
    /// (high contrast, say) wrote the keys' zoom to config.toml and Lituus's file, and Hyprland
    /// started zoomed in from then on.
    #[test]
    fn the_keys_zoom_shows_but_isnt_saved() {
        let read = |saved: f64, live: Option<f64>| Read {
            choices: Choices { zoom: saved, ..Choices::default() },
            gsettings: false,
            live_zoom: live,
            orca: false,
            reader: false,
            not_loaded: false,
            clashes: Default::default(),
            file: String::new(),
        };
        let mut state = State::default();
        loaded(&mut state, read(1.0, Some(2.0)));
        // What the page writes with its next change is the zoom saved.
        assert_eq!(state.choices.zoom, 1.0);
        assert!(!part(&state.choices, true, "lituus").contains("zoom_factor"));
        // What it shows is Hyprland's.
        let v = view(&state, &crate::appearance::State::default());
        assert_eq!(v.zoom_text, "2×");
        assert_eq!(v.hero.name, "Zoom 2×");
        assert_eq!(status(&state), "zoom");
        // Hyprland at the zoom saved: nothing from the keys.
        let mut same = State::default();
        loaded(&mut same, read(1.5, Some(1.5)));
        assert_eq!((same.choices.zoom, same.live_zoom), (1.5, None));
        // Another change on the page wrote Lituus's file: Hyprland read it again, at the zoom
        // saved, and the page says so. When the file couldn't be written, the keys' zoom stays.
        applied(&mut state, false, &["Couldn't save the change in Lituus's Hyprland file."]);
        assert_eq!(view(&state, &crate::appearance::State::default()).zoom_text, "2×");
        assert!(state.error.is_some());
        applied(&mut state, true, &[]);
        assert_eq!(state.live_zoom, None);
        assert_eq!(view(&state, &crate::appearance::State::default()).zoom_text, "1×");
    }

    #[test]
    fn sizes_and_zoom_steps() {
        assert_eq!(nearest_text(124), 125);
        assert_eq!(nearest_text(100), 100);
        assert_eq!(nearest_text(300), 200);
        assert_eq!(qt_dpi(125), 120);
        assert_eq!(zoom_text(1.5), "1.5");
        assert_eq!(zoom_text(2.0), "2");
        assert_eq!(zoom_text(9.0), "4");
        assert_eq!(zoom_text(0.5), "1");
    }
}
