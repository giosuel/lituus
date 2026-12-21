//! The Displays page: Hyprland's monitors (lituus-hypr), edited on a copy of their rules; Apply
//! sets them live and asks to keep them, and only then writes the Displays part of
//! ~/.config/hypr/lituus.lua. Without an answer within 15 seconds the old settings come back,
//! so a black screen fixes itself.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lituus_hypr::{
    ConfigFile, Hyprland, Mode, Monitor, MonitorRule, Set, Setting, Version, WorkspaceRule, config_dir, scale_is_valid,
    valid_scales,
};
use slint::{ModelRc, SharedString, VecModel};

use crate::profiles::{self, Profile, Store, StoredMonitor, StoredWorkspace};
use crate::{
    Confirm, Confirmed, DisplaysRows, DisplaysView, DragSnap, LayoutMonitor, MainWindow, ProfileRow, WorkspaceRow,
    rows, update,
};

/// The workspaces the Workspaces tab lists.
const WORKSPACES: usize = 10;

/// How long Apply waits for Keep.
pub const KEEP_FOR: Duration = Duration::from_secs(15);

/// The name of the Displays part of Lituus's file.
const SECTION: &str = lituus_hypr::parts::DISPLAYS;

#[derive(Default)]
pub struct State {
    hypr: Option<Hyprland>,
    pub not_running: bool,
    pub error: Option<String>,
    file: Option<ConfigFile>,
    loaded: bool,
    /// The monitor rules of the user's config that run after Lituus's file
    /// (`ConfigFile::later_in`), and so win over its rules.
    later: Vec<Setting>,
    monitors: Vec<Monitor>,
    /// The rules as the monitors are now, and as edited.
    live: Vec<MonitorRule>,
    edit: Vec<MonitorRule>,
    selected: usize,
    /// After Apply: until when to wait for Keep, and what to go back to.
    keep: Option<(Instant, Vec<MonitorRule>)>,
    /// The rules Apply sent, until Hyprland's monitors are read again: Keep in between saves
    /// these, not the monitors from before.
    applied: Option<Vec<MonitorRule>>,
    /// The workspace bindings Hyprland has after the last Apply; changes it can't take live
    /// (`WsLive`) aren't in them.
    ws_applied: Vec<StoredWorkspace>,
    /// What the page has to say about a change that isn't live (workspaces waiting for Hyprland
    /// to read its config).
    note: Option<String>,
    /// The error came from reading the monitors: the next good read clears it.
    read_failed: bool,
    /// Hyprland's version, for what it takes live.
    version: Option<Version>,
    pub config_open: bool,
    /// The page's part of the file, as last written or read.
    saved: Option<String>,
    /// displays.toml, and the workspace bindings as edited.
    store: Store,
    store_read: bool,
    /// Why displays.toml couldn't be read ("line 16: unknown field `transfrom`"): until it can,
    /// the page says so and nothing is saved to it, which would replace every profile in it.
    store_error: Option<String>,
    ws_edit: Vec<StoredWorkspace>,
    /// Workspace bindings before the last Apply, to go back to.
    ws_before: Option<Vec<StoredWorkspace>>,
    /// The page's own settings as edited, while they differ from displays.toml.
    options: Option<Options>,
    /// What was typed into a field and couldn't be used, by field ("x", "reserved:2", "scale"):
    /// the field keeps it, marked, and the monitor keeps its value.
    drafts: Vec<(String, String)>,
    /// "Other…" is chosen for the scale, so its field shows.
    other_scale: bool,
    /// Where Hyprland's config and displays.toml are, if not the usual places (for tests).
    hypr_dir: Option<PathBuf>,
    store_path: Option<PathBuf>,
}

/// The settings of the page itself, which wait for Apply like everything else on it: switching
/// profiles on hotplug, naming monitors by description, and each profile's "Switch by itself"
/// and command, by the profile's name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Options {
    hotplug: bool,
    by_description: bool,
    profiles: Vec<(String, bool, String)>,
}

impl Options {
    fn of(store: &Store) -> Self {
        Self {
            hotplug: store.switch_on_hotplug,
            by_description: store.name_by_description,
            profiles: store.profiles.iter().map(|p| (p.name.clone(), p.auto, p.exec.clone())).collect(),
        }
    }

    /// Profile `p`'s "by itself" and command as edited.
    fn profile(&self, p: &Profile) -> (bool, String) {
        self.profiles.iter().find(|e| e.0 == p.name).map_or_else(|| (p.auto, p.exec.clone()), |e| (e.1, e.2.clone()))
    }
}

/// How Hyprland takes workspace rules live. Each version merges a rule into the one it has for
/// the workspace, and only reading its config again takes rules away. Before 0.55 (hyprlang) the
/// first monitor stays and default and persistent can only be turned on; 0.55 takes a new monitor,
/// and either of them turned off when that's said; 0.56 can also turn a rule off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WsLive {
    Hyprlang,
    Lua,
    Unbind,
}

impl State {
    fn lua(&self) -> bool {
        self.file.as_ref().is_none_or(|f| f.lua)
    }

    fn ws_live(&self) -> WsLive {
        if !self.lua() {
            WsLive::Hyprlang
        } else if self.version.as_ref().is_none_or(|v| v.at_least(0, 56)) {
            WsLive::Unbind
        } else {
            WsLive::Lua
        }
    }

    /// The file's text for these rules, as Lituus writes it (see `written`).
    fn text(&self, rules: &[MonitorRule]) -> String {
        self.text_with(rules, &[])
    }

    /// The file's text for these rules; `switched_off` are monitors just switched off in Lituus.
    fn text_with(&self, rules: &[MonitorRule], switched_off: &[String]) -> String {
        let profile = self.store.active(rules).map(|i| self.store.profiles[i].name.clone());
        let ws = self.named_workspaces(&self.store.workspaces);
        let written = self.written(rules, switched_off);
        lituus_hypr::file(self.lua(), profile.as_deref(), &self.named_rules(&written), &ws)
    }

    /// The rules Lituus's file gets. A monitor that's off is written off only when it was switched
    /// off in Lituus: in `switched_off`, or off in the file Lituus wrote before. One Hyprland
    /// switched off by itself (one that dropped out and came back at login) is left out, so the
    /// rest of the config decides: written off, it stayed off at every start (2026-11-28).
    fn written(&self, rules: &[MonitorRule], switched_off: &[String]) -> Vec<MonitorRule> {
        let was_off: Vec<String> = self
            .saved
            .as_deref()
            .map(lituus_hypr::unreported)
            .unwrap_or_default()
            .into_iter()
            .filter(|u| u.off)
            .map(|u| u.output)
            .collect();
        rules
            .iter()
            .filter(|r| {
                !r.disabled
                    || switched_off.contains(&r.output)
                    || was_off.iter().any(|o| *o == r.output || *o == self.named(&r.output))
            })
            .cloned()
            .collect()
    }

    /// How the written and applied rules name a monitor that the page knows by its selector:
    /// as that (`desc:…` when it has a serial), or by its port when "Name monitors by
    /// description" is off. Profiles and workspaces keep the selector, so they match either way.
    fn named(&self, selector: &str) -> String {
        match self.monitors.iter().find(|m| m.selector(&self.monitors) == selector) {
            Some(m) if !self.store.name_by_description => m.name.clone(),
            _ => selector.to_owned(),
        }
    }

    fn named_rules(&self, rules: &[MonitorRule]) -> Vec<MonitorRule> {
        rules
            .iter()
            .map(|r| MonitorRule {
                output: self.named(&r.output),
                mirror: r.mirror.as_deref().map(|m| self.named(m)),
                ..r.clone()
            })
            .collect()
    }

    fn named_workspaces(&self, workspaces: &[StoredWorkspace]) -> Vec<WorkspaceRule> {
        workspaces.iter().map(|w| WorkspaceRule { monitor: self.named(&w.monitor), ..w.rule() }).collect()
    }

    /// Apply is waiting for Keep.
    pub fn keep_pending(&self) -> bool {
        self.keep.is_some()
    }

    fn dirty(&self) -> bool {
        self.edit != self.live || self.ws_edit != self.store.workspaces || self.options_changed() > 0
    }

    fn options(&self) -> Options {
        self.options.clone().unwrap_or_else(|| Options::of(&self.store))
    }

    /// Edits the page's own settings; they wait for Apply.
    fn edit_options(&mut self, change: impl FnOnce(&mut Options)) {
        let mut options = self.options();
        change(&mut options);
        self.options = (options != Options::of(&self.store)).then_some(options);
    }

    /// How many of the page's own settings differ from displays.toml.
    fn options_changed(&self) -> usize {
        let Some(o) = &self.options else { return 0 };
        let profiles = self.store.profiles.iter().filter(|p| o.profile(p) != (p.auto, p.exec.clone())).count();
        usize::from(o.hotplug != self.store.switch_on_hotplug)
            + usize::from(o.by_description != self.store.name_by_description)
            + profiles
    }

    /// Writes the page's own settings to displays.toml.
    fn apply_options(&mut self) {
        let Some(o) = self.options.take() else { return };
        self.store.switch_on_hotplug = o.hotplug;
        self.store.name_by_description = o.by_description;
        for p in &mut self.store.profiles {
            (p.auto, p.exec) = o.profile(p);
        }
        save_store(self);
    }

    fn draft(&self, field: &str) -> Option<&str> {
        self.drafts.iter().find(|d| d.0 == field).map(|d| d.1.as_str())
    }

    /// Forgets a field's unusable text, or keeps `text` for it.
    fn set_draft(&mut self, field: String, text: Option<&str>) {
        self.drafts.retain(|d| d.0 != field);
        if let Some(text) = text {
            self.drafts.push((field, text.to_owned()));
        }
    }

    /// Forgets what was typed and not used, and goes back to the scale's own entry.
    fn forget_drafts(&mut self) {
        self.drafts.clear();
        self.other_scale = false;
    }
}

/// Reads Hyprland's monitors (on a thread: the socket may take a moment).
pub fn refresh(weak: &slint::Weak<MainWindow>) {
    refresh_then(weak, false);
}

/// After a monitor came or went: reads the monitors, then switches to the profile made for
/// exactly those, if there is one.
pub fn hotplugged(weak: &slint::Weak<MainWindow>) {
    refresh_then(weak, true);
}

fn refresh_then(weak: &slint::Weak<MainWindow>, switch: bool) {
    let weak = weak.clone();
    std::thread::spawn(move || {
        let mut version = None;
        let read = (|| {
            let h = Hyprland::from_env()?;
            version = h.version().ok();
            let lua = lituus_hypr::reads_lua(version.as_ref(), &config_dir());
            let monitors = h.monitors()?;
            Ok::<_, lituus_hypr::Error>(Read::with_config(h, &config_dir(), lua, monitors))
        })();
        let w = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| {
            let w2 = w.clone();
            update(&w, move |app| {
                if version.is_some() {
                    app.displays.version = version;
                }
                loaded(&mut app.displays, read);
                if switch {
                    auto_switch(&w2, &mut app.displays);
                }
            })
        });
    });
}

/// Switches to the auto profile for the monitors plugged in, unless they already show it.
fn auto_switch(weak: &slint::Weak<MainWindow>, state: &mut State) {
    if !state.store.switch_on_hotplug || state.keep.is_some() {
        return;
    }
    let connected: Vec<String> = state.monitors.iter().map(|m| m.selector(&state.monitors)).collect();
    let Some(profile) = state.store.matching(&connected).cloned() else { return };
    let rules = profile_rules(state, &profile);
    let ws = profile.workspaces.clone();
    if profiles::same_layout(&rules, &state.live) && ws == state.store.workspaces {
        return;
    }
    let changed = changes(&state.live, &rules);
    let (send_ws, unbind, after) = workspace_changes(&state.ws_applied, &ws, state.ws_live());
    state.edit = rules.clone();
    state.ws_edit = ws.clone();
    state.ws_applied = after.clone();
    state.store.workspaces = ws;
    save_store(state);
    send(weak, state, changed, send_ws, unbind);
    // Not over a Displays part still in lituus.conf that couldn't be carried over to lituus.lua
    // (R2-4): only the user resolves that, or its lines would go to .bak behind their back.
    if let Some(file) = &state.file
        && !(file.lua && lituus_hypr::parts::left_in_conf(&file.dir, SECTION))
    {
        // The monitors the profile has off are off by choice.
        let off: Vec<String> = rules.iter().filter(|r| r.disabled).map(|r| r.output.clone()).collect();
        let text = state.text_with(&rules, &off);
        if file.write_section(SECTION, &text).is_ok() {
            state.saved = Some(text);
        }
    }
    if workspaces_changed(&after, &state.store.workspaces) > 0 {
        let loaded = state.loaded;
        reload_for_workspaces(weak, state, loaded);
    }
    if let Some(h) = &state.hypr {
        let _ = h.notify(1, 4000, &format!("Lituus: switched to {}", profile.name));
    }
    if !profile.exec.trim().is_empty() {
        let _ = std::process::Command::new("sh").arg("-c").arg(&profile.exec).spawn();
    }
}

/// A profile's rules for the monitors plugged in now (in the page's order); a monitor the
/// profile doesn't have keeps its rule.
fn profile_rules(state: &State, profile: &Profile) -> Vec<MonitorRule> {
    state
        .live
        .iter()
        .map(|r| profile.monitors.iter().find(|m| m.output == r.output).map_or_else(|| r.clone(), StoredMonitor::rule))
        .collect()
}

fn save_store(state: &mut State) {
    // The file Lituus couldn't read stays as it is (the page says why).
    if state.store_error.is_some() {
        return;
    }
    let path = state.store_path.clone().unwrap_or_else(profiles::path);
    if let Err(e) = profiles::save(&path, &state.store) {
        state.error = Some(format!("Couldn't save the profiles: {e}"));
    }
}

/// Hyprland's monitors, and what its config does about Lituus's file, read together off the
/// window's thread: the config is read whole (R7-7).
struct Read {
    hypr: Hyprland,
    lua: bool,
    monitors: Vec<Monitor>,
    around: lituus_hypr::Around,
}

impl Read {
    /// The monitors read from `hypr`, with Hyprland's config in `dir` read now.
    fn with_config(hypr: Hyprland, dir: &Path, lua: bool, monitors: Vec<Monitor>) -> Read {
        let around = ConfigFile::new(dir, lua).around();
        Read { hypr, lua, monitors, around }
    }
}

fn loaded(state: &mut State, read: Result<Read, lituus_hypr::Error>) {
    // Read once; one that couldn't be read is tried again, so a fixed file is taken (but not in
    // the middle of an edit, which it would undo).
    let retry = state.store_error.is_some() && state.keep.is_none() && !state.dirty();
    if !state.store_read || retry {
        let path = state.store_path.clone().unwrap_or_else(profiles::path);
        match profiles::load(&path) {
            Ok(store) => {
                state.store = store;
                state.ws_edit = state.store.workspaces.clone();
                state.ws_applied = state.store.workspaces.clone();
                state.store_error = None;
            }
            Err(e) => {
                if state.store_error.is_none() {
                    eprintln!("lituus: can't read {}: {e}", path.display());
                }
                state.store_error = Some(e);
            }
        }
        state.store_read = true;
    }
    match read {
        Ok(Read { hypr: h, lua, mut monitors, around }) => {
            if state.read_failed {
                state.error = None;
                state.read_failed = false;
            }
            // Hyprland has the monitors as applied now: Keep saves them.
            state.applied = None;
            // The selected monitor stays selected when the order changes (by position: an
            // Apply that moved it left).
            let selected = state.monitors.get(state.selected).map(|m| m.name.clone());
            monitors.sort_by_key(|m| (m.disabled, m.x, m.y));
            let file = ConfigFile::new(state.hypr_dir.clone().unwrap_or_else(config_dir), lua);
            state.loaded = around.loaded;
            state.later = around.later.into_iter().filter(|s| matches!(s.what, Set::Monitor(..))).collect();
            // Lituus's own file, read here: a part written after the read started is the one.
            state.saved = file.read_section(SECTION);
            state.file = Some(file);
            state.hypr = Some(h);
            state.not_running = false;
            let mut live: Vec<MonitorRule> = monitors.iter().map(|m| MonitorRule::from_monitor(m, &monitors)).collect();
            // Hyprland doesn't report a monitor's VRR setting or reserved area: they stay as last
            // read or applied, or else come from Lituus's file.
            let written = state.saved.as_deref().map(lituus_hypr::unreported).unwrap_or_default();
            for (r, m) in live.iter_mut().zip(&monitors) {
                if let Some(old) = state.live.iter().find(|o| o.output == r.output) {
                    (r.vrr, r.reserved) = (old.vrr, old.reserved);
                } else if let Some(w) = written.iter().find(|w| w.output == r.output || w.output == m.name) {
                    (r.vrr, r.reserved) = (w.vrr, w.reserved);
                }
            }
            // Keep edits in progress across a refresh, unless the monitors changed. A change made
            // outside Lituus isn't an edit.
            let editing = state.dirty();
            state.live = live;
            let same = state.edit.len() == state.live.len()
                && state.edit.iter().zip(&state.live).all(|(a, b)| a.output == b.output);
            if !same || state.keep.is_none() && !editing {
                state.edit = state.live.clone();
            }
            state.monitors = monitors;
            state.selected = selected
                .and_then(|name| state.monitors.iter().position(|m| m.name == name))
                .unwrap_or(state.selected)
                .min(state.monitors.len().saturating_sub(1));
        }
        Err(lituus_hypr::Error::NotRunning) => {
            state.not_running = true;
            state.monitors.clear();
        }
        Err(e) => {
            state.error = Some(e.to_string());
            state.read_failed = true;
        }
    }
}

/// Sets rules live, on a thread, then reads the monitors again; `unbind` are workspaces whose
/// rule goes (`WsLive::Unbind`).
fn send(
    weak: &slint::Weak<MainWindow>,
    state: &mut State,
    rules: Vec<MonitorRule>,
    workspaces: Vec<StoredWorkspace>,
    unbind: Vec<String>,
) {
    // Hyprland doesn't report these back; the next read keeps them from here.
    for r in &rules {
        if let Some(l) = state.live.iter_mut().find(|l| l.output == r.output) {
            (l.vrr, l.reserved) = (r.vrr, r.reserved);
        }
    }
    let Some(sending) = sending(state, rules, workspaces, unbind) else { return };
    let weak = weak.clone();
    let _ = worker().send(Box::new(move || {
        let error = sending.run();
        // Hyprland applies on its next frame.
        std::thread::sleep(Duration::from_millis(300));
        let h = sending.h;
        let read = h.monitors().map(|m| Read::with_config(h.clone(), &sending.dir, sending.lua, m));
        let w = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| {
            update(&w, move |app| {
                loaded(&mut app.displays, read);
                if error.is_some() {
                    app.displays.error = error;
                    app.displays.read_failed = false;
                }
            })
        });
    }));
}

/// The rules go to Hyprland one batch at a time, in the order they were sent, with the read
/// after each: a Revert right after Apply mustn't reach Hyprland before the Apply does.
fn worker() -> &'static std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>> {
    static WORKER: std::sync::OnceLock<std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>> = std::sync::OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        std::thread::spawn(move || {
            for job in rx {
                job();
            }
        });
        tx
    })
}

/// Rules on their way to Hyprland, named as in the file, so a rule applied now replaces the one
/// Hyprland read from it.
struct Sending {
    h: Hyprland,
    /// Hyprland's config folder, read again with the monitors.
    dir: PathBuf,
    lua: bool,
    version: Option<Version>,
    rules: Vec<MonitorRule>,
    workspaces: Vec<WorkspaceRule>,
    unbind: Vec<String>,
}

fn sending(state: &State, rules: Vec<MonitorRule>, ws: Vec<StoredWorkspace>, unbind: Vec<String>) -> Option<Sending> {
    Some(Sending {
        h: state.hypr.clone()?,
        dir: state.hypr_dir.clone().unwrap_or_else(config_dir),
        lua: state.lua(),
        version: state.version.clone(),
        rules: state.named_rules(&rules),
        workspaces: state.named_workspaces(&ws),
        unbind,
    })
}

impl Sending {
    /// Sends the rules; what Hyprland said no to, if anything.
    fn run(&self) -> Option<String> {
        let h = &self.h;
        let mut error = None;
        let vrr_global = if self.lua { vrr_global(h, self.version.as_ref()) } else { None };
        for r in &self.rules {
            let result = if self.lua {
                h.eval(&r.lua_live(vrr_global))
            } else {
                h.keyword("monitor", &r.hyprlang()).and_then(|()| match r.hyprlang_reserved() {
                    Some(reserved) => h.keyword("monitor", &reserved),
                    None => Ok(()),
                })
            };
            if let Err(e) = result {
                error = Some(format!("Hyprland didn't take the settings for {}: {e}", r.output));
            }
        }
        for name in &self.unbind {
            if let Err(e) = h.eval(&WorkspaceRule::lua_unbind(name)) {
                error = Some(format!("Hyprland didn't unbind workspace {name}: {e}"));
            }
        }
        for w in &self.workspaces {
            let result = if self.lua { h.eval(&w.lua_live()) } else { h.keyword("workspace", &w.hyprlang()) };
            if let Err(e) = result {
                error = Some(format!("Hyprland didn't take the rule for workspace {}: {e}", w.workspace));
            }
        }
        error
    }
}

/// What stands for VRR's "Global setting" in a live rule: -1 from Hyprland 0.56 on; 0.55 takes
/// only 0–3, so there it's misc:vrr's value now.
fn vrr_global(h: &Hyprland, version: Option<&Version>) -> Option<i8> {
    if version.is_none_or(|v| v.at_least(0, 56)) {
        return Some(-1);
    }
    match h.option("misc:vrr") {
        Ok(Some(lituus_hypr::Value::Number(n))) => Some(n as i8),
        _ => None,
    }
}

/// Going from workspace bindings `from` to `to` live: the rules to send, the workspaces to
/// unbind, and the bindings Hyprland has afterwards. What it can't take live (`WsLive`) stays as
/// in `from` there, until it reads its config again.
#[allow(clippy::type_complexity)]
fn workspace_changes(
    from: &[StoredWorkspace],
    to: &[StoredWorkspace],
    live: WsLive,
) -> (Vec<StoredWorkspace>, Vec<String>, Vec<StoredWorkspace>) {
    let mut names: Vec<&str> = from.iter().chain(to).map(|w| w.workspace.as_str()).collect();
    names.sort_by_key(|n| (n.parse::<u32>().unwrap_or(u32::MAX), n.to_string()));
    names.dedup();
    let (mut send, mut unbind, mut after) = (Vec::new(), Vec::new(), Vec::new());
    for n in names {
        let a = from.iter().find(|w| w.workspace == n);
        let b = to.iter().find(|w| w.workspace == n);
        match (a, b) {
            (Some(_), None) if live == WsLive::Unbind => unbind.push(n.to_owned()),
            (Some(a), None) => after.push(a.clone()),
            (Some(a), Some(b)) if a == b => after.push(a.clone()),
            (Some(a), Some(b))
                if live == WsLive::Hyprlang
                    && (a.monitor != b.monitor || a.default && !b.default || a.persistent && !b.persistent) =>
            {
                after.push(a.clone());
            }
            (_, Some(b)) => {
                send.push(b.clone());
                after.push(b.clone());
            }
            (None, None) => {}
        }
    }
    (send, unbind, after)
}

/// Workspace changes Hyprland didn't take live take effect when it reads its config. Lituus asks
/// it to when that's `safe` (its config loads Lituus's file, and the file has what's live: a
/// reload also puts the monitors back as the config has them); otherwise the page says so.
fn reload_for_workspaces(weak: &slint::Weak<MainWindow>, state: &mut State, safe: bool) {
    if !safe {
        state.note = Some("Saved; the workspaces change when Hyprland reads Lituus's file again".into());
        return;
    }
    state.note = None;
    // The file has the bindings: Hyprland has them once it has read it.
    state.ws_applied = state.store.workspaces.clone();
    let Some(h) = state.hypr.clone() else { return };
    let weak = weak.clone();
    std::thread::spawn(move || {
        if let Err(e) = h.request("reload") {
            let w = weak.clone();
            let _ = weak.upgrade_in_event_loop(move |_| {
                update(&w, move |app| {
                    app.displays.error = Some(format!("Hyprland didn't read its config again: {e}"));
                })
            });
        }
    });
}

/// The rules of `to` that differ from `from`'s for the same monitor, or that `from` has none for
/// (a monitor that went away since: Hyprland keeps its rule for when it's back), in the order to
/// apply them: monitors turned off last, so one stays on. By monitor, not by place: a hotplug or
/// a move changes the order and the length of the list.
fn changes(from: &[MonitorRule], to: &[MonitorRule]) -> Vec<MonitorRule> {
    let mut changed: Vec<MonitorRule> =
        to.iter().filter(|t| from.iter().find(|f| f.output == t.output) != Some(*t)).cloned().collect();
    changed.sort_by_key(|r| r.disabled);
    changed
}

/// Everything the page does: (verb, argument, value). Updating or deleting a profile only asks:
/// the question comes back for the confirmation dialog, which runs `confirmed`.
pub fn act(weak: &slint::Weak<MainWindow>, state: &mut State, verb: &str, arg: &str, value: f32) -> Option<Confirm> {
    let i = state.selected;
    let index = arg.parse::<usize>().unwrap_or(0);
    match verb {
        "select" => {
            state.selected = index.min(state.monitors.len().saturating_sub(1));
            state.forget_drafts();
        }
        "apply" => apply(weak, state),
        "keep" => {
            let before = state.keep.take().map(|(_, before)| before).unwrap_or_default();
            state.ws_before = None;
            state.store.workspaces = state.ws_edit.clone();
            save_store(state);
            // What was applied, also when Hyprland's monitors haven't been read again yet.
            let rules = state.applied.clone().unwrap_or_else(|| state.live.clone());
            // The monitors this Apply switched off; others that are off weren't, here.
            let off: Vec<String> = rules
                .iter()
                .filter(|r| r.disabled && before.iter().any(|b| b.output == r.output && !b.disabled))
                .map(|r| r.output.clone())
                .collect();
            save_rules(state, &rules, &off);
            if workspaces_changed(&state.ws_applied, &state.ws_edit) > 0 {
                let safe = state.loaded && state.saved.is_some();
                reload_for_workspaces(weak, state, safe);
            }
        }
        "revert-now" => revert(weak, state),
        "revert" => {
            state.edit = state.live.clone();
            state.ws_edit = state.store.workspaces.clone();
            state.options = None;
            state.forget_drafts();
        }
        "ws-monitor" | "ws-default" | "ws-persistent" => edit_workspace(state, verb, index, value),
        "switch-hotplug" => state.edit_options(|o| o.hotplug = !o.hotplug),
        "name-by-description" => state.edit_options(|o| o.by_description = !o.by_description),
        "profile-save" => {
            let name = arg.trim();
            // A profile of that name is updated only when that's confirmed, as with its Update.
            if let Some(index) = state.store.profiles.iter().position(|p| p.name == name) {
                return ask(state, "profile-update", index);
            }
            // It couldn't be kept: displays.toml isn't written while it can't be read.
            if !name.is_empty() && state.store_error.is_none() {
                let profile = Profile {
                    name: name.to_owned(),
                    auto: true,
                    exec: String::new(),
                    monitors: state.live.iter().map(StoredMonitor::from).collect(),
                    workspaces: state.store.workspaces.clone(),
                };
                state.store.profiles.push(profile);
                save_store(state);
                save(state);
            }
        }
        "profile-use" => {
            if let Some(p) = state.store.profiles.get(index).cloned() {
                state.edit = profile_rules(state, &p);
                state.ws_edit = p.workspaces.clone();
                apply(weak, state);
            }
        }
        "profile-update" | "profile-delete" => return ask(state, verb, index),
        "profile-auto" | "profile-exec" => {
            let (i, text) = if verb == "profile-exec" { arg.split_once(':').unwrap_or(("", "")) } else { (arg, "") };
            let p = i.parse::<usize>().ok().and_then(|i| state.store.profiles.get(i)).cloned()?;
            state.edit_options(|o| {
                let (auto, exec) = o.profile(&p);
                let (auto, exec) = if verb == "profile-auto" { (!auto, exec) } else { (auto, text.to_owned()) };
                o.profiles.retain(|e| e.0 != p.name);
                o.profiles.push((p.name.clone(), auto, exec));
            });
        }
        "save" => save(state),
        "view-config" => state.config_open = true,
        "close-config" => state.config_open = false,
        "scale" => {
            let rule = state.edit.get_mut(i)?;
            // The last entry is "Other…": its field takes any scale Hyprland can use.
            match nice_scales(rule.mode.width, rule.mode.height).get(index) {
                Some(&scale) => {
                    rule.scale = scale;
                    state.other_scale = false;
                }
                None => state.other_scale = true,
            }
            state.set_draft("scale".into(), None);
        }
        _ => {
            let others = others(state, i);
            let rule = state.edit.get_mut(i)?;
            let monitor = state.monitors.get(i)?;
            let taken = edit(rule, monitor, &state.monitors, verb, arg, index, value);
            // Off since Hyprland started, a monitor has no place yet (Hyprland says 0, 0): switched
            // on, it goes next to the others, as a drop puts it. One that has a place, or was
            // given one in this edit, stays where it is, a gap included.
            if verb == "enabled"
                && !rule.disabled
                && rule.mirror.is_none()
                && !monitor.set_up()
                && (rule.x, rule.y) == (monitor.x, monitor.y)
            {
                let (w, h) = rule.logical_size();
                let at = place(Rect { x: rule.x, y: rule.y, w, h }, &others);
                (rule.x, rule.y) = (at.x, at.y);
            }
            // A typed value that wasn't taken stays in its field, marked.
            let field = match verb {
                "x" | "y" => Some((verb.to_owned(), arg)),
                "scale-text" => Some(("scale".to_owned(), arg)),
                "reserved" => arg.split_once(':').map(|(side, text)| (format!("reserved:{side}"), text)),
                _ => None,
            };
            if let Some((field, text)) = field {
                state.set_draft(field, (!taken).then_some(text));
            }
        }
    }
    None
}

/// The question before profile `index` is overwritten or deleted.
fn ask(state: &State, verb: &str, index: usize) -> Option<Confirm> {
    let name = state.store.profiles.get(index)?.name.clone();
    Some(if verb == "profile-delete" {
        Confirm {
            title: format!("Delete {name}?"),
            text: "This deletes its saved monitor layout and workspaces.".into(),
            button: "Delete".into(),
            destructive: true,
            then: Confirmed::Displays("profile-delete", name),
        }
    } else {
        Confirm {
            title: format!("Update {name}?"),
            text: "Its saved monitor layout and workspaces are replaced by the ones in use now.".into(),
            button: "Update".into(),
            destructive: false,
            then: Confirmed::Displays("profile-update", name),
        }
    })
}

/// Runs a profile change the confirmation dialog asked about.
pub fn confirmed(state: &mut State, verb: &str, name: &str) {
    if change_profile(state, verb, name) {
        save_store(state);
    }
}

/// Updates the profile called `name` to the monitors and workspaces in use now, or deletes it.
/// By name: the list may have changed while the dialog was open.
fn change_profile(state: &mut State, verb: &str, name: &str) -> bool {
    let Some(index) = state.store.profiles.iter().position(|p| p.name == name) else { return false };
    match verb {
        "profile-update" => {
            let profile = &mut state.store.profiles[index];
            profile.monitors = state.live.iter().map(StoredMonitor::from).collect();
            profile.workspaces = state.store.workspaces.clone();
        }
        "profile-delete" => {
            state.store.profiles.remove(index);
        }
        _ => return false,
    }
    true
}

fn apply(weak: &slint::Weak<MainWindow>, state: &mut State) {
    if !state.dirty() || problem(state).is_some() || state.keep.is_some() {
        return;
    }
    state.note = None;
    // The page's own settings can't leave a screen black: they go to displays.toml now, and
    // without monitor changes there's nothing for Hyprland to try, so nothing to keep.
    let renamed = state.options().by_description != state.store.name_by_description;
    state.apply_options();
    if state.edit == state.live && state.ws_edit == state.store.workspaces {
        // Lituus's file names the monitors the other way now, if it has written one.
        if renamed && state.saved.is_some() {
            save(state);
        }
        return;
    }
    let rules = changes(&state.live, &state.edit);
    let (ws, unbind, after) = workspace_changes(&state.ws_applied, &state.ws_edit, state.ws_live());
    if rules.is_empty() && ws.is_empty() && unbind.is_empty() {
        // Only workspace changes Hyprland can't take live: nothing to try, so nothing to keep.
        state.store.workspaces = state.ws_edit.clone();
        save_store(state);
        save(state);
        let safe = state.loaded && state.saved.as_deref() == Some(state.text(&state.live).as_str());
        reload_for_workspaces(weak, state, safe);
        return;
    }
    state.keep = Some((Instant::now() + KEEP_FOR, state.live.clone()));
    state.applied = Some(state.edit.clone());
    state.ws_before = Some(state.store.workspaces.clone());
    state.ws_applied = after;
    send(weak, state, rules, ws, unbind);
}

/// The Workspaces tab: row `index` is workspace index + 1.
fn edit_workspace(state: &mut State, verb: &str, index: usize, value: f32) {
    let name = (index + 1).to_string();
    let pos = state.ws_edit.iter().position(|w| w.workspace == name);
    match verb {
        "ws-monitor" => {
            let choice = value as usize;
            match (choice, pos) {
                (0, Some(p)) => {
                    state.ws_edit.remove(p);
                }
                (0, None) => {}
                (c, _) => {
                    let Some(monitor) = state.monitors.get(c - 1).map(|m| m.selector(&state.monitors)) else { return };
                    match pos {
                        Some(p) => state.ws_edit[p].monitor = monitor,
                        None => state.ws_edit.push(StoredWorkspace {
                            workspace: name,
                            monitor,
                            default: false,
                            persistent: false,
                        }),
                    }
                }
            }
        }
        "ws-default" => {
            if let Some(p) = pos {
                let on = !state.ws_edit[p].default;
                // One default per monitor.
                let monitor = state.ws_edit[p].monitor.clone();
                for w in &mut state.ws_edit {
                    if w.monitor == monitor {
                        w.default = false;
                    }
                }
                state.ws_edit[p].default = on;
            }
        }
        _ => {
            if let Some(p) = pos {
                state.ws_edit[p].persistent = !state.ws_edit[p].persistent;
            }
        }
    }
    state.ws_edit.sort_by_key(|w| w.workspace.parse::<u32>().unwrap_or(u32::MAX));
}

/// Every second of the countdown, and its end.
pub fn tick(weak: &slint::Weak<MainWindow>, state: &mut State) {
    if let Some((deadline, _)) = &state.keep
        && Instant::now() >= *deadline
    {
        revert(weak, state);
    }
}

fn revert(weak: &slint::Weak<MainWindow>, state: &mut State) {
    if let Some((_, previous)) = state.keep.take() {
        let (rules, ws, unbind, after) = reverting(state, &previous);
        // The file still has what was there before Apply.
        let safe = state.loaded && state.saved.as_deref() == Some(state.text(&previous).as_str());
        // The monitors there are now, in the page's order, each back at its rule from before.
        state.edit =
            state.live.iter().map(|l| previous.iter().find(|p| p.output == l.output).unwrap_or(l).clone()).collect();
        state.applied = None;
        state.ws_applied = after.clone();
        state.ws_edit = state.ws_before.take().unwrap_or_else(|| state.store.workspaces.clone());
        send(weak, state, rules, ws, unbind);
        if workspaces_changed(&after, &state.ws_edit) > 0 {
            reload_for_workspaces(weak, state, safe);
        }
    }
}

/// What takes an Apply back: the monitor rules that changed, the workspace rules to send and
/// unbind, and the workspace bindings Hyprland has then.
#[allow(clippy::type_complexity)]
fn reverting(
    state: &State,
    previous: &[MonitorRule],
) -> (Vec<MonitorRule>, Vec<StoredWorkspace>, Vec<String>, Vec<StoredWorkspace>) {
    let before = state.ws_before.clone().unwrap_or_else(|| state.store.workspaces.clone());
    let (ws, unbind, after) = workspace_changes(&state.ws_applied, &before, state.ws_live());
    // From what was applied: until Hyprland's monitors are read again (a moment after Apply),
    // `live` still has the layout from before it, and a revert from there changed nothing.
    let now = state.applied.as_deref().unwrap_or(state.live.as_slice());
    (changes(now, previous), ws, unbind, after)
}

/// The window closes and Lituus quits while Apply waits for Keep: the old settings go back now,
/// since the countdown ends with Lituus.
pub fn revert_on_quit(state: &mut State) {
    if let Some((_, previous)) = state.keep.take() {
        let (rules, ws, unbind, _) = reverting(state, &previous);
        if let Some(sending) = sending(state, rules, ws, unbind) {
            // After what's still on its way (an Apply a moment ago), and before Lituus ends.
            let (done, wait) = std::sync::mpsc::channel();
            let job: Box<dyn FnOnce() + Send> = Box::new(move || {
                sending.run();
                let _ = done.send(());
            });
            if worker().send(job).is_ok() {
                let _ = wait.recv_timeout(Duration::from_secs(5));
            }
        }
    }
}

fn save(state: &mut State) {
    let rules = state.live.clone();
    save_rules(state, &rules, &[]);
}

/// Writes the page's part of Lituus's file for these rules; `switched_off` are the monitors just
/// switched off in Lituus.
fn save_rules(state: &mut State, rules: &[MonitorRule], switched_off: &[String]) {
    let Some(file) = &state.file else { return };
    let text = state.text_with(rules, switched_off);
    match file.write_section(SECTION, &text) {
        Ok(()) => state.saved = Some(text),
        Err(e) => state.error = Some(format!("Couldn't write {}: {e}", file.path().display())),
    }
}

/// Changes the edited rule; false when the text typed for it isn't a value it can take.
fn edit(
    rule: &mut MonitorRule,
    monitor: &Monitor,
    all: &[Monitor],
    verb: &str,
    arg: &str,
    index: usize,
    value: f32,
) -> bool {
    let modes = monitor.modes();
    match verb {
        "enabled" => rule.disabled = !rule.disabled,
        "resolution" => {
            if let Some(&(w, h)) = sizes(&modes).get(index) {
                // The fastest refresh rate at that size.
                let best = modes.iter().filter(|m| (m.width, m.height) == (w, h)).max_by_key(|m| m.refresh);
                if let Some(m) = best {
                    rule.mode = *m;
                }
                if !scale_is_valid(w, h, rule.scale) {
                    rule.scale = nearest_scale(w, h, rule.scale, &nice_scales(w, h));
                }
            }
        }
        "rate" => {
            if let Some(m) = rates(&modes, rule.mode).get(index) {
                rule.mode = *m;
            }
        }
        "scale-text" => {
            let (w, h) = (rule.mode.width, rule.mode.height);
            match parse_scale(arg) {
                // Exactly the one Hyprland takes, for "1.333".
                Some(s) if scale_is_valid(w, h, s) => rule.scale = nearest_scale(w, h, s, &valid_scales(w, h)),
                _ => return false,
            }
        }
        "rotation" => rule.transform = (rule.transform & 4) | (index as u8 & 3),
        "flip" => rule.transform ^= 4,
        "x" | "y" => {
            let Ok(v) = arg.trim().parse::<i32>() else { return false };
            if verb == "x" { rule.x = v } else { rule.y = v }
        }
        "mirror" => {
            let others: Vec<&Monitor> = all.iter().filter(|m| m.name != monitor.name).collect();
            rule.mirror = if index == 0 { None } else { others.get(index - 1).map(|m| m.selector(all)) };
        }
        "colour" => rule.cm = COLOUR_MODES.get(index).map_or("srgb", |c| c.0).to_owned(),
        "bitdepth" => rule.ten_bit = index == 1,
        "sdr-brightness" => rule.sdr_brightness = (f64::from(value) * 100.0).round() / 100.0,
        "sdr-saturation" => rule.sdr_saturation = (f64::from(value) * 100.0).round() / 100.0,
        "vrr" => rule.vrr = if index == 0 { None } else { Some(index as u8 - 1) },
        "reserved" => {
            let (side, text) = arg.split_once(':').unwrap_or(("0", arg));
            match (side.parse::<usize>(), text.trim().parse::<i32>()) {
                (Ok(side), Ok(v)) if side < 4 && v >= 0 => rule.reserved[side] = v,
                _ => return false,
            }
        }
        _ => {}
    }
    true
}

/// A monitor on the layout, in layout pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Rect {
    fn overlaps(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }

    /// Shares a stretch of edge with `o`, so the pointer can cross from one to the other.
    fn touches(&self, o: &Rect) -> bool {
        let side = (self.x == o.x + o.w || o.x == self.x + self.w) && self.y < o.y + o.h && o.y < self.y + self.h;
        let top = (self.y == o.y + o.h || o.y == self.y + self.h) && self.x < o.x + o.w && o.x < self.x + self.w;
        side || top
    }
}

/// The monitors a dragged one lines up with and lands next to: the others that are on and not
/// mirrored.
fn others(state: &State, index: usize) -> Vec<Rect> {
    state
        .edit
        .iter()
        .enumerate()
        .filter(|(j, r)| *j != index && !r.disabled && r.mirror.is_none())
        .map(|(_, r)| {
            let (w, h) = r.logical_size();
            Rect { x: r.x, y: r.y, w, h }
        })
        .collect()
}

/// Where a monitor being dragged to (x, y) shows, in layout pixels: its edges and centre snap to
/// the other monitors' within `threshold`, unless `free`. Nothing changes until it's dropped.
pub fn snap(state: &State, index: usize, x: f32, y: f32, threshold: f32, free: bool) -> DragSnap {
    let mut at = DragSnap { x: x.round(), y: y.round(), ..DragSnap::default() };
    let Some(rule) = state.edit.get(index) else { return at };
    if free {
        return at;
    }
    let (w, h) = rule.logical_size();
    let others = others(state, index);
    let sx = snap_axis(x, w, others.iter().map(|o| (o.x, o.w)), threshold);
    let sy = snap_axis(y, h, others.iter().map(|o| (o.y, o.h)), threshold);
    if let Some((pos, line)) = sx {
        at.x = pos as f32;
        at.v = true;
        at.vx = line;
    }
    if let Some((pos, line)) = sy {
        at.y = pos as f32;
        at.h = true;
        at.hy = line;
    }
    // The lines run over the dragged monitor and every other one with an edge or centre on them.
    let (x, y) = (at.x as i32, at.y as i32);
    let on = |line: f32, o: i32, olen: i32| [o as f32, (o + olen) as f32, o as f32 + olen as f32 / 2.0].contains(&line);
    let (mut vy1, mut vy2, mut hx1, mut hx2) = (y, y + h, x, x + w);
    for o in &others {
        if at.v && on(at.vx, o.x, o.w) {
            (vy1, vy2) = (vy1.min(o.y), vy2.max(o.y + o.h));
        }
        if at.h && on(at.hy, o.y, o.h) {
            (hx1, hx2) = (hx1.min(o.x), hx2.max(o.x + o.w));
        }
    }
    (at.vy1, at.vy2, at.hx1, at.hx2) = (vy1 as f32, vy2 as f32, hx1 as f32, hx2 as f32);
    at
}

/// The start on one axis that puts a monitor `len` long, now at `pos`, against or in line with
/// another's edge or centre, if one is within `threshold`: (start, where the line is).
fn snap_axis(pos: f32, len: i32, others: impl Iterator<Item = (i32, i32)>, threshold: f32) -> Option<(i32, f32)> {
    let mut best: Option<(i32, f32, f32)> = None;
    for (o, olen) in others {
        let centre = o as f32 + olen as f32 / 2.0;
        let candidates = [
            // Touching: my start at your end, my end at your start.
            (o + olen, (o + olen) as f32),
            (o - len, o as f32),
            // In line: starts, ends, centres.
            (o, o as f32),
            (o + olen - len, (o + olen) as f32),
            ((centre - len as f32 / 2.0).round() as i32, centre),
        ];
        for (start, line) in candidates {
            let d = (start as f32 - pos).abs();
            if d <= threshold && best.is_none_or(|b| d < b.2) {
                best = Some((start, line, d));
            }
        }
    }
    best.map(|(start, line, _)| (start, line))
}

/// Drops a monitor at (x, y), in layout pixels, rounded to whole ones. If it would overlap
/// another monitor or touch none (Hyprland would leave the pointer no way across), it goes to the
/// nearest place against one instead.
pub fn drop(state: &mut State, index: usize, x: f32, y: f32) {
    let others = others(state, index);
    let Some(rule) = state.edit.get_mut(index) else { return };
    let (w, h) = rule.logical_size();
    let at = place(Rect { x: x.round() as i32, y: y.round() as i32, w, h }, &others);
    rule.x = at.x;
    rule.y = at.y;
    // The layout's top-left corner stays at 0, 0, as Hyprland lays it out.
    let enabled: Vec<&MonitorRule> = state.edit.iter().filter(|r| !r.disabled).collect();
    let min_x = enabled.iter().map(|r| r.x).min().unwrap_or(0);
    let min_y = enabled.iter().map(|r| r.y).min().unwrap_or(0);
    if min_x < 0 || min_y < 0 {
        for r in &mut state.edit {
            r.x -= min_x.min(0);
            r.y -= min_y.min(0);
        }
    }
}

/// `me` if it touches one of `others` and overlaps none, or else the nearest place that does.
fn place(me: Rect, others: &[Rect]) -> Rect {
    let fits = |r: &Rect| others.iter().any(|o| r.touches(o)) && !others.iter().any(|o| r.overlaps(o));
    if others.is_empty() || fits(&me) {
        return me;
    }
    let mut best: Option<(Rect, i64)> = None;
    for o in others {
        // Against its left or right side, or its top or bottom.
        let ys = along(me.y, me.h, o.y, o.h, others.iter().flat_map(|p| [p.y + p.h, p.y - me.h]));
        let xs = along(me.x, me.w, o.x, o.w, others.iter().flat_map(|p| [p.x + p.w, p.x - me.w]));
        let sides = [o.x - me.w, o.x + o.w].into_iter().flat_map(|x| ys.iter().map(move |&y| Rect { x, y, ..me }));
        let ends = [o.y - me.h, o.y + o.h].into_iter().flat_map(|y| xs.iter().map(move |&x| Rect { x, y, ..me }));
        for c in sides.chain(ends).filter(|c| fits(c)) {
            let d = i64::from(c.x - me.x).pow(2) + i64::from(c.y - me.y).pow(2);
            if best.is_none_or(|b| d < b.1) {
                best = Some((c, d));
            }
        }
    }
    // Right of the right-most monitor, in line with its top: always free.
    best.map_or_else(
        || {
            let o = others.iter().max_by_key(|o| o.x + o.w).unwrap_or(&me);
            Rect { x: o.x + o.w, y: o.y, ..me }
        },
        |b| b.0,
    )
}

/// Starts on one axis that keep a monitor `len` long against a side `olen` long at `o`, sharing
/// some of it: where it was dropped (`pos`) if that does, in line with either end of the side, and
/// those of `more` that do (next to other monitors).
fn along(pos: i32, len: i32, o: i32, olen: i32, more: impl Iterator<Item = i32>) -> Vec<i32> {
    let shares = |s: &i32| (o - len + 1..o + olen).contains(s);
    let mut v = vec![o, o + olen - len];
    v.extend(std::iter::once(pos).chain(more).filter(shares));
    v
}

/// What keeps Apply off: an invalid scale, a mirror of a monitor that's off or mirrors one
/// itself (Hyprland refuses those), or monitors on top of each other.
fn problem(state: &State) -> Option<String> {
    // Nothing would be left to see the countdown and Keep on (Hyprland takes it, and only the
    // 15 s revert brings the screens back).
    if !state.edit.is_empty() && state.edit.iter().all(|r| r.disabled) {
        return Some("Every monitor would be off".to_owned());
    }
    for (r, m) in state.edit.iter().zip(&state.monitors) {
        if !r.disabled && !scale_is_valid(r.mode.width, r.mode.height, r.scale) {
            return Some(format!("{}: Hyprland can't use scale {}", m.name, short(r.scale)));
        }
        let mirrored = r
            .mirror
            .as_deref()
            .filter(|_| !r.disabled)
            .and_then(|sel| state.edit.iter().zip(&state.monitors).find(|(o, _)| o.output == sel));
        if let Some((o, om)) = mirrored {
            if o.disabled {
                return Some(format!("{} mirrors {}, which is off", m.name, om.name));
            }
            if o.mirror.is_some() {
                return Some(format!("{} mirrors {}, which mirrors another monitor", m.name, om.name));
            }
        }
    }
    let rects: Vec<(usize, i32, i32, i32, i32)> = state
        .edit
        .iter()
        .enumerate()
        .filter(|(_, r)| !r.disabled && r.mirror.is_none())
        .map(|(i, r)| {
            let (w, h) = r.logical_size();
            (i, r.x, r.y, w, h)
        })
        .collect();
    for (k, a) in rects.iter().enumerate() {
        for b in &rects[k + 1..] {
            if a.1 < b.1 + b.3 && b.1 < a.1 + a.3 && a.2 < b.2 + b.4 && b.2 < a.2 + a.4 {
                let name = |i: usize| state.monitors.get(i).map(|m| m.name.clone()).unwrap_or_default();
                return Some(format!("{} and {} overlap", name(a.0), name(b.0)));
            }
        }
    }
    None
}

const COLOUR_MODES: [(&str, &str); 5] = [
    ("srgb", "sRGB"),
    ("wide", "Wide gamut (BT.2020)"),
    ("hdr", "HDR (wide gamut, PQ)"),
    ("hdredid", "HDR from the monitor's EDID"),
    ("auto", "Automatic"),
];
const VRR: [&str; 5] = ["Global setting", "Off", "On", "Fullscreen only", "Fullscreen games and video"];

fn sizes(modes: &[Mode]) -> Vec<(u32, u32)> {
    let mut sizes: Vec<(u32, u32)> = Vec::new();
    for m in modes {
        if !sizes.contains(&(m.width, m.height)) {
            sizes.push((m.width, m.height));
        }
    }
    sizes
}

fn rates(modes: &[Mode], current: Mode) -> Vec<Mode> {
    let mut rates: Vec<Mode> =
        modes.iter().filter(|m| (m.width, m.height) == (current.width, current.height)).copied().collect();
    if !rates.contains(&current) {
        rates.push(current);
    }
    rates.sort_by_key(|m| std::cmp::Reverse(m.refresh));
    rates
}

/// The scales the Scale list offers at w × h: those Hyprland takes that are steps of 0.05 or
/// thirds, the ones people use, up to 200 %. Hyprland takes many odd ones too, and bigger ones,
/// under "Other…".
fn nice_scales(w: u32, h: u32) -> Vec<f64> {
    let nice = |s: &f64| ((s * 20.0).round() - s * 20.0).abs() < 1e-6 || ((s * 3.0).round() - s * 3.0).abs() < 1e-6;
    valid_scales(w, h).into_iter().filter(|s| nice(s) && *s <= 2.0 + 1e-6).collect()
}

/// Of `scales`, the one nearest to `scale`.
fn nearest_scale(w: u32, h: u32, scale: f64, scales: &[f64]) -> f64 {
    let pick = |scales: &[f64]| scales.iter().copied().min_by(|a, b| (a - scale).abs().total_cmp(&(b - scale).abs()));
    pick(scales).or_else(|| pick(&valid_scales(w, h))).unwrap_or(1.0)
}

/// A typed scale: "1.25", or as a percentage, "125 %" (also without the %, from 10 up).
fn parse_scale(text: &str) -> Option<f64> {
    let text = text.trim();
    let (number, percent) = match text.strip_suffix('%') {
        Some(n) => (n.trim(), true),
        None => (text, false),
    };
    let n: f64 = number.replace(',', ".").parse().ok().filter(|n: &f64| n.is_finite() && *n > 0.0)?;
    Some(if percent || n >= 10.0 { n / 100.0 } else { n })
}

/// A scale as a percentage, as the Scale list shows it: "125 %", "133 %".
fn percent(scale: f64) -> String {
    format!("{} %", (scale * 100.0).round())
}

fn short(n: f64) -> String {
    let s = format!("{n:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn s(text: impl AsRef<str>) -> SharedString {
    SharedString::from(text.as_ref())
}

fn strings(items: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items.into_iter().map(SharedString::from).collect::<Vec<_>>()))
}

/// The sidebar's status: how many monitors are on.
pub fn status(state: &State) -> String {
    if state.not_running {
        return "Not running".to_owned();
    }
    match state.monitors.iter().filter(|m| !m.disabled).count() {
        0 => String::new(),
        n => n.to_string(),
    }
}

/// Whether a rule's output names monitor `m`: its connector, or `desc:` and the start of its
/// description, as Hyprland matches them.
fn names(output: &str, m: &Monitor) -> bool {
    match output.strip_prefix("desc:") {
        Some(desc) => !desc.trim().is_empty() && m.description.starts_with(desc.trim()),
        None => output == m.name,
    }
}

/// The lines of the user's config that set a monitor of Lituus's file again after it, otherwise
/// than Lituus's file does (R7-3), as the status says it; none when nothing does.
fn overridden(state: &State) -> Option<String> {
    let file = state.file.as_ref()?;
    let mine = lituus_hypr::settings_in(state.saved.as_deref()?, &file.path(), file.lua);
    let mut monitors = Vec::new();
    let at: Vec<(PathBuf, usize)> = state
        .later
        .iter()
        .filter_map(|s| {
            let Set::Monitor(output, _) = &s.what else { return None };
            let m = state.monitors.iter().find(|m| names(output, m))?;
            // Lituus's rules for the monitor, their fields together.
            let fields: Vec<(String, String)> = mine
                .iter()
                .filter_map(|w| match &w.what {
                    Set::Monitor(o, fields) if names(o, m) => Some(fields.clone()),
                    _ => None,
                })
                .flatten()
                .collect();
            (!fields.is_empty() && s.what.undoes(&Set::Monitor(output.clone(), fields), file.lua)).then(|| {
                if !monitors.contains(&m.name) {
                    monitors.push(m.name.clone());
                }
                (s.file.clone(), s.line)
            })
        })
        .collect();
    (!at.is_empty()).then(|| {
        format!(
            "A later line in your config overrides this: {} sets {} again after Lituus's file",
            crate::setup::lines_named(&file.dir, &at),
            monitors.join(" and ")
        )
    })
}

/// The page, and its lists apart (`rows`).
pub fn view(state: &State) -> (DisplaysView, Rows) {
    let mut v = DisplaysView::default();
    let mut rows = Rows::default();
    if state.not_running {
        v.state = s("not-running");
        // The card says why; the hero's line only the state.
        v.sub = s("Not running");
        v.empty_title = s("Hyprland isn't running");
        v.empty_text = s("The Displays page sets up monitors through Hyprland. Open Lituus inside a Hyprland session.");
        return (v, rows);
    }
    if state.monitors.is_empty() {
        v.state = s("loading");
        v.empty_title = s(state.error.clone().unwrap_or_else(|| "Reading Hyprland's monitors…".into()));
        return (v, rows);
    }
    v.state = s("list");
    let on = state.edit.iter().filter(|r| !r.disabled).count();
    let count = match (state.monitors.len(), on) {
        (1, _) => "1 monitor".to_owned(),
        (n, m) if m == n => format!("{n} monitors"),
        (n, m) => format!("{n} monitors · {m} on"),
    };
    v.sub = s(match state.store.active(&state.live) {
        Some(k) => format!("{count} · profile {}", state.store.profiles[k].name),
        None => count,
    });
    // The layout, and its bounds.
    let mut bounds: Option<(i32, i32, i32, i32)> = None;
    let mut layout = Vec::new();
    for (i, (r, m)) in state.edit.iter().zip(&state.monitors).enumerate() {
        let (w, h) = r.logical_size();
        let mirrored = r.mirror.is_some();
        if !r.disabled && !mirrored {
            bounds = Some(match bounds {
                None => (r.x, r.y, r.x + w, r.y + h),
                Some((a, b, c, d)) => (a.min(r.x), b.min(r.y), c.max(r.x + w), d.max(r.y + h)),
            });
        }
        layout.push(LayoutMonitor {
            n: i as i32 + 1,
            port: s(&m.name),
            name: s(&m.model),
            sub: s(if r.disabled {
                "Off".to_owned()
            } else if mirrored {
                format!(
                    "Mirrors {}",
                    state
                        .monitors
                        .iter()
                        .find(|o| r.mirror.as_deref() == Some(o.selector(&state.monitors).as_str()))
                        .map_or("", |o| o.name.as_str())
                )
            } else {
                // Short enough for the smallest monitor on the layout; the card has the details.
                format!("{} × {} · {} Hz", r.mode.width, r.mode.height, (f64::from(r.mode.refresh) / 1000.0).round())
            }),
            x: r.x as f32,
            y: r.y as f32,
            w: w as f32,
            h: h as f32,
            selected: i == state.selected,
            disabled: r.disabled,
            mirrored,
            workspaces: s(state
                .ws_edit
                .iter()
                .filter(|w| w.monitor == r.output)
                .map(|w| if w.default { format!("{}★", w.workspace) } else { w.workspace.clone() })
                .collect::<Vec<_>>()
                .join("  ")),
        });
    }
    let (bx, by, bx2, by2) = bounds.unwrap_or((0, 0, 1920, 1080));
    // Monitors that are off or mirrored stand aside, after the others, at their own size.
    let mut aside = bx2 + 200;
    for (l, r) in layout.iter_mut().zip(&state.edit) {
        if r.disabled || r.mirror.is_some() {
            l.x = aside as f32;
            l.y = by as f32;
            aside += l.w as i32 + 120;
        }
    }
    let right = if aside > bx2 + 200 { aside - 120 } else { bx2 };
    v.bounds_x = bx as f32;
    v.bounds_y = by as f32;
    v.bounds_w = (right - bx).max(1) as f32;
    v.bounds_h = (by2 - by).max(1) as f32;
    v.logical = s(format!("Layout pixels · {} × {} · drag to move, hold Shift not to snap", bx2 - bx, by2 - by));
    rows.monitors = layout;

    // The selected monitor.
    let i = state.selected;
    let (Some(r), Some(m)) = (state.edit.get(i), state.monitors.get(i)) else { return (v, rows) };
    let live = state.live.get(i);
    v.sel_n = i as i32 + 1;
    v.sel_title = s(format!("{} {}", short_make(&m.make), m.model).trim());
    v.sel_sub = s([
        Some(m.name.clone()),
        m.inches().map(|i| format!("{i}\"")),
        (!m.serial.is_empty()).then(|| format!("serial {}", m.serial)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · "));
    v.sel_enabled = !r.disabled;
    let modes = m.modes();
    let sz = sizes(&modes);
    v.resolutions = strings(
        sz.iter().enumerate().map(
            |(k, (w, h))| {
                if k == 0 { format!("{w} × {h} (preferred)") } else { format!("{w} × {h}") }
            },
        ),
    );
    v.resolution = sz.iter().position(|&x| x == (r.mode.width, r.mode.height)).unwrap_or(0) as i32;
    let rs = rates(&modes, r.mode);
    v.rates = strings(rs.iter().map(|m| format!("{} Hz", m.refresh_text())));
    v.rate = rs.iter().position(|x| *x == r.mode).unwrap_or(0) as i32;
    // The scale: a list of the usual ones, and "Other…" with a field for the rest.
    let (mw, mh) = (r.mode.width, r.mode.height);
    let looks = |scale: f64| {
        let (w, h) = MonitorRule { scale, ..r.clone() }.logical_size();
        format!("Looks like {w} × {h}")
    };
    let nice = nice_scales(mw, mh);
    let listed = nice.iter().position(|n| (n - r.scale).abs() < 1e-6);
    v.scales = strings(nice.iter().map(|n| percent(*n)).chain(std::iter::once("Other…".to_owned())));
    v.scale_details = strings(nice.iter().map(|n| looks(*n)));
    v.scale = listed.filter(|_| !state.other_scale).unwrap_or(nice.len()) as i32;
    v.scale_other = state.other_scale || listed.is_none();
    let typed = state.draft("scale");
    v.scale_text = s(typed.map_or_else(|| short(r.scale), str::to_owned));
    v.scale_valid = typed.is_none() && scale_is_valid(mw, mh, r.scale);
    let applied = live.is_none_or(|l| (l.scale - r.scale).abs() < 1e-6);
    v.scale_hint = s(match typed.map(parse_scale) {
        Some(None) => "Type a scale, such as 1.25 or 125 %".to_owned(),
        Some(Some(t)) => cant_scale(mw, mh, t),
        None if !v.scale_valid => cant_scale(mw, mh, r.scale),
        None if !applied => format!("{} · not applied yet", looks(r.scale)),
        None => looks(r.scale),
    });
    v.rotation = i32::from(r.transform & 3);
    v.flipped = r.transform & 4 != 0;
    // Position: what was typed if it wasn't a number.
    let field = |name: &str, value: i32| state.draft(name).map_or_else(|| value.to_string(), str::to_owned);
    v.x_text = s(field("x", r.x));
    v.y_text = s(field("y", r.y));
    v.x_bad = state.draft("x").is_some();
    v.y_bad = state.draft("y").is_some();
    v.position_hint = s(if v.x_bad || v.y_bad {
        "Type whole numbers of layout pixels"
    } else if live.is_some_and(|l| (l.x, l.y) != (r.x, r.y)) {
        "Not applied yet"
    } else {
        ""
    });
    let others: Vec<&Monitor> = state.monitors.iter().filter(|o| o.name != m.name).collect();
    v.mirrors =
        strings(std::iter::once("Off".to_owned()).chain(others.iter().map(|o| format!("{} · {}", o.name, o.model))));
    v.mirror = r
        .mirror
        .as_deref()
        .and_then(|sel| others.iter().position(|o| o.selector(&state.monitors) == sel))
        .map_or(0, |p| p as i32 + 1);
    v.colour_modes = strings(COLOUR_MODES.iter().map(|c| c.1.to_owned()));
    v.colour_mode = COLOUR_MODES.iter().position(|c| c.0 == r.cm).unwrap_or(0) as i32;
    v.hdr = r.cm.starts_with("hdr");
    v.hdr_capable = m.hardware_details.hdr;
    v.ten_bit = r.ten_bit;
    v.sdr_brightness = r.sdr_brightness as f32;
    v.sdr_saturation = r.sdr_saturation as f32;
    v.vrr_options = strings(VRR.iter().map(|x| (*x).to_owned()));
    v.vrr = r.vrr.map_or(0, |x| i32::from(x) + 1);
    v.vrr_capable = m.hardware_details.vrr_capable;
    rows.reserved = (0..4).map(|k| SharedString::from(field(&format!("reserved:{k}"), r.reserved[k]))).collect();
    let bad: Vec<bool> = (0..4).map(|k| state.draft(&format!("reserved:{k}")).is_some()).collect();
    v.reserved_hint = s(if bad.contains(&true) {
        "Type whole numbers of pixels, 0 or more"
    } else if live.is_some_and(|l| l.reserved != r.reserved) {
        "Not applied yet"
    } else {
        "Space tiled windows keep free, besides bars"
    });
    v.reserved_bad = ModelRc::new(VecModel::from(bad));

    // The bar at the bottom, and Apply's dialog.
    let problem = problem(state);
    let changed = state.edit.iter().zip(&state.live).filter(|(a, b)| a != b).count()
        + workspaces_changed(&state.ws_edit, &state.store.workspaces)
        + state.options_changed();
    let saved = state.saved.as_deref() == Some(state.text(&state.live).as_str());
    let not_loaded = state.file.is_some() && !state.loaded;
    let (status, tone) = if let Some(e) = &state.error {
        (e.clone(), "danger")
    } else if let Some(p) = &problem {
        (format!("{p}, so Apply is off"), "danger")
    } else if let Some(e) = &state.store_error {
        (format!("Couldn't read displays.toml ({e}), so it's left as it is"), "danger")
    } else if state.keep.is_some() {
        ("Applied; waiting for you to keep it".to_owned(), "accent")
    } else if changed == 1 {
        ("1 change not applied".to_owned(), "accent")
    } else if changed > 1 {
        (format!("{changed} changes not applied"), "accent")
    } else if let Some(note) = &state.note {
        (note.clone(), "warn")
    } else if state.saved.is_none() {
        // Lituus hasn't written its file yet, and nothing changed.
        ("No changes".to_owned(), "faint")
    } else if let Some(over) = overridden(state) {
        // The user's config sets these monitors otherwise after Lituus's file (R6-5, R7-3): said
        // as soon as it's saved, while Hyprland may still have Lituus's settings, which that line
        // undoes when Hyprland reads its config again; and then not as "older settings".
        (over, "warn")
    } else if saved && not_loaded {
        // Written, but Hyprland's config doesn't read it (the banner above says so).
        ("Applied; lost when Hyprland restarts".to_owned(), "warn")
    } else if saved {
        ("Everything is applied and saved".to_owned(), "muted")
    } else {
        // Changed outside Lituus, or by "Name monitors by description".
        ("The config file has older settings than the monitors now".to_owned(), "warn")
    };
    v.status = s(status);
    v.status_tone = s(tone);
    let dirty = changed > 0;
    v.can_apply = dirty && problem.is_none() && state.keep.is_none();
    v.can_revert = dirty && state.keep.is_none();
    // Saving what a later rule of the user's config set wouldn't change what wins.
    v.can_save = !dirty && state.saved.is_some() && !saved && state.keep.is_none() && overridden(state).is_none();
    if let Some((deadline, _)) = &state.keep {
        let left = deadline.saturating_duration_since(Instant::now());
        v.keep_open = true;
        v.keep_seconds = left.as_secs_f32().ceil() as i32;
        v.keep_fraction = left.as_secs_f32() / KEEP_FOR.as_secs_f32();
    }
    if let Some(file) = &state.file {
        v.not_loaded = !state.loaded;
        v.load_line = s(file.load_line());
        v.config_path = s(shorten_home(&file.path().display().to_string()));
        v.config_main = s(shorten_home(&file.main_path().display().to_string()));
    }
    v.config_open = state.config_open;
    let options = state.options();
    v.by_description = options.by_description;
    // Workspaces.
    v.ws_monitors = strings(
        std::iter::once("Any monitor".to_owned())
            .chain(state.monitors.iter().map(|m| format!("{} · {}", m.name, m.model))),
    );
    rows.workspaces = (1..=WORKSPACES)
        .map(|n| {
            let w = state.ws_edit.iter().find(|w| w.workspace == n.to_string());
            WorkspaceRow {
                name: s(n.to_string()),
                monitor: w
                    .and_then(|w| state.monitors.iter().position(|m| m.selector(&state.monitors) == w.monitor))
                    .map_or(0, |p| p as i32 + 1),
                bound: w.is_some(),
                default: w.is_some_and(|w| w.default),
                persistent: w.is_some_and(|w| w.persistent),
            }
        })
        .collect::<Vec<_>>();
    // Profiles.
    if let Some(e) = &state.store_error {
        let path = shorten_home(&state.store_path.clone().unwrap_or_else(profiles::path).display().to_string());
        v.store_error =
            s(format!("Couldn't read {path} ({e}). Lituus leaves it as it is and saves no profiles until it's fixed."));
    }
    let active = state.store.active(&state.live);
    v.switch_hotplug = options.hotplug;
    rows.profiles = state
        .store
        .profiles
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let (auto, exec) = options.profile(p);
            ProfileRow {
                name: s(&p.name),
                summary: s(p.summary()),
                active: active == Some(k),
                auto,
                exec_hint: s(if exec != p.exec { "Not applied yet" } else { "" }),
                exec: s(exec),
            }
        })
        .collect::<Vec<_>>();
    v.profile = s(active.map(|k| state.store.profiles[k].name.clone()).unwrap_or_default());
    v.config_text = s(state.text(&state.edit));
    (v, rows)
}

/// Why a scale can't be used at w × h.
fn cant_scale(w: u32, h: u32, scale: f64) -> String {
    let nearest = nearest_scale(w, h, scale, &valid_scales(w, h));
    format!("Hyprland can't use {} at {w} × {h}; {} is the nearest", short(scale), short(nearest))
}

/// How many workspaces are bound differently in `a` than in `b`.
fn workspaces_changed(a: &[StoredWorkspace], b: &[StoredWorkspace]) -> usize {
    let mut names: Vec<&str> = a.iter().chain(b).map(|w| w.workspace.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    let find = |list: &[StoredWorkspace], n: &str| list.iter().find(|w| w.workspace == n).cloned();
    names.into_iter().filter(|n| find(a, n) != find(b, n)).count()
}

fn short_make(make: &str) -> &str {
    make.strip_suffix(" Electric Company").unwrap_or(make)
}

fn shorten_home(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => format!("~{}", &path[home.len()..]),
        _ => path.to_owned(),
    }
}

thread_local! {
    /// The layout's monitors, kept as one model: replacing it would rebuild the monitors on the
    /// layout mid-drag, and the drop would land somewhere else. The same for the workspace and
    /// profile rows and the reserved area, whose fields would lose the focus and what's being
    /// typed in them.
    static LAYOUT: rows::List<LayoutMonitor> = rows::List::default();
    static WORKSPACE_ROWS: rows::List<WorkspaceRow> = rows::List::default();
    static PROFILE_ROWS: rows::List<ProfileRow> = rows::List::default();
    static RESERVED: rows::List<SharedString> = rows::List::default();
}

/// The page's lists (`rows`), apart from its view.
#[derive(Debug, Default)]
pub struct Rows {
    pub monitors: Vec<LayoutMonitor>,
    pub workspaces: Vec<WorkspaceRow>,
    pub profiles: Vec<ProfileRow>,
    /// The selected monitor's reserved area's four fields.
    pub reserved: Vec<SharedString>,
}

/// Binds the page's lists, once.
pub fn bind_rows(window: &MainWindow) {
    let g = slint::ComponentHandle::global::<DisplaysRows>(window);
    LAYOUT.with(|l| g.set_monitors(rows::model(l)));
    WORKSPACE_ROWS.with(|l| g.set_workspaces(rows::model(l)));
    PROFILE_ROWS.with(|l| g.set_profiles(rows::model(l)));
    RESERVED.with(|l| g.set_reserved(rows::model(l)));
}

pub fn render(window: &MainWindow, state: &State) {
    let (v, r) = view(state);
    window.set_displays(v);
    LAYOUT.with(|l| rows::show(l, r.monitors));
    WORKSPACE_ROWS.with(|l| rows::show(l, r.workspaces));
    PROFILE_ROWS.with(|l| rows::show(l, r.profiles));
    RESERVED.with(|l| rows::show(l, r.reserved));
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;
    use std::rc::Rc;

    fn state() -> State {
        let monitors: Vec<Monitor> =
            serde_json::from_str(include_str!("../../hypr/tests/fixtures/monitors.json")).unwrap();
        // Not the real displays.toml or Hyprland config.
        let mut st = State { store_read: true, hypr_dir: Some("/nonexistent".into()), ..State::default() };
        let read = read_in(&st, true, monitors);
        loaded(&mut st, Ok(read));
        st
    }

    fn weak() -> slint::Weak<MainWindow> {
        slint::Weak::default()
    }

    fn fixture() -> Vec<Monitor> {
        serde_json::from_str(include_str!("../../hypr/tests/fixtures/monitors.json")).unwrap()
    }

    /// A state with Hyprland's config and displays.toml in a new folder.
    fn state_in(name: &str) -> (State, PathBuf) {
        let dir = std::env::temp_dir().join(format!("lituus-displays-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Hyprland's config loads Lituus's file.
        std::fs::write(dir.join("hyprland.lua"), "require(\"lituus\")\n").unwrap();
        let mut st =
            State { hypr_dir: Some(dir.clone()), store_path: Some(dir.join("displays.toml")), ..State::default() };
        let read = read_in(&st, true, fixture());
        loaded(&mut st, Ok(read));
        (st, dir)
    }

    /// Hyprland's `monitors`, with the config in the state's folder.
    fn read_in(st: &State, lua: bool, monitors: Vec<Monitor>) -> Read {
        let dir = st.hypr_dir.clone().unwrap_or_else(|| "/nonexistent".into());
        Read::with_config(Hyprland::at("/nonexistent"), &dir, lua, monitors)
    }

    /// Hyprland's monitors read again.
    fn reread(st: &mut State, monitors: &[Monitor]) {
        let read = read_in(st, true, monitors.to_vec());
        loaded(st, Ok(read));
    }

    /// A displays.toml Lituus can't read (a typo, or not UTF-8) isn't replaced by an empty one:
    /// not by a profile save, nor by Keep. The page says why.
    #[test]
    fn a_displays_toml_it_cant_read_isnt_written_over() {
        for (name, broken) in [
            (
                "broken-typo",
                b"switch_on_hotplug = true\nswitch_on_hotplugg = true\n\n[[profile]]\nname = \"Desk\"\n".to_vec(),
            ),
            ("broken-utf8", b"# caf\xe9\n[[profile]]\nname = \"Desk\"\n".to_vec()),
        ] {
            let dir = std::env::temp_dir().join(format!("lituus-displays-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("hyprland.lua"), "require(\"lituus\")\n").unwrap();
            std::fs::write(dir.join("displays.toml"), &broken).unwrap();
            let mut st =
                State { hypr_dir: Some(dir.clone()), store_path: Some(dir.join("displays.toml")), ..State::default() };
            let read = read_in(&st, true, fixture());
            loaded(&mut st, Ok(read));
            let w = weak();
            act(&w, &mut st, "profile-save", "Couch", 0.0);
            act(&w, &mut st, "select", "3", 0.0);
            act(&w, &mut st, "rate", "0", 0.0);
            act(&w, &mut st, "apply", "", 0.0);
            assert!(st.keep_pending());
            act(&w, &mut st, "keep", "", 0.0);
            assert_eq!(std::fs::read(dir.join("displays.toml")).unwrap(), broken, "{name}: the file was replaced");
            // Lituus's own file is written all the same.
            assert!(std::fs::read_to_string(dir.join("lituus.lua")).unwrap().contains("hl.monitor"));
            let (v, rows) = view(&st);
            assert!(v.status.starts_with("Couldn't read displays.toml ("), "{name}: {}", v.status);
            assert!(v.store_error.contains("saves no profiles until it's fixed"), "{name}: {}", v.store_error);
            assert_eq!(rows.profiles.len(), 0);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// Once the file is fixed, the next read of the monitors takes it.
    #[test]
    fn a_fixed_displays_toml_is_read_again() {
        let (mut st, dir) = state_in("fixed");
        std::fs::write(dir.join("displays.toml"), "[[profile]]\nname = \"Desk\"\ntransfrom = 1\n").unwrap();
        st.store_read = false;
        reread(&mut st, &fixture());
        assert_eq!(st.store_error.as_deref(), Some("line 3: unknown field `transfrom`"));
        std::fs::write(dir.join("displays.toml"), "[[profile]]\nname = \"Desk\"\n").unwrap();
        reread(&mut st, &fixture());
        assert_eq!((st.store_error.as_deref(), st.store.profiles.len()), (None, 1));
        assert_eq!(view(&st).0.store_error, "");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_layout_is_ordered_left_to_right() {
        let st = state();
        let ports: Vec<String> = st.monitors.iter().map(|m| m.name.clone()).collect();
        assert_eq!(ports, ["DP-3", "HDMI-A-3", "DP-5", "DP-4"]);
        let (v, rows) = view(&st);
        assert_eq!(v.state, "list");
        assert_eq!(v.sub, "4 monitors");
        assert_eq!((v.bounds_w, v.bounds_h), (7680.0, 2880.0));
        assert_eq!(rows.monitors[2].sub, "3840 × 2160 · 240 Hz");
        // 239.76 Hz, rounded on the layout.
        assert_eq!(rows.monitors[0].sub, "2560 × 1440 · 240 Hz");
    }

    /// A small tile's text shrinks with it, the port elides instead of running past the edge,
    /// and the lines that don't fit go: the number and the port stay.
    #[test]
    fn small_tiles_keep_their_text_inside() {
        use i_slint_backend_testing::ElementHandle;
        use slint::{ComponentHandle, LogicalSize};
        i_slint_backend_testing::init_no_event_loop();
        let window = crate::MainWindow::new().unwrap();
        bind_rows(&window);
        window.window().set_size(LogicalSize::new(1040.0, 600.0));
        window.set_page("displays".into());
        // One monitor far off to the right, so that the layout draws them all small.
        let mut monitors = fixture();
        monitors.iter_mut().find(|m| m.name == "DP-4").unwrap().x += 14000;
        let mut st = state();
        reread(&mut st, &monitors);
        render(&window, &st);
        window.show().unwrap();
        for m in view(&st).1.monitors.iter() {
            let label = format!("{}, {}, {}", m.port, m.name, m.sub);
            let tile = ElementHandle::find_by_accessible_label(&window, &label).next().unwrap();
            let (t, ts) = (tile.absolute_position(), tile.size());
            assert!(ts.height < 60.0, "{label} is {ts:?}, not small");
            let inside = |e: &ElementHandle| {
                let (p, s) = (e.absolute_position(), e.size());
                p.x >= t.x
                    && p.y >= t.y
                    && p.x + s.width <= t.x + ts.width + 0.5
                    && p.y + s.height <= t.y + ts.height + 0.5
            };
            let overlaps = |e: &ElementHandle| {
                let (p, s) = (e.absolute_position(), e.size());
                p.x < t.x + ts.width && t.x < p.x + s.width && p.y < t.y + ts.height && t.y < p.y + s.height
            };
            let port: Vec<_> = ElementHandle::find_by_accessible_label(&window, &m.port).filter(overlaps).collect();
            assert_eq!(port.len(), 1, "{label}: the port");
            assert!(inside(&port[0]), "{label}: the port runs past the edge");
            for text in [&m.name, &m.sub] {
                for e in ElementHandle::find_by_accessible_label(&window, text).filter(overlaps) {
                    assert!(inside(&e), "{label}: {text} is cut off");
                }
            }
        }
    }

    #[test]
    fn edits_wait_for_apply() {
        let mut st = state();
        let w = weak();
        act(&w, &mut st, "select", "2", 0.0);
        assert_eq!(view(&st).0.sel_title, "Samsung Odyssey G81SF");
        // 160 %, the next scale up that 3840 × 2160 divides into whole pixels.
        act(&w, &mut st, "scale", "5", 0.0);
        assert!((st.edit[2].scale - 1.6).abs() < 1e-9);
        let v = view(&st).0;
        assert!(v.can_apply && v.can_revert);
        assert_eq!(v.status, "1 change not applied");
        assert_eq!(v.scale_hint, "Looks like 2400 × 1350 · not applied yet");
        // 133 % makes the G8 bigger than the gap to DP-4.
        act(&w, &mut st, "scale", "3", 0.0);
        assert!((st.edit[2].scale - 4.0 / 3.0).abs() < 1e-9);
        assert!(view(&st).0.status.contains("overlap"));
        act(&w, &mut st, "revert", "", 0.0);
        assert_eq!(st.edit, st.live);
    }

    /// Scale is one list of the usual scales, as percentages with the size they give, and
    /// "Other…" for the rest.
    #[test]
    fn scale_is_a_list_of_percentages_and_other() {
        let mut st = state();
        let w = weak();
        act(&w, &mut st, "select", "2", 0.0);
        let v = view(&st).0;
        let scales: Vec<String> = v.scales.iter().map(|s| s.to_string()).collect();
        assert_eq!(scales, ["100 %", "120 %", "125 %", "133 %", "150 %", "160 %", "167 %", "200 %", "Other…"]);
        assert_eq!(v.scale_details.row_data(3).unwrap(), "Looks like 2880 × 1620");
        assert_eq!((v.scale, v.scale_other), (4, false));
        assert_eq!(v.scale_hint, "Looks like 2560 × 1440");

        // "Other…" shows the field with the scale in use; an odd scale Hyprland takes goes in.
        act(&w, &mut st, "scale", "8", 0.0);
        let v = view(&st).0;
        assert_eq!((v.scale, v.scale_other, v.scale_text.as_str()), (8, true, "1.5"));
        act(&w, &mut st, "scale-text", "1.875", 0.0);
        assert!((st.edit[2].scale - 1.875).abs() < 1e-9);
        assert_eq!(view(&st).0.scale_hint, "Looks like 2048 × 1152 · not applied yet");
        // As a percentage too, and to the exact scale.
        act(&w, &mut st, "scale-text", "133.3 %", 0.0);
        assert!((st.edit[2].scale - 4.0 / 3.0).abs() < 1e-9);
        assert_eq!(view(&st).0.scale, 8, "still under Other… while it's chosen");

        // One it doesn't take stays in the field, marked, and the monitor keeps its scale.
        act(&w, &mut st, "scale-text", "1.3", 0.0);
        let v = view(&st).0;
        assert!((st.edit[2].scale - 4.0 / 3.0).abs() < 1e-9);
        assert_eq!(v.scale_text, "1.3");
        assert!(!v.scale_valid);
        assert_eq!(v.scale_hint, "Hyprland can't use 1.3 at 3840 × 2160; 1.333 is the nearest");
        act(&w, &mut st, "scale-text", "big", 0.0);
        assert_eq!(view(&st).0.scale_hint, "Type a scale, such as 1.25 or 125 %");
        // Picking from the list again forgets it.
        act(&w, &mut st, "scale", "0", 0.0);
        let v = view(&st).0;
        assert_eq!((v.scale, v.scale_other, v.scale_valid), (0, false, true));
        assert_eq!(st.edit[2].scale, 1.0);
        // An odd scale in use shows as Other… by itself.
        st.edit[2].scale = 1.875;
        assert_eq!((view(&st).0.scale, view(&st).0.scale_other), (8, true));
    }

    /// Text that isn't a number stays in its field, marked, and changes nothing; the next
    /// number replaces it. A field that differs from what's applied says so.
    #[test]
    fn typed_fields_keep_what_they_cant_use() {
        let mut st = state();
        let w = weak();
        act(&w, &mut st, "select", "3", 0.0);
        act(&w, &mut st, "x", "65oo", 0.0);
        let v = view(&st).0;
        assert_eq!((v.x_text.as_str(), v.x_bad, v.y_bad), ("65oo", true, false));
        assert_eq!(v.position_hint, "Type whole numbers of layout pixels");
        assert_eq!(st.edit, st.live);
        assert_eq!(v.status, "No changes");
        act(&w, &mut st, "x", " 6400 ", 0.0);
        let v = view(&st).0;
        assert_eq!((v.x_text.as_str(), v.x_bad), ("6400", false));
        assert_eq!(v.position_hint, "Not applied yet");

        act(&w, &mut st, "reserved", "2:-4", 0.0);
        let (v, rows) = view(&st);
        assert_eq!(rows.reserved[2], "-4");
        assert_eq!(v.reserved_bad.row_data(2), Some(true));
        assert_eq!(v.reserved_hint, "Type whole numbers of pixels, 0 or more");
        act(&w, &mut st, "reserved", "2:40", 0.0);
        assert_eq!(st.edit[3].reserved, [0, 0, 40, 0]);
        assert_eq!(view(&st).0.reserved_hint, "Not applied yet");
        // Another monitor, or Revert, forgets the text.
        act(&w, &mut st, "x", "x", 0.0);
        act(&w, &mut st, "select", "2", 0.0);
        act(&w, &mut st, "select", "3", 0.0);
        assert!(!view(&st).0.x_bad);
        act(&w, &mut st, "revert", "", 0.0);
        assert_eq!(view(&st).0.position_hint, "");
    }

    #[test]
    fn a_bad_scale_or_an_overlap_keeps_apply_off() {
        let mut st = state();
        let w = weak();
        // A scale that isn't valid (from a profile, say).
        st.edit[3].scale = 1.3;
        assert!(view(&st).0.status.contains("can't use scale 1.3"));
        assert!(!view(&st).0.can_apply);
        act(&w, &mut st, "revert", "", 0.0);
        // DP-4 moved onto the G8.
        act(&w, &mut st, "select", "3", 0.0);
        act(&w, &mut st, "x", "4000", 0.0);
        assert!(view(&st).0.status.contains("overlap"), "{}", view(&st).0.status);
    }

    // The fixture's monitors, all 2560 × 1440 in layout pixels: DP-3 at 1218, 2393, HDMI-A-3 at
    // 3778, 953, the G8 (DP-5) under it at 3778, 2393, and DP-4 right of that at 6338, 2393.

    #[test]
    fn a_dragged_monitor_snaps_against_an_edge() {
        let st = state();
        // DP-4 50 px right of the G8 and well above it: its left edge goes to the G8's right one.
        let at = snap(&st, 3, 6388.0, 1993.0, 100.0, false);
        assert_eq!((at.x, at.y), (6338.0, 1993.0));
        assert!(at.v && !at.h);
        // The line is at that edge, over DP-4 and both monitors whose right edge it is.
        assert_eq!((at.vx, at.vy1, at.vy2), (6338.0, 953.0, 3833.0));
    }

    #[test]
    fn a_dragged_monitor_snaps_in_line_with_another() {
        // DP-4 at half the size (1280 × 720), far right of the others and 30 px below HDMI-A-3's
        // top: the tops line up.
        let mut st = state();
        st.edit[3].scale = 2.0;
        let at = snap(&st, 3, 6838.0, 983.0, 100.0, false);
        assert_eq!((at.x, at.y), (6838.0, 953.0));
        assert!(at.h && !at.v);
        assert_eq!((at.hy, at.hx1, at.hx2), (953.0, 3778.0, 8118.0));
        // 12 px off the G8's centre.
        let at = snap(&st, 3, 4430.0, 4000.0, 100.0, false);
        assert_eq!((at.x, at.vx), (4418.0, 5058.0));
    }

    #[test]
    fn snapping_needs_the_edge_near_and_no_shift() {
        let st = state();
        // Farther than the threshold.
        let at = snap(&st, 3, 6388.0, 1993.0, 40.0, false);
        assert_eq!((at.x, at.y, at.v, at.h), (6388.0, 1993.0, false, false));
        // Shift held.
        let at = snap(&st, 3, 6388.0, 1993.0, 100.0, true);
        assert_eq!((at.x, at.y, at.v, at.h), (6388.0, 1993.0, false, false));
        // On whole layout pixels either way.
        let at = snap(&st, 3, 6388.4, 1993.6, 100.0, true);
        assert_eq!((at.x, at.y), (6388.0, 1994.0));
        // Snapping changes nothing; only the drop does.
        assert_eq!(st.edit, st.live);
    }

    #[test]
    fn a_drop_on_another_monitor_goes_next_to_it() {
        let mut st = state();
        // DP-4 dropped 538 px into the G8: it goes back against its right edge, at the same height.
        drop(&mut st, 3, 5800.0, 2300.0);
        assert_eq!((st.edit[3].x, st.edit[3].y), (6338, 2300));
        assert!(!view(&st).0.status.contains("overlap"));
        // Dropped onto DP-3 and the G8 at once, nearest their bottom edges: under them.
        drop(&mut st, 3, 2400.0, 3300.0);
        assert_eq!((st.edit[3].x, st.edit[3].y), (2400, 3833));
    }

    #[test]
    fn a_drop_away_from_the_others_goes_against_the_nearest() {
        let mut st = state();
        // 662 px right of the G8.
        drop(&mut st, 3, 7000.4, 2392.6);
        assert_eq!((st.edit[3].x, st.edit[3].y), (6338, 2393));
        // Far under DP-3: up against its bottom.
        drop(&mut st, 3, 1218.0, 5000.0);
        assert_eq!((st.edit[3].x, st.edit[3].y), (1218, 3833));
        // Only touching at a corner is not touching.
        drop(&mut st, 3, 6338.0, 3833.0);
        assert_eq!((st.edit[3].x, st.edit[3].y), (6338, 3833 - 1440));
    }

    #[test]
    fn a_drop_where_it_fits_stays_there() {
        let mut st = state();
        // Right of HDMI-A-3, sharing some of its edge with it, and on top of nothing.
        drop(&mut st, 3, 6338.0, 900.0);
        assert_eq!((st.edit[3].x, st.edit[3].y), (6338, 900));
        // Left of DP-3 and past the layout's edge: everything moves right, so it starts at 0.
        drop(&mut st, 3, -1342.0, 2393.0);
        assert_eq!((st.edit[3].x, st.edit[3].y), (0, 2393));
        assert_eq!(st.edit[0].x, 2560);
    }

    /// A drag moves the tile 1:1 with the pointer, from where it was grabbed, and asks Rust only
    /// where it lines up (`snap`, which changes nothing); the drop is the only change. A press
    /// that moves less than the dead zone only selects.
    #[test]
    fn a_drag_moves_only_the_tile_until_the_drop() {
        use i_slint_backend_testing::ElementHandle;
        use slint::platform::{PointerEventButton, WindowEvent};
        use slint::{ComponentHandle, LogicalPosition, LogicalSize};
        use std::cell::RefCell;
        i_slint_backend_testing::init_no_event_loop();
        let window = crate::MainWindow::new().unwrap();
        bind_rows(&window);
        window.window().set_size(LogicalSize::new(1200.0, 760.0));
        window.set_page("displays".into());
        let st = state();
        render(&window, &st);
        window.show().unwrap();
        let calls = Rc::new(RefCell::new(Vec::<String>::new()));
        let c = calls.clone();
        // As it is, so the tile is where the pointer puts it.
        window.on_displays_snap(move |i, x, y, _, _| {
            c.borrow_mut().push(format!("snap {i}"));
            DragSnap { x, y, ..DragSnap::default() }
        });
        let c = calls.clone();
        let drops = Rc::new(RefCell::new(Vec::new()));
        let d = drops.clone();
        window.on_displays_drop(move |i, x, y| {
            c.borrow_mut().push(format!("drop {i}"));
            d.borrow_mut().push((x, y));
        });
        let c = calls.clone();
        window.on_displays_act(move |verb, arg, _| c.borrow_mut().push(format!("{verb} {arg}")));

        let m = view(&st).1.monitors[3].clone();
        let label = format!("{}, {}, {}", m.port, m.name, m.sub);
        let tile = || ElementHandle::find_by_accessible_label(&window, &label).next().unwrap();
        let (start, size) = (tile().absolute_position(), tile().size());
        let at =
            |dx: f32, dy: f32| LogicalPosition::new(start.x + size.width / 2.0 + dx, start.y + size.height / 2.0 + dy);
        let send = |e: WindowEvent| window.window().dispatch_event(e);
        let button = PointerEventButton::Left;

        // A click that wobbles a little.
        send(WindowEvent::PointerPressed { position: at(0.0, 0.0), button });
        send(WindowEvent::PointerMoved { position: at(3.0, -2.0) });
        assert_eq!(tile().absolute_position(), start);
        send(WindowEvent::PointerReleased { position: at(3.0, -2.0), button });
        assert_eq!(*calls.borrow(), ["select 3"]);
        calls.borrow_mut().clear();

        // A drag.
        send(WindowEvent::PointerPressed { position: at(0.0, 0.0), button });
        for step in 1..=10 {
            let d = step as f32 * 5.0;
            send(WindowEvent::PointerMoved { position: at(d, -d) });
            let p = tile().absolute_position();
            assert!((p.x - (start.x + d)).abs() <= 1.0 && (p.y - (start.y - d)).abs() <= 1.0, "{step}: {p:?}");
        }
        // (The press selects again: this test doesn't render the selection.)
        assert_eq!(calls.borrow()[0], "select 3");
        assert_eq!(calls.borrow()[1..], ["snap 3"; 10], "one per move, and nothing else");
        send(WindowEvent::PointerReleased { position: at(50.0, -50.0), button });
        assert_eq!(calls.borrow().last().unwrap(), "drop 3");
        assert_eq!(calls.borrow().iter().filter(|c| c.starts_with("drop")).count(), 1);
        // 50 px on the screen, in layout pixels (the tile is a 6 px gap smaller than the monitor),
        // give or take a pixel's rounding.
        let k = (size.width + 6.0) / m.w;
        let (x, y) = drops.borrow()[0];
        assert!((x - (m.x + 50.0 / k)).abs() < 1.5 / k && (y - (m.y - 50.0 / k)).abs() < 1.5 / k, "{x}, {y}");
        // Back where the model has it, which the drop (not called here) would have changed.
        assert_eq!(tile().absolute_position(), start);
    }

    /// A field hands over what was typed on Enter, and when Tab takes the focus away; not on
    /// every key, and not when nothing was typed.
    #[test]
    fn position_fields_commit_on_enter_and_on_leaving() {
        use i_slint_backend_testing::ElementHandle;
        use slint::platform::{Key, PointerEventButton, WindowEvent};
        use slint::{ComponentHandle, LogicalPosition, LogicalSize, SharedString};
        use std::cell::RefCell;
        i_slint_backend_testing::init_no_event_loop();
        let window = crate::MainWindow::new().unwrap();
        bind_rows(&window);
        window.window().set_size(LogicalSize::new(1200.0, 760.0));
        window.set_page("displays".into());
        render(&window, &state());
        window.show().unwrap();
        let calls = Rc::new(RefCell::new(Vec::<String>::new()));
        let c = calls.clone();
        window.on_displays_act(move |verb, arg, _| c.borrow_mut().push(format!("{verb} {arg}")));
        let send = |e: WindowEvent| window.window().dispatch_event(e);
        let key = |k: SharedString| {
            send(WindowEvent::KeyPressed { text: k.clone() });
            send(WindowEvent::KeyReleased { text: k });
        };
        // The field, not the "X" beside it.
        let field = |label: &str| {
            let e = ElementHandle::find_by_accessible_label(&window, label)
                .find(|e| e.accessible_value().is_some())
                .unwrap();
            let (p, s) = (e.absolute_position(), e.size());
            LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
        };
        let retype = |label: &str, text: &str| {
            let at = field(label);
            send(WindowEvent::PointerPressed { position: at, button: PointerEventButton::Left });
            send(WindowEvent::PointerReleased { position: at, button: PointerEventButton::Left });
            key(Key::End.into());
            for _ in 0..6 {
                key(Key::Backspace.into());
            }
            for c in text.chars() {
                key(c.to_string().into());
            }
        };

        // The focus leaving shows on the next turn of the event loop.
        let next_turn = || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::ZERO);
        retype("X", "1300");
        next_turn();
        assert!(calls.borrow().is_empty(), "{:?}", calls.borrow());
        key(Key::Tab.into());
        next_turn();
        assert_eq!(*calls.borrow(), ["x 1300"]);
        // Tab on from Y, with nothing typed: nothing to hand over.
        key(Key::Tab.into());
        next_turn();
        assert_eq!(calls.borrow().len(), 1);
        retype("Y", "2000");
        key(Key::Return.into());
        assert_eq!(calls.borrow()[1..], ["y 2000"]);
    }

    #[test]
    fn resolution_picks_the_fastest_rate_and_a_scale_that_fits() {
        let mut st = state();
        let w = weak();
        act(&w, &mut st, "select", "2", 0.0);
        act(&w, &mut st, "resolution", "2", 0.0); // 1920 × 1080
        assert_eq!(st.edit[2].mode, Mode { width: 1920, height: 1080, refresh: 240_000 });
        assert!(scale_is_valid(1920, 1080, st.edit[2].scale));
        act(&w, &mut st, "mirror", "1", 0.0);
        assert_eq!(st.edit[2].mirror.as_deref(), Some("desc:Samsung Electric Company Odyssey G61SH HNAL600836"));
        act(&w, &mut st, "colour", "2", 0.0);
        act(&w, &mut st, "bitdepth", "1", 0.0);
        assert!(st.edit[2].lua_live(Some(-1)).contains(r#"bitdepth = 10, cm = "hdr""#));
    }

    #[test]
    fn turning_monitors_off_comes_last() {
        let st = state();
        let mut to = st.live.clone();
        to[0].disabled = true;
        to[1].scale = 2.0;
        let order: Vec<bool> = changes(&st.live, &to).iter().map(|r| r.disabled).collect();
        assert_eq!(order, [false, true]);
    }

    #[test]
    fn workspaces_bind_with_one_default_per_monitor() {
        let mut st = state();
        let w = weak();
        act(&w, &mut st, "ws-monitor", "0", 3.0); // workspace 1 on the G8 (third in the list)
        act(&w, &mut st, "ws-monitor", "1", 3.0);
        act(&w, &mut st, "ws-default", "0", 0.0);
        act(&w, &mut st, "ws-default", "1", 0.0);
        let g8 = st.monitors[2].selector(&st.monitors);
        let defaults: Vec<(&str, bool)> = st.ws_edit.iter().map(|w| (w.workspace.as_str(), w.default)).collect();
        assert_eq!(defaults, [("1", false), ("2", true)]);
        assert!(st.ws_edit.iter().all(|w| w.monitor == g8));
        let (v, rows) = view(&st);
        assert_eq!(v.status, "2 changes not applied");
        assert!(v.can_apply);
        assert_eq!(rows.monitors[2].workspaces, "1  2★");
        act(&w, &mut st, "ws-monitor", "0", 0.0);
        assert_eq!(st.ws_edit.len(), 1);
    }

    #[test]
    fn a_profile_for_exactly_these_monitors_switches_by_itself() {
        let mut st = state();
        let mut desk: Vec<MonitorRule> = st.live.clone();
        desk[1].disabled = true; // the TV off
        st.store.switch_on_hotplug = true;
        st.store.profiles.push(Profile {
            name: "Desk".into(),
            auto: true,
            monitors: desk.iter().map(StoredMonitor::from).collect(),
            ..Profile::default()
        });
        // The real displays.toml mustn't be touched: no file, no Hyprland here.
        let profile =
            st.store.matching(&st.monitors.iter().map(|m| m.selector(&st.monitors)).collect::<Vec<_>>()).cloned();
        assert_eq!(profile.as_ref().map(|p| p.name.as_str()), Some("Desk"));
        assert_eq!(profile_rules(&st, &profile.unwrap()), desk);
        assert_eq!(st.store.active(&desk), Some(0));
        assert_eq!(st.store.active(&st.live), None);
    }

    #[test]
    fn updating_or_deleting_a_profile_asks_first() {
        let mut st = state();
        let w = weak();
        let mut desk = st.live.clone();
        desk[1].disabled = true;
        let desk: Vec<StoredMonitor> = desk.iter().map(StoredMonitor::from).collect();
        st.store.profiles.push(Profile { name: "Desk".into(), monitors: desk, ..Profile::default() });
        st.store.profiles.push(Profile { name: "TV".into(), ..Profile::default() });
        let before = st.store.profiles.clone();

        // Asking changes nothing, so Cancel and Esc only have to close the dialog.
        let delete = act(&w, &mut st, "profile-delete", "0", 0.0).unwrap();
        assert_eq!(delete.title, "Delete Desk?");
        assert_eq!(delete.then, Confirmed::Displays("profile-delete", "Desk".into()));
        let update = act(&w, &mut st, "profile-update", "0", 0.0).unwrap();
        assert_eq!(update.title, "Update Desk?");
        assert_eq!(update.button, "Update");
        // Only Delete loses something: Update's button isn't red.
        assert!(delete.destructive && !update.destructive);
        assert_eq!(st.store.profiles, before);
        assert_eq!(act(&w, &mut st, "profile-delete", "5", 0.0), None);

        // Accepted, by name: the list may have changed while the dialog was open.
        assert!(change_profile(&mut st, "profile-update", "Desk"));
        let live: Vec<StoredMonitor> = st.live.iter().map(StoredMonitor::from).collect();
        assert_eq!(st.store.profiles[0].monitors, live);
        st.store.profiles.swap(0, 1);
        assert!(change_profile(&mut st, "profile-delete", "Desk"));
        let names: Vec<&str> = st.store.profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["TV"]);
        assert!(!change_profile(&mut st, "profile-delete", "Desk"));
    }

    #[test]
    fn nothing_to_save_before_lituus_wrote_its_file() {
        let (st, dir) = state_in("first");
        let v = view(&st).0;
        assert_eq!(v.status, "No changes");
        assert!(!v.can_save && !v.can_apply && !v.can_revert);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_change_made_outside_lituus_isnt_an_edit() {
        let mut st = state();
        let mut moved = fixture();
        moved[2].x += 100; // DP-4
        reread(&mut st, &moved);
        assert_eq!(st.edit, st.live);
        assert_eq!(st.edit[3].x, 6438);
        // An edit in progress stays.
        act(&weak(), &mut st, "select", "3", 0.0);
        act(&weak(), &mut st, "x", "7000", 0.0);
        reread(&mut st, &moved);
        assert_eq!(st.edit[3].x, 7000);
    }

    /// A monitor rule in the user's config that runs after Lituus's file wins at every load
    /// (R6-5). The status names it instead of calling Lituus's file older, and Save, which
    /// wouldn't change what wins, is off.
    #[test]
    fn a_later_rule_in_the_config_is_named() {
        let (mut st, dir) = state_in("later");
        act(&weak(), &mut st, "save", "", 0.0);
        std::fs::write(dir.join("hyprland.lua"), "require(\"lituus\")\nrequire(\"monitors\")\n").unwrap();
        std::fs::write(
            dir.join("monitors.lua"),
            "hl.monitor({ output = \"desc:Samsung Electric Company Odyssey G81SF\", mode = \"preferred\", scale = 2 })\n\
             hl.monitor({ output = \"DP-9\", disabled = true })\n",
        )
        .unwrap();
        // Hyprland has the later rule's scale.
        let mut moved = fixture();
        moved[1].scale = 2.0;
        reread(&mut st, &moved);
        let v = view(&st).0;
        assert_eq!(
            v.status,
            "A later line in your config overrides this: monitors.lua, line 1 sets DP-5 again after Lituus's file"
        );
        assert!(!v.can_save);
        // Loaded before Lituus's file, it doesn't win: Lituus's file is older after all.
        std::fs::write(dir.join("hyprland.lua"), "require(\"monitors\")\nrequire(\"lituus\")\n").unwrap();
        reread(&mut st, &moved);
        let v = view(&st).0;
        assert_eq!(v.status, "The config file has older settings than the monitors now");
        assert!(v.can_save);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The user's config is read with the monitors, on the refresh thread (R7-7): the page takes
    /// what that read found, and doesn't read the whole config again on the window's thread.
    #[test]
    fn the_config_is_read_with_the_monitors() {
        let (mut st, dir) = state_in("around");
        let read = read_in(&st, true, fixture());
        assert!(read.around.loaded);
        // Changed after the read: the page goes by the read, until the next one.
        std::fs::write(dir.join("hyprland.lua"), "").unwrap();
        loaded(&mut st, Ok(read));
        assert!(st.loaded);
        reread(&mut st, &fixture());
        assert!(!st.loaded);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A later monitor rule is named as soon as the change it undoes is kept, not only once it
    /// has won (when Hyprland reads its config again, and the change is gone): "Everything is
    /// applied and saved" was the wrong thing to say then (R7-3).
    #[test]
    fn a_later_rule_is_named_right_after_keep() {
        let (mut st, dir) = state_in("later-keep");
        std::fs::write(dir.join("hyprland.lua"), "require(\"lituus\")\nrequire(\"monitors\")\n").unwrap();
        std::fs::write(
            dir.join("monitors.lua"),
            "hl.monitor({ output = \"desc:Samsung Electric Company Odyssey G81SF\", mode = \"preferred\", scale = 2 })\n",
        )
        .unwrap();
        reread(&mut st, &fixture());
        let w = weak();
        let dp5 = st.monitors.iter().position(|m| m.name == "DP-5").unwrap();
        act(&w, &mut st, "select", &dp5.to_string(), 0.0);
        act(&w, &mut st, "rate", "1", 0.0);
        act(&w, &mut st, "apply", "", 0.0);
        act(&w, &mut st, "keep", "", 0.0);
        let mut applied = fixture();
        applied.iter_mut().find(|m| m.name == "DP-5").unwrap().refresh_rate = 144.0;
        reread(&mut st, &applied);
        assert_eq!(
            view(&st).0.status,
            "A later line in your config overrides this: monitors.lua, line 1 sets DP-5 again after Lituus's file"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A later rule that sets a monitor as Lituus's file does changes nothing, so it isn't named:
    /// with Lua it's merged into Lituus's rule, and only the fields it gives count (R7-3).
    #[test]
    fn a_later_rule_that_agrees_isnt_named() {
        let (mut st, dir) = state_in("later-agrees");
        act(&weak(), &mut st, "save", "", 0.0);
        std::fs::write(dir.join("hyprland.lua"), "require(\"lituus\")\nrequire(\"monitors\")\n").unwrap();
        let later = |rule: &str| {
            std::fs::write(dir.join("monitors.lua"), format!("hl.monitor({{ output = \"DP-5\", {rule} }})\n")).unwrap();
        };
        for same in ["scale = 1.50", "scale = \"1.5\", vrr = 1", "sdr_min_luminance = 0.005"] {
            later(same);
            reread(&mut st, &fixture());
            assert_eq!(view(&st).0.status, "Everything is applied and saved", "{same}");
        }
        later("scale = 2");
        reread(&mut st, &fixture());
        assert_eq!(
            view(&st).0.status,
            "A later line in your config overrides this: monitors.lua, line 1 sets DP-5 again after Lituus's file"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_with_older_settings_can_be_saved() {
        let (mut st, dir) = state_in("older");
        std::fs::write(dir.join("lituus.lua"), "-- Written by Lituus (Displays).\n").unwrap();
        reread(&mut st, &fixture());
        let v = view(&st).0;
        assert_eq!(v.status, "The config file has older settings than the monitors now");
        assert!(v.can_save);
        act(&weak(), &mut st, "save", "", 0.0);
        let v = view(&st).0;
        assert_eq!(v.status, "Everything is applied and saved");
        assert!(!v.can_save);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Revert (Esc, a click beside the dialog, "Revert now") right after Apply, before
    /// Hyprland's monitors are read again, takes the Apply back: it starts from what was
    /// applied, not from the last read (the Fable review's C1-1). Quitting does the same.
    #[test]
    fn a_revert_before_the_reread_takes_the_apply_back() {
        let (mut st, dir) = state_in("revert-early");
        let w = weak();
        act(&w, &mut st, "select", "3", 0.0);
        act(&w, &mut st, "rate", "0", 0.0);
        act(&w, &mut st, "apply", "", 0.0);
        let (_, previous) = st.keep.clone().expect("waiting for Keep");
        assert_ne!(st.applied.as_deref(), Some(previous.as_slice()));
        let (rules, ..) = reverting(&st, &previous);
        assert_eq!(rules.len(), 1, "{rules:?}");
        assert!(previous.contains(&rules[0]), "back to the rule before Apply: {rules:?}");
        act(&w, &mut st, "revert-now", "", 0.0);
        assert!(!st.keep_pending());
        assert_eq!(st.edit, previous);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A monitor that drops out during the countdown (some do on a mode they can't show) still
    /// gets its rule from before Apply back when the countdown ends: Hyprland keeps it for when
    /// the monitor comes back. The rules are compared by monitor, not by place in the list.
    #[test]
    fn a_revert_after_the_changed_monitor_dropped_out_still_takes_it_back() {
        let (mut st, dir) = state_in("revert-hotplug");
        let w = weak();
        let previous = st.live.clone();
        let dp4 = st.monitors.iter().position(|m| m.name == "DP-4").unwrap();
        act(&w, &mut st, "select", &dp4.to_string(), 0.0);
        act(&w, &mut st, "rate", "1", 0.0);
        act(&w, &mut st, "apply", "", 0.0);
        assert!(st.keep_pending());
        // DP-4 drops out: Hyprland's monitors are read again without it.
        let without: Vec<Monitor> = fixture().into_iter().filter(|m| m.name != "DP-4").collect();
        reread(&mut st, &without);
        assert!(st.keep_pending());
        let (rules, ..) = reverting(&st, &previous);
        assert!(rules.contains(&previous[dp4]), "DP-4's rule from before Apply: {rules:?}");
        // Nothing else changed, so nothing else is sent.
        assert_eq!(rules.len(), 1, "{rules:?}");
        // The page lists the monitors there are, each with its own rule.
        act(&w, &mut st, "revert-now", "", 0.0);
        assert_eq!(st.edit.len(), st.monitors.len());
        assert!(st.edit.iter().zip(&st.monitors).all(|(r, m)| r.output == m.selector(&st.monitors)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A monitor that has been off since Hyprland started has no mode yet: Hyprland reports it
    /// at 0 × 0. Switched on, it comes on in its preferred mode and next to the others, not as
    /// `mode = "0x0"` at 0, 0 on the layout (a tile of no size, which no overlap check sees).
    #[test]
    fn a_monitor_off_since_login_comes_on_in_its_preferred_mode() {
        let (mut st, dir) = state_in("off-since-login");
        let mut monitors = fixture();
        let m = monitors.iter_mut().find(|m| m.name == "DP-4").unwrap();
        m.disabled = true;
        (m.width, m.height, m.refresh_rate, m.x, m.y) = (0, 0, 0.0, 0, 0);
        reread(&mut st, &monitors);
        let i = st.monitors.iter().position(|m| m.name == "DP-4").unwrap();
        let w = weak();
        act(&w, &mut st, "select", &i.to_string(), 0.0);
        act(&w, &mut st, "enabled", "", 0.0);
        let rule = st.edit[i].clone();
        assert!(!rule.disabled);
        assert_eq!(rule.mode, st.monitors[i].modes()[0], "{rule:?}");
        assert!(scale_is_valid(rule.mode.width, rule.mode.height, rule.scale));
        let me = Rect { x: rule.x, y: rule.y, w: rule.logical_size().0, h: rule.logical_size().1 };
        let others = others(&st, i);
        assert!(others.iter().any(|o| me.touches(o)) && !others.iter().any(|o| me.overlaps(o)), "{me:?}");
        assert!(problem(&st).is_none(), "{:?}", problem(&st));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A monitor that has a place keeps it when it's switched off and on again, a gap to the
    /// others included (typed x and y allow one): only a monitor with no place yet is placed.
    #[test]
    fn a_monitor_switched_off_and_on_stays_where_it_was() {
        let (mut st, dir) = state_in("off-and-on");
        let w = weak();
        let i = st.monitors.iter().position(|m| m.name == "DP-4").unwrap();
        act(&w, &mut st, "select", &i.to_string(), 0.0);
        act(&w, &mut st, "x", "7000", 0.0);
        let at = (st.edit[i].x, st.edit[i].y);
        act(&w, &mut st, "enabled", "", 0.0);
        assert!(st.edit[i].disabled);
        act(&w, &mut st, "enabled", "", 0.0);
        assert!(!st.edit[i].disabled);
        assert_eq!((st.edit[i].x, st.edit[i].y), at);
        assert_eq!(st.edit[i].mode, st.live[i].mode);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn apply_then_keep_ends_saved() {
        let (mut st, dir) = state_in("keep");
        let w = weak();
        // DP-4 from 59.95 Hz to its fastest mode, with VRR on.
        act(&w, &mut st, "select", "3", 0.0);
        act(&w, &mut st, "rate", "0", 0.0);
        act(&w, &mut st, "vrr", "2", 0.0);
        assert_eq!(view(&st).0.status, "1 change not applied");
        act(&w, &mut st, "apply", "", 0.0);
        assert!(st.keep_pending());
        // Hyprland reports the mode it listed as 239.76 Hz as 239.757, and not the VRR setting.
        let mut after = fixture();
        after[2].refresh_rate = 239.757;
        reread(&mut st, &after);
        act(&w, &mut st, "keep", "", 0.0);
        reread(&mut st, &after);
        let v = view(&st).0;
        assert_eq!(v.status, "Everything is applied and saved");
        assert!(!v.can_apply && !v.can_save);
        assert_eq!(st.live[3].vrr, Some(1));
        // After a restart, the VRR setting comes from the file.
        let mut again = State { hypr_dir: st.hypr_dir.clone(), store_path: st.store_path.clone(), ..State::default() };
        reread(&mut again, &after);
        assert_eq!(again.live[3].vrr, Some(1));
        assert_eq!(view(&again).0.status, "Everything is applied and saved");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn monitors_can_be_named_by_port() {
        let (mut st, dir) = state_in("names");
        let w = weak();
        // The G8 mirrors DP-3, and workspace 1 opens on the G8.
        let mut mirrored = fixture();
        mirrored[1].mirror_of = "0".into();
        reread(&mut st, &mirrored);
        act(&w, &mut st, "ws-monitor", "0", 3.0);
        act(&w, &mut st, "keep", "", 0.0);
        act(&w, &mut st, "profile-save", "Desk", 0.0);
        let text = st.text(&st.edit);
        assert!(text.contains(r#"output = "desc:Samsung Electric Company Odyssey G61SH HNAL600836""#), "{text}");
        assert!(text.contains(r#"mirror = "desc:Samsung Electric Company Odyssey G61SH HNAL600836""#), "{text}");
        assert!(text.contains(r#"monitor = "desc:Samsung Electric Company Odyssey G81SF HNAY500052""#), "{text}");
        assert_eq!(view(&st).0.status, "Everything is applied and saved");

        // It waits for Apply, like everything on the page.
        act(&w, &mut st, "name-by-description", "", 0.0);
        let v = view(&st).0;
        assert!(!v.by_description);
        assert_eq!(v.status, "1 change not applied");
        assert!(st.text(&st.edit).contains("desc:"));
        // Apply has nothing for Hyprland to try, so nothing to keep: it writes the file.
        act(&w, &mut st, "apply", "", 0.0);
        assert!(!st.keep_pending());
        let text = st.text(&st.edit);
        assert!(!text.contains("desc:"), "{text}");
        assert!(text.contains(r#"output = "DP-3""#) && text.contains(r#"mirror = "DP-3""#), "{text}");
        assert!(text.contains(r#"hl.workspace_rule({ workspace = "1", monitor = "DP-5" })"#), "{text}");
        assert!(text.contains("-- Profile: Desk"), "{text}");
        assert_eq!(std::fs::read_to_string(dir.join("lituus.lua")).unwrap(), text);
        assert_eq!(view(&st).0.status, "Everything is applied and saved");
        // Profiles still match the monitors, and the setting is remembered.
        let connected: Vec<String> = st.monitors.iter().map(|m| m.selector(&st.monitors)).collect();
        assert_eq!(st.store.matching(&connected).map(|p| p.name.as_str()), Some("Desk"));
        assert_eq!(st.store.active(&st.live), Some(0));
        assert!(!profiles::load(&dir.join("displays.toml")).unwrap().name_by_description);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// "Switch when monitors are plugged in", "Switch by itself" and "Run after switching" wait
    /// for Apply too; Revert drops them.
    #[test]
    fn profile_options_wait_for_apply() {
        let (mut st, dir) = state_in("options");
        let w = weak();
        // On when there's no displays.toml yet.
        assert!(st.store.switch_on_hotplug);
        act(&w, &mut st, "profile-save", "Desk", 0.0);
        act(&w, &mut st, "switch-hotplug", "", 0.0);
        act(&w, &mut st, "profile-auto", "0", 0.0);
        act(&w, &mut st, "profile-exec", "0:pkill -SIGUSR2 waybar", 0.0);
        let (v, rows) = view(&st);
        assert!(!v.switch_hotplug);
        let row = rows.profiles[0].clone();
        assert!(!row.auto);
        assert_eq!((row.exec.as_str(), row.exec_hint.as_str()), ("pkill -SIGUSR2 waybar", "Not applied yet"));
        assert_eq!(v.status, "2 changes not applied");
        assert!(v.can_apply && v.can_revert);
        // Nothing saved yet.
        let saved = profiles::load(&dir.join("displays.toml")).unwrap();
        assert!(saved.switch_on_hotplug && saved.profiles[0].auto && saved.profiles[0].exec.is_empty());
        act(&w, &mut st, "revert", "", 0.0);
        assert!(view(&st).0.switch_hotplug);
        assert!(view(&st).1.profiles[0].auto);

        // Applied: saved, with no Keep to wait for.
        act(&w, &mut st, "switch-hotplug", "", 0.0);
        act(&w, &mut st, "profile-exec", "0:notify-send Desk", 0.0);
        act(&w, &mut st, "apply", "", 0.0);
        assert!(!st.keep_pending());
        let saved = profiles::load(&dir.join("displays.toml")).unwrap();
        assert!(!saved.switch_on_hotplug);
        assert_eq!(saved.profiles[0].exec, "notify-send Desk");
        let (v, rows) = view(&st);
        assert_eq!(v.status, "Everything is applied and saved");
        assert_eq!(rows.profiles[0].exec_hint, "");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Saving writes the Displays part only: the Input part and the user's lines before the
    /// first part stay, in Lua and in hyprlang.
    #[test]
    fn saving_keeps_the_input_part() {
        for lua in [true, false] {
            let (mut st, dir) = state_in(if lua { "input-lua" } else { "input-conf" });
            std::fs::write(dir.join("hyprland.conf"), format!("source = {}\n", dir.join("lituus.conf").display()))
                .unwrap();
            let file = ConfigFile::new(&dir, lua);
            let comment = if lua { "--" } else { "#" };
            let input = lituus_hypr::InputSettings::default().file(lua);
            let old = format!("{comment} Written by Lituus (Displays).\n");
            std::fs::write(file.path(), format!("{comment} Mine.\n\n{old}\n{input}")).unwrap();
            let read = read_in(&st, lua, fixture());
            loaded(&mut st, Ok(read));
            assert_eq!(st.saved.as_deref(), Some(old.as_str()));
            assert_eq!(view(&st).0.status, "The config file has older settings than the monitors now");
            act(&weak(), &mut st, "save", "", 0.0);
            let text = st.text(&st.live);
            assert!(text.contains(if lua { "hl.monitor(" } else { "monitor = " }), "{text}");
            assert_eq!(file.read().unwrap(), format!("{comment} Mine.\n\n{text}\n{input}"));
            assert_eq!(view(&st).0.status, "Everything is applied and saved");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// The Input part isn't older Displays settings.
    #[test]
    fn an_input_part_doesnt_make_the_file_older() {
        let (mut st, dir) = state_in("input-after");
        act(&weak(), &mut st, "save", "", 0.0);
        let file = ConfigFile::new(&dir, true);
        file.write_section("Input", &lituus_hypr::InputSettings::default().file(true)).unwrap();
        reread(&mut st, &fixture());
        let v = view(&st).0;
        assert_eq!(v.status, "Everything is applied and saved");
        assert!(!v.can_save);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Switching to a profile on hotplug writes the Displays part only.
    #[test]
    fn switching_on_hotplug_keeps_the_input_part() {
        let (mut st, dir) = state_in("input-hotplug");
        let file = ConfigFile::new(&dir, true);
        let input = lituus_hypr::InputSettings::default().file(true);
        file.write_section("Input", &input).unwrap();
        act(&weak(), &mut st, "profile-save", "Desk", 0.0);
        // DP-4 moved outside Lituus; the profile puts it back.
        let mut moved = fixture();
        moved[2].x += 100;
        reread(&mut st, &moved);
        auto_switch(&weak(), &mut st);
        let text = file.read().unwrap();
        assert!(text.contains(r#"position = "6338x2393""#), "{text}");
        assert_eq!(lituus_hypr::section(&text, "Input").as_deref(), Some(input.as_str()));
        assert_eq!(lituus_hypr::section(&text, "Displays"), st.saved);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A profile switching on hotplug doesn't write the Displays part while lituus.conf still has
    /// one that couldn't be carried over to lituus.lua (R2-4): that would resolve it without the
    /// user, and lituus.conf would go to .bak at the next start. The profile still applies.
    #[test]
    fn switching_on_hotplug_leaves_a_part_left_in_lituus_conf() {
        let (mut st, dir) = state_in("left-hotplug");
        act(&weak(), &mut st, "profile-save", "Desk", 0.0);
        let file = ConfigFile::new(&dir, true);
        let input = lituus_hypr::InputSettings::default().file(true);
        file.write(&input).unwrap();
        let conf = "# Written by Lituus (Displays). Change it in Lituus: edits made here are overwritten.\n\n\
                    monitor = DP-3, 2560x1440@144, 0x0, 1\nmonitor = DP-3, bitdepth, 10 # mine\n";
        std::fs::write(dir.join("lituus.conf"), conf).unwrap();
        let mut moved = fixture();
        moved[2].x += 100;
        reread(&mut st, &moved);
        auto_switch(&weak(), &mut st);
        assert_eq!(file.read_section(SECTION), None);
        assert_eq!(file.read_section("Input").as_deref(), Some(input.as_str()));
        assert_eq!(std::fs::read_to_string(dir.join("lituus.conf")).unwrap(), conf);
        assert!(lituus_hypr::parts::left_in_conf(&dir, SECTION));
        // With nothing left in lituus.conf, it's written as before.
        std::fs::remove_file(dir.join("lituus.conf")).unwrap();
        reread(&mut st, &moved);
        auto_switch(&weak(), &mut st);
        assert!(file.read_section(SECTION).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// With Hyprland's config not loading Lituus's file, the page doesn't say it's saved.
    #[test]
    fn applied_but_not_loaded_isnt_saved() {
        let (mut st, dir) = state_in("unloaded");
        std::fs::remove_file(dir.join("hyprland.lua")).unwrap();
        act(&weak(), &mut st, "save", "", 0.0);
        reread(&mut st, &fixture());
        let v = view(&st).0;
        assert!(v.not_loaded);
        assert_eq!(v.status, "Applied; lost when Hyprland restarts");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Two monitors of the same make, model and serial keep their own rules, in the file, live
    /// and in a profile: they go by their ports.
    #[test]
    fn two_monitors_of_the_same_make_and_serial_keep_their_own_rules() {
        let mut monitors = fixture();
        monitors.truncate(2);
        monitors[1].description = monitors[0].description.clone();
        monitors[1].serial = monitors[0].serial.clone();
        let mut st = State { store_read: true, hypr_dir: Some("/nonexistent".into()), ..State::default() };
        let read = read_in(&st, true, monitors);
        loaded(&mut st, Ok(read));
        let named = st.named_rules(&st.live);
        assert_ne!(named[0].output, named[1].output, "both rules name the same monitor");
        st.store.name_by_description = false;
        let named = st.named_rules(&st.live);
        assert_eq!(named.iter().map(|r| r.output.as_str()).collect::<Vec<_>>(), ["DP-3", "DP-5"]);
        // A profile saved from them gives each its own rule back.
        let profile = Profile { monitors: st.live.iter().map(StoredMonitor::from).collect(), ..Profile::default() };
        assert_eq!(profile_rules(&st, &profile), st.live);
    }

    /// A monitor Hyprland switched off by itself (DP-4 on the owner's desk, off after it dropped
    /// out at login) isn't saved off by a Keep of something else: written off, it stayed off at
    /// every start (2026-11-28). One switched off in Lituus is saved off, and stays so.
    #[test]
    fn only_a_monitor_switched_off_in_lituus_is_saved_off() {
        let (mut st, dir) = state_in("off-by-itself");
        let w = weak();
        let file = || std::fs::read_to_string(dir.join("lituus.lua")).unwrap();
        let rule = |serial: &str| {
            let text = file();
            text.lines().find(|l| l.contains(serial)).map(str::to_owned).unwrap_or_default()
        };
        let select = |st: &mut State, name: &str| {
            let i = st.monitors.iter().position(|m| m.name == name).unwrap();
            act(&w, st, "select", &i.to_string(), 0.0);
        };
        let mut off = fixture();
        off[2].disabled = true; // DP-4 (HNAL600234)
        reread(&mut st, &off);

        // VRR on DP-5, kept: DP-4 isn't in the file, so the rest of the config decides.
        select(&mut st, "DP-5");
        act(&w, &mut st, "vrr", "2", 0.0);
        act(&w, &mut st, "apply", "", 0.0);
        act(&w, &mut st, "keep", "", 0.0);
        reread(&mut st, &off);
        assert_eq!(rule("HNAL600234"), "", "{}", file());
        assert!(rule("HNAY500052").contains("vrr = 1"), "{}", file());
        assert_eq!(view(&st).0.status, "Everything is applied and saved");

        // DP-3 switched off in Lituus: saved off.
        select(&mut st, "DP-3");
        act(&w, &mut st, "enabled", "", 0.0);
        act(&w, &mut st, "apply", "", 0.0);
        act(&w, &mut st, "keep", "", 0.0);
        assert!(rule("HNAL600836").contains("disabled = true"), "{}", file());
        let mut both = off.clone();
        both[0].disabled = true;
        reread(&mut st, &both);

        // And it stays off at the next Keep, which still leaves DP-4 out.
        select(&mut st, "DP-5");
        act(&w, &mut st, "vrr", "0", 0.0);
        act(&w, &mut st, "apply", "", 0.0);
        act(&w, &mut st, "keep", "", 0.0);
        assert!(rule("HNAL600836").contains("disabled = true"), "{}", file());
        assert_eq!(rule("HNAL600234"), "", "{}", file());

        // DP-4 switched on in Lituus: saved on, as any change.
        reread(&mut st, &both);
        select(&mut st, "DP-4");
        act(&w, &mut st, "enabled", "", 0.0);
        act(&w, &mut st, "apply", "", 0.0);
        act(&w, &mut st, "keep", "", 0.0);
        assert!(rule("HNAL600234").contains("disabled = false"), "{}", file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Keep answered before Hyprland's monitors were read again saves what was applied, not the
    /// settings from before (09-2, 02-11).
    #[test]
    fn keep_before_the_reread_saves_what_was_applied() {
        let (mut st, dir) = state_in("keep-early");
        let w = weak();
        // DP-4 from 59.95 Hz to its fastest mode.
        act(&w, &mut st, "select", "3", 0.0);
        act(&w, &mut st, "rate", "0", 0.0);
        let applied = st.text(&st.edit);
        assert_ne!(applied, st.text(&st.live));
        act(&w, &mut st, "apply", "", 0.0);
        act(&w, &mut st, "keep", "", 0.0);
        assert_eq!(st.saved.as_deref(), Some(applied.as_str()), "what lituus.lua got");
        let mut after = fixture();
        after[2].refresh_rate = 239.757;
        reread(&mut st, &after);
        assert_eq!(view(&st).0.status, "Everything is applied and saved");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What Hyprland takes live of a change to the workspace bindings: everything from 0.56
    /// (a rule can be turned off), all but unbinding on 0.55, only what's new before (hyprlang).
    #[test]
    fn workspace_changes_hyprland_takes_live() {
        let ws = |n: &str, m: &str, default: bool| StoredWorkspace {
            workspace: n.into(),
            monitor: m.into(),
            default,
            persistent: false,
        };
        let from = vec![ws("1", "DP-3", true), ws("2", "DP-3", false), ws("3", "DP-5", false)];
        let to = vec![ws("1", "DP-3", false), ws("3", "DP-4", false), ws("4", "DP-5", false)];
        let (send, unbind, after) = workspace_changes(&from, &to, WsLive::Unbind);
        assert_eq!((send, unbind, after.clone()), (to.clone(), vec!["2".to_owned()], to.clone()));
        let (send, unbind, after) = workspace_changes(&from, &to, WsLive::Lua);
        assert_eq!(send, to);
        assert!(unbind.is_empty());
        assert_eq!(after, [to[0].clone(), from[1].clone(), to[1].clone(), to[2].clone()]);
        let (send, _, after) = workspace_changes(&from, &to, WsLive::Hyprlang);
        assert_eq!(send, [to[2].clone()]);
        assert_eq!(after, [from[0].clone(), from[1].clone(), from[2].clone(), to[2].clone()]);
    }

    /// Unbinding a workspace on Hyprland 0.55 can't be done live: no countdown to keep it. The
    /// file has it; Hyprland reads it again when its config loads Lituus's file, and otherwise
    /// the page says it waits.
    #[test]
    fn a_binding_hyprland_cant_drop_live_isnt_kept_for() {
        let (mut st, dir) = state_in("ws-055");
        st.version = Some(Version { version: "0.55.4".into(), ..Default::default() });
        let w = weak();
        act(&w, &mut st, "ws-monitor", "2", 1.0); // workspace 3 on DP-3
        act(&w, &mut st, "apply", "", 0.0);
        assert!(st.keep_pending(), "a new binding is live");
        act(&w, &mut st, "keep", "", 0.0);
        act(&w, &mut st, "ws-monitor", "2", 0.0);
        act(&w, &mut st, "apply", "", 0.0);
        assert!(!st.keep_pending());
        let file = std::fs::read_to_string(dir.join("lituus.lua")).unwrap();
        assert!(!file.contains("workspace = \"3\""), "{file}");
        assert_eq!(view(&st).0.status, "Everything is applied and saved");
        // Not loaded by the config: nothing reads it, and the page says so.
        std::fs::remove_file(dir.join("hyprland.lua")).unwrap();
        reread(&mut st, &fixture());
        act(&w, &mut st, "ws-monitor", "2", 1.0);
        act(&w, &mut st, "apply", "", 0.0);
        act(&w, &mut st, "keep", "", 0.0);
        act(&w, &mut st, "ws-monitor", "2", 0.0);
        act(&w, &mut st, "apply", "", 0.0);
        assert!(!st.keep_pending());
        assert_eq!(view(&st).0.status, "Saved; the workspaces change when Hyprland reads Lituus's file again");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Before 0.55 the reserved area is written as `addreserved`, and comes back from the file.
    #[test]
    fn hyprlang_keeps_the_reserved_area() {
        let (mut st, dir) = state_in("reserved-conf");
        std::fs::write(dir.join("hyprland.conf"), format!("source = {}\n", dir.join("lituus.conf").display())).unwrap();
        let read = read_in(&st, false, fixture());
        loaded(&mut st, Ok(read));
        let w = weak();
        act(&w, &mut st, "select", "3", 0.0);
        act(&w, &mut st, "reserved", "0:40", 0.0);
        act(&w, &mut st, "apply", "", 0.0);
        act(&w, &mut st, "keep", "", 0.0);
        let file = std::fs::read_to_string(dir.join("lituus.conf")).unwrap();
        assert!(file.contains(", addreserved, 40, 0, 0, 0\n"), "{file}");
        let mut again = State { hypr_dir: st.hypr_dir.clone(), store_path: st.store_path.clone(), ..State::default() };
        let read = read_in(&again, false, fixture());
        loaded(&mut again, Ok(read));
        assert_eq!(again.live[3].reserved, [40, 0, 0, 0]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The monitor being edited stays selected when an Apply moves it before the others.
    #[test]
    fn the_selected_monitor_stays_selected_when_the_order_changes() {
        let mut st = state();
        act(&weak(), &mut st, "select", "3", 0.0);
        assert_eq!(st.monitors[st.selected].name, "DP-4");
        let mut moved = fixture();
        moved[2].x = 0; // DP-4, left of the others
        reread(&mut st, &moved);
        assert_eq!(st.monitors[0].name, "DP-4");
        assert_eq!(st.monitors[st.selected].name, "DP-4");
    }

    /// Hyprland refuses a mirror of a monitor that mirrors one itself, or is off.
    #[test]
    fn mirrors_of_mirrors_keep_apply_off() {
        let mut st = state();
        st.edit[0].mirror = Some(st.edit[2].output.clone());
        st.edit[2].mirror = Some(st.edit[0].output.clone());
        let v = view(&st).0;
        assert_eq!(v.status, "DP-3 mirrors DP-5, which mirrors another monitor, so Apply is off");
        assert!(!v.can_apply);
        st.edit[2].mirror = None;
        st.edit[2].disabled = true;
        assert_eq!(view(&st).0.status, "DP-3 mirrors DP-5, which is off, so Apply is off");
    }

    /// Every monitor off leaves nothing to see Keep on: Apply stays off, as for an overlap (R8-6).
    #[test]
    fn turning_every_monitor_off_keeps_apply_off() {
        let mut st = state();
        let w = weak();
        for i in 0..st.edit.len() {
            act(&w, &mut st, "select", &i.to_string(), 0.0);
            act(&w, &mut st, "enabled", "", 0.0);
        }
        assert!(st.edit.iter().all(|r| r.disabled));
        let v = view(&st).0;
        assert!(!v.can_apply);
        assert_eq!(v.status, "Every monitor would be off, so Apply is off");
        // One back on: Apply again.
        act(&w, &mut st, "enabled", "", 0.0);
        assert!(view(&st).0.can_apply);
    }

    /// Saving the layout under a profile's name asks first, as its Update does.
    #[test]
    fn saving_under_a_profiles_name_asks_first() {
        let (mut st, dir) = state_in("profile-again");
        let w = weak();
        assert_eq!(act(&w, &mut st, "profile-save", "Desk", 0.0), None);
        let desk = st.store.profiles.clone();
        let mut moved = fixture();
        moved[2].x += 100;
        reread(&mut st, &moved);
        let asked = act(&w, &mut st, "profile-save", " Desk ", 0.0).unwrap();
        assert_eq!(asked.title, "Update Desk?");
        assert_eq!(asked.then, Confirmed::Displays("profile-update", "Desk".into()));
        assert_eq!(st.store.profiles, desk);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A good read clears what a failed one said.
    #[test]
    fn a_good_read_clears_a_failed_ones_error() {
        let mut st = state();
        loaded(&mut st, Err(lituus_hypr::Error::Refused("no answer".into())));
        assert_eq!(view(&st).0.status, "no answer");
        reread(&mut st, &fixture());
        assert_eq!(view(&st).0.status, "No changes");
    }

    #[test]
    fn no_hyprland() {
        let mut st = State { store_read: true, ..State::default() };
        loaded(&mut st, Err(lituus_hypr::Error::NotRunning));
        assert_eq!(view(&st).0.state, "not-running");
        assert_eq!(status(&st), "Not running");
    }
}
