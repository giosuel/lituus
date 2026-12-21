//! The Sound page: a thread talks to pipewire-pulse (lituus-sound) and hands the window each new
//! state; the page sends its changes back as commands. Volumes from a dragged slider come fast,
//! so the thread only keeps the last one for each slider.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use lituus_sound::{Session, Snapshot, Stream, Volume};
use lituus_xdg::{Dirs, desktop};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString};

use crate::{APP, HeroInfo, MainWindow, SoundApp, SoundCard, SoundRows, SoundView, model, rows, update};

/// What the page asks the sound server for.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    DefaultSink(String),
    DefaultSource(String),
    SinkVolume(u32, Volume),
    SourceVolume(u32, Volume),
    StreamVolume(u32, Volume),
    SinkMute(u32, bool),
    SourceMute(u32, bool),
    StreamMute(u32, bool),
    Move(u32, u32),
    RecordingVolume(u32, Volume),
    RecordingMute(u32, bool),
    /// A recording to another input or monitor.
    MoveRecording(u32, u32),
    SinkPort(u32, String),
    Profile(String, String),
}

impl Command {
    /// Commands that only the last of in a row matters: the same slider, dragged.
    fn replaces(&self, other: &Command) -> bool {
        use Command::*;
        matches!(
            (self, other),
            (SinkVolume(a, _), SinkVolume(b, _))
                | (SourceVolume(a, _), SourceVolume(b, _))
                | (StreamVolume(a, _), StreamVolume(b, _))
                | (RecordingVolume(a, _), RecordingVolume(b, _))
            if a == b
        )
    }
}

enum Message {
    Changed,
    Run(Command),
    /// The watcher of the connection with this number stopped: the server went away.
    Lost(u64),
}

#[derive(Default)]
pub struct State {
    pub snapshot: Option<Snapshot>,
    /// pipewire-pulse isn't there.
    pub not_running: bool,
    pub error: Option<String>,
    pub overamplify: bool,
    /// The apps' icons by `icon_key`, drawn on the sound thread: `None` when there's none to find.
    icons: HashMap<String, Option<Image>>,
    commands: Option<Sender<Message>>,
}

/// The apps playing that the quick popup shows; the rest are a link to the page.
pub const QUICK_APPS: usize = 3;

/// The pixels of an app's icon, as the sound thread hands them over.
type Drawn = Option<SharedPixelBuffer<Rgba8Pixel>>;

/// The size the apps' icons are drawn at: twice the page's 24 px, for scaled screens.
const ICON_SIDE: u32 = 48;

/// Finds and draws the apps' icons on the sound thread, each once: looking through the icon
/// themes and drawing an SVG would hold up the window.
struct Icons {
    dirs: Dirs,
    theme: String,
    done: HashSet<String>,
    /// The installed apps, to find a stream's app by: read when an app is first looked up, and
    /// again a minute later for apps installed meanwhile.
    apps: Vec<desktop::App>,
    read_at: Option<std::time::Instant>,
}

impl Icons {
    fn new() -> Icons {
        let dirs = Dirs::from_env();
        let theme = crate::apps::icon_theme(&dirs);
        Icons { dirs, theme, done: HashSet::new(), apps: Vec::new(), read_at: None }
    }

    /// The icons of the apps not seen before.
    fn new_ones<'a>(&mut self, streams: impl IntoIterator<Item = &'a Stream>) -> Vec<(String, Drawn)> {
        let mut out = Vec::new();
        for st in streams {
            let key = icon_key(st);
            if self.done.contains(&key) {
                continue;
            }
            if self.read_at.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                self.apps = desktop::all(&self.dirs);
                self.read_at = Some(std::time::Instant::now());
            }
            self.done.insert(key.clone());
            let steam = st.pid.and_then(steam_game);
            let names = icon_names(st, &self.apps, steam.as_deref());
            let file = names.iter().find_map(|n| desktop::icon_file(&self.dirs, &self.theme, n));
            out.push((key, file.and_then(|f| crate::apps::draw_icon(&f, ICON_SIDE))));
        }
        out
    }
}

/// The names an app's icon may go by, best first:
/// - the one the stream gives;
/// - its app's, from the desktop file found by its app id (a Flatpak's too), its program (by
///   Exec, the file's name or StartupWMClass) or its name ("Spotify" is spotify.desktop's
///   spotify-client);
/// - a Steam game's (steam_icon_381210), by the game id its process was started with;
/// - its app id, program and name in lower case, as icon names themselves.
///
/// Only icons from the stream and from desktop files may be a file's path; the others are names
/// in the icon themes, never a way out of them.
fn icon_names(st: &Stream, apps: &[desktop::App], steam: Option<&str>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let add_path = |names: &mut Vec<String>, icon: &str| {
        let icon = icon.trim();
        if !icon.is_empty()
            && (!icon.contains('/') || icon.starts_with('/'))
            && !icon.contains("..")
            && !names.iter().any(|n| n == icon)
        {
            names.push(icon.to_owned());
        }
    };
    add_path(&mut names, &st.icon);
    for app in desktop_apps(st, apps) {
        add_path(&mut names, &app.icon);
    }
    let steam = steam.map(|id| format!("steam_icon_{id}"));
    for n in [
        steam.unwrap_or_default(),
        st.app_id.trim().to_owned(),
        st.binary.trim().to_owned(),
        st.app.trim().to_lowercase(),
    ] {
        if !n.is_empty() && !n.contains('/') && n != "." && n != ".." && !names.contains(&n) {
            names.push(n);
        }
    }
    names
}

/// The installed apps a stream may be, best match first: by app id, then by program, then by
/// name. Apps without an icon don't count.
fn desktop_apps<'a>(st: &Stream, apps: &'a [desktop::App]) -> Vec<&'a desktop::App> {
    let lower = |s: &str| s.trim().to_lowercase();
    let (app_id, binary, name) = (lower(&st.app_id), lower(&st.binary), lower(&st.app));
    let stem = |a: &desktop::App| lower(a.id.strip_suffix(".desktop").unwrap_or(&a.id));
    let with_icon = || apps.iter().filter(|a| !a.icon.trim().is_empty());
    let mut found: Vec<&desktop::App> = Vec::new();
    let add = |found: &mut Vec<&'a desktop::App>, a: &'a desktop::App| {
        if !found.iter().any(|f| std::ptr::eq(*f, a)) {
            found.push(a);
        }
    };
    if !app_id.is_empty() {
        for a in with_icon().filter(|a| stem(a) == app_id || lower(&a.flatpak) == app_id) {
            add(&mut found, a);
        }
    }
    if !binary.is_empty() {
        for a in with_icon().filter(|a| program(&a.exec) == binary || stem(a) == binary || lower(&a.wm_class) == binary)
        {
            add(&mut found, a);
        }
    }
    if !name.is_empty() {
        for a in with_icon().filter(|a| lower(&a.name) == name) {
            add(&mut found, a);
        }
    }
    found
}

/// The program an Exec line runs, in lower case and without its folder: "spotify" for
/// `env LD_PRELOAD=x /usr/bin/spotify --uri=%U`.
fn program(exec: &str) -> String {
    lituus_xdg::exec::words(exec)
        .into_iter()
        .map(|w| w.text)
        .find(|w| w != "env" && !(w.contains('=') && !w.starts_with('/')))
        .map(|w| w.rsplit('/').next().unwrap_or(&w).to_lowercase())
        .unwrap_or_default()
}

/// The Steam game a process belongs to: Steam starts games with SteamAppId (or SteamGameId) in
/// their environment, and Steam's shortcuts use its icon, steam_icon_<id>. Only that variable
/// is read from the environment, and only digits are kept.
fn steam_game(pid: u32) -> Option<String> {
    let env = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    env.split(|&b| b == 0).find_map(|var| {
        let value = var.strip_prefix(b"SteamAppId=").or_else(|| var.strip_prefix(b"SteamGameId="))?;
        let id = std::str::from_utf8(value).ok()?;
        (!id.is_empty() && id != "0" && id.bytes().all(|b| b.is_ascii_digit())).then(|| id.to_owned())
    })
}

/// What an app's icon is found by: the same for every stream of the app.
fn icon_key(st: &Stream) -> String {
    [st.icon.as_str(), &st.app_id, &st.binary, &st.app].join("\n")
}

/// Starts the sound thread; it reconnects when the server restarts.
pub fn spawn(weak: slint::Weak<MainWindow>) {
    let (tx, rx) = channel();
    APP.with(|app| app.borrow_mut().sound.commands = Some(tx.clone()));
    std::thread::spawn(move || run(weak, tx, rx));
}

fn post(weak: &slint::Weak<MainWindow>, change: impl FnOnce(&mut State) + Send + 'static) {
    let weak2 = weak.clone();
    let _ = weak.upgrade_in_event_loop(move |_| update(&weak2, |app| change(&mut app.sound)));
}

fn run(weak: slint::Weak<MainWindow>, tx: Sender<Message>, rx: Receiver<Message>) {
    // Each connection's number: a watcher that ends tells which one it watched.
    let mut connection = 0;
    let mut icons = Icons::new();
    // Told already that there's no sound server: every 3 s, each post rendered every page again
    // (C1-10). A connection, or another error, tells it again next time.
    let mut said_not_running = false;
    loop {
        connection += 1;
        let (mut session, watcher) = match (Session::connect(), Session::connect()) {
            (Ok(s), Ok(w)) => {
                said_not_running = false;
                (s, w)
            }
            (Err(lituus_sound::Error::NotRunning), _) | (_, Err(lituus_sound::Error::NotRunning)) => {
                if !std::mem::replace(&mut said_not_running, true) {
                    post(&weak, |s| {
                        s.not_running = true;
                        s.snapshot = None;
                    });
                }
                // Drop what was asked meanwhile; check again in a while.
                std::thread::sleep(Duration::from_secs(3));
                while rx.try_recv().is_ok() {}
                continue;
            }
            (Err(e), _) | (_, Err(e)) => {
                said_not_running = false;
                let error = e.to_string();
                post(&weak, move |s| s.error = Some(error));
                std::thread::sleep(Duration::from_secs(3));
                continue;
            }
        };
        if connected(&weak, &mut session, watcher, &tx, &rx, connection, &mut icons).is_err() {
            post(&weak, |s| s.snapshot = None);
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

/// One connection's life: a watcher on a thread of its own, and the commands until the
/// connection breaks or the watcher finds the server gone.
fn connected(
    weak: &slint::Weak<MainWindow>,
    session: &mut Session,
    watcher: Session,
    tx: &Sender<Message>,
    rx: &Receiver<Message>,
    connection: u64,
    icons: &mut Icons,
) -> Result<(), lituus_sound::Error> {
    let closer = watcher.closer().ok();
    watch(watcher, tx.clone(), connection);
    let result = serve(weak, session, rx, connection, icons);
    // With the server still there (a reply that didn't come in time, say), the watcher would go
    // on: one more thread and connection on every pass, each change told once more.
    if let Some(closer) = closer {
        closer.close();
    }
    result
}

/// Watches for changes on a thread of its own, and tells when the server is gone.
fn watch(watcher: Session, tx: Sender<Message>, connection: u64) {
    std::thread::spawn(move || {
        let changes = tx.clone();
        let _ = watcher.watch(move || changes.send(Message::Changed).is_ok());
        let _ = tx.send(Message::Lost(connection));
    });
}

/// Answers commands and changes until the connection breaks, or connection number
/// `connection`'s watcher finds the server gone.
fn serve(
    weak: &slint::Weak<MainWindow>,
    session: &mut Session,
    rx: &Receiver<Message>,
    connection: u64,
    icons: &mut Icons,
) -> Result<(), lituus_sound::Error> {
    let mut first = true;
    loop {
        let mut commands: Vec<Command> = Vec::new();
        if !first {
            let Ok(message) = rx.recv() else { return Ok(()) };
            let mut queue = vec![message];
            // Whatever else came meanwhile, after a moment for a burst of events to settle.
            std::thread::sleep(Duration::from_millis(15));
            queue.extend(rx.try_iter());
            for m in queue {
                match m {
                    Message::Run(c) => {
                        commands.retain(|old| !c.replaces(old));
                        commands.push(c);
                    }
                    // The changes asked for meanwhile name the old server's outputs and apps by
                    // its numbers, so they're dropped rather than sent to the new one.
                    Message::Lost(n) if n == connection => {
                        return Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset).into());
                    }
                    Message::Changed | Message::Lost(_) => {}
                }
            }
        }
        first = false;
        if !commands.is_empty() {
            post(weak, |s| s.error = None);
        }
        for command in commands {
            if let Err(e) = execute(session, &command) {
                if matches!(e, lituus_sound::Error::Io(_)) {
                    return Err(e);
                }
                let error = format!("Couldn't change that: {e}");
                post(weak, move |s| s.error = Some(error));
            }
        }
        let snapshot = session.snapshot()?;
        let drawn = icons.new_ones(snapshot.streams.iter().chain(&snapshot.recordings));
        post(weak, move |s| {
            for (key, pixels) in drawn {
                s.icons.insert(key, pixels.map(Image::from_rgba8));
            }
            s.not_running = false;
            s.snapshot = Some(snapshot);
        });
    }
}

fn execute(session: &mut Session, command: &Command) -> Result<(), lituus_sound::Error> {
    match command {
        Command::DefaultSink(name) => session.set_default_sink(name),
        Command::DefaultSource(name) => session.set_default_source(name),
        Command::SinkVolume(i, v) => session.set_sink_volume(*i, v),
        Command::SourceVolume(i, v) => session.set_source_volume(*i, v),
        Command::StreamVolume(i, v) => session.set_stream_volume(*i, v),
        Command::SinkMute(i, m) => session.set_sink_mute(*i, *m),
        Command::SourceMute(i, m) => session.set_source_mute(*i, *m),
        Command::StreamMute(i, m) => session.set_stream_mute(*i, *m),
        Command::Move(stream, sink) => session.move_stream(*stream, *sink),
        Command::RecordingVolume(i, v) => session.set_recording_volume(*i, v),
        Command::RecordingMute(i, m) => session.set_recording_mute(*i, *m),
        Command::MoveRecording(stream, source) => session.move_recording(*stream, *source),
        Command::SinkPort(i, port) => session.set_sink_port(*i, port),
        Command::Profile(card, profile) => session.set_card_profile(card, profile),
    }
}

fn send(state: &State, command: Command) {
    if let Some(tx) = &state.commands {
        let _ = tx.send(Message::Run(command));
    }
}

/// Switches a sound card's profile (the Bluetooth page's audio choice). It shows at once; the
/// snapshot that follows the switch says how it went.
pub fn switch_profile(state: &mut State, card: &str, profile: &str) {
    if let Some(c) = state.snapshot.as_mut().and_then(|s| s.cards.iter_mut().find(|c| c.name == card)) {
        c.active = Some(profile.to_owned());
    }
    send(state, Command::Profile(card.to_owned(), profile.to_owned()));
}

/// The command a page needs to start PipeWire's PulseAudio service.
pub const NOT_RUNNING_COMMAND: &str = "systemctl --user enable --now pipewire-pulse";

/// What a click or a drag on the page does: (verb, id, value). The device lists send the
/// device's place in the list as the value; a recording's list is the inputs, then the monitors.
pub fn act(state: &mut State, verb: &str, id: &str, value: f32) -> Option<(&'static str, &'static str, bool)> {
    if verb == "dismiss" {
        state.error = None;
        return None;
    }
    let snap = state.snapshot.as_ref()?;
    let percent = (value.max(0.0) * 100.0).round() as u32;
    let command = match verb {
        "default-sink" => Command::DefaultSink(snap.sinks.get(value as usize)?.name.clone()),
        "default-source" => Command::DefaultSource(snap.sources.get(value as usize)?.name.clone()),
        "out-volume" => {
            let d = snap.default_sink()?;
            Command::SinkVolume(d.index, d.volume.with_percent(percent))
        }
        "out-mute" => {
            let d = snap.default_sink()?;
            Command::SinkMute(d.index, !d.muted)
        }
        "balance" => {
            let d = snap.default_sink()?;
            Command::SinkVolume(d.index, d.volume.with_balance(value))
        }
        "out-port" => {
            let d = snap.default_sink()?;
            let port = d.ports.get(id.parse::<usize>().ok()?)?;
            Command::SinkPort(d.index, port.name.clone())
        }
        "in-volume" => {
            let d = snap.default_source()?;
            Command::SourceVolume(d.index, d.volume.with_percent(percent))
        }
        "in-mute" => {
            let d = snap.default_source()?;
            Command::SourceMute(d.index, !d.muted)
        }
        "app-volume" | "app-mute" | "app-output" => {
            let s = snap.streams.iter().find(|s| s.index.to_string() == id)?;
            match verb {
                "app-volume" => Command::StreamVolume(s.index, s.volume.with_percent(percent)),
                "app-mute" => Command::StreamMute(s.index, !s.muted),
                _ => Command::Move(s.index, snap.sinks.get(value as usize)?.index),
            }
        }
        "rec-volume" | "rec-mute" | "rec-input" => {
            let s = snap.recordings.iter().find(|s| s.index.to_string() == id)?;
            match verb {
                "rec-volume" => Command::RecordingVolume(s.index, s.volume.with_percent(percent)),
                "rec-mute" => Command::RecordingMute(s.index, !s.muted),
                _ => Command::MoveRecording(s.index, recording_from(snap).nth(value as usize)?.index),
            }
        }
        "profile" => {
            let c = snap.cards.iter().find(|c| c.name == id)?;
            Command::Profile(c.name.clone(), c.profiles.get(value as usize)?.name.clone())
        }
        "overamplify" => {
            state.overamplify = !state.overamplify;
            return Some(("sound", "overamplify", state.overamplify));
        }
        _ => return None,
    };
    send(state, command);
    None
}

fn icon(kind: &str) -> &'static str {
    match kind {
        "headphones" | "headset" => "headphones",
        "tv" => "tv",
        "webcam" | "microphone" => "mic",
        _ => "volume",
    }
}

/// What it is, for a device that says nothing about its bus or ports.
fn kind_name(kind: &str) -> &'static str {
    match kind {
        "headphones" => "Headphones",
        "headset" => "Headset",
        "tv" => "TV or monitor",
        "webcam" => "Webcam",
        "microphone" => "Microphone",
        _ => "Speakers",
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    match n {
        0 => format!("no {one}"),
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

fn s(text: impl AsRef<str>) -> SharedString {
    SharedString::from(text.as_ref())
}

/// The quick popup's volume and Sound page: the output in use's volume (1.0 is 100 %), whether
/// it's muted, the highest the sliders go (as on the page), the line under it, the outputs, and
/// the apps playing: `QUICK_APPS` at most, and how many more there are. Its Microphone too: the
/// input in use's level and mute, and the inputs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Quick {
    pub volume: f32,
    pub muted: bool,
    pub max: f32,
    /// "Speakers · 2 apps playing".
    pub line: String,
    pub outputs: Vec<QuickDevice>,
    pub apps: Vec<SoundApp>,
    pub more: usize,
    /// The input in use's level and mute; `None` without one.
    pub mic: Option<(f32, bool)>,
    pub inputs: Vec<QuickDevice>,
}

/// An output or an input to pick in the popup. `id`: its place in the outputs (or inputs), as
/// "default-sink" and "default-source" take it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QuickDevice {
    pub id: String,
    pub name: String,
    pub meta: String,
    pub icon: &'static str,
    pub selected: bool,
}

/// The quick popup's sound; `None` without an output.
pub fn quick(state: &State) -> Option<Quick> {
    let snap = state.snapshot.as_ref()?;
    let d = snap.default_sink()?;
    let order = quick_order(&snap.streams);
    let playing = snap.streams.iter().filter(|st| !st.corked).count();
    let line = match playing {
        0 => format!("{} · nothing playing", d.description),
        1 => format!("{} · 1 app playing", d.description),
        n => format!("{} · {n} apps playing", d.description),
    };
    let devices = |list: &[lituus_sound::Device], used: Option<&lituus_sound::Device>, input: bool| {
        list.iter()
            .enumerate()
            .map(|(i, x)| QuickDevice {
                id: i.to_string(),
                name: x.description.clone(),
                meta: details(x, input),
                icon: if input && icon(x.kind()) == "volume" { "mic" } else { icon(x.kind()) },
                selected: used.is_some_and(|u| u.name == x.name),
            })
            .collect()
    };
    Some(Quick {
        volume: d.volume.percent() as f32 / 100.0,
        muted: d.muted,
        max: if state.overamplify { 1.5 } else { 1.0 },
        line,
        outputs: devices(&snap.sinks, Some(d), false),
        apps: order.iter().take(QUICK_APPS).map(|st| app_row(state, snap, st)).collect(),
        more: order.len().saturating_sub(QUICK_APPS),
        mic: snap.default_source().map(|m| (m.volume.percent() as f32 / 100.0, m.muted)),
        inputs: devices(&snap.sources, snap.default_source(), true),
    })
}

/// The port in use, by its name ("Headphones").
fn port_name(d: &lituus_sound::Device) -> Option<String> {
    d.active_port.as_deref().and_then(|p| d.ports.iter().find(|x| x.name == p)).map(|p| p.description.clone())
}

/// The line under a device in its list: "Bluetooth · Headphones", "USB", "Headphones". `input`:
/// it's an input, so one that says nothing of itself is a microphone rather than speakers.
fn details(d: &lituus_sound::Device, input: bool) -> String {
    match (port_name(d), bus(&d.bus)) {
        (Some(p), "") => p,
        (Some(p), b) => format!("{b} · {p}"),
        (None, "") if input && d.kind() == "speaker" => kind_name("microphone").to_owned(),
        (None, "") => kind_name(d.kind()).to_owned(),
        (None, b) => b.to_owned(),
    }
}

/// The apps in the popup's order: those playing before those paused, the newest first in each
/// (the server numbers streams as they start).
fn quick_order(streams: &[Stream]) -> Vec<&Stream> {
    let mut order: Vec<&Stream> = streams.iter().collect();
    order.sort_by_key(|st| (st.corked, std::cmp::Reverse(st.index)));
    order
}

/// An app's row, on the page and in the popup; `output` is its output's place in the outputs.
fn app_row(state: &State, snap: &Snapshot, st: &Stream) -> SoundApp {
    stream_row(state, st, snap.sinks.iter().position(|d| d.index == st.device))
}

/// A recording's row; `output` is its input's place in what it can record from.
fn recording_row(state: &State, snap: &Snapshot, st: &Stream) -> SoundApp {
    stream_row(state, st, recording_from(snap).position(|d| d.index == st.device))
}

fn stream_row(state: &State, st: &Stream, device: Option<usize>) -> SoundApp {
    let icon = state.icons.get(&icon_key(st)).cloned().flatten();
    SoundApp {
        id: s(st.index.to_string()),
        name: s(&st.app),
        sub: s(if st.corked { format!("Paused · {}", st.title) } else { st.title.clone() }),
        volume: st.volume.percent() as f32 / 100.0,
        muted: st.muted,
        output: device.map_or(-1, |i| i as i32),
        has_icon: icon.is_some(),
        icon: icon.unwrap_or_default(),
    }
}

/// What an app can record from, in its list's order: the inputs, then the outputs' monitors.
fn recording_from(snap: &Snapshot) -> impl Iterator<Item = &lituus_sound::Device> {
    snap.sources.iter().chain(&snap.monitors)
}

/// "2 playing · 1 paused", "1 recording": how many streams there are, and how many paused.
fn streams_line(streams: &[Stream], doing: &str) -> String {
    let paused = streams.iter().filter(|s| s.corked).count();
    match (streams.len() - paused, paused) {
        (0, 0) => String::new(),
        (n, 0) => format!("{n} {doing}"),
        (0, p) => format!("{p} paused"),
        (n, p) => format!("{n} {doing} · {p} paused"),
    }
}

/// The sidebar's status: the volume of the output in use.
pub fn status(state: &State) -> String {
    match state.snapshot.as_ref().and_then(|s| s.default_sink()) {
        Some(d) if d.muted => "Muted".to_owned(),
        Some(d) => format!("{}%", d.volume.percent()),
        None if state.not_running => "Not running".to_owned(),
        None => String::new(),
    }
}

/// The page, and its lists apart (`rows`).
pub fn view(state: &State) -> (SoundView, Rows) {
    let mut r = Rows::default();
    let max = if state.overamplify { 1.5 } else { 1.0 };
    let mut v = SoundView { max, overamplify: state.overamplify, ..SoundView::default() };
    let Some(snap) = state.snapshot.as_ref() else {
        if state.not_running {
            v.state = s("not-running");
            v.sub = s("Not running");
            v.empty_title = s("PipeWire isn't running");
            v.empty_text = s("Lituus uses PipeWire's PulseAudio service. Start it with:");
            v.empty_command = s(NOT_RUNNING_COMMAND);
        } else if let Some(error) = &state.error {
            v.state = s("loading");
            v.empty_title = s("Couldn't reach PipeWire");
            v.empty_text = s(format!("{error}. Lituus tries again every few seconds."));
        } else {
            v.state = s("loading");
            v.empty_title = s("Reading PipeWire…");
        }
        return (v, r);
    };
    v.state = s("list");
    v.error = s(state.error.clone().unwrap_or_default());
    // How many of each, as the other pages' lines say it.
    let playing = snap.streams.iter().filter(|s| !s.corked).count();
    let recording = snap.recordings.iter().filter(|s| !s.corked).count();
    let mut sub = format!(
        "{} · {}",
        plural(snap.sinks.len(), "output", "outputs"),
        plural(snap.sources.len(), "input", "inputs")
    );
    match playing {
        0 => {}
        1 => sub.push_str(" · 1 app playing"),
        n => sub.push_str(&format!(" · {n} apps playing")),
    }
    match (playing, recording) {
        (_, 0) => {}
        (0, 1) => sub.push_str(" · 1 app recording"),
        (0, n) => sub.push_str(&format!(" · {n} apps recording")),
        (_, n) => sub.push_str(&format!(" · {n} recording")),
    }
    v.sub = s(sub);
    if let Some(d) = snap.default_sink() {
        v.hero = HeroInfo {
            icon: s(icon(d.kind())),
            name: s(&d.description),
            meta: s(port_name(d).unwrap_or_else(|| bus(&d.bus).to_owned())),
            tone: s("muted"),
            detail: s(""),
        };
        v.out_volume = d.volume.percent() as f32 / 100.0;
        v.out_muted = d.muted;
        v.out_ports = model(d.ports.iter().map(|p| s(&p.description)).collect());
        v.out_port =
            d.active_port.as_deref().and_then(|a| d.ports.iter().position(|p| p.name == a)).unwrap_or(0) as i32;
        v.has_balance = d.volume.has_balance();
        v.out_balance = d.volume.balance();
    } else {
        v.hero = HeroInfo {
            icon: s("volume-off"),
            name: s("No output"),
            meta: s("Nothing to play sound through"),
            ..HeroInfo::default()
        };
    }
    let output = |d: &lituus_sound::Device| s(details(d, false));
    let input = |d: &lituus_sound::Device| s(details(d, true));
    let place = |devices: &[lituus_sound::Device], used: Option<&lituus_sound::Device>| {
        used.and_then(|u| devices.iter().position(|d| d.name == u.name)).map_or(-1, |i| i as i32)
    };
    v.outputs_names = model(snap.sinks.iter().map(|d| s(&d.description)).collect());
    v.outputs_details = model(snap.sinks.iter().map(output).collect());
    v.output = place(&snap.sinks, snap.default_sink());
    v.inputs_names = model(snap.sources.iter().map(|d| s(&d.description)).collect());
    v.inputs_details = model(snap.sources.iter().map(input).collect());
    v.input = place(&snap.sources, snap.default_source());
    if let Some(d) = snap.default_source() {
        v.in_volume = d.volume.percent() as f32 / 100.0;
        v.in_muted = d.muted;
    }
    r.apps = snap.streams.iter().map(|st| app_row(state, snap, st)).collect();
    v.apps_line = s(streams_line(&snap.streams, "playing"));
    r.recordings = snap.recordings.iter().map(|st| recording_row(state, snap, st)).collect();
    v.recordings_line = s(streams_line(&snap.recordings, "recording"));
    v.record_from = model(recording_from(snap).map(|d| s(&d.description)).collect());
    v.record_from_details =
        model(snap.sources.iter().map(input).chain(snap.monitors.iter().map(|_| s("What it plays"))).collect());
    v.cards =
        model(
            snap.cards
                .iter()
                .map(|c| SoundCard {
                    id: s(&c.name),
                    name: s(&c.description),
                    profiles: model(
                        c.profiles
                            .iter()
                            .map(|p| {
                                if p.available {
                                    s(&p.description)
                                } else {
                                    s(format!("{} (unplugged)", p.description))
                                }
                            })
                            .collect(),
                    ),
                    selected: c.active.as_deref().and_then(|a| c.profiles.iter().position(|p| p.name == a)).unwrap_or(0)
                        as i32,
                })
                .collect(),
        );
    (v, r)
}

fn bus(bus: &str) -> &'static str {
    match bus {
        "bluetooth" => "Bluetooth",
        "usb" => "USB",
        "pci" => "Built in",
        _ => "",
    }
}

thread_local! {
    /// The apps playing and recording, and the quick popup's apps (`rows`): the row being dragged
    /// keeps its instance, and its volume slider goes on past the first step.
    static APPS: rows::List<SoundApp> = rows::List::default();
    static RECORDINGS: rows::List<SoundApp> = rows::List::default();
    static QUICK_ROWS: rows::List<SoundApp> = rows::List::default();
}

/// The page's lists (`rows`), apart from its view.
#[derive(Debug, Default)]
pub struct Rows {
    pub apps: Vec<SoundApp>,
    pub recordings: Vec<SoundApp>,
}

/// Binds the page's lists, once.
pub fn bind_rows(window: &MainWindow) {
    let g = slint::ComponentHandle::global::<SoundRows>(window);
    APPS.with(|l| g.set_apps(rows::model(l)));
    RECORDINGS.with(|l| g.set_recordings(rows::model(l)));
}

/// The quick popup's apps, for it to bind once.
pub fn quick_model() -> ModelRc<SoundApp> {
    QUICK_ROWS.with(rows::model)
}

/// The quick popup's apps, by stream: an app that starts playing goes first, and the row being
/// dragged stays the same app's (R6-3).
pub fn show_quick(apps: &[SoundApp]) {
    QUICK_ROWS.with(|l| rows::show_by(l, apps.to_vec(), |a| a.id.clone()));
}

pub fn render(window: &MainWindow, state: &State) {
    let (view, r) = view(state);
    // The Cards view goes when the last card with profiles does.
    if view.cards.row_count() == 0 && window.get_sound_tab() > 0 {
        window.set_sound_tab(0);
    }
    window.set_sound(view);
    APPS.with(|l| rows::show_by(l, r.apps, |a| a.id.clone()));
    RECORDINGS.with(|l| rows::show_by(l, r.recordings, |a| a.id.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use lituus_sound::{Device, NORM, Port, Stream};

    fn stereo(percent: u32) -> Volume {
        Volume { channels: vec![NORM * percent / 100; 2], sides: vec![-1, 1] }
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            server: "PulseAudio (on PipeWire 1.6.2) 15.0.0".into(),
            default_sink: Some("speakers".into()),
            default_source: Some("yeti".into()),
            sinks: vec![
                Device {
                    index: 40,
                    name: "speakers".into(),
                    description: "Speakers".into(),
                    bus: "pci".into(),
                    volume: stereo(45),
                    ports: vec![
                        Port { name: "analog-output-speaker".into(), description: "Speakers".into(), available: None },
                        Port {
                            name: "analog-output-headphones".into(),
                            description: "Headphones".into(),
                            available: Some(false),
                        },
                    ],
                    active_port: Some("analog-output-speaker".into()),
                    ..Device::default()
                },
                Device {
                    index: 41,
                    name: "bluez_output.AC_80".into(),
                    description: "Sony WH-1000XM5".into(),
                    bus: "bluetooth".into(),
                    form_factor: "headphone".into(),
                    volume: stereo(60),
                    ..Device::default()
                },
            ],
            sources: vec![Device {
                index: 50,
                name: "yeti".into(),
                description: "Blue Yeti".into(),
                bus: "usb".into(),
                volume: stereo(70),
                ..Device::default()
            }],
            streams: vec![Stream {
                index: 7,
                app: "Firefox".into(),
                title: "YouTube".into(),
                device: 41,
                volume: stereo(80),
                ..Stream::default()
            }],
            monitors: vec![Device {
                index: 60,
                name: "speakers.monitor".into(),
                description: "Monitor of Speakers".into(),
                volume: stereo(100),
                ..Device::default()
            }],
            recordings: Vec::new(),
            cards: Vec::new(),
        }
    }

    /// Discord on a call records from the Yeti; OBS records what the speakers play.
    fn recording() -> Snapshot {
        let mut snap = snapshot();
        snap.recordings = vec![
            Stream {
                index: 90,
                app: "Discord".into(),
                title: "Voice".into(),
                device: 50,
                volume: stereo(100),
                ..Stream::default()
            },
            Stream {
                index: 91,
                app: "OBS Studio".into(),
                title: "Desktop audio".into(),
                device: 60,
                volume: stereo(85),
                ..Stream::default()
            },
        ];
        snap
    }

    #[test]
    fn the_quick_popup_has_the_outputs_volume() {
        let mut state = State { snapshot: Some(snapshot()), ..State::default() };
        let q = quick(&state).unwrap();
        assert!((q.volume - 0.45).abs() < 0.001 && !q.muted && q.max == 1.0);
        state.overamplify = true;
        assert_eq!(quick(&state).map(|q| q.max), Some(1.5));
        assert_eq!(quick(&State::default()), None);
    }

    /// The popup's Sound page lists the outputs, the one in use picked, and says what's playing;
    /// its Microphone page, the inputs and the level.
    #[test]
    fn the_quick_popup_lists_the_outputs_and_inputs() {
        let state = State { snapshot: Some(snapshot()), ..State::default() };
        let snap = state.snapshot.as_ref().unwrap();
        let q = quick(&state).unwrap();
        let used = snap.default_sink().unwrap();
        assert_eq!(q.outputs.len(), snap.sinks.len());
        let picked: Vec<&str> = q.outputs.iter().filter(|o| o.selected).map(|o| o.name.as_str()).collect();
        assert_eq!(picked, [used.description.as_str()]);
        assert_eq!(q.outputs[1].id, "1");
        let playing = snap.streams.iter().filter(|s| !s.corked).count();
        assert!(q.line.starts_with(&format!("{} · ", used.description)), "{}", q.line);
        let what = match playing {
            0 => "nothing playing".to_owned(),
            1 => "1 app playing".to_owned(),
            n => format!("{n} apps playing"),
        };
        assert!(q.line.ends_with(&what), "{}", q.line);
        assert_eq!(q.inputs.len(), snap.sources.len());
        assert_eq!(q.mic.is_some(), snap.default_source().is_some());
        // An input's icon is a microphone unless it's a headset or the like.
        assert!(q.inputs.iter().all(|i| i.icon != "volume"));
    }

    /// The popup shows three apps at most: those playing, newest first, then those paused; the
    /// rest are counted for its link to the page.
    #[test]
    fn the_quick_popup_shows_three_apps_playing_first() {
        let mut snap = snapshot();
        let app = |index: u32, app: &str, corked: bool| Stream {
            index,
            app: app.into(),
            device: 41,
            volume: stereo(50),
            corked,
            ..Stream::default()
        };
        snap.streams =
            vec![app(3, "mpv", true), app(5, "Firefox", false), app(9, "Spotify", true), app(8, "Discord", false)];
        let q = quick(&State { snapshot: Some(snap), ..State::default() }).unwrap();
        let names: Vec<&str> = q.apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Discord", "Firefox", "Spotify"]);
        assert_eq!(q.apps[2].sub, "Paused · ");
        assert_eq!(q.more, 1);
    }

    /// An app's icon is looked for under the name it gives, then its app id, program and name;
    /// none of them may lead out of the icon themes.
    #[test]
    fn an_apps_icon_goes_by_its_names() {
        let st = Stream {
            app: "Spotify".into(),
            icon: "../../etc/passwd".into(),
            binary: "spotify".into(),
            app_id: "com.spotify.Client".into(),
            ..Stream::default()
        };
        assert_eq!(icon_names(&st, &[], None), ["com.spotify.Client", "spotify"]);
        let st =
            Stream { app: "Firefox".into(), icon: "firefox".into(), binary: "firefox".into(), ..Stream::default() };
        assert_eq!(icon_names(&st, &[], None), ["firefox"]);
        let st =
            Stream { app: "x".into(), icon: "/opt/x/icon.png".into(), binary: "bin/x".into(), ..Stream::default() };
        assert_eq!(icon_names(&st, &[], None), ["/opt/x/icon.png", "x"]);
    }

    /// The stream's app is found among the installed apps by its app id, its program or its name,
    /// and its icon comes first; a Steam game's goes by its game id.
    #[test]
    fn an_apps_icon_comes_from_its_desktop_file() {
        let app = |id: &str, name: &str, icon: &str, exec: &str| lituus_xdg::desktop::App {
            id: id.into(),
            name: name.into(),
            icon: icon.into(),
            exec: exec.into(),
            ..Default::default()
        };
        let apps = [
            app(
                "spotify.desktop",
                "Spotify",
                "spotify-client",
                "env LD_PRELOAD=/usr/lib/x.so /usr/bin/spotify --uri=%U",
            ),
            app("zen.desktop", "Zen Browser", "zen-browser", "/opt/zen-browser-bin/zen-bin %u"),
            app("Dead by Daylight.desktop", "Dead by Daylight", "steam_icon_381210", "steam steam://rungameid/381210"),
            lituus_xdg::desktop::App {
                flatpak: "org.gnome.Nautilus".into(),
                ..app("files.desktop", "Files", "org.gnome.Nautilus", "nautilus")
            },
            app("noicon.desktop", "Spotify", "", "spotify"),
        ];
        let by = |app: &str, binary: &str, app_id: &str| {
            let st = Stream { app: app.into(), binary: binary.into(), app_id: app_id.into(), ..Stream::default() };
            icon_names(&st, &apps, None)
        };
        // By the program its Exec runs (past env and its variables).
        assert_eq!(by("Spotify", "spotify", "")[0], "spotify-client");
        assert_eq!(by("Zen", "zen-bin", "")[0], "zen-browser");
        // By its Flatpak id.
        assert_eq!(by("Files", "", "org.gnome.Nautilus")[0], "org.gnome.Nautilus");
        // By its name, when its program is Wine's.
        assert_eq!(by("Dead by Daylight", "wine64-preloader", "")[0], "steam_icon_381210");
        // A Steam game without a shortcut: its game id.
        let st = Stream { app: "Hades".into(), binary: "wine64-preloader".into(), ..Stream::default() };
        assert_eq!(icon_names(&st, &apps, Some("1145360"))[0], "steam_icon_1145360");
        // Nothing found: the names alone, as before.
        assert_eq!(by("mpv", "mpv", ""), ["mpv"]);
        assert_eq!(program("\"/opt/My App/run\" --x"), "run");
    }

    /// A process's Steam game id is read from its environment, and nothing else is.
    #[test]
    fn a_steam_game_is_known_by_its_environment() {
        // This test's own process has none.
        assert_eq!(steam_game(std::process::id()), None);
        // A child's environment is readable a moment after it starts its program (even after
        // its name changes), so this waits until the variable is there.
        let started = |steam_app_id: &str| {
            let child = std::process::Command::new("sleep").arg("5").env("SteamAppId", steam_app_id).spawn().unwrap();
            let set = format!("SteamAppId={steam_app_id}");
            for _ in 0..300 {
                let env = std::fs::read(format!("/proc/{}/environ", child.id())).unwrap_or_default();
                if env.split(|&b| b == 0).any(|v| v == set.as_bytes()) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            child
        };
        for (value, read) in [("381210", Some("381210")), ("../x", None), ("0", None)] {
            let mut child = started(value);
            assert_eq!(steam_game(child.id()).as_deref(), read, "{value}");
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// A drawn icon reaches the app's row; one that wasn't found leaves the line icon.
    #[test]
    fn the_rows_carry_the_icons_found() {
        let mut state = State { snapshot: Some(snapshot()), ..State::default() };
        let key = icon_key(&state.snapshot.as_ref().unwrap().streams[0]);
        assert!(!view(&state).1.apps[0].has_icon);
        state.icons.insert(key.clone(), None);
        assert!(!view(&state).1.apps[0].has_icon);
        state.icons.insert(key, Some(Image::from_rgba8(SharedPixelBuffer::new(2, 2))));
        assert!(view(&state).1.apps[0].has_icon);
        assert!(quick(&state).unwrap().apps[0].has_icon);
    }

    #[test]
    fn the_page_shows_the_output_in_use() {
        let state = State { snapshot: Some(snapshot()), ..State::default() };
        let (v, rows) = view(&state);
        assert_eq!(v.state, "list");
        assert_eq!(v.hero.name, "Speakers");
        assert_eq!(v.hero.meta, "Speakers");
        assert!((v.out_volume - 0.45).abs() < 0.001);
        assert_eq!(v.out_ports.row_count(), 2);
        assert!(v.has_balance);
        let names: Vec<String> = v.outputs_names.iter().map(|n| n.to_string()).collect();
        assert_eq!(names, ["Speakers", "Sony WH-1000XM5"]);
        let details: Vec<String> = v.outputs_details.iter().map(|n| n.to_string()).collect();
        assert_eq!(details, ["Built in · Speakers", "Bluetooth"]);
        assert_eq!(v.output, 0, "the output in use is the one chosen");
        assert_eq!((v.inputs_names.row_count(), v.input), (1, 0));
        assert_eq!(v.inputs_details.row_data(0).unwrap(), "USB");
        let app = rows.apps[0].clone();
        assert_eq!((app.name.as_str(), app.output), ("Firefox", 1));
        assert_eq!(v.sub, "2 outputs · 1 input · 1 app playing");
        assert_eq!(status(&state), "45%");
    }

    /// A device that says nothing about where it's plugged in is described by what it is.
    #[test]
    fn a_device_without_a_bus_says_what_it_is() {
        let mut snap = snapshot();
        snap.sinks[1].bus.clear();
        snap.sources.clear();
        snap.streams.clear();
        snap.default_sink = Some("bluez_output.AC_80".into());
        let v = view(&State { snapshot: Some(snap), ..State::default() }).0;
        assert_eq!(v.outputs_details.row_data(1).unwrap(), "Headphones");
        assert_eq!(v.output, 1);
        assert_eq!((v.inputs_names.row_count(), v.input), (0, -1));
        assert_eq!(v.sub, "2 outputs · no input");
    }

    #[test]
    fn clicks_become_commands() {
        let (tx, rx) = channel();
        let mut state = State { snapshot: Some(snapshot()), commands: Some(tx), ..State::default() };
        let mut sent = |verb: &str, id: &str, value: f32| {
            act(&mut state, verb, id, value);
            match rx.try_recv() {
                Ok(Message::Run(c)) => Some(c),
                _ => None,
            }
        };
        assert_eq!(sent("out-volume", "", 0.3), Some(Command::SinkVolume(40, stereo(30))));
        assert_eq!(sent("out-mute", "", 0.0), Some(Command::SinkMute(40, true)));
        assert_eq!(sent("out-port", "1", 0.0), Some(Command::SinkPort(40, "analog-output-headphones".into())));
        assert_eq!(sent("app-output", "7", 0.0), Some(Command::Move(7, 40)));
        // The device lists send the chosen device's place in the list.
        assert_eq!(sent("default-sink", "", 1.0), Some(Command::DefaultSink("bluez_output.AC_80".into())));
        assert_eq!(sent("default-source", "", 0.0), Some(Command::DefaultSource("yeti".into())));
        assert_eq!(sent("default-sink", "", 5.0), None, "no such output");
        assert_eq!(sent("in-volume", "", 0.5), Some(Command::SourceVolume(50, stereo(50))));
        assert_eq!(sent("in-mute", "", 0.0), Some(Command::SourceMute(50, true)));
        assert_eq!(sent("app-volume", "99", 0.5), None, "no such app");
    }

    /// The Bluetooth page's audio choice: one command to the sound thread, and the card shows it
    /// at once (R5-7).
    #[test]
    fn a_profile_switch_shows_at_once() {
        let (tx, rx) = channel();
        let card =
            lituus_sound::Card { name: "bluez_card.AC_80".into(), active: Some("off".into()), ..Default::default() };
        let snapshot = Snapshot { cards: vec![card], ..Snapshot::default() };
        let mut state = State { snapshot: Some(snapshot), commands: Some(tx), ..State::default() };
        switch_profile(&mut state, "bluez_card.AC_80", "a2dp-sink");
        assert!(
            matches!(rx.try_recv(), Ok(Message::Run(Command::Profile(c, p))) if c == "bluez_card.AC_80" && p == "a2dp-sink")
        );
        assert_eq!(state.snapshot.unwrap().cards[0].active.as_deref(), Some("a2dp-sink"));
    }

    /// The apps recording have their own rows, choosing from the inputs and then the outputs'
    /// monitors; the hero's line counts them.
    #[test]
    fn the_page_shows_the_apps_recording() {
        let state = State { snapshot: Some(recording()), ..State::default() };
        let (v, rows) = view(&state);
        let rows: Vec<(String, i32)> = rows.recordings.iter().map(|r| (r.name.to_string(), r.output)).collect();
        assert_eq!(rows, [("Discord".to_owned(), 0), ("OBS Studio".to_owned(), 1)]);
        let from: Vec<String> = v.record_from.iter().map(|n| n.to_string()).collect();
        assert_eq!(from, ["Blue Yeti", "Monitor of Speakers"]);
        let details: Vec<String> = v.record_from_details.iter().map(|n| n.to_string()).collect();
        assert_eq!(details, ["USB", "What it plays"]);
        assert_eq!(v.sub, "2 outputs · 1 input · 1 app playing · 2 recording");
        assert_eq!((v.apps_line.as_str(), v.recordings_line.as_str()), ("1 playing", "2 recording"));
        // The outputs' monitors aren't inputs to choose for everything.
        assert_eq!(v.inputs_names.row_count(), 1);

        let mut snap = recording();
        snap.streams.clear();
        snap.recordings[1].corked = true;
        let v = view(&State { snapshot: Some(snap), ..State::default() }).0;
        assert_eq!(v.sub, "2 outputs · 1 input · 1 app recording");
        assert_eq!(v.recordings_line, "1 recording · 1 paused");
        assert_eq!(v.apps_line, "");
    }

    #[test]
    fn a_recordings_clicks_become_commands() {
        let (tx, rx) = channel();
        let mut state = State { snapshot: Some(recording()), commands: Some(tx), ..State::default() };
        let mut sent = |verb: &str, id: &str, value: f32| {
            act(&mut state, verb, id, value);
            match rx.try_recv() {
                Ok(Message::Run(c)) => Some(c),
                _ => None,
            }
        };
        assert_eq!(sent("rec-volume", "90", 0.4), Some(Command::RecordingVolume(90, stereo(40))));
        assert_eq!(sent("rec-mute", "91", 0.0), Some(Command::RecordingMute(91, true)));
        // Its list is the inputs, then the monitors.
        assert_eq!(sent("rec-input", "90", 1.0), Some(Command::MoveRecording(90, 60)));
        assert_eq!(sent("rec-input", "91", 0.0), Some(Command::MoveRecording(91, 50)));
        assert_eq!(sent("rec-input", "91", 2.0), None, "no such input");
        assert_eq!(sent("rec-volume", "7", 0.4), None, "an app playing isn't a recording");
        // A dragged recording slider keeps only its last volume, as the others do.
        assert!(Command::RecordingVolume(90, stereo(50)).replaces(&Command::RecordingVolume(90, stereo(40))));
        assert!(!Command::RecordingVolume(90, stereo(50)).replaces(&Command::StreamVolume(90, stereo(40))));
    }

    #[test]
    fn a_refused_change_shows_until_dismissed() {
        let mut state =
            State { snapshot: Some(snapshot()), error: Some("Couldn't change that: busy".into()), ..State::default() };
        assert_eq!(view(&state).0.error, "Couldn't change that: busy");
        act(&mut state, "dismiss", "", 0.0);
        assert_eq!(view(&state).0.error, "");
    }

    #[test]
    fn a_dragged_slider_keeps_only_its_last_volume() {
        let a = Command::SinkVolume(1, stereo(10));
        assert!(Command::SinkVolume(1, stereo(20)).replaces(&a));
        assert!(!Command::SinkVolume(2, stereo(20)).replaces(&a));
        assert!(!Command::SinkMute(1, true).replaces(&a));
    }

    #[test]
    fn no_pipewire_is_said_plainly() {
        let v = view(&State { not_running: true, ..State::default() }).0;
        assert_eq!(v.state, "not-running");
        // The sidebar says so too, not with a dash.
        assert_eq!(status(&State { not_running: true, ..State::default() }), "Not running");
        assert!(v.empty_text.contains("PulseAudio"));
        // The command is on its own, for its Copy button.
        assert_eq!(v.empty_command, NOT_RUNNING_COMMAND);
        let v = view(&State { error: Some("Connection refused".into()), ..State::default() }).0;
        assert_eq!((v.state.as_str(), v.empty_title.as_str()), ("loading", "Couldn't reach PipeWire"));
    }

    /// pipewire-pulse on the other end: the handshake, empty lists, and an ack for the rest,
    /// until the connection closes.
    fn fake_server(server: std::os::unix::net::UnixStream) {
        use pulseaudio::protocol::{self, Command};
        let mut socket = std::io::BufReader::new(server);
        let v = protocol::MAX_VERSION;
        while let Ok((seq, command)) = protocol::read_command_message(&mut socket, v) {
            let w = socket.get_mut();
            let _ = match command {
                Command::Auth(_) => {
                    protocol::write_reply_message(w, seq, &protocol::AuthReply { version: v, ..Default::default() }, v)
                }
                Command::SetClientName(_) => {
                    protocol::write_reply_message(w, seq, &protocol::SetClientNameReply { client_id: 1 }, v)
                }
                Command::GetServerInfo => protocol::write_reply_message(w, seq, &protocol::ServerInfo::default(), v),
                Command::GetSinkInfoList => protocol::write_reply_message(w, seq, &protocol::SinkInfoList::new(), v),
                Command::GetSourceInfoList => {
                    protocol::write_reply_message(w, seq, &protocol::SourceInfoList::new(), v)
                }
                Command::GetSinkInputInfoList => {
                    protocol::write_reply_message(w, seq, &protocol::SinkInputInfoList::new(), v)
                }
                Command::GetSourceOutputInfoList => {
                    protocol::write_reply_message(w, seq, &protocol::SourceOutputInfoList::new(), v)
                }
                Command::GetClientInfoList => {
                    protocol::write_reply_message(w, seq, &protocol::ClientInfoList::new(), v)
                }
                Command::GetCardInfoList => protocol::write_reply_message(w, seq, &protocol::CardInfoList::new(), v),
                _ => protocol::write_ack_message(w, seq),
            };
        }
    }

    /// A session and a watcher on a fake server; gives the server's ends, and a receiver that
    /// hears when the watcher's server side sees its connection closed.
    fn fake_connection()
    -> (Session, Session, (std::os::unix::net::UnixStream, std::os::unix::net::UnixStream), Receiver<()>) {
        use std::os::unix::net::UnixStream;
        let (session_end, session_server) = UnixStream::pair().unwrap();
        let (watch_end, watch_server) = UnixStream::pair().unwrap();
        let ends = (session_server.try_clone().unwrap(), watch_server.try_clone().unwrap());
        let (closed, watch_closed) = channel();
        std::thread::spawn(move || fake_server(session_server));
        std::thread::spawn(move || {
            fake_server(watch_server);
            let _ = closed.send(());
        });
        let session = Session::over(session_end, Vec::new()).unwrap();
        let watcher = Session::over(watch_end, Vec::new()).unwrap();
        (session, watcher, ends, watch_closed)
    }

    /// pipewire-pulse restarts: the watcher's connection closes, and the thread connects again,
    /// rather than wait for a change that never comes and lose the next one (03-3).
    #[test]
    fn the_sound_thread_notices_a_server_that_went_away() {
        let (mut session, watcher, ends, _) = fake_connection();
        let (done, returned) = channel();
        std::thread::spawn(move || {
            // As run() sets them up: it keeps `tx` for as long as it lives.
            let (tx, rx) = channel();
            let result = connected(&slint::Weak::default(), &mut session, watcher, &tx, &rx, 1, &mut Icons::new());
            let _ = done.send(result.is_err());
        });
        // The first snapshot is read, the watcher has subscribed.
        std::thread::sleep(Duration::from_millis(300));
        ends.0.shutdown(std::net::Shutdown::Both).unwrap();
        ends.1.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(
            returned.recv_timeout(Duration::from_secs(3)),
            Ok(true),
            "serve() still waits for a command on a connection the server closed"
        );
    }

    /// The session's connection breaks while the server is still there: the thread connects
    /// again, and the old watcher and its connection go with it (03-8).
    #[test]
    fn a_reconnect_leaves_no_watcher_behind() {
        let (mut session, watcher, ends, watch_closed) = fake_connection();
        let (tx, rx) = channel();
        let commands = tx.clone();
        let (done, returned) = channel();
        std::thread::spawn(move || {
            let result = connected(&slint::Weak::default(), &mut session, watcher, &tx, &rx, 1, &mut Icons::new());
            let _ = done.send(result.is_err());
        });
        std::thread::sleep(Duration::from_millis(300));
        ends.0.shutdown(std::net::Shutdown::Both).unwrap();
        commands.send(Message::Run(Command::SinkMute(0, true))).unwrap();
        assert_eq!(returned.recv_timeout(Duration::from_secs(3)), Ok(true), "the broken session went unnoticed");
        assert!(watch_closed.recv_timeout(Duration::from_secs(3)).is_ok(), "the old watcher is still connected");
    }
}
