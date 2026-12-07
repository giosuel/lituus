//! The Wallpaper page (Desktop › Wallpaper), following the "Wallpaper" mockups: the monitors and
//! the pictures they show in the hero, a folder's pictures in a grid (a click sets one), and one
//! card of settings beside it: which monitors a click sets, how the picture fills them, awww's
//! transition, the slideshow, and the program (awww or hyprpaper, lituus-wallpaper) with a command
//! to run after each change.
//!
//! awww's daemon shows the last pictures again by itself after a restart; hyprpaper forgets what
//! it's told, so Lituus also writes hyprpaper.conf, asking once when there is one already and
//! keeping it as hyprpaper.conf.bak.
//!
//! The slideshow: hyprpaper has its own (a folder in hyprpaper.conf, read when it starts, so
//! Lituus restarts it); with awww, Lituus's own process changes the picture, while it runs (in the
//! background, or the tray).
//!
//! What changes the desktop (a picture set, the program switched, hyprpaper.conf written) is done
//! on one thread, the page's writer, in the order asked, so the last click is what stays; the
//! command after a change has a thread of its own, which runs it for the newest picture only
//! (`lanes`).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use lituus_wallpaper::{Env, Fill, Folder, HyprpaperEntry, Program, Set, Status, TRANSITIONS};
use slint::{Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};

use crate::config::{self, WallpaperConfig};
use crate::{Hint, MainWindow, WallpaperMonitor, WallpaperTile, WallpaperView, update};

/// The thumbnails' size: 16:9, for the grid's tiles (up to ~260 px wide) at twice the pixels, as
/// on a screen at scale 2; the monitors in the hero get a larger one (`HERO_THUMB`), since one
/// can be 600 px wide there.
const THUMB: (u32, u32) = (512, 288);
const HERO_THUMB: (u32, u32) = (1280, 720);

/// Lituus's mark in hyprpaper.conf: the file is Lituus's to write (asked once).
const MARK: &str = "# Lituus writes the wallpaper blocks in this file; the rest of it is yours.";

/// The slideshow's choices, in minutes.
const EVERY: [u32; 8] = [5, 10, 15, 30, 60, 120, 360, 1440];

/// What waits for the answer to taking over hyprpaper.conf: pictures to set (and whether the
/// command after a change runs), or hyprpaper's slideshow.
#[derive(Clone, Debug, PartialEq)]
pub enum Pending {
    Pictures(Vec<Set>, bool),
    Slideshow,
    Splash(bool),
}

/// A monitor, as the hero draws it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub model: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub refresh: f64,
}

#[derive(Default)]
pub struct State {
    /// Read at least once.
    read: bool,
    status: Status,
    /// The picture on each monitor.
    current: Vec<(String, PathBuf)>,
    monitors: Vec<Monitor>,
    /// Hyprland's config is Lua (for the autostart line).
    lua: bool,
    settings: WallpaperConfig,
    folder: Option<Folder>,
    /// Counts the folder reads started: one that lands after a newer one started is dropped.
    folder_reads: u64,
    /// A switch of program is under way, and the program chosen meanwhile: switched to after it,
    /// rather than by a second thread stopping and starting daemons at the same time (C1-10).
    switching: bool,
    switch_after: Option<Program>,
    /// Pictures' sizes, read with their thumbnails.
    sizes: HashMap<PathBuf, (u32, u32)>,
    pub query: String,
    /// What a click sets: 0 all monitors, else that monitor (1-based).
    target: usize,
    /// Several monitors picked with Shift+click or Ctrl+click in the hero (their names); when
    /// there are any, a click sets these.
    picked: Vec<String>,
    /// Waiting for the answer to taking over hyprpaper.conf.
    pub takeover: Option<Pending>,
    message: Option<String>,
    /// When Lituus last set a picture (the slideshow waits its time from then), and whether its
    /// next one is being set.
    last_change: Option<Instant>,
    changing: bool,
    /// The writer's lane (`lanes`), started with the first change.
    writer: Option<mpsc::Sender<Job>>,
    /// Where things are, if not the usual places (tests).
    env: Option<Env>,
    config_path: Option<PathBuf>,
    hypr_dir: Option<PathBuf>,
    home: Option<PathBuf>,
}

impl State {
    fn env(&self) -> Env {
        self.env.clone().unwrap_or_else(Env::from_env)
    }

    fn config_path(&self) -> PathBuf {
        self.config_path.clone().unwrap_or_else(config::path)
    }

    fn hypr_dir(&self) -> PathBuf {
        self.hypr_dir.clone().unwrap_or_else(lituus_hypr::config_dir)
    }

    fn home(&self) -> PathBuf {
        self.home.clone().or_else(|| std::env::var_os("HOME").map(PathBuf::from)).unwrap_or_default()
    }

    /// The folder shown: the one chosen, else ~/Pictures/Wallpapers, else ~/Pictures.
    fn folder_path(&self) -> PathBuf {
        if !self.settings.folder.is_empty() {
            return expand(&self.settings.folder, &self.home());
        }
        let pictures = self.home().join("Pictures");
        let wallpapers = pictures.join("Wallpapers");
        if wallpapers.is_dir() { wallpapers } else { pictures }
    }

    fn program(&self) -> Option<Program> {
        self.status.running
    }

    /// The slideshow's folder: the one chosen for it, else the grid's (D-87).
    fn slideshow_dir(&self) -> PathBuf {
        if self.settings.slideshow_folder.is_empty() {
            self.folder_path()
        } else {
            expand(&self.settings.slideshow_folder, &self.home())
        }
    }

    fn shows_favourites(&self) -> bool {
        self.settings.slideshow_from == "favourites"
    }

    /// The favourites that are still there, in the order they were starred.
    fn favourite_paths(&self) -> Vec<PathBuf> {
        let home = self.home();
        self.settings.favourites.iter().map(|f| expand(f, &home)).filter(|p| p.is_file()).collect()
    }

    fn fill(&self) -> Fill {
        let fill = Fill::from_id(&self.settings.fill);
        match self.program() {
            Some(p) if !p.fills().contains(&fill) => Fill::Cover,
            _ => fill,
        }
    }

    /// The monitors a click sets: their names, none for all.
    fn targets(&self) -> Vec<String> {
        if !self.picked.is_empty() {
            return self.picked.clone();
        }
        match self.target.checked_sub(1).and_then(|i| self.monitors.get(i)) {
            Some(m) => vec![m.name.clone()],
            None => Vec::new(),
        }
    }
}

fn expand(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if path == "~" => home.to_path_buf(),
        None => PathBuf::from(path),
    }
}

fn shorten(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// What was read, on a thread.
pub struct Read {
    status: Status,
    current: Vec<(String, PathBuf)>,
    monitors: Vec<Monitor>,
    lua: bool,
}

fn read(env: &Env) -> Read {
    let status = lituus_wallpaper::status(env);
    let current = status.running.and_then(|p| lituus_wallpaper::current(env, p).ok()).unwrap_or_default();
    let (monitors, lua) = match lituus_hypr::Hyprland::from_env() {
        Ok(h) => (
            h.monitors()
                .unwrap_or_default()
                .into_iter()
                .filter(|m| !m.disabled)
                .map(|m| {
                    // Where it is and how large, in the layout's own (logical) pixels.
                    let scale = if m.scale > 0.0 { m.scale } else { 1.0 };
                    let (w, h) = if m.transform % 2 == 1 { (m.height, m.width) } else { (m.width, m.height) };
                    Monitor {
                        model: if m.model.is_empty() { m.description.clone() } else { m.model.clone() },
                        name: m.name,
                        x: m.x,
                        y: m.y,
                        width: (f64::from(w) / scale).round() as u32,
                        height: (f64::from(h) / scale).round() as u32,
                        refresh: m.refresh_rate,
                    }
                })
                .collect(),
            lituus_hypr::reads_lua(h.version().ok().as_ref(), &lituus_hypr::config_dir()),
        ),
        Err(_) => (Vec::new(), true),
    };
    Read { status, current, monitors, lua }
}

/// Reads the programs, the pictures shown and the monitors again, on a thread.
pub fn refresh(weak: &slint::Weak<MainWindow>) {
    let weak = weak.clone();
    std::thread::spawn(move || {
        let read = read(&Env::from_env());
        let _ = weak.clone().upgrade_in_event_loop(move |window| {
            update(&weak, move |app| {
                loaded(&mut app.wallpapers, read);
                forget_unshown(&mut app.wallpapers);
            });
            // Only for the page in a window that's shown: the slideshow, in the background or
            // on another page, makes none.
            if crate::APP.with(|app| crate::open_page(&window, &app.borrow())) != Some(crate::view::Page::Wallpaper) {
                return;
            }
            // The pictures shown are known only now: the first time the page opens, their
            // thumbnails weren't asked for with the folder's.
            let shown: Vec<PathBuf> =
                crate::APP.with(|app| app.borrow().wallpapers.current.iter().map(|(_, p)| p.clone()).collect());
            thumbnails(&weak, shown.clone(), true);
            thumbnails(&weak, shown, false);
        });
    });
}

pub fn loaded(state: &mut State, read: Read) {
    state.read = true;
    state.status = read.status;
    state.current = read.current;
    state.monitors = read.monitors;
    state.lua = read.lua;
    state.target = state.target.min(state.monitors.len());
    let names: Vec<String> = state.monitors.iter().map(|m| m.name.clone()).collect();
    state.picked.retain(|p| names.contains(p));
}

/// Opens the page: the settings from config.toml, the folder's pictures, and their thumbnails.
pub fn open(weak: &slint::Weak<MainWindow>, state: &mut State) {
    state.settings = config::load(&state.config_path()).wallpaper;
    load_folder(Some(weak), state);
    refresh(weak);
}

/// Reads the folder on a thread (C1-7: years of photos in ~/Pictures' subfolders, or a network
/// mount, froze the window while they were walked); then drops the thumbnails of the one before
/// and makes those of its pictures (and of the pictures shown), each batch showing as it's done.
/// A read that lands after a newer one started is dropped. In tests (no window), it's read at
/// once.
fn load_folder(weak: Option<&slint::Weak<MainWindow>>, state: &mut State) {
    let dir = state.folder_path();
    let subfolders = state.settings.subfolders;
    let Some(weak) = weak else {
        state.folder = lituus_wallpaper::read_folder(&dir, subfolders).ok();
        forget_unshown(state);
        return;
    };
    state.folder_reads += 1;
    let reads = state.folder_reads;
    let weak = weak.clone();
    std::thread::spawn(move || {
        let folder = lituus_wallpaper::read_folder(&dir, subfolders).ok();
        let w = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| {
            update(&w, |app| {
                let state = &mut app.wallpapers;
                if state.folder_reads == reads {
                    state.folder = folder;
                    folder_read(&w, state);
                }
            })
        });
    });
}

/// The folder read: its pictures' thumbnails, and the pictures shown.
fn folder_read(weak: &slint::Weak<MainWindow>, state: &mut State) {
    forget_unshown(state);
    let mut wanted: Vec<PathBuf> = Vec::new();
    if let Some(f) = &state.folder {
        wanted.extend(f.pictures.iter().map(|p| p.path.clone()));
        wanted.extend(f.subfolders.iter().flat_map(|s| s.first.clone()));
    }
    wanted.extend(state.favourite_paths());
    thumbnails(weak, wanted, false);
    thumbnails(weak, state.current.iter().map(|(_, p)| p.clone()).collect(), true);
}

thread_local! {
    /// Thumbnails made so far, by picture: the grid's, and the hero's larger ones. Only those
    /// the page shows are kept (`shown_thumbnails`), and none once it's left: 0.6 MB each in the
    /// grid and 3.7 MB in the hero, for every picture of every folder opened and every one the
    /// slideshow showed, would otherwise stay until Lituus quits.
    static THUMBS: RefCell<HashMap<PathBuf, Image>> = RefCell::new(HashMap::new());
    static HERO_THUMBS: RefCell<HashMap<PathBuf, Image>> = RefCell::new(HashMap::new());
    /// The page was rendered last time: leaving it drops its thumbnails.
    static PAGE_OPEN: Cell<bool> = const { Cell::new(false) };
    /// The thumbnails being made, (picture, hero's): asked for again before they're done (the
    /// page left and opened again, or the folder's and the pictures shown at its first open),
    /// they aren't made twice at once.
    static MAKING: RefCell<HashSet<(PathBuf, bool)>> = RefCell::new(HashSet::new());
}

/// The pictures whose thumbnails the page shows: in the grid, the favourites, the folder's
/// pictures, its subfolders' first ones, and the pictures shown (the hero shows the grid's until
/// its own is made); in the hero, the pictures shown.
fn shown_thumbnails(
    folder: Option<&Folder>,
    current: &[(String, PathBuf)],
    favourites: Vec<PathBuf>,
) -> (HashSet<PathBuf>, HashSet<PathBuf>) {
    let hero: HashSet<PathBuf> = current.iter().map(|(_, p)| p.clone()).collect();
    let mut grid = hero.clone();
    grid.extend(favourites);
    if let Some(f) = folder {
        grid.extend(f.pictures.iter().map(|p| p.path.clone()));
        grid.extend(f.subfolders.iter().flat_map(|s| s.first.iter().cloned()));
    }
    (grid, hero)
}

/// Drops the thumbnails the page doesn't show any more: another folder's, and those of pictures
/// no longer shown.
fn forget_unshown(state: &mut State) {
    let (grid, hero) = shown_thumbnails(state.folder.as_ref(), &state.current, state.favourite_paths());
    THUMBS.with(|t| t.borrow_mut().retain(|p, _| grid.contains(p)));
    HERO_THUMBS.with(|t| t.borrow_mut().retain(|p, _| hero.contains(p)));
    state.sizes.retain(|p, _| grid.contains(p));
}

/// How large the cache of thumbnails grows, at most: about 6,000 of the grid's, or 1,500 of the
/// hero's.
const CACHE_LIMIT: u64 = 256 << 20;

/// The cache of thumbnails: ~/.cache/lituus/thumbnails.
fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".cache"))
        .join("lituus/thumbnails")
}

/// A picture's thumbnail (its pixels, made on a thread) and its size, if they could be read.
type Made = (PathBuf, Option<SharedPixelBuffer<Rgba8Pixel>>, Option<(u32, u32)>);

fn thumbnails(weak: &slint::Weak<MainWindow>, wanted: Vec<PathBuf>, hero: bool) {
    let store = if hero { &HERO_THUMBS } else { &THUMBS };
    let wanted: Vec<PathBuf> = store.with(|t| {
        MAKING.with(|making| {
            let mut making = making.borrow_mut();
            let mut wanted: Vec<PathBuf> = wanted.into_iter().filter(|p| !t.borrow().contains_key(p)).collect();
            wanted.retain(|p| making.insert((p.clone(), hero)));
            wanted
        })
    });
    let (w, h) = if hero { HERO_THUMB } else { THUMB };
    if wanted.is_empty() {
        return;
    }
    let weak = weak.clone();
    std::thread::spawn(move || {
        let cache = cache_dir();
        // Cleared out once a run, before the first thumbnails (the others wait for it).
        static PRUNED: std::sync::Once = std::sync::Once::new();
        PRUNED.call_once(|| lituus_wallpaper::prune_thumbnails(&cache, CACHE_LIMIT));
        for batch in wanted.chunks(8) {
            let done: Vec<Made> = batch
                .iter()
                .map(|p| {
                    let size = lituus_wallpaper::dimensions(p);
                    let pixels = lituus_wallpaper::thumbnail(p, &cache, w, h).ok().and_then(|t| decode(&t));
                    (p.clone(), pixels, size)
                })
                .collect();
            let w = weak.clone();
            let _ = weak.upgrade_in_event_loop(move |window| {
                // The page was left, or shows another folder, since they were asked for.
                let open = window.get_page() == "wallpaper";
                update(&w, move |app| {
                    MAKING.with(|m| {
                        let mut m = m.borrow_mut();
                        for (path, _, _) in &done {
                            m.remove(&(path.clone(), hero));
                        }
                    });
                    let (grid, shown) = shown_thumbnails(
                        app.wallpapers.folder.as_ref(),
                        &app.wallpapers.current,
                        app.wallpapers.favourite_paths(),
                    );
                    let wanted = if hero { shown } else { grid };
                    let store = if hero { &HERO_THUMBS } else { &THUMBS };
                    store.with(|t| {
                        let mut t = t.borrow_mut();
                        for (path, pixels, size) in done.into_iter().filter(|(p, _, _)| open && wanted.contains(p)) {
                            if let Some(size) = size {
                                app.wallpapers.sizes.insert(path.clone(), size);
                            }
                            // A failure doesn't take the place of one made before.
                            match pixels {
                                Some(pixels) => {
                                    t.insert(path, Image::from_rgba8(pixels));
                                }
                                None => {
                                    t.entry(path).or_default();
                                }
                            }
                        }
                    });
                })
            });
        }
    });
}

/// A thumbnail's pixels, for the window's thread to make an image of.
fn decode(path: &Path) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let img = image::open(path).ok()?.to_rgba8();
    Some(SharedPixelBuffer::clone_from_slice(img.as_raw(), img.width(), img.height()))
}

fn thumb(path: &Path) -> Image {
    THUMBS.with(|t| t.borrow().get(path).cloned().unwrap_or_default())
}

/// A monitor's picture in the hero: the larger thumbnail, else the grid's until it's made.
fn hero_thumb(path: &Path) -> Image {
    HERO_THUMBS.with(|t| t.borrow().get(path).filter(|i| i.size().width > 0).cloned()).unwrap_or_else(|| thumb(path))
}

// ---- setting a picture -------------------------------------------------------------------------

/// What setting `path` on the chosen monitors takes.
fn set_for(state: &State, path: PathBuf) -> Set {
    let targets = state.targets();
    // As smooth as the monitors set can show it.
    let fps = state
        .monitors
        .iter()
        .filter(|m| targets.is_empty() || targets.contains(&m.name))
        .map(|m| m.refresh.round() as u32)
        .max()
        .unwrap_or(0);
    Set {
        path,
        monitors: targets,
        fill: state.fill(),
        transition: if state.program() == Some(Program::Awww) {
            state.settings.transition.clone()
        } else {
            String::new()
        },
        duration: state.settings.duration as f32,
        fps,
        bar_colour: state.settings.bar_colour.clone(),
    }
}

/// hyprpaper.conf has blocks Lituus didn't write: it asks before writing them.
fn needs_takeover(state: &State) -> bool {
    std::fs::read_to_string(lituus_wallpaper::hyprpaper_conf(&state.hypr_dir()))
        .is_ok_and(|text| !text.contains(MARK) && !text.trim().is_empty())
}

/// Sets pictures, at once and in turn, on a thread; with hyprpaper, hyprpaper.conf too (after
/// asking once). `after`: the command after a change runs, with the last picture.
fn set_picture(weak: Option<&slint::Weak<MainWindow>>, state: &mut State, mut sets: Vec<Set>, after: bool) {
    let Some(program) = state.program() else { return };
    // Shown now but gone at hyprpaper's next start, or a file it can't read at all: not set.
    let unwritable = sets.iter().find_map(|s| lituus_wallpaper::hyprpaper_unwritable(&s.path.display().to_string()));
    if let (Program::Hyprpaper, Some(why)) = (program, unwritable) {
        state.message = Some(cant_hold(why));
        return;
    }
    if program == Program::Hyprpaper && needs_takeover(state) {
        state.takeover = Some(Pending::Pictures(sets, after));
        return;
    }
    let monitors: Vec<String> = state.monitors.iter().map(|m| m.name.clone()).collect();
    if program == Program::Hyprpaper && state.settings.slideshow && !state.shows_favourites() {
        // hyprpaper's slideshow stops on a monitor told a picture: it ends on every monitor, the
        // others keeping the picture they show. (Lituus's own, through the favourites, goes on.)
        state.settings.slideshow = false;
        save(state, "slideshow", false);
        let set: Vec<String> = sets.iter().flat_map(|s| s.monitors.clone()).collect();
        let all = sets.iter().any(|s| s.monitors.is_empty());
        let mut kept: Vec<Set> = state
            .current
            .clone()
            .into_iter()
            .filter(|(m, _)| !all && !set.contains(m))
            .map(|(m, path)| Set { monitors: vec![m], transition: String::new(), ..set_for(state, path) })
            .collect();
        kept.append(&mut sets);
        sets = kept;
    }
    state.last_change = Some(Instant::now());
    let conf = (program == Program::Hyprpaper).then(|| {
        // Every monitor set gets its block; the others keep theirs.
        let mut entries: Vec<HyprpaperEntry> = Vec::new();
        for set in &sets {
            let names = if set.monitors.is_empty() { monitors.clone() } else { set.monitors.clone() };
            for monitor in names {
                entries.retain(|e| e.monitor != monitor);
                entries.push(HyprpaperEntry::picture(
                    &monitor,
                    &set.path.display().to_string(),
                    lituus_wallpaper::hyprpaper_fit_mode(set.fill),
                ));
            }
        }
        (lituus_wallpaper::hyprpaper_conf(&state.hypr_dir()), entries)
    });
    let command = if after { state.settings.after.trim().to_owned() } else { String::new() };
    let file = sets.last().map(|s| s.path.clone());
    let env = state.env();
    // None for no command: a change without one (a new fill) doesn't take the place of the
    // waiting command of a picture clicked before it.
    let after_env = env.clone();
    let after: Option<After> = (!command.is_empty() && file.is_some())
        .then(|| Box::new(move || run_after(&after_env, &command, file.as_deref())) as After);
    let work = move || -> Result<(), String> {
        for set in &sets {
            lituus_wallpaper::set(&env, program, set, &monitors)
                .map_err(|e| format!("Couldn't set the picture: {e}."))?;
        }
        if let Some((path, entries)) = conf {
            write_conf(&path, &entries).map_err(|e| format!("Set, but hyprpaper.conf couldn't be saved: {e}."))?;
        }
        Ok(())
    };
    run(weak, state, work, after);
}

/// The message for a path hyprpaper.conf can't hold (`hyprpaper_unwritable`).
fn cant_hold(why: &str) -> String {
    format!("hyprpaper.conf can't hold a path with {why}: rename it.")
}

/// Runs the command after a change, if there is one.
fn run_after(env: &Env, after: &str, file: Option<&Path>) -> Result<(), String> {
    match file {
        Some(file) if !after.is_empty() => lituus_wallpaper::run_after(env, after, file).map_err(|e| match e {
            lituus_wallpaper::Error::Refused(text) if text.is_empty() => "Set, but the command after it failed.".into(),
            e => format!("Set, but the command after it failed: {e}"),
        }),
        _ => Ok(()),
    }
}

/// The command after a change, once the picture is set.
type After = Box<dyn FnOnce() -> Result<(), String> + Send>;

/// A change to the desktop, on the writer's lane; it hands the after-command's lane what to run
/// once it's done.
type Job = Box<dyn FnOnce(&mpsc::Sender<Task>) + Send>;

/// A command after a change, on its lane.
type Task = Box<dyn FnOnce() + Send>;

/// The page's two lanes, each a thread (R9-3). The writer does the changes one at a time, in the
/// order they were asked: setting a picture and writing hyprpaper.conf (read, changed, written)
/// from threads of their own ended in whatever order they finished, so the screen or the next
/// login could keep an older click's picture. The command after a change waits up to 10 s
/// (`lituus_wallpaper::run_after`), so it has its own lane, which the next picture doesn't wait
/// for; of the commands waiting there only the newest runs, so it ends on the picture shown
/// (matugen's colours are the last picture's, not those of one clicked before it).
fn lanes() -> mpsc::Sender<Job> {
    let (later, tasks) = mpsc::channel::<Task>();
    std::thread::spawn(move || {
        while let Ok(mut task) = tasks.recv() {
            while let Ok(newer) = tasks.try_recv() {
                task = newer;
            }
            task();
        }
    });
    let (writer, jobs) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        while let Ok(job) = jobs.recv() {
            job(&later);
        }
    });
    writer
}

/// Hands `job` to the page's writer.
fn queue(state: &mut State, job: impl FnOnce(&mpsc::Sender<Task>) + Send + 'static) {
    let _ = state.writer.get_or_insert_with(lanes).send(Box::new(job));
}

/// Does `work` on the writer's lane, then shows its failure, if any, and reads what's shown
/// again; then, if `work` went well, hands `after` to its lane, which shows its failure. The page
/// doesn't wait for `after`, which may take long or never end. In tests (no window), all at once.
fn run(
    weak: Option<&slint::Weak<MainWindow>>,
    state: &mut State,
    work: impl FnOnce() -> Result<(), String> + Send + 'static,
    after: Option<After>,
) {
    match weak {
        Some(weak) => {
            let weak = weak.clone();
            queue(state, move |later| {
                let done = work();
                let set = done.is_ok();
                show(&weak, done.err());
                refresh(&weak);
                if set && let Some(after) = after {
                    let _ = later.send(after_task(weak, after));
                }
            });
        }
        None => state.message = work().and_then(|()| after.map_or(Ok(()), |after| after())).err(),
    }
}

/// `after` on its lane, its failure shown on the page.
fn after_task(weak: slint::Weak<MainWindow>, after: After) -> Task {
    Box::new(move || {
        if let Err(e) = after() {
            show(&weak, Some(e));
        }
    })
}

/// The page's message, from a thread: a failure, or none.
fn show(weak: &slint::Weak<MainWindow>, message: Option<String>) {
    let w = weak.clone();
    let _ = weak.upgrade_in_event_loop(move |_| update(&w, move |app| app.wallpapers.message = message));
}

// ---- the slideshow -----------------------------------------------------------------------------

/// The settings from config.toml, when Lituus starts: the slideshow waits its time from then.
pub fn init(state: &mut State) {
    state.settings = config::load(&state.config_path()).wallpaper;
    state.last_change = Some(Instant::now());
}

/// The slideshow's next picture is due (Lituus's own, for awww: whether awww runs is read then).
pub fn due(state: &State, now: Instant) -> bool {
    let every = Duration::from_secs(u64::from(state.settings.every.max(1)) * 60);
    state.settings.slideshow
        && !state.changing
        && !(state.read && state.program() == Some(Program::Hyprpaper) && !state.shows_favourites())
        && state.last_change.is_none_or(|t| now.duration_since(t) >= every)
}

/// The slideshow's next picture, on the writer's lane: after the clicks before it, and a click
/// after it comes after it.
pub fn next(weak: &slint::Weak<MainWindow>, state: &mut State) {
    state.changing = true;
    state.last_change = Some(Instant::now());
    let mut job = State {
        settings: state.settings.clone(),
        env: state.env.clone(),
        config_path: state.config_path.clone(),
        hypr_dir: state.hypr_dir.clone(),
        home: state.home.clone(),
        ..Default::default()
    };
    let weak = weak.clone();
    queue(state, move |later| {
        let done = next_picture(&mut job);
        let w = weak.clone();
        let failed = done.as_ref().err().cloned();
        let _ = weak.upgrade_in_event_loop(move |_| {
            update(&w, move |app| {
                // Set: the slideshow goes on, whatever the command after it does (one that never
                // ends stopped it for good).
                app.wallpapers.changing = false;
                if let Some(e) = failed {
                    app.wallpapers.message = Some(e);
                }
            })
        });
        refresh(&weak);
        let command = job.settings.after.trim().to_owned();
        if let Ok(Some(file)) = done
            && !command.is_empty()
        {
            let env = job.env();
            let _ = later.send(after_task(weak, Box::new(move || run_after(&env, &command, Some(&file)))));
        }
    });
}

/// Reads what runs and is shown, and sets the slideshow's next picture on every monitor: with
/// awww, from the favourites or the folder; with hyprpaper, from the favourites (it goes through
/// a folder by itself). The picture set, if one was.
fn next_picture(job: &mut State) -> Result<Option<PathBuf>, String> {
    let env = job.env();
    loaded(job, read(&env));
    let program = match job.program() {
        Some(Program::Awww) => Program::Awww,
        Some(Program::Hyprpaper) if job.shows_favourites() => Program::Hyprpaper,
        _ => return Ok(None),
    };
    let pictures: Vec<PathBuf> = if job.shows_favourites() {
        job.favourite_paths()
            .into_iter()
            // Not one hyprpaper can't show or its file can't hold.
            .filter(|p| {
                program == Program::Awww
                    || (!p.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif"))
                        && lituus_wallpaper::hyprpaper_unwritable(&p.display().to_string()).is_none())
            })
            .collect()
    } else {
        sorted(&job.slideshow_dir(), &job.settings)?
    };
    let now = job.current.first().map(|(_, p)| p.clone());
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let Some(path) = following(&pictures, now.as_deref(), job.settings.order != "in-order", seed as usize) else {
        return Ok(None);
    };
    job.target = 0;
    let set = set_for(job, path);
    let mut monitors: Vec<String> = job.monitors.iter().map(|m| m.name.clone()).collect();
    if monitors.is_empty() {
        monitors = job.current.iter().map(|(m, _)| m.clone()).collect();
    }
    lituus_wallpaper::set(&env, program, &set, &monitors).map_err(|e| format!("Couldn't set the picture: {e}."))?;
    // hyprpaper shows it again when it starts: in hyprpaper.conf, when that's Lituus's to write.
    if program == Program::Hyprpaper && !needs_takeover(job) {
        let fit = lituus_wallpaper::hyprpaper_fit_mode(set.fill);
        let entries: Vec<HyprpaperEntry> =
            monitors.iter().map(|m| HyprpaperEntry::picture(m, &set.path.display().to_string(), fit)).collect();
        write_conf(&lituus_wallpaper::hyprpaper_conf(&job.hypr_dir()), &entries)
            .map_err(|e| format!("Set, but hyprpaper.conf couldn't be saved: {e}."))?;
    }
    Ok(Some(set.path))
}

/// The folder's pictures in the grid's order.
fn sorted(dir: &Path, settings: &WallpaperConfig) -> Result<Vec<PathBuf>, String> {
    let folder =
        lituus_wallpaper::read_folder(dir, settings.subfolders).map_err(|e| format!("{}: {e}.", dir.display()))?;
    let mut pictures = folder.pictures;
    if settings.sort != "name" {
        pictures.sort_by_key(|p| std::cmp::Reverse(p.modified));
    }
    Ok(pictures.into_iter().map(|p| p.path).collect())
}

/// The picture after `now`: the next one in order, or any other one (`seed`) when shuffled.
fn following(pictures: &[PathBuf], now: Option<&Path>, shuffle: bool, seed: usize) -> Option<PathBuf> {
    let at = now.and_then(|n| pictures.iter().position(|p| p == n));
    if shuffle {
        let others: Vec<&PathBuf> =
            pictures.iter().enumerate().filter(|(i, _)| Some(*i) != at).map(|(_, p)| p).collect();
        let pool = if others.is_empty() { pictures.iter().collect() } else { others };
        return pool.get(seed % pool.len().max(1)).map(|p| (*p).clone());
    }
    pictures.get(at.map_or(0, |i| (i + 1) % pictures.len())).cloned()
}

/// hyprpaper's slideshow: the folder on every monitor in hyprpaper.conf, which hyprpaper reads
/// when it starts, so it's started again.
fn hyprpaper_slideshow(weak: Option<&slint::Weak<MainWindow>>, state: &mut State) {
    if let Some(why) = lituus_wallpaper::hyprpaper_unwritable(&state.slideshow_dir().display().to_string()) {
        // Without the folder in hyprpaper.conf there's no slideshow: it stays off.
        state.message = Some(cant_hold(why));
        state.settings.slideshow = false;
        save(state, "slideshow", false);
        return;
    }
    if needs_takeover(state) {
        state.takeover = Some(Pending::Slideshow);
        return;
    }
    let mut names: Vec<String> = state.monitors.iter().map(|m| m.name.clone()).collect();
    if names.is_empty() {
        names = state.current.iter().map(|(m, _)| m.clone()).collect();
    }
    let folder = state.slideshow_dir().display().to_string();
    let entries: Vec<HyprpaperEntry> = names
        .iter()
        .map(|m| HyprpaperEntry {
            timeout: state.settings.every.max(1) * 60,
            order: if state.settings.order == "in-order" { "default" } else { "random-shuffle" }.into(),
            recursive: state.settings.subfolders,
            ..HyprpaperEntry::picture(m, &folder, lituus_wallpaper::hyprpaper_fit_mode(state.fill()))
        })
        .collect();
    let path = lituus_wallpaper::hyprpaper_conf(&state.hypr_dir());
    let env = state.env();
    let wait = weak.is_some();
    let work = move || -> Result<(), String> {
        write_conf(&path, &entries).map_err(|e| format!("hyprpaper.conf couldn't be saved: {e}."))?;
        let _ = lituus_wallpaper::stop(&env, Program::Hyprpaper);
        if wait {
            // Gone before the next one opens its socket.
            std::thread::sleep(Duration::from_millis(300));
        }
        lituus_wallpaper::start(&env, Program::Hyprpaper).map_err(|e| format!("Couldn't start hyprpaper again: {e}."))
    };
    run(weak, state, work, None);
}

/// hyprpaper's splash (Hyprland's text over the picture): written, and hyprpaper started again
/// (it reads its file only when it starts).
fn hyprpaper_splash(weak: Option<&slint::Weak<MainWindow>>, state: &mut State, on: bool) {
    if needs_takeover(state) {
        state.takeover = Some(Pending::Splash(on));
        return;
    }
    let path = lituus_wallpaper::hyprpaper_conf(&state.hypr_dir());
    let env = state.env();
    let wait = weak.is_some();
    let running = state.status.running == Some(Program::Hyprpaper);
    let work = move || -> Result<(), String> {
        let saved = |e: std::io::Error| format!("hyprpaper.conf couldn't be saved: {e}.");
        // One that can't be read isn't taken for an empty one and written over.
        let old = lituus_fs::read_or_empty(&path).map_err(saved)?;
        let mut text = lituus_wallpaper::hyprpaper_with_splash(&old, on);
        if !text.contains(MARK) {
            text = format!("{MARK}\n{text}");
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(saved)?;
        }
        lituus_fs::write_atomic(&path, text).map_err(saved)?;
        if !running {
            return Ok(());
        }
        let _ = lituus_wallpaper::stop(&env, Program::Hyprpaper);
        if wait {
            std::thread::sleep(Duration::from_millis(300));
        }
        lituus_wallpaper::start(&env, Program::Hyprpaper).map_err(|e| format!("Couldn't start hyprpaper again: {e}."))
    };
    run(weak, state, work, None);
}

/// A slideshow setting changed: hyprpaper's is written and started again; Lituus's own takes it
/// from its next picture. With hyprpaper and the favourites, Lituus's own shows the next one now,
/// which also ends hyprpaper's (a monitor told a picture stops its slideshow).
fn slideshow_changed(weak: Option<&slint::Weak<MainWindow>>, state: &mut State) {
    if state.settings.slideshow && state.program() == Some(Program::Hyprpaper) {
        if !state.shows_favourites() {
            hyprpaper_slideshow(weak, state);
        } else if let Some(weak) = weak {
            next(weak, state);
        }
    }
}

/// hyprpaper.conf with the blocks set, and Lituus's mark at the top, written whole or not at all
/// (so hyprpaper never reads half of it, and a full disk doesn't leave it empty).
fn write_conf(path: &Path, entries: &[HyprpaperEntry]) -> std::io::Result<()> {
    // One that can't be read isn't taken for an empty one and written over.
    let old = lituus_fs::read_or_empty(path)?;
    let mut text = lituus_wallpaper::hyprpaper_conf_text(&old, entries);
    if !text.contains(MARK) {
        text = format!("{MARK}\n{text}");
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    lituus_fs::write_atomic(path, text)
}

/// Where the user's hyprpaper.conf is kept before Lituus first writes it: hyprpaper.conf.bak, or
/// .bak.1 and on when that's taken (by an earlier takeover's copy, or the user's own), as Set up…
/// does with Hyprland's config.
fn backup_path(conf: &Path) -> PathBuf {
    (0u32..)
        .map(|n| conf.with_extension(if n == 0 { "conf.bak".to_owned() } else { format!("conf.bak.{n}") }))
        .find(|p| !p.exists())
        .expect("a free name")
}

/// The user's hyprpaper.conf kept as `backup_path`, before Lituus writes its first blocks.
fn take_over(state: &State) -> Result<(), String> {
    let path = lituus_wallpaper::hyprpaper_conf(&state.hypr_dir());
    let backup = backup_path(&path);
    let kept = |e: std::io::Error| {
        format!("hyprpaper.conf couldn't be kept as {}: {e}.", backup.file_name().unwrap_or_default().display())
    };
    std::fs::copy(&path, &backup).map_err(kept)?;
    let text = std::fs::read_to_string(&path).map_err(kept)?;
    lituus_fs::write_atomic(&path, format!("{MARK}\n{text}"))
        .map_err(|e| format!("hyprpaper.conf couldn't be saved: {e}."))
}

fn save(state: &mut State, key: &str, value: impl Into<toml_edit::Value>) {
    if let Err(e) = config::set(&state.config_path(), "wallpaper", key, value) {
        state.message = Some(format!("Couldn't save the setting: {e}."));
    }
}

// ---- the page ----------------------------------------------------------------------------------

fn s(text: impl AsRef<str>) -> SharedString {
    SharedString::from(text.as_ref())
}

fn strings(items: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items.into_iter().map(SharedString::from).collect::<Vec<_>>()))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// "DP-3", "DP-3 and DP-4", "DP-3, DP-4 and DP-5".
fn names(list: &[String]) -> String {
    match list {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn fill_label(fill: Fill) -> &'static str {
    match fill {
        Fill::Cover => "Fill the screen",
        Fill::Contain => "Fit inside",
        Fill::Stretch => "Stretch",
        Fill::Center => "Centre",
        Fill::Tile => "Tile",
    }
}

fn fill_note(fill: Fill) -> &'static str {
    match fill {
        Fill::Cover => "Crops what doesn't fit",
        Fill::Contain => "Bars where it doesn't fit",
        Fill::Stretch => "Its proportions change",
        Fill::Center => "As it is, in the middle",
        Fill::Tile => "Repeated over the screen",
    }
}

fn transition_label(t: &str) -> String {
    match t {
        "none" => "None".into(),
        "simple" => "Cross-fade, quick".into(),
        "fade" => "Fade".into(),
        "left" => "From the left".into(),
        "right" => "From the right".into(),
        "top" => "From the top".into(),
        "bottom" => "From the bottom".into(),
        "wipe" => "Wipe".into(),
        "wave" => "Wave".into(),
        "grow" => "Grow from the middle".into(),
        "center" => "Grow from the centre".into(),
        "outer" => "Shrink to the middle".into(),
        _ => "A different one each time".into(),
    }
}

/// The keys that work on the page.
pub fn keys(state: &State) -> Vec<Hint> {
    if state.program().is_some() { vec![Hint::new("/", "Search pictures")] } else { Vec::new() }
}

pub fn status(state: &State) -> String {
    state.program().map(|p| p.name().to_owned()).unwrap_or_default()
}

/// A picture's tile: where it's shown, or its size; its star; greyed when hyprpaper can't show it.
fn picture_tile(state: &State, path: &Path, name: &str, favourites: &[PathBuf]) -> WallpaperTile {
    let on: Vec<String> = state.current.iter().filter(|(_, c)| c == path).map(|(m, _)| m.clone()).collect();
    let size = state.sizes.get(path).map(|(w, h)| format!("{w} × {h}")).unwrap_or_default();
    let gif = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    WallpaperTile {
        id: s(path.display().to_string()),
        folder: false,
        name: s(name),
        sub: s(if on.is_empty() { size } else { format!("On {}", names(&on)) }),
        accent: !on.is_empty(),
        picture: thumb(path),
        gif,
        off: gif && state.program() == Some(Program::Hyprpaper),
        favourite: favourites.iter().any(|f| f == path),
        ..Default::default()
    }
}

pub fn view(state: &State) -> WallpaperView {
    let mut v = WallpaperView::default();
    let home = state.home();
    if !state.read {
        v.state = s("loading");
        v.empty_title = s("Looking for awww and hyprpaper…");
        return v;
    }
    let Some(program) = state.program() else {
        if state.status.installed.is_empty() {
            v.state = s("none-installed");
            v.empty_title = s("No wallpaper program");
            v.empty_text =
                s("Lituus sets wallpapers with awww or hyprpaper. Install one of them from your distribution.");
        } else {
            let p = if state.status.installed.contains(&Program::Awww) { Program::Awww } else { Program::Hyprpaper };
            v.state = s("not-running");
            v.empty_title = s(format!("{} isn't running", p.name()));
            v.empty_text = s(format!(
                "Start it now, and add this line to your Hyprland config so it starts with Hyprland{}.",
                if state.status.installed.len() > 1 { " (or hyprpaper's, if you'd rather)" } else { "" }
            ));
            v.empty_command = s(lituus_wallpaper::autostart_line(p, state.lua));
            v.empty_action = s(format!("Start {}", p.name()));
        }
        return v;
    };
    v.state = s("list");
    v.sub = s(format!(
        "{}{} · {}",
        program.name(),
        if state.status.version.is_empty() { String::new() } else { format!(" {}", state.status.version) },
        match program {
            Program::Awww => "shows the last pictures again when it starts",
            Program::Hyprpaper => "Lituus keeps hyprpaper.conf up to date",
        }
    ));
    // The hero: the monitors where they are, each with its picture.
    let shown = |name: &str| state.current.iter().find(|(m, _)| m == name).map(|(_, p)| p.clone());
    let (min_x, min_y) =
        (state.monitors.iter().map(|m| m.x).min().unwrap_or(0), state.monitors.iter().map(|m| m.y).min().unwrap_or(0));
    let max_x = state.monitors.iter().map(|m| m.x + m.width as i32).max().unwrap_or(1);
    let max_y = state.monitors.iter().map(|m| m.y + m.height as i32).max().unwrap_or(1);
    let (span_x, span_y) = ((max_x - min_x).max(1) as f32, (max_y - min_y).max(1) as f32);
    let targets = state.targets();
    let mut monitors: Vec<WallpaperMonitor> = state
        .monitors
        .iter()
        .map(|m| {
            let file = shown(&m.name);
            WallpaperMonitor {
                name: s(&m.name),
                model: s(&m.model),
                file: s(file
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "No picture".into())),
                x: (m.x - min_x) as f32 / span_x,
                y: (m.y - min_y) as f32 / span_y,
                w: m.width as f32 / span_x,
                h: m.height as f32 / span_y,
                picture: file.as_deref().map(hero_thumb).unwrap_or_default(),
                target: targets.is_empty() || targets.contains(&m.name),
            }
        })
        .collect();
    // Without Hyprland's monitors (another compositor), the program's own list.
    if monitors.is_empty() {
        let n = state.current.len().max(1) as f32;
        monitors = state
            .current
            .iter()
            .enumerate()
            .map(|(i, (name, path))| WallpaperMonitor {
                name: s(name),
                file: s(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                x: i as f32 / n,
                w: 1.0 / n,
                h: 1.0,
                picture: hero_thumb(path),
                target: true,
                ..Default::default()
            })
            .collect();
    }
    v.aspect = if state.monitors.is_empty() { 16.0 / 9.0 * state.current.len().max(1) as f32 } else { span_x / span_y };
    v.monitors = ModelRc::new(VecModel::from(monitors));
    // The folder.
    let dir = state.folder_path();
    v.folder = s(shorten(&dir, &home));
    let mut recent: Vec<String> = state.settings.recent.clone();
    if let Some(parent) = dir.parent().filter(|p| p.starts_with(&home) && *p != home.as_path()) {
        recent.insert(0, shorten(parent, &home));
    }
    recent.retain(|r| expand(r, &home) != dir);
    recent.dedup();
    recent.truncate(6);
    v.recent = strings(recent);
    v.subfolders = state.settings.subfolders;
    v.query = s(&state.query);
    v.sorts = strings(["Newest first".to_owned(), "By name".to_owned()]);
    v.sort = i32::from(state.settings.sort == "name");
    let q = state.query.trim().to_lowercase();
    // The favourites first, from any folder (D-80); the search finds them too.
    let favourites = state.favourite_paths();
    let favourite_tiles: Vec<WallpaperTile> = favourites
        .iter()
        .filter_map(|p| Some((p, p.file_name()?.to_string_lossy().into_owned())))
        .filter(|(_, name)| q.is_empty() || name.to_lowercase().contains(&q))
        .map(|(p, name)| picture_tile(state, p, &name, &favourites))
        .collect();
    v.favourites_count = s(if favourite_tiles.is_empty() {
        String::new()
    } else {
        format!("{} · from any folder", plural(favourite_tiles.len(), "picture", "pictures"))
    });
    v.favourites = ModelRc::new(VecModel::from(favourite_tiles));
    let mut tiles = Vec::new();
    if let Some(f) = &state.folder {
        for sub in f.subfolders.iter().filter(|sub| q.is_empty() || sub.name.to_lowercase().contains(&q)) {
            tiles.push(WallpaperTile {
                id: s(sub.path.display().to_string()),
                folder: true,
                name: s(&sub.name),
                sub: s(plural(sub.count, "picture", "pictures")),
                pictures: ModelRc::new(VecModel::from(sub.first.iter().map(|p| thumb(p)).collect::<Vec<_>>())),
                ..Default::default()
            });
        }
        let mut pictures: Vec<&lituus_wallpaper::Picture> =
            f.pictures.iter().filter(|p| q.is_empty() || p.name.to_lowercase().contains(&q)).collect();
        if state.settings.sort != "name" {
            pictures.sort_by_key(|p| std::cmp::Reverse(p.modified));
        }
        for p in pictures {
            tiles.push(picture_tile(state, &p.path, &p.name, &favourites));
        }
        v.count = s(format!(
            "{}{}",
            plural(f.pictures.len(), "picture", "pictures"),
            if f.subfolders.is_empty() {
                String::new()
            } else {
                format!(" · {}", plural(f.subfolders.len(), "folder", "folders"))
            }
        ));
        if f.pictures.is_empty() && f.subfolders.is_empty() {
            v.empty_folder = s(if f.others > 0 {
                format!("No pictures here: {} that awww and hyprpaper can't show.", plural(f.others, "file", "files"))
            } else {
                "No pictures here.".into()
            });
        } else if tiles.is_empty() {
            v.empty_folder = s("No picture matches the search.");
        }
    } else {
        v.empty_folder = s(format!("{} can't be read.", shorten(&dir, &home)));
    }
    v.tiles = ModelRc::new(VecModel::from(tiles));
    // The settings.
    v.targets = strings(
        std::iter::once("All monitors".to_owned()).chain(
            state
                .monitors
                .iter()
                .map(|m| if m.model.is_empty() { m.name.clone() } else { format!("{} · {}", m.name, m.model) }),
        ),
    );
    v.target = state.target as i32;
    // Several picked: they're one more option, and selected.
    if !state.picked.is_empty() {
        use slint::Model;
        let mut list: Vec<SharedString> = v.targets.iter().collect();
        list.push(s(names(&state.picked)));
        v.target = (list.len() - 1) as i32;
        v.targets = ModelRc::new(VecModel::from(list));
    }
    let picked = state.targets();
    v.set_label =
        s(if picked.is_empty() { "Set on all monitors".to_owned() } else { format!("Set on {}", names(&picked)) });
    let fills = program.fills();
    v.fills = strings(fills.iter().map(|f| fill_label(*f).to_owned()));
    let fill = state.fill();
    v.fill = fills.iter().position(|f| *f == fill).unwrap_or(0) as i32;
    v.fill_note = s(fill_note(fill));
    v.awww = program == Program::Awww;
    v.bar_shown = program == Program::Awww;
    v.bar_enabled = matches!(fill, Fill::Contain | Fill::Center);
    v.bar_colour = s(&state.settings.bar_colour);
    v.transitions = strings(TRANSITIONS.iter().map(|t| transition_label(t)));
    v.transition = TRANSITIONS.iter().position(|t| *t == state.settings.transition).unwrap_or(2) as i32;
    v.duration = state.settings.duration as f32;
    v.duration_text = s(format!("{:.1} s", state.settings.duration));
    v.programs = strings(state.status.installed.iter().map(|p| p.name().to_owned()));
    v.program_details = strings(state.status.installed.iter().map(|p| {
        if Some(*p) == state.status.running {
            format!(
                "Running{}",
                if state.status.version.is_empty() { String::new() } else { format!(" · {}", state.status.version) }
            )
        } else {
            "Installed, not running".into()
        }
    }));
    v.program = state.status.installed.iter().position(|p| Some(*p) == state.status.running).unwrap_or(0) as i32;
    v.slideshow = state.settings.slideshow;
    v.slideshow_note = s(match program {
        Program::Hyprpaper if !state.shows_favourites() => "hyprpaper does it by itself, also when Lituus is closed",
        _ => "Lituus has to run in the background",
    });
    v.slideshow_from = i32::from(!state.shows_favourites());
    v.slideshow_folder = s(shorten(&state.slideshow_dir(), &home));
    v.everys = strings(EVERY.iter().map(|m| match m {
        1440 => "1 day".to_owned(),
        60 => "1 hour".to_owned(),
        m if m % 60 == 0 => format!("{} hours", m / 60),
        m => format!("{m} minutes"),
    }));
    v.every = EVERY.iter().position(|m| *m == state.settings.every).unwrap_or(3) as i32;
    v.orders = strings(["Shuffle".to_owned(), "In order".to_owned()]);
    v.order = i32::from(state.settings.order == "in-order");
    v.after = s(&state.settings.after);
    v.after_note = s(if program == Program::Hyprpaper && state.settings.slideshow {
        "{file} is the picture. Not for hyprpaper's slideshow, which changes them by itself"
    } else {
        "{file} is the picture"
    });
    v.message = s(state.message.clone().unwrap_or_default());
    v.takeover = state.takeover.is_some();
    if v.takeover {
        let backup = backup_path(&lituus_wallpaper::hyprpaper_conf(&state.hypr_dir()));
        v.takeover_backup = s(backup.file_name().unwrap_or_default().to_string_lossy());
    }
    v.hyprpaper = state.program() == Some(Program::Hyprpaper);
    v.splash = v.hyprpaper
        && lituus_wallpaper::hyprpaper_splash(
            &std::fs::read_to_string(lituus_wallpaper::hyprpaper_conf(&state.hypr_dir())).unwrap_or_default(),
        );
    v
}

/// The page, while it's open.
pub fn render(window: &MainWindow, state: &State) {
    PAGE_OPEN.set(true);
    // A new model each time: kept as one (as the Input pages do), its rows' thumbnails and
    // lines didn't show their changes in the running app.
    window.set_wallpaper(view(state));
}

/// Another page is open: if this one was, its thumbnails go, with the model that holds them too.
/// Opening it again takes them from the cache on disk.
pub fn left(window: &MainWindow) {
    if PAGE_OPEN.replace(false) {
        THUMBS.with(|t| t.borrow_mut().clear());
        HERO_THUMBS.with(|t| t.borrow_mut().clear());
        window.set_wallpaper(WallpaperView::default());
    }
}

pub fn act(weak: &slint::Weak<MainWindow>, state: &mut State, verb: &str, arg: &str, value: f32) {
    act_with(Some(weak), state, verb, arg, value);
}

fn act_with(weak: Option<&slint::Weak<MainWindow>>, state: &mut State, verb: &str, arg: &str, value: f32) {
    let index = value.max(0.0) as usize;
    match verb {
        "splash" => {
            let on = !lituus_wallpaper::hyprpaper_splash(
                &std::fs::read_to_string(lituus_wallpaper::hyprpaper_conf(&state.hypr_dir())).unwrap_or_default(),
            );
            hyprpaper_splash(weak, state, on);
        }
        "set"
            if state.program() == Some(Program::Hyprpaper)
                && Path::new(arg).extension().is_some_and(|e| e.eq_ignore_ascii_case("gif")) =>
        {
            state.message = Some(no_gifs(state));
        }
        "set" => {
            let path = PathBuf::from(arg);
            let set = set_for(state, path);
            set_picture(weak, state, vec![set], true);
        }
        "random" => {
            let hyprpaper = state.program() == Some(Program::Hyprpaper);
            let pictures: Vec<PathBuf> = state
                .folder
                .iter()
                .flat_map(|f| f.pictures.iter())
                // Not one that a click would be refused: a GIF, or a path hyprpaper.conf can't hold.
                .filter(|p| {
                    !hyprpaper
                        || (!p.gif() && lituus_wallpaper::hyprpaper_unwritable(&p.path.display().to_string()).is_none())
                })
                .map(|p| p.path.clone())
                .collect();
            if pictures.is_empty() && hyprpaper && state.folder.iter().any(|f| f.pictures.iter().any(|p| p.gif())) {
                state.message = Some(no_gifs(state));
            } else if !pictures.is_empty() {
                // Not the one shown now, if there's another.
                let now: Vec<&PathBuf> = state.current.iter().map(|(_, p)| p).collect();
                let others: Vec<&PathBuf> = pictures.iter().filter(|p| !now.contains(p)).collect();
                let pool = if others.is_empty() { pictures.iter().collect() } else { others };
                let seed =
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
                let set = set_for(state, pool[seed as usize % pool.len()].clone());
                set_picture(weak, state, vec![set], true);
            }
        }
        "folder" => {
            let dir = expand(arg, &state.home());
            let old = shorten(&state.folder_path(), &state.home());
            let shown = shorten(&dir, &state.home());
            state.settings.folder = shown.clone();
            let mut recent: Vec<String> =
                std::iter::once(old).chain(state.settings.recent.clone()).filter(|r| *r != shown).collect();
            recent.dedup();
            recent.truncate(6);
            state.settings.recent = recent.clone();
            state.query.clear();
            save(state, "folder", shown);
            let _ = config::set_list(&state.config_path(), "wallpaper", "recent", &recent);
            load_folder(weak, state);
            if state.settings.slideshow_folder.is_empty() && !state.shows_favourites() {
                slideshow_changed(weak, state);
            }
        }
        "choose-folder" => {
            if let Some(weak) = weak {
                choose_folder(weak.clone(), state.folder_path(), "folder");
            }
        }
        "subfolders" => {
            state.settings.subfolders = !state.settings.subfolders;
            save(state, "subfolders", state.settings.subfolders);
            load_folder(weak, state);
            slideshow_changed(weak, state);
        }
        "query" => state.query = arg.to_owned(),
        "sort" => {
            state.settings.sort = if index == 1 { "name".into() } else { "newest".into() };
            save(state, "sort", state.settings.sort.clone());
        }
        "target" => {
            state.target = index.min(state.monitors.len());
            state.picked.clear();
        }
        // Shift+click or Ctrl+click on a monitor in the hero: it joins the ones a click sets, or
        // leaves them. All of them is "All monitors" again, one is that monitor.
        "target-add" => {
            let Some(name) = index.checked_sub(1).and_then(|i| state.monitors.get(i)).map(|m| m.name.clone()) else {
                return;
            };
            if state.picked.is_empty() {
                state.picked = state.targets();
            }
            if let Some(at) = state.picked.iter().position(|p| *p == name) {
                state.picked.remove(at);
            } else {
                state.picked.push(name);
            }
            let names: Vec<&String> = state.monitors.iter().map(|m| &m.name).collect();
            state.picked.sort_by_key(|p| names.iter().position(|n| *n == p));
            match state.picked.as_slice() {
                [] => state.target = 0,
                [one] => {
                    state.target = names.iter().position(|n| *n == one).map_or(0, |i| i + 1);
                    state.picked.clear();
                }
                many if many.len() == names.len() => {
                    state.target = 0;
                    state.picked.clear();
                }
                _ => {}
            }
        }
        "fill" => {
            if let Some(fill) = state.program().and_then(|p| p.fills().get(index).copied()) {
                state.settings.fill = fill.id().into();
                save(state, "fill", fill.id());
                // The pictures shown take it at once.
                reapply(weak, state);
            }
        }
        "bar" => {
            let colour: String =
                arg.trim().trim_start_matches('#').chars().filter(char::is_ascii_hexdigit).take(6).collect();
            if colour.len() == 6 {
                state.settings.bar_colour = colour.clone();
                save(state, "bar_colour", colour);
                reapply(weak, state);
            }
        }
        "transition" => {
            if let Some(t) = TRANSITIONS.get(index) {
                state.settings.transition = (*t).into();
                save(state, "transition", *t);
            }
        }
        "duration" => {
            state.settings.duration = (f64::from(value) * 10.0).round() / 10.0;
            save(state, "duration", state.settings.duration);
        }
        "slideshow" => {
            state.settings.slideshow = !state.settings.slideshow;
            save(state, "slideshow", state.settings.slideshow);
            state.last_change = Some(Instant::now());
            if state.program() == Some(Program::Hyprpaper) {
                if state.settings.slideshow {
                    slideshow_changed(weak, state);
                } else {
                    // Each monitor keeps the picture it shows now.
                    let sets = state
                        .current
                        .clone()
                        .into_iter()
                        .map(|(m, path)| Set { monitors: vec![m], transition: String::new(), ..set_for(state, path) })
                        .collect();
                    set_picture(weak, state, sets, false);
                }
            }
        }
        // The star on a picture (D-80).
        "favourite" => {
            let home = state.home();
            let path = shorten(&expand(arg, &home), &home);
            let mut favourites = state.settings.favourites.clone();
            if let Some(at) = favourites.iter().position(|f| expand(f, &home) == expand(&path, &home)) {
                favourites.remove(at);
            } else {
                favourites.push(path);
            }
            state.settings.favourites = favourites.clone();
            if let Err(e) = config::set_list(&state.config_path(), "wallpaper", "favourites", &favourites) {
                state.message = Some(format!("Couldn't save the setting: {e}."));
            }
        }
        // The slideshow goes through the favourites (0) or a folder (1), first the grid's (D-87).
        "slideshow-from" => {
            state.settings.slideshow_from = if index == 0 { "favourites" } else { "folder" }.into();
            save(state, "slideshow_from", state.settings.slideshow_from.clone());
            if index == 1 && state.settings.slideshow_folder.is_empty() {
                state.settings.slideshow_folder = shorten(&state.folder_path(), &state.home());
                save(state, "slideshow_folder", state.settings.slideshow_folder.clone());
            }
            slideshow_changed(weak, state);
        }
        "slideshow-folder" => {
            let home = state.home();
            state.settings.slideshow_folder = shorten(&expand(arg, &home), &home);
            save(state, "slideshow_folder", state.settings.slideshow_folder.clone());
            slideshow_changed(weak, state);
        }
        "choose-slideshow-folder" => {
            if let Some(weak) = weak {
                choose_folder(weak.clone(), state.slideshow_dir(), "slideshow-folder");
            }
        }
        "every" => {
            if let Some(every) = EVERY.get(index) {
                state.settings.every = *every;
                save(state, "every", i64::from(*every));
                slideshow_changed(weak, state);
            }
        }
        "order" => {
            state.settings.order = if index == 1 { "in-order".into() } else { "shuffle".into() };
            save(state, "order", state.settings.order.clone());
            slideshow_changed(weak, state);
        }
        "after" => {
            state.settings.after = arg.trim().to_owned();
            save(state, "after", state.settings.after.clone());
        }
        "program" => {
            if let Some(p) = state.status.installed.get(index).copied() {
                switch(weak, state, p);
            }
        }
        "start" => {
            let p = if state.status.installed.contains(&Program::Awww) { Program::Awww } else { Program::Hyprpaper };
            let env = state.env();
            match lituus_wallpaper::start(&env, p) {
                Ok(()) => {
                    if let Some(weak) = weak {
                        refresh_soon(weak);
                    }
                }
                Err(e) => state.message = Some(format!("Couldn't start {}: {e}.", p.name())),
            }
        }
        "takeover-yes" => {
            if let Some(pending) = state.takeover.take() {
                match (take_over(state), pending) {
                    (Ok(()), Pending::Pictures(sets, after)) => set_picture(weak, state, sets, after),
                    (Ok(()), Pending::Slideshow) => hyprpaper_slideshow(weak, state),
                    (Ok(()), Pending::Splash(on)) => hyprpaper_splash(weak, state, on),
                    (Err(e), _) => state.message = Some(e),
                }
            }
        }
        "takeover-no" => {
            // The slideshow needs the file; without it, it stays off.
            let pending = state.takeover.take();
            if pending == Some(Pending::Slideshow) {
                state.settings.slideshow = false;
                save(state, "slideshow", false);
            }
        }
        _ => {}
    }
}

/// Why a GIF isn't set with hyprpaper, and what shows one: awww, chosen under Program if it's
/// installed (the menu lists only those).
fn no_gifs(state: &State) -> String {
    if state.status.installed.contains(&Program::Awww) {
        "hyprpaper doesn't show GIFs: choose awww under Program for pictures that move.".into()
    } else {
        "hyprpaper doesn't show GIFs: install awww for pictures that move.".into()
    }
}

/// The pictures shown, set again (a new fill or bar colour), each on its monitor.
fn reapply(weak: Option<&slint::Weak<MainWindow>>, state: &mut State) {
    if state.settings.slideshow && state.program() == Some(Program::Hyprpaper) {
        return hyprpaper_slideshow(weak, state);
    }
    let sets: Vec<Set> = state
        .current
        .clone()
        .into_iter()
        .filter(|(m, _)| state.monitors.is_empty() || state.monitors.iter().any(|x| x.name == *m))
        .map(|(m, path)| Set { monitors: vec![m], transition: String::new(), ..set_for(state, path) })
        .collect();
    set_picture(weak, state, sets, false);
}

/// Stops the program running and starts `to`, then shows the same pictures with it.
fn switch(weak: Option<&slint::Weak<MainWindow>>, state: &mut State, to: Program) {
    if state.switching {
        state.switch_after = Some(to);
        return;
    }
    if state.program() == Some(to) {
        return;
    }
    let env = state.env();
    let from = state.program();
    let current = state.current.clone();
    let monitors: Vec<String> = state.monitors.iter().map(|m| m.name.clone()).collect();
    let fill = state.fill();
    let Some(weak) = weak.cloned() else { return };
    state.switching = true;
    // On the writer's lane: nothing else is set or written while the daemons are stopped and
    // started.
    queue(state, move |_| {
        if let Some(from) = from {
            let _ = lituus_wallpaper::stop(&env, from);
        }
        let started = lituus_wallpaper::start(&env, to);
        // Give it a moment to come up, then the same pictures.
        for _ in 0..30 {
            if lituus_wallpaper::status(&env).running == Some(to) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        for (monitor, path) in current {
            let set = Set {
                path,
                monitors: vec![monitor],
                fill,
                transition: String::new(),
                duration: 0.0,
                fps: 0,
                bar_colour: String::new(),
            };
            let _ = lituus_wallpaper::set(&env, to, &set, &monitors);
        }
        let w = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| {
            let started = started.map_err(|e| format!("Couldn't start {}: {e}.", to.name()));
            let weak = w.clone();
            update(&w, move |app| {
                let state = &mut app.wallpapers;
                state.message = started.as_ref().err().cloned();
                state.switching = false;
                if started.is_ok() {
                    // Known running now, so a choice of the same one meanwhile does nothing.
                    state.status.running = Some(to);
                    switched(Some(&weak), state, to);
                }
                if let Some(next) = state.switch_after.take() {
                    switch(Some(&weak), state, next);
                }
            })
        });
        refresh(&weak);
    });
}

/// Switched to `to`, with the slideshow on: Lituus's own (awww's) stops with awww, so hyprpaper's
/// takes over, written to hyprpaper.conf (hyprpaper is started again to read it).
fn switched(weak: Option<&slint::Weak<MainWindow>>, state: &mut State, to: Program) {
    if to == Program::Hyprpaper && state.settings.slideshow {
        hyprpaper_slideshow(weak, state);
    }
}

/// Reads the programs again in a moment (one just started).
fn refresh_soon(weak: &slint::Weak<MainWindow>) {
    let weak = weak.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(800));
        refresh(&weak);
    });
}

/// The desktop's folder dialog, then that folder: the grid's ("folder") or the slideshow's
/// ("slideshow-folder").
fn choose_folder(weak: slint::Weak<MainWindow>, from: PathBuf, verb: &'static str) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a tokio runtime");
        let title = if verb == "folder" { "Choose a folder of pictures" } else { "Choose the slideshow's folder" };
        let chosen = runtime.block_on(crate::portal::choose_folder(title, Some(&from)));
        let w = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| {
            update(&w, |app| match chosen {
                Ok(Some(dir)) => act(&w, &mut app.wallpapers, verb, &dir.display().to_string(), 0.0),
                Ok(None) => {}
                Err(e) => app.wallpapers.message = Some(format!("{e}.")),
            })
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lituus-wallpaper-page-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A home with pictures, stand-ins for the programs, and a state for the page.
    fn state_in(name: &str, program: Option<Program>) -> (State, PathBuf) {
        let d = tmp(name);
        let home = d.join("home");
        std::fs::create_dir_all(home.join("Pictures/Wallpapers/Nature")).unwrap();
        for (file, size) in [("alps.png", 64), ("fjord.png", 48), ("Nature/forest.png", 32)] {
            image::RgbImage::from_pixel(size, size * 9 / 16, image::Rgb([20, 80, 160]))
                .save(home.join("Pictures/Wallpapers").join(file))
                .unwrap();
        }
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = |cmd: &str, body: &str| stand_in(&d, cmd, body);
        let alps = home.join("Pictures/Wallpapers/alps.png");
        if program == Some(Program::Awww) {
            script(
                "awww",
                &format!(
                    "case \"$1\" in --version) echo 'awww 0.12.1';; query) echo '{{\"\": [{{\"name\": \"DP-3\", \"displaying\": {{\"image\": \"{}\"}}}}]}}';; esac",
                    alps.display()
                ),
            );
        }
        if program == Some(Program::Hyprpaper) {
            script("hyprpaper", "echo 'hyprpaper v0.8.5'");
            script("hyprctl", "");
            std::fs::create_dir_all(d.join("run/hypr/sig")).unwrap();
            std::fs::write(d.join("run/hypr/sig/.hyprpaper.sock"), "").unwrap();
        }
        let env = Env { path: vec![bin], runtime_dir: Some(d.join("run")), signature: Some("sig".into()) };
        let mut state = State {
            env: Some(env.clone()),
            config_path: Some(d.join("config.toml")),
            hypr_dir: Some(d.join("hypr")),
            home: Some(home),
            ..Default::default()
        };
        let mut r = read(&env);
        r.monitors = vec![
            Monitor {
                name: "DP-3".into(),
                model: "Odyssey G61SH".into(),
                width: 2560,
                height: 1440,
                refresh: 239.76,
                ..Default::default()
            },
            Monitor {
                name: "DP-5".into(),
                model: "Odyssey G81SF".into(),
                x: 2560,
                width: 3840,
                height: 2160,
                refresh: 60.0,
                ..Default::default()
            },
        ];
        loaded(&mut state, r);
        state.folder = lituus_wallpaper::read_folder(&state.folder_path(), false).ok();
        (state, d)
    }

    fn calls(d: &Path) -> Vec<String> {
        std::fs::read_to_string(d.join("calls")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    #[test]
    fn the_page_with_awww() {
        use slint::Model;
        let (mut state, d) = state_in("awww", Some(Program::Awww));
        let v = view(&state);
        assert_eq!(v.state, "list");
        assert_eq!(v.sub, "awww 0.12.1 · shows the last pictures again when it starts");
        assert_eq!(v.folder, "~/Pictures/Wallpapers");
        assert_eq!(v.count, "2 pictures · 1 folder");
        let tiles: Vec<(String, String)> = v.tiles.iter().map(|t| (t.name.to_string(), t.sub.to_string())).collect();
        assert_eq!(tiles[0], ("Nature".to_owned(), "1 picture".to_owned()));
        assert!(tiles.contains(&("alps.png".to_owned(), "On DP-3".to_owned())), "{tiles:?}");
        let m = v.monitors.row_data(1).unwrap();
        assert_eq!((m.name.as_str(), m.file.as_str()), ("DP-5", "No picture"));
        assert!((m.x - 0.4).abs() < 0.01 && (m.w - 0.6).abs() < 0.01, "{} {}", m.x, m.w);
        // A click on DP-5 alone, with awww's transition at that monitor's refresh rate.
        act_with(None, &mut state, "target", "", 2.0);
        let fjord = state.folder_path().join("fjord.png");
        act_with(None, &mut state, "set", &fjord.display().to_string(), 0.0);
        assert!(
            calls(&d).iter().any(|c| c
                == &format!("awww img {} --outputs DP-5 --resize crop --transition-type fade --transition-duration 1.5 --transition-fps 60", fjord.display())),
            "{:?}",
            calls(&d)
        );
        // Shift+click picks several monitors: they're one option, and the tiles say so.
        state.monitors.push(Monitor {
            name: "HDMI-A-2".into(),
            x: 6400,
            width: 1920,
            height: 1080,
            ..Default::default()
        });
        act_with(None, &mut state, "target-add", "", 3.0);
        let v = view(&state);
        assert_eq!(v.set_label, "Set on DP-5 and HDMI-A-2");
        assert_eq!(v.targets.row_data(v.target as usize).unwrap(), "DP-5 and HDMI-A-2");
        assert_eq!(state.targets(), ["DP-5", "HDMI-A-2"]);
        // All three picked is All monitors again; one taken away leaves two, a plain click one.
        act_with(None, &mut state, "target-add", "", 1.0);
        assert_eq!((state.target, view(&state).set_label.as_str()), (0, "Set on all monitors"));
        act_with(None, &mut state, "target", "", 2.0);
        assert!(state.picked.is_empty() && state.targets() == ["DP-5"]);
        act_with(None, &mut state, "target-add", "", 2.0);
        assert_eq!(view(&state).set_label, "Set on all monitors");
        state.monitors.pop();
        // Settings go to config.toml.
        act_with(None, &mut state, "transition", "", 7.0);
        act_with(None, &mut state, "subfolders", "", 0.0);
        let saved = config::load(&state.config_path()).wallpaper;
        assert_eq!((saved.transition.as_str(), saved.subfolders), ("wipe", true));
        assert_eq!(view(&state).count, "3 pictures");
        clean(&d);
    }

    /// With hyprpaper, hyprpaper.conf is written too; one that was there already is kept as
    /// hyprpaper.conf.bak, after asking.
    #[test]
    fn hyprpaper_and_its_config() {
        let (mut state, d) = state_in("hyprpaper", Some(Program::Hyprpaper));
        let conf = d.join("hypr/hyprpaper.conf");
        std::fs::create_dir_all(d.join("hypr")).unwrap();
        std::fs::write(&conf, "splash = false\nwallpaper {\n    monitor = DP-3\n    path = /old.png\n}\n").unwrap();
        let alps = state.folder_path().join("alps.png");
        act_with(None, &mut state, "set", &alps.display().to_string(), 0.0);
        assert!(view(&state).takeover);
        assert!(calls(&d).iter().all(|c| !c.contains("wallpaper")), "{:?}", calls(&d));
        act_with(None, &mut state, "takeover-yes", "", 0.0);
        let c = calls(&d);
        assert!(c.contains(&format!("hyprctl hyprpaper wallpaper DP-3, {}, cover", alps.display())), "{c:?}");
        assert!(c.contains(&format!("hyprctl hyprpaper wallpaper DP-5, {}, cover", alps.display())), "{c:?}");
        let text = std::fs::read_to_string(&conf).unwrap();
        assert!(text.starts_with(MARK) && text.contains("splash = false"), "{text}");
        assert_eq!(lituus_wallpaper::hyprpaper_entries(&text).len(), 2);
        assert!(std::fs::read_to_string(d.join("hypr/hyprpaper.conf.bak")).unwrap().contains("/old.png"));
        // Asked once.
        act_with(None, &mut state, "set", &alps.display().to_string(), 0.0);
        assert!(state.takeover.is_none());
        // The splash switch writes its line; a GIF isn't set (hyprpaper doesn't show them).
        assert!(view(&state).hyprpaper && !view(&state).splash);
        act_with(None, &mut state, "splash", "", 0.0);
        let text = std::fs::read_to_string(&conf).unwrap();
        assert!(text.contains("splash = true") && !text.contains("splash = false"), "{text}");
        assert!(view(&state).splash);
        act_with(None, &mut state, "set", "/w/rain.gif", 0.0);
        assert!(state.message.as_deref().is_some_and(|m| m.contains("GIF")));
        clean(&d);
    }

    /// The grid says which monitors show a picture, and follows when that changes.
    #[test]
    fn the_grid_follows_the_pictures_shown() {
        use i_slint_backend_testing::ElementHandle;
        use slint::ComponentHandle;
        i_slint_backend_testing::init_no_event_loop();
        let (mut state, d) = state_in("grid", Some(Program::Awww));
        let window = MainWindow::new().unwrap();
        window.set_page("wallpaper".into());
        window.window().set_size(slint::LogicalSize::new(2000.0, 1070.0));
        window.show().unwrap();
        let has = |label: &str| ElementHandle::find_by_accessible_label(&window, label).next().is_some();
        render(&window, &state);
        assert!(has("alps.png, On DP-3"));
        let fjord = state.folder_path().join("fjord.png");
        state.current = vec![("DP-3".into(), fjord)];
        render(&window, &state);
        assert!(has("fjord.png, On DP-3"));
        assert!(!has("alps.png, On DP-3"));
        clean(&d);
    }

    /// A stand-in command in the test's folder, recording its calls.
    /// Removes a test's folder. A stand-in daemon started in the background (hyprpaper after its
    /// config is written) can still be writing its calls there: a few tries, a moment apart
    /// (T-190: "Directory not empty" now and then under load).
    fn clean(d: &Path) {
        for _ in 0..50 {
            match std::fs::remove_dir_all(d) {
                Ok(()) => return,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
            }
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    fn stand_in(d: &Path, command: &str, body: &str) {
        let p = d.join("bin").join(command);
        let text = format!(
            "#!/bin/sh\n[ -n \"$STAND_IN_READY\" ] && exit 0\necho \"{command} $*\" >> {}/calls\n{body}\n",
            d.display()
        );
        std::fs::write(&p, text).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Run once, doing nothing, until it runs: while a test on another thread forks, its child
        // holds this file open for writing for a moment, and running it fails with "Text file
        // busy" (N-10). Once it ran, nothing has it open for writing any more.
        for _ in 0..500 {
            match std::process::Command::new(&p).env("STAND_IN_READY", "1").status() {
                Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(10)),
                _ => return,
            }
        }
    }

    /// Thumbnails are kept only for what the page shows: the folder's, and the pictures shown;
    /// another folder's go, and all of them once the page is left.
    #[test]
    fn thumbnails_only_for_what_the_page_shows() {
        use slint::{ComponentHandle, Model};
        i_slint_backend_testing::init_no_event_loop();
        let (mut state, d) = state_in("thumbs", Some(Program::Awww));
        let dir = state.folder_path();
        let made = |paths: &[PathBuf]| {
            let pixels = SharedPixelBuffer::<Rgba8Pixel>::new(2, 2);
            for store in [&THUMBS, &HERO_THUMBS] {
                store.with(|t| {
                    t.borrow_mut().extend(paths.iter().map(|p| (p.clone(), Image::from_rgba8(pixels.clone()))))
                });
            }
        };
        let kept = |store: &'static std::thread::LocalKey<RefCell<HashMap<PathBuf, Image>>>| {
            store.with(|t| t.borrow().keys().cloned().collect::<HashSet<PathBuf>>())
        };
        // alps.png is on DP-3; the slideshow showed fjord.png before.
        let (alps, fjord, forest) = (dir.join("alps.png"), dir.join("fjord.png"), dir.join("Nature/forest.png"));
        made(&[alps.clone(), fjord.clone(), forest.clone()]);
        state.sizes.insert(fjord.clone(), (48, 27));
        forget_unshown(&mut state);
        assert_eq!(kept(&HERO_THUMBS), HashSet::from([alps.clone()]));
        assert_eq!(kept(&THUMBS), HashSet::from([alps.clone(), fjord, forest.clone()]));
        // Another folder: the first one's go, but for the picture shown.
        act_with(None, &mut state, "folder", &dir.join("Nature").display().to_string(), 0.0);
        assert_eq!(kept(&THUMBS), HashSet::from([alps, forest]));
        assert!(state.sizes.is_empty());
        // Leaving the page drops them all, and the page's model that holds them.
        let window = MainWindow::new().unwrap();
        window.set_page("wallpaper".into());
        window.show().unwrap();
        render(&window, &state);
        assert_eq!(window.get_wallpaper().tiles.row_count(), 1);
        window.set_page("wifi".into());
        left(&window);
        assert!(kept(&THUMBS).is_empty() && kept(&HERO_THUMBS).is_empty());
        assert_eq!(window.get_wallpaper().tiles.row_count(), 0);
        clean(&d);
    }

    /// A star makes a picture a favourite: the grid's first part, from any folder, kept in
    /// config.toml; a second star takes it out. The slideshow goes through the favourites or a
    /// folder, first the grid's (D-80, D-87).
    #[test]
    fn favourites_and_what_the_slideshow_goes_through() {
        use slint::Model;
        let (mut state, d) = state_in("favourites", Some(Program::Awww));
        let dir = state.folder_path();
        let (fjord, forest) = (dir.join("fjord.png"), dir.join("Nature/forest.png"));
        act_with(None, &mut state, "favourite", &forest.display().to_string(), 0.0);
        act_with(None, &mut state, "favourite", &fjord.display().to_string(), 0.0);
        let saved = config::load(&state.config_path()).wallpaper;
        assert_eq!(saved.favourites, ["~/Pictures/Wallpapers/Nature/forest.png", "~/Pictures/Wallpapers/fjord.png"]);
        let v = view(&state);
        let favourites: Vec<(String, bool)> = v.favourites.iter().map(|t| (t.name.to_string(), t.favourite)).collect();
        assert_eq!(favourites, [(String::from("forest.png"), true), (String::from("fjord.png"), true)]);
        assert_eq!(v.favourites_count, "2 pictures · from any folder");
        // In the folder's part, fjord.png has its star too.
        assert!(v.tiles.iter().any(|t| t.name == "fjord.png" && t.favourite));
        assert!(v.tiles.iter().any(|t| t.name == "alps.png" && !t.favourite));
        // Starred again: no longer one.
        act_with(None, &mut state, "favourite", &fjord.display().to_string(), 0.0);
        assert_eq!(
            config::load(&state.config_path()).wallpaper.favourites,
            ["~/Pictures/Wallpapers/Nature/forest.png"]
        );
        // The slideshow through the favourites: forest.png, the only one.
        act_with(None, &mut state, "slideshow", "", 0.0);
        act_with(None, &mut state, "slideshow-from", "", 0.0);
        let job = |state: &State| State {
            settings: state.settings.clone(),
            env: state.env.clone(),
            home: state.home.clone(),
            ..Default::default()
        };
        assert_eq!(next_picture(&mut job(&state)).unwrap(), Some(forest.clone()));
        // A folder: first the grid's, then the one chosen.
        act_with(None, &mut state, "slideshow-from", "", 1.0);
        let v = view(&state);
        assert_eq!((v.slideshow_from, v.slideshow_folder.as_str()), (1, "~/Pictures/Wallpapers"));
        act_with(None, &mut state, "slideshow-folder", &dir.join("Nature").display().to_string(), 0.0);
        assert_eq!(config::load(&state.config_path()).wallpaper.slideshow_folder, "~/Pictures/Wallpapers/Nature");
        assert_eq!(next_picture(&mut job(&state)).unwrap(), Some(forest));
        clean(&d);
    }

    /// With hyprpaper, the favourites' slideshow is Lituus's (no folder holds them): due while
    /// hyprpaper runs, each picture set through hyprctl and kept in hyprpaper.conf.
    #[test]
    fn the_favourites_slideshow_with_hyprpaper() {
        let (mut state, d) = state_in("favourites-hyprpaper", Some(Program::Hyprpaper));
        let (alps, forest) = (state.folder_path().join("alps.png"), state.folder_path().join("Nature/forest.png"));
        stand_in(&d, "hyprctl", &format!("case \"$2\" in listactive) echo 'DP-3: {}';; esac", alps.display()));
        act_with(None, &mut state, "favourite", &forest.display().to_string(), 0.0);
        act_with(None, &mut state, "slideshow-from", "", 0.0);
        act_with(None, &mut state, "slideshow", "", 0.0);
        assert!(due(&state, Instant::now() + Duration::from_secs(31 * 60)));
        let mut job = State {
            settings: state.settings.clone(),
            env: state.env.clone(),
            home: state.home.clone(),
            hypr_dir: state.hypr_dir.clone(),
            ..Default::default()
        };
        assert_eq!(next_picture(&mut job).unwrap(), Some(forest.clone()));
        assert!(
            calls(&d).iter().any(|c| c.contains("hyprpaper wallpaper") && c.contains("forest.png")),
            "{:?}",
            calls(&d)
        );
        let conf = std::fs::read_to_string(d.join("hypr/hyprpaper.conf")).unwrap();
        assert!(conf.contains("forest.png"), "{conf}");
        clean(&d);
    }

    #[test]
    fn the_next_picture() {
        let p: Vec<PathBuf> = ["/a.png", "/b.png", "/c.png"].iter().map(PathBuf::from).collect();
        assert_eq!(following(&p, Some(Path::new("/b.png")), false, 0), Some(p[2].clone()));
        assert_eq!(following(&p, Some(Path::new("/c.png")), false, 0), Some(p[0].clone()));
        assert_eq!(following(&p, Some(Path::new("/elsewhere.png")), false, 0), Some(p[0].clone()));
        // Shuffled: never the one shown, unless it's the only one.
        for seed in 0..6 {
            assert_ne!(following(&p, Some(Path::new("/b.png")), true, seed), Some(p[1].clone()));
        }
        assert_eq!(following(&p[..1], Some(Path::new("/a.png")), true, 3), Some(p[0].clone()));
        assert_eq!(following(&[], None, true, 3), None);
    }

    /// With awww, Lituus's slideshow sets the folder's next picture on every monitor, and runs the
    /// command after a change; a click runs it too, and the slideshow waits its time from then.
    #[test]
    fn the_slideshow_with_awww() {
        use slint::Model;
        let (mut state, d) = state_in("show-awww", Some(Program::Awww));
        stand_in(&d, "matugen", "");
        act_with(None, &mut state, "sort", "", 1.0);
        act_with(None, &mut state, "order", "", 1.0);
        act_with(None, &mut state, "every", "", 4.0);
        act_with(None, &mut state, "after", "  matugen image {file} ", 0.0);
        act_with(None, &mut state, "slideshow", "", 0.0);
        let saved = config::load(&state.config_path()).wallpaper;
        assert_eq!(
            (saved.slideshow, saved.every, saved.order.as_str(), saved.after.as_str()),
            (true, 60, "in-order", "matugen image {file}")
        );
        let v = view(&state);
        assert_eq!((v.every, v.order, v.everys.row_data(4).unwrap().as_str()), (4, 1, "1 hour"));
        assert_eq!(v.slideshow_note, "Lituus has to run in the background");
        // Not yet: an hour from the switch.
        let now = Instant::now();
        assert!(!due(&state, now));
        assert!(due(&state, now + Duration::from_secs(3601)));
        // alps.png is shown; in order by name, fjord.png is next.
        let mut job = State { settings: state.settings.clone(), ..Default::default() };
        job.env = state.env.clone();
        job.home = state.home.clone();
        let fjord = state.folder_path().join("fjord.png");
        // The command after it runs apart (`next`), so a slow one doesn't hold the slideshow up.
        assert_eq!(next_picture(&mut job).unwrap(), Some(fjord.clone()));
        let c = calls(&d);
        assert_eq!(
            c.last().unwrap(),
            &format!("awww img {} --resize crop --transition-type fade --transition-duration 1.5", fjord.display())
        );
        // A click runs it with that picture.
        let alps = state.folder_path().join("alps.png");
        act_with(None, &mut state, "set", &alps.display().to_string(), 0.0);
        assert_eq!(calls(&d).last().unwrap(), &format!("matugen image {}", alps.display()));
        assert!(state.last_change.unwrap() > now);
        // A command that fails says so.
        act_with(None, &mut state, "after", "false", 0.0);
        act_with(None, &mut state, "set", &alps.display().to_string(), 0.0);
        assert!(view(&state).message.starts_with("Set, but the command after it failed"), "{}", view(&state).message);
        clean(&d);
    }

    /// hyprpaper has its own slideshow: the folder in hyprpaper.conf, and hyprpaper started again
    /// to read it. A click on a picture ends it.
    #[test]
    fn the_slideshow_with_hyprpaper() {
        use slint::Model;
        let (mut state, d) = state_in("show-hyprpaper", Some(Program::Hyprpaper));
        stand_in(&d, "pkill", "");
        let conf = d.join("hypr/hyprpaper.conf");
        act_with(None, &mut state, "slideshow", "", 0.0);
        let entries = lituus_wallpaper::hyprpaper_entries(&std::fs::read_to_string(&conf).unwrap());
        let folder = state.folder_path().display().to_string();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            (entries[1].monitor.as_str(), entries[1].path.as_str(), entries[1].timeout, entries[1].order.as_str()),
            ("DP-5", folder.as_str(), 1800, "random-shuffle")
        );
        // hyprpaper starts on its own; its call comes when it's up.
        for _ in 0..50 {
            if calls(&d).last().is_some_and(|c| c == "hyprpaper ") {
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        let c = calls(&d);
        assert_eq!(c[c.len() - 2..], ["pkill -x hyprpaper".to_owned(), "hyprpaper ".to_owned()]);
        assert!(!due(&state, Instant::now() + Duration::from_secs(7200)), "hyprpaper does it itself");
        assert_eq!(view(&state).slideshow_note, "hyprpaper does it by itself, also when Lituus is closed");
        // A new order: written and started again.
        act_with(None, &mut state, "order", "", 1.0);
        let entries = lituus_wallpaper::hyprpaper_entries(&std::fs::read_to_string(&conf).unwrap());
        assert_eq!(entries[0].order, "default");
        // A picture on DP-5: the slideshow ends; DP-3 keeps the picture it shows.
        state.current =
            vec![("DP-3".into(), PathBuf::from("/w/now.png")), ("DP-5".into(), PathBuf::from("/w/then.png"))];
        act_with(None, &mut state, "target", "", 2.0);
        let alps = state.folder_path().join("alps.png");
        act_with(None, &mut state, "set", &alps.display().to_string(), 0.0);
        assert!(!view(&state).slideshow && !config::load(&state.config_path()).wallpaper.slideshow);
        let text = std::fs::read_to_string(&conf).unwrap();
        let entries = lituus_wallpaper::hyprpaper_entries(&text);
        assert!(entries.iter().all(|e| e.timeout == 0), "{text}");
        assert_eq!(
            entries.iter().map(|e| (e.monitor.clone(), e.path.clone())).collect::<Vec<_>>(),
            [("DP-3".to_owned(), "/w/now.png".to_owned()), ("DP-5".to_owned(), alps.display().to_string())]
        );
        let c = calls(&d);
        assert!(c.contains(&"hyprctl hyprpaper wallpaper DP-3, /w/now.png, cover".to_owned()), "{c:?}");
        assert_eq!(view(&state).everys.row_count(), EVERY.len());
        clean(&d);
    }

    /// A `#` is written as hyprlang reads it back; a path hyprpaper.conf can't hold at all isn't
    /// set (it would show now and be gone at hyprpaper's next start).
    #[test]
    fn paths_in_hyprpaper_conf() {
        let (mut state, d) = state_in("hyprpaper-paths", Some(Program::Hyprpaper));
        stand_in(&d, "pkill", "");
        let conf = d.join("hypr/hyprpaper.conf");
        let hash = state.folder_path().join("#1 alps.png");
        act_with(None, &mut state, "set", &hash.display().to_string(), 0.0);
        let text = std::fs::read_to_string(&conf).unwrap();
        assert!(text.contains("/##1 alps.png\n"), "{text}");
        assert_eq!(lituus_wallpaper::hyprpaper_entries(&text)[0].path, hash.display().to_string());
        let calls_before = calls(&d).len();
        act_with(None, &mut state, "set", "/w/$HOME.png", 0.0);
        assert_eq!(state.message.as_deref(), Some("hyprpaper.conf can't hold a path with a $: rename it."));
        assert_eq!(calls(&d).len(), calls_before, "{:?}", calls(&d));
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), text);
        // Nor a slideshow of a folder it can't hold: it stays off.
        let folder = d.join("home/two##hashes");
        std::fs::create_dir_all(&folder).unwrap();
        act_with(None, &mut state, "folder", &folder.display().to_string(), 0.0);
        act_with(None, &mut state, "slideshow", "", 0.0);
        assert!(state.message.as_deref().is_some_and(|m| m.contains("two # in a row")), "{:?}", state.message);
        assert!(!state.settings.slideshow && !config::load(&state.config_path()).wallpaper.slideshow);
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), text);
        clean(&d);
    }

    /// Switching from awww to hyprpaper with the slideshow on: hyprpaper's own goes on with it.
    #[test]
    fn the_slideshow_goes_on_with_hyprpaper() {
        let (mut state, d) = state_in("switch", Some(Program::Hyprpaper));
        stand_in(&d, "pkill", "");
        state.settings.slideshow = true;
        switched(None, &mut state, Program::Hyprpaper);
        let text = std::fs::read_to_string(d.join("hypr/hyprpaper.conf")).unwrap();
        let entries = lituus_wallpaper::hyprpaper_entries(&text);
        assert_eq!(entries.len(), 2, "{text}");
        assert!(entries.iter().all(|e| e.timeout == 1800 && e.path == state.folder_path().display().to_string()));
        clean(&d);
    }

    /// hyprpaper doesn't show GIFs: Random doesn't pick one, as a click on it is refused.
    #[test]
    fn random_with_hyprpaper_leaves_gifs_out() {
        let (mut state, d) = state_in("random-gif", Some(Program::Hyprpaper));
        let dir = state.folder_path();
        std::fs::write(dir.join("rain.gif"), "").unwrap();
        state.folder = lituus_wallpaper::read_folder(&dir, false).ok();
        for _ in 0..12 {
            act_with(None, &mut state, "random", "", 0.0);
            std::thread::sleep(Duration::from_millis(1));
        }
        let c = calls(&d);
        assert!(c.iter().any(|c| c.starts_with("hyprctl hyprpaper wallpaper")), "{c:?}");
        assert!(c.iter().all(|c| !c.contains("rain.gif")), "{c:?}");
        // GIFs only: nothing is set, and the message doesn't send the user to awww, which isn't
        // installed here.
        std::fs::create_dir_all(dir.join("gifs")).unwrap();
        std::fs::write(dir.join("gifs/rain.gif"), "").unwrap();
        act_with(None, &mut state, "folder", &dir.join("gifs").display().to_string(), 0.0);
        let before = calls(&d).len();
        act_with(None, &mut state, "random", "", 0.0);
        assert_eq!(calls(&d).len(), before);
        assert_eq!(state.message.as_deref(), Some("hyprpaper doesn't show GIFs: install awww for pictures that move."));
        clean(&d);
    }

    /// A second takeover (the file put back without Lituus's mark) keeps the first copy.
    #[test]
    fn a_second_takeover_keeps_the_first_copy() {
        let (mut state, d) = state_in("takeover-again", Some(Program::Hyprpaper));
        let conf = d.join("hypr/hyprpaper.conf");
        std::fs::create_dir_all(d.join("hypr")).unwrap();
        let alps = state.folder_path().join("alps.png").display().to_string();
        for (n, mine) in ["# the first one\n", "# from my dotfiles\n"].into_iter().enumerate() {
            std::fs::write(&conf, mine).unwrap();
            act_with(None, &mut state, "set", &alps, 0.0);
            let backup = if n == 0 { "hyprpaper.conf.bak" } else { "hyprpaper.conf.bak.1" };
            assert_eq!(view(&state).takeover_backup, backup);
            act_with(None, &mut state, "takeover-yes", "", 0.0);
            assert_eq!(std::fs::read_to_string(d.join("hypr").join(backup)).unwrap(), mine);
        }
        assert_eq!(std::fs::read_to_string(d.join("hypr/hyprpaper.conf.bak")).unwrap(), "# the first one\n");
        clean(&d);
    }

    /// hyprpaper.conf is written through a file beside it: a link into the user's dotfiles stays
    /// a link, the file keeps its mode, and nothing is left behind.
    #[test]
    fn hyprpaper_conf_is_written_whole() {
        let (mut state, d) = state_in("whole", Some(Program::Hyprpaper));
        let dotfiles = d.join("dotfiles/hyprpaper.conf");
        std::fs::create_dir_all(d.join("dotfiles")).unwrap();
        std::fs::create_dir_all(d.join("hypr")).unwrap();
        std::fs::write(&dotfiles, format!("{MARK}\nsplash = false\n")).unwrap();
        std::fs::set_permissions(&dotfiles, std::fs::Permissions::from_mode(0o600)).unwrap();
        let conf = d.join("hypr/hyprpaper.conf");
        std::os::unix::fs::symlink(&dotfiles, &conf).unwrap();
        let alps = state.folder_path().join("alps.png");
        act_with(None, &mut state, "set", &alps.display().to_string(), 0.0);
        assert!(std::fs::symlink_metadata(&conf).unwrap().file_type().is_symlink());
        let text = std::fs::read_to_string(&dotfiles).unwrap();
        assert!(text.contains("splash = false") && text.contains(&format!("path = {}", alps.display())), "{text}");
        assert_eq!(std::fs::metadata(&dotfiles).unwrap().permissions().mode() & 0o777, 0o600);
        for dir in ["dotfiles", "hypr"] {
            let names: Vec<String> = std::fs::read_dir(d.join(dir))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(names, ["hyprpaper.conf"], "{dir}");
        }
        clean(&d);
    }

    #[test]
    fn nothing_running() {
        let (state, d) = state_in("none", None);
        let v = view(&state);
        assert_eq!((v.state.as_str(), v.empty_title.as_str()), ("none-installed", "No wallpaper program"));
        clean(&d);
    }

    /// Clicks in a row are set in turn, the last one last, and the command after a change runs
    /// for the newest picture once the one running ends; the ones in between are skipped (R9-3:
    /// each click had a thread of its own, and lake's slow matugen could end after coast's).
    #[test]
    fn changes_in_a_row_are_made_in_turn_the_command_after_for_the_newest() {
        let writer = lanes();
        let (log, logged) = mpsc::channel::<String>();
        let (hold, held) = mpsc::channel::<()>();
        let (started, has_started) = mpsc::channel::<()>();
        let (done, is_done) = mpsc::channel::<()>();
        let (mut held, mut has_started) = (Some(held), Some(has_started));
        for name in ["lake", "coast", "dune"] {
            let log = log.clone();
            let held = held.take();
            let has_started = has_started.take();
            let started = started.clone();
            let done = done.clone();
            let job: Job = Box::new(move |later: &mpsc::Sender<Task>| {
                log.send(format!("set {name}")).unwrap();
                let after_log = log.clone();
                let _ = later.send(Box::new(move || {
                    if let Some(held) = held {
                        // lake's command runs, and takes its time.
                        started.send(()).unwrap();
                        held.recv().unwrap();
                    }
                    after_log.send(format!("after {name}")).unwrap();
                }));
                if let Some(has_started) = has_started {
                    // The command's lane has taken lake's before coast's is handed to it.
                    has_started.recv().unwrap();
                }
                done.send(()).unwrap();
            });
            writer.send(job).unwrap();
        }
        for _ in 0..3 {
            is_done.recv_timeout(Duration::from_secs(5)).expect("the writer doesn't wait for the command");
        }
        hold.send(()).unwrap();
        let mut seen = Vec::new();
        while let Ok(line) = logged.recv_timeout(Duration::from_millis(500)) {
            seen.push(line);
        }
        assert_eq!(seen, ["set lake", "set coast", "set dune", "after lake", "after dune"]);
    }
}
