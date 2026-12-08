//! The Bluetooth page: what it shows, worked out from a BlueZ snapshot and the page's state
//! (pure, so it's tested without a window); the thread that talks to BlueZ; and the glue that
//! turns the page's clicks into commands for that thread.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use lituus_bt::{Adapter, AgentEvent, Answer, Ask, Device, DeviceKind, PairingRequest, Snapshot};
use slint::{ComponentHandle, SharedString};

use crate::audio;
use crate::{
    APP, Action, App, BtPage, BtPair, BtRow, BtSection, Chip, ChipRow, Confirm, Confirmed, DetailItem, Details,
    HeroInfo, Hint, MainWindow, NavItem, Toggle, model, update,
};

/// The Visible switch keeps the computer visible this long ("3 minutes" in the adapter dialog;
/// "Always" is 0, no limit).
const VISIBLE_FOR: u32 = 180;
const NOT_RUNNING_COMMAND: &str = "sudo systemctl enable --now bluetooth";

/// What the Bluetooth thread does for the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Power {
        adapter: String,
        on: bool,
    },
    /// Visible to other devices for `timeout` seconds (0: until switched off).
    Discoverable {
        adapter: String,
        on: bool,
        timeout: u32,
    },
    /// How long the next "visible" lasts; restarts the time if it's visible now.
    DiscoverableTimeout {
        adapter: String,
        timeout: u32,
    },
    Pairable {
        adapter: String,
        on: bool,
    },
    AdapterAlias {
        adapter: String,
        alias: String,
    },
    Discover {
        adapter: String,
        on: bool,
    },
    /// Pairs, trusts and connects.
    Pair {
        device: String,
    },
    CancelPairing {
        device: String,
    },
    Connect {
        device: String,
    },
    Disconnect {
        device: String,
    },
    Trust {
        device: String,
        on: bool,
    },
    Block {
        device: String,
        on: bool,
    },
    Rename {
        device: String,
        alias: String,
    },
    Forget {
        adapter: String,
        device: String,
    },
    /// Lifts rfkill's soft block on Bluetooth.
    Unblock,
    /// Reads everything again now ("Check again").
    Refresh,
}

impl Command {
    /// The device a command is about, for its row's "Connecting…".
    fn device(&self) -> Option<&str> {
        match self {
            Self::Pair { device } | Self::Connect { device } | Self::Disconnect { device } => Some(device),
            _ => None,
        }
    }
}

/// What the Bluetooth thread tells the page.
#[derive(Debug)]
pub enum Event {
    Snapshot(Result<Snapshot, lituus_bt::Error>),
    Done(Command),
    Failed(Command, lituus_bt::Error),
    Agent(AgentEvent),
    /// rfkill couldn't be written to.
    UnblockFailed(String),
}

/// A message above the list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub title: String,
    pub text: String,
    pub tone: &'static str,
    /// What "Try again" runs.
    pub retry: Option<Command>,
}

/// A request from the pairing agent, or a code it shows, waiting for the user.
#[derive(Debug)]
pub enum Prompt {
    Ask(PairingRequest),
    Display { device: String, code: String, entered: Option<u16> },
}

impl Prompt {
    fn device(&self) -> &str {
        match self {
            Self::Ask(request) => &request.device,
            Self::Display { device, .. } => device,
        }
    }
}

/// The page's state on the UI thread.
#[derive(Default)]
pub struct State {
    pub snapshot: Option<Snapshot>,
    /// Why there's no snapshot: BlueZ isn't running, or the bus failed.
    pub error: Option<String>,
    pub not_running: bool,
    pub selected: Option<String>,
    /// The device whose last pairing failed, and why.
    pub failed: Option<(String, String)>,
    /// Devices with a pairing or connection under way.
    pub busy: HashSet<String>,
    pub message: Option<Message>,
    /// When "Visible" ends, if Lituus switched it on (or changed its time) with a limit.
    pub visible_until: Option<Instant>,
    pub prompt: Option<Prompt>,
    pub prompts: VecDeque<Prompt>,
    /// The dialog's fields are cleared once when it opens.
    pub reset_prompt: bool,
    pub adapter_open: bool,
    /// The device being renamed.
    pub rename: Option<String>,
    /// The page is open, so it looks for devices.
    pub open: bool,
    pub commands: Option<tokio::sync::mpsc::UnboundedSender<Command>>,
    pub row_ids: Vec<String>,
    /// What NetworkManager offers for phones' internet, by Bluetooth address (upper case).
    pub tether: std::collections::HashMap<String, Tether>,
    /// Who files are always accepted from: the same list as the files thread's.
    pub accept_from: crate::files::AcceptFrom,
    /// The files thread found no obexd: sending and receiving files are greyed out (R5-3).
    pub obexd_missing: bool,
}

/// A phone's internet over Bluetooth, as NetworkManager has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tether {
    /// NetworkManager's Bluetooth device for the phone.
    pub device: String,
    /// A saved connection for it, to use again.
    pub connection: Option<String>,
    /// While it's on: the active connection, and a line about it.
    pub active: Option<String>,
    pub status: String,
}

impl State {
    fn adapter(&self) -> Option<&Adapter> {
        self.snapshot.as_ref().and_then(Snapshot::adapter)
    }

    fn device(&self, path: &str) -> Option<&Device> {
        self.snapshot.as_ref().and_then(|s| s.device(path))
    }

    pub fn send(&mut self, command: Command) {
        if let Some(device) = command.device() {
            self.busy.insert(device.to_owned());
        }
        if matches!(command, Command::Pair { .. } | Command::Connect { .. }) {
            self.message = None;
        }
        if let Command::Pair { device } = &command
            && self.failed.as_ref().is_some_and(|(d, _)| d == device)
        {
            self.failed = None;
        }
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }
}

fn s(text: impl Into<SharedString>) -> SharedString {
    text.into()
}

/// The words for a kind of device: in a row's meta, and as its type.
fn kind_label(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Headphones => "headphones",
        DeviceKind::Headset => "headset",
        DeviceKind::Speaker => "speaker",
        DeviceKind::Phone => "phone",
        DeviceKind::Computer => "computer",
        DeviceKind::Keyboard => "keyboard",
        DeviceKind::Mouse => "mouse",
        DeviceKind::Gamepad => "game controller",
        DeviceKind::Other => "device",
    }
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

pub fn icon(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Headphones | DeviceKind::Headset => "headphones",
        DeviceKind::Speaker => "speaker",
        DeviceKind::Phone => "phone",
        DeviceKind::Computer => "computer",
        DeviceKind::Keyboard => "keyboard",
        DeviceKind::Mouse => "mouse",
        DeviceKind::Gamepad => "gamepad",
        DeviceKind::Other => "bluetooth",
    }
}

/// Signal strength as bars, from the RSSI.
fn bars(rssi: i16) -> i32 {
    match rssi {
        -60.. => 4,
        -70..-60 => 3,
        -80..-70 => 2,
        _ => 1,
    }
}

/// The services Lituus names, by UUID, with what an untrusted device asking for one wants.
fn service(uuid: &str) -> Option<(&'static str, &'static str)> {
    let short = uuid.strip_prefix("0000")?.strip_suffix("-0000-1000-8000-00805f9b34fb")?;
    Some(match short {
        "110b" => ("Audio sink (A2DP)", "play audio"),
        "110a" => ("Audio source (A2DP)", "play audio on this computer"),
        "110e" | "110c" | "110f" => ("Remote control (AVRCP)", "control playback"),
        "111e" => ("Hands-free (HFP)", "use its microphone"),
        "111f" => ("Hands-free gateway", "take calls through this computer"),
        "1108" | "1112" => ("Headset (HSP)", "use its microphone"),
        "1115" => ("Network user (PAN)", "use the network"),
        "1116" => ("Network access (PAN)", "share its network"),
        "1103" => ("Dial-up networking", "share its network"),
        "1105" => ("Send files (OBEX)", "send files"),
        "1106" => ("File transfer (FTP)", "browse files"),
        "112f" | "1130" => ("Phonebook", "read the phonebook"),
        "1132" | "1133" | "1134" => ("Messages", "read messages"),
        "1124" => ("Keyboard or mouse (HID)", "act as a keyboard or mouse"),
        "1812" => ("Keyboard or mouse (HID over LE)", "act as a keyboard or mouse"),
        "180f" => ("Battery", "report its battery"),
        "180a" => ("Device information", "read device information"),
        _ => return None,
    })
}

/// How pairing with a nearby device will go, as a sentence and as a short label.
fn pairing_method(device: &Device) -> (&'static str, &'static str) {
    if device.legacy_pairing {
        return ("It uses an older pairing method, so you'll type a fixed PIN.", "Fixed PIN");
    }
    match device.kind() {
        DeviceKind::Keyboard => ("You'll be asked to type a code on the keyboard.", "Type a code on the device"),
        DeviceKind::Phone | DeviceKind::Computer => ("Both screens show a code to compare.", "Compare a code"),
        DeviceKind::Headphones | DeviceKind::Headset | DeviceKind::Speaker => {
            ("Put it in pairing mode first; it won't show a code.", "No code")
        }
        _ => ("", "Depends on the device"),
    }
}

/// The sidebar's entry.
pub fn nav(state: &State, current: bool) -> NavItem {
    // Short: it's the status on the right of the sidebar item.
    let sub = if state.not_running {
        "Not running".to_owned()
    } else if state.error.is_some() {
        "Error".to_owned()
    } else {
        match (state.snapshot.as_ref(), state.adapter()) {
            (None, _) => String::new(),
            (Some(_), None) => "None".to_owned(),
            (Some(_), Some(a)) if a.blocked() => "Blocked".to_owned(),
            (Some(_), Some(a)) if !a.powered => "Off".to_owned(),
            (Some(snap), Some(a)) => match snap.devices_of(&a.path).filter(|d| d.connected).count() {
                0 => "On".to_owned(),
                n => format!("{n} on"),
            },
        }
    };
    NavItem {
        id: s("bluetooth"),
        label: s("Bluetooth"),
        sub: s(sub),
        icon: s("bluetooth"),
        current,
        ..NavItem::default()
    }
}

/// A paired device in the quick popup.
#[derive(Clone, Debug, PartialEq)]
pub struct QuickDevice {
    /// "bt:" and its path.
    pub id: String,
    pub name: String,
    /// "Connected · 82 %", "Connecting…", "Game controller".
    pub meta: String,
    pub icon: &'static str,
    pub connected: bool,
    /// Connecting or disconnecting.
    pub busy: bool,
}

/// How many paired devices the popup's Bluetooth page lists.
pub const QUICK_DEVICES: usize = 8;

/// The quick popup's Bluetooth: whether it's on (`None` without an adapter, or without BlueZ),
/// and the paired devices while it's on (`QUICK_DEVICES` at most), connected first.
pub fn quick(state: &State) -> (Option<bool>, Vec<QuickDevice>) {
    if state.not_running {
        return (None, Vec::new());
    }
    let (Some(snap), Some(adapter)) = (state.snapshot.as_ref(), state.adapter()) else { return (None, Vec::new()) };
    if !adapter.powered {
        return (Some(false), Vec::new());
    }
    let mut devices: Vec<&Device> = snap.devices_of(&adapter.path).filter(|d| d.paired && !d.blocked).collect();
    devices.sort_by_key(|d| (!d.connected, d.alias.to_lowercase()));
    let devices = devices
        .into_iter()
        .take(QUICK_DEVICES)
        .map(|d| {
            let busy = state.busy.contains(&d.path);
            let meta = match (busy, d.connected, d.battery) {
                (true, true, _) => "Disconnecting…".to_owned(),
                (true, false, _) => "Connecting…".to_owned(),
                (false, true, Some(b)) => format!("Connected · {b} %"),
                (false, true, None) => "Connected".to_owned(),
                (false, false, _) => capitalised(kind_label(d.kind())),
            };
            QuickDevice {
                id: format!("bt:{}", d.path),
                name: d.alias.clone(),
                meta,
                icon: icon(d.kind()),
                connected: d.connected,
                busy,
            }
        })
        .collect();
    (Some(true), devices)
}

/// The empty state for a page that has no list: (state, icon, title, text, command, action).
fn empty(state: &State) -> Option<(&'static str, &'static str, String, String, &'static str, &'static str)> {
    if state.not_running {
        return Some((
            "no-service",
            "bluetooth-off",
            "The Bluetooth service isn't running".into(),
            "Lituus talks to BlueZ, which isn't running. Install the bluez package if needed, then start it:".into(),
            NOT_RUNNING_COMMAND,
            "Check again",
        ));
    }
    if let Some(error) = &state.error {
        return Some((
            "no-service",
            "warning",
            "Couldn't reach Bluetooth".into(),
            format!("{error}."),
            "",
            "Check again",
        ));
    }
    let Some(_) = &state.snapshot else {
        return Some(("loading", "", "Reading Bluetooth…".into(), String::new(), "", ""));
    };
    match state.adapter() {
        None => Some((
            "no-adapter",
            "bluetooth-off",
            "No Bluetooth adapter".into(),
            "This computer has no Bluetooth adapter, or its driver isn't loaded. A USB adapter shows up here as soon as it's plugged in.".into(),
            "",
            "",
        )),
        Some(a) if a.blocked() => Some((
            "blocked",
            "plane",
            "Bluetooth is blocked".into(),
            "Airplane mode or a hardware switch turned the Bluetooth radio off (rfkill). If a switch blocks it, flip the switch; Lituus notices right away.".into(),
            "",
            "Unblock",
        )),
        Some(a) if !a.powered => Some((
            "off",
            "bluetooth-off",
            "Bluetooth is off".into(),
            "Paired devices stay paired and reconnect when you turn it back on.".into(),
            "",
            "Turn on Bluetooth",
        )),
        Some(_) => None,
    }
}

/// The time the computer stays visible ("2:41"), when Lituus knows it: BlueZ doesn't say, so
/// only when Lituus switched it on with a limit.
fn visible_left(adapter: &Adapter, until: Option<Instant>, now: Instant) -> Option<String> {
    if !adapter.discoverable || adapter.discoverable_timeout == 0 {
        return None;
    }
    let left = until?.saturating_duration_since(now).as_secs();
    (left > 0).then(|| format!("{}:{:02}", left / 60, left % 60))
}

struct RowData {
    id: String,
    name: String,
    meta: String,
    tone: &'static str,
    icon: &'static str,
    battery: i32,
    bars: i32,
    button: &'static str,
}

fn paired_row(device: &Device, state: &State) -> RowData {
    let kind = kind_label(device.kind());
    let busy = state.busy.contains(&device.path);
    let (meta, tone) = if busy && device.connected {
        ("Disconnecting…".to_owned(), "muted")
    } else if busy {
        ("Connecting…".to_owned(), "muted")
    } else if device.blocked {
        (format!("Blocked · {kind}"), "danger")
    } else if device.connected {
        (format!("Connected · {kind}"), "accent")
    } else {
        (format!("Paired · {kind}"), "muted")
    };
    RowData {
        id: device.path.clone(),
        name: device.alias.clone(),
        meta,
        tone,
        icon: icon(device.kind()),
        battery: device.battery.filter(|_| device.connected).map(i32::from).unwrap_or(-1),
        bars: -1,
        button: if !device.connected && !device.blocked && !busy { "Connect" } else { "" },
    }
}

fn nearby_row(device: &Device, state: &State) -> RowData {
    let kind = capitalised(kind_label(device.kind()));
    let busy = state.busy.contains(&device.path);
    let failed = state.failed.as_ref().is_some_and(|(d, _)| d == &device.path);
    let (meta, tone) = if busy {
        ("Pairing…".to_owned(), "muted")
    } else if failed {
        (format!("Couldn't pair · {}", kind.to_lowercase()), "danger")
    } else {
        (kind, "muted")
    };
    RowData {
        id: device.path.clone(),
        name: device.alias.clone(),
        meta,
        tone,
        icon: icon(device.kind()),
        battery: -1,
        bars: device.rssi.map(bars).unwrap_or(-1),
        button: if busy { "" } else { "Pair" },
    }
}

/// Chips break into lines of about the pane's width (Slint has no wrapping layout).
fn chip_rows(chips: Vec<Chip>) -> Vec<ChipRow> {
    const LINE: usize = 52;
    let mut rows: Vec<Vec<Chip>> = Vec::new();
    let mut width = 0;
    for chip in chips {
        // Roughly: characters, plus the dot and padding.
        let w = chip.label.chars().count() + 6;
        if rows.is_empty() || width + w > LINE {
            rows.push(Vec::new());
            width = 0;
        }
        width += w;
        rows.last_mut().expect("a line").push(chip);
    }
    rows.into_iter().map(|chips| ChipRow { chips: model(chips) }).collect()
}

fn services(device: &Device) -> Vec<ChipRow> {
    let mut seen = HashSet::new();
    let chips = device
        .uuids
        .iter()
        .filter_map(|u| service(u))
        .filter(|(label, _)| seen.insert(*label))
        .map(|(label, _)| Chip { label: s(label), on: device.connected })
        .collect();
    chip_rows(chips)
}

fn action(id: &str, label: &str, kind: &str, enabled: bool) -> Action {
    Action { id: s(id), label: s(label), kind: s(kind), enabled }
}

fn item(label: &str, value: impl Into<SharedString>, mono: bool) -> DetailItem {
    DetailItem { label: s(label), value: value.into(), mono }
}

/// A connected headset's or speaker's sound card, from the Sound thread's cards (R5-7).
fn audio_card<'a>(device: &Device, cards: &'a [lituus_sound::Card]) -> Option<&'a lituus_sound::Card> {
    if !device.connected || !device.audio() {
        return None;
    }
    cards.iter().find(|c| c.address.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&device.address)))
}

/// The audio choice for a connected headset or speaker: the options, and the one in use.
fn audio_choice(device: &Device, cards: &[lituus_sound::Card]) -> Option<(Vec<audio::Choice>, Option<usize>)> {
    let (choices, selected) = audio::choices(audio_card(device, cards)?);
    (!choices.is_empty()).then_some((choices, selected))
}

fn details(device: &Device, adapter: &Adapter, state: &State) -> Details {
    let busy = state.busy.contains(&device.path);
    let kind = capitalised(kind_label(device.kind()));
    let mut d = Details {
        title: s(&device.alias),
        chips_label: s("Services"),
        chips: model(services(device)),
        ..Details::default()
    };
    let mut items = Vec::new();
    if device.paired {
        d.renamable = true;
        let (status, tone) = match () {
            _ if busy && device.connected => ("Disconnecting…", "muted"),
            _ if busy => ("Connecting…", "muted"),
            _ if device.blocked => ("Blocked", "danger"),
            _ if device.connected => ("Connected", "accent"),
            _ => ("Paired", "muted"),
        };
        d.status = s(status);
        d.status_tone = s(tone);
        if let Some(battery) = device.battery.filter(|_| device.connected) {
            d.status_extra = s(format!("· battery {battery} %"));
            items.push(item("Battery", format!("{battery} %"), false));
        }
        let connect = if device.connected {
            action("disconnect", "Disconnect", "secondary", !busy)
        } else {
            action("connect", "Connect", "primary", !busy && !device.blocked)
        };
        let mut actions = vec![connect];
        // Without obexd, greyed out under the page's alert (D-84, R5-3).
        if device.uuids.iter().any(|u| u == lituus_bt::uuid::OBEX_PUSH) && !device.blocked {
            actions.push(action("send-files", "Send files…", "secondary", !state.obexd_missing));
        }
        actions.push(action("forget", "Forget", "danger", true));
        d.actions = model(actions);
        let mut toggles = Vec::new();
        if device.uuids.iter().any(|u| u == lituus_bt::uuid::NAP) {
            let tether = state.tether.get(&device.address.to_ascii_uppercase());
            toggles.push(Toggle {
                id: s("tether"),
                label: s("Use the phone's internet"),
                sub: s(match tether {
                    Some(t) if t.active.is_some() => t.status.clone(),
                    Some(_) => "Bluetooth network (PAN), through NetworkManager".to_owned(),
                    None => "Turn on Bluetooth tethering on the phone and connect it first".to_owned(),
                }),
                on: tether.is_some_and(|t| t.active.is_some()),
                enabled: true,
            });
        }
        toggles.push(Toggle {
            id: s("trusted"),
            label: s("Trusted"),
            sub: s("Connects and uses its services without asking you first"),
            on: device.trusted,
            enabled: true,
        });
        // Ticked in the dialog for a file it sends, and turned off again here (T-188, S1-1). Only
        // for a device that can send files; a blocked one sends nothing.
        if device.uuids.iter().any(|u| u == lituus_bt::uuid::OBEX_PUSH) {
            let on = state.accept_from.has(&device.address);
            toggles.push(Toggle {
                id: s("accept-files"),
                label: s("Always accept files"),
                sub: s(if on {
                    "Files it sends go to Downloads without asking, up to 1 GB each"
                } else {
                    "Each file it sends is asked about"
                }),
                on,
                enabled: !device.blocked && !state.obexd_missing,
            });
        }
        toggles.push(Toggle {
            id: s("blocked"),
            label: s("Blocked"),
            sub: s("Refuse every connection from this device"),
            on: device.blocked,
            enabled: true,
        });
        d.toggles = model(toggles);
        items.push(item("Address", &device.address, true));
        items.push(item("Type", kind, false));
        items.push(item("Adapter", &adapter.name, false));
    } else {
        let failed = state.failed.as_ref().filter(|(d, _)| d == &device.path);
        d.status = s("Not paired");
        d.status_tone = s(if failed.is_some() { "danger" } else { "faint" });
        d.status_extra = s(if failed.is_some() {
            "· last attempt failed"
        } else if device.rssi.is_some() {
            "· in range"
        } else {
            ""
        });
        let label = if busy {
            "Pairing…"
        } else if failed.is_some() {
            "Try again"
        } else {
            "Pair"
        };
        d.actions = model(vec![action("pair", label, "primary", !busy)]);
        let (how, method) = pairing_method(device);
        d.intro = s(format!("Pairing lets {} and this computer remember each other. {how}", device.alias).trim_end());
        if let Some(rssi) = device.rssi {
            // -100 dBm and below is 0 %, -40 dBm and above 100 %.
            let percent = ((i32::from(rssi) + 100) * 100 / 60).clamp(0, 100);
            items.push(item("Signal", format!("{percent} % ({rssi} dBm)"), false));
        }
        items.push(item("Address", &device.address, true));
        items.push(item("Type", kind, false));
        items.push(item("Pairing", method, false));
    }
    d.items = model(items);
    d
}

/// The page, worked out from the state and the sound cards (the Sound thread's); also the rows'
/// ids in order, and the selection.
pub fn page(state: &State, cards: &[lituus_sound::Card], now: Instant) -> (BtPage, Vec<String>, Option<String>) {
    let mut page = BtPage { message_tone: s("info"), ..BtPage::default() };
    if let Some((kind, icon, title, text, command, action)) = empty(state) {
        page.state = s(kind);
        page.empty_icon = s(icon);
        page.empty_title = s(title);
        page.empty_text = s(text);
        page.empty_command = s(command);
        page.empty_action = s(action);
        page.powered = false;
        return (page, Vec::new(), None);
    }
    let (Some(snap), Some(adapter)) = (state.snapshot.as_ref(), state.adapter()) else {
        return (page, Vec::new(), None);
    };
    page.state = s("list");
    page.powered = true;
    page.visible = adapter.discoverable;
    let left = visible_left(adapter, state.visible_until, now);
    page.visible_left = s(left.clone().unwrap_or_default());
    let connected: Vec<&Device> = snap.devices_of(&adapter.path).filter(|d| d.connected).collect();
    let visibility = match (adapter.discoverable, left) {
        (true, Some(left)) => format!("visible as {} for {left}", adapter.alias),
        (true, None) => format!("visible as {}", adapter.alias),
        (false, _) => "hidden from other devices".to_owned(),
    };
    page.hero_sub = s(match connected.len() {
        0 => format!("On · {visibility}"),
        n => format!("On · {n} connected · {visibility}"),
    });
    // The hero: the connected device, or how many are connected and which (the list and the pane
    // are for the one selected). It's the page's state, as the Wi-Fi hero is the network in use.
    page.hero = match connected.as_slice() {
        [d] => HeroInfo {
            icon: s(icon(d.kind())),
            name: s(&d.alias),
            meta: s(match d.battery {
                Some(b) => format!("Connected · {} · battery {b} %", kind_label(d.kind())),
                None => format!("Connected · {}", kind_label(d.kind())),
            }),
            tone: s("accent"),
            detail: s(&d.address),
        },
        [] => HeroInfo {
            icon: s("bluetooth"),
            name: s(&adapter.alias),
            meta: s("No device connected"),
            tone: s("muted"),
            detail: s(&adapter.address),
        },
        several => {
            let mut names: Vec<&str> = several.iter().map(|d| d.alias.as_str()).collect();
            names.sort_by_key(|n| n.to_lowercase());
            HeroInfo {
                icon: s("bluetooth"),
                name: s(format!("{} devices connected", several.len())),
                meta: s(names.join(" · ")),
                tone: s("accent"),
                detail: s(&adapter.alias),
            }
        }
    };

    let mut mine: Vec<&Device> = snap.devices_of(&adapter.path).filter(|d| d.paired).collect();
    mine.sort_by_key(|d| (!d.connected, d.alias.to_lowercase()));
    // Nameless devices nearby are mostly beacons and the like, nothing to pair with.
    let mut nearby: Vec<&Device> = snap.devices_of(&adapter.path).filter(|d| !d.paired && d.name.is_some()).collect();
    nearby.sort_by_key(|d| (std::cmp::Reverse(d.rssi.unwrap_or(i16::MIN)), d.alias.to_lowercase()));

    let mine: Vec<RowData> = mine.iter().map(|d| paired_row(d, state)).collect();
    let nearby: Vec<RowData> = nearby.iter().map(|d| nearby_row(d, state)).collect();
    let ids: Vec<String> = mine.iter().chain(&nearby).map(|r| r.id.clone()).collect();
    let selected = state.selected.clone().filter(|id| ids.contains(id)).or_else(|| ids.first().cloned());
    let rows = |rows: Vec<RowData>| {
        model(
            rows.into_iter()
                .map(|r| BtRow {
                    selected: selected.as_deref() == Some(r.id.as_str()),
                    id: s(r.id),
                    name: s(r.name),
                    meta: s(r.meta),
                    tone: s(r.tone),
                    icon: s(r.icon),
                    battery: r.battery,
                    bars: r.bars,
                    button: s(r.button),
                })
                .collect(),
        )
    };
    let mut sections = Vec::new();
    if !mine.is_empty() {
        sections.push(BtSection { title: s("MY DEVICES"), rows: rows(mine), ..BtSection::default() });
    }
    sections.push(BtSection {
        title: s("NEARBY"),
        rows: rows(nearby),
        busy: s(if adapter.discovering { "Looking for devices" } else { "" }),
        // It looks while the page is open (D-85): nothing to press.
        empty: s("Nothing yet. Put the device in pairing mode, close to this computer."),
    });
    page.sections = model(sections);
    if let Some(device) = selected.as_deref().and_then(|id| snap.device(id)) {
        page.has_details = true;
        page.details = details(device, adapter, state);
        page.files_missing =
            state.obexd_missing && device.paired && device.uuids.iter().any(|u| u == lituus_bt::uuid::OBEX_PUSH);
        if let Some((choices, chosen)) = audio_choice(device, cards) {
            page.audio_labels = model(choices.iter().map(|c| s(c.label)).collect());
            page.audio_details = model(choices.iter().map(|c| s(c.sub.as_str())).collect());
            page.audio_selected = chosen.map_or(-1, |i| i as i32);
        }
    }
    if let Some(m) = &state.message {
        page.message = s(&m.text);
        page.message_title = s(&m.title);
        page.message_tone = s(m.tone);
        page.message_action = s(if m.retry.is_some() { "Try again" } else { "" });
    }
    (page, ids, selected)
}

/// The pairing dialog for a prompt.
pub fn pair_dialog(prompt: &Prompt, device: Option<&Device>) -> BtPair {
    let name = device.map(|d| d.alias.clone()).unwrap_or_else(|| "the device".into());
    let mut dialog = BtPair {
        name: s(&name),
        address: s(device.map(|d| d.address.as_str()).unwrap_or_default()),
        icon: s(device.map(|d| icon(d.kind())).unwrap_or("bluetooth")),
        typed: -1,
        ..BtPair::default()
    };
    let digits = |code: &str| model(code.chars().map(|c| s(c.to_string())).collect());
    match prompt {
        Prompt::Ask(request) => match &request.ask {
            Ask::Confirm(passkey) => {
                dialog.mode = s("confirm");
                dialog.title = s(format!("Pair with {name}?"));
                dialog.text = s(format!("Check that {name} shows the same code, then confirm on both devices."));
                dialog.digits = digits(&format!("{passkey:06}"));
                dialog.accept = s("Codes match");
            }
            Ask::PinCode => {
                dialog.mode = s("pin");
                dialog.title = s(format!("Enter the PIN for {name}"));
                dialog.text = s("This device uses an older pairing method that needs a fixed PIN.");
                dialog.hint = s("Older car kits and headsets often use 0000 or 1234; check the manual if it fails.");
                dialog.accept = s("Pair");
            }
            Ask::Passkey => {
                dialog.mode = s("passkey");
                dialog.title = s(format!("Enter the code for {name}"));
                dialog.text = s(format!("Type the six-digit code {name} shows."));
                dialog.accept = s("Pair");
            }
            Ask::Authorize => {
                dialog.mode = s("authorize");
                dialog.title = s(format!("Pair with {name}?"));
                dialog.text = s(format!("{name} doesn't show a code. Pair only if you just put it in pairing mode."));
                dialog.accept = s("Pair");
            }
            Ask::Service(uuid) => {
                let (label, verb) = service(uuid).unwrap_or(("a service", "connect"));
                dialog.mode = s("service");
                dialog.title = s(format!("Allow {name} to {verb}?"));
                dialog.text =
                    s(format!("{name} is paired but not trusted, so Lituus asks before it connects to a service."));
                // "audio source (A2DP)": only the first letter goes small.
                let mut chars = label.chars();
                let label: String = chars.next().into_iter().flat_map(char::to_lowercase).chain(chars).collect();
                dialog.wants = s(format!("Wants: {label}"));
                dialog.always = s(format!("Always allow {name}"));
                dialog.accept = s("Allow");
            }
        },
        Prompt::Display { code, entered, .. } => {
            dialog.mode = s("display");
            match entered {
                Some(n) => {
                    dialog.title = s(format!("Type this code on {name}"));
                    dialog.text = s("Then press Enter on the keyboard. The boxes fill in as you type.");
                    dialog.typed = i32::from(*n);
                }
                None => {
                    dialog.title = s(format!("Type this PIN on {name}"));
                    dialog.text = s("Then press Enter on it.");
                }
            }
            dialog.digits = digits(code);
        }
    }
    dialog
}

/// The page, while it's open.
pub fn render(window: &MainWindow, app: &mut App) {
    let cards = app.sound.snapshot.as_ref().map(|s| s.cards.as_slice()).unwrap_or_default();
    let state = &mut app.bt;
    let (page, ids, selected) = page(state, cards, Instant::now());
    window.set_bt(page);
    state.row_ids = ids;
    state.selected = selected;
}

/// Pairing (asked about over whichever page is open) and the page's own dialogs.
pub fn render_dialogs(window: &MainWindow, state: &mut State) {
    window.set_bt_pair_open(state.prompt.is_some());
    if let Some(prompt) = &state.prompt {
        window.set_bt_pair(pair_dialog(prompt, state.device(prompt.device())));
        if std::mem::take(&mut state.reset_prompt) {
            window.set_bt_pair_code("".into());
            window.set_bt_pair_always(false);
        }
    }
    window.set_bt_adapter_open(state.adapter_open);
    // The dialog's choices are set when it opens (see `act`), and are its own until Save.
    if let Some(a) = state.adapter() {
        window.set_bt_adapter_label(format!("{} · {}", a.name, a.address).into());
    }
    window.set_bt_rename_open(state.rename.is_some());
    if let Some(device) = state.rename.as_deref().and_then(|d| state.device(d)) {
        window.set_bt_rename_title(format!("Rename {}", device.alias).into());
        let own = device.name.clone().unwrap_or_else(|| device.address.clone());
        window.set_bt_rename_hint(
            format!("Only this computer uses the name. Leave it empty for the device's own, {own}.").into(),
        );
    }
}

/// The keys that work on the page now, for the bar at the bottom: the list's, what Enter does to
/// the selected device, and s. (p pairs too, but only where Enter says Pair already.)
pub fn keys(state: &State) -> Vec<Hint> {
    if empty(state).is_some() {
        return Vec::new();
    }
    let mut keys = Vec::new();
    if !state.row_ids.is_empty() {
        keys.push(Hint::new("↑↓", "Select"));
    }
    let selected = state.selected.as_deref().and_then(|id| state.device(id)).filter(|d| !state.busy.contains(&d.path));
    // As `activate`.
    let enter = selected.and_then(|d| match (d.paired, d.connected) {
        (true, true) => Some("Disconnect"),
        (true, false) if !d.blocked => Some("Connect"),
        (false, _) => Some("Pair"),
        _ => None,
    });
    if let Some(enter) = enter {
        keys.push(Hint::new("↵", enter));
    }
    keys
}

/// The selection moved with the arrow keys.
pub fn move_selection(state: &mut State, delta: i32) {
    let ids = &state.row_ids;
    if ids.is_empty() {
        return;
    }
    let current = state.selected.as_ref().and_then(|s| ids.iter().position(|id| id == s)).unwrap_or(0);
    let next = (current as i64 + i64::from(delta)).clamp(0, ids.len() as i64 - 1) as usize;
    state.selected = Some(ids[next].clone());
}

/// Enter on the selected row: connect or disconnect a paired device, pair a nearby one.
pub fn activate(state: &mut State) {
    let Some(device) = state.selected.as_deref().and_then(|id| state.device(id)).cloned() else { return };
    if state.busy.contains(&device.path) {
        return;
    }
    let command = match (device.paired, device.connected) {
        (true, true) => Command::Disconnect { device: device.path },
        (true, false) if !device.blocked => Command::Connect { device: device.path },
        (false, _) => Command::Pair { device: device.path },
        _ => return,
    };
    state.send(command);
}

/// Opening or leaving the page starts or stops looking for devices.
pub fn set_open(state: &mut State, open: bool) {
    if state.open == open {
        return;
    }
    state.open = open;
    let adapter = state.adapter().filter(|a| a.powered).map(|a| a.path.clone());
    if let Some(adapter) = adapter {
        state.send(Command::Discover { adapter, on: open });
    }
}

/// Shows the next prompt, if none is open.
fn next_prompt(state: &mut State) {
    if state.prompt.is_none() {
        state.prompt = state.prompts.pop_front();
        state.reset_prompt = state.prompt.is_some();
    }
}

/// The open dialog's answer, or its cancellation.
fn answer_prompt(state: &mut State, accept: bool, code: &str, always: bool) {
    let Some(prompt) = state.prompt.take() else { return };
    match prompt {
        Prompt::Ask(request) => {
            let device = request.device.clone();
            let answer = match (&request.ask, accept) {
                (_, false) => {
                    if matches!(request.ask, Ask::Service(_)) {
                        Answer::Reject
                    } else {
                        Answer::Cancel
                    }
                }
                (Ask::PinCode, true) => Answer::Pin(code.trim().to_owned()),
                (Ask::Passkey, true) => match code.trim().parse::<u32>() {
                    Ok(passkey) if passkey <= 999_999 => Answer::Passkey(passkey),
                    // Not a code: the dialog stays.
                    _ => {
                        state.prompt = Some(Prompt::Ask(request));
                        return;
                    }
                },
                (Ask::Service(_), true) => {
                    if always {
                        state.send(Command::Trust { device: device.clone(), on: true });
                    }
                    Answer::Accept
                }
                (_, true) => Answer::Accept,
            };
            request.reply(answer);
        }
        Prompt::Display { device, .. } => {
            if !accept {
                state.send(Command::CancelPairing { device });
            }
        }
    }
    next_prompt(state);
}

/// What the Bluetooth thread reported.
pub fn handle(app: &mut App, event: Event) {
    let state = &mut app.bt;
    match event {
        Event::Snapshot(Ok(snapshot)) => {
            // Opened before BlueZ was read: look for devices now.
            let start = state.open && state.adapter().is_none_or(|a| !a.powered);
            let was_visible = state.adapter().is_some_and(|a| a.discoverable);
            state.snapshot = Some(snapshot);
            state.error = None;
            state.not_running = false;
            if start && let Some(adapter) = state.adapter().filter(|a| a.powered).map(|a| a.path.clone()) {
                state.send(Command::Discover { adapter, on: true });
            }
            // Hidden again (the time ran out, or it was switched off elsewhere). Not a snapshot
            // from just before the switch took effect, though.
            if was_visible && state.adapter().is_none_or(|a| !a.discoverable) {
                state.visible_until = None;
            }
        }
        Event::Snapshot(Err(error)) => {
            state.not_running = matches!(error, lituus_bt::Error::NotRunning);
            state.error = Some(error.to_string());
            state.snapshot = None;
            state.busy.clear();
        }
        Event::Done(command) => {
            if let Some(device) = command.device() {
                state.busy.remove(device);
            }
            if let Command::Pair { device } = &command {
                // The keyboard's code is no longer needed.
                if state.prompt.as_ref().is_some_and(|p| matches!(p, Prompt::Display { device: d, .. } if d == device))
                {
                    state.prompt = None;
                    next_prompt(state);
                }
                state.prompts.retain(|p| !matches!(p, Prompt::Display { device: d, .. } if d == device));
            }
        }
        Event::Failed(command, error) => {
            if let Some(device) = command.device() {
                state.busy.remove(device);
            }
            let name = command.device().and_then(|d| state.device(d)).map(|d| d.alias.clone());
            let name = name.unwrap_or_else(|| "the device".into());
            let reason = error.describe();
            if matches!(command, Command::Discoverable { on: true, .. } | Command::DiscoverableTimeout { .. }) {
                state.visible_until = None;
            }
            match &command {
                Command::Pair { device } => {
                    if state.prompt.as_ref().is_some_and(|p| p.device() == device) {
                        state.prompt = None;
                        next_prompt(state);
                    }
                    state.prompts.retain(|p| p.device() != device);
                    let cancelled =
                        matches!(&error, lituus_bt::Error::Refused { kind, .. } if kind == "AuthenticationCanceled");
                    if !cancelled {
                        state.failed = Some((device.clone(), reason.clone()));
                        state.message = Some(Message {
                            title: format!("Couldn't pair with {name}"),
                            text: reason,
                            tone: "danger",
                            retry: Some(command.clone()),
                        });
                    }
                }
                Command::Connect { .. } => {
                    state.message = Some(Message {
                        title: format!("Couldn't connect to {name}"),
                        text: reason,
                        tone: "danger",
                        retry: Some(command.clone()),
                    })
                }
                // Stopping a search that had stopped, say: nothing the user did.
                Command::Discover { on: false, .. } => {}
                _ => state.message = Some(Message { title: String::new(), text: reason, tone: "danger", retry: None }),
            }
        }
        Event::Agent(AgentEvent::Ask(request)) => {
            state.prompts.push_back(Prompt::Ask(request));
            next_prompt(state);
        }
        Event::Agent(AgentEvent::Display { device, code, entered }) => {
            // A new count for the open dialog, or a new code.
            match &mut state.prompt {
                Some(Prompt::Display { device: d, code: c, entered: e }) if *d == device => {
                    *c = code;
                    *e = entered;
                }
                _ => {
                    state.prompts.push_back(Prompt::Display { device, code, entered });
                    next_prompt(state);
                }
            }
        }
        Event::Agent(AgentEvent::Cancel) => {
            // BlueZ gave up on the request waiting for the user: dropping it answers "rejected".
            if matches!(state.prompt, Some(Prompt::Ask(_))) {
                state.prompt = None;
                next_prompt(state);
            }
        }
        Event::UnblockFailed(error) => {
            state.message = None;
            // Shown on the empty state, which has no message: put it in the error line instead.
            state.error = None;
            state.message = Some(Message {
                title: "Couldn't unblock Bluetooth".into(),
                text: format!("{error}. Run: rfkill unblock bluetooth"),
                tone: "danger",
                retry: None,
            });
        }
    }
}

/// A click or key on the page, or in one of its dialogs.
pub fn act(window: &MainWindow, verb: &str, argument: &str) {
    let weak = window.as_weak();
    let (code, always, adapter_name, rename) = (
        window.get_bt_pair_code().to_string(),
        window.get_bt_pair_always(),
        window.get_bt_adapter_name().trim().to_owned(),
        window.get_bt_rename_name().trim().to_owned(),
    );
    let (visible_for, pairable, visible) =
        (window.get_bt_visible_choice(), window.get_bt_pairable(), window.get_bt_visible());
    if verb == "adapter" {
        let adapter = APP.with(|app| {
            app.borrow()
                .bt
                .adapter()
                .map(|a| (a.alias.clone(), visible_choice(a), a.pairable, a.discoverable))
                .unwrap_or_default()
        });
        window.set_bt_adapter_name(adapter.0.into());
        window.set_bt_visible_choice(adapter.1);
        window.set_bt_pairable(adapter.2);
        window.set_bt_visible(adapter.3);
    }
    if verb == "rename" {
        let alias = APP.with(|app| {
            let app = app.borrow();
            app.bt.selected.as_deref().and_then(|d| app.bt.device(d)).map(|d| d.alias.clone()).unwrap_or_default()
        });
        window.set_bt_rename_name(alias.into());
    }
    update(&weak, |app| {
        // A NetworkManager command (a phone's internet), sent once the Bluetooth state is done with.
        let mut pending_nm: Option<crate::view::Command> = None;
        // A question for the confirmation dialog, asked the same way.
        let mut confirm: Option<Confirm> = None;
        let state = &mut app.bt;
        let adapter = state.adapter().map(|a| (a.path.clone(), a.powered, a.pairable, a.alias.clone()));
        let selected = state.selected.as_deref().and_then(|id| state.device(id)).cloned();
        match verb {
            "select" => state.selected = Some(argument.to_owned()),
            "row-button" => {
                state.selected = Some(argument.to_owned());
                activate(state);
            }
            "power" => {
                if let Some((adapter, powered, ..)) = adapter {
                    state.send(Command::Power { adapter, on: !powered });
                }
            }
            "key" => {
                // p: pair the selected device.
                if let Some(device) = selected.filter(|d| !d.paired && !state.busy.contains(&d.path)) {
                    state.send(Command::Pair { device: device.path });
                }
            }
            "visible" => switch_visible(state, Instant::now()),
            "adapter" => state.adapter_open = true,
            "adapter-close" => state.adapter_open = false,
            // Save: what differs from the adapter now.
            "adapter-save" => {
                state.adapter_open = false;
                if let Some((adapter, _, was_pairable, alias)) = adapter {
                    if !adapter_name.is_empty() && adapter_name != alias {
                        state.send(Command::AdapterAlias { adapter: adapter.clone(), alias: adapter_name });
                    }
                    if pairable != was_pairable {
                        state.send(Command::Pairable { adapter, on: pairable });
                    }
                }
                // Visible, for the time chosen beside it; or only the time, when Visible stays.
                if state.adapter().is_some_and(|a| a.powered && a.discoverable != visible) {
                    set_visible(state, visible, visible_for, Instant::now());
                } else if state.adapter().is_some_and(|a| visible_choice(a) != visible_for) {
                    choose_visible_time(state, visible_for, Instant::now());
                }
            }
            "detail" => {
                let Some(device) = selected else { return };
                match argument {
                    "connect" | "disconnect" | "pair" => activate(state),
                    // One send at a time: while one runs, its dialog comes back instead.
                    "send-files" if app.files.sending.as_ref().is_some_and(crate::files::Sending::running) => {
                        app.files.hidden = false;
                    }
                    "send-files" => {
                        let (address, name) = (device.address.clone(), device.alias.clone());
                        crate::files::choose_and_send(window.as_weak(), address, name);
                    }
                    "forget" => confirm = adapter.map(|(adapter, ..)| forget(adapter, &device)),
                    _ => {}
                }
            }
            "toggle" => {
                let Some(device) = selected else { return };
                match argument {
                    "trusted" => state.send(Command::Trust { device: device.path, on: !device.trusted }),
                    "tether" => {
                        let tether = state.tether.get(&device.address.to_ascii_uppercase()).cloned();
                        let command = match tether {
                            Some(Tether { active: Some(active), .. }) => {
                                Some(crate::view::Command::Deactivate { active })
                            }
                            Some(Tether { connection: Some(connection), device: nm_device, .. }) => {
                                Some(crate::view::Command::Activate {
                                    connection,
                                    device: Some(nm_device),
                                    access_point: None,
                                })
                            }
                            Some(t) => Some(crate::view::Command::Tether {
                                device: t.device,
                                address: device.address.clone(),
                                name: device.alias.clone(),
                            }),
                            None => None,
                        };
                        if let Some(command) = command {
                            pending_nm = Some(command);
                        }
                    }
                    "blocked" => state.send(Command::Block { device: device.path, on: !device.blocked }),
                    "accept-files" if !device.blocked => {
                        let on = !state.accept_from.has(&device.address);
                        if let Err(e) = state.accept_from.set(&device.address, on) {
                            let text = format!("Changed until Lituus quits: config.toml couldn't be saved ({e}).");
                            state.message = Some(Message { title: String::new(), text, tone: "danger", retry: None });
                        }
                    }
                    _ => {}
                }
            }
            "rename" => state.rename = selected.map(|d| d.path),
            "rename-cancel" => state.rename = None,
            "rename-save" => {
                if let Some(device) = state.rename.take() {
                    state.send(Command::Rename { device, alias: rename });
                }
            }
            "empty-action" => match window_state(state) {
                "off" => {
                    if let Some((adapter, ..)) = adapter {
                        state.send(Command::Power { adapter, on: true });
                    }
                }
                "blocked" => state.send(Command::Unblock),
                _ => state.send(Command::Refresh),
            },
            "message-action" => {
                if let Some(command) = state.message.take().and_then(|m| m.retry) {
                    state.send(command);
                }
            }
            "dismiss" => state.message = None,
            "audio" => {
                let Some(device) = selected else { return };
                let cards = app.sound.snapshot.as_ref().map(|s| s.cards.as_slice()).unwrap_or_default();
                let Some(card) = audio_card(&device, cards) else { return };
                let (choices, _) = audio::choices(card);
                let Some(choice) = argument.parse::<usize>().ok().and_then(|i| choices.get(i)) else { return };
                // Through the Sound thread, which follows PipeWire: the Sound page's Cards and
                // this choice show the same, whoever changed it (R5-7).
                let card = card.name.clone();
                crate::sound::switch_profile(&mut app.sound, &card, &choice.profile);
            }
            "pair-accept" => answer_prompt(state, true, &code, always),
            "pair-cancel" => answer_prompt(state, false, &code, always),
            _ => {}
        }
        if let Some(command) = pending_nm {
            crate::send(app, command);
        }
        if confirm.is_some() {
            app.confirm = confirm;
        }
    });
}

/// Forget asks first: getting the device back means pairing it again.
fn forget(adapter: String, device: &Device) -> Confirm {
    Confirm {
        title: format!("Forget {}?", device.alias),
        text: "You'll need to pair it again to use it with this computer.".into(),
        button: "Forget".into(),
        destructive: true,
        then: Confirmed::Bluetooth(Command::Forget { adapter, device: device.path.clone() }),
    }
}

/// The page's state name ("list", "off", …), for the empty state's button.
fn window_state(state: &State) -> &'static str {
    empty(state).map(|(kind, ..)| kind).unwrap_or("list")
}

/// The adapter dialog's choice for the Visible switch: 0 "3 minutes", 1 "Always". BlueZ keeps
/// the time (DiscoverableTimeout) while hidden too, so it's read from there.
fn visible_choice(adapter: &Adapter) -> i32 {
    i32::from(adapter.discoverable_timeout == 0)
}

/// The Visible switch: hidden, or visible for the time chosen in the adapter dialog.
/// Visible on or off, for the time the adapter dialog has (the command palette's switch).
fn switch_visible(state: &mut State, now: Instant) {
    let Some(a) = state.adapter() else { return };
    let (on, choice) = (!a.discoverable, visible_choice(a));
    set_visible(state, on, choice, now);
}

/// Visible on or off, from the adapter dialog: on for "3 minutes" (0) or "Always" (1).
fn set_visible(state: &mut State, on: bool, choice: i32, now: Instant) {
    let Some(a) = state.adapter() else { return };
    let adapter = a.path.clone();
    let timeout = if choice == 1 { 0 } else { VISIBLE_FOR };
    state.visible_until = (on && timeout > 0).then(|| now + Duration::from_secs(u64::from(timeout)));
    state.send(Command::Discoverable { adapter, on, timeout });
}

/// The adapter dialog's "3 minutes" (0) or "Always" (1). When visible now, the new time starts now.
fn choose_visible_time(state: &mut State, choice: i32, now: Instant) {
    let Some(a) = state.adapter() else { return };
    let (adapter, visible) = (a.path.clone(), a.discoverable);
    let timeout = if choice == 1 { 0 } else { VISIBLE_FOR };
    if visible {
        state.visible_until = (timeout > 0).then(|| now + Duration::from_secs(u64::from(timeout)));
    }
    state.send(Command::DiscoverableTimeout { adapter, timeout });
}

/// Whether the page shows a countdown, so it's drawn again every second.
pub fn counting_down(app: &App) -> bool {
    app.bt.open && app.bt.visible_until.is_some_and(|u| u > Instant::now())
}

fn deliver(weak: &slint::Weak<MainWindow>, event: Event) {
    let _ = weak.upgrade_in_event_loop(move |window| deliver_now(&window, event));
}

fn deliver_now(window: &MainWindow, event: Event) {
    // In the background or the tray the window isn't shown, and BlueZ gives up waiting for an
    // answer nobody sees: the device can't pair or connect. So it's brought up, as for a Wi-Fi
    // password.
    let question = matches!(event, Event::Agent(AgentEvent::Ask(_) | AgentEvent::Display { .. }));
    APP.with(|app| handle(&mut app.borrow_mut(), event));
    if question {
        crate::show_for_question(window);
    }
    crate::render(window);
}

/// Watches BlueZ on a thread of its own, hands every snapshot to the page, runs the page's
/// commands, and passes the pairing agent's requests on.
pub fn spawn(weak: slint::Weak<MainWindow>, mut commands: tokio::sync::mpsc::UnboundedReceiver<Command>) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a tokio runtime");
        runtime.block_on(async move {
            loop {
                let result = async {
                    let client = lituus_bt::Client::system().await?;
                    let mut snapshots = Box::pin(client.watch().await?);
                    // Without the agent (another one is the default, say) pairing devices that
                    // ask for nothing still works.
                    let mut agent = match client.register_agent().await {
                        Ok(agent) => Some(agent),
                        Err(error) => {
                            eprintln!("lituus: couldn't register the Bluetooth agent: {error}");
                            None
                        }
                    };
                    // Each search stops by itself after a while, unless a newer one started.
                    loop {
                        tokio::select! {
                            snapshot = snapshots.next() => match snapshot {
                                Some(snapshot) => deliver(&weak, Event::Snapshot(snapshot)),
                                None => break,
                            },
                            Some(command) = commands.recv() => {
                                if command == Command::Refresh {
                                    deliver(&weak, Event::Snapshot(client.snapshot().await));
                                    continue;
                                }
                                let (client, weak) = (client.clone(), weak.clone());
                                tokio::spawn(async move {
                                    let event = match run(&client, &command).await {
                                        Ok(()) => Event::Done(command),
                                        Err(Failure::Bluez(error)) => Event::Failed(command, error),
                                        Err(Failure::Rfkill(error)) => Event::UnblockFailed(error),
                                    };
                                    deliver(&weak, event);
                                });
                            }
                            Some(event) = async { agent.as_mut()?.recv().await } => deliver(&weak, Event::Agent(event)),
                        }
                    }
                    Ok::<(), lituus_bt::Error>(())
                }
                .await;
                if let Err(error) = result {
                    deliver(&weak, Event::Snapshot(Err(error)));
                }
                // BlueZ's bus connection broke, or there's no system bus: try again shortly. A
                // command sent meanwhile ("Check again") tries at once.
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                    Some(_) = commands.recv() => {}
                }
            }
        });
    });
}

enum Failure {
    Bluez(lituus_bt::Error),
    Rfkill(String),
}

impl From<lituus_bt::Error> for Failure {
    fn from(error: lituus_bt::Error) -> Self {
        Self::Bluez(error)
    }
}

async fn run(client: &lituus_bt::Client, command: &Command) -> Result<(), Failure> {
    match command {
        Command::Power { adapter, on } => client.set_powered(adapter, *on).await?,
        Command::Discoverable { adapter, on, timeout } => client.set_discoverable(adapter, *on, *timeout).await?,
        Command::DiscoverableTimeout { adapter, timeout } => client.set_discoverable_timeout(adapter, *timeout).await?,
        Command::Pairable { adapter, on } => client.set_pairable(adapter, *on).await?,
        Command::AdapterAlias { adapter, alias } => client.set_adapter_alias(adapter, alias).await?,
        Command::Discover { adapter, on: true } => client.start_discovery(adapter).await?,
        Command::Discover { adapter, on: false } => client.stop_discovery(adapter).await?,
        Command::Pair { device } => {
            client.pair(device).await?;
            // Trusted, so it reconnects by itself, as other Bluetooth managers do.
            client.set_trusted(device, true).await?;
            // A device with nothing this computer can use (a phone without audio, say) refuses;
            // it's still paired.
            let _ = client.connect(device).await;
        }
        Command::CancelPairing { device } => client.cancel_pairing(device).await?,
        Command::Connect { device } => client.connect(device).await?,
        Command::Disconnect { device } => client.disconnect(device).await?,
        Command::Trust { device, on } => client.set_trusted(device, *on).await?,
        Command::Block { device, on } => client.set_blocked(device, *on).await?,
        Command::Rename { device, alias } => client.set_alias(device, alias).await?,
        Command::Forget { adapter, device } => client.remove(adapter, device).await?,
        Command::Unblock => unblock().map_err(|e| Failure::Rfkill(e.to_string()))?,
        // Handled before it gets here.
        Command::Refresh => {}
    }
    Ok(())
}

/// Lifts rfkill's soft block on every Bluetooth radio, as `rfkill unblock bluetooth` does: one
/// `struct rfkill_event` (idx, type, op, soft, hard) written to /dev/rfkill. Desktop sessions
/// may write it (systemd gives the logged-in user access).
fn unblock() -> std::io::Result<()> {
    const TYPE_BLUETOOTH: u8 = 2;
    const OP_CHANGE_ALL: u8 = 3;
    use std::io::Write;
    let event = [0, 0, 0, 0, TYPE_BLUETOOTH, OP_CHANGE_ALL, 0, 0];
    std::fs::OpenOptions::new().write(true).open("/dev/rfkill")?.write_all(&event)
}

#[cfg(test)]
mod tests {
    use lituus_bt::{PowerState, uuid};
    use slint::Model;

    use super::*;

    fn adapter() -> Adapter {
        Adapter {
            path: "/org/bluez/hci0".into(),
            name: "hci0".into(),
            address: "00:1A:7D:DA:71:13".into(),
            alias: "thinkpad-x1".into(),
            powered: true,
            power_state: PowerState::On,
            discoverable: false,
            discoverable_timeout: 180,
            pairable: true,
            discovering: true,
        }
    }

    fn device(n: u8, alias: &str, icon: &str) -> Device {
        Device {
            path: format!("/org/bluez/hci0/dev_{n}"),
            adapter: "/org/bluez/hci0".into(),
            address: format!("AA:BB:CC:00:00:{n:02X}"),
            name: Some(alias.into()),
            alias: alias.into(),
            icon: icon.into(),
            class: 0,
            paired: false,
            bonded: false,
            trusted: false,
            blocked: false,
            connected: false,
            uuids: Vec::new(),
            rssi: None,
            battery: None,
            legacy_pairing: false,
        }
    }

    /// The mockup's: headphones connected, a phone paired, a keyboard and a beacon nearby.
    fn state() -> State {
        let mut headphones = device(1, "Sony WH-1000XM5", "audio-headphones");
        headphones.paired = true;
        headphones.connected = true;
        headphones.battery = Some(82);
        headphones.uuids = vec![uuid::A2DP_SINK.into(), uuid::HFP_HANDS_FREE.into()];
        let mut phone = device(2, "Pixel 8", "phone");
        phone.paired = true;
        phone.battery = Some(54);
        let mut keyboard = device(3, "MX Keys S", "input-keyboard");
        keyboard.rssi = Some(-58);
        let mut beacon = device(4, "", "");
        beacon.name = None;
        beacon.alias = "AA-BB-CC-00-00-04".into();
        beacon.rssi = Some(-40);
        let mut far = device(5, "Pixel 7a", "phone");
        far.rssi = Some(-75);
        State {
            snapshot: Some(Snapshot {
                adapters: vec![adapter()],
                devices: vec![phone, keyboard, beacon, headphones, far],
            }),
            ..State::default()
        }
    }

    /// The hero is the page's state, whatever is selected: the one device connected, how many
    /// and which, or the adapter.
    #[test]
    fn the_hero_shows_what_is_connected() {
        let mut state = state();
        let hero = |state: &State| {
            let h = page(state, &[], Instant::now()).0.hero;
            (h.icon.to_string(), h.name.to_string(), h.meta.to_string())
        };
        let pixel =
            state.snapshot.as_ref().unwrap().devices.iter().find(|d| d.alias == "Pixel 8").unwrap().path.clone();
        state.selected = Some(pixel.clone());
        assert_eq!(
            hero(&state),
            ("headphones".into(), "Sony WH-1000XM5".into(), "Connected · headphones · battery 82 %".into())
        );
        let devices = &mut state.snapshot.as_mut().unwrap().devices;
        devices.iter_mut().find(|d| d.path == pixel).unwrap().connected = true;
        assert_eq!(
            hero(&state),
            ("bluetooth".into(), "2 devices connected".into(), "Pixel 8 · Sony WH-1000XM5".into())
        );
        for d in &mut state.snapshot.as_mut().unwrap().devices {
            d.connected = false;
        }
        assert_eq!(hero(&state), ("bluetooth".into(), "thinkpad-x1".into(), "No device connected".into()));
    }

    #[test]
    fn the_tray_lists_paired_devices_connected_first() {
        let (on, q) = quick(&state());
        assert_eq!(on, Some(true));
        let names: Vec<(&str, bool)> = q.iter().map(|d| (d.name.as_str(), d.connected)).collect();
        assert_eq!(names, [("Sony WH-1000XM5", true), ("Pixel 8", false)]);
        assert_eq!(q[0].meta, "Connected · 82 %");
        assert_eq!((q[1].meta.as_str(), q[1].icon), ("Phone", "phone"));
        assert!(q[0].id.starts_with("bt:") && !q[0].busy);
        // Connecting: the row says so (and shows a spinner).
        let mut connecting = state();
        connecting.busy.insert(q[1].id.trim_start_matches("bt:").to_owned());
        let (_, q2) = quick(&connecting);
        assert!(q2[1].busy && q2[1].meta == "Connecting…", "{:?}", q2[1]);
        // Off: the switch, and no devices; no adapter: no Bluetooth at all.
        let mut off = state();
        off.snapshot.as_mut().unwrap().adapters[0].powered = false;
        assert_eq!(quick(&off), (Some(false), Vec::new()));
        off.snapshot.as_mut().unwrap().adapters.clear();
        assert_eq!(quick(&off), (None, Vec::new()));
    }

    #[test]
    fn a_phone_offers_files_and_its_internet() {
        let mut state = state();
        let phone = state.snapshot.as_mut().unwrap().devices.iter_mut().find(|d| d.alias == "Pixel 8").unwrap();
        phone.uuids = vec![uuid::NAP.into(), uuid::OBEX_PUSH.into()];
        let (path, address) = (phone.path.clone(), phone.address.clone());
        state.selected = Some(path);
        let toggles = |state: &State| {
            let (page, ..) = page(state, &[], Instant::now());
            page.details.toggles.iter().map(|t| (t.id.to_string(), t.sub.to_string(), t.on)).collect::<Vec<_>>()
        };
        let (page, ..) = page(&state, &[], Instant::now());
        let actions: Vec<String> = page.details.actions.iter().map(|a| a.label.to_string()).collect();
        assert_eq!(actions, ["Connect", "Send files…", "Forget"]);
        // NetworkManager has no device for it yet: the phone must share and be connected.
        assert_eq!(
            toggles(&state)[0],
            ("tether".into(), "Turn on Bluetooth tethering on the phone and connect it first".into(), false)
        );
        state.tether.insert(
            address,
            Tether {
                device: "/nm/Devices/7".into(),
                connection: None,
                active: Some("/nm/Active/3".into()),
                status: "Connected · 192.168.44.12 · metered".into(),
            },
        );
        assert_eq!(toggles(&state)[0], ("tether".into(), "Connected · 192.168.44.12 · metered".into(), true));
        assert_eq!(toggles(&state)[1].0, "trusted");
    }

    /// "Always accept files" is in the details of a paired device that sends files, between
    /// Trusted and Blocked, says whether its files are asked about, and is greyed out while the
    /// device is blocked (T-188, the Fable review's S1-1).
    #[test]
    fn always_accept_files_is_a_switch_in_a_phones_details() {
        let mut state = state();
        let phone = state.snapshot.as_mut().unwrap().devices.iter_mut().find(|d| d.alias == "Pixel 8").unwrap();
        phone.uuids = vec![uuid::OBEX_PUSH.into()];
        let (path, address) = (phone.path.clone(), phone.address.clone());
        let toggles = |state: &State| {
            let (page, ..) = page(state, &[], Instant::now());
            page.details
                .toggles
                .iter()
                .map(|t| (t.id.to_string(), t.sub.to_string(), t.on, t.enabled))
                .collect::<Vec<_>>()
        };
        let ids = |state: &State| toggles(state).into_iter().map(|t| t.0).collect::<Vec<_>>();
        // Headphones send no files.
        assert_eq!(ids(&state), ["trusted", "blocked"]);
        state.selected = Some(path);
        assert_eq!(ids(&state), ["trusted", "accept-files", "blocked"]);
        assert_eq!(
            toggles(&state)[1],
            ("accept-files".into(), "Each file it sends is asked about".into(), false, true)
        );
        state.accept_from = crate::files::AcceptFrom::new(vec![address.to_lowercase()], None);
        let on = "Files it sends go to Downloads without asking, up to 1 GB each";
        assert_eq!(toggles(&state)[1], ("accept-files".into(), on.into(), true, true));
        state.snapshot.as_mut().unwrap().devices.iter_mut().find(|d| d.alias == "Pixel 8").unwrap().blocked = true;
        assert_eq!(toggles(&state)[1], ("accept-files".into(), on.into(), true, false));
        assert!(toggles(&state).iter().filter(|t| t.0 != "accept-files").all(|t| t.3));
    }

    /// Without obexd, a phone's Send files and Always accept files are greyed out (with their
    /// values) under an alert, and no install command (D-84, R5-3).
    #[test]
    fn without_obexd_files_are_greyed_out() {
        let mut state = state();
        let phone = state.snapshot.as_mut().unwrap().devices.iter_mut().find(|d| d.alias == "Pixel 8").unwrap();
        phone.uuids = vec![uuid::OBEX_PUSH.into()];
        state.accept_from = crate::files::AcceptFrom::new(vec![phone.address.clone()], None);
        state.selected = Some(phone.path.clone());
        let files = |state: &State| {
            let (page, ..) = page(state, &[], Instant::now());
            let send = page.details.actions.iter().find(|a| a.id == "send-files").map(|a| a.enabled);
            let accept = page.details.toggles.iter().find(|t| t.id == "accept-files").map(|t| (t.on, t.enabled));
            (send, accept, page.files_missing)
        };
        assert_eq!(files(&state), (Some(true), Some((true, true)), false));
        state.obexd_missing = true;
        assert_eq!(files(&state), (Some(false), Some((true, false)), true));
        // Headphones send no files: no alert for them.
        state.selected = Some("/org/bluez/hci0/dev_1".into());
        assert!(!files(&state).2);
    }

    fn rows(page: &BtPage) -> Vec<(String, Vec<String>)> {
        page.sections
            .iter()
            .map(|s| (s.title.to_string(), s.rows.iter().map(|r| format!("{} · {}", r.name, r.meta)).collect()))
            .collect()
    }

    #[test]
    fn paired_devices_come_first_then_named_ones_nearby_by_signal() {
        let (page, ids, selected) = page(&state(), &[], Instant::now());
        assert_eq!(page.state, "list");
        assert_eq!(
            rows(&page),
            [
                (
                    "MY DEVICES".into(),
                    vec!["Sony WH-1000XM5 · Connected · headphones".into(), "Pixel 8 · Paired · phone".into()]
                ),
                ("NEARBY".into(), vec!["MX Keys S · Keyboard".into(), "Pixel 7a · Phone".into()]),
            ]
        );
        assert_eq!(ids.len(), 4);
        assert_eq!(selected.as_deref(), Some("/org/bluez/hci0/dev_1"));
        let headphones = page.sections.row_data(0).unwrap().rows.row_data(0).unwrap();
        // A connected device shows its battery; a paired one that isn't, a Connect button.
        assert_eq!((headphones.battery, headphones.button.as_str()), (82, ""));
        let phone = page.sections.row_data(0).unwrap().rows.row_data(1).unwrap();
        assert_eq!((phone.battery, phone.button.as_str()), (-1, "Connect"));
        let keyboard = page.sections.row_data(1).unwrap().rows.row_data(0).unwrap();
        assert_eq!((keyboard.bars, keyboard.button.as_str()), (4, "Pair"));
        assert_eq!(page.sections.row_data(1).unwrap().busy, "Looking for devices");
    }

    #[test]
    fn details_of_a_connected_and_a_nearby_device() {
        let (page, ..) = page(&state(), &[], Instant::now());
        let d = page.details;
        assert_eq!(
            (d.title.as_str(), d.status.as_str(), d.status_extra.as_str()),
            ("Sony WH-1000XM5", "Connected", "· battery 82 %")
        );
        assert!(d.renamable);
        let actions: Vec<String> = d.actions.iter().map(|a| a.label.to_string()).collect();
        assert_eq!(actions, ["Disconnect", "Forget"]);
        let chips: Vec<String> =
            d.chips.iter().flat_map(|r| r.chips.iter().map(|c| c.label.to_string()).collect::<Vec<_>>()).collect();
        assert_eq!(chips, ["Audio sink (A2DP)", "Hands-free (HFP)"]);

        let mut state = state();
        state.selected = Some("/org/bluez/hci0/dev_3".into());
        let d = super::page(&state, &[], Instant::now()).0.details;
        assert_eq!((d.status.as_str(), d.status_extra.as_str()), ("Not paired", "· in range"));
        assert_eq!(
            d.intro,
            "Pairing lets MX Keys S and this computer remember each other. You'll be asked to type a code on the keyboard."
        );
        let items: Vec<String> = d.items.iter().map(|i| format!("{}: {}", i.label, i.value)).collect();
        assert_eq!(
            items,
            [
                "Signal: 70 % (-58 dBm)",
                "Address: AA:BB:CC:00:00:03",
                "Type: Keyboard",
                "Pairing: Type a code on the device"
            ]
        );
    }

    #[test]
    fn a_failed_pairing_marks_the_row_and_offers_to_try_again() {
        let mut state = state();
        let keyboard = "/org/bluez/hci0/dev_3".to_owned();
        state.send(Command::Pair { device: keyboard.clone() });
        let mut app = App { bt: state, ..App::default() };
        let refused = lituus_bt::Error::Refused { kind: "AuthenticationFailed".into(), message: String::new() };
        handle(&mut app, Event::Failed(Command::Pair { device: keyboard.clone() }, refused));
        let state = &mut app.bt;
        state.selected = Some(keyboard.clone());
        let (page, ..) = page(state, &[], Instant::now());
        assert_eq!(page.message_title, "Couldn't pair with MX Keys S");
        assert_eq!(page.message, "The device didn't accept the pairing.");
        assert_eq!(page.message_action, "Try again");
        assert_eq!(rows(&page)[1].1[0], "MX Keys S · Couldn't pair · keyboard");
        assert_eq!(page.details.actions.row_data(0).unwrap().label, "Try again");
        assert_eq!(page.details.status_extra, "· last attempt failed");

        // Cancelling isn't a failure to report.
        let cancelled = lituus_bt::Error::Refused { kind: "AuthenticationCanceled".into(), message: String::new() };
        app.bt.message = None;
        app.bt.failed = None;
        handle(&mut app, Event::Failed(Command::Pair { device: keyboard }, cancelled));
        assert!(app.bt.message.is_none() && app.bt.failed.is_none());
    }

    /// The bar says what Enter does to the selected device.
    #[test]
    fn the_bar_lists_the_keys_that_work() {
        let shown =
            |state: &State| -> Vec<String> { keys(state).iter().map(|h| format!("{} {}", h.key, h.label)).collect() };
        let mut state = state();
        let (_, ids, _) = page(&state, &[], Instant::now());
        state.row_ids = ids;
        assert_eq!(shown(&state), ["↑↓ Select"]);
        for (name, enter) in [("Sony WH-1000XM5", "Disconnect"), ("Pixel 8", "Connect"), ("MX Keys S", "Pair")] {
            let device = state.snapshot.as_ref().unwrap().devices.iter().find(|d| d.alias == name).unwrap();
            state.selected = Some(device.path.clone());
            assert_eq!(shown(&state), ["↑↓ Select", format!("↵ {enter}").as_str()], "{name}");
        }
    }

    #[test]
    fn the_states_without_a_list() {
        let state_of = |state: &State| page(state, &[], Instant::now()).0;
        let mut state = state();
        state.snapshot.as_mut().unwrap().adapters[0].powered = false;
        let page = state_of(&state);
        assert_eq!((page.state.as_str(), page.empty_action.as_str()), ("off", "Turn on Bluetooth"));
        assert_eq!(nav(&state, true).sub, "Off");

        state.snapshot.as_mut().unwrap().adapters[0].power_state = PowerState::Blocked;
        assert_eq!(state_of(&state).state, "blocked");
        assert_eq!(nav(&state, true).sub, "Blocked");

        state.snapshot.as_mut().unwrap().adapters.clear();
        assert_eq!(state_of(&state).empty_title, "No Bluetooth adapter");

        let not_running =
            State { not_running: true, error: Some("Bluetooth isn't running".into()), ..State::default() };
        let page = state_of(&not_running);
        assert_eq!((page.state.as_str(), page.empty_command.as_str()), ("no-service", NOT_RUNNING_COMMAND));
        assert_eq!(page.empty_icon, "bluetooth-off");
        // Said, not a dash; and no keys for a list that isn't there.
        assert_eq!(nav(&not_running, false).sub, "Not running");
        assert_eq!(nav(&State { error: Some("Timed out".into()), ..State::default() }, false).sub, "Error");
        assert!(keys(&not_running).is_empty());

        assert_eq!(state_of(&State::default()).state, "loading");
        assert_eq!(nav(&super::tests::state(), false).sub, "1 on");
    }

    #[test]
    fn visible_counts_down_from_when_lituus_switched_it_on() {
        let mut state = state();
        let now = Instant::now();
        let hero_sub = |state: &State, now| page(state, &[], now).0.hero_sub.to_string();
        assert_eq!(hero_sub(&state, now), "On · 1 connected · hidden from other devices");
        let a = &mut state.snapshot.as_mut().unwrap().adapters[0];
        a.discoverable = true;
        state.visible_until = Some(now + Duration::from_secs(161));
        let (p, ..) = page(&state, &[], now);
        assert!(p.visible);
        assert_eq!(p.visible_left, "2:41");
        assert_eq!(p.hero_sub, "On · 1 connected · visible as thinkpad-x1 for 2:41");
        assert_eq!(
            hero_sub(&state, now + Duration::from_secs(1)),
            "On · 1 connected · visible as thinkpad-x1 for 2:40"
        );
        // Switched on elsewhere, or with no limit: BlueZ doesn't say how long is left.
        state.visible_until = None;
        assert_eq!(hero_sub(&state, now), "On · 1 connected · visible as thinkpad-x1");
        state.visible_until = Some(now + Duration::from_secs(161));
        state.snapshot.as_mut().unwrap().adapters[0].discoverable_timeout = 0;
        assert_eq!(page(&state, &[], now).0.visible_left, "");
    }

    #[test]
    fn the_visible_switch_uses_the_time_from_the_adapter_dialog() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut state = State { commands: Some(tx), ..state() };
        let adapter = "/org/bluez/hci0".to_owned();
        let now = Instant::now();
        assert_eq!(visible_choice(state.adapter().unwrap()), 0);
        switch_visible(&mut state, now);
        assert_eq!(rx.try_recv(), Ok(Command::Discoverable { adapter: adapter.clone(), on: true, timeout: 180 }));
        assert_eq!(state.visible_until, Some(now + Duration::from_secs(180)));

        // BlueZ's answer: a snapshot from just before it took effect keeps the countdown.
        let mut app = App { bt: state, ..App::default() };
        let snapshot = |discoverable, timeout| {
            let mut s = super::tests::state().snapshot.unwrap();
            s.adapters[0].discoverable = discoverable;
            s.adapters[0].discoverable_timeout = timeout;
            Event::Snapshot(Ok(s))
        };
        handle(&mut app, snapshot(false, 180));
        assert!(app.bt.visible_until.is_some());
        handle(&mut app, snapshot(true, 180));
        assert_eq!(page(&app.bt, &[], now + Duration::from_secs(19)).0.visible_left, "2:41");
        // "Always" while visible: no more countdown.
        choose_visible_time(&mut app.bt, 1, now);
        assert_eq!(rx.try_recv(), Ok(Command::DiscoverableTimeout { adapter: adapter.clone(), timeout: 0 }));
        assert_eq!(app.bt.visible_until, None);
        handle(&mut app, snapshot(true, 0));
        assert_eq!(visible_choice(app.bt.adapter().unwrap()), 1);
        assert_eq!(page(&app.bt, &[], now).0.hero_sub, "On · 1 connected · visible as thinkpad-x1");

        // Off, and on again for always.
        switch_visible(&mut app.bt, now);
        assert_eq!(rx.try_recv(), Ok(Command::Discoverable { adapter: adapter.clone(), on: false, timeout: 0 }));
        handle(&mut app, snapshot(false, 0));
        switch_visible(&mut app.bt, now);
        assert_eq!(rx.try_recv(), Ok(Command::Discoverable { adapter: adapter.clone(), on: true, timeout: 0 }));
        assert_eq!(app.bt.visible_until, None);

        // "3 minutes" while hidden only sets the time for the next switch on.
        handle(&mut app, snapshot(false, 0));
        choose_visible_time(&mut app.bt, 0, now);
        assert_eq!(rx.try_recv(), Ok(Command::DiscoverableTimeout { adapter: adapter.clone(), timeout: 180 }));
        assert_eq!(app.bt.visible_until, None);

        // The time ran out: BlueZ says hidden, and the switch goes off.
        handle(&mut app, snapshot(false, 180));
        switch_visible(&mut app.bt, now);
        rx.try_recv().unwrap();
        handle(&mut app, snapshot(true, 180));
        handle(&mut app, snapshot(false, 180));
        assert_eq!(app.bt.visible_until, None);
        let (p, ..) = page(&app.bt, &[], now);
        assert!(!p.visible);
        assert_eq!(p.hero_sub, "On · 1 connected · hidden from other devices");
    }

    #[test]
    fn pairing_dialogs_answer_bluez() {
        let state = state();
        let keyboard = state.device("/org/bluez/hci0/dev_3").cloned();
        let display =
            Prompt::Display { device: "/org/bluez/hci0/dev_3".into(), code: "305718".into(), entered: Some(3) };
        let dialog = pair_dialog(&display, keyboard.as_ref());
        assert_eq!(
            (dialog.mode.as_str(), dialog.title.as_str(), dialog.typed),
            ("display", "Type this code on MX Keys S", 3)
        );
        assert_eq!(dialog.digits.iter().collect::<Vec<_>>(), ["3", "0", "5", "7", "1", "8"]);

        // A passkey that isn't one keeps the dialog open; a good one answers.
        let (reply, mut answer) = tokio::sync::oneshot::channel();
        let request = lituus_bt::agent::PairingRequest::for_tests("/org/bluez/hci0/dev_3", Ask::Passkey, reply);
        let mut state = state;
        state.prompt = Some(Prompt::Ask(request));
        answer_prompt(&mut state, true, "12ab", false);
        assert!(state.prompt.is_some());
        answer_prompt(&mut state, true, " 042 ", false);
        assert!(state.prompt.is_none());
        assert_eq!(answer.try_recv().unwrap(), Answer::Passkey(42));
    }

    /// A Bluetooth card of the Sound thread's, as PipeWire has it.
    fn card(address: &str) -> lituus_sound::Card {
        let profile = |name: &str, description: &str, priority| lituus_sound::Profile {
            name: name.into(),
            description: description.into(),
            available: true,
            priority,
        };
        lituus_sound::Card {
            name: "bluez_card.x".into(),
            address: Some(address.to_ascii_uppercase()),
            profiles: vec![
                profile("a2dp-sink", "(A2DP Sink, codec LDAC)", 2),
                profile("headset-head-unit", "", 1),
                profile("off", "", 0),
            ],
            active: Some("headset-head-unit".into()),
            ..lituus_sound::Card::default()
        }
    }

    /// The choice comes from the Sound thread's cards, which follow PipeWire (R5-7).
    #[test]
    fn a_connected_headset_gets_the_audio_choice() {
        let mut state = state();
        // No card for it (no PipeWire): no choice.
        assert_eq!(page(&state, &[], Instant::now()).0.audio_labels.row_count(), 0);
        let cards = [card("aa:bb:cc:00:00:01")];
        let page = page(&state, &cards, Instant::now()).0;
        let options: Vec<String> =
            page.audio_labels.iter().zip(page.audio_details.iter()).map(|(l, d)| format!("{l} {d}")).collect();
        assert_eq!(options, ["High quality A2DP · LDAC", "Headset HFP · microphone on", "Off Controls only"]);
        assert_eq!(page.audio_selected, 1);
        // Not for the phone, which isn't connected.
        state.selected = Some("/org/bluez/hci0/dev_2".into());
        assert_eq!(super::page(&state, &cards, Instant::now()).0.audio_labels.row_count(), 0);
    }

    /// A choice goes to the Sound thread, and shows at once on this page and the Sound page's
    /// Cards, which share the card (R5-7).
    #[test]
    fn the_audio_choice_switches_through_the_sound_thread() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        APP.with(|app| {
            let mut app = app.borrow_mut();
            app.bt = state();
            app.bt.selected = Some("/org/bluez/hci0/dev_1".into());
            app.sound.snapshot =
                Some(lituus_sound::Snapshot { cards: vec![card("aa:bb:cc:00:00:01")], ..Default::default() });
        });
        act(&window, "audio", "0");
        APP.with(|app| {
            let app = app.borrow();
            assert_eq!(app.sound.snapshot.as_ref().unwrap().cards[0].active.as_deref(), Some("a2dp-sink"));
        });
        assert_eq!(window.get_bt().audio_selected, 0);
    }

    #[test]
    fn chips_break_into_lines() {
        let chip = |l: &str| Chip { label: s(l), on: false };
        let lines = chip_rows(vec![
            chip("Network access (PAN)"),
            chip("Send files (OBEX)"),
            chip("Audio source (A2DP)"),
            chip("Hands-free gateway"),
            chip("Phonebook"),
        ]);
        let counts: Vec<usize> = lines.iter().map(|l| l.chips.row_count()).collect();
        assert_eq!(counts, [2, 2, 1]);
    }

    /// Forget asks in the same dialog as forgetting a network; Esc leaves the device paired, and
    /// only the dialog's Forget unpairs it.
    #[test]
    fn forgetting_a_device_asks_first() {
        use slint::platform::{Key, WindowEvent};

        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        crate::connect_callbacks(&window);
        window.show().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        APP.with(|app| {
            let mut app = app.borrow_mut();
            app.ui.page = crate::view::Page::Bluetooth;
            app.bt = state();
            app.bt.selected = Some("/org/bluez/hci0/dev_2".into());
            app.bt.commands = Some(tx);
        });
        // Opening the page looks for devices.
        update(&window.as_weak(), |_| {});
        assert!(matches!(rx.try_recv(), Ok(Command::Discover { on: true, .. })));

        act(&window, "detail", "forget");
        assert!(window.get_confirm_open());
        assert_eq!(window.get_confirm_title(), "Forget Pixel 8?");
        assert_eq!(window.get_confirm_button(), "Forget");
        assert!(rx.try_recv().is_err());

        let press = |key: SharedString| {
            window.window().dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
            window.window().dispatch_event(WindowEvent::KeyReleased { text: key });
        };
        // The page's keys wait while the dialog is open ("p" would pair the keyboard).
        APP.with(|app| app.borrow_mut().bt.selected = Some("/org/bluez/hci0/dev_3".into()));
        press("p".into());
        assert!(rx.try_recv().is_err());
        press(Key::Escape.into());
        assert!(!window.get_confirm_open());
        assert!(rx.try_recv().is_err());
        press("p".into());
        assert!(matches!(rx.try_recv(), Ok(Command::Pair { .. })));
        APP.with(|app| app.borrow_mut().bt.selected = Some("/org/bluez/hci0/dev_2".into()));

        act(&window, "detail", "forget");
        window.invoke_confirm_accepted();
        assert!(!window.get_confirm_open());
        assert_eq!(
            rx.try_recv().unwrap(),
            Command::Forget { adapter: "/org/bluez/hci0".into(), device: "/org/bluez/hci0/dev_2".into() }
        );
    }

    /// Started in the background, or closed to the tray: a pairing request brings the window up,
    /// with the question, or BlueZ gives up waiting for an answer nobody sees (04-6).
    #[test]
    fn a_pairing_request_brings_up_a_hidden_window() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        assert!(!window.window().is_visible());
        let (reply, _answer) = tokio::sync::oneshot::channel();
        let request = PairingRequest::for_tests("/org/bluez/hci0/dev_1", Ask::Confirm(482_913), reply);
        deliver_now(&window, Event::Agent(AgentEvent::Ask(request)));
        assert!(window.window().is_visible(), "the request waits in a hidden window");
        assert!(window.get_bt_pair_open());
    }
}
