//! The Power page (D-57): the profile (power-profiles-daemon), the batteries (UPower) and how
//! logind handles the lid and the power key, read by a thread on the system bus; the idle times
//! (hypridle.conf, read from anyone's file and written once it's Lituus's); and what the lid and
//! the power button do, as Hyprland binds in Lituus's own file (`lituus --lid` decides for the
//! lid, as it depends on the battery and the screens at that moment).

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use futures_util::{FutureExt, StreamExt};
use lituus_fs::Owner;
use lituus_power::hypridle::{self, Idle};
use lituus_power::{BatteryState, Client, DeviceKind, Snapshot};
use slint::SharedString;

use crate::{HeroInfo, MainWindow, PowerDevice, PowerStat, PowerView, model, update};

/// What the page asks the power services for.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Profile(String),
    /// The charge limit on or off, on each of these batteries.
    ChargeLimit(Vec<String>, bool),
}

#[derive(Default)]
pub struct State {
    pub snapshot: Option<Snapshot>,
    /// The system bus couldn't be reached.
    pub unreachable: bool,
    pub error: Option<String>,
    /// hypridle.conf as last read, and whose it is: Lituus writes it when it's Lituus's or there's none.
    pub idle: Idle,
    pub idle_owner: Owner,
    pub hypridle: bool,
    pub backlight: bool,
    /// The lock screens installed, of those Lituus knows.
    pub lockers: Vec<String>,
    /// Hyprland runs and its config doesn't load Lituus's file, where the binds go.
    pub not_loaded: bool,
    /// Hyprland's config is hyprland.lua: hypridle.conf turns the screens off with Lua (T-169).
    pub lua: bool,
    /// The lid and the power button, as chosen here (config.toml's [power]); empty: not chosen,
    /// so logind's own handling is shown and no bind is written.
    pub lid_battery: String,
    pub lid_plugged: String,
    pub lid_external: String,
    pub power_key: String,
    commands: Option<Sender<Command>>,
}

impl State {
    /// The screen can lock (R8-4): a lock screen Lituus knows is installed, or hypridle.conf
    /// locks with one of its own. Someone else's file may start one Lituus doesn't know, so it
    /// isn't said to be unable to. The page, `act`, the file written and the lid's Lock all go by
    /// this.
    pub fn can_lock(&self) -> bool {
        self.idle_owner == Owner::Theirs || locks(&self.lockers, &self.idle)
    }

    /// The lid's choices: Lock only when something locks.
    fn lid_choices(&self) -> &'static [&'static str] {
        if self.can_lock() { &LID } else { &LID_WITHOUT_LOCK }
    }
}

/// Lituus's hypridle.conf would lock: with a lock screen installed, or its own lock_cmd.
fn locks(lockers: &[String], idle: &Idle) -> bool {
    !lockers.is_empty() || idle.own_locker()
}

/// What's written to hypridle.conf: nothing that locks when nothing would (a lock time already
/// set isn't written again), and the first lock screen installed when none is chosen yet.
fn lockable(lockers: &[String], idle: Idle) -> Idle {
    if !locks(lockers, &idle) {
        return idle.without_lock();
    }
    match lockers.first() {
        Some(first) if idle.locker.is_empty() && !idle.own_locker() => Idle { locker: first.clone(), ..idle },
        _ => idle,
    }
}

/// The idle times offered, in minutes; a time from someone's file that isn't one is added.
const MINUTES: [u32; 12] = [1, 2, 3, 5, 10, 15, 20, 30, 45, 60, 90, 120];
/// The lid's choices, and the power button's.
const LID: [&str; 3] = ["suspend", "lock", "nothing"];
const LID_WITHOUT_LOCK: [&str; 2] = ["suspend", "nothing"];
const KEY: [&str; 3] = ["suspend", "poweroff", "nothing"];
/// Lituus's section of its Hyprland file.
const SECTION: &str = "Power";

pub fn idle_path() -> PathBuf {
    lituus_hypr::config_dir().join("hypridle.conf")
}

/// Reads what isn't on the bus: hypridle.conf, what's installed, the backlight, and the choices
/// in config.toml.
pub fn read_files(state: &mut State, config: &crate::config::Config) {
    (state.idle_owner, state.idle) = idle_from(std::fs::read(idle_path()));
    state.hypridle = installed("hypridle");
    state.lockers = hypridle::LOCKERS.iter().filter(|l| installed(l)).map(|l| (*l).to_owned()).collect();
    state.backlight = std::fs::read_dir("/sys/class/backlight").is_ok_and(|mut d| d.next().is_some());
    state.lid_battery = config.power.lid_battery.clone();
    state.lid_plugged = config.power.lid_plugged.clone();
    state.lid_external = config.power.lid_external.clone();
    state.power_key = config.power.power_key.clone();
    state.not_loaded = crate::setup::not_loaded();
    state.lua = crate::setup::file().lua;
}

/// What a read of hypridle.conf says: whose it is (`lituus_fs::owner`), and its settings. One
/// that can't be opened, or isn't UTF-8 text, is someone else's, read as far as it can be: taken
/// for none, it would be written over with no copy kept.
fn idle_from(read: std::io::Result<Vec<u8>>) -> (Owner, Idle) {
    let owner = lituus_fs::owner_of(&read, hypridle::MARK);
    let idle = match read {
        Ok(bytes) if owner != Owner::Missing => hypridle::parse(&String::from_utf8_lossy(&bytes)),
        _ => Idle::default(),
    };
    (owner, idle)
}

pub(crate) fn installed(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(program).is_file()))
}

/// Starts the thread that reads the power services, again whenever they change.
pub fn spawn(weak: slint::Weak<MainWindow>) {
    let (tx, rx) = channel();
    update(&weak, |app| app.power.commands = Some(tx));
    std::thread::Builder::new()
        .name("power".into())
        .spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(run(weak, rx));
        })
        .ok();
}

fn post(weak: &slint::Weak<MainWindow>, change: impl FnOnce(&mut State) + Send + 'static) {
    let weak2 = weak.clone();
    let _ = weak.upgrade_in_event_loop(move |_| update(&weak2, |app| change(&mut app.power)));
}

async fn run(weak: slint::Weak<MainWindow>, rx: Receiver<Command>) {
    // Without the system bus (or its services) at start, it tries again every 3 s, as Network and
    // Bluetooth do: the thread ended for good, and the page stayed unreachable (C1-10).
    let mut said = false;
    let (client, changes) = loop {
        if let Ok(client) = Client::system().await
            && let Ok(changes) = client.changes().await
        {
            if said {
                post(&weak, |state| state.unreachable = false);
            }
            break (client, changes);
        }
        if !std::mem::replace(&mut said, true) {
            post(&weak, |state| state.unreachable = true);
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    };
    let mut changes = Box::pin(changes);
    // Commands come from the window's thread; a small tokio channel forwards them here.
    let (tx, mut commands) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        while let Ok(c) = rx.recv() {
            if tx.send(c).is_err() {
                return;
            }
        }
    });
    // The last snapshot shown: an equal one isn't handed over (and rendered) again (R3-8).
    let mut last = None;
    loop {
        let snapshot = client.snapshot().await;
        if last.as_ref() != Some(&snapshot) {
            last = Some(snapshot.clone());
            post(&weak, move |state| state.snapshot = Some(snapshot));
        }
        tokio::select! {
            change = changes.next() => {
                if change.is_none() {
                    return;
                }
                // A burst of changes (a battery's every property) is read once.
                tokio::time::sleep(Duration::from_millis(100)).await;
                while let Some(Some(())) = changes.next().now_or_never() {}
            }
            command = commands.recv() => {
                let Some(command) = command else { return };
                let result = match &command {
                    Command::Profile(p) => client.set_profile(p).await,
                    Command::ChargeLimit(paths, on) => client.set_charge_limit(paths, *on).await,
                };
                // A service's message can run to many lines (a traceback): its first says what went wrong.
                let error = result.err().map(|e| {
                    let e = e.to_string();
                    format!("Couldn't change that: {}", e.lines().next().unwrap_or_default().trim_end_matches(':'))
                });
                post(&weak, move |state| state.error = error);
            }
        }
    }
}

fn send(state: &State, command: Command) {
    if let Some(tx) = &state.commands {
        let _ = tx.send(command);
    }
}

/// What a click on the page does: (verb, value). Changes to the files are made here; `weak` (none
/// in tests) is for what Hyprland answers.
pub fn act(weak: Option<&slint::Weak<MainWindow>>, state: &mut State, verb: &str, value: i32) {
    match verb {
        "dismiss" => state.error = None,
        "profile" => {
            if let Some(p) =
                state.snapshot.as_ref().and_then(|s| s.profiles.as_ref()).and_then(|p| p.available.get(value as usize))
            {
                send(state, Command::Profile(p.clone()));
            }
        }
        "charge-limit" => {
            // On every battery that can limit its charging (R7-6): on unless all are already.
            let batteries = state.snapshot.as_ref().map(|s| s.batteries.as_slice()).unwrap_or_default();
            let limited: Vec<_> = batteries.iter().filter(|b| b.charge_limit.is_some()).collect();
            if !limited.is_empty() {
                let on = !limited.iter().all(|b| b.charge_limit.is_some_and(|l| l.enabled));
                send(state, Command::ChargeLimit(limited.iter().map(|b| b.path.clone()).collect(), on));
            }
        }
        // Nothing would lock: the page greys these out (R8-4).
        "lock" | "lock-before-sleep" | "locker" if !state.can_lock() => {}
        "dim" | "lock" | "screens-off" | "suspend" => {
            let choices = time_choices(current(&state.idle, verb));
            let mut idle = state.idle.clone();
            *slot(&mut idle, verb) = choices.get(value as usize).copied().flatten();
            write_idle(state, idle);
        }
        "lock-before-sleep" => {
            let idle = Idle { lock_before_sleep: !state.idle.lock_before_sleep, ..state.idle.clone() };
            write_idle(state, idle);
        }
        "locker" => {
            if let Some(l) = state.lockers.get(value as usize) {
                let idle = Idle { locker: l.clone(), ..state.idle.clone() };
                write_idle(state, idle);
            }
        }
        "lid-battery" | "lid-plugged" | "lid-external" | "power-key" => {
            let lid = state.lid_choices();
            let (choices, field): (&[&str], &mut String) = match verb {
                "lid-battery" => (lid, &mut state.lid_battery),
                "lid-plugged" => (lid, &mut state.lid_plugged),
                "lid-external" => (lid, &mut state.lid_external),
                _ => (&KEY, &mut state.power_key),
            };
            let Some(choice) = choices.get(value as usize) else { return };
            *field = (*choice).to_owned();
            // The others start from what logind does now, so choosing one doesn't change them.
            let logind = state.snapshot.as_ref().and_then(|s| s.logind.clone()).unwrap_or_default();
            for (f, now) in [
                (&mut state.lid_battery, lid_choice(&logind.lid)),
                (&mut state.lid_plugged, lid_choice(&logind.lid_external_power)),
                (&mut state.lid_external, lid_choice(&logind.lid_docked)),
                (&mut state.power_key, key_choice(&logind.power_key)),
            ] {
                if f.is_empty() {
                    *f = now.to_owned();
                }
            }
            let _ = crate::config::set_all(
                &crate::config::path(),
                "power",
                [
                    ("lid_battery", &state.lid_battery),
                    ("lid_plugged", &state.lid_plugged),
                    ("lid_external", &state.lid_external),
                    ("power_key", &state.power_key),
                ]
                .map(|(key, value)| (key, toml_edit::Value::from(value.as_str()))),
            );
            let file = crate::setup::file();
            let text = binds(state, file.lua, crate::setup::command());
            if let Err(e) = file.write_section(SECTION, &text) {
                state.error = Some(format!("Couldn't save the change: {e}."));
            } else if let Some(weak) = weak
                && let Ok(hypr) = lituus_hypr::Hyprland::from_env()
            {
                let weak = weak.clone();
                std::thread::spawn(move || {
                    if let Err(e) = apply(&hypr) {
                        post(&weak, move |state| state.error = Some(e));
                    }
                });
            }
        }
        _ => {}
    }
}

/// Hyprland reads its config again, so the lid's and the power button's binds apply at once, as
/// Shortcuts' do with a hyprland.conf. Before, they waited for Hyprland's own reload, which doesn't
/// come when autoreload is off (T-150).
fn apply(hypr: &lituus_hypr::Hyprland) -> Result<(), String> {
    hypr.request("reload").map(|_| ()).map_err(|e| format!("Saved, but Hyprland didn't read it again: {e}."))
}

/// Set up…'s step for hypridle.conf: someone else's file, to be taken over.
pub fn idle_needs_takeover() -> Option<bool> {
    match lituus_fs::owner(&idle_path(), hypridle::MARK) {
        Owner::Missing => None,
        Owner::Ours => Some(false),
        Owner::Theirs => Some(true),
    }
}

/// Where the user's hypridle.conf is kept when Lituus takes it over: hypridle.conf.bak, or .bak.1
/// and on when that's taken (as Set up… does with Hyprland's config).
pub fn idle_backup() -> PathBuf {
    lituus_fs::backup_name(&idle_path())
}

/// Takes over the user's hypridle.conf (Set up…): kept as `idle_backup`, then written as
/// Lituus's with the same times, and hypridle started again.
pub fn take_over_idle(state: &mut State) -> Result<(), String> {
    let path = idle_path();
    // Any bytes: the copy keeps them as they are, and the times are read as far as they can be.
    let bytes = std::fs::read(&path).map_err(|e| format!("Couldn't read hypridle.conf: {e}."))?;
    lituus_fs::back_up(&path).map_err(|e| format!("Couldn't keep a copy of hypridle.conf: {e}."))?;
    state.idle = hypridle::parse(&String::from_utf8_lossy(&bytes));
    state.idle_owner = Owner::Theirs;
    let before = state.error.take();
    save_idle(state, state.idle.clone());
    match std::mem::replace(&mut state.error, before) {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Writes Lituus's hypridle.conf (only when the file is Lituus's, or there's none) and has
/// hypridle read it again. Whose file it is, is read now, not taken from when the page was
/// opened: one that came since (dotfiles installed while Lituus sits in the tray) is someone
/// else's, shown as it is and left for Set up… to take over, with its copy.
fn write_idle(state: &mut State, idle: Idle) {
    let (owner, now) = idle_from(std::fs::read(idle_path()));
    if owner == Owner::Theirs {
        state.idle_owner = owner;
        state.idle = now;
        return;
    }
    save_idle(state, idle);
}

/// Lituus's hypridle.conf turns the screens off in the other language than Hyprland's config has
/// now (written before the move to hyprland.lua, or by a Lituus before T-169), so they'd stay on:
/// written again with the same settings. Whether it was.
pub fn rewrite_stale_idle(state: &mut State) -> bool {
    let Ok(text) = std::fs::read_to_string(idle_path()) else { return false };
    if state.idle_owner != Owner::Ours || !hypridle::for_the_other_config(&text, state.lua) {
        return false;
    }
    save_idle(state, state.idle.clone());
    state.error.is_none()
}

/// Writes hypridle.conf over what's there: `write_idle` and Set up…'s takeover (after its copy)
/// decide that it may.
fn save_idle(state: &mut State, idle: Idle) {
    let path = idle_path();
    let text = hypridle::write(&lockable(&state.lockers, idle), state.backlight, state.lua);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Whole or not at all: a half-written file would start hypridle with no listeners, and the
    // screen would no longer lock when idle (the Fable review's S2-5).
    match lituus_fs::write_atomic(&path, &text) {
        Ok(()) => {
            state.idle = hypridle::parse(&text);
            state.idle_owner = Owner::Ours;
            restart_hypridle();
        }
        Err(e) => state.error = Some(format!("Couldn't save hypridle.conf: {e}")),
    }
}

/// hypridle reads its file once, when it starts: so it's started again.
fn restart_hypridle() {
    restart("hypridle");
}

/// Starts a daemon of Hyprland's again (hypridle, hyprsunset), so it reads its file: through its
/// systemd unit when it runs as one, else stopped and started by Hyprland.
pub(crate) fn restart(program: &'static str) {
    std::thread::spawn(move || restart_now(program));
}

/// `restart`, on this thread; whether the program runs afterwards.
pub(crate) fn restart_now(program: &str) -> bool {
    let unit = format!("{program}.service");
    let active = std::process::Command::new("systemctl")
        .args(["--user", "--quiet", "is-active", &unit])
        .status()
        .is_ok_and(|s| s.success());
    if active {
        let _ = std::process::Command::new("systemctl").args(["--user", "restart", &unit]).status();
        return std::process::Command::new("systemctl")
            .args(["--user", "--quiet", "is-active", &unit])
            .status()
            .is_ok_and(|s| s.success());
    }
    let old = pids(program);
    for pid in &old {
        let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
    }
    // Started only once the old one is gone: a second hyprsunset quits at once while the first
    // still holds the screens' colour control (hyprsunset 0.4, the CTM manager's `blocked`).
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while old.iter().any(|&p| alive(p)) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    start(program);
    running_after_start(program)
}

/// Starts a daemon as Hyprland's `exec` does (the way the config's Lua or hyprlang has it); when
/// Hyprland doesn't, on its own session (`setsid -f`), so it outlives Lituus all the same.
pub(crate) fn start(program: &str) {
    let lua = crate::setup::file().lua;
    if lituus_hypr::Hyprland::from_env().and_then(|h| h.exec(program, lua)).is_err() {
        let _ = std::process::Command::new("setsid")
            .args(["-f", program])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// Whether `program`, just started, is still running a second later (it quits at once when it
/// can't work: no Wayland, another copy, a broken config).
pub(crate) fn running_after_start(program: &str) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while pids(program).is_empty() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(1));
    !pids(program).is_empty()
}

/// A process that hasn't ended (a zombie has: it's only waiting for its parent).
fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| stat.rsplit_once(')').map(|(_, rest)| !rest.trim_start().starts_with('Z')))
        .unwrap_or(false)
}

/// This user's processes running `name`.
pub(crate) fn pids(name: &str) -> Vec<u32> {
    let me = std::fs::metadata("/proc/self").map(|m| std::os::unix::fs::MetadataExt::uid(&m)).ok();
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let comm = std::fs::read_to_string(e.path().join("comm")).ok()?;
            let uid = std::fs::metadata(e.path()).map(|m| std::os::unix::fs::MetadataExt::uid(&m)).ok();
            (comm.trim() == name && uid == me && alive(pid)).then_some(pid)
        })
        .collect()
}

/// The lid's bind, written before, calls another Lituus (the AppImage was moved, the tarball
/// unpacked elsewhere, or it was put on PATH since): written again for this one, from the
/// choices in config.toml. Whether it was written.
pub fn rewrite_stale_binds(state: &State, file: &lituus_hypr::ConfigFile, lituus: &str) -> bool {
    let Some(old) = file.read_section(SECTION) else { return false };
    old.contains(" --lid")
        && !old.contains(&crate::setup::exec_text(file.lua, lituus, "--lid"))
        && file.write_section(SECTION, &binds(state, file.lua, lituus)).is_ok()
}

/// The lid's and the power button's binds, for Lituus's file; `lituus` is how they start
/// Lituus (setup::command).
pub fn binds(state: &State, lua: bool, lituus: &str) -> String {
    let lid = [&state.lid_battery, &state.lid_plugged, &state.lid_external]
        .iter()
        .any(|c| !c.is_empty() && c.as_str() != "nothing");
    binds_for(lid, &state.power_key, lua, lituus)
}

/// The page's part of lituus.conf as Lua, for when Hyprland moves to hyprland.lua (R2-4): the
/// choices whose hyprlang part it is, written again. Its lid bind may call another Lituus than
/// this one (`lituus`), as `rewrite_stale_binds` finds: the part is told by that one, and calls
/// this one in Lua (T-195). None for a part `binds` didn't write.
pub fn conf_to_lua(text: &str, lituus: &str) -> Option<String> {
    let called = crate::setup::called_in_conf(text, "--lid");
    let was = called.as_deref().unwrap_or(lituus);
    [false, true]
        .into_iter()
        .flat_map(|lid| ["", "suspend", "poweroff"].map(|key| (lid, key)))
        .find(|(lid, key)| lituus_hypr::same_lines(text, &binds_for(*lid, key, false, was)))
        .map(|(lid, key)| binds_for(lid, key, true, lituus))
}

/// The binds: the lid's (`lid`: some lid choice does something), and the power key's.
fn binds_for(lid: bool, power_key: &str, lua: bool, lituus: &str) -> String {
    // The header names the part, so the next write replaces it (lituus_hypr::with_section).
    let comment = if lua { "--" } else { "#" };
    let mut lines =
        vec![format!("{comment} Written by Lituus ({SECTION}). Change it in Lituus: the lid and the power button.")];
    let mut bind = |keys: &str, command: &str| {
        lines.push(if lua {
            format!(
                "hl.bind({}, hl.dsp.exec_cmd({}), {{ locked = true }})",
                lituus_hypr::lua_string(keys),
                lituus_hypr::lua_string(command)
            )
        } else {
            format!("bindl = , {keys}, exec, {}", lituus_hypr::hyprlang_text(command))
        });
    };
    if lid {
        bind("switch:on:Lid Switch", &format!("{lituus} --lid"));
    }
    match power_key {
        "suspend" => bind("XF86PowerOff", "systemctl suspend"),
        "poweroff" => bind("XF86PowerOff", "systemctl poweroff"),
        _ => {}
    }
    lines.join("\n") + "\n"
}

fn lid_choice(logind: &str) -> &'static str {
    match logind {
        "lock" => "lock",
        "ignore" | "" => "nothing",
        _ => "suspend",
    }
}

fn key_choice(logind: &str) -> &'static str {
    match logind {
        "poweroff" | "reboot" | "halt" => "poweroff",
        "ignore" | "" => "nothing",
        _ => "suspend",
    }
}

fn slot<'a>(idle: &'a mut Idle, verb: &str) -> &'a mut Option<u32> {
    match verb {
        "dim" => &mut idle.dim,
        "lock" => &mut idle.lock,
        "screens-off" => &mut idle.screens_off,
        _ => &mut idle.suspend,
    }
}

fn current(idle: &Idle, verb: &str) -> Option<u32> {
    match verb {
        "dim" => idle.dim,
        "lock" => idle.lock,
        "screens-off" => idle.screens_off,
        _ => idle.suspend,
    }
}

/// A row's choices in seconds (`None`: never): the usual ones, and the file's own when it isn't
/// one of them, also when it isn't whole minutes (330 s from a dotfiles' file showed as Never).
fn time_choices(now: Option<u32>) -> Vec<Option<u32>> {
    let mut seconds: Vec<u32> = MINUTES.iter().map(|m| m * 60).collect();
    if let Some(s) = now
        && !seconds.contains(&s)
    {
        seconds.push(s);
        seconds.sort_unstable();
    }
    std::iter::once(None).chain(seconds.into_iter().map(Some)).collect()
}

fn time_text(seconds: Option<u32>) -> String {
    match seconds {
        None => "Never".to_owned(),
        Some(s) if s % 60 == 0 => format!("After {} min", s / 60),
        Some(s) => format!("After {s} s"),
    }
}

fn s(text: impl AsRef<str>) -> SharedString {
    SharedString::from(text.as_ref())
}

fn duration(seconds: i64) -> String {
    let minutes = (seconds + 30) / 60;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

fn profile_name(p: &str) -> &str {
    match p {
        "performance" => "Performance",
        "balanced" => "Balanced",
        "power-saver" => "Power saver",
        other => other,
    }
}

/// The sidebar's status: the battery, or the profile.
pub fn status(state: &State) -> String {
    let Some(snap) = &state.snapshot else { return String::new() };
    if let Some(c) = &snap.charge {
        return format!("{:.0}%", c.percent);
    }
    match &snap.profiles {
        Some(p) => profile_name(&p.active).to_owned(),
        // Neither service: "missing", as Night light says for hyprsunset (U1-7).
        None if !snap.upower => "missing".into(),
        None => String::new(),
    }
}

fn device_icon(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Mouse | DeviceKind::Touchpad => "mouse",
        DeviceKind::Keyboard => "keyboard",
        DeviceKind::Headset | DeviceKind::Headphones | DeviceKind::Speakers => "headphones",
        _ => "battery",
    }
}

pub fn view(state: &State) -> PowerView {
    let mut v = PowerView { error: s(state.error.clone().unwrap_or_default()), ..PowerView::default() };
    let snap = state.snapshot.clone().unwrap_or_default();
    v.state = s(if state.snapshot.is_some() || state.unreachable { "list" } else { "loading" });
    // The hero: the battery on a laptop, else the mains.
    let profile = snap.profiles.as_ref().map(|p| profile_name(&p.active).to_owned());
    // Without a backlight nothing dims, so the time is the screens' own.
    let idle_line = match (state.backlight, state.idle.dim, state.idle.screens_off) {
        (true, Some(t), _) => Some(("the screens dim", t)),
        (_, _, Some(t)) => Some(("the screens turn off", t)),
        _ => None,
    }
    .map(|(what, t)| format!("{what} after {}", time_text(Some(t)).trim_start_matches("After ")));
    if let Some(c) = &snap.charge {
        // The batteries together, as UPower's DisplayDevice has them (R7-6).
        let (line, tone) = match c.state {
            BatteryState::Charging if c.time_to_full > 0 => {
                (format!("Charging · {} to full", duration(c.time_to_full)), "accent")
            }
            BatteryState::Charging => ("Charging".to_owned(), "accent"),
            BatteryState::Discharging if c.time_to_empty > 0 => {
                (format!("On battery · {} left", duration(c.time_to_empty)), "muted")
            }
            BatteryState::Discharging => ("On battery".to_owned(), "muted"),
            BatteryState::Full => ("Fully charged".to_owned(), "accent"),
            BatteryState::PendingCharge => ("Plugged in, not charging".to_owned(), "muted"),
            // Unknown, Empty, PendingDischarge: on battery or not, as UPower says (R8-9). Some
            // laptops say Unknown on the mains at their charge limit.
            _ if snap.on_battery => ("On battery".to_owned(), "muted"),
            _ => ("Plugged in".to_owned(), "muted"),
        };
        let batteries = &snap.batteries;
        v.hero = HeroInfo {
            icon: s("battery"),
            name: s(format!("{:.0} %", c.percent)),
            meta: s(line),
            tone: s(tone),
            // Two batteries drain one after the other: each one's charge.
            detail: s(match batteries.as_slice() {
                [b] => format!("{} · health {:.0} %", b.name, b.health),
                _ => batteries.iter().map(|b| format!("{} {:.0} %", b.name, b.percent)).collect::<Vec<_>>().join(" · "),
            }),
        };
        v.sub = s(format!(
            "{} profile{}",
            profile.clone().unwrap_or_else(|| "No".into()),
            idle_line.map(|l| format!(" · {l}")).unwrap_or_default()
        ));
        v.has_battery = true;
        // Health and cycles for each battery, named when there are several.
        let named = |what: &str, b: &lituus_power::Battery| {
            if batteries.len() > 1 { format!("{what} of {}", b.name) } else { what.to_owned() }
        };
        v.battery_stats = model(
            batteries
                .iter()
                .flat_map(|b| {
                    [
                        PowerStat {
                            label: s(named("Health", b)),
                            value: s(format!(
                                "{:.0} % · {:.1} of {:.0} Wh",
                                b.health, b.energy_full, b.energy_full_design
                            )),
                            mono: false,
                        },
                        PowerStat {
                            label: s(named("Charge cycles", b)),
                            value: s(b.cycles.map(|c| c.to_string()).unwrap_or_else(|| "Not known".into())),
                            mono: true,
                        },
                    ]
                })
                .collect(),
        );
        // The limit is set on each battery that has one; it's on when it's on for all.
        let limits: Vec<_> = batteries.iter().filter_map(|b| b.charge_limit).collect();
        v.has_charge_limit = !limits.is_empty();
        v.charge_limit = !limits.is_empty() && limits.iter().all(|l| l.enabled);
        let mut ends: Vec<u32> = limits.iter().map(|l| l.end).collect();
        ends.dedup();
        v.charge_limit_label = s(match ends.as_slice() {
            [] => "Limit charging to 80 %".to_owned(),
            [end] => format!("Limit charging to {end} %"),
            _ => {
                format!("Limit charging to {} %", ends.iter().map(|e| e.to_string()).collect::<Vec<_>>().join(" and "))
            }
        });
    } else if state.snapshot.is_some() && !snap.upower {
        // Without UPower, nothing says whether there's a battery: "No battery · desktop" said a
        // laptop had none (T-152). What's missing, without an install command (D-84, D-86).
        v.no_upower = true;
        v.hero = HeroInfo {
            icon: s("battery"),
            name: s("Not available"),
            meta: s("UPower isn't installed"),
            tone: s("warn"),
            detail: s(""),
        };
        v.sub = s(format!(
            "{} profile{}",
            profile.clone().unwrap_or_else(|| "No".into()),
            idle_line.map(|l| format!(" · {l}")).unwrap_or_default()
        ));
    } else {
        v.hero = HeroInfo {
            icon: s("plug"),
            name: s("Plugged in"),
            meta: s("No battery · desktop"),
            tone: s("accent"),
            detail: s(if snap.profiles.is_some() { "power-profiles-daemon" } else { "" }),
        };
        v.sub = s(format!(
            "{}{}",
            profile.as_ref().map(|p| format!("{p} profile")).unwrap_or_else(|| "Plugged in".into()),
            idle_line.map(|l| format!(" · {l}")).unwrap_or_default()
        ));
    }
    if let Some(p) = &snap.profiles {
        v.profiles = model(p.available.iter().map(|a| s(profile_name(a))).collect());
        v.profile = p.available.iter().position(|a| *a == p.active).map_or(-1, |i| i as i32);
        v.degraded = s(match p.degraded.as_str() {
            "" => "",
            "lap-detected" => "Performance is held back: the laptop is on a lap",
            "high-operating-temperature" => "Performance is held back: the computer is hot",
            _ => "Performance is held back",
        });
    } else if state.snapshot.is_some() {
        // Without power-profiles-daemon, its profiles are shown greyed out, with an alert (D-86),
        // rather than left out without a word (T-152).
        v.no_profiles = true;
        v.profiles = model(["power-saver", "balanced", "performance"].iter().map(|a| s(profile_name(a))).collect());
        v.profile = -1;
    }
    // When idle: what Lituus writes, so without anything that locks no lock is shown, also one
    // the file still has (R8-4); someone else's file as it is.
    let can_lock = state.can_lock();
    let foreign = state.idle_owner == Owner::Theirs;
    let idle = &if foreign { state.idle.clone() } else { lockable(&state.lockers, state.idle.clone()) };
    v.no_locker = !can_lock;
    v.lock_with = s(if state.lockers.contains(&idle.locker) {
        format!("With {}", idle.locker)
    } else if idle.own_locker() {
        "With your own lock command".to_owned()
    } else {
        "No lock screen installed".to_owned()
    });
    v.sleep_label = s(idle.sleep_label());
    v.idle_editable = !foreign;
    v.hypridle = state.hypridle;
    v.backlight = state.backlight;
    for (verb, now, names, at) in [
        ("dim", idle.dim, &mut v.dim_choices, &mut v.dim),
        ("lock", idle.lock, &mut v.lock_choices, &mut v.lock),
        ("screens-off", idle.screens_off, &mut v.screens_off_choices, &mut v.screens_off),
        ("suspend", idle.suspend, &mut v.suspend_choices, &mut v.suspend),
    ] {
        let _ = verb;
        let choices = time_choices(now);
        *names = model(choices.iter().map(|c| s(time_text(*c))).collect());
        *at = choices.iter().position(|c| *c == now).map_or(0, |i| i as i32);
    }
    v.dim_text = s(time_text(idle.dim));
    v.lock_text = s(time_text(idle.lock));
    v.screens_off_text = s(time_text(idle.screens_off));
    v.suspend_text = s(time_text(idle.suspend));
    v.lock_before_sleep = idle.lock_before_sleep;
    v.lockers = model(state.lockers.iter().map(s).collect());
    v.locker = state.lockers.iter().position(|l| *l == idle.locker).map_or(-1, |i| i as i32);
    v.not_loaded = state.not_loaded;
    // Batteries of the devices.
    v.devices = model(
        snap.devices
            .iter()
            .map(|d| PowerDevice {
                icon: s(device_icon(d.kind)),
                name: s(&d.name),
                sub: s(match (d.state, d.link.as_str()) {
                    (BatteryState::Charging, _) => "Charging",
                    (_, "") => "",
                    (_, link) => link,
                }),
                percent: (d.percent / 100.0) as f32,
            })
            .collect(),
    );
    // The lid and the power button: as chosen here, else as logind does it.
    let logind = snap.logind.clone().unwrap_or_default();
    let pick = |chosen: &str, logind_now: &'static str, choices: &[&str]| {
        let c = if chosen.is_empty() { logind_now } else { chosen };
        choices.iter().position(|x| *x == c).map_or(0, |i| i as i32)
    };
    v.has_lid = snap.lid;
    // Without anything that locks, Lock isn't offered, and a lid set to lock does nothing.
    let lid = state.lid_choices();
    let lid_pick = |chosen: &str, logind_now: &'static str| {
        let c = if chosen.is_empty() { logind_now } else { chosen };
        // Lock, when nothing would lock, is what happens then: nothing.
        let at = |x: &str| lid.iter().position(|o| *o == x);
        at(c).or_else(|| at("nothing")).map_or(0, |i| i as i32)
    };
    v.lid_options = model(
        lid.iter()
            .map(|c| {
                s(match *c {
                    "suspend" => "Suspend",
                    "lock" => "Lock",
                    _ => "Nothing",
                })
            })
            .collect(),
    );
    v.lid_battery = lid_pick(&state.lid_battery, lid_choice(&logind.lid));
    v.lid_plugged = lid_pick(&state.lid_plugged, lid_choice(&logind.lid_external_power));
    v.lid_external = lid_pick(&state.lid_external, lid_choice(&logind.lid_docked));
    v.power_key = pick(&state.power_key, key_choice(&logind.power_key), &KEY);
    let chosen_lid = !state.lid_battery.is_empty();
    let chosen_key = !state.power_key.is_empty();
    v.lid_note = s(if chosen_lid && snap.logind.is_some() && !logind.leaves_lid() {
        "systemd-logind still handles the lid itself. Add HandleLidSwitch=ignore, HandleLidSwitchExternalPower=ignore and \
         HandleLidSwitchDocked=ignore under [Login] in /etc/systemd/logind.conf.d/lituus.conf, then have it read the file: \
         sudo systemctl kill -s HUP systemd-logind (restarting it would end your session)."
    } else {
        "Lituus writes these as Hyprland binds on the lid switch, in its own file."
    });
    v.key_note = s(if chosen_key && snap.logind.is_some() && !logind.leaves_power_key() {
        "systemd-logind still handles the key itself. Add HandlePowerKey=ignore under [Login] in \
         /etc/systemd/logind.conf.d/lituus.conf, then have it read the file: sudo systemctl kill -s HUP systemd-logind \
         (restarting it would end your session)."
    } else {
        "A Hyprland bind on the power key, in Lituus's own file."
    });
    v
}

pub fn render(window: &MainWindow, state: &State) {
    window.set_power(view(state));
}

/// `lituus --lid`, from the lid's Hyprland bind: does what the Power page chose for now: on
/// battery, plugged in, or with another screen connected.
pub fn lid_closed() {
    let config = crate::config::load(&crate::config::path());
    let on_battery = tokio::runtime::Builder::new_current_thread().enable_all().build().is_ok_and(|rt| {
        rt.block_on(async {
            match Client::system().await {
                Ok(client) => client.snapshot().await.on_battery,
                Err(_) => false,
            }
        })
    });
    let external = lituus_hypr::Hyprland::from_env()
        .and_then(|h| h.monitors())
        .is_ok_and(|ms| ms.iter().any(|m| !is_internal(&m.name)));
    let choice = if external {
        &config.power.lid_external
    } else if on_battery {
        &config.power.lid_battery
    } else {
        &config.power.lid_plugged
    };
    let command: &[&str] = match choice.as_str() {
        "suspend" => &["systemctl", "suspend"],
        "lock" => &["loginctl", "lock-session"],
        _ => return,
    };
    let _ = std::process::Command::new(command[0]).args(&command[1..]).status();
}

/// A laptop's own panel: eDP, LVDS or DSI.
fn is_internal(name: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|p| name.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_process_is_not_running() {
        assert!(alive(std::process::id()));
        assert!(!alive(u32::MAX));
        // Ended but not waited for: a zombie, which counts as gone (a restart waits for it).
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while alive(child.id()) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!alive(child.id()));
        let _ = child.wait();
    }
    use lituus_power::{Battery, Charge, ChargeLimit, DeviceBattery, Logind, Profiles};
    use slint::Model;

    fn laptop() -> Snapshot {
        Snapshot {
            profiles: Some(Profiles {
                active: "balanced".into(),
                available: vec!["power-saver".into(), "balanced".into(), "performance".into()],
                degraded: String::new(),
            }),
            batteries: vec![Battery {
                path: "/bat".into(),
                name: "BAT0".into(),
                percent: 64.0,
                state: BatteryState::Charging,
                time_to_full: 7800,
                energy_full: 52.1,
                energy_full_design: 57.0,
                health: 91.4,
                cycles: Some(312),
                charge_limit: Some(ChargeLimit { enabled: true, end: 80 }),
                ..Battery::default()
            }],
            charge: Some(Charge {
                percent: 64.0,
                state: BatteryState::Charging,
                time_to_full: 7800,
                ..Charge::default()
            }),
            devices: vec![DeviceBattery {
                name: "MX Master 3S".into(),
                kind: DeviceKind::Mouse,
                percent: 80.0,
                link: "Logitech receiver".into(),
                ..DeviceBattery::default()
            }],
            lid: true,
            logind: Some(Logind {
                lid: "suspend".into(),
                lid_external_power: "suspend".into(),
                lid_docked: "ignore".into(),
                power_key: "poweroff".into(),
            }),
            upower: true,
            ..Snapshot::default()
        }
    }

    #[test]
    fn a_laptop_shows_its_battery_profile_devices_and_lid() {
        let state = State { snapshot: Some(laptop()), lockers: vec!["hyprlock".into()], ..State::default() };
        let v = view(&state);
        assert_eq!((v.hero.name.as_str(), v.hero.meta.as_str()), ("64 %", "Charging · 2 h 10 min to full"));
        assert_eq!(v.hero.detail, "BAT0 · health 91 %");
        assert_eq!(v.profile, 1);
        assert_eq!(
            v.profiles.iter().map(|p| p.to_string()).collect::<Vec<_>>(),
            ["Power saver", "Balanced", "Performance"]
        );
        let stats: Vec<(String, String)> =
            v.battery_stats.iter().map(|r| (r.label.to_string(), r.value.to_string())).collect();
        assert_eq!(stats, [("Health".into(), "91 % · 52.1 of 57 Wh".into()), ("Charge cycles".into(), "312".into())]);
        assert!(v.has_charge_limit && v.charge_limit);
        assert_eq!(v.charge_limit_label, "Limit charging to 80 %");
        assert_eq!(v.devices.row_count(), 1);
        // Not chosen here: logind's handling is shown.
        assert_eq!((v.lid_battery, v.lid_plugged, v.lid_external, v.power_key), (0, 0, 2, 1));
        assert_eq!(status(&state), "64%");
    }

    #[test]
    fn a_desktop_shows_the_mains_and_the_profile() {
        let mut snap = laptop();
        snap.batteries.clear();
        snap.charge = None;
        snap.lid = false;
        let state = State { snapshot: Some(snap), ..State::default() };
        let v = view(&state);
        assert_eq!((v.hero.name.as_str(), v.hero.meta.as_str()), ("Plugged in", "No battery · desktop"));
        assert!(!v.has_battery && !v.has_lid);
        assert_eq!(status(&state), "Balanced");
    }

    #[test]
    fn missing_power_services_are_said_and_greyed_out() {
        // No UPower: not "No battery · desktop", which a laptop isn't.
        let mut snap = laptop();
        snap.batteries.clear();
        snap.charge = None;
        snap.devices.clear();
        snap.upower = false;
        let state = State { snapshot: Some(snap.clone()), ..State::default() };
        let v = view(&state);
        assert_eq!(
            (v.hero.name.as_str(), v.hero.meta.as_str(), v.hero.tone.as_str()),
            ("Not available", "UPower isn't installed", "warn")
        );
        assert!(v.no_upower && !v.no_profiles);
        assert_eq!(status(&state), "Balanced");
        // No power-profiles-daemon either: its profiles greyed out, none chosen.
        snap.profiles = None;
        let state = State { snapshot: Some(snap), ..State::default() };
        let v = view(&state);
        assert!(v.no_profiles);
        assert_eq!(v.profile, -1);
        assert_eq!(v.profiles.row_count(), 3);
        assert_eq!(v.sub, "No profile");
        assert_eq!(status(&state), "missing");
        // Still reading: nothing is said missing yet.
        let v = view(&State::default());
        assert!(!v.no_upower && !v.no_profiles);
    }

    #[test]
    fn idle_times_offer_the_files_own_and_say_never() {
        assert_eq!(time_choices(None)[0], None);
        assert!(time_choices(Some(660)).contains(&Some(660)), "11 min from a dotfiles' file");
        assert_eq!(time_text(Some(660)), "After 11 min");
        assert_eq!(time_text(Some(150)), "After 150 s");
        assert_eq!(time_text(None), "Never");
        let idle = Idle { lock: Some(600), screens_off: Some(660), ..Idle::default() };
        let state = State { idle, idle_owner: Owner::Theirs, ..State::default() };
        let v = view(&state);
        assert!(!v.idle_editable, "someone else's file is read only");
        assert_eq!(v.screens_off_text, "After 11 min");
    }

    /// A hypridle.conf that's there but can't be read as text (a Latin-1 comment, no permission)
    /// is someone else's file, not no file: the page took it for none, let the times be changed,
    /// and wrote Lituus's file over it without the .bak that Set up… keeps. Only a file that
    /// isn't there is none.
    #[test]
    fn a_hypridle_conf_that_cant_be_read_isnt_taken_for_none() {
        let latin1 = b"# caf\xe9\nlistener {\n    timeout = 600\n    on-timeout = loginctl lock-session\n}\n".to_vec();
        let (owner, idle) = idle_from(Ok(latin1));
        assert_eq!(owner, Owner::Theirs, "a file that isn't UTF-8 is still the user's file");
        assert_eq!(idle.lock, Some(600), "read as far as it can be");
        let state = State { idle, idle_owner: owner, ..State::default() };
        assert!(!view(&state).idle_editable, "someone else's file is read only");
        let (owner, _) = idle_from(Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)));
        assert_eq!(owner, Owner::Theirs, "a file that can't be opened is still the user's file");
        let (owner, idle) = idle_from(Err(std::io::Error::from(std::io::ErrorKind::NotFound)));
        assert_eq!(owner, Owner::Missing);
        assert_eq!(idle, Idle::default(), "no file: the lock screen is the first one installed (`lockable`)");
        // Lituus's own, also one an earlier version wrote (its first line said where the copy was).
        let old = "# Written by Lituus (Power). Lituus rewrites this file; your own copy is hypridle.conf.bak.\n";
        assert_eq!(idle_from(Ok(old.into())).0, Owner::Ours);
    }

    /// A time that isn't whole minutes is chosen in its row, not Never; and without a backlight,
    /// the hero says when the screens turn off, not the dim time (the docs review, N-35).
    #[test]
    fn seconds_are_a_choice_and_the_hero_says_the_screens_time() {
        let idle = Idle { dim: Some(150), lock: Some(300), screens_off: Some(330), ..Idle::default() };
        let state = State { idle, idle_owner: Owner::Theirs, ..State::default() };
        let v = view(&state);
        let chosen = v.screens_off_choices.row_data(v.screens_off as usize).unwrap();
        assert_eq!((chosen.as_str(), v.screens_off_text.as_str()), ("After 330 s", "After 330 s"));
        assert!(v.sub.contains("the screens turn off after 330 s"), "{}", v.sub);
        let lit = view(&State { backlight: true, ..state });
        assert!(lit.sub.contains("the screens dim after 150 s"), "{}", lit.sub);
    }

    /// A ThinkPad's two batteries: the charge is both together, each one's shown, and the
    /// charge limit goes on or off on both (R7-6).
    #[test]
    fn two_batteries_show_their_charge_together_and_both_are_limited() {
        let (tx, rx) = channel();
        let mut snap = laptop();
        let bat0 = Battery {
            path: "/bat0".into(),
            name: "BAT0".into(),
            percent: 100.0,
            health: 95.0,
            charge_limit: Some(ChargeLimit { enabled: true, end: 80 }),
            ..Battery::default()
        };
        let bat1 = Battery {
            path: "/bat1".into(),
            name: "BAT1".into(),
            percent: 10.0,
            health: 85.0,
            charge_limit: Some(ChargeLimit { enabled: false, end: 80 }),
            ..Battery::default()
        };
        snap.batteries = vec![bat0, bat1];
        snap.charge = Some(Charge { percent: 32.0, state: BatteryState::Discharging, ..Charge::default() });
        let mut state = State { snapshot: Some(snap), commands: Some(tx), ..State::default() };
        let v = view(&state);
        assert_eq!((v.hero.name.as_str(), v.hero.detail.as_str()), ("32 %", "BAT0 100 % · BAT1 10 %"));
        assert_eq!(status(&state), "32%");
        let labels: Vec<String> = v.battery_stats.iter().map(|r| r.label.to_string()).collect();
        assert_eq!(labels, ["Health of BAT0", "Charge cycles of BAT0", "Health of BAT1", "Charge cycles of BAT1"]);
        // On for one only: off, and turning it on turns it on for both.
        assert!(v.has_charge_limit && !v.charge_limit);
        act(None, &mut state, "charge-limit", 0);
        assert_eq!(rx.try_recv(), Ok(Command::ChargeLimit(vec!["/bat0".into(), "/bat1".into()], true)));
    }

    /// The battery's state says nothing of the mains (Unknown at a charge limit): whether it's on
    /// battery is UPower's OnBattery (R8-9).
    #[test]
    fn an_unknown_state_says_plugged_in_or_on_battery_as_upower_does() {
        let mut snap = laptop();
        snap.charge = Some(Charge { percent: 80.0, state: BatteryState::Unknown, ..Charge::default() });
        let state = State { snapshot: Some(snap.clone()), ..State::default() };
        assert_eq!(view(&state).hero.meta, "Plugged in");
        snap.on_battery = true;
        let state = State { snapshot: Some(snap), ..State::default() };
        assert_eq!(view(&state).hero.meta, "On battery");
    }

    /// Without a lock screen nothing offers to lock, a lock time already set isn't shown or
    /// written again, and the lid has no Lock (R8-4). Someone else's file, or one that locks with
    /// its own lock_cmd, may well lock.
    #[test]
    fn without_a_lock_screen_nothing_offers_to_lock() {
        let idle = Idle { lock: Some(300), lock_before_sleep: true, ..Idle::default() };
        let mut state = State {
            hypridle: true,
            idle: idle.clone(),
            idle_owner: Owner::Ours,
            snapshot: Some(laptop()),
            ..State::default()
        };
        assert!(!state.can_lock());
        let v = view(&state);
        assert!(v.no_locker && !v.lock_before_sleep);
        assert_eq!((v.lock, v.lock_text.as_str(), v.lock_with.as_str()), (0, "Never", "No lock screen installed"));
        let options: Vec<String> = v.lid_options.iter().map(|o| o.to_string()).collect();
        assert_eq!(options, ["Suspend", "Nothing"]);
        // logind locks on the lid of this one: shown as Nothing, which is what happens.
        state.snapshot.as_mut().unwrap().logind.as_mut().unwrap().lid = "lock".into();
        assert_eq!(view(&state).lid_battery, 1);
        // What's written has no lock at all.
        let text = hypridle::write(&lockable(&state.lockers, idle.clone()), true, false);
        assert!(!text.contains("lock"), "{text}");
        // A lock screen installed: Lock again, with it.
        state.lockers = vec!["swaylock".into()];
        assert!(state.can_lock());
        let v = view(&state);
        assert!(!v.no_locker && v.lock_before_sleep);
        assert_eq!(
            (v.lock_text.as_str(), v.lock_with.as_str(), v.lid_options.row_count()),
            ("After 5 min", "With swaylock", 3)
        );
        let text = hypridle::write(&lockable(&state.lockers, idle.clone()), true, false);
        assert!(text.contains("lock_cmd = pidof swaylock || swaylock"), "{text}");
        // Someone else's file isn't said to be unable to lock, nor is a file with its own lock_cmd.
        let theirs = State { idle, idle_owner: Owner::Theirs, ..State::default() };
        assert!(theirs.can_lock());
        let own = hypridle::parse(&format!("{}\ngeneral {{\n lock_cmd = waylock\n}}\n", hypridle::HEADER));
        let own = State { idle: own, idle_owner: Owner::Ours, ..State::default() };
        assert!(own.can_lock());
        assert_eq!(view(&own).lock_with, "With your own lock command");
    }

    /// A hypridle.conf that hibernates says so in its row (R7-5).
    #[test]
    fn a_file_that_hibernates_says_hibernate() {
        let idle = hypridle::parse("listener {\n timeout = 1800\n on-timeout = systemctl hibernate\n}\n");
        let v = view(&State { idle, idle_owner: Owner::Theirs, ..State::default() });
        assert_eq!((v.sleep_label.as_str(), v.suspend_text.as_str()), ("Hibernate", "After 30 min"));
    }

    #[test]
    fn binds_go_to_lituus_file_in_its_language() {
        let state = State {
            lid_battery: "suspend".into(),
            lid_plugged: "lock".into(),
            lid_external: "nothing".into(),
            power_key: "suspend".into(),
            ..State::default()
        };
        let lua = binds(&state, true, "lituus");
        assert!(
            lua.contains(r#"hl.bind("switch:on:Lid Switch", hl.dsp.exec_cmd("lituus --lid"), { locked = true })"#),
            "{lua}"
        );
        assert!(
            lua.contains(r#"hl.bind("XF86PowerOff", hl.dsp.exec_cmd("systemctl suspend"), { locked = true })"#),
            "{lua}"
        );
        let conf = binds(&state, false, "lituus");
        assert!(conf.contains("bindl = , switch:on:Lid Switch, exec, lituus --lid"), "{conf}");
        assert!(conf.contains("bindl = , XF86PowerOff, exec, systemctl suspend"), "{conf}");
        // A second write replaces the first, in a file with other pages' parts.
        let file = "-- Written by Lituus (Input). Change it in Lituus.\nhl.config({ input = {} })\n";
        let once = lituus_hypr::with_section(file, SECTION, &lua);
        let twice = lituus_hypr::with_section(&once, SECTION, &binds(&state, true, "lituus"));
        assert_eq!(once, twice);
        assert!(twice.contains("hl.config({ input = {} })"));
        // Nothing on every case: no bind at all.
        let none = State {
            lid_battery: "nothing".into(),
            lid_plugged: "nothing".into(),
            lid_external: "nothing".into(),
            power_key: "nothing".into(),
            ..State::default()
        };
        assert_eq!(binds(&none, true, "lituus").lines().count(), 1);
    }

    /// The lid's bind follows Lituus when it moved, and is left alone otherwise (T-195).
    #[test]
    fn the_lid_bind_follows_lituus() {
        let dir = std::env::temp_dir().join(format!("lituus-lid-bind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state = State { lid_battery: "suspend".into(), ..State::default() };
        for lua in [true, false] {
            let file = lituus_hypr::ConfigFile::new(&dir, lua);
            assert!(!rewrite_stale_binds(&state, &file, "lituus"), "nothing written yet");
            file.write_section(SECTION, &binds(&state, lua, "/old/place/lituus")).unwrap();
            assert!(!rewrite_stale_binds(&state, &file, "/old/place/lituus"), "already this one");
            assert!(rewrite_stale_binds(&state, &file, "lituus"));
            let part = file.read_section(SECTION).unwrap();
            assert!(part.contains(&crate::setup::exec_text(lua, "lituus", "--lid")), "{part}");
            assert!(!part.contains("/old/place"), "{part}");
            assert!(!rewrite_stale_binds(&state, &file, "lituus"), "written once");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn new_binds_have_hyprland_read_its_config_again() {
        use std::io::{Read, Write};
        let dir = std::env::temp_dir().join(format!("lituus-power-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(dir.join(".socket.sock")).unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 64];
            let n = socket.read(&mut request).unwrap();
            socket.write_all(b"ok").unwrap();
            String::from_utf8_lossy(&request[..n]).into_owned()
        });
        assert_eq!(apply(&lituus_hypr::Hyprland::at(&dir)), Ok(()));
        assert_eq!(server.join().unwrap(), "reload");
        // Without the socket, the page says the change is saved but not applied.
        std::fs::remove_dir_all(&dir).unwrap();
        let e = apply(&lituus_hypr::Hyprland::at(&dir)).unwrap_err();
        assert!(e.starts_with("Saved, but Hyprland didn't read it again"), "{e}");
    }

    #[test]
    fn the_internal_panel_is_known_by_its_name() {
        assert!(is_internal("eDP-1") && is_internal("LVDS-1") && !is_internal("DP-3") && !is_internal("HDMI-A-2"));
    }
}
