//! The Printers page (0.7.0, D-59; S-186 to S-188, updated in S-217 and S-218): the printers CUPS
//! has, the selected one's queue, what it prints by default, its address and driver; a test page,
//! Remove, and Make default (the user's own, D-65). Everything goes to cupsd through lituus-print,
//! on one worker thread that owns the CUPS client, the system bus and the way changes are made,
//! and takes the page's commands (as Bluetooth's does). It reads when Lituus starts, when the
//! page opens, when cupsd says something changed (com.redhat.PrinterSpooler), after each change,
//! and, while the page shows, every 2 seconds while a job is on its way. Users outside CUPS's
//! admin group change printers through cups-pk-helper and polkit's password prompt; without it,
//! a Notice says what to install and the changes are greyed out (D-68).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use lituus_print::avahi::{self, Event as AvahiEvent, Found, Link, Presence, Service};
use lituus_print::{
    Access, Admin, Client, Defaults, Device, Driver, Error, Job, JobState, NewPrinter, Options, Printer, Snapshot,
    State as PrinterState,
};
use slint::SharedString;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::{FoundRow, HeroInfo, JobRow, MainWindow, PrinterRow, PrintersRows, PrintersView, model, rows, update};

/// What a read found.
#[derive(Debug, Clone, Default)]
pub struct Read {
    pub snapshot: Snapshot,
    pub options: HashMap<String, Options>,
    /// Nothing answers on cupsd's socket.
    pub not_running: bool,
    /// cupsd is installed (so starting it is enough).
    pub installed: bool,
    /// Apps print through another server (CUPS_SERVER, ~/.cups/client.conf).
    pub elsewhere: Option<String>,
    /// Network printers that didn't answer (D-67): checked when the page opens, not stored.
    pub missing: HashSet<String>,
    pub access: Access,
    /// A polkit agent runs, for cups-pk-helper's password prompt.
    pub agent: bool,
    /// The local time's offset from UTC, in seconds, and now: for the jobs' times.
    pub offset: i64,
    pub now: i64,
    /// A read that failed otherwise.
    pub error: Option<String>,
}

/// The Add dialog (S-187): Avahi's printers as they come, USB printers CUPS sees, or an address.
#[derive(Default)]
pub struct Add {
    pub open: bool,
    /// Which opening of the dialog this is: what the worker found for an earlier one is dropped.
    pub generation: u64,
    /// Whether Avahi looks for printers, could be started, or isn't installed; None until it's
    /// known.
    pub avahi: Option<Presence>,
    pub services: Vec<Service>,
    /// The loopback interface's index, read when the dialog opens: Avahi's services on it are
    /// this computer's own queues (R1-10).
    pub loopback: i32,
    /// USB printers that need a driver (admins only): the device, an installed driver for it,
    /// else the package that has one.
    pub usb: Vec<(Device, Option<String>, Option<&'static str>)>,
    /// Still looking: the first few seconds.
    pub searching: bool,
    /// The row being added ("address" for the address).
    pub adding: Option<String>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct State {
    pub loaded: bool,
    pub add: Add,
    pub read: Read,
    /// The printer the details are of (its queue name).
    pub selected: Option<String>,
    pub working: bool,
    pub error: Option<String>,
    /// The page is showing: the worker follows jobs on its way only then.
    pub open: bool,
    /// The page was opened: read again, asking who may change printers and looking for the
    /// network printers.
    pub reread: bool,
    /// The worker's commands.
    pub commands: Option<UnboundedSender<Command>>,
    /// The printer last resumed, and when (Unix time): one CUPS paused again since says so.
    pub resumed: Option<(String, i64)>,
}

impl State {
    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }
}

/// What the printers worker does for the page.
#[derive(Debug)]
pub enum Command {
    /// Read again; `probe` also asks who may change printers and whether the network printers
    /// answer (D-67).
    Read {
        probe: bool,
    },
    /// The page shows, or doesn't.
    Shown(bool),
    Change(Change),
    /// Adds a printer for the dialog of `generation`; `check` is a typed address's host and port,
    /// which must answer first.
    Add {
        generation: u64,
        new: NewPrinter,
        check: Option<(String, u16)>,
    },
    /// The Add dialog of that generation opened: look for printers until it closes.
    Look(u64),
    StopLooking,
}

#[derive(Debug)]
pub enum Change {
    /// A job; one's own needs no rights.
    Cancel {
        job: i32,
        mine: bool,
    },
    Options(String, Defaults),
    TestPage(String),
    Remove(String),
    /// Starts a paused printer again and lets it take jobs (D-114).
    Resume(String),
}

/// A change to the Add dialog, from the worker.
type DialogChange = Box<dyn FnOnce(&mut Add) + Send>;

/// What the worker tells the page.
pub enum Event {
    Read(Box<Read>),
    Changed(Result<(), String>),
    Added {
        generation: u64,
        name: String,
        result: Result<(), String>,
    },
    /// For the Add dialog of that generation.
    Dialog(u64, DialogChange),
}

/// Applies what the worker reported.
pub fn handle(state: &mut State, event: Event) {
    match event {
        Event::Read(read) => {
            state.read = *read;
            state.loaded = true;
        }
        Event::Changed(result) => {
            state.working = false;
            if let Err(e) = result {
                state.error = Some(e);
            }
        }
        Event::Added { generation, name, result } => {
            let dialog = state.add.open && state.add.generation == generation;
            if dialog {
                state.add.adding = None;
            }
            match result {
                // The dialog closes on the new printer, selected.
                Ok(()) => {
                    state.selected = Some(name);
                    if dialog {
                        close_add(state);
                    }
                }
                Err(e) if dialog => state.add.error = Some(e),
                // The dialog was closed meanwhile (cupsd can take 30 s over a printer that doesn't
                // answer): the page says it (R1-10).
                Err(e) => state.error = Some(e),
            }
        }
        Event::Dialog(generation, change) => {
            if state.add.open && state.add.generation == generation {
                change(&mut state.add);
            }
        }
    }
}

/// Reads again; `probe` also asks who may change printers and checks the network printers
/// answer (D-67).
pub fn read(state: &State, probe: bool) {
    state.send(Command::Read { probe });
}

/// Whether the page shows: the worker follows jobs on its way only then.
pub fn shown(state: &mut State, open: bool) {
    if state.open != open {
        state.open = open;
        state.send(Command::Shown(open));
    }
}

// ---- the worker ----------------------------------------------------------------------------------

/// Starts the worker: it reads at once (for the sidebar's count), then takes `commands`. `me`
/// is its own sender, for the read after a change.
pub fn spawn(weak: slint::Weak<MainWindow>, me: UnboundedSender<Command>, commands: UnboundedReceiver<Command>) {
    std::thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        // A LocalSet: changes and the dialog's search run beside the reads, on this thread
        // (lituus-print's requests aren't Send).
        tokio::task::LocalSet::new().block_on(&runtime, Worker::new(weak, me).run(commands));
    });
}

fn deliver(weak: &slint::Weak<MainWindow>, event: Event) -> bool {
    let w = weak.clone();
    weak.upgrade_in_event_loop(move |_| update(&w, |app| handle(&mut app.printers, event))).is_ok()
}

struct Worker {
    weak: slint::Weak<MainWindow>,
    me: UnboundedSender<Command>,
    client: Client,
    /// The system bus (cupsd's signals, cups-pk-helper, Avahi), opened when first needed and
    /// again after it broke. One connection, so polkit sees one caller.
    bus: Option<zbus::Connection>,
    /// How changes are made; None when they can't be.
    admin: Option<Admin>,
    access: Access,
    /// cupsd answered when access was last asked. When it didn't, it's asked again once cupsd
    /// answers: an admin would otherwise be sent through cups-pk-helper.
    asked_running: bool,
    agent: bool,
    missing: HashSet<String>,
    shown: bool,
    /// When the last read started; whether it found a job on its way, and cupsd not running.
    last: Option<Instant>,
    busy: bool,
    not_running: bool,
    looking: Option<tokio::task::JoinHandle<()>>,
    /// The local time's offset from UTC: asked when the page opens, not on every read (R1-10).
    offset: Option<i64>,
}

impl Worker {
    fn new(weak: slint::Weak<MainWindow>, me: UnboundedSender<Command>) -> Self {
        Self {
            weak,
            me,
            client: Client::local(),
            bus: None,
            admin: None,
            access: Access::Unknown,
            asked_running: false,
            agent: false,
            missing: HashSet::new(),
            shown: false,
            last: None,
            busy: false,
            not_running: false,
            looking: None,
            offset: None,
        }
    }

    async fn bus(&mut self) -> Option<zbus::Connection> {
        if self.bus.is_none() {
            self.bus = zbus::Connection::system().await.ok();
        }
        self.bus.clone()
    }

    async fn run(mut self, mut commands: UnboundedReceiver<Command>) {
        if !self.read(false).await {
            return;
        }
        // cupsd's signals: the trigger for reads. Watched again 10 s after the bus broke.
        let mut changes = None;
        let mut watched: Option<Instant> = None;
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            if changes.is_none() && watched.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
                watched = Some(Instant::now());
                if let Some(conn) = self.bus().await {
                    changes = lituus_print::changes(&conn).await.ok();
                }
            }
            let alive = tokio::select! {
                command = commands.recv() => match command {
                    Some(command) => self.command(command).await,
                    None => false,
                },
                signal = async {
                    match changes.as_mut() {
                        Some(stream) => stream.next().await,
                        None => std::future::pending().await,
                    }
                } => match signal {
                    // Read once they're quiet for 150 ms, and at the latest a second after the
                    // first: signals without end mustn't keep the worker from reading and from
                    // its commands (R4-13).
                    Some(()) => {
                        if let Some(stream) = changes.as_mut() {
                            let latest = tokio::time::Instant::now() + Duration::from_secs(1);
                            loop {
                                let until = latest.min(tokio::time::Instant::now() + Duration::from_millis(150));
                                if !matches!(tokio::time::timeout_at(until, stream.next()).await, Ok(Some(()))) {
                                    break;
                                }
                            }
                        }
                        self.read(false).await
                    }
                    None => {
                        changes = None;
                        self.bus = None;
                        true
                    }
                },
                // The tick only while the page shows: behind a hidden window or on another page
                // the worker sleeps until a command or one of cupsd's signals (R3-2).
                _ = tick.tick(), if self.shown => !self.due() || self.read(false).await,
                // The bus broke: watch it again in 10 s, also while the page doesn't show.
                _ = tokio::time::sleep(Duration::from_secs(10)), if changes.is_none() => true,
            };
            if !alive {
                return;
            }
        }
    }

    /// A read is due on the tick: only while the page shows, for a job on its way or cupsd
    /// starting. cupsd's signals are the trigger; a read every 10 s covers one that never came
    /// (cupsd built without D-Bus, another bus), and in a Flatpak, where they don't come through
    /// (cupsd has no name on the bus to allow), every 3 s.
    fn due(&self) -> bool {
        let waited = |s| self.last.is_none_or(|t| t.elapsed() >= Duration::from_secs(s));
        let flatpak = std::env::var_os("FLATPAK_ID").is_some();
        self.shown && (self.busy || (self.not_running && waited(5)) || (flatpak && waited(3)) || waited(10))
    }

    /// Runs a command; false when the window is gone.
    async fn command(&mut self, command: Command) -> bool {
        match command {
            Command::Read { probe } => return self.read(probe).await,
            Command::Shown(on) => self.shown = on,
            Command::Change(change) => {
                let (client, admin, weak, me) =
                    (self.client.clone(), self.admin.clone(), self.weak.clone(), self.me.clone());
                tokio::task::spawn_local(async move {
                    let result = run_change(&client, admin.as_ref(), &change).await;
                    if deliver(&weak, Event::Changed(result)) {
                        let _ = me.send(Command::Read { probe: false });
                    }
                });
            }
            Command::Add { generation, new, check } => {
                let (client, admin, weak, me) =
                    (self.client.clone(), self.admin.clone(), self.weak.clone(), self.me.clone());
                tokio::task::spawn_local(async move {
                    let result = run_add(&client, admin.as_ref(), &new, check).await;
                    if deliver(&weak, Event::Added { generation, name: new.name, result }) {
                        let _ = me.send(Command::Read { probe: false });
                    }
                });
            }
            Command::Look(generation) => {
                self.stop_looking();
                let usb = self.admin.clone().filter(|a| a.access() == Access::Admin);
                let (client, weak) = (self.client.clone(), self.weak.clone());
                self.looking = Some(tokio::task::spawn_local(look(weak, generation, client, usb)));
            }
            Command::StopLooking => self.stop_looking(),
        }
        true
    }

    fn stop_looking(&mut self) {
        if let Some(task) = self.looking.take() {
            task.abort();
        }
    }

    /// Reads everything and hands it to the page; false when the window is gone.
    async fn read(&mut self, probe: bool) -> bool {
        self.last = Some(Instant::now());
        if probe || self.offset.is_none() {
            self.offset = Some(local_offset());
        }
        let mut r = Read {
            installed: lituus_print::installed(),
            elsewhere: lituus_print::elsewhere(),
            offset: self.offset.unwrap_or(0),
            now: unix_now(),
            ..Read::default()
        };
        match self.client.snapshot().await {
            Ok(snap) => {
                for p in &snap.printers {
                    if let Ok(o) = self.client.options(&p.name).await {
                        r.options.insert(p.name.clone(), o);
                    }
                }
                if probe {
                    self.missing = missing(&snap.printers).await;
                } else {
                    // Kept from the last time the page opened, for the printers still there.
                    self.missing.retain(|n| snap.printers.iter().any(|p| &p.name == n));
                }
                r.snapshot = snap;
            }
            Err(Error::NotRunning) => r.not_running = true,
            Err(e) => r.error = Some(format!("Couldn't read the printers: {e}.")),
        }
        // Who may change printers: asked of cupsd and the bus when the page opens, and when cupsd
        // answers for the first time since it was last asked (R1-8).
        if probe || (!r.not_running && !self.asked_running) {
            if probe {
                self.agent = crate::polkit::agent_running();
            }
            let system = self.bus().await;
            self.admin = Admin::choose(&self.client, system.as_ref()).await;
            self.access = self.admin.as_ref().map_or(Access::None, Admin::access);
            self.asked_running = !r.not_running;
        }
        (r.access, r.agent, r.missing) = (self.access, self.agent, self.missing.clone());
        self.busy = r.snapshot.jobs.iter().any(|j| matches!(j.state, JobState::Pending | JobState::Processing));
        self.not_running = r.not_running;
        deliver(&self.weak, Event::Read(Box::new(r)))
    }
}

/// Now, in seconds since 1970 (cupsd's times are too).
fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// The local time's offset from UTC in seconds ("+0100" from `date`).
fn local_offset() -> i64 {
    let out = std::process::Command::new("date").arg("+%z").output().ok();
    out.and_then(|o| parse_offset(String::from_utf8_lossy(&o.stdout).trim())).unwrap_or(0)
}

fn parse_offset(z: &str) -> Option<i64> {
    let sign = match z.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let digits = z.get(1..5)?;
    Some(sign * (digits[..2].parse::<i64>().ok()? * 3600 + digits[2..].parse::<i64>().ok()? * 60))
}

/// A network printer's host and port, when its address names one; a DNS-SD service name
/// ("Brother._ipp._tcp.local") is Avahi's to find.
fn host_port(uri: &str) -> Option<(String, u16)> {
    let (scheme, rest) = uri.split_once("://")?;
    let port = match scheme {
        "ipp" | "ipps" => 631,
        "http" => 80,
        "https" => 443,
        "socket" => 9100,
        "lpd" => 515,
        _ => return None,
    };
    let authority = rest.split('/').next()?;
    let authority = authority.rsplit('@').next()?;
    if authority.contains("._tcp") || authority.contains("%2E_tcp") || authority.is_empty() {
        return None;
    }
    if let Some(v6) = authority.strip_prefix('[') {
        let (host, rest) = v6.split_once(']')?;
        let port = rest.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(port);
        return Some((host.to_string(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, p)) => Some((host.to_string(), p.parse().ok()?)),
        None => Some((authority.to_string(), port)),
    }
}

/// The network printers that don't answer within 2 seconds.
async fn missing(printers: &[Printer]) -> HashSet<String> {
    let checks =
        printers.iter().filter(|p| p.networked()).filter_map(|p| Some((p.name.clone(), host_port(&p.device_uri)?)));
    let probes = checks.map(|(name, (host, port))| async move {
        let reached =
            tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect((host.as_str(), port))).await;
        (!matches!(reached, Ok(Ok(_)))).then_some(name)
    });
    futures_util::future::join_all(probes).await.into_iter().flatten().collect()
}

// ---- changes -------------------------------------------------------------------------------------

fn problem(e: &Error, through_helper: bool) -> String {
    match e {
        // A change made in steps, refused or failed after the first: "nothing changed" would be
        // untrue (R1-6).
        Error::Partly(e) => match &**e {
            Error::NotAllowed(why) if through_helper => {
                crate::polkit::refusal(why, PARTLY).unwrap_or_else(|| crate::polkit::not_given(PARTLY))
            }
            e => format!("{} Only part of the change was made.", problem(e, through_helper)),
        },
        // cups-pk-helper's refusal: polkit's error name, or its own text.
        Error::NotAllowed(why) if through_helper => crate::polkit::refusal(why, "nothing changed")
            .unwrap_or_else(|| crate::polkit::not_given("nothing changed")),
        // The page's list was older than cupsd's (R4-14).
        Error::Exists(name) => format!("There's a printer named {name} already, so nothing was added."),
        Error::NotAllowed(_) => {
            "Only CUPS's administrators can change printers. With cups-pk-helper you can, with your password.".into()
        }
        Error::NotRunning => "CUPS isn't running.".into(),
        Error::Timeout => "CUPS didn't answer in time.".into(),
        Error::Ipp { message, .. } if !message.is_empty() => format!("CUPS said: {}.", message.trim_end_matches('.')),
        other => format!("That didn't work: {other}."),
    }
}

/// What a refusal says of a change made in part.
const PARTLY: &str = "only part of the change was made";

/// A change, the way this user may make it (`admin`); what's wrong in words.
async fn run_change(client: &Client, admin: Option<&Admin>, change: &Change) -> Result<(), String> {
    // A test page and one's own job need no rights.
    let own = match change {
        Change::TestPage(name) => Some(client.print_test_page(name).await.map(drop)),
        Change::Cancel { job, mine: true } => Some(client.cancel(*job).await),
        _ => None,
    };
    if let Some(result) = own {
        return result.map_err(|e| problem(&e, false));
    }
    let Some(admin) = admin else { return Err(problem(&Error::NotAllowed(String::new()), false)) };
    let result = match change {
        Change::Cancel { job, .. } => admin.cancel(*job).await,
        Change::Options(name, d) => admin.set_options(name, d).await,
        Change::Remove(name) => admin.remove(name).await,
        Change::Resume(name) => admin.resume(name).await,
        Change::TestPage(_) => Ok(()),
    };
    result.map_err(|e| problem(&e, admin.access() == Access::PkHelper))
}

/// After the confirmation: removes the printer. It stays selected until it's gone: a removal
/// that's refused leaves the page on it (R1-10); once it's gone, the default is shown.
pub fn remove(state: &mut State, name: String) {
    change(state, Change::Remove(name));
}

fn change(state: &mut State, change: Change) {
    state.working = true;
    state.error = None;
    state.send(Command::Change(change));
}

/// The confirmation for Remove: (title, text).
pub fn remove_question(state: &State) -> Option<(String, String, String)> {
    let p = selected(state)?;
    Some((
        format!("Remove {}?", p.title()),
        "Its queue and its settings go from this computer, and apps can't print to it until it's added again.".into(),
        p.name.clone(),
    ))
}

/// ↑↓ from the page: the next or previous printer.
pub fn move_selection(state: &mut State, delta: i32) {
    let printers = &state.read.snapshot.printers;
    let Some(current) = selected(state).and_then(|p| printers.iter().position(|q| q.name == p.name)) else { return };
    let next = (current as i64 + i64::from(delta)).clamp(0, printers.len() as i64 - 1) as usize;
    state.selected = Some(printers[next].name.clone());
}

fn selected(state: &State) -> Option<&Printer> {
    let printers = &state.read.snapshot.printers;
    let by_name = |n: &str| printers.iter().find(|p| p.name == n);
    state
        .selected
        .as_deref()
        .and_then(by_name)
        .or_else(|| state.read.snapshot.default.as_deref().and_then(by_name))
        .or_else(|| printers.first())
}

/// The choices the page offers for an option, as (keyword, label); paper without the custom ranges.
fn papers(o: &Options) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    o.media
        .supported
        .iter()
        .filter(|m| !lituus_print::media::is_custom_range(m))
        .map(|m| (m.clone(), lituus_print::media::name(m)))
        .filter(|(_, label)| seen.insert(label.clone()))
        .collect()
}

fn side_label(s: &str) -> String {
    match s {
        "one-sided" => "Off".into(),
        "two-sided-long-edge" => "Long edge (book)".into(),
        "two-sided-short-edge" => "Short edge (notepad)".into(),
        other => other.into(),
    }
}

fn quality_label(q: &str) -> String {
    match q {
        "draft" => "Draft".into(),
        "normal" => "Normal".into(),
        "high" => "High".into(),
        other => other.into(),
    }
}

fn is_mono(c: &str) -> bool {
    c.contains("monochrome") || c == "bi-level"
}

pub fn act(state: &mut State, verb: &str, value: i32, text: &str) {
    let name = selected(state).map(|p| p.name.clone()).unwrap_or_default();
    let options = state.read.options.get(&name).cloned().unwrap_or_default();
    let pick = |list: &[String]| list.get(value.max(0) as usize).cloned();
    let defaults = match verb {
        "paper" => papers(&options)
            .get(value.max(0) as usize)
            .map(|(k, _)| Defaults { media: Some(k.clone()), ..Defaults::default() }),
        "sides" => pick(&options.sides.supported).map(|s| Defaults { sides: Some(s), ..Defaults::default() }),
        "quality" => pick(&options.quality.supported).map(|q| Defaults { quality: Some(q), ..Defaults::default() }),
        "color" => {
            let want = if value == 1 {
                options.color.supported.iter().find(|c| is_mono(c)).cloned().or(Some("monochrome".into()))
            } else {
                options.color.supported.iter().find(|c| *c == "color").cloned().or(Some("color".into()))
            };
            want.map(|c| Defaults { color: Some(c), ..Defaults::default() })
        }
        _ => None,
    };
    if let Some(d) = defaults {
        change(state, Change::Options(name, d));
        return;
    }
    match verb {
        "select" => state.selected = Some(text.to_owned()),
        "cancel" => {
            let mine = state.read.snapshot.jobs.iter().any(|j| j.id == value && j.mine);
            change(state, Change::Cancel { job: value, mine });
        }
        "test-page" => change(state, Change::TestPage(name)),
        "resume" => {
            state.resumed = Some((name.clone(), unix_now()));
            change(state, Change::Resume(name));
        }
        "make-default" => {
            match Client::local().set_default(&name) {
                Ok(()) => state.read.snapshot.default = Some(name),
                Err(e) => state.error = Some(format!("Couldn't make it your default: {e}.")),
            }
            read(state, false);
        }
        "dismiss" | "copied" => state.error = None,
        "add-open" => open_add(state),
        "add-close" => close_add(state),
        "add-dismiss" => state.add.error = None,
        "add-found" => add_found(state, text),
        "add-address" => add_address(state, text),
        _ => {}
    }
}

// ---- adding --------------------------------------------------------------------------------------

fn close_add(state: &mut State) {
    if state.add.open {
        state.send(Command::StopLooking);
    }
    state.add = Add { generation: state.add.generation, ..Add::default() };
}

/// Opens the dialog; the worker looks for printers until it closes.
fn open_add(state: &mut State) {
    close_add(state);
    let generation = state.add.generation + 1;
    state.add = Add { open: true, searching: true, generation, loopback: avahi::loopback_index(), ..Add::default() };
    state.send(Command::Look(generation));
}

/// Looks for printers for the Add dialog of `generation`, until the worker stops it: USB
/// printers CUPS sees, through `usb` (an admin's way only: through cups-pk-helper, polkit would
/// ask for the password just to open the dialog), and Avahi's as they come.
async fn look(weak: slint::Weak<MainWindow>, generation: u64, client: Client, usb: Option<Admin>) {
    let post = |change: DialogChange| deliver(&weak, Event::Dialog(generation, change));
    if let Some(admin) = usb {
        let mut found = Vec::new();
        for d in admin.usb_devices().await.unwrap_or_default() {
            let ppd = client.ppd_for(&d.id).await.ok().flatten();
            let package = lituus_print::drivers::package(&lituus_print::drivers::device_id(&d.id));
            found.push((d, ppd, package));
        }
        if !post(Box::new(move |a: &mut Add| a.usb = found)) {
            return;
        }
    }
    // A bus connection of its own: Avahi frees the browsers when it closes, with the dialog.
    let Ok(conn) = zbus::Connection::system().await else {
        let presence = avahi::presence(None).await;
        post(Box::new(move |a: &mut Add| (a.avahi, a.searching) = (Some(presence), false)));
        return;
    };
    // "On" only once it's being browsed: an Avahi that can't be, finds nothing (R1-3).
    let mut presence = avahi::presence(Some(&conn)).await;
    let events = if presence == Presence::Running { avahi::browse(&conn).await.ok() } else { None };
    if events.is_none() && presence == Presence::Running {
        presence = Presence::NotRunning;
    }
    post(Box::new(move |a: &mut Add| a.avahi = Some(presence)));
    let Some(mut events) = events else {
        post(Box::new(|a: &mut Add| a.searching = false));
        return;
    };
    let started = Instant::now();
    let mut all_for_now = 0;
    let mut searching = true;
    loop {
        let event = tokio::time::timeout(Duration::from_millis(400), events.next()).await;
        let change: DialogChange = match event {
            Ok(Some(AvahiEvent::Found(s))) => Box::new(move |a: &mut Add| {
                a.services.retain(|o| !(o.name == s.name && o.kind == s.kind));
                a.services.push(s);
            }),
            Ok(Some(AvahiEvent::Gone { name, kind })) => {
                Box::new(move |a: &mut Add| a.services.retain(|o| !(o.name == name && o.kind == kind)))
            }
            Ok(Some(AvahiEvent::AllForNow)) => {
                all_for_now += 1;
                if all_for_now < avahi::TYPES.len() || !searching {
                    continue;
                }
                searching = false;
                Box::new(|a: &mut Add| a.searching = false)
            }
            Ok(None) => return,
            // Printers answer within a few seconds; after that it's "none found".
            Err(_) if searching && started.elapsed() > Duration::from_secs(4) => {
                searching = false;
                Box::new(|a: &mut Add| a.searching = false)
            }
            Err(_) => continue,
        };
        if !post(change) {
            return;
        }
    }
}

/// The dialog's rows: Avahi's printers and USB ones, each once.
fn found(state: &State) -> Vec<Found> {
    let queues = &state.read.snapshot.printers;
    let mut rows = avahi::printers(&state.add.services, queues, state.add.loopback);
    for (d, ppd, package) in &state.add.usb {
        let id = lituus_print::drivers::device_id(&d.id);
        let title =
            lituus_print::drivers::title(&id, if d.make_and_model.is_empty() { &d.info } else { &d.make_and_model });
        // ipp-usb already shows it as a USB printer that needs no driver.
        if rows.iter().any(|r| r.link == Link::Usb && r.name.to_lowercase().contains(&title.to_lowercase())) {
            continue;
        }
        rows.push(Found {
            id: d.uri.clone(),
            name: title.clone(),
            link: Link::Usb,
            uri: d.uri.clone(),
            driverless: false,
            added: queues.iter().any(|q| q.device_uri == d.uri),
            ppd: ppd.clone(),
            needs: if ppd.is_none() { package.map(String::from) } else { None },
            make_and_model: title,
            host: String::new(),
        });
    }
    rows
}

/// The names a new queue can't have: the printers', and on cups-pk-helper's way cupsd's
/// temporary queues' too (R1-2). A temporary queue is named as the new printer would be. Through
/// the socket the add takes it over and makes it permanent (R1-8: no "Name_2" beside it that print
/// dialogs show twice); PrinterAdd can't, and the queue would go minutes later.
fn taken(state: &State) -> Vec<String> {
    let snapshot = &state.read.snapshot;
    let temporary = snapshot.temporary.iter().filter(|_| state.read.access != Access::Admin);
    snapshot.printers.iter().map(|p| p.name.clone()).chain(temporary.cloned()).collect()
}

fn local_paper() -> String {
    let lc = ["LC_ALL", "LC_PAPER", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
    lituus_print::media::local_paper(lc.as_deref()).to_string()
}

/// Asks the worker to add `new`; `row` is the dialog's row that shows it's on its way.
fn add(state: &mut State, row: String, new: NewPrinter, check: Option<(String, u16)>) {
    state.add.adding = Some(row);
    state.add.error = None;
    state.send(Command::Add { generation: state.add.generation, new, check });
}

/// Adds a printer the way this user may (`admin`): ready to print, whichever way (R1-1). Then
/// one added by its address is named after the model the printer told cupsd.
async fn run_add(
    client: &Client,
    admin: Option<&Admin>,
    new: &NewPrinter,
    check: Option<(String, u16)>,
) -> Result<(), String> {
    if let Some((host, port)) = &check
        && !lituus_print::answers(host, *port).await
    {
        return Err(format!("Nothing answers at {host}. Is the printer on, and on this network?"));
    }
    let Some(admin) = admin else { return Err(problem(&Error::NotAllowed(String::new()), false)) };
    match admin.add(new, &local_paper()).await {
        Ok(()) => {}
        Err(Error::Timeout) => return Err("The printer didn't answer CUPS in time, so it wasn't added.".into()),
        Err(Error::Ipp { message, .. }) => {
            return Err(format!("CUPS couldn't set it up: {}.", message.trim_end_matches('.')));
        }
        Err(e) => return Err(problem(&e, admin.access() == Access::PkHelper)),
    }
    if check.is_some()
        && let Ok(printers) = client.printers().await
        && let Some(p) = printers.iter().find(|p| p.name == new.name)
        && !p.model_name().is_empty()
    {
        let _ = admin.set_info(&new.name, &p.model_name()).await;
    }
    Ok(())
}

fn add_found(state: &mut State, id: &str) {
    let Some(f) = found(state).into_iter().find(|f| f.id == id) else { return };
    let ppd = match (&f.ppd, f.driverless) {
        (_, true) => "everywhere".to_string(),
        (Some(p), false) => p.clone(),
        (None, false) => return,
    };
    let new = NewPrinter {
        name: lituus_print::queue_name(&f.name, &taken(state)),
        uri: f.uri.clone(),
        ppd,
        info: f.name.clone(),
        location: String::new(),
    };
    add(state, f.id, new, None);
}

fn add_address(state: &mut State, typed: &str) {
    let Some((uri, host, port)) = lituus_print::address(typed) else {
        state.add.error = Some(
            "Type the printer's address, such as 192.168.1.40, printer.local or ipp://printer.local/ipp/print.".into(),
        );
        return;
    };
    // As the found printers are: one that's added already isn't added twice (R1-10).
    if let Some(p) = state.read.snapshot.printers.iter().find(|p| p.device_uri == uri) {
        state.add.error = Some(format!("That printer is added already, as “{}”.", p.title()));
        return;
    }
    let new = NewPrinter {
        name: lituus_print::queue_name(&host, &taken(state)),
        uri,
        ppd: "everywhere".into(),
        info: host.clone(),
        location: String::new(),
    };
    add(state, "address".into(), new, Some((host, port)));
}

// ---- the page ------------------------------------------------------------------------------------

fn s(text: impl AsRef<str>) -> SharedString {
    SharedString::from(text.as_ref())
}

/// Printers besides Print to PDF.
fn real(state: &State) -> usize {
    state.read.snapshot.printers.iter().filter(|p| p.driver != Driver::Pdf).count()
}

/// The sidebar's status: how many printers, or "paused" (in amber, [`paused`]) while one is; without
/// CUPS, the words the other pages use for a program that isn't there: "missing" (Night light) or
/// "Not running" (Sound). "off" is for switches only.
pub fn status(state: &State) -> String {
    if !state.loaded {
        String::new()
    } else if state.read.not_running {
        if state.read.installed { "Not running" } else { "missing" }.into()
    } else if paused(state) {
        "paused".into()
    } else {
        match real(state) {
            0 => String::new(),
            n => n.to_string(),
        }
    }
}

/// A printer is paused: the sidebar's status says so in amber.
pub fn paused(state: &State) -> bool {
    state.loaded
        && !state.read.not_running
        && state.read.snapshot.printers.iter().any(|p| p.state == PrinterState::Stopped)
}

/// CUPS's own words for a printer paused or refusing jobs by hand without a reason
/// (printer-state-message after `cupsdisable`, `cupsreject`).
const NO_REASON: [&str; 2] = ["Paused", "Rejecting Jobs"];

/// The reason someone gave, or CUPS's message after a failed job: the printer's message unless
/// it's one of CUPS's own words for "no reason".
fn reason(p: &Printer) -> Option<&str> {
    let m = p.message.trim();
    (!m.is_empty() && !NO_REASON.iter().any(|w| m.eq_ignore_ascii_case(w))).then_some(m)
}

/// The job CUPS stopped the printer over: when a job can't be sent and the queue's error policy
/// is stop-printer, the printer and the job, kept in the queue, have the same message (seen on
/// CUPS 2.4: "The printer is not responding."). A printer paused by hand has no such job.
fn failed_job<'a>(state: &'a State, p: &Printer) -> Option<&'a Job> {
    let message = reason(p).filter(|_| p.state == PrinterState::Stopped)?;
    state
        .read
        .snapshot
        .jobs
        .iter()
        .find(|j| j.printer == p.name && !j.state.done() && j.printer_message.trim() == message)
}

/// The job is the one CUPS stopped its printer over.
fn is_failed(state: &State, j: &Job) -> bool {
    let printer = state.read.snapshot.printers.iter().find(|p| p.name == j.printer);
    printer.and_then(|p| failed_job(state, p)).is_some_and(|f| f.id == j.id)
}

/// A sentence quoted whole: with its full stop.
fn quoted(text: &str) -> String {
    let stop = if text.ends_with(['.', '!', '?']) { "" } else { "." };
    format!("“{text}{stop}”")
}

/// The notice over a paused printer's details, (title, text), or None when it prints (D-114,
/// S-413, S-414): CUPS stopped it after a job failed, someone paused it (with or without a
/// reason), or it refuses new jobs. Resume, beside it, undoes both.
fn pause_notice(state: &State, p: &Printer) -> Option<(String, String)> {
    let at = |time: i64| when(time, state.read.now, state.read.offset);
    let since = |what: &str| match p.state_since {
        0 => what.to_owned(),
        time => format!("{what} since {}", at(time)),
    };
    // Resumed, and paused again since (the printer still doesn't answer): said, with when, or
    // Resume looks like it did nothing (R1-9).
    let again = p.state_since > 0
        && state.resumed.as_ref().is_some_and(|(name, resumed)| name == &p.name && p.state_since >= *resumed);
    if p.state == PrinterState::Stopped {
        if let Some(job) = failed_job(state, p) {
            let name = if job.name.is_empty() { format!("Job {}", job.id) } else { job.name.clone() };
            let fix = if p.networked() { "is on and on the network" } else { "is on and connected" };
            let (title, still) = if again {
                (format!("Paused again at {}", at(p.state_since)), " still")
            } else {
                ("CUPS paused it after a job failed".into(), "")
            };
            return Some((
                title,
                format!(
                    "{name}{still} couldn't be sent: {} Resume once the printer {fix}; the job is tried again.",
                    quoted(&p.message)
                ),
            ));
        }
        let who = match reason(p) {
            Some(why) => format!("Someone paused it: {}", quoted(why)),
            None => "Someone paused it, with cupsdisable or another printer app.".into(),
        };
        let refusing = if p.accepting { "" } else { " New jobs are refused too." };
        let title = if again { format!("Paused again at {}", at(p.state_since)) } else { since("Paused") };
        return Some((title, format!("{who} Jobs wait in the queue until it's resumed.{refusing}")));
    }
    if !p.accepting {
        let who = match reason(p) {
            Some(why) => format!("Someone set it to refuse new jobs: {}", quoted(why)),
            None => "Someone set it to refuse new jobs, with cupsreject or another printer app.".into(),
        };
        return Some(("Not taking jobs".into(), format!("{who} Resume lets it take them again.")));
    }
    None
}

/// "2 printers and Print to PDF".
fn sub(state: &State) -> String {
    let n = real(state);
    let pdf = state.read.snapshot.printers.iter().any(|p| p.driver == Driver::Pdf);
    let printers = match n {
        0 => "No printers".to_string(),
        1 => "1 printer".to_string(),
        n => format!("{n} printers"),
    };
    if pdf { format!("{printers} and Print to PDF") } else { printers }
}

/// The printer's state in words, and its tone.
fn state_words(state: &State, p: &Printer) -> (String, &'static str) {
    // Paused first, though it may not answer either: Resume is what to do, and the notice says
    // why it was paused (D-114).
    if p.state == PrinterState::Stopped {
        return ("Paused".into(), "warn");
    }
    if state.read.missing.contains(&p.name) {
        return ("Not found on the network".into(), "warn");
    }
    let has = |r: &str| p.reasons.iter().any(|x| x.starts_with(r));
    if has("offline") {
        return ("Offline".into(), "warn");
    }
    if has("media-empty") || has("media-needed") {
        return ("Out of paper".into(), "warn");
    }
    if has("media-jam") {
        return ("Paper jam".into(), "warn");
    }
    if has("toner-empty") || has("marker-supply-empty") {
        return ("Out of toner or ink".into(), "warn");
    }
    if has("door-open") || has("cover-open") {
        return ("A cover is open".into(), "warn");
    }
    if p.state == PrinterState::Printing {
        return ("Printing".into(), "accent");
    }
    if !p.accepting {
        return ("Not taking jobs".into(), "warn");
    }
    ("Ready".into(), "accent")
}

fn is_default(state: &State, p: &Printer) -> bool {
    state.read.snapshot.default.as_deref() == Some(p.name.as_str())
}

fn row_meta(state: &State, p: &Printer) -> (String, &'static str) {
    let (words, tone) = state_words(state, p);
    let extra = if is_default(state, p) {
        " · your default"
    } else if p.driver == Driver::Pdf {
        " · cups-pdf"
    } else {
        ""
    };
    (format!("{words}{extra}"), tone)
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// "14:32", or "25 Nov 14:32" when it isn't today.
fn when(at: i64, now: i64, offset: i64) -> String {
    let (local, today) = (at + offset, now + offset);
    let clock = format!("{:02}:{:02}", local.rem_euclid(86_400) / 3600, local.rem_euclid(3600) / 60);
    if local.div_euclid(86_400) == today.div_euclid(86_400) {
        return clock;
    }
    // Days since 1970 to a date (Howard Hinnant's civil_from_days).
    let z = local.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{day} {} {clock}", MONTHS[(month - 1) as usize])
}

/// "Printing · page 1 of 2 · 14:31", "Waiting · 12 pages · 14:32 · by anna" (D-66); the job
/// CUPS stopped its printer over, "Couldn't be sent · 2 pages · 14:31" (D-114).
fn job_meta(state: &State, j: &Job) -> String {
    let words = if is_failed(state, j) {
        "Couldn't be sent"
    } else {
        match j.state {
            JobState::Processing => "Printing",
            JobState::Held => "Held",
            JobState::Stopped => "Stopped",
            JobState::Pending => "Waiting",
            JobState::Canceled => "Cancelled",
            JobState::Aborted => "Failed",
            JobState::Completed => "Done",
        }
    };
    let mut parts = vec![words.to_string()];
    match (j.state, j.pages) {
        (JobState::Processing, Some(n)) => parts.push(format!("page {} of {n}", j.pages_done.max(1).min(n))),
        (JobState::Processing, None) => parts.push(format!("page {}", j.pages_done.max(1))),
        (_, Some(1)) => parts.push("1 page".into()),
        (_, Some(n)) => parts.push(format!("{n} pages")),
        (_, None) => {}
    }
    if j.created > 0 {
        parts.push(when(j.created, state.read.now, state.read.offset));
    }
    if !j.mine && !j.user.is_empty() {
        parts.push(format!("by {}", j.user));
    }
    parts.join(" · ")
}

fn driver_text(p: &Printer) -> String {
    match &p.driver {
        Driver::Driverless => "Driverless (IPP Everywhere)".into(),
        Driver::Ppd(name) => name.clone(),
        Driver::Raw => "None: sent as it is (raw)".into(),
        Driver::Pdf => "cups-pdf: writes PDF files".into(),
    }
}

/// A device URI for people: DNS-SD names decoded ("ipp://Brother HL._ipp._tcp.local/").
fn address(uri: &str) -> String {
    let mut out = Vec::new();
    let b = uri.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = uri.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The Add dialog, and the printers it found (`out`).
fn add_view(state: &State, v: &mut PrintersView, out: &mut Vec<FoundRow>) {
    let a = &state.add;
    v.add_open = a.open;
    if !a.open {
        return;
    }
    let rows = found(state);
    let mut primary = true;
    *out = rows
        .iter()
        .map(|f| {
            // A network printer says where it is: two of one name on two hosts look alike
            // otherwise (S1-10).
            let link = match (&f.link, f.host.as_str()) {
                (Link::Usb, _) => "USB".to_owned(),
                (_, "") => "Network".to_owned(),
                (_, host) => format!("Network · {host}"),
            };
            let (meta, action, note) = if f.added {
                (format!("{link} · already added"), "added", String::new())
            } else if f.driverless {
                (format!("{link} · driverless, nothing to install"), "add", String::new())
            } else if f.ppd.is_some() {
                (format!("{link} · its driver is installed"), "add", String::new())
            } else if let Some(p) = &f.needs {
                (format!("{link} · needs a driver: {p}"), "install", format!("Install {p} first"))
            } else {
                (format!("{link} · needs a driver"), "install", "Needs a driver".to_string())
            };
            let row = FoundRow {
                id: s(&f.id),
                name: s(&f.name),
                meta: s(meta),
                action: s(action),
                note: s(note),
                primary: primary && action == "add",
                busy: a.adding.as_deref() == Some(f.id.as_str()),
            };
            if action == "add" {
                primary = false;
            }
            row
        })
        .collect();
    v.add_searching = a.searching;
    v.add_avahi = s(match a.avahi {
        Some(Presence::NotInstalled) => "missing",
        Some(Presence::NotRunning) => "off",
        Some(Presence::Running) => "on",
        None => "",
    });
    // Only where there's something to start. Not installed: what's missing, and no install
    // command, as for CUPS (D-84); `systemctl enable` would answer "Unit not found" (R1-4).
    v.avahi_command =
        s(if a.avahi == Some(Presence::NotRunning) { "sudo systemctl enable --now avahi-daemon" } else { "" });
    v.add_error = s(a.error.clone().unwrap_or_default());
    v.add_busy = a.adding.is_some();
    v.add_address_busy = a.adding.as_deref() == Some("address");
    let needs_driver = rows.iter().any(|f| !f.added && !f.driverless && f.ppd.is_none());
    v.driver_link = s(if needs_driver { lituus_print::drivers::OPENPRINTING } else { "" });
}

/// The page, and its lists apart (`rows`).
pub fn view(state: &State) -> (PrintersView, Rows) {
    let mut r = Rows::default();
    let mut v = PrintersView {
        error: s(state.error.clone().or(state.read.error.clone()).unwrap_or_default()),
        ..PrintersView::default()
    };
    let read = &state.read;
    if !state.loaded {
        v.state = s("loading");
        return (v, r);
    }
    add_view(state, &mut v, &mut r.found);
    v.elsewhere = s(read
        .elsewhere
        .as_deref()
        .map(|e| format!("Apps print through {e}, which Lituus doesn't manage."))
        .unwrap_or_default());
    if read.not_running {
        v.state = s("no-cups");
        // "Not running" said nothing true under "CUPS isn't installed".
        v.sub = s(if read.installed { "Not running" } else { "Not installed" });
        v.installed = read.installed;
        // Not installed: what's missing, and no install command (the owner, 2026-12-01, D-84).
        v.command = s(if read.installed { "sudo systemctl enable --now cups.socket" } else { "" });
        v.hero = HeroInfo {
            icon: s("printer"),
            name: s("Printing isn't set up"),
            meta: s(if read.installed { "CUPS isn't running" } else { "CUPS isn't installed" }),
            tone: s("warn"),
            detail: SharedString::default(),
        };
        return (v, r);
    }
    v.sub = s(sub(state));
    v.working = state.working;
    v.can_change = matches!(read.access, Access::Admin | Access::PkHelper);
    v.access = s(match read.access {
        Access::Unknown => "",
        Access::Admin => "admin",
        Access::PkHelper if read.agent => "password",
        Access::PkHelper => "no-agent",
        Access::None => "none",
    });
    let Some(p) = selected(state) else {
        v.state = s("empty");
        v.hero = HeroInfo {
            icon: s("printer"),
            name: s("No printers yet"),
            meta: s("Add one from your network or USB"),
            tone: s("muted"),
            detail: s(&read.snapshot.server),
        };
        return (v, r);
    };
    v.state = s("list");
    r.printers = read
        .snapshot
        .printers
        .iter()
        .map(|q| {
            let (meta, tone) = row_meta(state, q);
            PrinterRow { id: s(&q.name), name: s(q.title()), meta: s(meta), tone: s(tone), selected: q.name == p.name }
        })
        .collect();
    let default = is_default(state, p);
    let (words, tone) = state_words(state, p);
    let queued: Vec<&Job> = read.snapshot.jobs.iter().filter(|j| j.printer == p.name && !j.state.done()).collect();
    let mut meta = if failed_job(state, p).is_some() { "Paused after a job failed".to_owned() } else { words };
    if default {
        meta.push_str(" · your default printer");
    }
    if !queued.is_empty() {
        meta.push_str(&format!(" · {} in the queue", queued.len()));
    }
    let kind = match p.driver {
        Driver::Driverless => "driverless",
        Driver::Ppd(_) => "with a driver",
        Driver::Raw => "raw",
        Driver::Pdf => "cups-pdf",
    };
    v.hero = HeroInfo {
        icon: s("printer"),
        name: s(p.title()),
        meta: s(meta),
        tone: s(if tone == "warn" { "warn" } else { "accent" }),
        detail: s([read.snapshot.server.as_str(), kind]
            .iter()
            .filter(|t| !t.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" · ")),
    };
    v.name = s(p.title());
    v.id = s(&p.name);
    v.is_default = default;
    r.jobs = queued
        .iter()
        .map(|j| JobRow {
            id: j.id,
            name: s(if j.name.is_empty() { format!("Job {}", j.id) } else { j.name.clone() }),
            meta: s(job_meta(state, j)),
            can_cancel: j.mine || v.can_change,
            warn: is_failed(state, j),
        })
        .collect();
    let o = read.options.get(&p.name).cloned().unwrap_or_default();
    let paper = papers(&o);
    v.papers = model(paper.iter().map(|(_, l)| s(l)).collect());
    v.paper = paper
        .iter()
        .position(|(k, _)| *k == o.media.default)
        .or_else(|| paper.iter().position(|(_, l)| *l == lituus_print::media::name(&o.media.default)))
        .map_or(-1, |i| i as i32);
    v.sides = model(o.sides.supported.iter().map(|x| s(side_label(x))).collect());
    v.side = o.sides.supported.iter().position(|x| *x == o.sides.default).map_or(-1, |i| i as i32);
    v.qualities = model(o.quality.supported.iter().map(|x| s(quality_label(x))).collect());
    v.quality = o.quality.supported.iter().position(|x| *x == o.quality.default).map_or(-1, |i| i as i32);
    v.color_enabled = o.color_supported && o.color.supported.iter().any(|c| is_mono(c));
    v.color = if !o.color_supported || is_mono(&o.color.default) { 1 } else { 0 };
    v.color_note = s(if o.color_supported { "" } else { "This printer prints in black only" });
    v.has_options = !o.media.supported.is_empty() || !o.sides.supported.is_empty();
    v.address = s(address(&p.device_uri));
    v.driver = s(driver_text(p));
    v.can_test = p.driver != Driver::Raw;
    if let Some((title, text)) = pause_notice(state, p) {
        v.paused_title = s(title);
        v.paused_text = s(text);
    }
    (v, r)
}

thread_local! {
    // The lists (`rows`): a row replaced while it's clicked loses the click.
    static PRINTERS: rows::List<PrinterRow> = rows::List::default();
    static JOBS: rows::List<JobRow> = rows::List::default();
    static FOUND: rows::List<FoundRow> = rows::List::default();
}

/// The page's lists (`rows`), apart from its view.
#[derive(Debug, Default)]
pub struct Rows {
    pub printers: Vec<PrinterRow>,
    /// The selected printer's.
    pub jobs: Vec<JobRow>,
    /// The Add dialog's.
    pub found: Vec<FoundRow>,
}

/// Binds the page's lists, once.
pub fn bind_rows(window: &MainWindow) {
    let g = slint::ComponentHandle::global::<PrintersRows>(window);
    PRINTERS.with(|l| g.set_printers(rows::model(l)));
    JOBS.with(|l| g.set_jobs(rows::model(l)));
    FOUND.with(|l| g.set_found(rows::model(l)));
}

pub fn render(window: &MainWindow, state: &State) {
    let (v, r) = view(state);
    window.set_printers(v);
    // By key: a job that's done, or a printer that's found, doesn't move a click onto its
    // neighbour (R6-3).
    PRINTERS.with(|l| rows::show_by(l, r.printers, |p| p.id.clone()));
    JOBS.with(|l| rows::show_by(l, r.jobs, |j| j.id));
    FOUND.with(|l| rows::show_by(l, r.found, |f| f.id.clone()));
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use slint::Model;

    fn printer(name: &str, info: &str, uri: &str, driver: Driver) -> Printer {
        Printer {
            name: name.into(),
            info: info.into(),
            device_uri: uri.into(),
            driver,
            accepting: true,
            ..Printer::default()
        }
    }

    pub(crate) fn sample() -> State {
        let mut state = State { loaded: true, ..State::default() };
        state.read.access = Access::Admin;
        state.read.snapshot = Snapshot {
            server: "CUPS 2.4".into(),
            temporary: Vec::new(),
            printers: vec![
                printer("Brother", "Brother HL-L2350DW", "ipp://brother.local/ipp/print", Driver::Driverless),
                printer("HP", "HP OfficeJet Pro 8020", "ipp://hp-officejet.local/ipp/print", Driver::Driverless),
                printer("PDF", "Print to PDF", "cups-pdf:/", Driver::Pdf),
            ],
            default: Some("Brother".into()),
            jobs: vec![
                Job {
                    id: 4,
                    printer: "Brother".into(),
                    name: "invoice-2026-11.pdf".into(),
                    user: "me".into(),
                    mine: true,
                    state: JobState::Processing,
                    pages_done: 1,
                    pages: Some(2),
                    created: 1_795_659_060,
                    ..Job::default()
                },
                Job {
                    id: 5,
                    printer: "Brother".into(),
                    name: "report.odt".into(),
                    user: "anna".into(),
                    mine: false,
                    state: JobState::Pending,
                    pages: Some(12),
                    created: 1_795_659_120,
                    ..Job::default()
                },
            ],
        };
        let mut o = Options::default();
        o.media.supported = vec!["iso_a4_210x297mm".into(), "na_letter_8.5x11in".into(), "custom_min_3x5in".into()];
        o.media.default = "iso_a4_210x297mm".into();
        o.sides.supported = vec!["one-sided".into(), "two-sided-long-edge".into(), "two-sided-short-edge".into()];
        o.sides.default = "two-sided-long-edge".into();
        o.color.supported = vec!["monochrome".into()];
        o.color.default = "monochrome".into();
        o.quality.supported = vec!["draft".into(), "normal".into(), "high".into()];
        o.quality.default = "normal".into();
        state.read.options.insert("Brother".into(), o.clone());
        o.color.supported = vec!["monochrome".into(), "color".into()];
        o.color.default = "color".into();
        o.color_supported = true;
        state.read.options.insert("HP".into(), o);
        state.read.now = 1_795_660_000;
        state.read.missing.insert("HP".into());
        state
    }

    #[test]
    fn the_page_shows_the_default_printer_its_queue_and_options() {
        let (v, rows) = view(&sample());
        assert_eq!(v.state, "list");
        assert_eq!(v.sub, "2 printers and Print to PDF");
        assert_eq!(
            (v.hero.name.as_str(), v.hero.meta.as_str()),
            ("Brother HL-L2350DW", "Ready · your default printer · 2 in the queue")
        );
        assert_eq!(v.hero.detail, "CUPS 2.4 · driverless");
        let printers: Vec<_> = rows.printers.iter().map(|r| (r.name.to_string(), r.meta.to_string())).collect();
        assert_eq!(printers[0], ("Brother HL-L2350DW".into(), "Ready · your default".into()));
        assert_eq!(printers[1], ("HP OfficeJet Pro 8020".into(), "Not found on the network".into()));
        assert_eq!(printers[2], ("Print to PDF".into(), "Ready · cups-pdf".into()));
        let jobs: Vec<_> = rows.jobs.iter().map(|j| (j.name.to_string(), j.meta.to_string())).collect();
        assert_eq!(jobs[0].1, format!("Printing · page 1 of 2 · {}", when(1_795_659_060, 1_795_660_000, 0)));
        assert!(jobs[1].1.starts_with("Waiting · 12 pages · ") && jobs[1].1.ends_with(" · by anna"), "{jobs:?}");
        assert_eq!(v.papers.iter().map(|p| p.to_string()).collect::<Vec<_>>(), ["A4", "Letter"]);
        assert_eq!((v.paper, v.side, v.quality), (0, 1, 1));
        assert_eq!(
            v.sides.iter().map(|p| p.to_string()).collect::<Vec<_>>(),
            ["Off", "Long edge (book)", "Short edge (notepad)"]
        );
        assert!(!v.color_enabled && v.color == 1 && v.color_note == "This printer prints in black only");
        assert!(v.is_default && v.can_test && v.can_change);
        assert_eq!(status(&sample()), "2");
    }

    /// ↑↓ go through the printers from the one shown (the default before one is picked), and stop
    /// at the ends.
    #[test]
    fn the_arrows_go_through_the_printers() {
        let mut state = sample();
        let names: Vec<String> = state.read.snapshot.printers.iter().map(|p| p.name.clone()).collect();
        move_selection(&mut state, -10);
        assert_eq!(state.selected.as_deref(), Some(names[0].as_str()));
        move_selection(&mut state, 1);
        assert_eq!(state.selected.as_deref(), Some(names[1].as_str()));
        move_selection(&mut state, 10);
        assert_eq!(state.selected.as_ref(), names.last());
        let (_, rows) = view(&state);
        let selected: Vec<_> = rows.printers.iter().filter(|r| r.selected).map(|r| r.id.to_string()).collect();
        assert_eq!(selected.as_slice(), &names[names.len() - 1..]);
    }

    #[test]
    fn another_printer_can_be_made_the_default_and_says_it_isnt_found() {
        let mut state = sample();
        state.selected = Some("HP".into());
        let (v, rows) = view(&state);
        assert!(!v.is_default);
        assert_eq!((v.hero.meta.as_str(), v.hero.tone.as_str()), ("Not found on the network", "warn"));
        assert!(v.color_enabled && v.color == 0 && v.color_note.is_empty());
        assert_eq!(rows.jobs.len(), 0);
    }

    #[test]
    fn with_no_printers_the_page_says_none_yet() {
        let mut state = State { loaded: true, ..State::default() };
        state.read.snapshot.server = "CUPS 2.4".into();
        let (v, rows) = view(&state);
        assert_eq!((v.state.as_str(), v.sub.as_str()), ("empty", "No printers"));
        assert_eq!((v.hero.name.as_str(), v.hero.detail.as_str()), ("No printers yet", "CUPS 2.4"));
        assert_eq!(rows.printers.len(), 0);
        assert!(v.error.is_empty(), "{}", v.error);
        assert_eq!(status(&state), "");
    }

    #[test]
    fn without_cups_the_page_says_how_to_start_it_or_that_it_isnt_installed() {
        let mut state = State { loaded: true, ..State::default() };
        state.read.not_running = true;
        state.read.installed = true;
        let v = view(&state).0;
        assert_eq!((v.state.as_str(), v.command.as_str()), ("no-cups", "sudo systemctl enable --now cups.socket"));
        assert_eq!(status(&state), "Not running");
        // Not installed: no install command (D-84), and Add a printer is greyed out.
        state.read.installed = false;
        let v = view(&state).0;
        assert_eq!((v.state.as_str(), v.command.as_str(), v.can_change), ("no-cups", "", false));
        assert_eq!(status(&state), "missing");
        assert_eq!(view(&State::default()).0.state, "loading");
    }

    #[test]
    fn who_may_change_printers_shows() {
        let mut state = sample();
        state.read.access = Access::None;
        let (v, rows) = view(&state);
        assert!(!v.can_change && v.access == "none");
        // Other users' jobs need an admin; one's own never.
        let cancel: Vec<bool> = rows.jobs.iter().map(|j| j.can_cancel).collect();
        assert_eq!(cancel, [true, false]);
        state.read.access = Access::PkHelper;
        assert_eq!(view(&state).0.access, "no-agent");
        state.read.agent = true;
        assert_eq!(view(&state).0.access, "password");
    }

    #[test]
    fn the_add_dialog_lists_what_it_found_once_each() {
        let mut state = sample();
        state.add.open = true;
        state.add.avahi = Some(Presence::Running);
        let svc = |name: &str, kind: &str, txt: &[(&str, &str)]| Service {
            name: name.into(),
            kind: kind.into(),
            domain: "local".into(),
            host: format!("{}.local.", name.split(' ').next().unwrap().to_lowercase()),
            port: 631,
            interface: 2,
            txt: txt.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        };
        state.add.services = vec![
            svc("Canon TS5300 series", "_ipps._tcp", &[("urf", "V1.4"), ("uuid", "c")]),
            svc("Canon TS5300 series", "_ipp._tcp", &[("urf", "V1.4"), ("uuid", "c")]),
            svc("Brother HL-L2350DW", "_ipp._tcp", &[("pdl", "image/pwg-raster")]),
        ];
        state.read.snapshot.printers[0].device_uri = "ipp://Brother%20HL-L2350DW._ipp._tcp.local/".into();
        state.add.usb = vec![(
            Device {
                uri: "usb://Samsung/ML-2160".into(),
                id: "MFG:Samsung;MDL:ML-2160 Series;CMD:SPL;".into(),
                ..Device::default()
            },
            None,
            Some("splix"),
        )];
        let (v, rows) = view(&state);
        let found: Vec<_> = rows
            .found
            .iter()
            .map(|r| (r.name.to_string(), r.meta.to_string(), r.action.to_string(), r.primary))
            .collect();
        assert_eq!(
            found,
            [
                (
                    "Canon TS5300 series".into(),
                    "Network · canon.local · driverless, nothing to install".into(),
                    "add".into(),
                    true
                ),
                ("Brother HL-L2350DW".into(), "Network · brother.local · already added".into(), "added".into(), false),
                ("Samsung ML-2160 Series".into(), "USB · needs a driver: splix".into(), "install".into(), false),
            ]
        );
        assert_eq!(rows.found[2].note, "Install splix first");
        assert_eq!(v.driver_link, lituus_print::drivers::OPENPRINTING);
    }

    /// A change refused or failed after its first step says only part was made, and an add
    /// under a name cupsd has already says why nothing was added (R1-6, R4-14).
    #[test]
    fn half_done_changes_and_taken_names_are_said() {
        let refused =
            Error::Partly(Box::new(Error::NotAllowed("org.freedesktop.PolicyKit1.Error.NotAuthorized".into())));
        assert_eq!(problem(&refused, true), "The password wasn't given, so only part of the change was made.");
        let failed =
            Error::Partly(Box::new(Error::Ipp { status: 0x0504, message: "the printer didn't answer".into() }));
        assert_eq!(problem(&failed, true), "CUPS said: the printer didn't answer. Only part of the change was made.");
        assert_eq!(
            problem(&Error::Exists("Office".into()), false),
            "There's a printer named Office already, so nothing was added."
        );
    }

    /// Avahi installed and not started has a command that starts it; Avahi that isn't installed
    /// has none, and says so (R1-4).
    #[test]
    fn the_add_dialog_tells_avahi_not_running_from_not_installed() {
        let mut state = sample();
        state.add.open = true;
        state.add.avahi = Some(Presence::NotRunning);
        let v = view(&state);
        assert_eq!(
            (v.add_avahi.as_str(), v.avahi_command.as_str()),
            ("off", "sudo systemctl enable --now avahi-daemon")
        );
        state.add.avahi = Some(Presence::NotInstalled);
        let v = view(&state);
        assert_eq!((v.add_avahi.as_str(), v.avahi_command.as_str()), ("missing", ""));
        state.add.avahi = Some(Presence::Running);
        assert_eq!(view(&state).add_avahi, "on");
    }

    /// Through cups-pk-helper a new printer isn't named as one of cupsd's temporary queues, which
    /// would stay temporary and go minutes later (R1-2); an admin's add takes it over (R1-8).
    #[test]
    fn a_new_printer_isnt_named_as_a_temporary_queue() {
        let mut state = sample();
        state.read.snapshot.temporary = vec!["Canon_TS5300_series".into()];
        state.read.access = Access::PkHelper;
        assert_eq!(lituus_print::queue_name("Canon TS5300 series", &taken(&state)), "Canon_TS5300_series_2");
        // An admin's add takes it over (R1-8).
        state.read.access = Access::Admin;
        assert_eq!(lituus_print::queue_name("Canon TS5300 series", &taken(&state)), "Canon_TS5300_series");
    }

    /// An address that's a printer's already isn't added a second time, as a found printer
    /// that's added isn't (R1-10).
    #[test]
    fn an_address_thats_added_already_isnt_added_again() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut state = sample();
        state.commands = Some(tx);
        open_add(&mut state);
        while rx.try_recv().is_ok() {}
        act(&mut state, "add-address", 0, "hp-officejet.local");
        assert_eq!(state.add.error.as_deref(), Some("That printer is added already, as “HP OfficeJet Pro 8020”."));
        assert!(rx.try_recv().is_err() && state.add.adding.is_none());
        act(&mut state, "add-address", 0, "canon.local");
        assert!(matches!(rx.try_recv(), Ok(Command::Add { .. })));
    }

    /// The page's clicks become the worker's commands: one's own job is cancelled as itself,
    /// anyone else's the way changes are made; the dialog looks for printers while it's open.
    #[test]
    fn the_page_asks_the_worker() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut state = sample();
        state.commands = Some(tx);
        act(&mut state, "cancel", 4, "");
        act(&mut state, "cancel", 5, "");
        act(&mut state, "add-open", 0, "");
        act(&mut state, "add-close", 0, "");
        act(&mut state, "resume", 0, "");
        shown(&mut state, true);
        shown(&mut state, true);
        let got: Vec<String> = std::iter::from_fn(|| rx.try_recv().ok()).map(|c| format!("{c:?}")).collect();
        assert_eq!(
            got,
            [
                "Change(Cancel { job: 4, mine: true })",
                "Change(Cancel { job: 5, mine: false })",
                "Look(1)",
                "StopLooking",
                "Change(Resume(\"Brother\"))",
                "Shown(true)"
            ]
        );
        assert!(state.working);
    }

    /// A printer someone paused says so, and since when; with a reason, it quotes it; Resume is
    /// beside it, for those who may change printers (D-114, S-413).
    #[test]
    fn a_paused_printer_says_why_and_has_resume() {
        let mut state = sample();
        assert_eq!((status(&state).as_str(), paused(&state)), ("2", false));
        assert_eq!(view(&state).0.paused_title, "");
        let brother = &mut state.read.snapshot.printers[0];
        brother.state = PrinterState::Stopped;
        brother.reasons = vec!["paused".into()];
        brother.message = "Paused".into();
        // 01:20 UTC, before the sample's jobs were sent.
        brother.state_since = 1_795_659_060 - 51 * 60;
        let (v, rows) = view(&state);
        assert_eq!(v.paused_title, "Paused since 01:20");
        assert_eq!(
            v.paused_text,
            "Someone paused it, with cupsdisable or another printer app. Jobs wait in the queue until it's resumed."
        );
        assert!(v.can_change);
        assert_eq!(
            (v.hero.meta.as_str(), v.hero.tone.as_str()),
            ("Paused · your default printer · 2 in the queue", "warn")
        );
        assert_eq!(rows.printers[0].meta, "Paused · your default");
        assert_eq!(rows.jobs[0].meta, "Printing · page 1 of 2 · 02:11");
        assert!(!rows.jobs[0].warn);
        assert_eq!((status(&state).as_str(), paused(&state)), ("paused", true));

        // With a reason (cupsdisable -r), and refusing jobs too (cupsreject).
        let brother = &mut state.read.snapshot.printers[0];
        brother.message = "Swapping the toner".into();
        brother.accepting = false;
        brother.state_since = 0;
        let v = view(&state).0;
        assert_eq!(v.paused_title, "Paused");
        assert_eq!(
            v.paused_text,
            "Someone paused it: “Swapping the toner.” Jobs wait in the queue until it's resumed. New jobs are refused too."
        );

        // Not paused, but refusing jobs.
        let brother = &mut state.read.snapshot.printers[0];
        brother.state = PrinterState::Idle;
        brother.reasons.clear();
        brother.message = "Rejecting Jobs".into();
        let v = view(&state).0;
        assert_eq!(v.paused_title, "Not taking jobs");
        assert_eq!(
            v.paused_text,
            "Someone set it to refuse new jobs, with cupsreject or another printer app. Resume lets it take them again."
        );
        assert_eq!(status(&state), "2", "the sidebar says paused only while one is");
    }

    /// When CUPS stops a printer because a job couldn't be sent, the notice quotes CUPS and names
    /// the job, which says so in the queue (D-114, S-414); a job of another printer with the same
    /// words isn't it.
    #[test]
    fn a_printer_cups_stopped_names_the_job_that_failed() {
        let mut state = sample();
        let message = "The printer is not responding.";
        let brother = &mut state.read.snapshot.printers[0];
        brother.state = PrinterState::Stopped;
        brother.reasons = vec!["paused".into()];
        brother.message = message.into();
        state.read.snapshot.jobs[0].state = JobState::Pending;
        state.read.snapshot.jobs[0].printer_message = message.into();
        let (v, rows) = view(&state);
        assert_eq!(v.paused_title, "CUPS paused it after a job failed");
        assert_eq!(
            v.paused_text,
            "invoice-2026-11.pdf couldn't be sent: “The printer is not responding.” Resume once the printer is on and on \
             the network; the job is tried again."
        );
        assert_eq!(v.hero.meta, "Paused after a job failed · your default printer · 2 in the queue");
        let (failed, waiting) = (rows.jobs[0].clone(), rows.jobs[1].clone());
        assert_eq!((failed.meta.as_str(), failed.warn), ("Couldn't be sent · 2 pages · 02:11", true));
        assert_eq!((waiting.meta.as_str(), waiting.warn), ("Waiting · 12 pages · 02:12 · by anna", false));

        // Not answering on the network either: still Paused, in the list too.
        state.read.missing.insert("Brother".into());
        assert_eq!(view(&state).1.printers[0].meta, "Paused · your default");
        state.read.missing.remove("Brother");

        // Resumed, and paused again by CUPS since: said, with when (R1-9). Paused before the
        // Resume (a read from before it): as it was.
        let now = state.read.now;
        state.resumed = Some(("Brother".into(), now - 120));
        state.read.snapshot.printers[0].state_since = now - 60;
        let v = view(&state).0;
        assert_eq!(v.paused_title, "Paused again at 02:25");
        assert!(v.paused_text.starts_with("invoice-2026-11.pdf still couldn't be sent: "), "{}", v.paused_text);
        state.read.snapshot.printers[0].state_since = now - 180;
        assert_eq!(view(&state).0.paused_title, "CUPS paused it after a job failed");
        state.resumed = None;

        // On USB: connected rather than on the network.
        state.read.snapshot.printers[0].device_uri = "usb://Brother/HL-L2350DW".into();
        assert!(view(&state).0.paused_text.contains("once the printer is on and connected;"));

        // The job left the queue (cancelled): CUPS's message is quoted as a reason.
        state.read.snapshot.jobs.remove(0);
        let v = view(&state).0;
        assert_eq!(v.paused_title, "Paused");
        assert!(v.paused_text.starts_with("Someone paused it: “The printer is not responding.”"), "{}", v.paused_text);
    }

    /// What the worker finds for a dialog that was closed, or opened again since, is dropped; an
    /// add that fails after its dialog was closed says so on the page (R1-10).
    #[test]
    fn the_workers_answers_reach_the_right_dialog() {
        let mut state = sample();
        open_add(&mut state);
        let first = state.add.generation;
        add(&mut state, "address".into(), NewPrinter { name: "Lost".into(), ..NewPrinter::default() }, None);
        close_add(&mut state);
        open_add(&mut state);
        let second = state.add.generation;
        handle(&mut state, Event::Dialog(first, Box::new(|a: &mut Add| a.searching = false)));
        assert!(state.add.searching, "an earlier dialog's news is dropped");
        handle(&mut state, Event::Dialog(second, Box::new(|a: &mut Add| a.searching = false)));
        assert!(!state.add.searching);
        let failed = Err("CUPS couldn't set it up: no.".to_string());
        handle(&mut state, Event::Added { generation: first, name: "Lost".into(), result: failed });
        assert_eq!((state.add.error.as_deref(), state.error.as_deref()), (None, Some("CUPS couldn't set it up: no.")));
        add(&mut state, "address".into(), NewPrinter { name: "Office".into(), ..NewPrinter::default() }, None);
        assert_eq!(state.add.adding.as_deref(), Some("address"));
        handle(&mut state, Event::Added { generation: second, name: "Office".into(), result: Ok(()) });
        assert!(!state.add.open && state.add.adding.is_none());
        assert_eq!(state.selected.as_deref(), Some("Office"));
    }

    /// Without a way to change printers, a change says why; a test page and one's own job need none.
    #[test]
    fn without_rights_a_change_says_why() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let client = Client::new("/nonexistent/cups.sock", "me");
        let got = runtime.block_on(run_change(&client, None, &Change::Remove("Brother".into())));
        assert_eq!(got.unwrap_err(), problem(&Error::NotAllowed(String::new()), false));
        let own = runtime.block_on(run_change(&client, None, &Change::Cancel { job: 4, mine: true }));
        assert_eq!(own.unwrap_err(), "CUPS isn't running.");
    }

    #[test]
    fn times_and_addresses_read_well() {
        // 2026-11-26 02:11 UTC.
        assert_eq!(when(1_795_659_060, 1_795_660_000, 0), "02:11");
        assert_eq!(when(1_795_659_060, 1_795_660_000, 3600), "03:11");
        assert_eq!(when(1_795_659_060 - 86_400, 1_795_660_000, 0), "25 Nov 02:11");
        assert_eq!(parse_offset("+0100"), Some(3600));
        assert_eq!(parse_offset("-0530"), Some(-19_800));
        assert_eq!(
            address("ipps://Brother%20HL-L2350DW._ipps._tcp.local/"),
            "ipps://Brother HL-L2350DW._ipps._tcp.local/"
        );
        assert_eq!(host_port("ipp://brother.local/ipp/print"), Some(("brother.local".into(), 631)));
        assert_eq!(host_port("socket://10.0.0.5:9101"), Some(("10.0.0.5".into(), 9101)));
        // CUPS's own default ports for http and https addresses, not IPP's (R1-7).
        assert_eq!(host_port("http://printer.local/ipp"), Some(("printer.local".into(), 80)));
        assert_eq!(host_port("https://printer.local/ipp"), Some(("printer.local".into(), 443)));
        assert_eq!(host_port("ipp://[fe80::1]:8631/ipp"), Some(("fe80::1".into(), 8631)));
        assert_eq!(host_port("ipps://Brother%20HL._ipps._tcp.local/"), None);
        assert_eq!(host_port("usb://Brother/HL?serial=1"), None);
    }
}
