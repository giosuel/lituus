//! Files over Bluetooth: "Send files…" on a device, with its progress dialog, and the dialog for
//! a file a device sends. A thread talks to obexd on the session bus; received files are moved
//! from obexd's folder to the Downloads folder once complete.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use lituus_bt::obex::safe_name;
use lituus_bt::{IncomingFile, Obex, ObexEvent, Transfer};
use tokio::sync::mpsc;

use crate::{FileRow, FilesView, MainWindow, model, update};

pub enum Command {
    Send {
        address: String,
        device: String,
        files: Vec<PathBuf>,
    },
    Cancel,
    /// The answer to the incoming file: accept it, and whether to always accept from its sender.
    Answer {
        accept: bool,
        always: bool,
    },
}

/// A device was forgotten: "Always accept files" from it ends too (the Fable review's S1-1).
pub fn forget(state: &State, address: &str) {
    let _ = state.accept_from.set(address, false);
}

/// Who files are always accepted from, by Bluetooth address, kept in config.toml: the thread
/// that answers pushes reads it, and a device's "Always accept files" switch on the Bluetooth
/// page shows and changes it (T-188). A clone is the same list.
#[derive(Clone, Default)]
pub struct AcceptFrom {
    list: Arc<Mutex<Vec<String>>>,
    /// Where it's saved; none in tests.
    path: Option<PathBuf>,
}

impl AcceptFrom {
    pub(crate) fn new(list: Vec<String>, path: Option<PathBuf>) -> Self {
        let list = list.into_iter().filter(|a| !a.is_empty()).collect();
        Self { list: Arc::new(Mutex::new(list)), path }
    }

    /// Files from this address are taken without asking. An unknown (empty) one never is (S1-3).
    pub fn has(&self, address: &str) -> bool {
        !address.is_empty()
            && self.list.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|a| a.eq_ignore_ascii_case(address))
    }

    /// Adds the address or takes it off, and saves the list if that changed it. The change holds
    /// even when config.toml can't be written, until Lituus quits: turning it off is what keeps
    /// files from being taken without asking.
    pub fn set(&self, address: &str, on: bool) -> std::io::Result<()> {
        let mut list = self.list.lock().unwrap_or_else(PoisonError::into_inner);
        let before = list.len();
        if on && !address.is_empty() && !list.iter().any(|a| a.eq_ignore_ascii_case(address)) {
            list.push(address.to_owned());
        } else if !on {
            list.retain(|a| !a.eq_ignore_ascii_case(address));
        }
        match &self.path {
            // Saved while it's locked, so two changes are saved in the order they were made.
            Some(path) if list.len() != before => {
                crate::config::set_list(path, "bluetooth", "accept_files_from", &list)
            }
            _ => Ok(()),
        }
    }
}

/// "Always accept" goes up to this size: a larger file, or one whose size the sender didn't
/// give, is asked about all the same (S2-8, R5-2).
const ALWAYS_UP_TO: u64 = 1 << 30;

/// What becomes of a file a device pushes.
#[derive(Debug, PartialEq)]
enum Decision {
    /// Not from a paired device: refused, without bringing the window up.
    Refuse,
    /// From a device the user always accepts files from.
    Take,
    Ask,
}

/// Only a device paired with this computer, and not blocked, may send files (D-91; the Fable
/// review's S1-2): from any other device nearby, a push is refused. An unknown (empty) address
/// is never paired, and never always accepted (S1-3). `always`: the sender is on the list.
fn decide(paired: bool, always: bool, address: &str, size: Option<u64>) -> Decision {
    if !paired || address.is_empty() {
        Decision::Refuse
    } else if always && size.is_some_and(|n| n <= ALWAYS_UP_TO) {
        Decision::Take
    } else {
        Decision::Ask
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sending {
    pub device: String,
    pub transfers: Vec<Transfer>,
    /// Still connecting to the device: the files are waiting (R5-4).
    pub connecting: bool,
}

impl Sending {
    /// Connecting, or files are still on their way.
    pub fn running(&self) -> bool {
        self.connecting || !self.transfers.iter().all(Transfer::done)
    }
}

/// A send connecting to its device. obexd's CreateSession takes seconds (a phone out of range),
/// so it runs on a task of its own, and the files thread answers everything else meanwhile: a
/// file a device sends, Cancel, progress (R5-4).
struct Connecting {
    /// Which send it is: the result of one cancelled meanwhile is cleared away.
    id: u64,
    device: String,
    files: Vec<PathBuf>,
    /// Cancelled before its files were queued: they never go.
    cancelled: Arc<AtomicBool>,
    /// What obexd said about the send's transfers before the task said which they are: a small
    /// file can be through by then.
    early: Vec<(String, Option<String>, Option<u64>)>,
}

/// A send's connection: its id, and its session and transfers.
type Connected = (u64, Result<(String, Vec<String>), lituus_bt::Error>);

/// Where obexd keeps the transfers of the files it sends (those it receives are under
/// `…/server/`).
const SENT: &str = "/org/bluez/obex/client/";

/// Connects to the device and queues the files, on a task of its own; the result comes to `done`.
fn connect(obex: &Obex, address: String, c: &Connecting, done: &mpsc::UnboundedSender<Connected>) {
    let (obex, files, cancelled, done, id) = (obex.clone(), c.files.clone(), c.cancelled.clone(), done.clone(), c.id);
    tokio::spawn(async move {
        let result = match obex.connect(&address).await {
            // Cancelled while it connected: nothing goes.
            Ok(session) if cancelled.load(Ordering::SeqCst) => {
                let _ = obex.close(&session).await;
                return;
            }
            Ok(session) => obex.push(&session, &files).await.map(|transfers| (session, transfers)),
            Err(e) => Err(e),
        };
        let _ = done.send((id, result));
    });
}

/// The files of a send, as they wait for the connection.
fn waiting_files(files: &[PathBuf]) -> Vec<Transfer> {
    files
        .iter()
        .map(|file| Transfer {
            name: file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            size: std::fs::metadata(file).map(|m| m.len()).unwrap_or(0),
            status: "queued".into(),
            ..Transfer::default()
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Incoming {
    pub device: String,
    pub address: String,
    pub name: String,
    /// As the sender said, if it did.
    pub size: Option<u64>,
    pub kind: String,
    /// Where it goes, as shown.
    pub folder: String,
}

#[derive(Default)]
pub struct State {
    pub sending: Option<Sending>,
    /// The dialog for the transfer is hidden; it carries on.
    pub hidden: bool,
    pub incoming: Option<Incoming>,
    pub always: bool,
    /// The last thing to tell: the files received, or why sending failed.
    pub note: Option<String>,
    pub accept_from: AcceptFrom,
    commands: Option<mpsc::UnboundedSender<Command>>,
}

impl State {
    pub fn send(&self, command: Command) {
        if let Some(tx) = &self.commands {
            let _ = tx.send(command);
        }
    }
}

fn post(weak: &slint::Weak<MainWindow>, change: impl FnOnce(&mut State) + Send + 'static) {
    let w = weak.clone();
    let _ = weak.upgrade_in_event_loop(move |_| update(&w, |app| change(&mut app.files)));
}

/// Where received files go: `$XDG_DOWNLOAD_DIR`, else the Downloads folder in user-dirs.dirs
/// (where xdg-user-dirs keeps it, in the user's language), else ~/Downloads.
pub fn downloads() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if let Some(dir) = std::env::var_os("XDG_DOWNLOAD_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| home.join(".config"), PathBuf::from);
    std::fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| user_dir(&text, "XDG_DOWNLOAD_DIR", &home))
        .unwrap_or_else(|| home.join("Downloads"))
}

/// A folder from user-dirs.dirs: `KEY="$HOME/Downloads"` or `KEY="/absolute/path"`.
fn user_dir(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let value = text.lines().find_map(|line| line.trim().strip_prefix(key)?.trim_start().strip_prefix('='))?;
    let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None if value.starts_with('/') => PathBuf::from(value),
        None => return None,
    };
    Some(path)
}

/// Asks for files (the desktop's dialog), then sends them.
pub fn choose_and_send(weak: slint::Weak<MainWindow>, address: String, device: String) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a tokio runtime");
        let chosen = runtime.block_on(crate::portal::open_files(&format!("Send files to {device}")));
        let w = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| {
            update(&w, |app| match chosen {
                Ok(files) if !files.is_empty() => app.files.send(Command::Send { address, device, files }),
                Ok(_) => {}
                Err(e) => app.files.note = Some(format!("{e}.")),
            })
        });
    });
}

/// The name the Bluetooth page knows a device by.
fn device_name(app: &crate::App, address: &str) -> String {
    app.bt
        .snapshot
        .as_ref()
        .and_then(|s| s.devices.iter().find(|d| d.address.eq_ignore_ascii_case(address)))
        .map_or_else(|| address.to_owned(), |d| d.alias.clone())
}

/// A device wants to send a file: ask. In the background or the tray the window isn't shown,
/// and obexd gives up waiting, so it's brought up, as for a Wi-Fi password.
fn ask(window: &MainWindow, incoming: Incoming) {
    crate::APP.with(|app| {
        let mut app = app.borrow_mut();
        let device = device_name(&app, &incoming.address);
        app.files.incoming = Some(Incoming { device, ..incoming });
        app.files.always = false;
    });
    crate::show_for_question(window);
    crate::render(window);
}

/// Tells the Bluetooth page whether obexd is there: without it, sending and receiving files are
/// greyed out (R5-3).
fn tell_installed(weak: &slint::Weak<MainWindow>, installed: bool) {
    let w = weak.clone();
    let _ = weak.upgrade_in_event_loop(move |_| update(&w, |app| app.bt.obexd_missing = !installed));
}

/// How often a missing obexd is looked for again: it's there once its package is installed.
const RECHECK: Duration = Duration::from_secs(10);

/// Starts the thread; without a session bus files simply can't be sent or received, and without
/// obexd the page says so.
pub fn spawn(weak: slint::Weak<MainWindow>, always: Vec<String>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let accept_from = AcceptFrom::new(always, Some(crate::config::path()));
    let always = accept_from.clone();
    crate::APP.with(|app| {
        let mut app = app.borrow_mut();
        app.files.commands = Some(tx);
        // Also without obexd: the page's switches show the list all the same.
        app.files.accept_from = accept_from.clone();
        app.bt.accept_from = accept_from;
    });
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a tokio runtime");
        runtime.block_on(async move {
            let Ok(obex) = Obex::session().await else { return };
            let Ok(mut events) = obex.follow().await else { return };
            // Not "Bluetooth isn't running" on the first send: greyed out at once (R5-3).
            let mut installed = obex.installed().await.unwrap_or(true);
            let mut checked = Instant::now();
            if !installed {
                tell_installed(&weak, false);
            }
            // Without the agent (another app has one), files can still be sent. Without obexd,
            // it's registered once obexd is installed (below).
            let _ = obex.register_agent().await;
            // Who's paired, asked on each push; without BlueZ nothing is.
            let bluez = lituus_bt::Client::system().await.ok();
            let mut waiting: Option<IncomingFile> = None;
            let mut receiving = Receiving::default();
            // What's being sent, and its obexd session.
            let mut sending: Vec<Transfer> = Vec::new();
            let mut session: Option<String> = None;
            let mut connecting: Option<Connecting> = None;
            let (connected, mut connections) = mpsc::unbounded_channel::<Connected>();
            let mut sends = 0;
            // Sent files obexd dropped, and since when: how they ended comes as an event.
            let mut gone: HashMap<String, Instant> = HashMap::new();
            let mut tick = tokio::time::interval(Duration::from_millis(300));
            loop {
                tokio::select! {
                    // What obexd said first: a transfer seen gone may have said how it ended.
                    biased;
                    Some(event) = events.recv() => match event {
                        ObexEvent::Push(file) => {
                            let snapshot = match &bluez { Some(b) => b.snapshot().await.ok(), None => None };
                            let sender = snapshot.as_ref().and_then(|s| s.devices.iter().find(|d| d.address.eq_ignore_ascii_case(&file.address)));
                            let paired = sender.is_some_and(|d| d.paired && !d.blocked);
                            let device = sender.map(|d| d.alias.clone()).filter(|a| !a.is_empty()).unwrap_or_else(|| file.address.clone());
                            match decide(paired, always.has(&file.address), &file.address, file.size) {
                                Decision::Refuse => {
                                    // One no longer paired (or blocked) isn't always accepted either.
                                    let _ = always.set(&file.address, false);
                                    file.reject();
                                    let from = if device.is_empty() { "an unknown device".to_owned() } else { device };
                                    let note = format!("Refused a file from {from}: only paired devices can send files");
                                    post(&weak, move |s| s.note = Some(note));
                                    continue;
                                }
                                Decision::Take => {
                                    let name = file.name.clone();
                                    if let Some(note) = receiving.accept(file, &name) {
                                        post(&weak, move |s| s.note = Some(note));
                                    }
                                    continue;
                                }
                                Decision::Ask => {}
                            }
                            let incoming = Incoming { device: String::new(), address: file.address.clone(), name: file.name.clone(), size: file.size, kind: file.kind.clone(), folder: shorten(&downloads()) };
                            if let Some(old) = waiting.replace(file) {
                                old.reject();
                            }
                            let _ = weak.upgrade_in_event_loop(move |window| ask(&window, incoming));
                        }
                        ObexEvent::Cancel => {
                            waiting = None;
                            post(&weak, |s| s.incoming = None);
                        }
                        ObexEvent::Changed { transfer, status, transferred } => {
                            if let Some(t) = sending.iter_mut().find(|t| t.path == transfer && !t.done()) {
                                progress(t, status.as_deref(), transferred);
                                if sending.iter().all(Transfer::done) && let Some(s) = session.take() {
                                    let _ = obex.close(&s).await;
                                }
                                let list = sending.clone();
                                post(&weak, move |s| if let Some(sending) = &mut s.sending { sending.transfers = list; });
                            } else if let Some(c) = connecting.as_mut().filter(|_| transfer.starts_with(SENT)) {
                                c.early.push((transfer, status, transferred));
                            } else {
                                // More than the sender said: stopped, rather than left to fill
                                // the disk. It ends as "error", and its file is cleared away (R5-2).
                                if transferred.is_some_and(|n| receiving.overrun(&transfer, n)) {
                                    let _ = obex.cancel(&transfer).await;
                                }
                                if let Some(status) = status
                                    && let Some(note) = receiving.ended(&transfer, &status, &downloads())
                                {
                                    post(&weak, move |s| s.note = Some(note));
                                }
                            }
                        }
                    },
                    Some(command) = rx.recv() => match command {
                        Command::Answer { accept, always: keep } => {
                            if let Some(file) = waiting.take() {
                                if accept {
                                    if keep {
                                        let _ = always.set(&file.address, true);
                                    }
                                    let name = file.name.clone();
                                    if let Some(note) = receiving.accept(file, &name) {
                                        post(&weak, move |s| s.note = Some(note));
                                    }
                                } else {
                                    file.reject();
                                }
                            }
                            post(&weak, |s| s.incoming = None);
                        }
                        Command::Send { device, .. } if connecting.is_some() || sending.iter().any(|t| !t.done()) => {
                            // One send at a time: the one running comes back, to be waited for or cancelled.
                            let note = format!("Still sending files: cancel them first to send to {device}");
                            post(&weak, move |s| { s.hidden = false; s.note = Some(note); });
                        }
                        Command::Send { address, device, files } => {
                            // The dialog at once, connecting, with Cancel (R5-4).
                            sends += 1;
                            let c = Connecting { id: sends, device: device.clone(), files, cancelled: Arc::default(), early: Vec::new() };
                            connect(&obex, address, &c, &connected);
                            let transfers = waiting_files(&c.files);
                            connecting = Some(c);
                            post(&weak, move |s| { s.sending = Some(Sending { device, transfers, connecting: true }); s.hidden = false; });
                        }
                        Command::Cancel => {
                            // Still connecting: its files never go (see `connect`).
                            if let Some(c) = connecting.take() {
                                c.cancelled.store(true, Ordering::SeqCst);
                            }
                            for t in sending.iter().filter(|t| !t.done()) {
                                let _ = obex.cancel(&t.path).await;
                            }
                            if let Some(s) = session.take() {
                                let _ = obex.close(&s).await;
                            }
                            sending.clear();
                            post(&weak, |s| s.sending = None);
                        }
                    },
                    Some((id, result)) = connections.recv() => {
                        let Some(c) = connecting.take_if(|c| c.id == id) else {
                            // Cancelled after its files were queued: they're stopped.
                            if let Ok((s, transfers)) = result {
                                for t in &transfers {
                                    let _ = obex.cancel(t).await;
                                }
                                let _ = obex.close(&s).await;
                            }
                            continue;
                        };
                        match result {
                            Ok((s, transfers)) => {
                                if let Some(old) = session.replace(s) {
                                    let _ = obex.close(&old).await;
                                }
                                sending.clear();
                                gone.clear();
                                for (t, queued) in transfers.iter().zip(waiting_files(&c.files)) {
                                    let queued = Transfer { path: t.clone(), ..queued };
                                    sending.push(obex.transfer(t).await.ok().flatten().unwrap_or(queued));
                                }
                                // What obexd said meanwhile.
                                for (transfer, status, transferred) in c.early {
                                    if let Some(t) = sending.iter_mut().find(|t| t.path == transfer && !t.done()) {
                                        progress(t, status.as_deref(), transferred);
                                    }
                                }
                                if sending.iter().all(Transfer::done) && let Some(s) = session.take() {
                                    let _ = obex.close(&s).await;
                                }
                                let (list, device) = (sending.clone(), c.device);
                                post(&weak, move |s| s.sending = Some(Sending { device, transfers: list, connecting: false }));
                            }
                            Err(e) => {
                                if matches!(e, lituus_bt::Error::NoObexd) {
                                    installed = false;
                                    tell_installed(&weak, false);
                                }
                                let note = format!("Couldn't send to {}: {e}", c.device);
                                post(&weak, move |s| { s.sending = None; s.note = Some(note); });
                            }
                        }
                    },
                    _ = tick.tick() => {
                        // obexd installed meanwhile: asking starts it, and it takes files from then on.
                        if !installed && checked.elapsed() >= RECHECK {
                            checked = Instant::now();
                            if obex.installed().await.unwrap_or(false) {
                                installed = true;
                                let _ = obex.register_agent().await;
                                tell_installed(&weak, true);
                            }
                        }
                        // Progress of what's being sent, between obexd's reports.
                        if sending.iter().any(|t| !t.done()) {
                            for t in sending.iter_mut().filter(|t| !t.done()) {
                                match obex.transfer(&t.path).await {
                                    Ok(Some(now)) => {
                                        gone.remove(&t.path);
                                        progress(t, Some(now.status.as_str()), Some(now.transferred));
                                        if now.size > 0 {
                                            t.size = now.size;
                                        }
                                    }
                                    // Dropped without a word for a while: obexd went away.
                                    Ok(None) if gone.entry(t.path.clone()).or_insert_with(Instant::now).elapsed() > GONE => {
                                        t.status = "error".into();
                                    }
                                    _ => {}
                                }
                            }
                            if sending.iter().all(Transfer::done) && let Some(s) = session.take() {
                                let _ = obex.close(&s).await;
                            }
                            let list = sending.clone();
                            post(&weak, move |s| if let Some(sending) = &mut s.sending { sending.transfers = list; });
                        }
                        // Received files whose transfer obexd dropped without saying how they ended.
                        for transfer in receiving.transfers() {
                            if let Ok(now) = obex.transfer(&transfer).await
                                && let Some(note) = receiving.seen(&transfer, now.is_some(), Instant::now(), &downloads())
                            {
                                post(&weak, move |s| s.note = Some(note));
                            }
                        }
                    },
                }
            }
        });
    });
}

/// How long a transfer obexd dropped waits for word of how it ended. It's on its way when the
/// transfer is found gone; longer means obexd went away.
const GONE: Duration = Duration::from_secs(1);

/// What obexd says about a file being sent.
fn progress(t: &mut Transfer, status: Option<&str>, transferred: Option<u64>) {
    if let Some(n) = transferred {
        t.transferred = n;
    }
    if let Some(status) = status.filter(|s| !s.is_empty()) {
        t.status = status.into();
    }
    if t.status == "complete" {
        t.transferred = t.size;
    }
}

/// A file being received.
#[derive(Debug)]
struct Received {
    /// obexd's transfer: one for all the files a device sends in one go.
    transfer: String,
    /// Where obexd writes it.
    path: PathBuf,
    name: String,
    /// As the sender said, if it did.
    size: Option<u64>,
    /// Since when its transfer is gone.
    gone: Option<Instant>,
}

/// How receiving a file went.
#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    Received,
    NotMoved(String),
    Failed,
}

/// The files being received, in the order they were accepted, until obexd says how each ended;
/// and how the files of the last batch went, for the note.
#[derive(Debug, Default)]
struct Receiving {
    files: Vec<Received>,
    batch: Option<String>,
    outcomes: Vec<(String, Outcome)>,
}

impl Receiving {
    /// Accepts a file, and gives a note if obexd's folder can't take it.
    fn accept(&mut self, file: IncomingFile, name: &str) -> Option<String> {
        let (transfer, size) = (file.transfer.clone(), file.size);
        match file.accept(name) {
            Ok(path) => {
                self.files.push(Received { transfer, path, name: name.to_owned(), size, gone: None });
                None
            }
            Err(e) => Some(format!("Couldn't receive {}: {e}", safe_name(name))),
        }
    }

    /// The transfers with files waiting.
    fn transfers(&self) -> Vec<String> {
        let mut list: Vec<String> = self.files.iter().map(|f| f.transfer.clone()).collect();
        list.dedup();
        list
    }

    /// Whether a transfer's file came past the size its sender gave. obexd writes whatever comes,
    /// so this is what holds a sender to its size, and "Always accept" to 1 GB (R5-2).
    fn overrun(&self, transfer: &str, transferred: u64) -> bool {
        self.files.iter().find(|f| f.transfer == transfer).and_then(|f| f.size).is_some_and(|size| transferred > size)
    }

    /// A transfer's status changed. A device's files come one after another over one transfer,
    /// each with its own end: "complete" or "error" ends the first file still waiting on it.
    fn ended(&mut self, transfer: &str, status: &str, downloads: &Path) -> Option<String> {
        let ok = match status {
            "complete" => true,
            "error" => false,
            _ => return None,
        };
        let i = self.files.iter().position(|f| f.transfer == transfer)?;
        Some(self.settle(i, ok, downloads))
    }

    /// Whether a transfer is still there. One gone for a while without an end (the device
    /// went before it sent the file, or obexd went away) leaves its files as they are on disk:
    /// whole if they have the size the sender said.
    fn seen(&mut self, transfer: &str, there: bool, now: Instant, downloads: &Path) -> Option<String> {
        let mut note = None;
        while let Some(i) = self.files.iter().position(|f| f.transfer == transfer) {
            let f = &mut self.files[i];
            if there {
                f.gone = None;
                return note;
            }
            if now.duration_since(*f.gone.get_or_insert(now)) < GONE {
                return note;
            }
            let ok = std::fs::metadata(&f.path).is_ok_and(|m| m.len() > 0 && f.size.is_none_or(|n| m.len() == n));
            note = Some(self.settle(i, ok, downloads));
        }
        note
    }

    /// Moves a received file to the Downloads folder, or removes what's left of a failed one;
    /// gives the note for its batch.
    fn settle(&mut self, i: usize, ok: bool, downloads: &Path) -> String {
        let f = self.files.remove(i);
        let mut name = safe_name(&f.name);
        let outcome = if ok {
            match move_to(&f.path, &name, downloads) {
                // As it's called there: "image (2).jpg" when there was an image.jpg.
                Ok(to) => {
                    name = to.file_name().map_or(name, |n| n.to_string_lossy().into_owned());
                    Outcome::Received
                }
                Err(e) => Outcome::NotMoved(e.to_string()),
            }
        } else {
            // obexd removes a file that broke off, but not one it never started.
            let _ = std::fs::remove_file(&f.path);
            Outcome::Failed
        };
        if self.batch.as_deref() != Some(f.transfer.as_str()) {
            self.batch = Some(f.transfer);
            self.outcomes.clear();
        }
        self.outcomes.push((name, outcome));
        summary(&self.outcomes, downloads)
    }
}

/// Moves a file into `dir`, under a free name; gives where it went. The name is taken first (an
/// empty file made only if none has it), so a file that appears meanwhile under that name is
/// never replaced (the Fable review's S1-6).
fn move_to(from: &Path, name: &str, dir: &Path) -> std::io::Result<PathBuf> {
    let to = lituus_bt::obex::reserve(dir, &safe_name(name))?;
    let moved =
        std::fs::rename(from, &to).or_else(|_| std::fs::copy(from, &to).and_then(|_| std::fs::remove_file(from)));
    if let Err(e) = moved {
        let _ = std::fs::remove_file(&to);
        return Err(e);
    }
    Ok(to)
}

/// One note for the files a device sent in one go: "Received a.jpg and b.jpg, in ~/Downloads;
/// receiving c.jpg failed".
fn summary(outcomes: &[(String, Outcome)], downloads: &Path) -> String {
    let folder = shorten(downloads);
    let names =
        |want: &Outcome| -> Vec<&str> { outcomes.iter().filter(|(_, o)| o == want).map(|(n, _)| n.as_str()).collect() };
    let mut parts = Vec::new();
    let received = names(&Outcome::Received);
    if !received.is_empty() {
        parts.push(format!("received {}, in {folder}", list(&received)));
    }
    for (name, outcome) in outcomes {
        if let Outcome::NotMoved(e) = outcome {
            parts.push(format!("received {name}, but couldn't move it to {folder}: {e}"));
        }
    }
    let failed = names(&Outcome::Failed);
    if !failed.is_empty() {
        parts.push(format!("receiving {} failed", list(&failed)));
    }
    let text = parts.join("; ");
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// "a.jpg", "a.jpg and b.jpg", "a.jpg, b.jpg and c.jpg", "4 files".
fn list(names: &[&str]) -> String {
    match names {
        [one] => (*one).to_owned(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b} and {c}"),
        more => format!("{} files", more.len()),
    }
}

fn shorten(path: &std::path::Path) -> String {
    let p = path.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && p.starts_with(&home) => format!("~{}", &p[home.len()..]),
        _ => p,
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / f64::from(1u32 << 30)),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / f64::from(1u32 << 20)),
        b if b >= 1 << 10 => format!("{} KB", b >> 10),
        b => format!("{b} bytes"),
    }
}

/// "JPEG image": from the name's extension, which is what the file opens as here; the sender's
/// MIME type only for a name without one. A "photo.jpg.desktop" sent as image/jpeg is a DESKTOP
/// file (the Fable review's S1-4).
fn kind(mime: &str, name: &str) -> String {
    let ext = std::path::Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let by_name = match ext.as_str() {
        "jpg" | "jpeg" => "JPEG image",
        "png" => "PNG image",
        "gif" | "webp" | "heic" | "heif" | "avif" | "bmp" => "Image",
        "mp4" | "mkv" | "mov" | "webm" => "Video",
        "mp3" | "m4a" | "ogg" | "opus" | "flac" | "wav" => "Audio",
        "pdf" => "PDF document",
        "vcf" => "Contact card",
        "" => "",
        _ => return ext.to_uppercase() + " file",
    };
    if !by_name.is_empty() {
        return by_name.to_owned();
    }
    match mime {
        m if m.starts_with("image/jpeg") => "JPEG image",
        m if m.starts_with("image/png") => "PNG image",
        m if m.starts_with("image/") => "Image",
        m if m.starts_with("video/") => "Video",
        m if m.starts_with("audio/") => "Audio",
        m if m.starts_with("application/pdf") => "PDF document",
        m if m.contains("vcard") => "Contact card",
        _ => "File",
    }
    .to_owned()
}

pub fn view(state: &State) -> FilesView {
    let mut v = FilesView::default();
    if let Some(s) = &state.sending {
        v.sending = !state.hidden;
        v.send_title = format!("Sending files to {}", s.device).into();
        let total: u64 = s.transfers.iter().map(|t| t.size).sum();
        let sent: u64 = s.transfers.iter().map(|t| if t.status == "complete" { t.size } else { t.transferred }).sum();
        let done = s.transfers.iter().filter(|t| t.status == "complete").count();
        let failed = s.transfers.iter().any(|t| t.status == "error");
        v.send_done = !s.running();
        v.send_summary = if s.connecting {
            format!("Connecting to {}…", s.device).into()
        } else if v.send_done && !failed {
            format!("All {} sent · {}", s.transfers.len(), size(total)).into()
        } else {
            format!("{done} of {} sent · {} of {}", s.transfers.len(), size(sent), size(total)).into()
        };
        v.send_fraction = if total > 0 { sent as f32 / total as f32 } else { 0.0 };
        v.files = model(
            s.transfers
                .iter()
                .map(|t| FileRow {
                    name: safe_name(if t.name.is_empty() { &t.filename } else { &t.name }).into(),
                    size: size(t.size).into(),
                    status: match t.status.as_str() {
                        "complete" => "Sent".into(),
                        "error" => "Failed".into(),
                        "active" if t.size > 0 => format!("{} %", t.transferred * 100 / t.size).into(),
                        _ => "Waiting".into(),
                    },
                    fraction: if t.size > 0 { t.transferred as f32 / t.size as f32 } else { 0.0 },
                    active: t.status == "active",
                    tone: match t.status.as_str() {
                        "complete" => "accent".into(),
                        "error" => "danger".into(),
                        _ => "muted".into(),
                    },
                })
                .collect(),
        );
    }
    if let Some(i) = &state.incoming {
        v.incoming = true;
        v.in_title = format!("{} wants to send you a file", i.device).into();
        v.in_name = safe_name(&i.name).into();
        let bytes = i.size.map_or_else(|| "size unknown".to_owned(), size);
        v.in_meta = format!("{} · {}", kind(&i.kind, &i.name), bytes).into();
        v.in_folder = i.folder.as_str().into();
        v.in_always_label = format!("Always accept files from {}", i.device).into();
        v.in_always = state.always;
    }
    v.note = state.note.clone().unwrap_or_default().into();
    v
}

pub fn render(window: &MainWindow, state: &State) {
    window.set_files(view(state));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a paired device's files are asked about or taken; "Always accept" stops at 1 GB, and
    /// an unknown address is never anyone's (D-91; the Fable review's S1-1 to S1-3, S2-8).
    #[test]
    fn only_paired_devices_send_files() {
        let always = AcceptFrom::new(vec!["AA:BB:CC:DD:EE:FF".to_owned(), String::new()], None);
        let decide = |paired, address: &str, size| decide(paired, always.has(address), address, Some(size));
        assert_eq!(decide(false, "AA:BB:CC:DD:EE:FF", 10), Decision::Refuse);
        assert_eq!(decide(true, "aa:bb:cc:dd:ee:ff", 10), Decision::Take);
        assert_eq!(decide(true, "AA:BB:CC:DD:EE:FF", 2 << 30), Decision::Ask);
        assert_eq!(decide(true, "11:22:33:44:55:66", 10), Decision::Ask);
        assert_eq!(decide(true, "", 10), Decision::Refuse);
    }

    /// A file whose size the sender didn't give (OBEX's length is optional) is asked about, even
    /// from a device files are always accepted from: "up to 1 GB" can't be told (R5-2).
    #[test]
    fn a_file_of_unknown_size_is_asked_about() {
        assert_eq!(decide(true, true, "AA:BB:CC:DD:EE:FF", None), Decision::Ask);
        assert_eq!(decide(true, true, "AA:BB:CC:DD:EE:FF", Some(0)), Decision::Take);
        let state = State {
            incoming: Some(Incoming {
                device: "Pixel 8".into(),
                address: "AA".into(),
                name: "a.bin".into(),
                ..Incoming::default()
            }),
            ..State::default()
        };
        assert_eq!(view(&state).in_meta, "BIN file · size unknown");
    }

    /// A device that sends more than the size it gave is stopped rather than left to fill the
    /// disk; one that gave none was accepted as it is (R5-2).
    #[test]
    fn a_file_larger_than_said_is_stopped() {
        let t = "/org/bluez/obex/server/session1/transfer0";
        let mut r = Receiving::default();
        r.files.push(received(t, Path::new("/nowhere/a.jpg"), 3000));
        assert!(!r.overrun(t, 3000));
        assert!(r.overrun(t, 3001));
        assert!(!r.overrun("/org/bluez/obex/server/session2/transfer0", 1 << 40), "another device's transfer");
        r.files[0].size = None;
        assert!(!r.overrun(t, 1 << 40));
    }

    /// The list is turned on and off by address, in any case, saved only when it changes, and
    /// one clone is the same list (the thread's and the page's, T-188).
    #[test]
    fn the_always_accept_list_is_turned_on_and_off() {
        let d = std::env::temp_dir().join(format!("lituus-files-accept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("config.toml");
        let page = AcceptFrom::new(Vec::new(), Some(path.clone()));
        let thread = page.clone();
        page.set("AA:BB:CC:DD:EE:FF", true).unwrap();
        assert!(thread.has("aa:bb:cc:dd:ee:ff"));
        thread.set("aa:bb:cc:dd:ee:ff", true).unwrap();
        page.set("", true).unwrap();
        assert_eq!(crate::config::load(&path).bluetooth.accept_files_from, ["AA:BB:CC:DD:EE:FF"]);
        page.set("aa:bb:cc:dd:ee:ff", false).unwrap();
        assert!(!thread.has("AA:BB:CC:DD:EE:FF"));
        assert!(crate::config::load(&path).bluetooth.accept_files_from.is_empty());
        // Unchanged, nothing is written: a folder where the file should be would fail.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        page.set("11:22:33:44:55:66", false).unwrap();
        assert!(page.set("11:22:33:44:55:66", true).is_err());
        assert!(page.has("11:22:33:44:55:66"), "it holds until Lituus quits");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A file is described by its name, the sender's MIME type only without an extension (S1-4).
    #[test]
    fn a_file_is_described_by_its_name() {
        assert_eq!(kind("image/jpeg", "photo.jpg.desktop"), "DESKTOP file");
        assert_eq!(kind("application/octet-stream", "photo.JPG"), "JPEG image");
        assert_eq!(kind("image/png", "screenshot"), "PNG image");
        assert_eq!(kind("", "notes"), "File");
    }

    /// Moving a received file never replaces one that has its name in Downloads (S1-6).
    #[test]
    fn a_received_file_never_replaces_another() {
        let d = std::env::temp_dir().join(format!("lituus-files-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("in")).unwrap();
        std::fs::create_dir_all(d.join("Downloads")).unwrap();
        std::fs::write(d.join("Downloads/a.jpg"), "theirs").unwrap();
        std::fs::write(d.join("in/a.jpg"), "sent").unwrap();
        let to = move_to(&d.join("in/a.jpg"), "a.jpg", &d.join("Downloads")).unwrap();
        assert_eq!(to, d.join("Downloads/a (2).jpg"));
        assert_eq!(std::fs::read_to_string(d.join("Downloads/a.jpg")).unwrap(), "theirs");
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "sent");
        std::fs::remove_dir_all(&d).unwrap();
    }
    use slint::{ComponentHandle, Model};

    fn t(name: &str, size: u64, transferred: u64, status: &str) -> Transfer {
        Transfer {
            path: format!("/t/{name}"),
            name: name.into(),
            size,
            transferred,
            status: status.into(),
            filename: String::new(),
        }
    }

    #[test]
    fn the_send_dialog_adds_up() {
        let state = State {
            sending: Some(Sending {
                device: "Pixel 8".into(),
                transfers: vec![
                    t("a.jpg", 4 << 20, 4 << 20, "complete"),
                    t("b.mp4", 10 << 20, 5 << 20, "active"),
                    t("c.md", 6 << 10, 0, "queued"),
                ],
                ..Sending::default()
            }),
            ..State::default()
        };
        let v = view(&state);
        assert!(v.sending && !v.send_done);
        assert_eq!(v.send_title, "Sending files to Pixel 8");
        assert_eq!(v.send_summary, "1 of 3 sent · 9.0 MB of 14.0 MB");
        let statuses: Vec<String> = v.files.iter().map(|f| f.status.to_string()).collect();
        assert_eq!(statuses, ["Sent", "50 %", "Waiting"]);
    }

    /// Send files… shows its dialog at once, connecting to the device, with its files waiting and
    /// Cancel; it's a send running, so another waits for it (R5-4).
    #[test]
    fn the_send_dialog_shows_the_connection() {
        let d = std::env::temp_dir().join(format!("lituus-files-connecting-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.jpg"), vec![0u8; 4096]).unwrap();
        let transfers = waiting_files(&[d.join("a.jpg"), d.join("gone.pdf")]);
        std::fs::remove_dir_all(&d).unwrap();
        let sending = Sending { device: "Pixel 8".into(), transfers, connecting: true };
        assert!(sending.running());
        let v = view(&State { sending: Some(sending), ..State::default() });
        assert!(v.sending && !v.send_done, "Cancel and Hide, not Close");
        assert_eq!(v.send_summary, "Connecting to Pixel 8…");
        let rows: Vec<String> = v.files.iter().map(|f| format!("{} {} {}", f.name, f.size, f.status)).collect();
        assert_eq!(rows, ["a.jpg 4 KB Waiting", "gone.pdf 0 bytes Waiting"]);
    }

    #[test]
    fn an_incoming_file_says_what_it_is() {
        let state = State {
            incoming: Some(Incoming {
                device: "Pixel 8".into(),
                address: "AA".into(),
                name: "../PXL_1.jpg".into(),
                size: Some(3_565_158),
                kind: "image/jpeg".into(),
                folder: "~/Téléchargements".into(),
            }),
            ..State::default()
        };
        let v = view(&state);
        assert_eq!(v.in_title, "Pixel 8 wants to send you a file");
        assert_eq!(v.in_name, "PXL_1.jpg");
        assert_eq!(v.in_meta, "JPEG image · 3.4 MB");
        assert_eq!(v.in_folder, "~/Téléchargements");
    }

    /// A file being received, accepted into `path`.
    fn received(transfer: &str, path: &Path, size: u64) -> Received {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        Received { transfer: transfer.into(), path: path.into(), name, size: Some(size), gone: None }
    }

    /// obexd's folder and a Downloads folder, for one test.
    fn folders(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("lituus-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("obexd")).unwrap();
        (dir.join("obexd"), dir.join("Downloads"))
    }

    /// A phone sends two files in one go, over one transfer, and the second breaks off: the
    /// first, whole, is moved to Downloads, and the note tells about both (04-2, and one note
    /// for two results).
    #[test]
    fn files_sent_in_one_go_end_one_by_one() {
        let (cache, downloads) = folders("batch");
        let t = "/org/bluez/obex/server/session1/transfer0";
        let mut r = Receiving::default();
        std::fs::write(cache.join("a.jpg"), vec![1; 3000]).unwrap();
        r.files.push(received(t, &cache.join("a.jpg"), 3000));
        assert_eq!(r.ended(t, "active", &downloads), None);
        let note = r.ended(t, "complete", &downloads);
        assert_eq!(note.unwrap(), format!("Received a.jpg, in {}", shorten(&downloads)));
        // The next file: queued, accepted, and it breaks off (obexd removes what came of it).
        assert_eq!(r.ended(t, "queued", &downloads), None);
        r.files.push(received(t, &cache.join("b.jpg"), 1000));
        let note = r.ended(t, "error", &downloads);
        assert_eq!(note.unwrap(), format!("Received a.jpg, in {}; receiving b.jpg failed", shorten(&downloads)));
        assert_eq!(std::fs::read(downloads.join("a.jpg")).unwrap().len(), 3000);
        assert!(r.files.is_empty());
        std::fs::remove_dir_all(cache.parent().unwrap()).unwrap();
    }

    /// Two files with the same name: both are kept, and the note says what the second is called.
    #[test]
    fn a_second_file_with_the_same_name_is_kept_too() {
        let (cache, downloads) = folders("same-name");
        let t = "/org/bluez/obex/server/session1/transfer0";
        let mut r = Receiving::default();
        for (path, size) in [(cache.join("image.jpg"), 3000), (cache.join("image (2).jpg"), 1000)] {
            std::fs::write(&path, vec![1; size]).unwrap();
            r.files.push(Received { name: "image.jpg".into(), ..received(t, &path, size as u64) });
        }
        r.ended(t, "complete", &downloads);
        let note = r.ended(t, "complete", &downloads).unwrap();
        assert_eq!(note, format!("Received image.jpg and image (2).jpg, in {}", shorten(&downloads)));
        assert_eq!(std::fs::metadata(downloads.join("image.jpg")).unwrap().len(), 3000);
        assert_eq!(std::fs::metadata(downloads.join("image (2).jpg")).unwrap().len(), 1000);
        std::fs::remove_dir_all(cache.parent().unwrap()).unwrap();
    }

    /// Another device's files are a batch of their own.
    #[test]
    fn each_device_gets_its_own_note() {
        let (cache, downloads) = folders("devices");
        let mut r = Receiving::default();
        for (t, name) in [("/s1/transfer0", "a.jpg"), ("/s2/transfer0", "b.jpg")] {
            std::fs::write(cache.join(name), b"x").unwrap();
            r.files.push(received(t, &cache.join(name), 1));
        }
        assert_eq!(
            r.ended("/s2/transfer0", "complete", &downloads).unwrap(),
            format!("Received b.jpg, in {}", shorten(&downloads))
        );
        assert_eq!(
            r.ended("/s1/transfer0", "complete", &downloads).unwrap(),
            format!("Received a.jpg, in {}", shorten(&downloads))
        );
        std::fs::remove_dir_all(cache.parent().unwrap()).unwrap();
    }

    /// The transfer went without saying how it ended (the phone left before sending, or obexd
    /// went away): the file on disk tells, once word of the end had time to come (03-7).
    #[test]
    fn a_transfer_gone_without_a_word_is_judged_by_its_file() {
        let (cache, downloads) = folders("gone");
        let mut r = Receiving::default();
        // a.jpg came whole; b.jpg never started, so only the empty file kept for it is there.
        std::fs::write(cache.join("a.jpg"), vec![0; 3000]).unwrap();
        std::fs::write(cache.join("b.jpg"), b"").unwrap();
        r.files.push(received("/s1/transfer0", &cache.join("a.jpg"), 3000));
        r.files.push(received("/s2/transfer0", &cache.join("b.jpg"), 1000));
        let now = Instant::now();
        assert_eq!(r.seen("/s1/transfer0", true, now, &downloads), None);
        assert_eq!(r.seen("/s1/transfer0", false, now, &downloads), None, "how it ended may be on its way");
        let later = now + GONE * 2;
        assert_eq!(
            r.seen("/s1/transfer0", false, later, &downloads).unwrap(),
            format!("Received a.jpg, in {}", shorten(&downloads))
        );
        assert_eq!(r.seen("/s2/transfer0", false, now, &downloads), None);
        assert_eq!(r.seen("/s2/transfer0", false, later, &downloads).unwrap(), "Receiving b.jpg failed");
        assert!(downloads.join("a.jpg").exists());
        assert!(!cache.join("b.jpg").exists(), "the empty file is cleared away");
        std::fs::remove_dir_all(cache.parent().unwrap()).unwrap();
    }

    #[test]
    fn notes_list_the_files() {
        let d = Path::new("/srv/in");
        let n = |name: &str, o: Outcome| (name.to_owned(), o);
        assert_eq!(
            summary(&[n("a.jpg", Outcome::Received), n("b.jpg", Outcome::Received), n("c.jpg", Outcome::Received)], d),
            "Received a.jpg, b.jpg and c.jpg, in /srv/in"
        );
        let four: Vec<_> = (0..4).map(|i| n(&format!("{i}.jpg"), Outcome::Received)).collect();
        assert_eq!(summary(&four, d), "Received 4 files, in /srv/in");
        assert_eq!(
            summary(&[n("a.jpg", Outcome::NotMoved("Permission denied".into())), n("b.jpg", Outcome::Failed)], d),
            "Received a.jpg, but couldn't move it to /srv/in: Permission denied; receiving b.jpg failed"
        );
    }

    /// The Downloads folder has the name xdg-user-dirs gave it, in the user's language (04-5).
    #[test]
    fn the_downloads_folder_comes_from_user_dirs() {
        let home = Path::new("/home/me");
        let dirs = "# written by xdg-user-dirs-update\nXDG_DESKTOP_DIR=\"$HOME/Bureau\"\nXDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\n";
        assert_eq!(user_dir(dirs, "XDG_DOWNLOAD_DIR", home), Some(home.join("Téléchargements")));
        assert_eq!(user_dir("XDG_DOWNLOAD_DIR=\"/data/in\"", "XDG_DOWNLOAD_DIR", home), Some("/data/in".into()));
        assert_eq!(user_dir("XDG_DOWNLOAD_DIRS=\"/x\"", "XDG_DOWNLOAD_DIR", home), None);
        assert_eq!(user_dir("#XDG_DOWNLOAD_DIR=\"/x\"", "XDG_DOWNLOAD_DIR", home), None);
    }

    /// The phone declined the file: it says so, and the files don't count as sent (04-1).
    #[test]
    fn a_declined_file_isnt_sent() {
        let mut a = t("a.jpg", 4000, 1200, "active");
        progress(&mut a, Some("error"), None);
        let state = State {
            sending: Some(Sending { device: "Pixel 8".into(), transfers: vec![a], ..Sending::default() }),
            ..State::default()
        };
        let v = view(&state);
        assert!(v.send_done);
        assert_eq!(v.send_summary, "0 of 1 sent · 1 KB of 3 KB");
        assert_eq!(v.files.row_data(0).unwrap().status, "Failed");
    }

    /// Started in the background, or closed to the tray: a file a device sends brings the window
    /// up, with the question, or obexd gives up waiting (04-6).
    #[test]
    fn a_file_brings_up_a_hidden_window() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        assert!(!window.window().is_visible());
        ask(
            &window,
            Incoming { address: "AA".into(), name: "PXL_1.jpg".into(), size: Some(3000), ..Incoming::default() },
        );
        assert!(window.window().is_visible(), "the question waits in a hidden window");
        assert!(window.get_files().incoming);
    }
}
