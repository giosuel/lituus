use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use clap::Parser;
use futures_util::StreamExt;
use slint::{ComponentHandle, ModelRc, VecModel};

mod accessibility;
mod airplane;
mod appearance;
mod apps;
mod audio;
mod bluetooth;
mod config;
mod datetime;
mod defaultapps;
mod displays;
mod editing;
mod editor;
mod files;
mod hostnamed;
mod hotspot;
mod input;
mod instance;
mod keymap;
mod login;
mod nav;
mod night;
mod notify;
mod openconnect;
mod openvpn;
mod palette;
mod polkit;
mod portal;
mod power;
mod printers;
mod profiles;
mod qr;
mod quick;
mod rows;
mod secrets;
mod setup;
mod shortcut_edit;
mod shortcuts;
mod sound;
mod system;
mod theme;
mod tray;
#[cfg(test)]
mod ui_tokens;
mod view;
mod virt;
mod wallpaper;
mod wireguard;
mod xkb;

slint::include_modules!();

/// The app ID, also the Wayland app_id that Hyprland window rules match on.
const APP_ID: &str = "ch.giosuel.Lituus";

#[derive(Parser)]
#[command(name = "lituus", version = env!("APP_VERSION"), about = "Settings app for Hyprland and other desktops without one")]
struct Cli {
    /// Start without a window and keep running when it's closed, so NetworkManager can ask for
    /// passwords kept in the keyring (for example `exec-once = lituus --background` in
    /// Hyprland). Starting `lituus` again shows the window.
    #[arg(long)]
    background: bool,
    /// Show the quick popup, or hide it if it's open (for a bar's on-click or a keybind); with a
    /// page, open it there: wifi, vpn, bluetooth, sound or microphone.
    #[arg(long, value_name = "PAGE", num_args = 0..=1, default_missing_value = "overview",
        value_parser = ["overview", "wifi", "vpn", "bluetooth", "sound", "microphone"],
        conflicts_with_all = ["background", "toggle_wifi"])]
    quick: Option<String>,
    /// Turn Wi-Fi on or off.
    #[arg(long, conflicts_with = "background")]
    toggle_wifi: bool,
    /// The lid was closed: do what the Power page chose (Lituus's lid bind runs this).
    #[arg(long, hide = true, conflicts_with_all = ["background", "quick", "toggle_wifi"])]
    lid: bool,
    /// Zoom in or out a step (Hyprland's cursor zoom; Lituus's Super + = and Super + - binds).
    #[arg(long, value_parser = ["in", "out"], conflicts_with_all = ["background", "quick", "toggle_wifi", "lid"])]
    zoom: Option<String>,
    /// Turn the screen reader (Orca) on or off (Lituus's Super + Alt + S bind).
    #[arg(long, conflicts_with_all = ["background", "quick", "toggle_wifi", "lid"])]
    screen_reader: bool,
}

/// The security choices of the hidden-network dialog, by index; the others use them too.
const SECURITIES: [&str; 4] = ["None (open)", "WPA/WPA2 Personal", "WPA3 Personal", "WEP"];
const PASSWORD_HINTS: [&str; 4] = ["", "8 to 63 characters", "", "5 or 13 characters, or a passphrase"];

fn security_index(key_mgmt: lituus_nm::KeyMgmt) -> i32 {
    match key_mgmt {
        lituus_nm::KeyMgmt::WpaPsk => 1,
        lituus_nm::KeyMgmt::Sae => 2,
        lituus_nm::KeyMgmt::Wep => 3,
    }
}

fn key_mgmt_at(index: i32) -> Option<lituus_nm::KeyMgmt> {
    match index {
        1 => Some(lituus_nm::KeyMgmt::WpaPsk),
        2 => Some(lituus_nm::KeyMgmt::Sae),
        3 => Some(lituus_nm::KeyMgmt::Wep),
        _ => None,
    }
}

/// The confirmation dialog: its title, text and button, and what accepting it does. The button
/// is red when the action can't be undone (Forget, Delete), else the usual primary (Update).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirm {
    pub title: String,
    pub text: String,
    pub button: String,
    pub destructive: bool,
    pub then: Confirmed,
}

/// What a confirmation dialog runs once it's accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirmed {
    Network(view::Command),
    Bluetooth(bluetooth::Command),
    /// A Displays profile change ("profile-update", "profile-delete") and the profile's name.
    Displays(&'static str, String),
    /// Removing a printer (its queue's name).
    Printer(String),
    /// Removing an app the user added (its desktop file's id).
    App(String),
}

/// The password dialog's three forms.
enum Dialog {
    /// Joining a secured network from the list.
    Join(view::JoinTarget),
    /// Typing a hidden network's name.
    Hidden { device: String },
    /// NetworkManager asking through the secret agent.
    Prompt(secrets::Prompt),
}

/// A password the quick popup asks for in a network's row (D-107): for a new network (`target`),
/// or NetworkManager asking again for the one it connects (`prompt`), the last one being wrong.
struct QuickPassword {
    row: String,
    target: Option<view::JoinTarget>,
    prompt: Option<secrets::Prompt>,
    wrong: bool,
}

/// The UI thread's state: the latest snapshot, and what the user picked.
#[derive(Default)]
struct App {
    snapshot: Option<lituus_nm::Snapshot>,
    error: Option<lituus_nm::Error>,
    ui: view::UiState,
    row_ids: Vec<String>,
    /// The palette from the colour sources, while it's followed; `None` means the built-in theme.
    palette: Option<theme::Palette>,
    /// The first usable colour source's palette, followed or not.
    wallpaper: Option<theme::Palette>,
    /// config.toml's `[theme]`, but for the sources.
    builtin: config::Builtin,
    mode: config::Mode,
    follow_wallpaper: bool,
    gradient: bool,
    /// Commands for the NetworkManager thread.
    commands: Option<tokio::sync::mpsc::UnboundedSender<view::Command>>,
    /// For the NetworkManager thread too: the device whose "Received / sent" is on screen.
    traffic: Option<tokio::sync::watch::Sender<Option<String>>>,
    /// The message above the list, and its tone ("danger", "warn", "info").
    message: Option<(String, &'static str)>,
    /// The confirmation dialog, while it's open.
    confirm: Option<Confirm>,
    /// The password dialog, and NetworkManager's requests waiting behind it.
    dialog: Option<Dialog>,
    prompts: VecDeque<secrets::Prompt>,
    /// Set when a dialog opens, to clear its fields once.
    reset_dialog: bool,
    /// What the keyring is called ("keyring", "KWallet"); `None` while there's none.
    keyring: Option<&'static str>,
    /// The row and name of the last connection attempt, for its failure.
    attempt: Option<(String, String)>,
    /// The connections (by UUID) whose sign-in window is open; kept here, since `ui` starts over
    /// on every page.
    signing_in: Vec<String>,
    /// What the message's "Try again" runs.
    retry: Option<view::Command>,
    /// The message's bold first line.
    message_title: String,
    /// The connection editor, when it's open.
    editor: Option<editing::EditorState>,
    add_open: bool,
    /// The hotspot page's fields go to the window on the next render (after it's opened, or its
    /// settings were read), and the text its QR code shows.
    hotspot_fields: Option<(String, String, usize)>,
    hotspot_qr: String,
    /// The share dialog: its title, password and the QR code's text.
    share: Option<(String, String, String)>,
    hostname_open: bool,
    hostname_error: String,
    /// Saving the names: the dialog stays open until hostnamed answers, and says why it refused.
    hostname_saving: bool,
    hostname_failure: String,
    /// The network name was typed, or chosen apart from the name before: editing the name leaves
    /// it alone.
    hostname_edited: bool,
    /// config.toml's `[tray]` and `[notifications]`.
    settings: Settings,
    /// The tray icon, while a tray host shows it, and what it and the popup show.
    tray: Option<tray::Handle>,
    /// The tray is being started (on a thread: it waits up to 5 s for a tray host).
    tray_starting: bool,
    /// Settings is open: a dialog over the page (D-102).
    settings_open: bool,
    /// Settings › General's Start at login, read when Settings opens.
    login: login::Login,
    /// The theme's accent as last applied: the tray icon is painted in it.
    accent: Option<theme::Rgb>,
    quick: quick::Quick,
    /// The popup was just made, and needs everything once.
    quick_new: bool,
    /// The popup's Bluetooth (on or off, if there is any, and the devices) and volume with the
    /// apps playing (see `sound::quick`), as last shown.
    quick_bt: (Option<bool>, Vec<bluetooth::QuickDevice>),
    quick_sound: Option<sound::Quick>,
    /// The network whose password the popup asks for in its row, as last shown: (its row, wrong).
    quick_asked: Option<(String, bool)>,
    /// The password asked in the popup's row, while it is.
    quick_password: Option<QuickPassword>,
    /// The network the popup last connected: a password NetworkManager asks for it again (a
    /// wrong one) is asked in its row too.
    quick_joined: Option<String>,
    notifier: Option<notify::Notifier>,
    /// The Bluetooth page.
    bt: bluetooth::State,
    /// Files over Bluetooth.
    files: files::State,
    /// The Displays page.
    displays: displays::State,
    /// The Sound page.
    sound: sound::State,
    power: power::State,
    printers: printers::State,
    appearance: appearance::State,
    date: datetime::State,
    access: accessibility::State,
    night: night::State,
    quick_night: (bool, bool, String),
    /// The Input pages, and which of them was open last (for the Input item).
    input: input::State,
    input_page: Option<view::Page>,
    /// Input › Shortcuts.
    shortcuts: shortcuts::State,
    /// Desktop › Wallpaper.
    wallpapers: wallpaper::State,
    /// System › System.
    system: system::State,
    /// Desktop › Default apps.
    default_apps: defaultapps::State,
    /// Desktop › Apps.
    apps: apps::State,
    /// Airplane mode, from when it's turned on until it ends.
    airplane: Option<airplane::Airplane>,
    /// The command palette (Ctrl K).
    command: palette::State,
    /// The sidebar items whose sub-items are folded away, for this session only (config.toml
    /// holds settings, not the window's state).
    nav_folded: Vec<String>,
    /// The Network sub-page last open, for coming back to it from the sidebar.
    net_page: view::Page,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Settings {
    tray: bool,
    keep_running: bool,
    notifications: bool,
}

impl Settings {
    fn from(config: &config::Config) -> Self {
        Self {
            tray: config.tray.enabled,
            keep_running: config.tray.keep_running,
            notifications: config.notifications.enabled,
        }
    }
}

thread_local! {
    static APP: RefCell<App> = RefCell::new(App::default());
    /// The quick popup, made the first time it's opened.
    static QUICK: RefCell<Option<QuickWindow>> = const { RefCell::new(None) };
    /// Sets the popup's height once what its page shows stops changing (see `fit-changed`).
    static QUICK_FIT: slint::Timer = slint::Timer::default();
    /// Settings' update commands and the palette's rows (`rows`): a row built again at each render
    /// threw away a command being typed and stopped a slider being dragged.
    static UPDATE_COMMANDS: rows::List<UpdateCommand> = rows::List::default();
    static PALETTE_ROWS: rows::List<PaletteRow> = rows::List::default();
}

/// Binds every page's lists to the window, once (rows.rs).
fn bind_rows(window: &MainWindow) {
    input::bind_rows(window);
    displays::bind_rows(window);
    printers::bind_rows(window);
    sound::bind_rows(window);
    shortcuts::bind_rows(window);
    apps::bind_rows(window);
    UPDATE_COMMANDS.with(|l| window.set_update_commands(rows::model(l)));
    PALETTE_ROWS.with(|l| window.global::<PaletteRows>().set_rows(rows::model(l)));
}

fn main() -> Result<(), slint::PlatformError> {
    let cli = Cli::parse();
    if cli.lid {
        power::lid_closed();
        return Ok(());
    }
    if let Some(direction) = &cli.zoom {
        accessibility::zoom_key(direction);
        return Ok(());
    }
    if cli.screen_reader {
        accessibility::reader_key();
        return Ok(());
    }
    // Switching Wi-Fi (from a key) is the running Lituus's job, or this process's, which then
    // leaves. It never claims the name: a Lituus started meanwhile would hand its request to a
    // process that's about to leave, and nothing would open.
    if cli.toggle_wifi {
        if !instance::pass(APP_ID, instance::Request::ToggleWifi) {
            toggle_wifi_once();
        }
        return Ok(());
    }
    let window = MainWindow::new()?;
    bind_rows(&window);
    // Needs the platform, which creating the first window sets up; takes effect when it's shown.
    slint::set_xdg_app_id(APP_ID)?;
    let weak = window.as_weak();
    let request = match (cli.background, cli.quick.as_deref()) {
        (true, _) => None,
        (_, Some(page)) => Some(instance::Request::Quick(quick::page(page))),
        _ => Some(instance::Request::Show),
    };
    let claim = instance::claim(APP_ID, request, move |request| {
        let _ = weak.upgrade_in_event_loop(move |window| handle_request(&window, request));
    });
    if matches!(claim, instance::Claim::Passed) {
        return Ok(());
    }
    // Read once at the start; the theme watcher follows it from then on.
    let config = config::load(&config::path());
    let settings = Settings::from(&config);
    APP.with(|app| {
        let mut app = app.borrow_mut();
        app.settings = settings;
        app.notifier = Some(notify::Notifier::spawn());
    });
    apply_settings(&window, settings);
    // A bar started after Lituus (Hyprland starts both at once at login), or restarted: the tray
    // icon it couldn't show at the start.
    let weak = window.as_weak();
    tray::watch_for_hosts(move || {
        let _ = weak.upgrade_in_event_loop(|window| {
            let (settings, missing) = APP.with(|app| {
                let app = app.borrow();
                (app.settings, app.tray.is_none())
            });
            if settings.tray && missing {
                apply_settings(&window, settings);
                render(&window);
            }
        });
    });
    // Started from the bar for the popup: the window stays hidden, as in the background.
    let background = cli.background || cli.quick.is_some();
    let weak_on_close = window.as_weak();
    window.window().on_close_requested(move || {
        // Closing the window answers its questions with "cancel": nobody sees them any more.
        APP.with(|app| {
            let mut app = app.borrow_mut();
            if let Some(Dialog::Prompt(prompt)) = app.dialog.take() {
                let _ = prompt.reply.send(None);
            }
            app.dialog = None;
            for prompt in app.prompts.drain(..) {
                let _ = prompt.reply.send(None);
            }
            // Dropping the pairing requests rejects them; nobody looks for devices any more.
            app.bt.prompt = None;
            app.bt.prompts.clear();
        });
        // In the background or the tray the agent keeps running; otherwise closing the window quits.
        let in_tray = APP.with(|app| {
            let app = app.borrow();
            app.tray.is_some() && app.settings.keep_running
        });
        if !background && !in_tray {
            let _ = slint::quit_event_loop();
        }
        if let Some(window) = weak_on_close.upgrade() {
            hide(&window);
        }
        slint::CloseRequestResponse::HideWindow
    });
    window.set_version(env!("APP_VERSION").into());
    connect_callbacks(&window);
    connect_focus(&window);
    setup::connect(&window);
    // Before the pages read Lituus's file: Hyprland may have moved to hyprland.lua.
    setup::carry_over(&window);
    connect_palette(&window);
    apply_theme(&window);
    render(&window);
    accessibility::follow_text_size(window.as_weak());
    let (commands, receiver) = tokio::sync::mpsc::unbounded_channel();
    let (traffic, shown) = tokio::sync::watch::channel(None);
    APP.with(|app| {
        let mut app = app.borrow_mut();
        app.commands = Some(commands);
        app.traffic = Some(traffic);
    });
    spawn_network_manager(window.as_weak(), receiver, shown);
    let (bt_commands, bt_receiver) = tokio::sync::mpsc::unbounded_channel();
    APP.with(|app| app.borrow_mut().bt.commands = Some(bt_commands));
    bluetooth::spawn(window.as_weak(), bt_receiver);
    sound::spawn(window.as_weak());
    {
        APP.with(|app| {
            let power = &mut app.borrow_mut().power;
            power::read_files(power, &config);
            // Only with a Hyprland to ask for its PATH (`setup::command`): started in another
            // desktop, Lituus would write its own path for Hyprland's binds by its own PATH.
            if lituus_hypr::Hyprland::from_env().is_ok() {
                power::rewrite_stale_binds(power, &setup::file(), setup::command());
            }
            power::rewrite_stale_idle(power);
        });
        if lituus_hypr::Hyprland::from_env().is_ok() {
            login::rewrite_stale(&setup::file(), setup::command());
        }
        shortcuts::rewrite_stale(&setup::file());
        login::refresh(&window.as_weak());
        APP.with(|app| {
            let night = &mut app.borrow_mut().night;
            night::read(night, &config.night_light);
            night::ensure_running(night);
        });
    }
    night::spawn(window.as_weak());
    power::spawn(window.as_weak());
    appearance::spawn(window.as_weak());
    datetime::spawn(window.as_weak());
    datetime::spawn_watch(window.as_weak());
    datetime::start_clock(window.as_weak());
    let (printer_commands, printer_receiver) = tokio::sync::mpsc::unbounded_channel();
    APP.with(|app| app.borrow_mut().printers.commands = Some(printer_commands.clone()));
    printers::spawn(window.as_weak(), printer_commands, printer_receiver);
    accessibility::spawn(window.as_weak());
    files::spawn(window.as_weak(), config.bluetooth.accept_files_from);
    displays::refresh(&window.as_weak());
    input::refresh(&window.as_weak());
    shortcuts::refresh(&window.as_weak());
    // Lituus's slideshow (with awww): checks every 15 seconds whether the next picture is due.
    APP.with(|app| wallpaper::init(&mut app.borrow_mut().wallpapers));
    let weak = window.as_weak();
    let slideshow = slint::Timer::default();
    slideshow.start(slint::TimerMode::Repeated, Duration::from_secs(15), move || {
        if APP.with(|app| wallpaper::due(&app.borrow().wallpapers, std::time::Instant::now())) {
            let w = weak.clone();
            update(&weak, |app| wallpaper::next(&w, &mut app.wallpapers));
        }
    });
    std::mem::forget(slideshow);
    spawn_hyprland_watcher(window.as_weak());
    // The Displays page's countdown after Apply.
    let weak = window.as_weak();
    let countdown = slint::Timer::default();
    countdown.start(slint::TimerMode::Repeated, Duration::from_millis(250), move || {
        let keeping = APP.with(|app| app.borrow().displays.keep_pending());
        if keeping {
            let w = weak.clone();
            update(&weak, |app| displays::tick(&w, &mut app.displays));
        }
    });
    std::mem::forget(countdown);
    // The Bluetooth Visible switch counts down ("2:41").
    let countdown = slint::Timer::default();
    let weak = window.as_weak();
    countdown.start(slint::TimerMode::Repeated, Duration::from_secs(1), move || {
        if APP.with(|app| bluetooth::counting_down(&app.borrow()))
            && let Some(window) = weak.upgrade()
        {
            render(&window);
        }
    });
    spawn_theme_watcher(window.as_weak());
    system::spawn_timer(&window.as_weak());
    if let Some(page) = cli.quick.as_deref() {
        toggle_quick(&window, quick::page(page));
    } else if !background {
        window.show()?;
        // The pages are built only for a window that shows.
        render(&window);
    }
    quit_on_signals();
    let quit = slint::run_event_loop_until_quit();
    // The countdown after Apply ends with Lituus, however it quits (closing the window, the
    // tray's Quit, a signal): the old display settings go back first.
    APP.with(|app| displays::revert_on_quit(&mut app.borrow_mut().displays));
    stop_counting_traffic();
    APP.with(|app| night::quitting(&app.borrow().night));
    quit
}

/// Logging out or `systemctl --user stop` (SIGTERM) and Ctrl+C (SIGINT) quit as the tray's Quit
/// does, so what quitting puts back is put back: the display settings waiting for Keep, and
/// NetworkManager's traffic counting, which otherwise goes on for the device until it restarts.
/// A second signal ends Lituus at once, in case the first can't.
fn quit_on_signals() {
    use tokio::signal::unix::{SignalKind, signal};
    std::thread::spawn(|| {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        runtime.block_on(async {
            let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else {
                return;
            };
            let mut asked = false;
            loop {
                let code = tokio::select! {
                    _ = term.recv() => 143,
                    _ = int.recv() => 130,
                };
                if asked {
                    std::process::exit(code);
                }
                asked = true;
                let _ = slint::invoke_from_event_loop(|| {
                    let _ = slint::quit_event_loop();
                });
            }
        });
    });
}

/// What another start asked for (see instance.rs).
fn handle_request(window: &MainWindow, request: instance::Request) {
    match request {
        instance::Request::Show => show(window),
        instance::Request::Quick(page) => toggle_quick(window, page),
        instance::Request::ToggleWifi => update(&window.as_weak(), |app| {
            if let Some(command) = app.snapshot.as_ref().map(view::wifi_switch) {
                send(app, command);
            }
        }),
    }
}

/// `lituus --toggle-wifi` with no Lituus running: switch it and leave.
fn toggle_wifi_once() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a tokio runtime");
    let result = runtime.block_on(async {
        let client = lituus_nm::Client::system().await?;
        let on = client.snapshot().await?.wireless_enabled;
        client.set_wireless_enabled(!on).await
    });
    if let Err(error) = result {
        eprintln!("lituus: couldn't switch Wi-Fi: {error}");
    }
}

/// The device whose traffic the details of row `id` show ("Received / sent"): the Wi-Fi device
/// of the network it's connected to, or the device of a connection that's on.
fn traffic_device(snap: &lituus_nm::Snapshot, id: &str) -> Option<String> {
    if id.starts_with("wifi:") {
        return snap.networks().into_iter().find_map(|(device, networks)| {
            networks.iter().any(|n| n.active && view::network_id(n) == id).then_some(device)
        });
    }
    let uuid = id.strip_prefix("conn:")?;
    let active = snap.active.iter().find(|a| a.uuid == uuid && a.state == lituus_nm::ActiveState::Activated)?;
    active.devices.first().cloned()
}

/// The device Lituus has NetworkManager count the traffic of, if any.
static COUNTING: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn counting() -> Option<String> {
    COUNTING.lock().map(|c| c.clone()).unwrap_or_default()
}

fn set_counting(device: Option<String>) {
    if let Ok(mut c) = COUNTING.lock() {
        *c = device;
    }
}

/// Has NetworkManager count the traffic of `wanted`, the device whose "Received / sent" is on
/// screen, and stop counting the one before. Counted, a device's numbers change every 5 seconds,
/// and each change is a whole new snapshot: only while someone looks at them. `snap`, a new
/// snapshot, tells whether the device is still counted (NetworkManager may have started again).
async fn follow_traffic(client: &lituus_nm::Client, wanted: Option<String>, snap: Option<&lituus_nm::Snapshot>) {
    let before = counting();
    let still = |d: &str| snap.is_none_or(|s| s.device(d).is_none_or(|d| d.traffic.is_some()));
    if before == wanted && before.as_deref().is_none_or(still) {
        return;
    }
    if let Some(device) = before.filter(|b| Some(b) != wanted.as_ref()) {
        let _ = client.count_traffic(&device, 0).await;
    }
    let now = match wanted {
        Some(device) => client.count_traffic(&device, 5000).await.ok().map(|()| device),
        None => None,
    };
    set_counting(now);
}

/// Leaving: NetworkManager stops counting what Lituus had it count.
fn stop_counting_traffic() {
    let Some(device) = counting() else { return };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
    let _ = runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(1), async {
            lituus_nm::Client::system().await?.count_traffic(&device, 0).await
        })
        .await
    });
}

/// Starts or stops the tray as config.toml says.
fn apply_settings(window: &MainWindow, settings: Settings) {
    let weak = window.as_weak();
    APP.with(|app| {
        let mut app = app.borrow_mut();
        app.settings = settings;
        if settings.tray && app.tray.is_none() && !app.tray_starting {
            // Started on a thread: it waits up to 5 s for the tray host to take it, and that
            // was on the window's thread, again at each config change while the tray was
            // missing (C1-10).
            app.tray_starting = true;
            let (quick, accent) = (app.quick.clone(), app.accent);
            std::thread::spawn(move || {
                let events = weak.clone();
                let tray = tray::spawn(quick, accent, move |event| {
                    let _ = events.upgrade_in_event_loop(move |window| on_tray(&window, event));
                });
                let _ = weak.upgrade_in_event_loop(move |window| {
                    APP.with(|app| {
                        let mut app = app.borrow_mut();
                        app.tray_starting = false;
                        // Turned off meanwhile: dropping it ends it.
                        if app.settings.tray {
                            app.tray = tray;
                        }
                        // The theme changed meanwhile.
                        if let (Some(tray), Some(accent)) = (&app.tray, app.accent) {
                            tray.paint(accent);
                        }
                    });
                    // The tray's menu and the Settings page's line follow.
                    render(&window);
                });
            });
        } else if !settings.tray {
            app.tray = None;
        }
    });
}

/// The tray menu's and the quick popup's actions.
fn on_tray(window: &MainWindow, event: tray::Event) {
    let weak = window.as_weak();
    match event {
        tray::Event::Activate => toggle_quick(window, "overview"),
        tray::Event::Connect(id) | tray::Event::Toggle(id) => {
            update(&weak, |app| quick_act(app, &id));
            // A password to type, or something to confirm: that's the window's job.
            if APP.with(|app| {
                let app = app.borrow();
                app.dialog.is_some() || app.confirm.is_some() || app.message.is_some()
            }) {
                hide_quick();
                show(window);
            }
        }
        tray::Event::SetWifi(on) => update(&weak, |app| send(app, view::Command::SetWifi(on))),
        tray::Event::SetAirplane(on) => update(&weak, |app| set_airplane(app, on)),
        tray::Event::Open => {
            hide_quick();
            show(window);
        }
        tray::Event::Settings => {
            hide_quick();
            // As the sidebar opens it, so the page does what it does on opening: Settings finds
            // the package managers and the terminal (the Fable review's C1-2).
            window.invoke_navigate("settings".into());
            show(window);
        }
        tray::Event::Quit => {
            let _ = slint::quit_event_loop();
        }
    }
}

/// Shows the window, and builds what it shows now: behind a hidden window no page is built (see
/// `render`). Not to be called while `APP` is borrowed.
fn show(window: &MainWindow) {
    let hidden = !window.window().is_visible();
    let _ = window.show();
    if hidden {
        render(window);
    }
}

/// Hides the window, and stops what follows it at once rather than at the next event: looking
/// for Bluetooth devices, reading CUPS, counting traffic (see `render`). The close handler calls
/// it before it returns, so that the render sees the window hidden. Not to be called while `APP`
/// is borrowed.
fn hide(window: &MainWindow) {
    let _ = window.hide();
    render(window);
}

/// A network's or a VPN's row in the tray menu or the quick popup: connect it, disconnect a VPN
/// that's on, or cancel its sign-in. The window stays on its page, search and all; it goes to the
/// row only for what it has to show: a password to type, or something to confirm.
fn quick_act(app: &mut App, id: &str) {
    let Some(snap) = &app.snapshot else { return };
    let q = quick::build(Some(snap), app.quick.airplane, &app.signing_in);
    let wifi = id.starts_with("wifi:");
    let action = if wifi {
        if q.networks.iter().any(|n| n.id == id && n.active) {
            return;
        }
        "connect"
    } else if id.strip_prefix("conn:").is_some_and(|uuid| app.signing_in.iter().any(|u| u == uuid)) {
        "cancel-sign-in"
    } else if q.vpns.iter().any(|v| v.id == id && v.on) {
        "disconnect"
    } else {
        "connect"
    };
    act_on(app, id, action);
    if app.dialog.is_some() || app.confirm.is_some() {
        let attempt = app.attempt.clone();
        go(app, if wifi { "wifi" } else { "vpn" });
        app.ui.selected = Some(id.to_owned());
        app.attempt = attempt;
    }
}

fn hide_quick() {
    QUICK.with(|q| {
        if let Some(q) = q.borrow().as_ref() {
            let _ = q.hide();
        }
    });
    // A password asked in a row goes with it. (Not from inside an `update`.)
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut() {
            drop_quick_password(&mut app);
        }
    });
}

/// The password the popup asked for isn't given: NetworkManager hears so, if it was asking.
fn drop_quick_password(app: &mut App) {
    if let Some(QuickPassword { prompt: Some(prompt), .. }) = app.quick_password.take() {
        let _ = prompt.reply.send(None);
    }
}

/// The free height under the tray icon as the popup last opened: it never grows past it.
static QUICK_ROOM_NOW: std::sync::Mutex<f32> = std::sync::Mutex::new(QUICK_ROOM);

/// Sets the popup to the height of the page it shows, as far as the room allows. On Hyprland, a
/// popup above a bar at the bottom keeps its bottom edge there (Hyprland keeps the top edge of a
/// window that resizes itself).
fn fit_quick(popup: &QuickWindow) {
    let room = *QUICK_ROOM_NOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let height = quick_height(popup.get_fit_height(), room);
    let old = popup.window().size().to_logical(popup.window().scale_factor()).height;
    if (height - old).abs() < 1.0 {
        return;
    }
    set_quick_size(popup, height);
    if popup.window().is_visible() {
        std::thread::spawn(move || keep_quick_bottom(old, height));
    }
}

/// The popup's size, in pixels from Slint's own scale factor: a logical size is turned into
/// pixels with the window system's, which isn't Slint's when SLINT_SCALE_FACTOR sets it, and the
/// popup then opened half as wide from its second time on (under Xvfb at 2).
fn set_quick_size(popup: &QuickWindow, height: f32) {
    let scale = popup.window().scale_factor();
    let size = slint::LogicalSize::new(QUICK_WIDTH, height).to_physical(scale);
    popup.window().set_size(size);
}

/// See `fit_quick`: moves the popup by what its height changed, when it sits on a bar at the
/// bottom.
fn keep_quick_bottom(old: f32, new: f32) -> Option<()> {
    let h = lituus_hypr::Hyprland::from_env().ok()?;
    let popup = h.clients().ok()?.into_iter().find(|c| c.title == QUICK_TITLE && c.class == APP_ID)?;
    let monitor = h.monitors().ok()?.into_iter().find(|m| m.id == popup.monitor)?;
    let place = lituus_hypr::QuickPlace { reserved: monitor.reserved, gap: quick_gap(&h) };
    let (_, height) = monitor.logical_size();
    let dy = place.shift_after_resize(popup.at[1] - monitor.y, old.round() as i32, new.round() as i32, height);
    if dy != 0 {
        let lua = lituus_hypr::reads_lua(h.version().ok().as_ref(), &lituus_hypr::config_dir());
        h.move_window_by(&format!("title:^({QUICK_TITLE})$"), 0, dy, lua).ok()?;
    }
    Some(())
}

/// Opens the quick popup on `page` ("overview", or a page as `lituus --quick wifi` names it), or
/// closes it if it's open on that page; open on another, it goes there.
fn toggle_quick(window: &MainWindow, page: &'static str) {
    let made = QUICK.with(|q| q.borrow().is_some());
    if !made {
        let Ok(popup) = QuickWindow::new() else { return };
        // Bound once: set again on every render, an app's row could miss its change (rows.rs).
        popup.set_apps(sound::quick_model());
        let main = window.as_weak();
        let on = move |event: tray::Event| {
            let main = main.clone();
            move || {
                if let Some(window) = main.upgrade() {
                    on_tray(&window, event.clone());
                }
            }
        };
        popup.on_wifi_switched({
            let main = window.as_weak();
            move || {
                if let Some(window) = main.upgrade() {
                    let on = APP.with(|app| app.borrow().quick.wifi_on);
                    on_tray(&window, tray::Event::SetWifi(!on));
                }
            }
        });
        popup.on_rescan({
            let main = window.as_weak();
            move || {
                update(&main, |app| {
                    if let Some(command) = app.snapshot.as_ref().and_then(view::rescan) {
                        send(app, command);
                    }
                })
            }
        });
        popup.on_row_button({
            let main = window.as_weak();
            move |id| {
                let Some(window) = main.upgrade() else { return };
                if let Some(device) = id.strip_prefix("bt:") {
                    // A Bluetooth device: connect or disconnect it.
                    let device = device.to_owned();
                    update(&main, |app| {
                        app.bt.selected = Some(device);
                        bluetooth::activate(&mut app.bt);
                    });
                } else if id.starts_with("wifi:")
                    && APP.with(|app| app.borrow().quick.networks.iter().any(|n| n.id == id.as_str() && n.active))
                {
                    // The connected network: Disconnect, as in its details; Cancel while it
                    // connects.
                    update(&main, |app| act_on(app, &id, "disconnect"));
                } else if id.starts_with("wifi:") {
                    // A new secured network: its password, asked in its row (D-107). Anything
                    // else connects as the tray's menu does (WPA Enterprise opens Lituus).
                    let mut asked = false;
                    update(&main, |app| {
                        if let Some(Some(view::Intent::Join(target))) =
                            app.snapshot.as_ref().map(|snap| view::intent(snap, &id, "connect"))
                        {
                            drop_quick_password(app);
                            app.quick_password = Some(QuickPassword {
                                row: id.to_string(),
                                target: Some(target),
                                prompt: None,
                                wrong: false,
                            });
                            asked = true;
                        }
                    });
                    if !asked {
                        on_tray(&window, tray::Event::Connect(id.to_string()));
                        update(&main, |app| app.quick_joined = Some(id.to_string()));
                    } else {
                        QUICK.with(|q| {
                            if let Some(p) = q.borrow().as_ref() {
                                p.set_password("".into());
                            }
                        });
                    }
                } else {
                    // A VPN: connect, disconnect, or cancel its sign-in.
                    on_tray(&window, tray::Event::Toggle(id.into()));
                }
            }
        });
        popup.on_row_opened({
            let main = window.as_weak();
            move |id| {
                let Some(window) = main.upgrade() else { return };
                hide_quick();
                update(&main, |app| {
                    if let Some(device) = id.strip_prefix("bt:") {
                        go(app, "bluetooth");
                        app.bt.selected = Some(device.to_owned());
                    } else {
                        go(app, if id.starts_with("wifi:") { "wifi" } else { "vpn" });
                        app.ui.selected = Some(id.to_string());
                    }
                });
                show(&window);
            }
        });
        popup.on_bt_switched({
            let main = window.as_weak();
            move || {
                if let Some(window) = main.upgrade() {
                    bluetooth::act(&window, "power", "");
                }
            }
        });
        popup.on_volume_moved({
            let main = window.as_weak();
            move |v| {
                update(&main, |app| {
                    sound::act(&mut app.sound, "out-volume", "", v);
                })
            }
        });
        popup.on_mute_clicked({
            let main = window.as_weak();
            move || {
                update(&main, |app| {
                    sound::act(&mut app.sound, "out-mute", "", 0.0);
                })
            }
        });
        popup.on_app_volume_moved({
            let main = window.as_weak();
            move |id, v| {
                update(&main, |app| {
                    sound::act(&mut app.sound, "app-volume", &id, v);
                })
            }
        });
        popup.on_app_mute_clicked({
            let main = window.as_weak();
            move |id| {
                update(&main, |app| {
                    sound::act(&mut app.sound, "app-mute", &id, 0.0);
                })
            }
        });
        popup.on_apps_more_clicked({
            let main = window.as_weak();
            move || {
                let Some(window) = main.upgrade() else { return };
                hide_quick();
                window.invoke_navigate("sound".into());
                // The first view, where the apps are.
                window.set_sound_tab(0);
                show(&window);
            }
        });
        popup.on_tile_switched({
            let main = window.as_weak();
            move |id| {
                let Some(window) = main.upgrade() else { return };
                match id.as_str() {
                    "wifi" => {
                        let on = APP.with(|app| app.borrow().quick.wifi_on);
                        on_tray(&window, tray::Event::SetWifi(!on));
                    }
                    "bluetooth" => bluetooth::act(&window, "power", ""),
                    // The VPNs that are on go off; with none on, the one used last connects.
                    "vpn" => {
                        let (off, connect) = APP.with(|app| quick::vpn_tile(&app.borrow().quick));
                        for id in off.into_iter().chain(connect) {
                            on_tray(&window, tray::Event::Toggle(id));
                        }
                    }
                    "night" => {
                        let w = main.clone();
                        update(&main, |app| night::act(&w, &mut app.night, "switch", 0.0, ""));
                    }
                    "microphone" => update(&main, |app| {
                        sound::act(&mut app.sound, "in-mute", "", 0.0);
                    }),
                    "airplane" => {
                        let on = APP.with(|app| app.borrow().quick.airplane);
                        on_tray(&window, tray::Event::SetAirplane(!on));
                    }
                    _ => {}
                }
            }
        });
        popup.on_fit_changed(|| {
            // A row that opens animates its height: one resize once it's open, not one a frame.
            QUICK_FIT.with(|timer| {
                timer.start(slint::TimerMode::SingleShot, Duration::from_millis(80), || {
                    QUICK.with(|q| {
                        if let Some(popup) = q.borrow().as_ref() {
                            fit_quick(popup);
                        }
                    });
                });
            });
        });
        popup.on_page_shown({
            let main = window.as_weak();
            move |page| {
                update(&main, |app| {
                    // The password asked in a row goes with the Wi-Fi page.
                    drop_quick_password(app);
                    if page == "wifi"
                        && let Some(command) = app.snapshot.as_ref().and_then(view::rescan)
                    {
                        send(app, command);
                    }
                });
                QUICK.with(|q| {
                    if let Some(popup) = q.borrow().as_ref() {
                        fit_quick(popup);
                    }
                });
            }
        });
        popup.on_password_accepted({
            let main = window.as_weak();
            move |row| {
                let password =
                    QUICK.with(|q| q.borrow().as_ref().map(|p| p.get_password().to_string())).unwrap_or_default();
                update(&main, |app| quick_password_entered(app, &row, password));
                QUICK.with(|q| {
                    if let Some(p) = q.borrow().as_ref() {
                        p.set_password("".into());
                    }
                });
            }
        });
        popup.on_password_cancelled({
            let main = window.as_weak();
            move || update(&main, drop_quick_password)
        });
        popup.on_output_picked({
            let main = window.as_weak();
            move |id| {
                update(&main, |app| {
                    sound::act(&mut app.sound, "default-sink", "", id.parse::<f32>().unwrap_or(-1.0));
                })
            }
        });
        popup.on_input_picked({
            let main = window.as_weak();
            move |id| {
                update(&main, |app| {
                    sound::act(&mut app.sound, "default-source", "", id.parse::<f32>().unwrap_or(-1.0));
                })
            }
        });
        popup.on_mic_volume_moved({
            let main = window.as_weak();
            move |v| {
                update(&main, |app| {
                    sound::act(&mut app.sound, "in-volume", "", v);
                })
            }
        });
        popup.on_mic_mute_clicked({
            let main = window.as_weak();
            move || {
                update(&main, |app| {
                    sound::act(&mut app.sound, "in-mute", "", 0.0);
                })
            }
        });
        // A page's footer, and Pair a device…: Lituus on that page (Bluetooth's looks for
        // devices to pair as it opens).
        let open_page = |main: slint::Weak<MainWindow>| {
            move |page: slint::SharedString| {
                let Some(window) = main.upgrade() else { return };
                hide_quick();
                window.invoke_navigate(page);
                show(&window);
            }
        };
        popup.on_settings_page(open_page(window.as_weak()));
        let pair = open_page(window.as_weak());
        popup.on_pair_clicked(move || pair("bluetooth".into()));
        popup.on_open_main(on(tray::Event::Open));
        popup.on_open_settings(on(tray::Event::Settings));
        popup.on_dismissed(hide_quick);
        QUICK.with(|q| *q.borrow_mut() = Some(popup));
        APP.with(|app| app.borrow_mut().quick_new = true);
        apply_theme(window);
        render(window);
    }
    let Some(popup) = QUICK.with(|q| q.borrow().as_ref().map(|p| p.clone_strong())) else { return };
    if popup.window().is_visible() {
        if page != "overview" && popup.get_page() != page {
            popup.invoke_open(page.into());
        } else {
            hide_quick();
        }
        return;
    }
    // The window rule that puts it under the tray icon has to be there before it opens.
    let room = place_quick().unwrap_or(QUICK_ROOM);
    *QUICK_ROOM_NOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = room;
    update(&window.as_weak(), |app| {
        drop_quick_password(app);
        app.quick_joined = None;
    });
    popup.set_page(page.into());
    popup.set_pointer_was_in(false);
    let _ = popup.show();
    // As tall as what it shows, so it scrolls only when the screen is too short for it. Measured
    // once shown, since Slint makes the rows of its lists as it shows it, and set before it
    // draws its first frame.
    let height = quick_height(popup.get_fit_height(), room);
    set_quick_size(&popup, height);
    // A fresh list to pick from.
    update(&window.as_weak(), |app| {
        if let Some(command) = app.snapshot.as_ref().and_then(view::rescan) {
            send(app, command);
        }
    });
}

/// The quick popup's password, typed in `row`: a new network joins with it (kept "for me only",
/// as the password dialog does by default), or NetworkManager gets it for the one it asked for.
fn quick_password_entered(app: &mut App, row: &str, password: String) {
    let Some(asked) = app.quick_password.take() else { return };
    if asked.row != row {
        app.quick_password = Some(asked);
        return;
    }
    if let Some(prompt) = asked.prompt {
        let _ = prompt.reply.send(Some(password));
    } else if let Some(target) = asked.target {
        let join = lituus_nm::WifiJoin {
            ssid: target.ssid.clone(),
            uuid: secrets::new_uuid(),
            security: Some((target.key_mgmt, password)),
            storage: lituus_nm::Storage::Agent,
            owner: secrets::username(),
            autoconnect: true,
            hidden: false,
        };
        app.attempt = Some((row.to_owned(), target.name.clone()));
        app.ui.failed = None;
        send(app, view::Command::Join { device: target.device, access_point: Some(target.access_point), join });
    }
    app.quick_joined = Some(row.to_owned());
}

/// The row whose password NetworkManager asks for again, if the popup connected it and is open:
/// it's asked there, not in Lituus's window.
fn quick_prompt_row(app: &App, prompt: &secrets::Prompt) -> Option<String> {
    let row = app.quick_joined.as_ref()?;
    if !QUICK.with(|q| q.borrow().as_ref().is_some_and(|p| p.window().is_visible())) {
        return None;
    }
    let network = app.quick.networks.iter().find(|n| &n.id == row)?;
    let ssid = app.snapshot.as_ref()?.connections.iter().find(|c| c.path == prompt.connection_path)?.wifi_ssid()?;
    (String::from_utf8_lossy(ssid) == network.name).then(|| row.clone())
}

/// The quick popup's window title (quick.slint), which its window rule matches.
const QUICK_TITLE: &str = "Lituus quick";

/// The quick popup's width (quick.slint's preferred width).
const QUICK_WIDTH: f32 = 380.0;

/// The most height the quick popup takes where Lituus can't ask the desktop how much there is
/// (anything but Hyprland): a 1080p screen at 125 %, less a bar.
const QUICK_ROOM: f32 = 800.0;

/// The least room: the popup always has this much, whatever the screen says.
const QUICK_LEAST: f32 = 300.0;

/// The popup's height: its page's (`fit`), within the screen's free height (`room`). A short page
/// gets its own height; QUICK_LEAST is a floor for the room only, or a page shorter than it (the
/// Microphone page with one input) had an empty band above its footer.
fn quick_height(fit: f32, room: f32) -> f32 {
    fit.min(room.max(QUICK_LEAST))
}

/// The popup's window rule as Hyprland has it now: set again only when it changes, and after
/// Hyprland reloads its config, which drops the rules set live.
static QUICK_RULE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Sets the window rule that opens the quick popup under the tray icon, next to the bar, or in
/// the corner by it (Hyprland 0.55 and later, with a Lua config; with hyprland.conf the rules in
/// the guide place it). The rule works out the place itself as the window opens; it gets the
/// space bars keep free on the focused monitor, where the popup opens, and Hyprland's gap.
///
/// Returns the height the popup has there, between the bars (on Hyprland, with either config).
fn place_quick() -> Option<f32> {
    let h = lituus_hypr::Hyprland::from_env().ok()?;
    let monitor = h.monitors().ok()?.into_iter().find(|m| m.focused)?;
    let place = lituus_hypr::QuickPlace { reserved: monitor.reserved, gap: quick_gap(&h) };
    if lituus_hypr::reads_lua(h.version().ok().as_ref(), &lituus_hypr::config_dir()) {
        let rule = place.lua_rule(&format!("^({})$", APP_ID.replace('.', "\\.")), &format!("^({QUICK_TITLE})$"));
        let mut set = QUICK_RULE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if set.as_deref() != Some(rule.as_str()) && h.eval(&rule).is_ok() {
            *set = Some(rule);
        }
    }
    let (_, height) = monitor.logical_size();
    (height > 0).then(|| place.free_height(height) as f32)
}

/// Hyprland's gap to the monitor's edges (its outer gaps), which the popup keeps too.
fn quick_gap(h: &lituus_hypr::Hyprland) -> i32 {
    let gap = match h.option("general:gaps_out") {
        Ok(Some(lituus_hypr::Value::Text(t))) => lituus_hypr::gap_from_gaps_out(&t),
        Ok(Some(lituus_hypr::Value::Number(n))) => lituus_hypr::gap_from_gaps_out(&n.to_string()),
        _ => None,
    };
    gap.unwrap_or(10)
}

/// Another window took the focus: the quick popup closes, as a menu does when you click past
/// it. Only once the pointer has been over it, though: Hyprland's focus follows the mouse, and
/// on the way from the bar, or from wherever the pointer was when a key opened it, the pointer
/// may cross a window.
fn quick_focus_moved() {
    if QUICK.with(|q| q.borrow().as_ref().is_some_and(|p| p.window().is_visible() && p.get_pointer_was_in())) {
        hide_quick();
    }
}

/// The tray and the popup show what changed.
fn render_quick(app: &mut App, airplane: bool) {
    let mut q = quick::build(app.snapshot.as_ref(), airplane, &app.signing_in);
    // While the popup is open, its networks stay in their places: opening it starts a scan.
    if QUICK.with(|popup| popup.borrow().as_ref().is_some_and(|p| p.window().is_visible())) {
        quick::keep_order(&mut q.networks, &app.quick.networks);
    }
    let bt = bluetooth::quick(&app.bt);
    let sound = sound::quick(&app.sound);
    let night = night::quick(&app.night);
    let asked = app.quick_password.as_ref().map(|p| (p.row.clone(), p.wrong));
    let failed = app.ui.failed.clone();
    if q == app.quick
        && bt == app.quick_bt
        && sound == app.quick_sound
        && night == app.quick_night
        && asked == app.quick_asked
        && !std::mem::take(&mut app.quick_new)
    {
        return;
    }
    if let Some(tray) = &app.tray {
        tray.show(q.clone());
    }
    QUICK.with(|popup| {
        let Some(popup) = popup.borrow().as_ref().map(|p| p.as_weak()) else { return };
        let Some(popup) = popup.upgrade() else { return };
        // The one quick action on a row: connect it, or disconnect it once it's on.
        let button = |active: bool| if active { "Disconnect" } else { "Connect" };
        let mic = sound.as_ref().and_then(|s| s.mic);
        popup.set_tiles(model(
            quick::tiles(&q, &bt, &night, mic.map(|(_, muted)| muted))
                .into_iter()
                .map(|t| QuickTile {
                    id: t.id.into(),
                    name: t.name.into(),
                    line: t.line.into(),
                    icon: t.icon.into(),
                    on: t.on,
                    page: t.page.into(),
                })
                .collect(),
        ));
        popup.set_wifi_available(q.wifi_available);
        popup.set_wifi_on(q.wifi_on);
        popup.set_wifi_status(q.status.strip_prefix("Wi-Fi: ").unwrap_or(&q.status).into());
        popup.set_networks(model(
            q.networks
                .iter()
                .take(quick::NETWORKS)
                .map(|n| {
                    // The last attempt failed on it: says why, in red.
                    let why = failed.as_ref().filter(|(row, _)| *row == n.id).map(|(_, why)| why.clone());
                    QuickRow {
                        id: n.id.as_str().into(),
                        name: n.name.as_str().into(),
                        meta: why.clone().unwrap_or_else(|| n.meta.clone()).into(),
                        icon: "bars".into(),
                        bars: n.bars.into(),
                        active: n.active && !n.connecting,
                        busy: n.connecting,
                        failed: why.is_some(),
                        button: if n.connecting { "Cancel".into() } else { button(n.active).into() },
                    }
                })
                .collect(),
        ));
        popup.set_vpns(model(
            q.vpns
                .iter()
                .map(|v| {
                    let signing_in = v.id.strip_prefix("conn:").is_some_and(|u| app.signing_in.iter().any(|s| s == u));
                    let busy = signing_in || (v.on && !v.connected);
                    QuickRow {
                        id: v.id.as_str().into(),
                        name: v.name.as_str().into(),
                        meta: v.meta.as_str().into(),
                        icon: "vpn".into(),
                        active: v.connected,
                        busy,
                        button: if busy { "Cancel".into() } else { button(v.on).into() },
                        ..QuickRow::default()
                    }
                })
                .collect(),
        ));
        popup.set_bt_on(bt.0 == Some(true));
        let device = |d: &bluetooth::QuickDevice| QuickRow {
            id: d.id.as_str().into(),
            name: d.name.as_str().into(),
            meta: d.meta.as_str().into(),
            icon: d.icon.into(),
            active: d.connected && !d.busy,
            busy: d.busy,
            button: if d.busy { "".into() } else { button(d.connected).into() },
            ..QuickRow::default()
        };
        popup.set_devices_connected(model(bt.1.iter().filter(|d| d.connected).map(device).collect()));
        popup.set_devices_paired(model(bt.1.iter().filter(|d| !d.connected).map(device).collect()));
        popup.set_sound_available(sound.is_some());
        if let Some(sound) = &sound {
            let rows = |list: &[sound::QuickDevice]| {
                model(
                    list.iter()
                        .map(|d| QuickOutput {
                            id: d.id.as_str().into(),
                            name: d.name.as_str().into(),
                            meta: d.meta.as_str().into(),
                            icon: d.icon.into(),
                            selected: d.selected,
                        })
                        .collect(),
                )
            };
            popup.set_volume(sound.volume);
            popup.set_muted(sound.muted);
            popup.set_volume_max(sound.max);
            popup.set_sound_line(sound.line.as_str().into());
            popup.set_outputs(rows(&sound.outputs));
            sound::show_quick(&sound.apps);
            popup.set_apps_more(sound.more as i32);
            popup.set_inputs(rows(&sound.inputs));
        }
        let (level, muted) = mic.unwrap_or_default();
        popup.set_mic_volume(level);
        popup.set_mic_muted(muted);
        popup.set_password_row(asked.as_ref().map(|(row, _)| row.as_str()).unwrap_or_default().into());
        popup.set_password_wrong(asked.as_ref().is_some_and(|(_, wrong)| *wrong));
        // A page with nothing behind it any more (no sound server, the Bluetooth adapter gone)
        // goes back to the overview, after this render, since going back renders again. VPN and
        // Microphone say there's none instead, and Wi-Fi that there's no adapter.
        let page = popup.get_page();
        let gone = match page.as_str() {
            "sound" => sound.is_none(),
            "bluetooth" => bt.0.is_none(),
            _ => false,
        };
        if gone {
            let weak = popup.as_weak();
            slint::Timer::single_shot(Duration::ZERO, move || {
                if let Some(popup) = weak.upgrade() {
                    popup.invoke_back();
                }
            });
        }
    });
    app.quick_night = night;
    app.quick = q;
    app.quick_bt = bt;
    app.quick_sound = sound;
    app.quick_asked = asked;
}

/// A dialog's FocusTrap asks for Tab (or Shift+Tab) to be pressed again once it has moved the
/// focus to its other end, which sends it round to the first (or last) control. Slint can't press
/// keys itself, and it's done after the key that got there, not inside its handling.
fn connect_focus(window: &MainWindow) {
    use slint::platform::{Key, WindowEvent};
    use std::{cell::Cell, rc::Rc};
    let weak = window.as_weak();
    let stepping = Rc::new(Cell::new(false));
    window.global::<Focus>().on_step(move |forward| {
        // A card with nothing to focus would send it round for ever.
        if stepping.get() {
            return;
        }
        let (weak, stepping) = (weak.clone(), stepping.clone());
        slint::Timer::single_shot(Duration::ZERO, move || {
            let Some(window) = weak.upgrade() else { return };
            let key = slint::SharedString::from(if forward { Key::Tab } else { Key::Backtab });
            stepping.set(true);
            window.window().dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
            window.window().dispatch_event(WindowEvent::KeyReleased { text: key });
            stepping.set(false);
        });
    });
}

fn connect_callbacks(window: &MainWindow) {
    let weak = window.as_weak();
    window.on_navigate(move |id| {
        if let Some(section) = settings_section(&id) {
            open_settings(&weak, section);
            return;
        }
        update(&weak, |app| {
            let before = app.ui.page;
            // Going to a page leaves Settings (from Ctrl K over it, say).
            app.settings_open = false;
            go(app, &id);
            // The message was about what was done there; it doesn't follow to the next page.
            if before != app.ui.page {
                app.message = None;
                app.message_title.clear();
                app.retry = None;
            }
            // Revert is for the page just used: leaving it keeps the change.
            if before != app.ui.page && matches!(before, view::Page::Keyboard | view::Page::Mouse) {
                input::left(&mut app.input);
            }
        });
        // Devices come and go without Hyprland saying so: read them again.
        if APP.with(|app| matches!(app.borrow().ui.page, view::Page::Keyboard | view::Page::Mouse)) {
            input::refresh(&weak);
        }
        // The config may have changed since.
        if APP.with(|app| app.borrow().ui.page == view::Page::Shortcuts) {
            shortcuts::refresh(&weak);
        }
        if APP.with(|app| app.borrow().ui.page == view::Page::System) {
            system::refresh(&weak);
        }
        // Apps and their files may have changed since.
        if APP.with(|app| app.borrow().ui.page == view::Page::DefaultApps) {
            defaultapps::open(&weak);
        }
        if APP.with(|app| app.borrow().ui.page == view::Page::Apps) {
            apps::open(&weak);
        }
        // The folder's pictures may have changed, and the program.
        if APP.with(|app| app.borrow().ui.page == view::Page::Wallpaper) {
            let w = weak.clone();
            update(&weak, |app| wallpaper::open(&w, &mut app.wallpapers));
        }
    });
    let weak = window.as_weak();
    window.on_nav_fold(move |id| {
        update(&weak, |app| match app.nav_folded.iter().position(|f| *f == id.as_str()) {
            Some(i) => _ = app.nav_folded.remove(i),
            None => app.nav_folded.push(id.into()),
        })
    });
    let weak = window.as_weak();
    window.on_select(move |id| update(&weak, |app| app.ui.selected = Some(id.to_string())));
    let weak = window.as_weak();
    window.on_search(move |text| {
        update(&weak, |app| {
            app.ui.search = text.to_string();
            app.ui.selected = None;
        });
    });
    let weak = window.as_weak();
    window.on_move_selection(move |delta| {
        update(&weak, |app| {
            match app.ui.page {
                view::Page::Bluetooth => return bluetooth::move_selection(&mut app.bt, delta),
                view::Page::Keyboard => return input::move_layout_selection(&mut app.input, delta),
                view::Page::Mouse => return input::move_selection(&mut app.input, delta),
                view::Page::Printers => return printers::move_selection(&mut app.printers, delta),
                view::Page::Apps => return apps::move_selection(&mut app.apps, delta),
                view::Page::Shortcuts | view::Page::Wallpaper | view::Page::DefaultApps | view::Page::System => return,
                _ => {}
            }
            let ids = &app.row_ids;
            if ids.is_empty() {
                return;
            }
            let next = match app.ui.selected.as_ref().and_then(|s| ids.iter().position(|id| id == s)) {
                Some(current) => (current as i64 + i64::from(delta)).clamp(0, ids.len() as i64 - 1) as usize,
                // Nothing in the list is picked (the network picked is out of range): the top.
                None => 0,
            };
            app.ui.selected = Some(ids[next].clone());
        });
    });
    let weak = window.as_weak();
    window.on_action(move |id| update(&weak, |app| act(app, &id)));
    let weak = window.as_weak();
    window.on_activate_selected(move || {
        update(&weak, |app| match app.ui.page {
            view::Page::Bluetooth => bluetooth::activate(&mut app.bt),
            view::Page::Keyboard
            | view::Page::Mouse
            | view::Page::Shortcuts
            | view::Page::Wallpaper
            | view::Page::Apps
            | view::Page::DefaultApps
            | view::Page::System => {}
            _ => act(app, "connect"),
        })
    });
    let weak = window.as_weak();
    window.on_bt_act(move |verb, argument| {
        if let Some(window) = weak.upgrade() {
            bluetooth::act(&window, &verb, &argument);
        }
    });
    let weak = window.as_weak();
    window.on_toggle(move |id| {
        update(&weak, |app| {
            let command = match (&app.snapshot, &app.ui.selected) {
                (Some(snap), Some(selected)) => view::toggle_command(snap, selected, &id),
                _ => None,
            };
            if let Some(command) = command {
                send(app, command);
            }
        })
    });
    let weak = window.as_weak();
    window.on_metered_chosen(move |choice| {
        update(&weak, |app| {
            let command = match (&app.snapshot, &app.ui.selected) {
                (Some(snap), Some(selected)) => view::metered_command(snap, selected, choice),
                _ => None,
            };
            if let Some(command) = command {
                send(app, command);
            }
        })
    });
    editing::connect(window);
    let weak = window.as_weak();
    window.on_option_toggled(move |id| {
        if id == "login" {
            login::toggle(&weak);
            return;
        }
        update(&weak, |app| {
            let s = &mut app.settings;
            let (table, key, on) = match id.as_str() {
                "tray" => ("tray", "enabled", &mut s.tray),
                "keep_running" => ("tray", "keep_running", &mut s.keep_running),
                _ => ("notifications", "enabled", &mut s.notifications),
            };
            *on = !*on;
            // The file watcher starts or stops the tray once it sees the change; one that couldn't
            // be saved goes back, so the switch says what's saved.
            if let Err(error) = config::set(&config::path(), table, key, *on) {
                *on = !*on;
                app.message_title.clear();
                app.message = Some((format!("Couldn't save the setting: {error}."), "danger"));
            }
        })
    });
    let weak = window.as_weak();
    window.on_settings_closed(move || update(&weak, |app| app.settings_open = false));
    window.on_settings_link(|what| match what.as_str() {
        // config.toml, or its folder before anything was saved.
        "config" => {
            let path = config::path();
            let target = if path.exists() {
                path.clone()
            } else {
                path.parent().map(std::path::Path::to_path_buf).unwrap_or(path)
            };
            open_externally(target.as_os_str());
        }
        _ => open_externally(GUIDE.as_ref()),
    });
    let weak = window.as_weak();
    window.on_files_act(move |verb| {
        let always = weak.upgrade().is_some_and(|w| w.get_files_always());
        update(&weak, |app| match verb.as_str() {
            "cancel" => app.files.send(files::Command::Cancel),
            "hide" => {
                if app.files.sending.as_ref().is_some_and(|s| !s.running()) {
                    app.files.sending = None;
                } else {
                    app.files.hidden = true;
                }
            }
            "accept" | "decline" => app.files.send(files::Command::Answer { accept: verb == "accept", always }),
            _ => {}
        })
    });
    let weak = window.as_weak();
    window.on_displays_act(move |verb, arg, value| {
        let w = weak.clone();
        update(&weak, |app| {
            if let Some(confirm) = displays::act(&w, &mut app.displays, &verb, &arg, value) {
                app.confirm = Some(confirm);
            }
        })
    });
    let weak = window.as_weak();
    window.on_displays_drop(move |i, x, y| {
        update(&weak, |app| displays::drop(&mut app.displays, i.max(0) as usize, x, y))
    });
    // Asked on every move of a drag: it only reads.
    window.on_displays_snap(|i, x, y, threshold, free| {
        APP.with(|app| match app.try_borrow() {
            Ok(app) => displays::snap(&app.displays, i.max(0) as usize, x, y, threshold, free),
            Err(_) => DragSnap { x, y, ..DragSnap::default() },
        })
    });
    let weak = window.as_weak();
    window.on_input_act(move |verb, arg, value| {
        let w = weak.clone();
        update(&weak, |app| input::act(&w, &mut app.input, &verb, &arg, value))
    });
    let weak = window.as_weak();
    window.on_system_copied(move || system::copied(&weak));
    let weak = window.as_weak();
    window.on_system_act(move |verb, arg| system::act(&weak, &verb, &arg));
    let weak = window.as_weak();
    window.on_apps_act(move |verb, arg| {
        let w = weak.clone();
        update(&weak, |app| {
            if verb == "remove" {
                if let Some((title, text, id)) = apps::remove_question(&app.apps) {
                    app.confirm = Some(Confirm {
                        title,
                        text,
                        button: "Remove".into(),
                        destructive: true,
                        then: Confirmed::App(id),
                    });
                }
            } else {
                apps::act(&w, &mut app.apps, &verb, &arg);
            }
        })
    });
    let weak = window.as_weak();
    window.on_default_apps_act(move |verb, arg| {
        let w = weak.clone();
        update(&weak, |app| defaultapps::act(&w, &mut app.default_apps, &verb, &arg))
    });
    let weak = window.as_weak();
    window.on_update_command(move |key, command| {
        let command = command.trim().to_owned();
        let default = APP.with(|app| {
            let app = app.borrow();
            let m = lituus_system::updates::Manager::from_key(&key);
            app.system.updates.found.iter().flatten().find(|f| Some(f.manager) == m).map(|f| f.default_command.clone())
        });
        // Empty or the default: the key goes, so a later default applies.
        let result = if command.is_empty() || Some(&command) == default.as_ref() {
            config::unset(&config::path(), "updates", &key)
        } else {
            config::set(&config::path(), "updates", &key, command.as_str())
        };
        update(&weak, |app| {
            if command.is_empty() || Some(&command) == default.as_ref() {
                app.system.commands.remove(key.as_str());
            } else {
                app.system.commands.insert(key.to_string(), command.clone());
            }
            if let Err(error) = result {
                app.message = Some((format!("Couldn't save the update command: {error}."), "danger"));
            }
        });
    });
    let weak = window.as_weak();
    window.on_wallpaper_act(move |verb, arg, value| {
        let w = weak.clone();
        update(&weak, |app| wallpaper::act(&w, &mut app.wallpapers, &verb, &arg, value))
    });
    let weak = window.as_weak();
    window.on_shortcuts_act(move |verb, arg| {
        let w = weak.clone();
        // One of Lituus's keys: changed on the page that sets it (D-115), "page:accessibility:0";
        // Accessibility's switch works here too (S-417).
        if let Some(target) = arg.strip_prefix("page:") {
            let (page, key) = target.split_once(':').unwrap_or((target, ""));
            return match (verb.as_str(), key.parse::<usize>()) {
                ("open", _) => update(&weak, |app| go(app, page)),
                ("toggle", Ok(k)) => update(&weak, |app| {
                    if app.access.loaded {
                        accessibility::act(&w, &mut app.access, "key", k as f32);
                        app.shortcuts.access_off = app.access.choices.keys.map(|on| !on);
                    }
                }),
                _ => {}
            };
        }
        update(&weak, |app| shortcuts::act(&w, &mut app.shortcuts, &verb, &arg))
    });
    let weak = window.as_weak();
    window.on_power_act(move |verb, value| {
        let w = weak.clone();
        update(&weak, |app| power::act(Some(&w), &mut app.power, &verb, value))
    });
    let weak = window.as_weak();
    window.on_night_act(move |verb, value, text| {
        let w = weak.clone();
        update(&weak, |app| night::act(&w, &mut app.night, &verb, value, &text))
    });
    let weak = window.as_weak();
    window.on_appearance_act(move |verb, value| {
        let w = weak.clone();
        update(&weak, |app| appearance::act(&w, &mut app.appearance, &verb, value))
    });
    let weak = window.as_weak();
    window.on_printers_act(move |verb, value, text| {
        update(&weak, |app| {
            if verb == "remove" {
                if let Some((title, text, name)) = printers::remove_question(&app.printers) {
                    app.confirm = Some(Confirm {
                        title,
                        text,
                        button: "Remove".into(),
                        destructive: true,
                        then: Confirmed::Printer(name),
                    });
                }
            } else {
                printers::act(&mut app.printers, &verb, value, &text);
            }
        })
    });
    let weak = window.as_weak();
    window.on_date_act(move |verb, value, text| {
        let w = weak.clone();
        update(&weak, |app| datetime::act(&w, &mut app.date, &verb, value, &text))
    });
    let weak = window.as_weak();
    window.on_access_act(move |verb, value| {
        let w = weak.clone();
        update(&weak, |app| {
            // The cursor size is Appearance's: changed there, the same on both pages.
            if verb == "cursor-size" {
                appearance::act(&w, &mut app.appearance, "cursor-size", value as i32);
            } else {
                accessibility::act(&w, &mut app.access, &verb, value);
            }
        })
    });
    let weak = window.as_weak();
    window.on_sound_act(move |verb, id, value| {
        update(&weak, |app| {
            if let Some((table, key, on)) = sound::act(&mut app.sound, &verb, &id, value)
                && let Err(error) = config::set(&config::path(), table, key, on)
            {
                // Overamplify is the one saved: back as it was.
                app.sound.overamplify = !on;
                app.message_title.clear();
                app.message = Some((format!("Couldn't save the setting: {error}."), "danger"));
            }
        })
    });
    let weak = window.as_weak();
    window.on_ap_act(move |what, i| {
        update(&weak, |app| {
            let i = i.max(0) as usize;
            let before = (app.follow_wallpaper, app.palette, app.builtin, app.mode, app.gradient);
            let saved = match what.as_str() {
                "follow" => {
                    app.follow_wallpaper = !app.follow_wallpaper;
                    app.palette = app.wallpaper.filter(|_| app.follow_wallpaper);
                    config::set(&config::path(), "theme", "follow_wallpaper", app.follow_wallpaper)
                }
                "theme" => {
                    app.builtin = config::Builtin::ALL[i.min(config::Builtin::ALL.len() - 1)];
                    config::set(&config::path(), "theme", "builtin", app.builtin.key())
                }
                "mode" => {
                    app.mode = config::Mode::ALL[i.min(2)];
                    config::set(&config::path(), "theme", "mode", app.mode.key())
                }
                _ => {
                    app.gradient = !app.gradient;
                    config::set(&config::path(), "theme", "gradient", app.gradient)
                }
            };
            if let Err(error) = saved {
                // The look stays as saved.
                (app.follow_wallpaper, app.palette, app.builtin, app.mode, app.gradient) = before;
                app.message_title.clear();
                app.message = Some((format!("Couldn't save the setting: {error}."), "danger"));
            }
        });
        if let Some(window) = weak.upgrade() {
            apply_theme(&window);
        }
    });
    let weak = window.as_weak();
    window.on_add_clicked(move || update(&weak, |app| app.add_open = true));
    let weak = window.as_weak();
    window.on_share_closed(move || update(&weak, |app| app.share = None));
    let weak = window.as_weak();
    window.on_hotspot_edited(move || update(&weak, |_| {}));
    let weak = window.as_weak();
    window.on_hotspot_new_password(move || {
        let Some(window) = weak.upgrade() else { return };
        window.set_hotspot_password(hotspot::new_password().unwrap_or_default().into());
        update(&weak, |_| {});
    });
    let weak = window.as_weak();
    window.on_hotspot_toggled(move || {
        let Some(window) = weak.upgrade() else { return };
        let (ssid, password, band) = (
            window.get_hotspot_ssid().trim().to_owned(),
            window.get_hotspot_password().to_string(),
            window.get_hotspot_band(),
        );
        update(&weak, |app| {
            let Some(h) = app.snapshot.as_ref().map(view::hotspot_view) else { return };
            if let Some(active) = h.active {
                return send(app, view::Command::StopHotspot { active });
            }
            let Some(device) = h.device else { return };
            if hotspot::invalid(&ssid, &password, h.connection.is_some()) != (false, false) {
                app.message_title.clear();
                app.retry = None;
                app.message = Some((
                    "The hotspot needs a name (1 to 32 bytes) and a password of 8 to 63 characters.".into(),
                    "danger",
                ));
                return;
            }
            send(
                app,
                view::Command::StartHotspot {
                    connection: h.connection,
                    device,
                    ssid,
                    password,
                    band: band.max(0) as usize,
                },
            );
        })
    });
    let weak = window.as_weak();
    window.on_empty_action_clicked(move || {
        update(&weak, |app| match app.ui.page {
            view::Page::Vpn => send(app, view::Command::ImportFile),
            // Wi-Fi is off because of airplane mode: end it, which turns Wi-Fi back on.
            view::Page::Wifi if app.ui.airplane => set_airplane(app, false),
            _ => {
                if let Some(command) = app.snapshot.as_ref().map(view::wifi_switch) {
                    send(app, command);
                }
            }
        })
    });
    let weak = window.as_weak();
    window.on_add_cancelled(move || update(&weak, |app| app.add_open = false));
    let weak = window.as_weak();
    window.on_add_chosen(move |kind| {
        update(&weak, |app| {
            app.add_open = false;
            let kind = match kind.as_str() {
                "wifi" => editor::Kind::Wifi,
                "wireguard" => editor::Kind::WireGuard,
                "openvpn" => editor::Kind::OpenVpn,
                "openconnect" => editor::Kind::OpenConnect,
                "vlan" => editor::Kind::Vlan,
                "bridge" => editor::Kind::Bridge,
                "bond" => editor::Kind::Bond,
                "import" => return send(app, view::Command::ImportFile),
                "hotspot" => return go(app, "hotspot"),
                _ => editor::Kind::Ethernet,
            };
            send(app, view::Command::OpenEditor { connection: None, new: Some(kind) });
        })
    });
    let weak = window.as_weak();
    window.on_hostname_clicked(move || {
        // The names as they are now, read when the dialog opens: the System page's aren't read yet
        // from Ctrl K or with F2 while the page loads, or are old (renamed elsewhere since), and
        // Save writes both.
        let weak = weak.clone();
        std::thread::spawn(move || {
            let (pretty, network) = system::names(std::path::Path::new("/"));
            let w = weak.clone();
            let _ = weak.upgrade_in_event_loop(move |window| {
                let from_nm =
                    APP.with(|app| app.borrow().snapshot.as_ref().map(|s| s.hostname.clone()).unwrap_or_default());
                let (name, network, chosen) = hostnamed::rename_fields(&pretty, &network, &from_nm);
                window.set_hostname_name_input(name.into());
                window.set_hostname_input(network.into());
                update(&w, |app| {
                    app.hostname_open = true;
                    app.hostname_error.clear();
                    app.hostname_saving = false;
                    app.hostname_failure.clear();
                    app.hostname_edited = chosen;
                });
            });
        });
    });
    let weak = window.as_weak();
    window.on_hostname_name_edited(move |name| {
        let Some(window) = weak.upgrade() else { return };
        if !APP.with(|app| app.borrow().hostname_edited) {
            window.set_hostname_input(hostnamed::network_name(&name).into());
        }
        update(&weak, |app| app.hostname_error.clear());
    });
    let weak = window.as_weak();
    window.on_hostname_network_edited(move || {
        update(&weak, |app| {
            app.hostname_edited = true;
            app.hostname_error.clear();
        })
    });
    let weak = window.as_weak();
    window.on_hostname_cancelled(move || {
        update(&weak, |app| {
            app.hostname_open = false;
            app.hostname_saving = false;
        })
    });
    let weak = window.as_weak();
    window.on_hostname_save(move || {
        let Some(window) = weak.upgrade() else { return };
        let network = window.get_hostname_input().trim().to_owned();
        let name = window.get_hostname_name_input().trim().to_owned();
        update(&weak, |app| match hostnamed::network_name_problem(&network) {
            Some(problem) => app.hostname_error = problem.into(),
            None => {
                app.hostname_saving = true;
                app.hostname_failure.clear();
                send(app, view::Command::SaveNames { name, network });
            }
        });
    });
    let weak = window.as_weak();
    window.on_wifi_switched(move || {
        update(&weak, |app| {
            if let Some(command) = app.snapshot.as_ref().map(view::wifi_switch) {
                send(app, command);
            }
        })
    });
    let weak = window.as_weak();
    window.on_rescan(move || {
        update(&weak, |app| {
            if let Some(command) = app.snapshot.as_ref().and_then(view::rescan) {
                send(app, command);
            }
        })
    });
    let weak = window.as_weak();
    window.on_dismiss_message(move || update(&weak, |app| app.message = None));
    let weak = window.as_weak();
    window.on_confirm_accepted(move || {
        update(&weak, |app| match app.confirm.take().map(|c| c.then) {
            Some(Confirmed::Network(command)) => send(app, command),
            Some(Confirmed::Bluetooth(command)) => {
                // A forgotten device's files are asked about again (the Fable review's S1-1).
                if let bluetooth::Command::Forget { device, .. } = &command
                    && let Some(d) = app.bt.snapshot.as_ref().and_then(|s| s.device(device))
                {
                    files::forget(&app.files, &d.address);
                }
                app.bt.send(command)
            }
            Some(Confirmed::Displays(verb, name)) => displays::confirmed(&mut app.displays, verb, &name),
            Some(Confirmed::Printer(name)) => printers::remove(&mut app.printers, name),
            Some(Confirmed::App(id)) => apps::act(&weak, &mut app.apps, "fix", &format!("{id}\u{1f}remove")),
            None => {}
        })
    });
    let weak = window.as_weak();
    window.on_confirm_cancelled(move || update(&weak, |app| app.confirm = None));
    let weak = window.as_weak();
    window.on_message_action_clicked(move || {
        update(&weak, |app| {
            if let Some(command) = app.retry.take() {
                app.ui.failed = None;
                send(app, command);
            }
        })
    });
    let weak = window.as_weak();
    window.on_bottom_clicked(move || {
        update(&weak, |app| match app.ui.page {
            view::Page::Wifi => {
                if let Some(device) = app.snapshot.as_ref().and_then(view::hidden_network_device) {
                    open_dialog(app, Dialog::Hidden { device });
                }
            }
            view::Page::Wired => {
                send(app, view::Command::OpenEditor { connection: None, new: Some(editor::Kind::Ethernet) })
            }
            _ => send(app, view::Command::ImportFile),
        })
    });
    let weak = window.as_weak();
    window.on_airplane_toggled(move || update(&weak, |app| set_airplane(app, !app.quick.airplane)));
    window.on_join_check(|mode, name, security, password| {
        let password_ok = |index| key_mgmt_at(index).is_some_and(|k| k.accepts(&password));
        if mode == "hidden" {
            !name.is_empty() && name.len() <= 32 && (security == 0 || password_ok(security))
        } else {
            password_ok(security)
        }
    });
    let weak = window.as_weak();
    window.on_join_accepted(move || {
        let Some(window) = weak.upgrade() else { return };
        let fields = (
            window.get_join_name().to_string(),
            window.get_join_security(),
            window.get_join_password().to_string(),
            window.get_join_storage(),
            window.get_join_autoconnect(),
        );
        update(&weak, |app| accept_dialog(app, fields));
    });
    let weak = window.as_weak();
    window.on_join_cancelled(move || {
        update(&weak, |app| {
            if let Some(Dialog::Prompt(prompt)) = app.dialog.take() {
                let _ = prompt.reply.send(None);
            }
            next_prompt(app);
        })
    });
}

/// Goes to a page (a sidebar item's id); Network and Input open their sub-page used last.
/// Settings' sections, as navigation ids name them: "settings/updates".
const SETTINGS_SECTIONS: [&str; 5] = ["general", "appearance", "updates", "passwords", "about"];

/// The section a navigation id opens Settings at: "settings" (General) or "settings/updates".
/// `None` for a page.
fn settings_section(id: &str) -> Option<&'static str> {
    let rest = id.strip_prefix("settings")?;
    if rest.is_empty() {
        return Some("general");
    }
    let section = rest.strip_prefix('/')?;
    SETTINGS_SECTIONS.iter().copied().find(|s| *s == section)
}

/// Opens Settings over the page, at `section` (D-102).
fn open_settings(weak: &slint::Weak<MainWindow>, section: &str) {
    if let Some(window) = weak.upgrade() {
        window.set_settings_section(section.into());
    }
    update(weak, |app| app.settings_open = true);
    login::refresh(weak);
    // Updates lists the package managers' commands: found once.
    if APP.with(|app| app.borrow().system.updates.found.is_none()) {
        system::check(weak);
    }
}

/// The website, which About opens.
const GUIDE: &str = "https://lituus.app/";

/// Opens a file or a link with what the desktop picks for it (xdg-open, the OpenURI portal in a
/// Flatpak), without waiting for it.
fn open_externally(target: &std::ffi::OsStr) {
    use std::process::{Command, Stdio};
    match Command::new("xdg-open").arg(target).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
    {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(error) => eprintln!("lituus: couldn't run xdg-open: {error}"),
    }
}

fn go(app: &mut App, id: &str) {
    if !can_open(app, id) {
        return;
    }
    let id = match (id, app.input_page) {
        ("input", Some(page)) => page.id(),
        _ => id,
    };
    match view::navigate(&mut app.ui, &mut app.net_page, id) {
        Some(view::Page::Hotspot) => open_hotspot(app),
        Some(page @ (view::Page::Keyboard | view::Page::Mouse | view::Page::Shortcuts)) => app.input_page = Some(page),
        Some(view::Page::Power) => power::read_files(&mut app.power, &config::load(&config::path())),
        Some(view::Page::Appearance) => app.appearance.reread = true,
        Some(view::Page::DateLanguage) => app.date.reread = true,
        Some(view::Page::Printers) => app.printers.reread = true,
        // Its Cursor size is Appearance's: the look is read again too, not left as it was when
        // Lituus started (R7-1).
        Some(view::Page::Accessibility) => {
            app.access.reread = true;
            app.appearance.reread = true;
        }
        Some(view::Page::NightLight) => night::read(&mut app.night, &config::load(&config::path()).night_light),
        _ => {}
    }
}

/// The hotspot page opens with its saved settings (the hotspot that's on, if one is), or with
/// the hostname and a new password.
fn open_hotspot(app: &mut App) {
    let Some(snap) = &app.snapshot else { return };
    match view::hotspot_view(snap).connection {
        Some(connection) => send(app, view::Command::LoadHotspot { connection }),
        None => app.hotspot_fields = Some((snap.hostname.clone(), hotspot::new_password().unwrap_or_default(), 0)),
    }
}

fn render_hotspot(window: &MainWindow, app: &mut App, view: Option<&view::HotspotView>) {
    let Some(h) = view else { return };
    window.set_hotspot_available(h.device.is_some());
    window.set_hotspot_on(h.active.is_some());
    window.set_hotspot_warning(h.warning.as_str().into());
    if let Some((ssid, password, band)) = app.hotspot_fields.take() {
        window.set_hotspot_ssid(ssid.into());
        window.set_hotspot_password(password.into());
        window.set_hotspot_band(band as i32);
    }
    // Marked as they're typed, not only when the switch refuses them.
    let (ssid, password) =
        hotspot::invalid(&window.get_hotspot_ssid(), &window.get_hotspot_password(), h.connection.is_some());
    window.set_hotspot_ssid_invalid(ssid);
    window.set_hotspot_password_invalid(password);
    // No code without the password (one that couldn't be read): nothing could join with it.
    let password = window.get_hotspot_password();
    let text = if password.is_empty() {
        String::new()
    } else {
        qr::wifi_text(&window.get_hotspot_ssid(), Some(&password), false, false)
    };
    if text != app.hotspot_qr {
        let image = if text.is_empty() { Some(slint::Image::default()) } else { qr::image(&text, 8) };
        if let Some(image) = image {
            window.set_hotspot_qr(image);
            app.hotspot_qr = text;
        }
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let clients = if h.active.is_some() { hotspot::clients(&h.interface) } else { Vec::new() };
    window.set_hotspot_clients(model(
        clients
            .into_iter()
            .map(|c| HostRow {
                name: c.name.into(),
                address: c.address.into(),
                // dnsmasq hands out leases for an hour; what's left of it says how long ago.
                since: match (3600 + now).saturating_sub(c.expires) / 60 {
                    0 => "just now".into(),
                    m => format!("{m} min").into(),
                },
            })
            .collect(),
    ));
}

fn open_dialog(app: &mut App, dialog: Dialog) {
    if let Some(Dialog::Prompt(prompt)) = app.dialog.take() {
        // A request from NetworkManager isn't dropped for a dialog the user opened.
        app.prompts.push_front(prompt);
    }
    app.dialog = Some(dialog);
    app.reset_dialog = true;
}

/// Shows the next waiting request from NetworkManager, if any.
fn next_prompt(app: &mut App) {
    if app.dialog.is_none()
        && let Some(prompt) = app.prompts.pop_front()
    {
        app.dialog = Some(Dialog::Prompt(prompt));
        app.reset_dialog = true;
    }
}

/// Connect in the password dialog, with its (name, security, password, storage, autoconnect).
fn accept_dialog(app: &mut App, (name, security, password, storage, autoconnect): (String, i32, String, i32, bool)) {
    let storage = match storage {
        1 => lituus_nm::Storage::System,
        2 => lituus_nm::Storage::Ask,
        _ => lituus_nm::Storage::Agent,
    };
    // "All users" connections are everyone's; the others belong to this user.
    let owner = if storage == lituus_nm::Storage::System { None } else { secrets::username() };
    match app.dialog.take() {
        Some(Dialog::Join(target)) => {
            let join = lituus_nm::WifiJoin {
                ssid: target.ssid.clone(),
                uuid: secrets::new_uuid(),
                security: Some((target.key_mgmt, password)),
                storage,
                owner,
                autoconnect,
                hidden: false,
            };
            app.attempt = app.ui.selected.clone().map(|row| (row, target.name.clone()));
            send(app, view::Command::Join { device: target.device, access_point: Some(target.access_point), join });
        }
        Some(Dialog::Hidden { device }) => {
            let join = lituus_nm::WifiJoin {
                ssid: name.clone().into_bytes(),
                uuid: secrets::new_uuid(),
                security: key_mgmt_at(security).map(|k| (k, password)),
                storage,
                owner,
                autoconnect,
                hidden: true,
            };
            app.attempt = Some((String::new(), name));
            send(app, view::Command::Join { device, access_point: None, join });
        }
        Some(Dialog::Prompt(prompt)) => {
            let _ = prompt.reply.send(Some(password));
        }
        None => {}
    }
    next_prompt(app);
}

/// A details button (or Enter, for "connect") on the selected row.
fn act(app: &mut App, action: &str) {
    if let Some(selected) = app.ui.selected.clone() {
        act_on(app, &selected, action);
    }
}

/// `act` on row `selected`, which needn't be on the page shown (the quick popup's rows).
fn act_on(app: &mut App, selected: &str, action: &str) {
    let Some(snapshot) = app.snapshot.as_ref() else { return };
    // Its sign-in window is open: Enter, the popup and the tray don't open a second one.
    if action == "connect"
        && selected.strip_prefix("conn:").is_some_and(|uuid| app.signing_in.iter().any(|u| u == uuid))
    {
        return;
    }
    let name = view::row_name(snapshot, selected);
    match view::intent(snapshot, selected, action) {
        Some(view::Intent::Run(command)) => {
            if matches!(command, view::Command::Activate { .. } | view::Command::ConnectOpen { .. }) {
                app.attempt = name.map(|n| (selected.to_owned(), n));
                app.ui.failed = None;
            }
            send(app, command)
        }
        Some(view::Intent::Join(target)) => open_dialog(app, Dialog::Join(target)),
        Some(view::Intent::Confirm { title, text, button, command }) => {
            app.confirm = Some(Confirm { title, text, button, destructive: true, then: Confirmed::Network(command) });
        }
        None => {}
    }
}

/// hostnamed's answer to Save in the rename dialog: the dialog closes when the names are saved
/// and says why when they aren't. Closed meanwhile, the page says it.
fn names_saved(app: &mut App, result: Result<(), String>) {
    let waiting = std::mem::take(&mut app.hostname_saving) && app.hostname_open;
    match result {
        Ok(()) => app.hostname_open &= !waiting,
        Err(e) if waiting => app.hostname_failure = e,
        Err(e) => {
            app.message_title = "Couldn't rename the computer".into();
            app.message = Some((e, "danger"));
        }
    }
}

fn send(app: &mut App, command: view::Command) {
    app.message = None;
    app.message_title.clear();
    app.retry = None;
    if let Some(commands) = &app.commands {
        let _ = commands.send(command);
    }
}

/// Airplane mode on or off: NetworkManager switches Wi-Fi and mobile broadband, the Bluetooth
/// thread the adapters.
fn set_airplane(app: &mut App, on: bool) {
    let change = airplane::switch(&mut app.airplane, on, app.snapshot.as_ref(), app.bt.snapshot.as_ref());
    send(app, view::Command::SetAirplane { on, wifi: change.wifi, wwan: change.wwan });
    for (adapter, on) in change.bluetooth {
        app.bt.send(bluetooth::Command::Power { adapter, on });
    }
}

/// Changes the state, then shows it.
fn update(weak: &slint::Weak<MainWindow>, change: impl FnOnce(&mut App)) {
    APP.with(|app| change(&mut app.borrow_mut()));
    if let Some(window) = weak.upgrade() {
        render(&window);
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

impl Hint {
    /// A key in the bar at the bottom ("↵") and what it does there ("Connect").
    pub fn new(key: &str, label: &str) -> Self {
        Hint { key: key.into(), label: label.into() }
    }
}

/// Reads the monitors again whenever Hyprland says one came or went; when Hyprland isn't there,
/// looks again now and then.
fn spawn_hyprland_watcher(weak: slint::Weak<MainWindow>) {
    std::thread::spawn(move || {
        loop {
            if let Ok(h) = lituus_hypr::Hyprland::from_env() {
                // `activewindow>>class,title` for the quick popup.
                let popup = format!("{APP_ID},{QUICK_TITLE}");
                let _ = h.events(|name, data| {
                    match name {
                        "monitoraddedv2" | "monitorremovedv2" => displays::hotplugged(&weak),
                        // Another window took the focus.
                        "activewindow" if data != popup => {
                            let _ = slint::invoke_from_event_loop(quick_focus_moved);
                        }
                        "configreloaded" => {
                            // The quick popup's rule went with the rest: it's set again when the
                            // popup next opens.
                            *QUICK_RULE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                            displays::refresh(&weak);
                            input::refresh(&weak);
                            shortcuts::refresh(&weak);
                        }
                        // A keyboard switched layouts (Super+Space, say).
                        "activelayout" => input::refresh(&weak),
                        _ => {}
                    }
                    true
                });
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
}

/// Settings' Appearance section, and the colours in use under its title.
fn render_appearance(window: &MainWindow, app: &App) {
    let in_use = app.palette.is_some();
    let dark = app.mode.dark(window.get_prefers_dark());
    window.set_ap_follow(app.follow_wallpaper);
    window.set_ap_follow_available(app.wallpaper.is_some());
    window.set_ap_wallpaper_in_use(in_use);
    let colours = if in_use {
        "your wallpaper's, made by matugen".to_owned()
    } else {
        let auto = if app.mode == config::Mode::Auto { " as the desktop prefers" } else { "" };
        format!("{}, {}{auto}", app.builtin.label(), if dark { "dark" } else { "light" })
    };
    window.set_ap_theme_text(format!("Lituus's own colours: {colours}").into());
    window.set_ap_swatches(model(
        config::Builtin::ALL
            .iter()
            .map(|&b| {
                let p = theme::Palette::builtin(b, dark);
                ThemeSwatch {
                    name: b.label().into(),
                    bg: color(p.bg),
                    side: color(p.panel),
                    accent: color(p.accent),
                    selected: b == app.builtin,
                }
            })
            .collect(),
    ));
    let statuses: Vec<theme::SourceStatus> = app.wallpaper.map(theme::SourceStatus::Used).into_iter().collect();
    window.set_ap_note(theme::builtin_note(app.follow_wallpaper, &statuses).into());
    window.set_ap_mode(config::Mode::ALL.iter().position(|m| *m == app.mode).unwrap_or(0) as i32);
    window.set_ap_gradient(app.gradient);
}

/// The phones NetworkManager can use the internet of, by Bluetooth address, for the Bluetooth
/// page.
fn tether_offers(snapshot: Option<&lituus_nm::Snapshot>) -> std::collections::HashMap<String, bluetooth::Tether> {
    let Some(snap) = snapshot else { return Default::default() };
    snap.devices
        .iter()
        .filter(|d| d.kind == lituus_nm::DeviceKind::Bluetooth)
        .map(|d| {
            let address = d.hw_address.to_ascii_uppercase();
            let connection = snap
                .connections
                .iter()
                .find(|c| matches!(&c.kind, lituus_nm::ConnectionKind::Bluetooth { address: a } if a.eq_ignore_ascii_case(&address)));
            let active = d.active_connection.clone().filter(|a| {
                snap.active_connection(a).is_some_and(|a| a.state != lituus_nm::ActiveState::Deactivated)
            });
            let ip = d.ip4.as_ref().and_then(|ip| ip.addresses.first()).map(|(a, _)| a.clone());
            let connecting = active.as_deref().and_then(|a| snap.active_connection(a)).is_some_and(|a| a.state != lituus_nm::ActiveState::Activated);
            let metered = connection.and_then(|c| c.metered).unwrap_or(true);
            let mut status = vec![if connecting { "Connecting…".to_owned() } else { "Connected".to_owned() }];
            status.extend(ip);
            if metered {
                status.push("metered".to_owned());
            }
            let tether = bluetooth::Tether {
                device: d.path.clone(),
                connection: connection.map(|c| c.path.clone()),
                active,
                status: status.join(" · "),
            };
            (address, tether)
        })
        .collect()
}

/// The sidebar's pages; Network's statuses are filled in from the view.
fn nav_entries(app: &App) -> Vec<nav::Entry> {
    let (keyboard, mouse) = input::status(&app.input);
    let mut entries = vec![
        nav::Entry {
            id: "network",
            label: "Network",
            icon: "wifi",
            group: "CONNECTIONS",
            keywords: "internet networkmanager saved connections hostname",
            status: String::new(),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "wifi",
            label: "Wi-Fi",
            icon: "wifi",
            group: "CONNECTIONS",
            keywords: "wi-fi wifi wireless wlan networks hidden enterprise eduroam saved",
            status: String::new(),
            parent: Some("network"),
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "wired",
            label: "Wired",
            icon: "wired",
            group: "CONNECTIONS",
            keywords: "ethernet cable lan bridge bond vlan virtual interfaces profiles",
            status: String::new(),
            parent: Some("network"),
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "vpn",
            label: "VPN",
            icon: "vpn",
            group: "CONNECTIONS",
            keywords: "wireguard openvpn openconnect tunnel import",
            status: String::new(),
            parent: Some("network"),
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "hotspot",
            label: "Hotspot",
            icon: "hotspot",
            group: "CONNECTIONS",
            keywords: "tethering share access point",
            status: String::new(),
            parent: Some("network"),
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "bluetooth",
            label: "Bluetooth",
            icon: "bluetooth",
            group: "CONNECTIONS",
            keywords: "pair pairing headphones headset keyboard mouse speaker devices visible discoverable pairable adapter",
            status: bluetooth::nav(&app.bt, false).sub.to_string(),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "displays",
            label: "Displays",
            icon: "monitor",
            group: "DEVICES",
            keywords: "monitors screens resolution refresh rate scale hdr vrr rotation mirror hyprland layout",
            status: displays::status(&app.displays),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "sound",
            label: "Sound",
            icon: "volume",
            group: "DEVICES",
            keywords: "audio volume speakers headphones microphone input output pipewire mute apps",
            status: sound::status(&app.sound),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "input",
            label: "Input",
            icon: "keyboard",
            group: "DEVICES",
            keywords: "keyboard mouse touchpad trackpad pointer devices",
            status: keyboard.clone(),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "keyboard",
            label: "Keyboard",
            icon: "keyboard",
            group: "DEVICES",
            keywords: "keyboard layout layouts language switch xkb repeat delay rate caps lock compose num lock numlock \
                       typing keys dvorak qwertz azerty",
            status: keyboard,
            parent: Some("input"),
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "mouse",
            label: "Mouse & touchpad",
            icon: "mouse",
            group: "DEVICES",
            keywords: "mouse mice touchpad trackpad trackpoint pointer speed sensitivity acceleration natural scrolling \
                       scroll speed left-handed tap to click disable while typing clickfinger",
            status: mouse,
            parent: Some("input"),
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "shortcuts",
            label: "Shortcuts",
            icon: "keyboard",
            group: "DEVICES",
            keywords: "shortcuts shortcut keybinds keybind binds bind hotkeys hotkey keys super workspace launch",
            status: shortcuts::status(&app.shortcuts),
            parent: Some("input"),
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "power",
            label: "Power",
            icon: "power",
            group: "DEVICES",
            keywords: "power battery profile performance balanced power saver idle sleep suspend lock screen hypridle \
                       hyprlock lid laptop power button charge limit upower",
            status: power::status(&app.power),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "printers",
            label: "Printers",
            icon: "printer",
            group: "DEVICES",
            keywords: "printer printers print printing queue jobs cups paper a4 letter two-sided duplex colour color \
                       greyscale quality test page driverless airprint ipp default printer",
            status: printers::status(&app.printers),
            parent: None,
            off: "",
            warn: printers::paused(&app.printers),
        },
        nav::Entry {
            id: "appearance",
            label: "Appearance",
            icon: "palette",
            group: "DESKTOP",
            keywords: "appearance look style dark light theme gtk icons icon theme cursor cursor size fonts font \
                       monospace hyprcursor xcursor gsettings",
            status: appearance::status(&app.appearance),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "wallpaper",
            label: "Wallpaper",
            icon: "picture",
            group: "DESKTOP",
            keywords: "wallpaper wallpapers background backgrounds picture pictures awww swww hyprpaper slideshow",
            status: wallpaper::status(&app.wallpapers),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "night-light",
            label: "Night light",
            icon: "moon",
            group: "DESKTOP",
            keywords: "night light nightlight night mode blue light filter warm colour color temperature sunset sunrise \
                       hyprsunset redshift gammastep schedule",
            status: night::status(&app.night),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "apps",
            label: "Apps",
            icon: "app",
            group: "DESKTOP",
            keywords: "apps applications desktop files launcher menu rofi wofi fuzzel hide show rename icon command \
                       electron wayland appimage website web app menulibre",
            status: apps::status(&app.apps),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "default-apps",
            label: "Default apps",
            icon: "app",
            group: "DESKTOP",
            keywords: "default apps applications open with browser web email mail files file manager terminal text editor \
                       images pictures photos videos music pdf archives mime mimeapps xdg-open file types",
            status: defaultapps::status(&app.default_apps),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "system",
            label: "System",
            icon: "computer",
            group: "SYSTEM",
            keywords: "system about computer hostname name rename hardware processor cpu graphics gpu memory ram \
                       storage disk drive battery firmware bios kernel version os bug report",
            status: system::status(&app.system),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "date-language",
            label: "Date & language",
            icon: "globe",
            group: "SYSTEM",
            keywords: "date time clock time zone timezone ntp timesyncd automatic set the time language locale formats \
                       region regional number currency money 24 hour timedated localed locale.conf",
            status: datetime::status(&app.date),
            parent: None,
            off: "",
            warn: false,
        },
        nav::Entry {
            id: "accessibility",
            label: "Accessibility",
            icon: "access",
            group: "SYSTEM",
            keywords: "accessibility a11y text size larger text font size scaling high contrast reduce motion animations \
                       cursor size zoom magnifier screen reader orca blind vision",
            status: accessibility::status(&app.access),
            parent: None,
            off: "",
            warn: false,
        },
        // Lituus's own look is in Settings; "Appearance" is kept for the desktop's (GTK) later.
        nav::Entry {
            id: "settings",
            label: "Settings",
            icon: "settings",
            group: nav::LITUUS,
            keywords: "appearance theme colours colors dark light mode matugen wallpaper accent gradient tray \
                       notifications passwords keyring config",
            status: String::new(),
            parent: None,
            off: "",
            warn: false,
        },
    ];
    // The pages that need Hyprland are turned off while it isn't running (the owner, 2026-11-07:
    // "greyed out and can't be clicked in the first place", with a tooltip saying why).
    for e in &mut entries {
        let needs = match e.id {
            "displays" => app.displays.not_running,
            "input" | "keyboard" | "mouse" | "shortcuts" => app.input.not_running,
            _ => false,
        };
        if needs {
            e.off = NEEDS_HYPRLAND;
        }
    }
    entries
}

/// Why a page that needs Hyprland can't be opened.
const NEEDS_HYPRLAND: &str = "Needs Hyprland, which isn't running. This page opens once it is.";

/// Whether the sidebar item `id` can be opened now.
fn can_open(app: &App, id: &str) -> bool {
    nav_entries(app).iter().find(|e| e.id == id).is_none_or(|e| e.off.is_empty())
}

/// Shows the state. What doesn't depend on the window (the tray and the popup, Airplane mode,
/// what runs while a page is open) follows the state always; the window's own parts are built
/// only while it shows, and of the pages only the one that's open (`render_window`).
fn render(window: &MainWindow) {
    APP.with(|app| {
        let mut app = app.borrow_mut();
        let app = &mut *app;
        app.ui.signing_in = app.signing_in.clone();
        let airplane = airplane::follow(&mut app.airplane, app.snapshot.as_ref(), app.bt.snapshot.as_ref());
        app.ui.airplane = airplane;
        let page = open_page(window, app);
        // What runs only while its page is open: looking for Bluetooth devices, and reading CUPS
        // every few seconds. Behind a hidden window neither is (R3-1, R3-2).
        bluetooth::set_open(&mut app.bt, page == Some(view::Page::Bluetooth));
        printers::shown(&mut app.printers, page == Some(view::Page::Printers));
        // What files.rs has to tell goes in the Bluetooth page's message.
        if let Some(note) = app.files.note.take() {
            app.bt.message = Some(bluetooth::Message { title: String::new(), text: note, tone: "info", retry: None });
        }
        app.bt.tether = tether_offers(app.snapshot.as_ref());
        if let Some(snap) = &app.snapshot {
            app.system.hostname = snap.hostname.clone();
            app.system.nm_version = snap.version.clone();
        }
        // Reads a page asked for when it was opened.
        if std::mem::take(&mut app.appearance.reread) {
            appearance::spawn(window.as_weak());
        }
        if std::mem::take(&mut app.date.reread) {
            datetime::spawn(window.as_weak());
        }
        if std::mem::take(&mut app.printers.reread) {
            printers::read(&app.printers, true);
        }
        if std::mem::take(&mut app.access.reread) {
            accessibility::spawn(window.as_weak());
        }
        let counted = match page {
            Some(page) => render_window(window, app, page),
            None => None,
        };
        // NetworkManager counts the traffic of the device whose details are on screen, and of no
        // other (see `follow_traffic`).
        if let Some(traffic) = &app.traffic {
            traffic.send_if_modified(|device| {
                let changed = *device != counted;
                *device = counted;
                changed
            });
        }
        render_quick(app, airplane);
    });
}

/// The page that's open in a window that shows; `None` while the window is hidden (closed to
/// the tray, or started in the background).
fn open_page(window: &MainWindow, app: &App) -> Option<view::Page> {
    window.window().is_visible().then_some(app.ui.page)
}

/// The window, while it shows: the sidebar, the header, the dialogs, and the open page only.
/// Every event renders, and every page's view used to be built and handed to Slint each time,
/// whichever page was open, and behind a hidden window too (R3-1). A hidden window is built when
/// it's shown again (see `show`). Returns the device whose traffic is on screen.
fn render_window(window: &MainWindow, app: &mut App, page: view::Page) -> Option<String> {
    use view::Page;
    let v = view::build(app.snapshot.as_ref(), app.error.as_ref(), &app.ui);
    let mut entries = nav_entries(app);
    let statuses = [&v.net_status, &v.net_items.wifi, &v.net_items.wired, &v.net_items.vpn, &v.net_items.hotspot];
    for (entry, status) in entries.iter_mut().zip(statuses) {
        entry.status = status.clone();
    }
    window.set_nav_groups(model(nav::groups(&entries, "", page.id(), &app.nav_folded)));
    window.set_page(page.id().into());
    window.set_page_title(v.page_title.as_str().into());
    window.set_banner(v.banner.as_str().into());
    window.set_hostname(v.hostname.as_str().into());
    // The shell's dialogs and messages, over whichever page is open.
    window.set_share_open(app.share.is_some());
    if let Some((title, password, text)) = &app.share {
        window.set_share_title(title.into());
        window.set_share_password(password.into());
        if let Some(image) = qr::image(text, 8) {
            window.set_share_qr(image);
        }
    }
    let (message, tone) = app.message.clone().unwrap_or_default();
    window.set_message(message.into());
    window.set_message_tone(if tone.is_empty() { "info".into() } else { tone.into() });
    window.set_confirm_open(app.confirm.is_some());
    if let Some(confirm) = &app.confirm {
        window.set_confirm_title(confirm.title.as_str().into());
        window.set_confirm_text(confirm.text.as_str().into());
        window.set_confirm_button(confirm.button.as_str().into());
        window.set_confirm_destructive(confirm.destructive);
    }
    window.set_message_title(if app.message.is_some() { app.message_title.as_str().into() } else { "".into() });
    window.set_message_action(if app.retry.is_some() { "Try again".into() } else { "".into() });
    window.set_airplane(app.ui.airplane);
    window.set_keyring_label(
        match app.keyring {
            Some("KWallet") => "Kept in KWallet",
            Some(_) => "Kept in your keyring (Secret Service)",
            None => "No keyring found, so NetworkManager keeps them, readable by administrators",
        }
        .into(),
    );
    render_dialog(window, app);
    editing::render(window, app);
    window.set_add_open(app.add_open);
    window.set_hostname_open(app.hostname_open);
    window.set_hostname_error(app.hostname_error.as_str().into());
    window.set_hostname_failure(app.hostname_failure.as_str().into());
    window.set_hostname_saving(app.hostname_saving);
    // Pairing a device and a file a device sends are asked about over whichever page is open.
    bluetooth::render_dialogs(window, &mut app.bt);
    files::render(window, &app.files);
    // The device whose details are on screen, before `v` goes to the Network page.
    let counted = app.snapshot.as_ref().zip(v.selected.as_deref()).and_then(|(snap, id)| traffic_device(snap, id));
    // A selection that went away (a profile forgotten) doesn't stick; a network the last scan
    // didn't find stays picked (see view::build). Off the Network pages there's none.
    app.row_ids = v.row_ids.clone();
    app.ui.selected = v.selected.clone();
    // Wallpaper drops its thumbnails when it's left (not when the window is hidden: they're
    // shown again as they were).
    if page != Page::Wallpaper {
        wallpaper::left(window);
    }
    // The open page.
    let keys = match page {
        Page::Wifi | Page::Wired | Page::Vpn | Page::Hotspot => {
            let keys = view::keys(&v);
            render_network(window, app, v);
            keys
        }
        Page::Bluetooth => {
            bluetooth::render(window, app);
            bluetooth::keys(&app.bt)
        }
        Page::Sound => {
            sound::render(window, &app.sound);
            Vec::new()
        }
        Page::Power => {
            power::render(window, &app.power);
            Vec::new()
        }
        Page::Appearance => {
            appearance::render(window, &app.appearance);
            Vec::new()
        }
        Page::NightLight => {
            night::render(window, &app.night);
            Vec::new()
        }
        Page::DateLanguage => {
            datetime::render(window, &app.date);
            Vec::new()
        }
        Page::Printers => {
            printers::render(window, &app.printers);
            Vec::new()
        }
        Page::Accessibility => {
            accessibility::render(window, &app.access, &app.appearance);
            Vec::new()
        }
        Page::Displays => {
            displays::render(window, &app.displays);
            Vec::new()
        }
        Page::Keyboard => {
            input::render_keyboard(window, &mut app.input);
            input::keyboard_keys(&app.input)
        }
        Page::Mouse => {
            input::render_mouse(window, &mut app.input, app.bt.snapshot.as_ref());
            input::mouse_keys(&app.input)
        }
        Page::Shortcuts => {
            app.shortcuts.access_off =
                if app.access.loaded { app.access.choices.keys.map(|on| !on) } else { [false; 3] };
            shortcuts::render(window, &app.shortcuts);
            shortcuts::keys(&app.shortcuts)
        }
        Page::Wallpaper => {
            wallpaper::render(window, &app.wallpapers);
            wallpaper::keys(&app.wallpapers)
        }
        Page::System => {
            system::render(window, &app.system);
            vec![Hint::new("F2", "Rename…")]
        }
        Page::DefaultApps => {
            defaultapps::render(window, &mut app.default_apps);
            Vec::new()
        }
        Page::Apps => {
            apps::render(window, &mut app.apps);
            Vec::new()
        }
    };
    // Settings, a dialog over the page (D-102).
    window.set_settings_open(app.settings_open);
    if app.settings_open {
        render_settings(window, app);
    }
    // The keys that work on this page now, after the page worked out its lists.
    let mut hints = vec![Hint::new("Ctrl K", "Find a setting"), Hint::new("F6", "Sidebar or page")];
    hints.extend(keys);
    window.set_hints(model(hints));
    let (palette, palette_rows) = palette::view(app);
    window.set_palette_view(palette);
    PALETTE_ROWS.with(|l| rows::show(l, palette_rows));
    counted
}

/// Network's pages: Wi-Fi, Wired, VPN and Hotspot.
fn render_network(window: &MainWindow, app: &mut App, v: view::View) {
    window.set_net_sub(v.net_hero.sub.as_str().into());
    window.set_count(v.count.as_str().into());
    window.set_net_hero(HeroInfo {
        icon: v.net_hero.icon.into(),
        name: v.net_hero.name.as_str().into(),
        meta: v.net_hero.meta.as_str().into(),
        tone: v.net_hero.tone.into(),
        detail: v.net_hero.detail.as_str().into(),
    });
    window.set_wifi_available(v.wifi_available);
    window.set_show_wifi_switch(v.show_wifi_switch);
    window.set_wifi_on(v.wifi_on);
    window.set_show_rescan(v.show_rescan);
    window.set_show_add(v.show_add);
    window.set_show_search(v.show_search);
    window.set_search_placeholder(v.search_placeholder.into());
    window.set_bottom_label(v.bottom_label.into());
    window.set_sections(model(v.sections));
    window.set_has_details(v.details.is_some());
    if let Some(details) = v.details {
        window.set_details(details);
    }
    let empty = v.empty.unwrap_or_default();
    window.set_empty_icon(empty.icon.into());
    window.set_empty_title(empty.title.into());
    window.set_empty_text(empty.text.into());
    window.set_empty_command(empty.command.into());
    window.set_empty_action(empty.action.into());
    window.set_empty_page(empty.page);
    render_hotspot(window, app, v.hotspot.as_ref());
}

/// Settings: the window's own options, the colours and the update commands.
fn render_settings(window: &MainWindow, app: &App) {
    window.set_login(login::view(&app.login));
    let tray_sub = match (app.settings.tray, app.tray.is_some()) {
        (true, false) => "Show Lituus in the system tray · no tray found: start a bar with one, such as Waybar",
        _ => "Show Lituus in the system tray",
    };
    window.set_options(model(vec![
        view::toggle("tray", "Tray icon", tray_sub, app.settings.tray),
        view::toggle(
            "keep_running",
            "Close to tray",
            "Closing the window keeps Lituus running in the tray",
            app.settings.keep_running,
        ),
        view::toggle(
            "notifications",
            "Notifications",
            "Connected, disconnected and failed",
            app.settings.notifications,
        ),
    ]));
    render_appearance(window, app);
    UPDATE_COMMANDS.with(|l| rows::show(l, system::command_rows(&app.system)));
    window.set_update_terminal(system::terminal_text(&app.system).into());
}

/// The command palette's callbacks. Its changes run through the pages' own handlers, outside
/// `update`: they update the state themselves.
fn connect_palette(window: &MainWindow) {
    let weak = window.as_weak();
    window.on_palette_open(move || {
        update(&weak, |app| palette::open(&mut app.command));
        if let Some(window) = weak.upgrade() {
            window.set_palette_query("".into());
        }
    });
    let weak = window.as_weak();
    window.on_palette_edited(move |text| update(&weak, |app| palette::edited(&mut app.command, &text)));
    let weak = window.as_weak();
    window.on_palette_key(move |key| {
        let effects = APP.with(|app| palette::key(&mut app.borrow_mut(), &key));
        run_palette(&weak, effects);
    });
    let weak = window.as_weak();
    window.on_palette_clicked(move |row| {
        let effects = APP.with(|app| palette::clicked(&mut app.borrow_mut(), row.max(0) as usize));
        run_palette(&weak, effects);
    });
    let weak = window.as_weak();
    window.on_palette_set(move |id, value| {
        let effects = APP.with(|app| palette::set(&mut app.borrow_mut(), &id, value));
        run_palette(&weak, effects);
    });
    let weak = window.as_weak();
    window.on_palette_closed(move || update(&weak, |app| palette::close(&mut app.command)));
}

fn run_palette(weak: &slint::Weak<MainWindow>, effects: Vec<palette::Effect>) {
    use palette::Effect;
    // The palette's own change first (closed, a row stepped into).
    update(weak, |_| {});
    let Some(window) = weak.upgrade() else { return };
    for effect in effects {
        match effect {
            Effect::Navigate(id) => window.invoke_navigate(id.into()),
            Effect::Wifi => window.invoke_wifi_switched(),
            Effect::Airplane => window.invoke_airplane_toggled(),
            Effect::Bt(verb, arg) => window.invoke_bt_act(verb.into(), arg.into()),
            Effect::Sound(verb, value) => window.invoke_sound_act(verb.into(), "".into(), value),
            Effect::Input(verb, arg, value) => window.invoke_input_act(verb.into(), arg.into(), value),
            Effect::Appearance(verb, index) => window.invoke_ap_act(verb.into(), index),
            Effect::Option(id) => window.invoke_option_toggled(id.into()),
            Effect::Wallpaper(verb) => window.invoke_wallpaper_act(verb.into(), "".into(), 0.0),
            Effect::System(verb) => window.invoke_system_act(verb.into(), "".into()),
            Effect::Shortcuts(verb) => window.invoke_shortcuts_act(verb.into(), "".into()),
            Effect::Apps(verb) => window.invoke_apps_act(verb.into(), "".into()),
            Effect::Hostname => window.invoke_hostname_clicked(),
            Effect::Copy(text) => window.invoke_copy_text(text.into()),
            // As the page's button does, from wherever the window is.
            Effect::Net { id, verb } => update(weak, |app| {
                let before = app.ui.selected.replace(id);
                act(app, verb);
                app.ui.selected = before;
            }),
            Effect::Highlight(label) => {
                window.global::<Highlight>().set_label(label.into());
                let weak = weak.clone();
                slint::Timer::single_shot(Duration::from_millis(2500), move || {
                    if let Some(window) = weak.upgrade() {
                        window.global::<Highlight>().set_label("".into());
                    }
                });
            }
        }
    }
}

fn render_dialog(window: &MainWindow, app: &mut App) {
    window.set_join_open(app.dialog.is_some());
    let Some(dialog) = &app.dialog else { return };
    let (mode, title, subtitle, error, security) = match dialog {
        Dialog::Join(t) => {
            let subtitle = format!("{} · signal {} %", view::security_long(t.security), t.strength);
            ("new", format!("Connect to {}", t.name), subtitle, String::new(), security_index(t.key_mgmt))
        }
        Dialog::Hidden { .. } => (
            "hidden",
            "Connect to a hidden network".to_owned(),
            "The network doesn't broadcast its name, so type it exactly.".to_owned(),
            String::new(),
            1,
        ),
        Dialog::Prompt(p) => {
            let error =
                if p.retry { "The password was rejected. Check it and try again.".to_owned() } else { String::new() };
            ("prompt", p.title.clone(), p.subtitle.clone(), error, security_index(p.key_mgmt))
        }
    };
    window.set_join_mode(mode.into());
    window.set_join_title(title.into());
    window.set_join_subtitle(subtitle.into());
    window.set_join_error(error.into());
    window.set_join_securities(model(SECURITIES.iter().map(|&s| s.into()).collect()));
    window.set_join_password_hints(model(PASSWORD_HINTS.iter().map(|&s| s.into()).collect()));
    let keyring_hint = match app.keyring {
        Some(name) => format!("Kept in your {name}. No admin password needed."),
        None => "No keyring is running, so NetworkManager keeps it, readable by administrators. Only you can use the connection.".into(),
    };
    window.set_join_storage_hints(model(vec![
        keyring_hint.into(),
        "NetworkManager keeps it for everyone on this computer. Needs an admin password.".into(),
        "Not saved: you'll be asked each time you connect.".into(),
    ]));
    if std::mem::take(&mut app.reset_dialog) {
        window.set_join_name("".into());
        window.set_join_security(security);
        window.set_join_password("".into());
        window.set_join_storage(0);
        window.set_join_autoconnect(true);
    }
}

/// Watches NetworkManager on a tokio thread, hands every snapshot to the UI thread, runs the
/// UI's commands (reporting their failures back), answers the secret agent's requests, and has
/// the traffic of the device in `shown` counted.
fn spawn_network_manager(
    weak: slint::Weak<MainWindow>,
    mut commands: tokio::sync::mpsc::UnboundedReceiver<view::Command>,
    mut shown: tokio::sync::watch::Receiver<Option<String>>,
) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a tokio runtime");
        runtime.block_on(async move {
            let keyrings = secrets::Keyrings::default();
            let sign_ins = openconnect::SignIns::default();
            // The OpenConnect VPNs' settings paths, from the last snapshot.
            let mut oc_paths = Arc::new(std::collections::HashSet::new());
            let ui = AgentUi(weak.clone());
            // Which keyring there is: found beside NetworkManager, not before it, so a keyring that's
            // slow to start doesn't hold up the Network pages. One look at a time.
            let mut probe: Option<tokio::task::JoinHandle<()>> = None;
            loop {
                if probe.as_ref().is_none_or(|p| p.is_finished()) {
                    probe = Some(tokio::spawn(tell_keyring(weak.clone(), keyrings.clone())));
                }
                let result = async {
                    let client = lituus_nm::Client::system().await?;
                    let mut snapshots = Box::pin(client.watch().await?);
                    // Without the agent (NetworkManager refuses agents outside a login session),
                    // everything but the password dialog still works.
                    let mut agent = match client.register_agent(APP_ID).await {
                        Ok(agent) => Some(agent),
                        Err(error) => {
                            eprintln!("lituus: couldn't register the secret agent: {error}");
                            None
                        }
                    };
                    loop {
                        tokio::select! {
                            snapshot = snapshots.next() => match snapshot {
                                Some(snapshot) => {
                                    match &snapshot {
                                        Ok(snap) => {
                                            oc_paths = Arc::new(openconnect::paths(snap));
                                            let wanted = shown.borrow().clone();
                                            follow_traffic(&client, wanted, Some(snap)).await;
                                        }
                                        // Its devices went with it.
                                        Err(_) => set_counting(None),
                                    }
                                    deliver(&weak, snapshot)
                                }
                                None => break,
                            },
                            Ok(()) = shown.changed() => {
                                let wanted = shown.borrow_and_update().clone();
                                follow_traffic(&client, wanted, None).await;
                            }
                            Some(command) = commands.recv() => {
                                let (client, weak, keyrings, sign_ins) = (client.clone(), weak.clone(), keyrings.clone(), sign_ins.clone());
                                let vpns = Vpns { sign_ins, openconnect: oc_paths.clone() };
                                tokio::spawn(async move {
                                    match run(&client, &keyrings, &vpns, &weak, &command).await {
                                        Ok(Some((reason, retry, target))) => failed(&weak, reason, retry, target),
                                        Ok(None) => {}
                                        Err(error) => report(&weak, &command, &error),
                                    }
                                });
                            }
                            Some(event) = async { agent.as_mut()?.recv().await } => {
                                let (keyrings, sign_ins, ui) = (keyrings.clone(), sign_ins.clone(), ui.clone());
                                tokio::spawn(async move { secrets::handle(event, &keyrings, &sign_ins, &ui).await });
                            }
                        }
                    }
                    Ok::<(), lituus_nm::Error>(())
                }
                .await;
                if let Err(error) = result {
                    deliver(&weak, Err(error));
                }
                // The bus connection broke, or there's no system bus: try again shortly.
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
    });
}

async fn tell_keyring(weak: slint::Weak<MainWindow>, keyrings: secrets::Keyrings) {
    let name = keyrings.get().await.map(|k| k.name());
    let _ = weak.upgrade_in_event_loop(move |window| {
        APP.with(|app| app.borrow_mut().keyring = name);
        render(&window);
    });
}

/// Opens the editor and brings the window up for it. The editor opens later than the click that
/// asked for it (after a round trip to NetworkManager), so an Enterprise network chosen in the tray
/// menu or the quick popup would otherwise wait in the hidden window.
fn open_editor(window: &MainWindow, open: impl FnOnce(&mut App)) {
    APP.with(|app| open(&mut app.borrow_mut()));
    hide_quick();
    show_for_question(window);
    render(window);
}

/// Brings the window up for a question only the user can answer (a Wi-Fi password, pairing a
/// device, a file a device sends). Started in the background, or closed to the tray, nobody would
/// see it, and what's waiting for the answer gives up.
fn show_for_question(window: &MainWindow) {
    if !window.window().is_visible() {
        let _ = window.show();
    }
}

/// The secret agent's way to the password dialog.
#[derive(Clone)]
struct AgentUi(slint::Weak<MainWindow>);

impl secrets::Ui for AgentUi {
    fn ask(&self, prompt: secrets::Prompt) {
        let _ = self.0.upgrade_in_event_loop(move |window| {
            let in_popup = APP.with(|app| {
                let mut app = app.borrow_mut();
                // Asked again for a network the open popup connected (a wrong password): in its
                // row, as the first time (D-107).
                if let Some(row) = quick_prompt_row(&app, &prompt) {
                    drop_quick_password(&mut app);
                    let wrong = prompt.retry;
                    app.quick_password = Some(QuickPassword { row, target: None, prompt: Some(prompt), wrong });
                    return true;
                }
                app.prompts.push_back(prompt);
                next_prompt(&mut app);
                false
            });
            if !in_popup {
                show_for_question(&window);
            }
            render(&window);
        });
    }

    fn signing_in(&self, uuid: String, on: bool) {
        signing_in(&self.0, uuid, on);
    }

    fn notice(&self, text: String) {
        notice(&self.0, &text);
    }

    fn cancel(&self, connection_path: String) {
        let _ = self.0.upgrade_in_event_loop(move |window| {
            APP.with(|app| {
                let mut app = app.borrow_mut();
                app.prompts.retain(|p| p.connection_path != connection_path);
                if matches!(&app.dialog, Some(Dialog::Prompt(p)) if p.connection_path == connection_path) {
                    app.dialog = None;
                }
                if app
                    .quick_password
                    .as_ref()
                    .and_then(|p| p.prompt.as_ref())
                    .is_some_and(|p| p.connection_path == connection_path)
                {
                    app.quick_password = None;
                }
                next_prompt(&mut app);
            });
            render(&window);
        });
    }

    fn reconnect(&self, connection_path: String) {
        let _ = self.0.upgrade_in_event_loop(move |window| {
            APP.with(|app| {
                let command = view::Command::Activate { connection: connection_path, device: None, access_point: None };
                send(&mut app.borrow_mut(), command);
            });
            render(&window);
        });
    }
}

/// Why a connection attempt failed, what "Try again" runs, and the row and name it was for when
/// that's known (otherwise it's the last attempt's).
type Failure = (String, Option<view::Command>, Option<(String, String)>);

/// Runs a command. For a connection attempt it waits for the outcome, and gives the reason it
/// failed and what "Try again" should run.
async fn run(
    client: &lituus_nm::Client,
    keyrings: &secrets::Keyrings,
    vpns: &Vpns,
    weak: &slint::Weak<MainWindow>,
    command: &view::Command,
) -> Result<Option<Failure>, lituus_nm::Error> {
    use view::Command::*;
    // For an OpenConnect VPN: its row and name, and whether another agent signs in.
    let (mut target, mut delegated) = (None, false);
    let (active, device, retry) = match command {
        OpenEditor { connection, new } => {
            if *new == Some(editor::Kind::OpenVpn) && !openvpn::plugin_installed() {
                notice(weak, OPENVPN_MISSING);
                return Ok(None);
            }
            if *new == Some(editor::Kind::OpenConnect) && openconnect::missing() {
                notice(weak, secrets::openconnect_missing());
                return Ok(None);
            }
            let settings = match connection {
                Some(path) => client.settings(path).await?,
                None => Default::default(),
            };
            let mut extras = editing::Extras::default();
            if let Some(path) = connection
                && settings.get("connection").and_then(|c| c.get("type")).and_then(|t| <&str>::try_from(&**t).ok())
                    == Some("wireguard")
            {
                // For the public key; NetworkManager may ask polkit, and then there's none.
                extras.wg_key =
                    client.secrets(path, "wireguard").await.ok().and_then(|s| s.get("private-key").cloned());
            }
            let zones = client.firewall_zones().await;
            let (path, new) = (connection.clone(), *new);
            let _ = weak.upgrade_in_event_loop(move |window| {
                open_editor(&window, |app| editing::open(app, path, settings, zones, new, extras));
            });
            return Ok(None);
        }
        NewEnterprise { ssid, suite_b } => {
            let zones = client.firewall_zones().await;
            let (ssid, suite_b) = (ssid.clone(), *suite_b);
            let _ = weak.upgrade_in_event_loop(move |window| {
                // A new Wi-Fi connection, with the network's name and security filled in.
                let form = editor::enterprise_form(&ssid, suite_b);
                open_editor(&window, |app| editing::open_new(app, editor::Kind::Wifi, form, zones));
            });
            return Ok(None);
        }
        ChooseFile { field } => {
            let (title, filters): (&str, &[portal::Filter]) = if field == "oc.csd" {
                ("Choose the host scan script", &[("Scripts", &["*.sh"]), ("All files", &["*"])])
            } else if field.ends_with("key") {
                ("Choose the key", &[("Keys", &["*.pem", "*.key", "*.p12", "*.pfx"]), ("All files", &["*"])])
            } else {
                (
                    "Choose the certificate",
                    &[("Certificates", &["*.pem", "*.crt", "*.cer", "*.der", "*.p12"]), ("All files", &["*"])],
                )
            };
            let path = portal::open_file(title, filters, None)
                .await
                .map(|p| p.map(|p| p.to_string_lossy().into_owned()))
                .map_err(|e| e.to_string());
            let field = field.clone();
            let _ = weak.upgrade_in_event_loop(move |window| {
                APP.with(|app| editing::file_chosen(&mut app.borrow_mut(), &field, path));
                render(&window);
            });
            return Ok(None);
        }
        ImportFile => {
            import_file(client, weak).await;
            return Ok(None);
        }
        ExportWireGuard { connection } => {
            let settings = client.settings(connection).await?;
            let secrets = client.secrets_raw(connection, "wireguard").await?;
            let conf = wireguard::export(&wireguard::from_settings(&settings, &secrets));
            let name = settings
                .get("connection")
                .and_then(|c| c.get("id"))
                .and_then(|v| <&str>::try_from(&**v).ok())
                .unwrap_or("wireguard")
                .to_owned();
            match portal::save_file("Export the WireGuard configuration", &format!("{name}.conf")).await {
                // 0600 even when saved over a file that was there with another mode.
                Ok(Some(path)) => match lituus_fs::write_private(&path, &conf) {
                    Ok(()) => {
                        notice(weak, &format!("Saved {}. It holds the private key: keep it safe.", path.display()))
                    }
                    Err(e) => notice(weak, &format!("Couldn't write {}: {e}.", path.display())),
                },
                Ok(None) => {}
                Err(e) => notice(weak, &format!("{e}.")),
            }
            return Ok(None);
        }
        SaveConnection { path, settings, keyring, reapply, ports } => {
            let result =
                save_connection(client, keyrings, weak, path.as_deref(), &settings.0, keyring, reapply.as_ref()).await;
            let result = match (result, ports) {
                (Ok((path, saved)), Some(plan)) => {
                    save_ports(client, &saved, plan).await.map(|added| (path, saved, added))
                }
                (Ok((path, saved)), None) => Ok((path, saved, Vec::new())),
                (Err(e), _) => Err(e),
            };
            let zones = client.firewall_zones().await;
            let _ = weak.upgrade_in_event_loop(move |window| {
                APP.with(|app| editing::saved(&mut app.borrow_mut(), result, zones));
                render(&window);
            });
            return Ok(None);
        }
        SetSetting { connection, setting, key, value } => {
            let value = match value {
                view::SettingValue::Bool(b) => zbus::zvariant::Value::from(*b),
                view::SettingValue::I32(i) => zbus::zvariant::Value::from(*i),
            };
            return client.set_setting(connection, setting, key, value).await.map(|()| None);
        }
        SaveNames { name, network } => {
            let result = match zbus::Connection::system().await {
                Ok(conn) if hostnamed::available(&conn).await => hostnamed::set_names(&conn, name, network).await,
                // No hostnamed (a system without systemd): NetworkManager sets the network name.
                _ => client.save_hostname(&network.to_lowercase()).await.map_err(|e| e.to_string()),
            };
            let w = weak.clone();
            let _ = weak.upgrade_in_event_loop(move |window| {
                APP.with(|app| names_saved(&mut app.borrow_mut(), result));
                render(&window);
                // The System page shows the new name.
                system::refresh(&w);
            });
            return Ok(None);
        }
        ShareWifi { connection, name } => {
            let settings = client.settings(connection).await?;
            let secrets = client.secrets(connection, secrets::WIFI_SECURITY).await.unwrap_or_default();
            let get = |setting: &str, key: &str| {
                settings
                    .get(setting)
                    .and_then(|g| g.get(key))
                    .and_then(|v| <&str>::try_from(&**v).ok())
                    .map(str::to_owned)
            };
            let ssid = settings
                .get("802-11-wireless")
                .and_then(|w| w.get("ssid"))
                .and_then(|v| <Vec<u8>>::try_from(v.try_clone().ok()?).ok())
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_else(|| name.clone());
            let hidden =
                settings.get("802-11-wireless").and_then(|w| w.get("hidden")).and_then(|v| bool::try_from(&**v).ok())
                    == Some(true);
            let wep = get(secrets::WIFI_SECURITY, "key-mgmt").as_deref() == Some("none");
            let open = !settings.contains_key(secrets::WIFI_SECURITY);
            let password = secrets.get("psk").or_else(|| secrets.get("wep-key0")).cloned();
            if !open && password.is_none() {
                notice(
                    weak,
                    &format!(
                        "Couldn't read the password of {name}: it may be asked for each time, or not readable without an admin password."
                    ),
                );
                return Ok(None);
            }
            let text = qr::wifi_text(&ssid, password.as_deref(), wep, hidden);
            let share = (format!("Share {name}"), password.unwrap_or_default(), text);
            let _ = weak.upgrade_in_event_loop(move |window| {
                APP.with(|app| app.borrow_mut().share = Some(share));
                render(&window);
            });
            return Ok(None);
        }
        LoadHotspot { connection } => {
            let settings = client.settings(connection).await?;
            let password =
                client.secrets(connection, secrets::WIFI_SECURITY).await.ok().and_then(|s| s.get("psk").cloned());
            // It may need polkit, or a keyring that isn't there. A made-up one would show a wrong
            // code, and starting the hotspot would replace the password its devices know.
            if password.is_none() {
                notice(
                    weak,
                    "Couldn't read the hotspot's password, so there's no code to scan. Starting it keeps the saved password; type or generate one to change it.",
                );
            }
            let ssid = settings
                .get("802-11-wireless")
                .and_then(|w| w.get("ssid"))
                .and_then(|v| <Vec<u8>>::try_from(v.try_clone().ok()?).ok())
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            let band = settings
                .get("802-11-wireless")
                .and_then(|w| w.get("band"))
                .and_then(|v| <&str>::try_from(&**v).ok())
                .map_or(0, |b| hotspot::BANDS.iter().position(|x| *x == b).unwrap_or(0));
            let fields = (ssid, password.unwrap_or_default(), band);
            let _ = weak.upgrade_in_event_loop(move |window| {
                APP.with(|app| app.borrow_mut().hotspot_fields = Some(fields));
                render(&window);
            });
            return Ok(None);
        }
        StopHotspot { active } => return client.deactivate(active).await.map(|()| None),
        StartHotspot { connection, device, ssid, password, band } => {
            let path = match connection {
                Some(path) => {
                    let mut settings = client.settings(path).await?;
                    hotspot::apply(&mut settings, ssid, password, *band);
                    client.update(path, &settings).await?;
                    path.clone()
                }
                None => {
                    let owner = secrets::username();
                    client
                        .add(&hotspot::settings(ssid, password, *band, &secrets::new_uuid(), owner.as_deref()))
                        .await?
                }
            };
            let active = client.activate(&path, Some(device), None).await?;
            let retry = Activate { connection: path, device: Some(device.clone()), access_point: None };
            (active, Some(device.clone()), retry)
        }
        SetWifi(on) => return client.set_wireless_enabled(*on).await.map(|()| None),
        SetAirplane { wifi, wwan, .. } => return client.set_radios(*wifi, *wwan).await.map(|()| None),
        Rescan { device } => return client.request_scan(device).await.map(|()| None),
        Deactivate { active } => return client.deactivate(active).await.map(|()| None),
        Forget { connection } => {
            // An imported OpenVPN file's certificates and key go with it.
            let settings = client.settings(connection).await.ok();
            let uuid = settings
                .as_ref()
                .and_then(|s| s.get("connection")?.get("uuid"))
                .and_then(|u| <&str>::try_from(&**u).ok());
            client.forget(connection).await?;
            if let Some(uuid) = uuid {
                openvpn::remove_files(&home(), uuid);
            }
            return Ok(None);
        }
        Tether { device, address, name } => return client.tether(device, address, name).await.map(|_| None),
        CancelSignIn { uuid } => {
            vpns.sign_ins.cancel(uuid);
            return Ok(None);
        }
        Activate { connection, device, access_point } => {
            let mut uuid = None;
            if vpns.openconnect.contains(connection) {
                let (id, name) = match sign_in_first(client, &vpns.sign_ins, weak, connection).await? {
                    First::Go { uuid, name } => (uuid, name),
                    First::Delegate { uuid, name } => {
                        delegated = true;
                        (uuid, name)
                    }
                    First::Stop => return Ok(None),
                    First::Failed { reason, uuid, name } => {
                        return Ok(Some((reason, Some(command.clone()), Some((format!("conn:{uuid}"), name)))));
                    }
                };
                target = Some((format!("conn:{id}"), name));
                uuid = Some(id);
            }
            let activated = client.activate(connection, device.as_deref(), access_point.as_deref()).await;
            // NetworkManager won't ask for the session of an attempt that didn't start.
            if let (Err(_), Some(uuid)) = (&activated, &uuid) {
                vpns.sign_ins.take_ready(uuid);
            }
            (activated?, device.clone(), command.clone())
        }
        ConnectOpen { device, access_point, ssid } => {
            let (connection, active) = client.connect_open(device, access_point, ssid).await?;
            let retry = Activate { connection, device: Some(device.clone()), access_point: Some(access_point.clone()) };
            (active, Some(device.clone()), retry)
        }
        Join { device, access_point, join } => {
            let mut join = join.clone();
            if let (lituus_nm::Storage::Agent, Some((key_mgmt, password))) = (join.storage, &join.security) {
                match keyrings.get().await {
                    Some(keyring) => {
                        let name = String::from_utf8_lossy(&join.ssid).into_owned();
                        let key = secrets::join_key(*key_mgmt);
                        let entry = lituus_keyring::Entry { uuid: &join.uuid, setting: secrets::WIFI_SECURITY, key };
                        keyring.store(entry, &name, password).await.map_err(|e| {
                            lituus_nm::Error::Refused(format!("the keyring didn't take the password ({e})"))
                        })?;
                    }
                    // No keyring after all: NetworkManager keeps it, and the connection stays the
                    // user's. Said, since "For me only" was chosen (S1-8).
                    None => {
                        join.storage = lituus_nm::Storage::System;
                        let name = String::from_utf8_lossy(&join.ssid).into_owned();
                        notice(weak, &no_keyring_note(&name, true));
                    }
                }
            }
            let joined = client.join_wifi(device, access_point.as_deref(), &join).await;
            if joined.is_err()
                && join.storage == lituus_nm::Storage::Agent
                && let Some(keyring) = keyrings.get().await
            {
                // No connection came of it, so its password goes too.
                let _ = keyring.delete(&join.uuid).await;
            }
            let (connection, active) = joined?;
            let retry = Activate { connection, device: Some(device.clone()), access_point: access_point.clone() };
            (active, Some(device.clone()), retry)
        }
    };
    Ok(match client.outcome(&active, device.as_deref()).await? {
        lituus_nm::Outcome::Failed(reason) => Some((reason, Some(retry), target)),
        lituus_nm::Outcome::NoSecrets if delegated => {
            notice(weak, secrets::openconnect_missing());
            None
        }
        lituus_nm::Outcome::Connected | lituus_nm::Outcome::Stopped | lituus_nm::Outcome::NoSecrets => None,
    })
}

/// What connecting a VPN needs besides NetworkManager.
struct Vpns {
    sign_ins: openconnect::SignIns,
    /// The OpenConnect VPNs' settings paths.
    openconnect: Arc<std::collections::HashSet<String>>,
}

/// What happens before NetworkManager is asked to connect an OpenConnect VPN.
enum First {
    Go {
        uuid: String,
        name: String,
    },
    /// Connect, and let another agent sign in (in a Flatpak, which can't open the window).
    Delegate {
        uuid: String,
        name: String,
    },
    /// Nothing more to do: the sign-in was cancelled, or is running already, or the notice says
    /// why.
    Stop,
    Failed {
        reason: String,
        uuid: String,
        name: String,
    },
}

/// An OpenConnect VPN signs in first, in the plugin's window, and the session waits for
/// NetworkManager's request: that way a slow MFA approval isn't cut off by NetworkManager, which
/// gives up on an agent after 120 seconds.
async fn sign_in_first(
    client: &lituus_nm::Client,
    sign_ins: &openconnect::SignIns,
    weak: &slint::Weak<MainWindow>,
    connection: &str,
) -> Result<First, lituus_nm::Error> {
    let settings = client.settings(connection).await?;
    let string = |key: &str| {
        settings.get("connection").and_then(|c| c.get(key)).and_then(|v| <&str>::try_from(&**v).ok()).unwrap_or("")
    };
    let (uuid, name) = (string("uuid").to_owned(), string("id").to_owned());
    // Signed in already: NetworkManager gave up on the agent while the window was open.
    if sign_ins.has_ready(&uuid) {
        return Ok(First::Go { uuid, name });
    }
    let Some(dialog) = openconnect::auth_dialog() else {
        if openconnect::in_flatpak() {
            return Ok(First::Delegate { uuid, name });
        }
        notice(weak, secrets::openconnect_missing());
        return Ok(First::Stop);
    };
    let Some(started) = sign_ins.start(&uuid, connection) else { return Ok(First::Stop) };
    // What NetworkManager kept from earlier sign-ins; asking may need polkit, and then there's none.
    let kept = client.secrets_raw(connection, "vpn").await.map(|s| openconnect::secrets(&s)).unwrap_or_default();
    signing_in(weak, uuid.clone(), true);
    let data = openconnect::data(&settings);
    let result = openconnect::sign_in(
        &dialog,
        openconnect::SignIn { uuid: &uuid, name: &name, data: &data, secrets: &kept, again: false },
        started.cancel,
    )
    .await;
    sign_ins.finish(started.id);
    signing_in(weak, uuid.clone(), false);
    Ok(match result {
        Ok(session) => {
            sign_ins.set_ready(&uuid, session);
            First::Go { uuid, name }
        }
        Err(openconnect::SignInError::Cancelled) => First::Stop,
        Err(openconnect::SignInError::Closed) => First::Failed { reason: openconnect::CLOSED.into(), uuid, name },
        Err(openconnect::SignInError::Failed(reason)) => First::Failed { reason, uuid, name },
    })
}

/// A connection's sign-in window opened or closed.
fn signing_in(weak: &slint::Weak<MainWindow>, uuid: String, on: bool) {
    let _ = weak.upgrade_in_event_loop(move |window| {
        APP.with(|app| {
            let signing = &mut app.borrow_mut().signing_in;
            signing.retain(|u| *u != uuid);
            if on {
                signing.push(uuid);
            }
        });
        render(&window);
    });
}

const OPENVPN_MISSING: &str = "OpenVPN needs NetworkManager's OpenVPN plugin: networkmanager-openvpn on Arch, network-manager-openvpn on Debian and Ubuntu, NetworkManager-openvpn on Fedora. Install it, then try again.";

/// "For me only" with no keyring answering: where the password went instead.
fn no_keyring_note(network: &str, yours_alone: bool) -> String {
    let still = if yours_alone { " The connection is still yours alone." } else { "" };
    format!(
        "No keyring answered, so NetworkManager keeps the password for {network}, readable by administrators.{still}"
    )
}

/// A note above the list.
fn notice(weak: &slint::Weak<MainWindow>, text: &str) {
    let text = text.to_owned();
    let _ = weak.upgrade_in_event_loop(move |window| {
        APP.with(|app| {
            let mut app = app.borrow_mut();
            app.message_title.clear();
            app.retry = None;
            app.message = Some((text, "info"));
        });
        render(&window);
    });
}

/// The user's home folder.
fn home() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

/// The base of an imported VPN connection: its name, started by hand, and the user's own.
fn imported_settings(kind: editor::Kind, uuid: &str, name: &str, owner: Option<&str>) -> lituus_nm::Settings {
    let mut settings = editor::new_settings(kind, uuid);
    let connection = settings.entry("connection".into()).or_default();
    let mut put = |k: &str, v: zbus::zvariant::Value| {
        connection.insert(k.into(), zbus::zvariant::OwnedValue::try_from(v).expect("no fds"));
    };
    put("id", name.into());
    put("autoconnect", false.into());
    if let Some(owner) = owner {
        put("permissions", vec![format!("user:{owner}:")].into());
    }
    settings
}

/// Asks for a WireGuard or OpenVPN file, or openconnect-saml's config, and opens it in the editor
/// as a new connection.
async fn import_file(client: &lituus_nm::Client, weak: &slint::Weak<MainWindow>) {
    let filters: &[portal::Filter] =
        &[("WireGuard, OpenVPN and openconnect-saml", &["*.conf", "*.ovpn", "*.toml"]), ("All files", &["*"])];
    // With openconnect-saml set up, its (hidden) folder is the likely one.
    let saml = openconnect::saml_config();
    let folder = saml.as_deref().and_then(std::path::Path::parent);
    let path = match portal::open_file("Import a VPN connection", filters, folder).await {
        Ok(Some(path)) => path,
        Ok(None) => return,
        Err(e) => return notice(weak, &format!("{e}.")),
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) => return notice(weak, &format!("Couldn't read {}: {e}.", path.display())),
    };
    let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    if openconnect::is_saml_config(&file, &text) {
        return import_saml(client, weak, &file, &text).await;
    }
    let owner = secrets::username();
    let uuid = secrets::new_uuid();
    let looks_wireguard = text.lines().any(|l| l.trim().eq_ignore_ascii_case("[interface]"));
    let (settings, banner) = if looks_wireguard {
        match wireguard::parse(&text) {
            Ok(conf) => {
                let name = file.trim_end_matches(".conf");
                let peers =
                    if conf.peers.len() == 1 { "1 peer".to_owned() } else { format!("{} peers", conf.peers.len()) };
                (wireguard::settings(&conf, name, &uuid, owner.as_deref()), format!("Imported from {file} · {peers}"))
            }
            Err(e) => return notice(weak, &format!("{file} isn't a WireGuard file Lituus can read: {e}")),
        }
    } else {
        if !openvpn::plugin_installed() {
            return notice(weak, OPENVPN_MISSING);
        }
        let dir = openvpn::cert_dir(&home(), &uuid);
        let full = path.to_string_lossy().into_owned();
        let imported = match openvpn::import(&text, &full, &dir) {
            Ok(imported) => imported,
            Err(e) => return notice(weak, &format!("{file} isn't an OpenVPN file Lituus can read: {e}")),
        };
        for (path, contents) in &imported.files {
            if let Err(e) = lituus_fs::write_private(path, contents) {
                openvpn::remove_files(&home(), &uuid);
                return notice(weak, &format!("Couldn't save {}: {e}.", path.display()));
            }
        }
        let mut settings = imported_settings(editor::Kind::OpenVpn, &uuid, &imported.name, owner.as_deref());
        openvpn::write(&mut settings, None, &imported.form);
        let mut banner = format!("Imported from {file}");
        if !imported.files.is_empty() {
            let n = imported.files.len();
            let files = if n == 1 { "1 certificate".to_owned() } else { format!("{n} certificates") };
            banner += &format!(
                " · {files} saved to {}",
                dir.display().to_string().replacen(&std::env::var("HOME").unwrap_or_default(), "~", 1)
            );
        }
        if !imported.ignored.is_empty() {
            banner += &format!(" · not used: {}", imported.ignored.join(", "));
        }
        (settings, banner)
    };
    let zones = client.firewall_zones().await;
    let _ = weak.upgrade_in_event_loop(move |window| {
        // An OpenVPN file's certificates are on disk already: they go if it isn't saved.
        let extras = editing::Extras { banner, import: (!looks_wireguard).then_some(uuid), ..Default::default() };
        open_editor(&window, |app| editing::open(app, None, settings, zones, None, extras));
    });
}

/// openconnect-saml's profiles: one opens in the editor; several are added at once.
async fn import_saml(client: &lituus_nm::Client, weak: &slint::Weak<MainWindow>, file: &str, text: &str) {
    if openconnect::missing() {
        return notice(weak, secrets::openconnect_missing());
    }
    let profiles = match openconnect::import_saml(text) {
        Ok(profiles) => profiles,
        Err(e) => return notice(weak, &format!("{file} isn't an openconnect-saml file Lituus can read: {e}")),
    };
    let owner = secrets::username();
    let settings_of = |name: &str, form: &openconnect::OcForm| {
        let mut settings = imported_settings(editor::Kind::OpenConnect, &secrets::new_uuid(), name, owner.as_deref());
        openconnect::write(&mut settings, None, form);
        settings
    };
    if let [(name, form)] = profiles.as_slice() {
        let settings = settings_of(name, form);
        let banner = format!("Imported from openconnect-saml ({file})");
        let zones = client.firewall_zones().await;
        let _ = weak.upgrade_in_event_loop(move |window| {
            let extras = editing::Extras { banner, ..Default::default() };
            open_editor(&window, |app| editing::open(app, None, settings, zones, None, extras));
        });
        return;
    }
    let (mut added, mut failed) = (Vec::new(), Vec::new());
    for (name, form) in &profiles {
        match client.add(&settings_of(name, form)).await {
            Ok(_) => added.push(name.clone()),
            Err(e) => failed.push(format!("{name} ({e})")),
        }
    }
    let mut text = if added.is_empty() {
        "Couldn't add the AnyConnect connections from openconnect-saml.".to_owned()
    } else {
        format!("Added {} AnyConnect connections from openconnect-saml: {}.", added.len(), added.join(", "))
    };
    if !failed.is_empty() {
        text += &format!(" Couldn't add {}.", failed.join(", "));
    }
    notice(weak, &text);
}

/// Saves the editor's settings and gives the saved connection's path and settings back, or why
/// it didn't work.
/// Adds a bridge's or bond's new ports and deletes the ones let go; the new ports' (interface,
/// connection) come back.
async fn save_ports(
    client: &lituus_nm::Client,
    controller: &lituus_nm::Settings,
    plan: &virt::PortPlan,
) -> Result<Vec<(String, String)>, String> {
    let uuid = controller
        .get("connection")
        .and_then(|c| c.get("uuid"))
        .and_then(|u| <&str>::try_from(&**u).ok())
        .unwrap_or_default()
        .to_owned();
    for path in &plan.remove {
        client.forget(path).await.map_err(|e| format!("Saved, but a port couldn't be let go: {e}."))?;
    }
    let mut added = Vec::new();
    for interface in &plan.add {
        let settings = virt::port_settings(plan, &uuid, interface, &secrets::new_uuid());
        let path = client
            .add(&settings)
            .await
            .map_err(|e| format!("Saved, but {interface} couldn't be added as a port: {e}."))?;
        added.push((interface.clone(), path));
    }
    Ok(added)
}

async fn save_connection(
    client: &lituus_nm::Client,
    keyrings: &secrets::Keyrings,
    weak: &slint::Weak<MainWindow>,
    path: Option<&str>,
    settings: &lituus_nm::Settings,
    keyring: &secrets::KeyringChanges,
    reapply: Option<&(String, Option<String>)>,
) -> Result<(String, lituus_nm::Settings), String> {
    let explain = |e: lituus_nm::Error| {
        match e {
        lituus_nm::Error::Denied(_) => {
            "Not allowed: NetworkManager asks polkit first, and no polkit agent answered. Start one (for example hyprpolkitagent)."
                .to_owned()
        }
        other => format!("Couldn't save: {other}."),
    }
    };
    let mut settings = settings.clone();
    let mut changes = keyring.clone();
    let text = |key: &str| {
        settings.get("connection").and_then(|c| c.get(key)).and_then(|v| <&str>::try_from(&**v).ok()).map(str::to_owned)
    };
    let (uuid, name) = (text("uuid").unwrap_or_default(), text("id").unwrap_or_default());
    let touched = !changes.store.is_empty() || !changes.handed_over.is_empty() || !changes.stale.is_empty();
    let keyring = if touched { keyrings.get().await } else { None };
    // What an agent keeps from now on goes to the keyring first, where NetworkManager asks for it
    // when it connects, right after the save.
    if let Some(keyring) = &keyring {
        for (setting, key, value) in &changes.store {
            let entry = lituus_keyring::Entry { uuid: &uuid, setting, key };
            keyring
                .store(entry, &name, value)
                .await
                .map_err(|e| format!("The keyring didn't take the password ({e})."))?;
        }
    } else if changes.without_keyring(&mut settings) {
        // No keyring: NetworkManager keeps it, as when joining a network (S1-8), and it's said.
        let yours_alone = settings
            .get("connection")
            .and_then(|c| c.get("permissions"))
            .and_then(|v| <Vec<String>>::try_from(v.try_clone().ok()?).ok())
            .is_some_and(|p| !p.is_empty());
        notice(weak, &no_keyring_note(&name, yours_alone));
    }
    let path = match path {
        Some(path) => {
            // A new WireGuard private key replaces every saved secret: put the pre-shared keys
            // back with it. Without one, the update carries no secret and NetworkManager keeps
            // them all.
            if settings.get("wireguard").is_some_and(|w| w.contains_key("private-key"))
                && let Ok(secrets) = client.secrets_raw(path, "wireguard").await
            {
                wireguard::keep_preshared_keys(&mut settings, &secrets);
            }
            // The same for a new VPN password: the others go with it.
            if settings.get("vpn").is_some_and(|v| v.contains_key("secrets"))
                && let Ok(saved) = client.secrets_raw(path, "vpn").await
            {
                openvpn::keep_secrets(&mut settings, &saved);
            }
            client.update(path, &settings).await.map_err(explain)?;
            path.to_owned()
        }
        None => client.add(&settings).await.map_err(explain)?,
    };
    // What an agent kept before and doesn't now ("Ask each time", or NetworkManager keeps it)
    // mustn't stay behind in the keyring, where it would still be found.
    if let Some(keyring) = &keyring {
        for (setting, key) in &changes.stale {
            let entry = lituus_keyring::Entry { uuid: &uuid, setting, key };
            if let Err(error) = keyring.forget(entry).await {
                eprintln!("lituus: couldn't delete an old password of {name}: {error}");
            }
        }
    }
    // Up already: apply it there too, or reconnect when that isn't possible.
    if let Some((_, Some(device))) = reapply
        && client.reapply(device).await.is_err()
    {
        client.activate(&path, Some(device), None).await.map_err(explain)?;
    }
    let saved = client.settings(&path).await.map_err(explain)?;
    Ok((path, saved))
}

/// A connection attempt failed: mark its row, and offer "Try again".
fn failed(
    weak: &slint::Weak<MainWindow>,
    reason: String,
    retry: Option<view::Command>,
    target: Option<(String, String)>,
) {
    let _ = weak.upgrade_in_event_loop(move |window| {
        APP.with(|app| {
            let mut app = app.borrow_mut();
            let name = mark_failed(&mut app, reason.clone(), retry, target);
            if app.settings.notifications
                && !window.window().is_visible()
                && let Some(notifier) = &app.notifier
            {
                notifier.send(notify::failure(&name, &reason));
            }
        });
        render(&window);
    });
}

/// Shows a failed attempt above the list and on its row: `target`'s, or else the last
/// attempt's (a sign-in can take minutes, and another attempt may have started meanwhile). The
/// connection's name.
fn mark_failed(
    app: &mut App,
    reason: String,
    retry: Option<view::Command>,
    target: Option<(String, String)>,
) -> String {
    let (row, name) = target.or_else(|| app.attempt.clone()).unwrap_or_default();
    let what = if reason == openconnect::CLOSED { "Couldn't sign in" } else { "Couldn't connect" };
    app.message_title = if name.is_empty() { what.to_owned() } else { format!("{what} to {name}") };
    app.message = Some((reason.clone(), "danger"));
    app.retry = retry;
    app.ui.failed = (!row.is_empty()).then_some((row, reason));
    name
}

/// Shows why a command failed, above the list.
fn report(weak: &slint::Weak<MainWindow>, command: &view::Command, error: &lituus_nm::Error) {
    use view::Command::*;
    let what = match command {
        SetWifi(true) => "Couldn't turn Wi-Fi on",
        SetWifi(false) => "Couldn't turn Wi-Fi off",
        SetAirplane { on: true, .. } => "Couldn't turn airplane mode on",
        SetAirplane { on: false, .. } => "Couldn't turn airplane mode off",
        Rescan { .. } => "Couldn't scan",
        Activate { .. } | ConnectOpen { .. } | Join { .. } => "Couldn't connect",
        CancelSignIn { .. } => "Couldn't close the sign-in window",
        OpenEditor { .. } | NewEnterprise { .. } => "Couldn't read the connection",
        SaveConnection { .. } => "Couldn't save the connection",
        SetSetting { .. } => "Couldn't change the connection",
        SaveNames { .. } => "Couldn't rename the computer",
        ChooseFile { .. } => "Couldn't open the file dialog",
        ImportFile => "Couldn't import the file",
        ExportWireGuard { .. } => "Couldn't export the configuration",
        ShareWifi { .. } => "Couldn't share the network",
        LoadHotspot { .. } => "Couldn't read the hotspot's settings",
        StartHotspot { .. } => "Couldn't start the hotspot",
        StopHotspot { .. } => "Couldn't stop the hotspot",
        Deactivate { .. } => "Couldn't disconnect",
        Forget { .. } => "Couldn't forget the connection",
        Tether { .. } => "Couldn't use the phone's internet",
    };
    let (text, tone) = match error {
        lituus_nm::Error::Denied(_) => (
            format!(
                "{what}: not allowed. NetworkManager asks polkit first, and no polkit agent answered. Start one (for example hyprpolkitagent) and try again."
            ),
            "warn",
        ),
        other => (format!("{what}: {other}."), "danger"),
    };
    let airplane_failed = matches!(command, SetAirplane { on: true, .. });
    let _ = weak.upgrade_in_event_loop(move |window| {
        APP.with(|app| {
            let mut app = app.borrow_mut();
            if airplane_failed {
                app.airplane = None;
            }
            app.message_title.clear();
            app.retry = None;
            app.message = Some((text, tone));
        });
        render(&window);
    });
}

fn deliver(weak: &slint::Weak<MainWindow>, snapshot: Result<lituus_nm::Snapshot, lituus_nm::Error>) {
    let _ = weak.upgrade_in_event_loop(move |window| {
        APP.with(|app| {
            let mut app = app.borrow_mut();
            match snapshot {
                Ok(snapshot) => {
                    if app.settings.notifications
                        && !window.window().is_visible()
                        && let (Some(before), Some(notifier)) = (&app.snapshot, &app.notifier)
                    {
                        for notice in notify::changes(before, &snapshot) {
                            notifier.send(notice);
                        }
                    }
                    // Said once, not with every snapshot.
                    let before = app.snapshot.as_ref().map_or(0, |s| s.unreadable);
                    if snapshot.unreadable != before && snapshot.unreadable > 0 {
                        eprintln!(
                            "lituus: {} saved connection(s) belong to another user, who keeps them private, so they aren't shown",
                            snapshot.unreadable
                        );
                    }
                    app.snapshot = Some(snapshot);
                    app.error = None;
                }
                Err(error) => {
                    app.snapshot = None;
                    app.error = Some(error);
                }
            }
        });
        render(&window);
    });
}

/// What the colour sources looked like last time, to notice changes.
type Signature = Vec<(std::path::PathBuf, Option<SystemTime>, u64)>;

fn signature(config_path: &std::path::Path, config: &config::Config) -> Signature {
    let stat = |path: std::path::PathBuf| {
        let meta = std::fs::metadata(&path).ok();
        let modified = meta.as_ref().and_then(|m| m.modified().ok());
        let len = meta.map(|m| m.len()).unwrap_or(0);
        (path, modified, len)
    };
    std::iter::once(stat(config_path.to_owned()))
        .chain(config.theme.sources.iter().map(|s| stat(s.resolved())))
        .collect()
}

/// Re-reads config.toml and the colour sources whenever one of them changes, so the window
/// recolours with the wallpaper. It waits for the file system to say so (it used to look once a
/// second), and resolves the colours again only when the sources or `[theme]` changed: every
/// setting saved went through it, Lituus's own included (R3-7).
fn spawn_theme_watcher(weak: slint::Weak<MainWindow>) {
    std::thread::spawn(move || {
        let path = config::path();
        let mut watcher = config::Watcher::new();
        let mut last: Option<Signature> = None;
        // What the colours were resolved from last, and what they gave.
        type Resolved = (Vec<theme::SourceStatus>, Option<theme::Palette>, Option<theme::Palette>);
        let mut resolved: Option<(Signature, bool, Resolved)> = None;
        loop {
            let (config, note) = config::load_noting(&path);
            let now = signature(&path, &config);
            let sources: Vec<std::path::PathBuf> = config.theme.sources.iter().map(|s| s.resolved()).collect();
            watcher.watch(std::iter::once(path.as_path()).chain(sources.iter().map(|p| p.as_path())));
            if last.as_ref() != Some(&now) {
                // Once a change, not on every look.
                if let Some((title, text)) = &note {
                    eprintln!("lituus: {}: {title}. {text}", path.display());
                }
                let (note_title, note) = note.unwrap_or_default();
                let follow = config.theme.follow_wallpaper;
                // The sources' part of the signature (the first is config.toml's own).
                let of_sources = now[1..].to_vec();
                let (statuses, palette, wallpaper) = match &resolved {
                    Some((s, f, r)) if *s == of_sources && *f == follow => r.clone(),
                    _ => {
                        let (statuses, palette) = theme::resolve(&config.theme.sources, follow);
                        let wallpaper = theme::resolve(&config.theme.sources, true).1;
                        let r = (statuses, palette, wallpaper);
                        resolved = Some((of_sources, follow, r.clone()));
                        r
                    }
                };
                let rows = source_rows(&config, &statuses, follow);
                let (builtin, mode, gradient) = (config.theme.builtin, config.theme.mode, config.theme.gradient);
                let overamplify = config.sound.overamplify;
                let commands = config.updates.clone();
                let settings = Settings::from(&config);
                let config_path = path.display().to_string();
                let _ = weak.upgrade_in_event_loop(move |window| {
                    APP.with(|app| {
                        let mut app = app.borrow_mut();
                        app.palette = palette;
                        app.wallpaper = wallpaper;
                        app.builtin = builtin;
                        app.mode = mode;
                        app.follow_wallpaper = follow;
                        app.gradient = gradient;
                        app.sound.overamplify = overamplify;
                        app.system.commands = commands;
                    });
                    apply_theme(&window);
                    apply_settings(&window, settings);
                    render(&window);
                    window.set_config_path(shorten_home(&config_path).into());
                    window.set_config_note_title(note_title.into());
                    window.set_config_note(note.into());
                    window.set_sources(model(rows.into_iter().map(SourceRow::from).collect()));
                });
                last = Some(now);
            }
            watcher.wait();
        }
    });
}

/// A colour source row for Settings, built off the UI thread (no Slint types in it).
struct SourceRowData {
    n: i32,
    label: String,
    path: String,
    status: &'static str,
    tone: &'static str,
    swatches: Vec<theme::Rgb>,
}

impl From<SourceRowData> for SourceRow {
    fn from(d: SourceRowData) -> Self {
        SourceRow {
            n: d.n,
            label: d.label.into(),
            path: d.path.into(),
            status: d.status.into(),
            tone: d.tone.into(),
            swatches: model(d.swatches.into_iter().map(color).collect()),
        }
    }
}

fn source_rows(config: &config::Config, statuses: &[theme::SourceStatus], follow: bool) -> Vec<SourceRowData> {
    let mut used = false;
    let rows: Vec<SourceRowData> = config
        .theme
        .sources
        .iter()
        .zip(statuses)
        .enumerate()
        .map(|(i, (source, status))| {
            let label = if source.path.contains("ml4w") { "ML4W (matugen)".into() } else { "Colour file".into() };
            let (status, tone, swatches) = match status {
                theme::SourceStatus::Missing => ("Not found", "faint", Vec::new()),
                theme::SourceStatus::Unusable => ("Not usable", "danger", Vec::new()),
                theme::SourceStatus::Used(p) if !used => {
                    used = true;
                    let status = if follow { "In use" } else { "Found · not followed" };
                    (
                        status,
                        if follow { "accent" } else { "muted" },
                        vec![p.accent, p.accent_soft_bg, p.surface, p.danger],
                    )
                }
                theme::SourceStatus::Used(_) => ("Usable", "muted", Vec::new()),
            };
            SourceRowData { n: i as i32 + 1, label, path: source.path.clone(), status, tone, swatches }
        })
        .collect();
    rows
}

fn shorten_home(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => format!("~{}", &path[home.len()..]),
        _ => path.to_owned(),
    }
}

fn color(rgb: theme::Rgb) -> slint::Color {
    slint::Color::from_rgb_u8(rgb.0, rgb.1, rgb.2)
}

fn apply_theme(window: &MainWindow) {
    let (palette, builtin, mode, gradient) = APP.with(|app| {
        let app = app.borrow();
        (app.palette, app.builtin, app.mode, app.gradient)
    });
    let p = palette.unwrap_or_else(|| theme::Palette::builtin(builtin, mode.dark(window.get_prefers_dark())));
    APP.with(|app| {
        let mut app = app.borrow_mut();
        app.accent = Some(p.accent);
        if let Some(tray) = &app.tray {
            tray.paint(p.accent);
        }
    });
    set_theme(window.global::<Theme>(), &p);
    window.global::<Theme>().set_gradient(gradient);
    let scale = accessibility::TEXT_SCALE.get();
    window.global::<Type>().set_scale(scale);
    QUICK.with(|q| {
        if let Some(q) = q.borrow().as_ref() {
            set_theme(q.global::<Theme>(), &p);
            q.global::<Type>().set_scale(scale);
        }
    });
    render(window);
}

fn set_theme(t: Theme<'_>, p: &theme::Palette) {
    t.set_bg(color(p.bg));
    t.set_panel(color(p.panel));
    t.set_surface(color(p.surface));
    t.set_border(color(p.border));
    t.set_border2(color(p.border2));
    t.set_ctrl_border(color(p.ctrl_border));
    t.set_ctrl_bg(color(p.ctrl_bg));
    t.set_input_bg(color(p.input_bg));
    t.set_text(color(p.text));
    t.set_muted(color(p.muted));
    t.set_faint(color(p.faint));
    t.set_icon_soft(color(p.icon_soft));
    t.set_accent(color(p.accent));
    t.set_on_accent(color(p.on_accent));
    t.set_accent_soft_bg(color(p.accent_soft_bg));
    t.set_accent_soft_border(color(p.accent_soft_border));
    t.set_off_track(color(p.off_track));
    t.set_knob_off(color(p.knob_off));
    t.set_bar_off(color(p.bar_off));
    t.set_sel_bg(color(p.sel_bg));
    t.set_danger(color(p.danger));
    t.set_warn_bg(color(p.warn_bg));
    t.set_warn_border(color(p.warn_border));
    t.set_warn_text(color(p.warn_text));
    t.set_glow(color(p.glow));
}

#[cfg(test)]
mod dialog_tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use i_slint_backend_testing::mock_elapsed_time;
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    use slint::{ComponentHandle, LogicalPosition, LogicalSize, SharedString};

    use super::{DisplaysView, FilesView, MainWindow};

    /// A window on the test backend whose dialog callbacks write down what they were called
    /// with, and close the dialog as the app does.
    fn dialogs() -> (MainWindow, Rc<RefCell<Vec<String>>>) {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.window().set_size(LogicalSize::new(1200.0, 760.0));
        window.show().unwrap();
        let log = Rc::new(RefCell::new(Vec::new()));
        let (l, w) = (log.clone(), window.as_weak());
        let note = move |what: &str| {
            let (log, w) = (l.clone(), w.clone());
            let what = what.to_owned();
            move || {
                log.borrow_mut().push(what.clone());
                let w = w.unwrap();
                match what.as_str() {
                    "hostname-cancelled" | "hostname-save" => w.set_hostname_open(false),
                    "add-cancelled" => w.set_add_open(false),
                    "share-closed" => w.set_share_open(false),
                    "join-cancelled" | "join-accepted" => w.set_join_open(false),
                    "confirm-cancelled" => w.set_confirm_open(false),
                    _ => {}
                }
            }
        };
        window.on_hostname_cancelled(note("hostname-cancelled"));
        window.on_hostname_save(note("hostname-save"));
        window.on_add_cancelled(note("add-cancelled"));
        window.on_share_closed(note("share-closed"));
        window.on_join_cancelled(note("join-cancelled"));
        window.on_join_accepted(note("join-accepted"));
        window.on_confirm_cancelled(note("confirm-cancelled"));
        window.on_join_check(|_, _, _, password| !password.is_empty());
        let w = window.as_weak();
        let l = log.clone();
        window.on_bt_act(move |verb, _| {
            l.borrow_mut().push(format!("bt {verb}"));
            if verb == "rename-cancel" || verb == "rename-save" {
                w.unwrap().set_bt_rename_open(false);
            }
        });
        let w = window.as_weak();
        let l = log.clone();
        window.on_displays_act(move |verb, _, _| {
            l.borrow_mut().push(format!("displays {verb}"));
            let w = w.unwrap();
            w.set_displays(DisplaysView { keep_open: false, config_open: false, ..w.get_displays() });
        });
        let w = window.as_weak();
        let l = log.clone();
        window.on_files_act(move |verb| {
            l.borrow_mut().push(format!("files {verb}"));
            w.unwrap().set_files(FilesView::default());
        });
        let l = log.clone();
        window.on_move_selection(move |by| l.borrow_mut().push(format!("move {by}")));
        (window, log)
    }

    /// What the password dialog shows under its fields, for one kind of security.
    fn join_hints(window: &MainWindow) {
        window.set_join_password_hints([SharedString::new()].as_slice().into());
        window
            .set_join_storage_hints([SharedString::new(), SharedString::new(), SharedString::new()].as_slice().into());
    }

    fn press(window: &MainWindow, key: impl Into<SharedString>) {
        let key = key.into();
        window.window().dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
        window.window().dispatch_event(WindowEvent::KeyReleased { text: key });
    }

    /// A click in the window's top left corner, beside any dialog.
    fn click_beside(window: &MainWindow) {
        let position = LogicalPosition::new(8.0, 8.0);
        window.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        window.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    }

    /// Opens each dialog, types into its field if it has one, and presses Esc.
    #[test]
    fn escape_closes_every_dialog_even_from_a_text_field() {
        let (window, log) = dialogs();
        let esc = |open: &dyn Fn(), expected: &str| {
            open();
            press(&window, Key::Escape);
            assert_eq!(log.borrow_mut().drain(..).collect::<Vec<_>>(), [expected]);
        };

        esc(
            &|| {
                window.set_hostname_name_input("thinkpad".into());
                window.set_hostname_open(true);
                // The name has the keyboard, with its text selected.
                press(&window, "x");
                assert_eq!(window.get_hostname_name_input(), "x");
            },
            "hostname-cancelled",
        );
        esc(
            &|| {
                window.set_join_mode("new".into());
                join_hints(&window);
                window.set_join_open(true);
                press(&window, "x");
                assert_eq!(window.get_join_password(), "x");
            },
            "join-cancelled",
        );
        esc(
            &|| {
                window.set_bt_rename_open(true);
                press(&window, "x");
                assert_eq!(window.get_bt_rename_name(), "x");
            },
            "bt rename-cancel",
        );
        esc(&|| window.set_add_open(true), "add-cancelled");
        esc(&|| window.set_confirm_open(true), "confirm-cancelled");
        esc(&|| window.set_share_open(true), "share-closed");
        esc(
            &|| {
                window.set_page("displays".into());
                window.set_displays(DisplaysView { config_open: true, ..Default::default() });
            },
            "displays close-config",
        );
        // After Apply, Esc goes back to the old settings.
        esc(&|| window.set_displays(DisplaysView { keep_open: true, ..Default::default() }), "displays revert-now");
        esc(&|| window.set_files(FilesView { incoming: true, ..Default::default() }), "files decline");
        esc(&|| window.set_files(FilesView { sending: true, ..Default::default() }), "files hide");
    }

    /// A click beside a dialog closes it as Esc does, also with something typed in it.
    #[test]
    fn a_click_beside_a_dialog_closes_it() {
        let (window, log) = dialogs();
        let taken = || log.borrow_mut().drain(..).collect::<Vec<_>>();

        window.set_add_open(true);
        click_beside(&window);
        assert_eq!(taken(), ["add-cancelled"]);
        window.set_share_open(true);
        click_beside(&window);
        assert_eq!(taken(), ["share-closed"]);
        window.set_confirm_open(true);
        click_beside(&window);
        assert_eq!(taken(), ["confirm-cancelled"]);
        window.set_page("displays".into());
        window.set_displays(DisplaysView { config_open: true, ..Default::default() });
        click_beside(&window);
        assert_eq!(taken(), ["displays close-config"]);

        join_hints(&window);
        window.set_join_open(true);
        press(&window, "x");
        assert_eq!(window.get_join_password(), "x");
        click_beside(&window);
        assert_eq!(taken(), ["join-cancelled"]);
        window.set_join_open(false);

        window.set_hostname_open(true);
        click_beside(&window);
        assert_eq!(taken(), ["hostname-cancelled"]);
        window.set_hostname_open(false);

        window.set_bt_rename_open(true);
        click_beside(&window);
        assert_eq!(taken(), ["bt rename-cancel"]);
    }

    /// Enter in the field of a one-field dialog accepts it.
    #[test]
    fn enter_accepts_a_dialog_with_one_field() {
        let (window, log) = dialogs();
        window.set_hostname_open(true);
        press(&window, "a");
        press(&window, Key::Return);
        assert_eq!(log.borrow_mut().drain(..).collect::<Vec<_>>(), ["hostname-save"]);

        join_hints(&window);
        window.set_join_open(true);
        // Not with an empty password.
        press(&window, Key::Return);
        assert!(window.get_join_open());
        press(&window, "x");
        press(&window, Key::Return);
        assert_eq!(log.borrow_mut().drain(..).collect::<Vec<_>>(), ["join-accepted"]);
    }

    /// A dialog takes the keyboard from the page while it's open, and gives it back when it
    /// closes, even when it was closed from Rust rather than by its own buttons.
    #[test]
    fn the_page_gets_the_keyboard_back_after_a_dialog() {
        let (window, log) = dialogs();
        press(&window, Key::DownArrow);
        assert_eq!(log.borrow_mut().drain(..).collect::<Vec<_>>(), ["move 1"]);

        window.set_page("displays".into());
        window.set_displays(DisplaysView { keep_open: true, ..Default::default() });
        press(&window, Key::DownArrow);
        assert!(log.borrow().is_empty());
        // The time runs out.
        window.set_displays(DisplaysView::default());
        mock_elapsed_time(Duration::from_millis(20));
        press(&window, Key::DownArrow);
        assert_eq!(log.borrow_mut().drain(..).collect::<Vec<_>>(), ["move 1"]);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use std::cell::RefCell;
    use std::rc::Rc;

    use i_slint_backend_testing::{AccessibleRole, ElementHandle, mock_elapsed_time};
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    use slint::{ComponentHandle, LogicalPosition, LogicalSize, Model, SharedString};

    use super::{App, BtPage, MainWindow, act, mark_failed, openconnect, view};

    /// An app with a saved AnyConnect VPN, selected, whose commands go to the receiver.
    fn with_a_vpn() -> (App, tokio::sync::mpsc::UnboundedReceiver<view::Command>) {
        let mut snap = view::tests::home();
        let kind = lituus_nm::ConnectionKind::Vpn {
            service: openconnect::SERVICE.into(),
            gateway: "vpn.uzh.ch".into(),
            protocol: "anyconnect".into(),
        };
        snap.connections.push(view::tests::saved("u-uzh", "UZH VPN", kind, "", None));
        let (commands, receiver) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App { snapshot: Some(snap), commands: Some(commands), ..App::default() };
        app.ui = view::UiState { page: view::Page::Vpn, selected: Some("conn:u-uzh".into()), ..Default::default() };
        (app, receiver)
    }

    /// Enter on a VPN whose sign-in window is open (or its switch in the popup) doesn't open a
    /// second window.
    #[test]
    fn connecting_while_signing_in_does_nothing() {
        let (mut app, mut commands) = with_a_vpn();
        app.signing_in = vec!["u-uzh".into()];
        act(&mut app, "connect");
        assert!(commands.try_recv().is_err());
        act(&mut app, "cancel-sign-in");
        assert!(matches!(commands.try_recv(), Ok(view::Command::CancelSignIn { uuid }) if uuid == "u-uzh"));
        app.signing_in.clear();
        act(&mut app, "connect");
        assert!(matches!(commands.try_recv(), Ok(view::Command::Activate { .. })));
    }

    /// Connect in the quick popup or the tray leaves the window on its page, with what was typed
    /// in its search: it moves to the row only for a password to type or something to confirm
    /// (R8-2).
    #[test]
    fn the_popup_connects_without_moving_the_window() {
        let (mut app, mut commands) = with_a_vpn();
        app.ui = view::UiState { page: view::Page::Sound, ..Default::default() };
        super::quick_act(&mut app, "conn:u-uzh");
        assert_eq!(app.ui.page, view::Page::Sound);
        assert!(matches!(commands.try_recv(), Ok(view::Command::Activate { .. })));
        assert_eq!(app.attempt, Some(("conn:u-uzh".into(), "UZH VPN".into())), "a failure names its row");
    }

    /// A sign-in that fails after minutes is reported against its VPN, not the network joined
    /// meanwhile.
    #[test]
    fn a_failed_sign_in_marks_its_own_row() {
        let (mut app, _commands) = with_a_vpn();
        app.attempt = Some(("wifi:Aster Café".into(), "Aster Café".into()));
        let target = Some(("conn:u-uzh".to_owned(), "UZH VPN".to_owned()));
        assert_eq!(mark_failed(&mut app, openconnect::CLOSED.into(), None, target), "UZH VPN");
        assert_eq!(app.message_title, "Couldn't sign in to UZH VPN");
        assert_eq!(app.ui.failed, Some(("conn:u-uzh".into(), openconnect::CLOSED.into())));
        // Without one, it's the last attempt's.
        mark_failed(&mut app, "The network rejected the password.".into(), None, None);
        assert_eq!(app.message_title, "Couldn't connect to Aster Café");
        assert_eq!(app.ui.failed.unwrap().0, "wifi:Aster Café");
    }

    fn press(window: &MainWindow, text: impl Into<SharedString>) {
        let text = text.into();
        window.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.window().dispatch_event(WindowEvent::KeyReleased { text });
        // The Tab a dialog presses again to send the focus round (connect_focus).
        mock_elapsed_time(Duration::ZERO);
    }

    /// The command palette (M10): its list's keys go to Rust before the search field sees them,
    /// and typing goes to the search; stepped into a row, ← → are the row's and the search waits.
    #[test]
    fn the_palette_takes_its_keys() {
        let window = window();
        let got = Rc::new(RefCell::new(Vec::<String>::new()));
        let g = got.clone();
        window.on_palette_key(move |key| g.borrow_mut().push(key.to_string()));
        let g = got.clone();
        window.on_palette_edited(move |text| g.borrow_mut().push(format!("typed {text}")));
        let row = |kind: &str, title: &str| super::PaletteRow {
            kind: kind.into(),
            title: title.into(),
            pre: title.into(),
            ..Default::default()
        };
        let view = |editing: bool| {
            window.global::<super::PaletteRows>().set_rows(super::model(vec![
                row("header", "SETTINGS · 1"),
                super::PaletteRow { selected: true, editing, ..row("choice", "Mode") },
            ]));
            super::PaletteView {
                open: true,
                editing,
                keys: super::model(vec![super::Hint::new("Esc", "Close")]),
                ..Default::default()
            }
        };
        window.set_palette_view(view(false));
        for key in [Key::DownArrow, Key::UpArrow, Key::Return, Key::Escape] {
            press(&window, key);
        }
        press(&window, "d");
        // Ctrl ↵ goes to the row's page.
        window.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Control.into() });
        press(&window, Key::Return);
        window.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Control.into() });
        assert_eq!(*got.borrow(), ["down", "up", "enter", "esc", "typed d", "ctrl-enter"]);
        assert_eq!(window.get_palette_query(), "d");

        got.borrow_mut().clear();
        window.set_palette_view(view(true));
        for key in [Key::RightArrow, Key::LeftArrow] {
            press(&window, key);
        }
        press(&window, "x");
        assert_eq!(*got.borrow(), ["right", "left"]);
        assert_eq!(window.get_palette_query(), "d", "the search waits while a row is stepped into");
    }

    /// The window with the sidebar filled in, as the app shows it.
    /// Without Hyprland, its pages don't open (the sidebar shows them turned off); with it, they do.
    /// The tray's and the quick popup's Settings open the page as the sidebar does, so it finds
    /// the package managers and the terminal (the Fable review's C1-2).
    #[test]
    fn the_tray_opens_settings_as_the_sidebar_does() {
        let window = window();
        let navigated = Rc::new(RefCell::new(Vec::new()));
        let n = navigated.clone();
        window.on_navigate(move |id| n.borrow_mut().push(id.to_string()));
        super::on_tray(&window, super::tray::Event::Settings);
        assert_eq!(*navigated.borrow(), ["settings"]);
    }

    #[test]
    fn pages_that_need_hyprland_dont_open_without_it() {
        let mut app = super::App::default();
        app.input.not_running = true;
        app.displays.not_running = true;
        let before = app.ui.page;
        for id in ["displays", "input", "keyboard", "mouse", "shortcuts"] {
            super::go(&mut app, id);
            assert_eq!(app.ui.page, before, "{id}");
        }
        super::go(&mut app, "bluetooth");
        assert_eq!(app.ui.page, super::view::Page::Bluetooth);
        app.input.not_running = false;
        super::go(&mut app, "shortcuts");
        assert_eq!(app.ui.page, super::view::Page::Shortcuts);
        let entries = super::nav_entries(&app);
        let off = |id: &str| entries.iter().find(|e| e.id == id).unwrap().off;
        assert_eq!((off("displays"), off("keyboard")), (super::NEEDS_HYPRLAND, ""));
    }

    fn window() -> MainWindow {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        super::bind_rows(&window);
        super::connect_focus(&window);
        let entries = super::nav_entries(&super::App::default());
        window.set_nav_groups(super::model(super::nav::groups(&entries, "", "wifi", &[])));
        window.set_hostname("thinkpad-x1".into());
        window.window().set_size(LogicalSize::new(1200.0, 760.0));
        window.show().unwrap();
        window
    }

    /// Whether the focus ring is drawn, and around an element with this accessible label (a
    /// text with the same words is one too).
    fn ring_on(window: &MainWindow, label: &str) -> bool {
        let Some(ring) = ElementHandle::find_by_element_id(window, "Focusable::ring").next() else { return false };
        let (r, rs) = (ring.absolute_position(), ring.size());
        ElementHandle::find_by_accessible_label(window, label).any(|e| {
            let (p, s) = (e.absolute_position(), e.size());
            let (cx, cy) = (p.x + s.width / 2.0, p.y + s.height / 2.0);
            r.x <= cx && cx <= r.x + rs.width && r.y <= cy && cy <= r.y + rs.height && rs.height <= s.height + 8.0
        })
    }

    /// Presses Tab until the ring is on `label`; how many presses that took.
    fn tab_to(window: &MainWindow, label: &str) -> usize {
        for n in 1..=120 {
            press(window, Key::Tab);
            if ring_on(window, label) {
                return n;
            }
        }
        panic!("Tab never reached {label}");
    }

    /// Presses ↓ (or ↑) until the ring is on `label`; how many presses that took.
    fn arrow_to(window: &MainWindow, key: Key, label: &str) -> usize {
        for n in 1..=30 {
            press(window, key);
            if ring_on(window, label) {
                return n;
            }
        }
        panic!("the arrow keys never reached {label}");
    }

    /// The sidebar's label for a page ("Bluetooth, 2 connected"), as its button reads it out.
    fn nav_label(window: &MainWindow, id: &str) -> String {
        let groups = window.get_nav_groups();
        let item = groups.iter().flat_map(|g| g.items.iter().collect::<Vec<_>>()).find(|i| i.id == id).unwrap();
        if item.sub.is_empty() { item.label.to_string() } else { format!("{}, {}", item.label, item.spoken) }
    }

    /// The sidebar's pages are one Tab stop, the current page; Settings, Airplane mode and the
    /// hostname come next, then the page. Shift+Tab comes back; ↑↓ move among the pages and Enter
    /// opens one; Space and Enter work the control with the ring, which is drawn only once the
    /// keyboard moved the focus.
    #[test]
    fn the_keyboard_reaches_the_sidebar_and_works_its_controls() {
        let window = window();
        let navigated = Rc::new(RefCell::new(Vec::new()));
        let n = navigated.clone();
        window.on_navigate(move |id| n.borrow_mut().push(id.to_string()));
        let airplane = Rc::new(RefCell::new(0));
        let a = airplane.clone();
        window.on_airplane_toggled(move || *a.borrow_mut() += 1);
        assert!(ElementHandle::find_by_element_id(&window, "Focusable::ring").next().is_none());

        // After the search field, the current page, and none of the others.
        assert_eq!(tab_to(&window, &nav_label(&window, "wifi")), 2);
        assert_eq!(tab_to(&window, "Settings"), 1);
        assert_eq!(tab_to(&window, "Airplane mode"), 1);
        // After the sidebar, the page: the hero's button. (The hostname moved to System.)
        assert_eq!(tab_to(&window, "Add a connection"), 1);

        press(&window, Key::Backtab);
        assert!(ring_on(&window, "Airplane mode"));
        press(&window, " ");
        assert_eq!(*airplane.borrow(), 1);
        // The switch keeps the focus, so Tab carries on from it.
        assert!(ring_on(&window, "Airplane mode"));
        press(&window, Key::Backtab);
        press(&window, Key::Return);
        assert_eq!(*navigated.borrow(), ["settings"]);

        // Back to the pages, and down them with the arrow keys: Enter opens the one with the ring.
        press(&window, Key::Backtab);
        assert!(ring_on(&window, &nav_label(&window, "wifi")));
        assert_eq!(arrow_to(&window, Key::DownArrow, &nav_label(&window, "vpn")), 2);
        press(&window, Key::UpArrow);
        assert!(ring_on(&window, &nav_label(&window, "wired")));
        press(&window, Key::Return);
        assert_eq!(*navigated.borrow(), ["settings", "wired"]);
        // The ends: ↑ on the first page stays there.
        arrow_to(&window, Key::UpArrow, &nav_label(&window, "network"));
        press(&window, Key::UpArrow);
        assert!(ring_on(&window, &nav_label(&window, "network")));
    }

    /// F6 goes from the page to the sidebar's current page, and from anywhere in the sidebar to
    /// the page's first control.
    #[test]
    fn f6_moves_between_the_sidebar_and_the_page() {
        let window = window();
        press(&window, Key::F6);
        assert!(ring_on(&window, &nav_label(&window, "wifi")));
        press(&window, Key::F6);
        assert!(ring_on(&window, "Add a connection"));
        press(&window, Key::F6);
        assert!(ring_on(&window, &nav_label(&window, "wifi")));
        // From the search field and the footer too.
        tab_to(&window, "Airplane mode");
        press(&window, Key::F6);
        assert!(ring_on(&window, "Add a connection"));
        press(&window, Key::F6);
        // The search button (the command palette's), just before the current page.
        press(&window, Key::Backtab);
        assert!(ring_on(&window, "Search settings, pages and actions"));
        press(&window, Key::F6);
        assert!(ring_on(&window, "Add a connection"));
        // Not out of a dialog.
        window.set_confirm_title("Forget Aster Café?".into());
        window.set_confirm_open(true);
        tab_to(&window, "Cancel");
        press(&window, Key::F6);
        assert!(ring_on(&window, "Cancel"));
    }

    /// Rust sends the sidebar again after every change, and Slint rebuilds its buttons: the
    /// focus moves to the rebuilt one instead of getting lost.
    #[test]
    fn a_rebuilt_sidebar_keeps_the_focus() {
        let window = window();
        let label = nav_label(&window, "bluetooth");
        tab_to(&window, &nav_label(&window, "wifi"));
        arrow_to(&window, Key::DownArrow, &label);
        let entries = super::nav_entries(&super::App::default());
        window.set_nav_groups(super::model(super::nav::groups(&entries, "", "wifi", &[])));
        assert!(ring_on(&window, &label));
        // And keeps it: the window doesn't take it for a control that's gone.
        for _ in 0..5 {
            mock_elapsed_time(std::time::Duration::from_millis(100));
        }
        assert!(ring_on(&window, &label));
    }

    /// As in a tree: ← on Network folds it, → unfolds it or, unfolded, goes to its first page,
    /// and ← on one of its pages goes back to it. The chevron is for the pointer, no Tab stop;
    /// the folded sidebar, rebuilt, keeps the focus on Network.
    #[test]
    fn the_keyboard_folds_network() {
        let window = window();
        let folds = Rc::new(RefCell::new(0));
        let f = folds.clone();
        window.on_nav_fold(move |id| {
            assert_eq!(id, "network");
            *f.borrow_mut() += 1;
        });
        let network = nav_label(&window, "network");
        tab_to(&window, &nav_label(&window, "wifi"));
        press(&window, Key::LeftArrow);
        assert!(ring_on(&window, &network));
        assert_eq!(*folds.borrow(), 0);
        press(&window, Key::LeftArrow);
        assert_eq!(*folds.borrow(), 1);
        // Still unfolded here (the app would fold it): → goes to its first page.
        press(&window, Key::RightArrow);
        assert!(ring_on(&window, &nav_label(&window, "wifi")));
        press(&window, Key::Tab);
        assert!(!ring_on(&window, "Network pages, expanded"));
        press(&window, Key::Backtab);
        press(&window, Key::LeftArrow);
        let entries = super::nav_entries(&super::App::default());
        window.set_nav_groups(super::model(super::nav::groups(&entries, "", "wifi", &["network".to_owned()])));
        assert!(ring_on(&window, &nav_label(&window, "network")));
        // Folded: → unfolds.
        press(&window, Key::RightArrow);
        assert_eq!(*folds.borrow(), 2);
    }

    #[test]
    fn the_arrow_keys_move_a_segmented_control() {
        let window = window();
        window.set_page("hotspot".into());
        window.set_hotspot_available(true);
        tab_to(&window, "Band");
        press(&window, Key::RightArrow);
        assert_eq!(window.get_hotspot_band(), 1);
        press(&window, Key::RightArrow);
        press(&window, Key::RightArrow);
        assert_eq!(window.get_hotspot_band(), 2);
        press(&window, Key::LeftArrow);
        assert_eq!(window.get_hotspot_band(), 1);
    }

    #[test]
    fn a_select_opens_with_space_and_moves_with_the_arrows() {
        let window = window();
        window.set_join_mode("hidden".into());
        window.set_join_securities(super::model(vec!["None".into(), "WPA2 Personal".into(), "WPA3 Personal".into()]));
        window.set_join_password_hints(super::model(vec![SharedString::new(); 3]));
        window.set_join_storage_hints(super::model(vec![SharedString::new(); 3]));
        window.set_join_open(true);
        tab_to(&window, "Security");
        press(&window, " ");
        press(&window, Key::DownArrow);
        press(&window, Key::DownArrow);
        press(&window, Key::Return);
        assert_eq!(window.get_join_security(), 2);
        // Esc closes the list and keeps the choice.
        press(&window, Key::Return);
        press(&window, Key::UpArrow);
        press(&window, Key::Escape);
        assert_eq!(window.get_join_security(), 2);
        assert!(window.get_join_open());
    }

    /// The single-letter keys work wherever the focus is on the page, but not while typing.
    #[test]
    fn shortcuts_wait_while_a_text_field_has_the_focus() {
        let window = window();
        window.set_page("bluetooth".into());
        let keys = Rc::new(RefCell::new(Vec::new()));
        let k = keys.clone();
        window.on_bt_act(move |verb, arg| k.borrow_mut().push(format!("{verb} {arg}")));
        press(&window, "p");
        assert_eq!(*keys.borrow(), ["key p"]);
        // On a control.
        tab_to(&window, "Airplane mode");
        press(&window, "p");
        assert_eq!(*keys.borrow(), ["key p", "key p"]);
        // In the command palette's search field: typed, not a shortcut.
        window.set_palette_view(super::PaletteView { open: true, ..Default::default() });
        press(&window, "s");
        press(&window, "p");
        assert_eq!(*keys.borrow(), ["key p", "key p"]);
        assert_eq!(window.get_palette_query(), "sp");
        // Closed, the window has the keys again.
        window.set_palette_view(super::PaletteView::default());
        press(&window, "p");
        assert_eq!(*keys.borrow(), ["key p", "key p", "key p"]);
    }

    /// A dialog's button closes the dialog and goes with it: the window takes the focus back,
    /// so its keys work again.
    #[test]
    fn the_window_takes_the_focus_when_the_focused_control_goes() {
        let window = window();
        window.set_page("bluetooth".into());
        let keys = Rc::new(RefCell::new(Vec::new()));
        let k = keys.clone();
        window.on_bt_act(move |verb, arg| k.borrow_mut().push(format!("{verb} {arg}")));
        let weak = window.as_weak();
        window.on_confirm_cancelled(move || weak.unwrap().set_confirm_open(false));
        window.set_confirm_title("Forget Aster Café?".into());
        window.set_confirm_open(true);
        tab_to(&window, "Cancel");
        press(&window, " ");
        assert!(!window.get_confirm_open());
        // Drawing the window removes the dialog, as the next frame does.
        assert!(ElementHandle::find_by_accessible_label(&window, "Forget Aster Café?").next().is_none());
        for _ in 0..5 {
            mock_elapsed_time(std::time::Duration::from_millis(100));
        }
        press(&window, "p");
        assert_eq!(*keys.borrow(), ["key p"]);
    }

    /// The same in a `Modal` (#41's dialogs), which takes the focus when it opens: round its
    /// field and buttons, and back to the control that opened it after Esc.
    #[test]
    fn tab_stays_in_a_modal_and_the_focus_comes_back() {
        let window = window();
        let weak = window.as_weak();
        window.on_hostname_cancelled(move || weak.unwrap().set_hostname_open(false));
        tab_to(&window, "Airplane mode");
        window.set_hostname_input("thinkpad-x1".into());
        window.set_hostname_open(true);
        mock_elapsed_time(Duration::ZERO);
        // The name has the focus; Tab goes to the network name, the buttons, and round.
        press(&window, Key::Tab);
        press(&window, Key::Tab);
        assert!(ring_on(&window, "Cancel"));
        press(&window, Key::Tab);
        assert!(ring_on(&window, "Save"));
        press(&window, Key::Tab);
        press(&window, Key::Tab);
        press(&window, Key::Tab);
        assert!(ring_on(&window, "Cancel"));
        // Back past the two fields, round to the last button.
        press(&window, Key::Backtab);
        press(&window, Key::Backtab);
        press(&window, Key::Backtab);
        assert!(ring_on(&window, "Save"));
        press(&window, Key::Escape);
        assert!(!window.get_hostname_open());
        mock_elapsed_time(Duration::ZERO);
        assert!(ring_on(&window, "Airplane mode"));
    }

    /// Tab and Shift+Tab go round a dialog's controls instead of on to the page behind it, and
    /// when the dialog closes, the control that had the focus before gets it back.
    #[test]
    fn tab_stays_in_a_dialog_and_the_focus_comes_back() {
        let window = window();
        window.set_page("bluetooth".into());
        tab_to(&window, "Airplane mode");
        window.set_confirm_title("Forget Aster Café?".into());
        window.set_confirm_button("Forget".into());
        window.set_confirm_open(true);
        tab_to(&window, "Cancel");
        press(&window, Key::Tab);
        assert!(ring_on(&window, "Forget"));
        // Past the last button: round to the first, not to the sidebar.
        press(&window, Key::Tab);
        assert!(ring_on(&window, "Cancel"));
        press(&window, Key::Backtab);
        assert!(ring_on(&window, "Forget"));
        press(&window, Key::Backtab);
        assert!(ring_on(&window, "Cancel"));
        for _ in 0..6 {
            press(&window, Key::Tab);
            assert!(ring_on(&window, "Cancel") || ring_on(&window, "Forget"));
        }
        window.set_confirm_open(false);
        // The next turn of the event loop.
        mock_elapsed_time(Duration::ZERO);
        assert!(ring_on(&window, "Airplane mode"));
        // And it stays there: the window doesn't take it for the button that went.
        for _ in 0..5 {
            mock_elapsed_time(Duration::from_millis(100));
        }
        assert!(ring_on(&window, "Airplane mode"));
    }

    /// Widening the window must not show the closed editor in the new space, not even while
    /// the editor's slide animation would be running.
    #[test]
    fn the_closed_editor_stays_out_of_sight_when_the_window_grows() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.window().set_size(LogicalSize::new(1040.0, 700.0));
        window.show().unwrap();
        // Where the editor is, if it's drawn at all (a hidden element isn't found).
        let editor =
            || ElementHandle::find_by_element_id(&window, "Editor::sheet").next().map(|e| e.absolute_position().x);
        assert_eq!(editor(), None);

        window.window().set_size(LogicalSize::new(1600.0, 700.0));
        for _ in 0..5 {
            assert_eq!(editor(), None);
            mock_elapsed_time(Duration::from_millis(50));
        }

        // Opening it still slides it in, to the page under the hero.
        window.set_editor_open(true);
        mock_elapsed_time(Duration::from_millis(50));
        let page = ElementHandle::find_by_element_id(&window, "MainWindow::page-scroll").next().expect("the page");
        let x = editor().expect("the editor is shown");
        assert!(page.absolute_position().x < x && x < 1600.0, "{x}");
        mock_elapsed_time(Duration::from_millis(500));
        assert_eq!(editor(), Some(page.absolute_position().x));
    }

    /// The editor covers the card it was opened from: the details card for Edit, if the editor
    /// fits in it, and otherwise (or from the hero) the page under the hero. Clicks beside it
    /// go nowhere.
    #[test]
    fn the_editor_covers_the_card_it_was_opened_from() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        let selected = Rc::new(RefCell::new(Vec::new()));
        let s = selected.clone();
        window.on_select(move |id| s.borrow_mut().push(id.to_string()));
        window.set_sections(super::model(vec![super::Section {
            title: "ENP3S0".into(),
            rows: super::model(wifi_rows(3, 0)),
        }]));
        window.set_has_details(true);
        let edit = super::Action { id: "edit".into(), label: "Edit".into(), kind: "secondary".into(), enabled: true };
        window.set_details(super::Details {
            title: "Wired connection 1".into(),
            actions: super::model(vec![edit]),
            ..Default::default()
        });
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        window.show().unwrap();
        mock_elapsed_time(Duration::ZERO);
        let bounds = |e: ElementHandle| {
            let (at, size) = (e.absolute_position(), e.size());
            [at.x, at.y, size.width, size.height].map(f32::round)
        };
        let find = |id: &str| ElementHandle::find_by_element_id(&window, id).next();
        let sheet = || find("Editor::sheet").map(bounds);
        let page = || find("MainWindow::page-scroll").map(bounds).expect("the page");
        let details = || ElementHandle::find_by_element_type_name(&window, "DetailsPane").next().map(bounds);
        let press = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
                .expect(label)
                .invoke_accessible_default_action()
        };
        let open = |open: bool| {
            window.set_editor_open(open);
            mock_elapsed_time(Duration::from_millis(500));
        };

        // Edit in the owner's window: over the details card, with the list beside it.
        press("Edit");
        open(true);
        assert_eq!(sheet(), details());
        let list = find("MainWindow::list-card").map(bounds).expect("the list");
        assert!(list[0] + list[2] < sheet().unwrap()[0], "{list:?} {:?}", sheet());
        // A click on the list beside it selects nothing.
        let position = LogicalPosition::new(list[0] + 60.0, list[1] + 40.0);
        window.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        window.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
        assert!(selected.borrow().is_empty(), "{:?}", selected.borrow());

        // A smaller window: the details card is narrower than the editor's form, so the editor
        // covers the list and the details.
        window.window().set_size(LogicalSize::new(1200.0, 760.0));
        mock_elapsed_time(Duration::from_millis(50));
        assert!(details().unwrap()[2] < 736.0);
        assert_eq!(sheet(), Some(page()));
        open(false);
        assert_eq!(sheet(), None);

        // From the hero, even in a wide window: the page under the hero.
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        press("Add a connection");
        open(true);
        assert_eq!(sheet(), Some(page()));
        assert!(page()[1] > 0.0 && page()[2] > details().unwrap()[2]);
        open(false);

        // It takes the keyboard as it opens, before it has slid in: Esc closes it.
        let backs = Rc::new(RefCell::new(0));
        let b = backs.clone();
        window.on_editor_back(move || *b.borrow_mut() += 1);
        window.set_editor_open(true);
        mock_elapsed_time(Duration::ZERO);
        mock_elapsed_time(Duration::from_millis(300));
        window.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Escape.into() });
        window.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Escape.into() });
        assert_eq!(*backs.borrow(), 1);

        // With unapplied edits, Esc and the back arrow ask first (D-77): Keep editing stays,
        // Discard goes back.
        window.set_editor_unapplied(true);
        let esc = || {
            window.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Escape.into() });
            window.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Escape.into() });
            mock_elapsed_time(Duration::from_millis(50));
        };
        let asking = || ElementHandle::find_by_accessible_label(&window, "Discard your changes?").next().is_some();
        esc();
        assert!(asking());
        assert_eq!(*backs.borrow(), 1);
        press("Keep editing");
        mock_elapsed_time(Duration::from_millis(50));
        assert!(!asking());
        assert_eq!(*backs.borrow(), 1);
        // Esc in the question keeps editing too, and the editor has the keyboard again.
        esc();
        assert!(asking());
        esc();
        assert!(!asking());
        esc();
        assert!(asking(), "the editor has the keyboard back");
        press("Keep editing");
        mock_elapsed_time(Duration::from_millis(50));
        press("Back");
        mock_elapsed_time(Duration::from_millis(50));
        assert!(asking());
        press("Discard");
        assert_eq!(*backs.borrow(), 2);
    }

    /// A wide window's width goes to the list, also when it shows an empty state (Wi-Fi off) and
    /// there are no details beside it.
    #[test]
    fn the_network_list_fills_a_wide_window_when_empty() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.set_empty_icon("wifi-off".into());
        window.set_empty_title("Wi-Fi is off".into());
        window.set_empty_text("Wired and VPN connections keep working.".into());
        window.set_empty_action("Turn on Wi-Fi".into());
        window.set_has_details(false);
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        window.show().unwrap();
        let list =
            ElementHandle::find_by_element_id(&window, "MainWindow::list-card").next().expect("the list is shown");
        // The window less the sidebar (250) and the page's padding (44).
        assert!(list.size().width > 1600.0, "{}", list.size().width);
    }

    /// Sound chooses the output and the input from a list each, with no button per device; in
    /// the owner's window the volume slider and the lists keep their own widths.
    #[test]
    fn sound_devices_are_chosen_from_a_list() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.set_page("sound".into());
        let names = |n: &[&str]| super::model(n.iter().map(|&n| SharedString::from(n)).collect());
        window.set_sound(super::SoundView {
            state: "list".into(),
            outputs_names: names(&["Speakers", "Samsung TV (HDMI)", "Sony WH-1000XM5"]),
            outputs_details: names(&["Built in · Speakers", "TV or monitor", "Bluetooth"]),
            output: 1,
            inputs_names: names(&["Blue Yeti"]),
            inputs_details: names(&["USB"]),
            input: 0,
            out_volume: 0.5,
            has_balance: true,
            max: 1.0,
            ..super::SoundView::default()
        });
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        window.show().unwrap();
        // The control, not its label's text.
        let control = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .find(|e| e.accessible_role() != Some(AccessibleRole::Text))
                .expect(label)
        };
        let width = |label: &str| control(label).size().width;
        assert!(width("Output device") <= 240.0, "{}", width("Output device"));
        assert!(width("Input device") <= 240.0, "{}", width("Input device"));
        assert!(width("Output volume") <= 640.0, "{}", width("Output volume"));
        assert!(ElementHandle::find_by_accessible_label(&window, "Use").next().is_none());
        assert_eq!(control("Output device").accessible_role(), Some(AccessibleRole::Combobox));
        assert_eq!(control("Output device").accessible_value().as_deref(), Some("Samsung TV (HDMI)"));

        // With no card left, the Cards view goes and the page shows the devices.
        window.set_sound_tab(1);
        super::sound::render(&window, &super::sound::State::default());
        assert_eq!(window.get_sound_tab(), 0);
    }

    /// The apps playing and recording sit beside Output and Input in the owner's window and
    /// under them in a narrower one (S-157); a recording's row has its own mute, volume and
    /// input, and its clicks go to Rust as recordings.
    #[test]
    fn sound_apps_sit_beside_the_devices_or_under_them() {
        use super::SoundApp;
        let window = window();
        window.set_page("sound".into());
        let names = |n: &[&str]| super::model(n.iter().map(|&n| SharedString::from(n)).collect());
        let app = |id: &str, name: &str, output: i32| SoundApp {
            id: id.into(),
            name: name.into(),
            sub: "Voice".into(),
            volume: 0.8,
            output,
            ..Default::default()
        };
        window.set_sound(super::SoundView {
            state: "list".into(),
            outputs_names: names(&["Speakers", "Sony WH-1000XM5"]),
            output: 0,
            inputs_names: names(&["Blue Yeti"]),
            input: 0,
            apps_line: "1 playing".into(),
            recordings_line: "2 recording".into(),
            record_from: names(&["Blue Yeti", "Monitor of Speakers"]),
            max: 1.0,
            ..super::SoundView::default()
        });
        let rows = window.global::<super::SoundRows>();
        rows.set_apps(super::model(vec![app("7", "Firefox", 1)]));
        rows.set_recordings(super::model(vec![app("90", "Discord", 0), app("91", "OBS Studio", 1)]));
        let acts = Rc::new(RefCell::new(Vec::<String>::new()));
        let a = acts.clone();
        window.on_sound_act(move |verb, id, v| a.borrow_mut().push(format!("{verb} {id} {v:.2}")));
        let at = |label: &str, role: AccessibleRole| control(&window, label, role).absolute_position();

        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        let (device, firefox) =
            (at("Output device", AccessibleRole::Combobox), at("Firefox volume", AccessibleRole::Slider));
        // Right of the output's list, which ends its card.
        let beside = |device: slint::LogicalPosition, firefox: slint::LogicalPosition| {
            firefox.x > device.x + control(&window, "Output device", AccessibleRole::Combobox).size().width
        };
        assert!(beside(device, firefox), "beside: {device:?} {firefox:?}");
        assert!(firefox.y < at("Input device", AccessibleRole::Combobox).y, "the apps start at the top");
        // Recording, under the apps playing.
        let discord = at("Discord recording volume", AccessibleRole::Slider);
        assert!(discord.y > firefox.y && (discord.x - firefox.x).abs() < 1.0, "{discord:?} {firefox:?}");
        assert_eq!(
            control(&window, "Input for OBS Studio", AccessibleRole::Combobox).accessible_value().as_deref(),
            Some("Monitor of Speakers")
        );
        control(&window, "Mute Discord recording", AccessibleRole::Button).invoke_accessible_default_action();
        control(&window, "OBS Studio recording volume", AccessibleRole::Slider).invoke_accessible_increment_action();
        control(&window, "Mute Firefox", AccessibleRole::Button).invoke_accessible_default_action();
        assert_eq!(*acts.borrow(), ["rec-mute 90 0.00", "rec-volume 91 0.85", "app-mute 7 0.00"]);

        // A 1200 px window still has the two columns (D-55); the device cards give way first.
        window.window().set_size(LogicalSize::new(1200.0, 760.0));
        let (device, firefox) =
            (at("Output device", AccessibleRole::Combobox), at("Firefox volume", AccessibleRole::Slider));
        assert!(beside(device, firefox), "beside at 1200 px: {device:?} {firefox:?}");
        assert!(control(&window, "Output device", AccessibleRole::Combobox).size().width >= 140.0);

        // The smallest window: Output, Input, then the apps, one under the other.
        window.window().set_size(LogicalSize::new(1040.0, 760.0));
        let (device, input) =
            (at("Output device", AccessibleRole::Combobox), at("Input device", AccessibleRole::Combobox));
        let firefox = at("Firefox volume", AccessibleRole::Slider);
        assert!(device.y < input.y && input.y < firefox.y, "stacked: {device:?} {input:?} {firefox:?}");
    }

    /// Power on a laptop (S-181): the profile in the hero, the battery's charge limit, the idle
    /// times, the lid and the power button; a choice goes to Rust.
    #[test]
    fn the_power_page_shows_a_laptops_controls() {
        let window = window();
        window.set_page("power".into());
        let mut state = super::power::State::default();
        state.snapshot = Some(lituus_power::Snapshot {
            profiles: Some(lituus_power::Profiles {
                active: "balanced".into(),
                available: vec!["power-saver".into(), "balanced".into(), "performance".into()],
                degraded: String::new(),
            }),
            batteries: vec![lituus_power::Battery {
                percent: 64.0,
                charge_limit: Some(lituus_power::ChargeLimit { enabled: true, end: 80 }),
                ..Default::default()
            }],
            charge: Some(lituus_power::Charge { percent: 64.0, ..Default::default() }),
            lid: true,
            ..Default::default()
        });
        state.hypridle = true;
        state.lockers = vec!["hyprlock".into()];
        window.set_power(super::power::view(&state));
        let acts = Rc::new(RefCell::new(Vec::<String>::new()));
        let a = acts.clone();
        window.on_power_act(move |verb, value| a.borrow_mut().push(format!("{verb} {value}")));
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        let profile = control(&window, "Power profile", AccessibleRole::RadioGroup);
        let options: Vec<String> = profile
            .query_descendants()
            .match_accessible_role(AccessibleRole::RadioButton)
            .find_all()
            .iter()
            .filter_map(|e| e.accessible_label().map(|l| l.to_string()))
            .collect();
        assert_eq!(options, ["Power saver", "Balanced", "Performance"]);
        control(&window, "Limit charging to 80 %", AccessibleRole::Switch);
        control(&window, "Lock", AccessibleRole::Combobox);
        // One lock screen: nothing to choose, and it looks it.
        let locker = control(&window, "Lock screen", AccessibleRole::Combobox);
        assert_eq!(locker.accessible_enabled(), Some(false));
        control(&window, "On battery", AccessibleRole::RadioGroup);
        control(&window, "Power button", AccessibleRole::RadioGroup);
        ElementHandle::find_by_accessible_label(&window, "Performance")
            .find(|e| e.accessible_role() == Some(AccessibleRole::RadioButton))
            .unwrap()
            .invoke_accessible_default_action();
        assert_eq!(*acts.borrow(), ["profile 2"]);
        // The dotfiles' hypridle.conf, and Hyprland not loading Lituus's file: the same Set up…
        // in the idle card and above the page.
        state.idle_owner = lituus_fs::Owner::Theirs;
        state.not_loaded = true;
        window.set_power(super::power::view(&state));
        let setups = ElementHandle::find_by_accessible_label(&window, "Set up…")
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .count();
        assert_eq!(setups, 2);
        state.idle_owner = lituus_fs::Owner::Missing;
        state.not_loaded = false;
        // A desktop has no lid and no battery card.
        state.snapshot.as_mut().unwrap().batteries.clear();
        state.snapshot.as_mut().unwrap().charge = None;
        state.snapshot.as_mut().unwrap().lid = false;
        window.set_power(super::power::view(&state));
        assert!(ElementHandle::find_by_accessible_label(&window, "On battery").next().is_none());
        assert!(ElementHandle::find_by_accessible_label(&window, "Limit charging to 80 %").next().is_none());
        control(&window, "Power button", AccessibleRole::RadioGroup);
    }

    /// Night light (S-177): the switch in the hero, the temperature and the schedule; without
    /// hyprsunset, how to install it.
    #[test]
    fn the_night_light_page_offers_the_switch_temperature_and_schedule() {
        let window = window();
        window.set_page("night-light".into());
        let state = super::night::State {
            installed: true,
            enabled: true,
            temperature: 4000,
            schedule: "sun".into(),
            zone: "Europe/Zurich".into(),
            zone_place: Some((47.38, 8.54)),
            day: 329,
            offset: 60,
            now: 23 * 60,
            ..Default::default()
        };
        window.set_night(super::night::view(&state));
        let acts = Rc::new(RefCell::new(Vec::<String>::new()));
        let a = acts.clone();
        window.on_night_act(move |verb, value, text| a.borrow_mut().push(format!("{verb} {value} {text}")));
        assert_eq!(control(&window, "Night light", AccessibleRole::Switch).accessible_checked(), Some(true));
        assert_eq!(
            control(&window, "Temperature", AccessibleRole::Slider).accessible_value().as_deref(),
            Some("4000 K")
        );
        control(&window, "Location", AccessibleRole::RadioGroup);
        ElementHandle::find_by_accessible_label(&window, "Fixed times")
            .find(|e| e.accessible_role() == Some(AccessibleRole::RadioButton))
            .unwrap()
            .invoke_accessible_default_action();
        assert_eq!(*acts.borrow(), ["schedule 1 "]);
        // All the time is Turn on's third choice; with it, no place or times to set.
        ElementHandle::find_by_accessible_label(&window, "All the time")
            .find(|e| e.accessible_role() == Some(AccessibleRole::RadioButton))
            .unwrap()
            .invoke_accessible_default_action();
        assert_eq!(acts.borrow().last().map(String::as_str), Some("schedule 2 "));
        window.set_night(super::night::view(&super::night::State { always: true, ..state }));
        assert!(ElementHandle::find_by_accessible_label(&window, "Location").next().is_none());
        assert!(ElementHandle::find_by_accessible_label(&window, "Hold to compare").next().is_none());
        // Without hyprsunset: the alert, and the cards greyed out (D-84), no install command.
        window.set_night(super::night::view(&super::night::State { installed: false, ..Default::default() }));
        assert!(ElementHandle::find_by_accessible_label(&window, "hyprsunset isn't installed").next().is_some());
        let temperature = ElementHandle::find_by_accessible_label(&window, "Temperature")
            .find(|e| e.accessible_role() == Some(AccessibleRole::Slider))
            .expect("the temperature, greyed out");
        assert_eq!(temperature.accessible_enabled(), Some(false));
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Night light")
                .find(|e| e.accessible_role() == Some(AccessibleRole::Switch))
                .and_then(|s| s.accessible_enabled()),
            Some(false)
        );
    }

    /// Printers (S-186, S-217, S-218): the list, the queue with Cancel, the defaults; Make default on
    /// a printer that isn't the default; without CUPS, the command that starts it.
    #[test]
    fn the_printers_page_shows_the_queue_and_the_defaults() {
        let window = window();
        window.set_page("printers".into());
        let mut state = super::printers::tests::sample();
        super::printers::render(&window, &state);
        let acts = Rc::new(RefCell::new(Vec::<String>::new()));
        let a = acts.clone();
        window.on_printers_act(move |verb, value, text| a.borrow_mut().push(format!("{verb} {value} {text}")));
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        assert_eq!(control(&window, "Paper", AccessibleRole::Combobox).accessible_value().as_deref(), Some("A4"));
        assert_eq!(
            control(&window, "Two-sided", AccessibleRole::Combobox).accessible_value().as_deref(),
            Some("Long edge (book)")
        );
        control(&window, "Quality", AccessibleRole::Combobox);
        assert!(ElementHandle::find_by_accessible_label(&window, "Make default").next().is_none());
        control(&window, "Cancel invoice-2026-11.pdf", AccessibleRole::Button).invoke_accessible_default_action();
        control(&window, "Print a test page", AccessibleRole::Button).invoke_accessible_default_action();
        control(&window, "Remove", AccessibleRole::Button).invoke_accessible_default_action();
        ElementHandle::find_by_accessible_label(&window, "HP OfficeJet Pro 8020, Not found on the network")
            .find(|e| e.accessible_role() == Some(AccessibleRole::ListItem))
            .unwrap()
            .invoke_accessible_default_action();
        // A printer that isn't the user's default: Make default in its header (D-69).
        state.selected = Some("HP".into());
        super::printers::render(&window, &state);
        control(&window, "Make default", AccessibleRole::Button).invoke_accessible_default_action();
        assert_eq!(*acts.borrow(), ["cancel 4 ", "test-page 0 ", "remove 0 ", "select 0 HP", "make-default 0 "]);
        // No CUPS: the command that starts it.
        let mut none = super::printers::State { loaded: true, ..Default::default() };
        none.read.not_running = true;
        none.read.installed = true;
        super::printers::render(&window, &none);
        assert!(
            ElementHandle::find_by_accessible_label(&window, "sudo systemctl enable --now cups.socket")
                .next()
                .is_some()
        );
    }

    /// Someone who can't change printers is told so with no printers yet too: there the
    /// greyed-out "Add a printer…" is all the page has, and nothing else says why (R1-3).
    #[test]
    fn the_printers_page_says_who_cant_change_them_with_no_printers_too() {
        let window = window();
        window.set_page("printers".into());
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        let mut state = super::printers::State { loaded: true, ..Default::default() };
        state.read.access = lituus_print::Access::None;
        super::printers::render(&window, &state);
        let says = |title: &str| ElementHandle::find_by_accessible_label(&window, title).next().is_some();
        assert!(says("No printers yet"));
        assert!(says("You can't change printers"));
        state.read.access = lituus_print::Access::PkHelper;
        super::printers::render(&window, &state);
        assert!(says("No password prompt is running"));
        state.read.agent = true;
        super::printers::render(&window, &state);
        assert!(!says("No password prompt is running") && !says("You can't change printers"));
    }

    /// Date & language (S-183, S-184): set automatically, the zone and its picker, the language and
    /// the formats; without a polkit agent, the warning and every control greyed out (D-86).
    #[test]
    fn the_date_page_offers_the_zone_time_and_language() {
        let window = window();
        window.set_page("date-language".into());
        let mut state = super::datetime::State { loaded: true, ..Default::default() };
        state.read.clock =
            Some(super::datetime::Clock { zone: "Europe/Zurich".into(), ntp: true, can_ntp: true, synced: true });
        state.read.locale = vec!["LANG=en_GB.UTF-8".into()];
        state.read.locales = vec!["de_CH.UTF-8".into(), "en_GB.UTF-8".into()];
        state.read.zones = vec![("Europe/London".into(), "UTC".into()), ("Europe/Zurich".into(), "UTC+1".into())];
        state.read.agent = true;
        window.set_date(super::datetime::view(&state));
        let acts = Rc::new(RefCell::new(Vec::<String>::new()));
        let a = acts.clone();
        window.on_date_act(move |verb, value, text| a.borrow_mut().push(format!("{verb} {value} {text}")));
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        assert_eq!(control(&window, "Set automatically", AccessibleRole::Switch).accessible_checked(), Some(true));
        assert_eq!(
            control(&window, "Time zone", AccessibleRole::Combobox).accessible_value().as_deref(),
            Some("Europe/Zurich")
        );
        control(&window, "Time zone", AccessibleRole::Combobox).invoke_accessible_default_action();
        control(&window, "Language", AccessibleRole::Combobox);
        control(&window, "Formats", AccessibleRole::Combobox);
        assert!(ElementHandle::find_by_accessible_label(&window, "No password prompt is running").next().is_none());
        // The picker: the zones, the one in use ticked; a pick goes to Rust.
        state.picking = true;
        window.set_date(super::datetime::view(&state));
        ElementHandle::find_by_accessible_label(&window, "Europe/London")
            .find(|e| e.accessible_role() == Some(AccessibleRole::ListItem))
            .unwrap()
            .invoke_accessible_default_action();
        assert_eq!(*acts.borrow(), ["zone-open 0 ", "zone 0 Europe/London"]);
        // No agent: the warning first, everything greyed out, and no install command.
        state.picking = false;
        state.read.agent = false;
        window.set_date(super::datetime::view(&state));
        assert!(ElementHandle::find_by_accessible_label(&window, "No password prompt is running").next().is_some());
        for (label, role) in [
            ("Set automatically", AccessibleRole::Switch),
            ("Time zone", AccessibleRole::Combobox),
            ("Language", AccessibleRole::Combobox),
            ("Formats", AccessibleRole::Combobox),
        ] {
            assert_eq!(control(&window, label, role).accessible_enabled(), Some(false), "{label}");
        }
        assert!(ElementHandle::find_by_accessible_label(&window, "sudo pacman -S hyprpolkitagent").next().is_none());
    }

    /// Accessibility (S-185): text size, contrast, motion, the cursor size (Appearance's), the
    /// zoom and the screen reader; without Orca, an alert and the reader greyed out (D-84).
    #[test]
    fn the_accessibility_page_offers_seeing_zoom_and_the_reader() {
        let window = window();
        window.set_page("accessibility".into());
        let state = super::accessibility::State {
            loaded: true,
            gsettings: true,
            choices: super::accessibility::Choices {
                text: 125,
                contrast: false,
                reduce_motion: true,
                zoom: 1.5,
                keys: [true, false, true],
            },
            orca: true,
            clashes: ["hyprland.lua, line 212".into(), String::new(), String::new()],
            ..Default::default()
        };
        let appearance = super::appearance::State {
            look: Some(super::appearance::Look { cursor_size: 24, ..Default::default() }),
            ..Default::default()
        };
        window.set_access(super::accessibility::view(&state, &appearance));
        let acts = Rc::new(RefCell::new(Vec::<String>::new()));
        let a = acts.clone();
        window.on_access_act(move |verb, value| a.borrow_mut().push(format!("{verb} {value}")));
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        assert_eq!(
            control(&window, "Text size", AccessibleRole::Combobox).accessible_value().as_deref(),
            Some("125 %")
        );
        assert_eq!(control(&window, "Reduce motion", AccessibleRole::Switch).accessible_checked(), Some(true));
        assert_eq!(control(&window, "Cursor size", AccessibleRole::Combobox).accessible_value().as_deref(), Some("24"));
        assert_eq!(control(&window, "Zoom", AccessibleRole::Slider).accessible_value().as_deref(), Some("1.5×"));
        control(&window, "High contrast", AccessibleRole::Switch).invoke_accessible_default_action();
        control(&window, "Screen reader", AccessibleRole::Switch).invoke_accessible_default_action();
        // A switch for each key (D-115), and where the user's config uses one too.
        assert_eq!(control(&window, "Zoom in with Super =", AccessibleRole::Switch).accessible_checked(), Some(true));
        assert_eq!(control(&window, "Zoom out with Super -", AccessibleRole::Switch).accessible_checked(), Some(false));
        control(&window, "Zoom out with Super -", AccessibleRole::Switch).invoke_accessible_default_action();
        control(&window, "Turn the screen reader on and off with Super Alt S", AccessibleRole::Switch)
            .invoke_accessible_default_action();
        assert_eq!(*acts.borrow(), ["contrast 0", "reader 0", "key 1", "key 2"]);
        assert!(
            ElementHandle::find_by_accessible_label(&window, "Your config uses Super = too: hyprland.lua, line 212")
                .next()
                .is_some()
        );
        assert!(ElementHandle::find_by_accessible_label(&window, "Orca isn't installed.").next().is_none());
        // Without Orca: the alert, and the switch greyed out.
        let state = super::accessibility::State { orca: false, ..state };
        window.set_access(super::accessibility::view(&state, &appearance));
        assert!(ElementHandle::find_by_accessible_label(&window, "Orca isn't installed.").next().is_some());
        assert_eq!(control(&window, "Screen reader", AccessibleRole::Switch).accessible_enabled(), Some(false));
    }

    /// Appearance (S-176): the apps' style in the hero, the themes and fonts as lists; a choice
    /// goes to Rust.
    #[test]
    fn the_appearance_page_offers_the_style_themes_and_fonts() {
        let window = window();
        window.set_page("appearance".into());
        let state = super::appearance::State {
            look: Some(super::appearance::Look { scheme: "prefer-dark".into(), ..Default::default() }),
            installed: super::appearance::Installed {
                gtk: vec!["Adwaita".into(), "adw-gtk3-dark".into()],
                ..Default::default()
            },
            gsettings: true,
            ..Default::default()
        };
        window.set_appearance(super::appearance::view(&state));
        let acts = Rc::new(RefCell::new(Vec::<String>::new()));
        let a = acts.clone();
        window.on_appearance_act(move |verb, value| a.borrow_mut().push(format!("{verb} {value}")));
        let style = control(&window, "Apps' style", AccessibleRole::RadioGroup);
        assert_eq!(style.accessible_value().as_deref().unwrap_or(""), "", "a radio group has no value of its own");
        for label in ["Apps (GTK)", "Icons", "Cursor", "Cursor size", "Interface font", "Monospace font", "Font size"] {
            control(&window, label, AccessibleRole::Combobox);
        }
        assert_eq!(
            control(&window, "Apps (GTK)", AccessibleRole::Combobox).accessible_value().as_deref(),
            Some("Adwaita")
        );
        ElementHandle::find_by_accessible_label(&window, "Light")
            .find(|e| e.accessible_role() == Some(AccessibleRole::RadioButton))
            .unwrap()
            .invoke_accessible_default_action();
        assert_eq!(*acts.borrow(), ["scheme 2"]);
    }

    /// With Network's sub-items open, the sidebar's pages scroll in the smallest window instead
    /// of pushing Settings and Airplane mode out of it.
    #[test]
    fn the_sidebar_keeps_its_footer_in_a_short_window() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        let entries = super::nav_entries(&super::App::default());
        window.set_nav_groups(super::model(super::nav::groups(&entries, "", "wifi", &[])));
        window.set_hostname("thinkpad-x1".into());
        window.window().set_size(LogicalSize::new(1040.0, 600.0));
        window.show().unwrap();
        let bottom = |label: &str| {
            let e = ElementHandle::find_by_accessible_label(&window, label).next().expect(label);
            e.absolute_position().y + e.size().height
        };
        // The hint bar is 30 px; the footer ends above the window's bottom edge.
        assert!(bottom("Airplane mode") < 590.0, "{}", bottom("Airplane mode"));
        assert!(bottom("Settings") < bottom("Airplane mode"));
        // The last page is still there, below the fold.
        assert!(bottom(&nav_label(&window, "sound")) > 0.0);
    }

    /// The Bluetooth hero has the Bluetooth switch and the adapter settings' button, as Wi-Fi's has
    /// its switch and one button (D-85); Visible is in the adapter dialog, with how long it lasts,
    /// and waits for Save like the rest of it. Both stay when Bluetooth is off.
    #[test]
    fn visible_is_in_the_adapter_dialog() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.window().set_size(LogicalSize::new(1200.0, 760.0));
        window.set_page("bluetooth".into());
        let list = BtPage { state: "list".into(), powered: true, visible: true, ..BtPage::default() };
        window.set_bt(BtPage { visible_left: "2:41".into(), ..list.clone() });
        let acts = Rc::new(RefCell::new(Vec::new()));
        let seen = acts.clone();
        window.on_bt_act(move |verb, argument| seen.borrow_mut().push(format!("{verb} {argument}")));
        window.show().unwrap();
        let switch = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .find(|e| e.accessible_role() == Some(AccessibleRole::Switch))
        };
        let button = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
        };

        // The hero: the switch, then the button; no Visible, no "look again".
        let bluetooth = switch("Bluetooth").expect("the Bluetooth switch");
        let settings = button("Adapter settings").expect("the adapter settings' button");
        assert!(bluetooth.absolute_position().x < settings.absolute_position().x);
        assert!(switch("Visible").is_none());
        assert!(button("Look for devices again").is_none());
        settings.invoke_accessible_default_action();
        assert_eq!(*acts.borrow(), ["adapter "]);

        // The dialog: Visible, with the time it has left, then how long it lasts. It all waits
        // for Save.
        acts.borrow_mut().clear();
        window.set_bt_visible(true);
        window.set_bt_adapter_open(true);
        let visible = switch("Visible").expect("Visible, in the dialog");
        assert_eq!(visible.accessible_checked(), Some(true));
        assert!(
            ElementHandle::find_by_accessible_label(&window, "Other devices can find this computer · 2:41 left")
                .next()
                .is_some()
        );
        visible.invoke_accessible_default_action();
        assert!(!window.get_bt_visible());
        let choices: Vec<String> = ElementHandle::find_by_accessible_label(&window, "Visible for")
            .find(|e| e.accessible_role() == Some(AccessibleRole::RadioGroup))
            .expect("how long it's visible")
            .query_descendants()
            .match_accessible_role(AccessibleRole::RadioButton)
            .find_all()
            .iter()
            .filter_map(|e| e.accessible_label().map(|l| l.to_string()))
            .collect();
        assert_eq!(choices, ["3 minutes", "Always"]);
        ElementHandle::find_by_accessible_label(&window, "Always").next().unwrap().invoke_accessible_default_action();
        let pairable = ElementHandle::find_by_accessible_label(&window, "Pairable")
            .find(|e| e.accessible_role() == Some(AccessibleRole::Checkbox))
            .expect("Pairable, a check box");
        pairable.invoke_accessible_default_action();
        assert!(acts.borrow().is_empty());
        assert_eq!((window.get_bt_visible_choice(), window.get_bt_pairable()), (1, true));
        button("Save").unwrap().invoke_accessible_default_action();
        assert_eq!(*acts.borrow(), ["adapter-save "]);
        button("Cancel").unwrap().invoke_accessible_default_action();
        assert_eq!(*acts.borrow(), ["adapter-save ", "adapter-close "]);
        window.set_bt_adapter_open(false);

        // Bluetooth off: the switch and the button stay where they were.
        let at = (bluetooth.absolute_position(), settings.absolute_position());
        window.set_bt(BtPage { state: "off".into(), ..BtPage::default() });
        let (bluetooth, settings) = (switch("Bluetooth").unwrap(), button("Adapter settings").unwrap());
        assert_eq!(bluetooth.accessible_checked(), Some(false));
        assert_eq!((bluetooth.absolute_position(), settings.absolute_position()), at);
        // In the dialog, Visible needs Bluetooth on.
        window.set_bt_adapter_open(true);
        assert_eq!(switch("Visible").and_then(|s| s.accessible_enabled()), Some(false));
        assert!(ElementHandle::find_by_accessible_label(&window, "Bluetooth is off").next().is_some());
    }

    /// A page below the fold (Accessibility at 2000 × 1070, U1-3) comes into the sidebar's view
    /// when it's opened (Ctrl K, the tray); between changes the list stays where it was scrolled.
    #[test]
    fn the_sidebar_shows_the_page_opened() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        let entries = super::nav_entries(&super::App::default());
        let show = |page: &str| {
            window.set_nav_groups(super::model(super::nav::groups(&entries, "", page, &[])));
            window.set_page(page.into());
            // The page's change, the sidebar's, then the button's timer once it's laid out.
            for _ in 0..5 {
                mock_elapsed_time(Duration::from_millis(20));
            }
        };
        window.window().set_size(LogicalSize::new(1040.0, 600.0));
        window.show().unwrap();
        show("wifi");
        let list = ElementHandle::find_by_element_id(&window, "Sidebar::page-list").next().expect("the pages");
        let (top, end) = (list.absolute_position().y, list.absolute_position().y + list.size().height);
        let in_view = |id: &str| {
            use slint::Model as _;
            let groups = window.get_nav_groups();
            let item = groups.iter().flat_map(|g| g.items.iter().collect::<Vec<_>>()).find(|i| i.id == id).unwrap();
            let label =
                if item.sub.is_empty() { item.label.to_string() } else { format!("{}, {}", item.label, item.spoken) };
            ElementHandle::find_by_accessible_label(&window, &label).any(|e| {
                let y = e.absolute_position().y;
                y >= top - 0.5 && y + e.size().height <= end + 0.5
            })
        };
        assert!(!in_view("accessibility"), "it fits anyway: nothing to show");
        show("accessibility");
        assert!(in_view("accessibility"));
        show("wifi");
        assert!(in_view("wifi"), "back up to Wi-Fi");
    }

    /// In the smallest window with Network's sub-items shown, and more pages than fit, the wheel
    /// brings every page of the sidebar into view, between the search field and Settings, which
    /// stays where it is.
    #[test]
    fn the_sidebar_scrolls_to_every_page() {
        use slint::Model;
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        let entries = super::nav_entries(&super::App::default());
        let mut groups = super::nav::groups(&entries, "", "wifi", &[]);
        // Pages still to come, so that they don't fit whatever pages there are now.
        let item = |label: &str| super::NavItem {
            id: label.into(),
            label: label.into(),
            icon: "settings".into(),
            ..Default::default()
        };
        groups.push(super::NavGroup {
            title: "MORE".into(),
            items: super::model(["Input", "Keyboard", "Mouse", "Power", "Night light"].map(item).to_vec()),
        });
        window.set_nav_groups(super::model(groups));
        window.set_hostname("thinkpad-x1".into());
        window.window().set_size(LogicalSize::new(1040.0, 600.0));
        window.show().unwrap();
        let list = ElementHandle::find_by_element_id(&window, "Sidebar::page-list").next().expect("the pages");
        let (top, end) = (list.absolute_position().y, list.absolute_position().y + list.size().height);
        let labels: Vec<String> = window
            .get_nav_groups()
            .iter()
            .flat_map(|g| g.items.iter().collect::<Vec<_>>())
            .map(|i| if i.sub.is_empty() { i.label.to_string() } else { format!("{}, {}", i.label, i.spoken) })
            .collect();
        let in_view = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label).any(|e| {
                let y = e.absolute_position().y;
                y >= top - 0.5 && y + e.size().height <= end + 0.5
            })
        };
        let wheel = |dy: f32| {
            window.window().dispatch_event(slint::platform::WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(120.0, top + 40.0),
                delta_x: 0.0,
                delta_y: dy,
            });
            mock_elapsed_time(Duration::from_millis(300));
        };
        // It doesn't all fit, or there'd be nothing to scroll.
        assert!(!labels.iter().all(|l| in_view(l)));
        let (settings, airplane) = (bottom(&window, "Settings"), bottom(&window, "Airplane mode"));
        assert!(airplane < 590.0, "{airplane}");
        for label in &labels {
            wheel(1000.0);
            // Up to 1200 px down: the pages there are, and the five to come.
            for _ in 0..40 {
                if in_view(label) {
                    break;
                }
                wheel(-30.0);
            }
            assert!(in_view(label), "{label} never came into view");
            assert_eq!((bottom(&window, "Settings"), bottom(&window, "Airplane mode")), (settings, airplane));
        }
    }

    /// Tab down the sidebar scrolls its pages, so the control with the ring is in view.
    #[test]
    fn tab_scrolls_the_sidebar_to_the_ring() {
        let window = window();
        window.window().set_size(LogicalSize::new(1040.0, 600.0));
        let entries = super::nav_entries(&super::App::default());
        let mut groups = super::nav::groups(&entries, "", "wifi", &[]);
        // After the pages there are, in their places.
        let count = groups.iter().map(|g| g.items.row_count()).sum::<usize>() as i32;
        let items = ["Input", "Keyboard", "Mouse", "Power", "Night light"].iter().zip(count..).map(|(label, place)| {
            super::NavItem {
                id: (*label).into(),
                label: (*label).into(),
                icon: "settings".into(),
                place,
                parent: -1,
                ..Default::default()
            }
        });
        groups.push(super::NavGroup { title: "MORE".into(), items: super::model(items.collect()) });
        window.set_nav_groups(super::model(groups));
        mock_elapsed_time(Duration::from_millis(50));
        let list = ElementHandle::find_by_element_id(&window, "Sidebar::page-list").next().expect("the pages");
        let (top, end) = (list.absolute_position().y, list.absolute_position().y + list.size().height);
        let in_view = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label).any(|e| {
                let y = e.absolute_position().y;
                y >= top - 0.5 && y + e.size().height <= end + 0.5
            })
        };
        assert!(!in_view("Night light"));
        tab_to(&window, &nav_label(&window, "wifi"));
        arrow_to(&window, Key::DownArrow, "Night light");
        mock_elapsed_time(Duration::from_millis(300));
        assert!(in_view("Night light"));
        // And up to the top again.
        arrow_to(&window, Key::UpArrow, &nav_label(&window, "wifi"));
        mock_elapsed_time(Duration::from_millis(300));
        assert!(in_view(&nav_label(&window, "wifi")));
    }

    /// Save in the rename dialog waits for hostnamed: the dialog closes when the names are saved
    /// and says why when they aren't, with the names still typed. Closed meanwhile, the page
    /// says it.
    #[test]
    fn the_rename_dialog_waits_for_the_answer() {
        let mut app = super::App { hostname_open: true, hostname_saving: true, ..Default::default() };
        super::names_saved(&mut app, Err("The admin password wasn't given.".into()));
        assert!(app.hostname_open && !app.hostname_saving);
        assert_eq!(app.hostname_failure, "The admin password wasn't given.");
        assert!(app.message.is_none());

        app.hostname_saving = true;
        super::names_saved(&mut app, Ok(()));
        assert!(!app.hostname_open);

        app.hostname_saving = true;
        super::names_saved(&mut app, Err("No polkit agent".into()));
        assert_eq!(app.message_title, "Couldn't rename the computer");
        assert_eq!(app.message, Some(("No polkit agent".into(), "danger")));
    }

    /// The bottom edge of the first element with this accessible label.
    fn bottom(window: &MainWindow, label: &str) -> f32 {
        let e = ElementHandle::find_by_accessible_label(window, label).next().expect(label);
        e.absolute_position().y + e.size().height
    }

    fn wifi_rows(n: usize, selected: usize) -> Vec<super::Row> {
        (0..n)
            .map(|i| super::Row {
                id: format!("n{i}").into(),
                name: format!("Network {i}").into(),
                meta: "WPA2 · 5 GHz".into(),
                icon: "bars".into(),
                bars: 3,
                selected: i == selected,
                stop: i == selected,
                ..Default::default()
            })
            .collect()
    }

    /// A list is one stop for Tab (↑↓ move in it): Tab goes from the selected row to the
    /// details, past the other rows (U2-4: Forget was the 17th Tab with four networks).
    #[test]
    fn a_list_is_one_tab_stop() {
        let window = window();
        window.set_page("wifi".into());
        let section = super::Section { title: "AVAILABLE".into(), rows: super::model(wifi_rows(6, 2)) };
        window.set_sections(super::model(vec![section]));
        let forget =
            super::Action { id: "forget".into(), label: "Forget".into(), kind: "danger".into(), enabled: true };
        window.set_has_details(true);
        window.set_details(super::Details {
            title: "Network 2".into(),
            actions: super::model(vec![forget]),
            ..Default::default()
        });
        mock_elapsed_time(Duration::from_millis(50));
        let rows: Vec<String> = (0..6).map(|i| format!("Network {i}, WPA2 · 5 GHz")).collect();
        let mut stops = Vec::new();
        for _ in 0..40 {
            press(&window, Key::Tab);
            if let Some(i) = rows.iter().position(|r| ring_on(&window, r)) {
                stops.push(i);
            }
            if ring_on(&window, "Forget") {
                break;
            }
        }
        assert!(ring_on(&window, "Forget"), "Tab never reached the details");
        assert_eq!(stops, [2], "only the selected row is a stop");
    }

    /// A confirmation opens on a button, so Enter answers it at once (U2-2): on Cancel when the
    /// action loses something, on the action otherwise.
    #[test]
    fn a_confirmation_opens_on_its_safe_button() {
        let window = window();
        let got = Rc::new(RefCell::new(Vec::new()));
        let g = got.clone();
        window.on_confirm_cancelled(move || g.borrow_mut().push("cancelled"));
        let g = got.clone();
        window.on_confirm_accepted(move || g.borrow_mut().push("accepted"));
        for (button, destructive) in [("Forget", true), ("Update", false)] {
            window.set_confirm_title(format!("{button}?").into());
            window.set_confirm_button(button.into());
            window.set_confirm_destructive(destructive);
            window.set_confirm_open(true);
            mock_elapsed_time(Duration::from_millis(20));
            press(&window, Key::Return);
            window.set_confirm_open(false);
            mock_elapsed_time(Duration::from_millis(50));
        }
        assert_eq!(*got.borrow(), ["cancelled", "accepted"]);
    }

    /// The window's letter keys work alone, not with Ctrl or Alt (U2-8): Ctrl+E isn't Edit. And
    /// Del removes a keyboard layout only from its row, not from a slider further down.
    #[test]
    fn letter_keys_and_delete_keep_to_themselves() {
        let window = window();
        let got = Rc::new(RefCell::new(Vec::new()));
        let g = got.clone();
        window.on_action(move |id| g.borrow_mut().push(id.to_string()));
        let g = got.clone();
        window.on_input_act(move |verb, _, _| g.borrow_mut().push(verb.to_string()));
        window.set_page("wifi".into());
        window.set_has_details(true);
        for modifier in [Key::Control, Key::Alt] {
            window.window().dispatch_event(WindowEvent::KeyPressed { text: modifier.into() });
            press(&window, "e");
            window.window().dispatch_event(WindowEvent::KeyReleased { text: modifier.into() });
        }
        assert!(got.borrow().is_empty(), "{:?}", got.borrow());
        press(&window, "e");
        assert_eq!(*got.borrow(), ["edit"]);
        got.borrow_mut().clear();
        window.set_page("keyboard".into());
        press(&window, Key::Delete);
        assert!(got.borrow().is_empty(), "{:?}", got.borrow());
    }

    /// What went wrong away from Network's pages shows on the page it was done from (U2-1):
    /// renaming the computer on System, a setting on Settings.
    #[test]
    fn a_message_shows_on_any_page() {
        let window = window();
        let text = "The admin password wasn't given.";
        window.set_message_tone("danger".into());
        window.set_message_title("Couldn't rename the computer".into());
        window.set_message(text.into());
        for page in ["system", "settings", "bluetooth", "wifi"] {
            window.set_page(page.into());
            mock_elapsed_time(Duration::from_millis(50));
            let label = format!("Couldn't rename the computer {text}");
            assert_eq!(ElementHandle::find_by_accessible_label(&window, &label).count(), 1, "{page}");
        }
    }

    /// F6 into a page with nothing to focus (Night light without hyprsunset) leaves the focus,
    /// and its ring, on the sidebar's page instead of on nothing (U2-11).
    #[test]
    fn f6_into_a_greyed_out_page_stays_in_the_sidebar() {
        let window = window();
        let entries = super::nav_entries(&super::App::default());
        window.set_nav_groups(super::model(super::nav::groups(&entries, "", "night-light", &[])));
        window.set_page("night-light".into());
        mock_elapsed_time(Duration::from_millis(50));
        let label = nav_label(&window, "night-light");
        press(&window, Key::F6);
        assert!(ring_on(&window, &label));
        press(&window, Key::F6);
        mock_elapsed_time(Duration::from_millis(200));
        assert!(ring_on(&window, &label), "the focus went nowhere");
        // Tab still goes on from there as before.
        press(&window, Key::Tab);
        assert!(!ring_on(&window, &label));
    }

    /// In the smallest window, Wi-Fi keeps its hint bar, the button under the list and a
    /// details pane that ends inside the window, however long the list and the details are.
    #[test]
    fn the_network_page_fits_the_smallest_window() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.set_page("wifi".into());
        window.set_count("12 networks in range".into());
        window.set_bottom_label("Connect to hidden network…".into());
        let section = super::Section { title: "AVAILABLE".into(), rows: super::model(wifi_rows(12, 0)) };
        window.set_sections(super::model(vec![section]));
        window.set_has_details(true);
        let toggle = |id: &str| super::Toggle {
            id: id.into(),
            label: "Trusted".into(),
            sub: "Connects and uses its services without asking you first, every time".into(),
            on: false,
            enabled: true,
        };
        let item =
            |i: usize| super::DetailItem { label: format!("Item {i}").into(), value: "value".into(), mono: false };
        window.set_details(super::Details {
            title: "Network 0".into(),
            toggles: super::model(vec![toggle("a"), toggle("b")]),
            items: super::model((0..12).map(item).collect()),
            ..Default::default()
        });
        window.window().set_size(LogicalSize::new(1040.0, 600.0));
        window.show().unwrap();
        mock_elapsed_time(Duration::from_millis(50));

        // The hint bar is the bottom 30 px.
        assert!(
            bottom(&window, "Connect to hidden network…") <= 570.0,
            "{}",
            bottom(&window, "Connect to hidden network…")
        );
        let pane = ElementHandle::find_by_element_type_name(&window, "DetailsPane").next().expect("the details");
        let (pane_at, pane_size) = (pane.absolute_position(), pane.size());
        assert!(pane_at.y + pane_size.height <= 570.0);
        assert!(pane_at.x + pane_size.width <= 1040.0);
        // The details scroll on their own: the last item is out of view, and the wheel brings
        // it in.
        assert!(ElementHandle::find_by_accessible_label(&window, "Item 11").next().is_none());
        window.window().dispatch_event(slint::platform::WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(pane_at.x + 100.0, pane_at.y + 100.0),
            delta_x: 0.0,
            delta_y: -2000.0,
        });
        mock_elapsed_time(Duration::from_millis(500));
        assert!(bottom(&window, "Item 11") <= pane_at.y + pane_size.height);
    }

    /// The bar with Apply stays in the smallest window, below the monitor's settings, with the
    /// banner about the Hyprland config shown too.
    #[test]
    fn the_displays_apply_bar_stays_in_the_smallest_window() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.set_page("displays".into());
        window.set_displays(super::DisplaysView {
            state: "list".into(),
            not_loaded: true,
            can_apply: true,
            ..Default::default()
        });
        window.window().set_size(LogicalSize::new(1040.0, 600.0));
        window.show().unwrap();
        mock_elapsed_time(Duration::from_millis(50));
        let apply = ElementHandle::find_by_accessible_label(&window, "Apply").next().expect("Apply");
        assert!(apply.absolute_position().y > 400.0, "{}", apply.absolute_position().y);
        assert!(bottom(&window, "Apply") <= 570.0, "{}", bottom(&window, "Apply"));
    }

    /// Moving the selection with the arrow keys scrolls the list to the selected row.
    #[test]
    fn the_selected_row_scrolls_into_view() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.set_page("wifi".into());
        let set = |w: &MainWindow, selected: usize| {
            let section = super::Section { title: "AVAILABLE".into(), rows: super::model(wifi_rows(20, selected)) };
            w.set_sections(super::model(vec![section]));
        };
        set(&window, 0);
        let selected = std::rc::Rc::new(std::cell::Cell::new(0));
        let weak = window.as_weak();
        let s = selected.clone();
        window.on_move_selection(move |delta| {
            s.set((s.get() as i32 + delta).clamp(0, 19) as usize);
            set(&weak.unwrap(), s.get());
        });
        window.window().set_size(LogicalSize::new(1040.0, 600.0));
        window.show().unwrap();
        mock_elapsed_time(Duration::from_millis(50));
        // Where a row is, if it's in view (a scrolled-away element isn't found).
        let row = |i: usize| {
            ElementHandle::find_by_accessible_label(&window, &format!("Network {i}, WPA2 · 5 GHz"))
                .next()
                .map(|e| (e.absolute_position().y, e.absolute_position().y + e.size().height))
        };
        let (list_top, _) = row(0).expect("the first row");
        assert_eq!(row(15), None);

        for _ in 0..15 {
            window.window().dispatch_event(slint::platform::WindowEvent::KeyPressed {
                text: slint::platform::Key::DownArrow.into(),
            });
            mock_elapsed_time(Duration::from_millis(20));
        }
        assert_eq!(selected.get(), 15);
        // Scrolled: the first row went out of the list, and the selected one is in it.
        assert_eq!(row(0), None);
        let (top, bottom) = row(15).expect("the selected row");
        assert!(top >= list_top && bottom <= 570.0, "{top} {bottom}");
    }

    /// Network's chevron says whether its pages are shown, and folds them without going to a
    /// page.
    /// A press and release at a point of the window.
    fn click(window: &MainWindow, x: f32, y: f32) {
        let position = LogicalPosition::new(x, y);
        window.window().dispatch_event(WindowEvent::PointerMoved { position });
        window.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        window.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    }

    /// A click on a shortcut's row opens it, and its switch turns it off.
    #[test]
    fn a_click_on_a_shortcut() {
        let window = window();
        let acted = Rc::new(RefCell::new(Vec::new()));
        let a = acted.clone();
        window.on_shortcuts_act(move |verb, arg| a.borrow_mut().push(format!("{verb} {arg}")));
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        window.set_page("shortcuts".into());
        let row = super::ShortcutRow {
            id: "c0".into(),
            title: "Open Kitty".into(),
            keys: super::model(vec![SharedString::from("Super"), "Q".into()]),
            on: true,
            ..Default::default()
        };
        window.set_shortcuts(super::ShortcutsView { state: "list".into(), editable: true, ..Default::default() });
        // Enough that the list scrolls.
        window.global::<super::ShortcutsRows>().set_rows(super::model(
            std::iter::once(super::ShortcutRow { label: "APPS".into(), ..Default::default() })
                .chain(std::iter::once(row.clone()))
                .chain((1..60).map(|i| super::ShortcutRow {
                    id: format!("c{i}").into(),
                    title: format!("Other {i}").into(),
                    ..row.clone()
                }))
                .collect(),
        ));
        mock_elapsed_time(Duration::from_millis(50));
        let title = control(&window, "Open Kitty", AccessibleRole::Text);
        let (p, size) = (title.absolute_position(), title.size());
        click(&window, p.x + size.width / 2.0, p.y + size.height / 2.0);
        mock_elapsed_time(Duration::from_millis(300));
        let switch = control(&window, "Use Open Kitty", AccessibleRole::Switch);
        let (p, size) = (switch.absolute_position(), switch.size());
        click(&window, p.x + size.width / 2.0, p.y + size.height / 2.0);
        mock_elapsed_time(Duration::from_millis(300));
        assert_eq!(acted.borrow().as_slice(), ["open c0", "toggle c0"]);
    }

    /// The Wi-Fi and Hotspot switches are pills like Bluetooth's, switched by a click anywhere
    /// on them; the hotspot's fields are a form with its labels in their own column.
    #[test]
    fn the_network_switches_are_pills() {
        let window = window();
        let switched = Rc::new(RefCell::new(Vec::new()));
        let s = switched.clone();
        window.on_wifi_switched(move || s.borrow_mut().push("wifi"));
        let s = switched.clone();
        window.on_hotspot_toggled(move || s.borrow_mut().push("hotspot"));
        window.set_wifi_available(true);
        window.set_hotspot_available(true);
        for (page, label) in [("wifi", "Wi-Fi"), ("hotspot", "Hotspot")] {
            window.set_page(page.into());
            let switch = ElementHandle::find_by_accessible_label(&window, label)
                .find(|e| e.accessible_role() == Some(AccessibleRole::Switch))
                .expect(label);
            // On the label, not the switch drawn in the pill.
            let (at, size) = (switch.absolute_position(), switch.size());
            click(&window, at.x + 20.0, at.y + size.height / 2.0);
        }
        assert_eq!(*switched.borrow(), ["wifi", "hotspot"]);

        let x = |role: AccessibleRole| {
            ElementHandle::find_by_accessible_label(&window, "Network name")
                .find(|e| e.accessible_role() == Some(role))
                .map(|e| e.absolute_position().x)
                .expect("the network name")
        };
        // The label's column is 168 px; the text starts 12 px into its field.
        assert_eq!(x(AccessibleRole::TextInput) - x(AccessibleRole::Text), 168.0 + 12.0);
    }

    /// The Wi-Fi hero has no buttons: the pane holds them, once each. Its Metered is the editor's
    /// three-way choice, which goes to Rust as NetworkManager's number. The hotspot's QR code says
    /// it works once the hotspot is on.
    #[test]
    fn the_pane_holds_the_actions_and_metered_has_three_states() {
        let window = window();
        let chosen = Rc::new(RefCell::new(Vec::new()));
        let c = chosen.clone();
        window.on_metered_chosen(move |i| c.borrow_mut().push(i));
        let action = |id: &str, label: &str| super::Action {
            id: id.into(),
            label: label.into(),
            kind: "secondary".into(),
            enabled: true,
        };
        window.set_has_details(true);
        window.set_details(super::Details {
            title: "Lumen Home".into(),
            actions: super::model(vec![action("disconnect", "Disconnect"), action("edit", "Edit")]),
            toggles: super::model(vec![view::toggle("autoconnect", "Connect automatically", "", true)]),
            has_metered: true,
            metered: 0,
            ..Default::default()
        });
        let buttons = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
                .count()
        };
        assert_eq!((buttons("Disconnect"), buttons("Edit"), buttons("Share")), (1, 1, 0));
        let metered = ElementHandle::find_by_accessible_label(&window, "Metered connection")
            .find(|e| e.accessible_role() == Some(AccessibleRole::RadioGroup))
            .expect("Metered, a choice");
        let options: Vec<(String, bool)> = metered
            .query_descendants()
            .match_accessible_role(AccessibleRole::RadioButton)
            .find_all()
            .iter()
            .map(|e| (e.accessible_label().unwrap().to_string(), e.accessible_checked() == Some(true)))
            .collect();
        assert_eq!(options, [("Automatic".into(), true), ("Yes".into(), false), ("No".into(), false)]);
        assert!(ElementHandle::find_by_accessible_label(&window, "Apps may limit background data").next().is_some());
        ElementHandle::find_by_accessible_label(&window, "No").next().unwrap().invoke_accessible_default_action();
        assert_eq!(*chosen.borrow(), [2]);
        // No switch for it any more.
        assert!(
            !ElementHandle::find_by_accessible_label(&window, "Metered connection")
                .any(|e| e.accessible_role() == Some(AccessibleRole::Switch))
        );

        window.set_page("hotspot".into());
        window.set_hotspot_available(true);
        let shown = |text: &str| ElementHandle::find_by_accessible_label(&window, text).next().is_some();
        assert!(shown("No code without the password"));
        window.set_hotspot_password("k7mq-x2hd-9fwa".into());
        assert!(shown("Turn the hotspot on to share") && !shown("Scan with a phone camera to join"));
        window.set_hotspot_on(true);
        assert!(!shown("Turn the hotspot on to share") && shown("Scan with a phone camera to join"));
        assert!(shown("Generate"));
    }

    /// A popup set up as the boards draw it (S-376): six tiles, two networks, a VPN, a device
    /// connected and one paired, the outputs and inputs, an app playing.
    fn quick_popup() -> (super::QuickWindow, Rc<RefCell<Vec<String>>>) {
        use super::{QuickOutput, QuickRow, QuickTile, QuickWindow, SoundApp};
        i_slint_backend_testing::init_no_event_loop();
        let popup = QuickWindow::new().unwrap();
        let tile = |id: &str, name: &str, on: bool, page: &str| QuickTile {
            id: id.into(),
            name: name.into(),
            line: if on { "On".into() } else { "Off".into() },
            icon: "wifi".into(),
            on,
            page: page.into(),
        };
        popup.set_tiles(super::model(vec![
            tile("wifi", "Wi-Fi", true, "wifi"),
            tile("bluetooth", "Bluetooth", true, "bluetooth"),
            tile("vpn", "VPN", true, "vpn"),
            tile("night", "Night light", false, ""),
            tile("microphone", "Microphone", true, "microphone"),
            tile("airplane", "Airplane mode", false, ""),
        ]));
        let row = |id: &str, name: &str, active: bool| QuickRow {
            id: id.into(),
            name: name.into(),
            meta: if active { "Connected".into() } else { "WPA2".into() },
            icon: "bars".into(),
            bars: 3,
            active,
            button: if active { "Disconnect".into() } else { "Connect".into() },
            ..Default::default()
        };
        popup.set_wifi_available(true);
        popup.set_wifi_on(true);
        popup.set_networks(super::model(vec![row("wifi:a", "Lumen Home", true), row("wifi:b", "Aster Café", false)]));
        popup.set_vpns(super::model(vec![QuickRow { icon: "vpn".into(), ..row("conn:v", "UZH VPN", false) }]));
        popup.set_bt_on(true);
        popup.set_devices_connected(super::model(vec![QuickRow {
            icon: "headphones".into(),
            ..row("bt:/h", "Sony", true)
        }]));
        popup
            .set_devices_paired(super::model(vec![QuickRow { icon: "gamepad".into(), ..row("bt:/x", "Xbox", false) }]));
        popup.set_sound_available(true);
        popup.set_volume(0.5);
        popup.set_sound_line("Speakers · 1 app playing".into());
        let out = |id: &str, name: &str, selected: bool| QuickOutput {
            id: id.into(),
            name: name.into(),
            meta: "Built in".into(),
            icon: "volume".into(),
            selected,
        };
        popup.set_outputs(super::model(vec![out("0", "Speakers", true), out("1", "Sony WH-1000XM5", false)]));
        popup.set_inputs(super::model(vec![out("0", "Built-in microphone", true), out("1", "Blue Yeti", false)]));
        popup.set_mic_volume(0.5);
        let firefox = SoundApp {
            id: "7".into(),
            name: "Firefox".into(),
            sub: "YouTube".into(),
            volume: 0.5,
            ..Default::default()
        };
        popup.set_apps(super::model(vec![firefox]));
        popup.set_apps_more(2);
        let events = Rc::new(RefCell::new(Vec::<String>::new()));
        macro_rules! note {
            ($on:ident, || $text:expr) => {{
                let e = events.clone();
                popup.$on(move || e.borrow_mut().push($text));
            }};
            ($on:ident, |$($arg:ident),*| $text:expr) => {{
                let e = events.clone();
                popup.$on(move |$($arg),*| e.borrow_mut().push($text));
            }};
        }
        note!(on_tile_switched, |id| format!("tile {id}"));
        note!(on_page_shown, |page| format!("page {page}"));
        note!(on_row_button, |id| format!("button {id}"));
        note!(on_row_opened, |id| format!("open {id}"));
        note!(on_bt_switched, || "bluetooth".to_owned());
        note!(on_volume_moved, |v| format!("volume {v:.2}"));
        note!(on_output_picked, |id| format!("output {id}"));
        note!(on_input_picked, |id| format!("input {id}"));
        note!(on_mic_volume_moved, |v| format!("mic {v:.2}"));
        note!(on_app_mute_clicked, |id| format!("mute {id}"));
        note!(on_app_volume_moved, |id, v| format!("volume {id} {v:.2}"));
        note!(on_apps_more_clicked, || "more".to_owned());
        note!(on_settings_page, |page| format!("settings {page}"));
        note!(on_password_accepted, |id| format!("password {id}"));
        note!(on_password_cancelled, || "password cancelled".to_owned());
        note!(on_dismissed, || "dismissed".to_owned());
        popup.window().set_size(LogicalSize::new(380.0, 700.0));
        popup.show().unwrap();
        (popup, events)
    }

    fn quick_find(popup: &super::QuickWindow, label: &str, role: AccessibleRole) -> ElementHandle {
        ElementHandle::find_by_accessible_label(popup, label)
            .find(|e| e.accessible_role() == Some(role) && e.computed_opacity() > 0.5)
            .unwrap_or_else(|| panic!("{label}"))
    }

    /// A press on the middle of an element, away from a row's button.
    fn quick_press(popup: &super::QuickWindow, e: &ElementHandle) {
        let (at, size) = (e.absolute_position(), e.size());
        let position = LogicalPosition::new(at.x + 60.0_f32.min(size.width / 2.0), at.y + size.height / 2.0);
        popup.window().dispatch_event(WindowEvent::PointerMoved { position });
        popup.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        popup.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
        quick_settle();
    }

    fn quick_key(popup: &super::QuickWindow, key: slint::platform::Key) {
        let text = slint::SharedString::from(key);
        popup.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        popup.window().dispatch_event(WindowEvent::KeyReleased { text });
        quick_settle();
    }

    /// Past the page's slide: the page shown is opaque, the others faded out.
    fn quick_settle() {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
    }

    fn quick_open(popup: &super::QuickWindow, page: &str) {
        popup.invoke_open(page.into());
        quick_settle();
    }

    /// The overview (D-106): a click on a tile switches it, its › opens its page, ‹ and Esc come
    /// back, and Esc on the overview closes the popup. Night light and Airplane mode have no ›.
    #[test]
    fn the_quick_popups_tiles_switch_and_lead_to_pages() {
        let (popup, events) = quick_popup();
        quick_press(&popup, &quick_find(&popup, "Wi-Fi", AccessibleRole::Switch));
        quick_press(&popup, &quick_find(&popup, "Airplane mode", AccessibleRole::Switch));
        assert!(
            ElementHandle::find_by_accessible_label(&popup, "Night light details")
                .all(|e| e.accessible_enabled() == Some(false))
        );
        quick_press(&popup, &quick_find(&popup, "Wi-Fi details", AccessibleRole::Button));
        assert_eq!(popup.get_page(), "wifi");
        // The Wi-Fi page: a click on a network connects it; on the connected one, opens Lituus.
        quick_press(&popup, &quick_find(&popup, "Aster Café, WPA2", AccessibleRole::ListItem));
        quick_press(&popup, &quick_find(&popup, "Lumen Home, Connected", AccessibleRole::ListItem));
        quick_press(&popup, &quick_find(&popup, "Network settings", AccessibleRole::Button));
        quick_press(&popup, &quick_find(&popup, "Back", AccessibleRole::Button));
        assert_eq!(popup.get_page(), "overview");
        // Bluetooth: connected and paired under their names, and Esc back.
        quick_press(&popup, &quick_find(&popup, "Bluetooth details", AccessibleRole::Button));
        assert!(
            quick_find(&popup, "Connected", AccessibleRole::Text).absolute_position().y
                < quick_find(&popup, "Paired", AccessibleRole::Text).absolute_position().y
        );
        quick_press(&popup, &quick_find(&popup, "Xbox, WPA2", AccessibleRole::ListItem));
        quick_find(&popup, "Bluetooth", AccessibleRole::Switch).invoke_accessible_default_action();
        quick_key(&popup, slint::platform::Key::Escape);
        assert_eq!(popup.get_page(), "overview");
        // The volume's › is Sound's; Alt+← comes back too.
        quick_press(&popup, &quick_find(&popup, "Sound details", AccessibleRole::Button));
        assert_eq!(popup.get_page(), "sound");
        let alt = slint::SharedString::from(slint::platform::Key::Alt);
        popup.window().dispatch_event(WindowEvent::KeyPressed { text: alt.clone() });
        quick_key(&popup, slint::platform::Key::LeftArrow);
        popup.window().dispatch_event(WindowEvent::KeyReleased { text: alt });
        assert_eq!(popup.get_page(), "overview");
        quick_key(&popup, slint::platform::Key::Escape);
        assert_eq!(
            *events.borrow(),
            [
                "tile wifi",
                "tile airplane",
                "page wifi",
                "button wifi:b",
                "open wifi:a",
                "settings wifi",
                "page overview",
                "page bluetooth",
                "button bt:/x",
                "bluetooth",
                "page overview",
                "page sound",
                "page overview",
                "dismissed"
            ]
        );
    }

    /// The Sound and Microphone pages: the volume, the outputs (a click picks one), the apps (their
    /// icon mutes them, the rest are a link to Lituus); the microphone's level and inputs.
    #[test]
    fn the_quick_popups_sound_and_microphone_pages() {
        let (popup, events) = quick_popup();
        quick_open(&popup, "sound");
        quick_find(&popup, "Volume", AccessibleRole::Slider).invoke_accessible_increment_action();
        quick_press(&popup, &quick_find(&popup, "Sony WH-1000XM5, Built in", AccessibleRole::ListItem));
        quick_find(&popup, "Mute Firefox", AccessibleRole::Button).invoke_accessible_default_action();
        quick_find(&popup, "Firefox volume", AccessibleRole::Slider).invoke_accessible_increment_action();
        quick_find(&popup, "2 more in Lituus", AccessibleRole::Button).invoke_accessible_default_action();
        quick_open(&popup, "microphone");
        quick_find(&popup, "the microphone", AccessibleRole::Slider).invoke_accessible_increment_action();
        quick_press(&popup, &quick_find(&popup, "Blue Yeti, Built in", AccessibleRole::ListItem));
        quick_press(&popup, &quick_find(&popup, "Sound settings", AccessibleRole::Button));
        assert_eq!(
            *events.borrow(),
            [
                "page sound",
                "volume 0.55",
                "output 1",
                "mute 7",
                "volume 7 0.55",
                "more",
                "page microphone",
                "mic 0.55",
                "input 1",
                "settings sound"
            ]
        );
    }

    /// A secured network asks for its password in its row (D-107): Enter connects with it, Esc
    /// takes the question back (a second Esc goes back to the overview), and a wrong one says so.
    #[test]
    fn the_quick_popup_asks_for_a_password_in_the_row() {
        let (popup, events) = quick_popup();
        quick_open(&popup, "wifi");
        let without = popup.get_fit_height();
        popup.set_password_row("wifi:b".into());
        quick_settle();
        let field = quick_find(&popup, "Password for Aster Café", AccessibleRole::TextInput);
        assert!(field.computed_opacity() > 0.5);
        // The page grows by the row's field and buttons, and the popup with it (fit-changed).
        let with = popup.get_fit_height();
        assert!(with > without + 60.0, "{without} -> {with}");
        // Nothing typed: Connect waits.
        quick_key(&popup, slint::platform::Key::Return);
        popup.set_password("hunter22".into());
        quick_key(&popup, slint::platform::Key::Return);
        popup.set_password_wrong(true);
        quick_find(&popup, "The password is wrong. Try again.", AccessibleRole::Text);
        quick_key(&popup, slint::platform::Key::Escape);
        popup.set_password_row("".into());
        quick_key(&popup, slint::platform::Key::Escape);
        assert_eq!(popup.get_page(), "overview");
        assert_eq!(*events.borrow(), ["page wifi", "password wifi:b", "password cancelled", "page overview"]);
    }

    /// The popup takes each page's height (fit-height): what it shows, and nothing to scroll to;
    /// its size isn't fixed, so a taller window moves what's at the bottom down with it.
    #[test]
    fn the_quick_popup_fits_each_page_and_follows_its_window() {
        let (popup, _) = quick_popup();
        let bottom = |e: &ElementHandle| e.absolute_position().y + e.size().height;
        let overview = popup.get_fit_height();
        popup.window().set_size(LogicalSize::new(380.0, overview));
        let open = bottom(&quick_find(&popup, "Open Lituus", AccessibleRole::Button));
        assert!(open <= overview && open > overview - 30.0, "{open} in {overview}");
        popup.window().set_size(LogicalSize::new(380.0, overview + 200.0));
        let after = bottom(&quick_find(&popup, "Open Lituus", AccessibleRole::Button));
        assert!((after - open - 200.0).abs() < 1.0, "{open} -> {after}");
        // Each page its own height: VPN's one row is shorter than Sound's lists.
        quick_open(&popup, "vpn");
        let vpn = popup.get_fit_height();
        quick_open(&popup, "sound");
        let sound = popup.get_fit_height();
        assert!(vpn < sound, "{vpn} vs {sound}");
        popup.window().set_size(LogicalSize::new(380.0, sound));
        let settings = bottom(&quick_find(&popup, "Sound settings", AccessibleRole::Button));
        let more = bottom(&quick_find(&popup, "2 more in Lituus", AccessibleRole::Button));
        assert!(more < settings && settings <= sound, "{more}, {settings} in {sound}");
        // Its page's height within the room: no band under a short page, a floor for the room.
        assert_eq!(super::quick_height(240.0, 800.0), 240.0);
        assert_eq!(super::quick_height(900.0, 800.0), 800.0);
        assert_eq!(super::quick_height(900.0, 120.0), 300.0);
    }

    /// The views of a page are tabs, top right in its hero, and a card's views are tabs too; a
    /// value chosen from a few (Rotation, Mode) is a radio group.
    #[test]
    fn views_are_tabs_and_values_are_radio_groups() {
        let window = window();
        let roles = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .filter_map(|e| e.accessible_role())
                .collect::<Vec<_>>()
        };
        let tabs = |label: &str| -> Vec<String> {
            ElementHandle::find_by_accessible_label(&window, label)
                .find(|e| e.accessible_role() == Some(AccessibleRole::TabList))
                .expect(label)
                .query_descendants()
                .match_accessible_role(AccessibleRole::Tab)
                .find_all()
                .iter()
                .filter_map(|e| e.accessible_label().map(|l| l.to_string()))
                .collect()
        };
        window.set_page("displays".into());
        window.set_displays(super::DisplaysView { state: "list".into(), ..Default::default() });
        assert_eq!(tabs("Displays"), ["Monitor", "Workspaces", "Profiles"]);
        assert_eq!(tabs("Monitor settings"), ["Display", "Colour and HDR", "Advanced"]);
        assert!(roles("Rotation").contains(&AccessibleRole::RadioGroup));
        assert!(!roles("Rotation").contains(&AccessibleRole::TabList));

        window.set_page("sound".into());
        // With no card to choose a profile for there's one view, and no tabs.
        window.set_sound(super::SoundView { state: "list".into(), max: 1.0, ..Default::default() });
        assert!(
            ElementHandle::find_by_accessible_label(&window, "Sound")
                .all(|e| e.accessible_role() != Some(AccessibleRole::TabList))
        );
        let card = super::SoundCard { id: "alsa_card.pci".into(), name: "Built-in Audio".into(), ..Default::default() };
        window.set_sound(super::SoundView {
            state: "list".into(),
            max: 1.0,
            cards: super::model(vec![card]),
            ..Default::default()
        });
        assert_eq!(tabs("Sound"), ["Devices and apps", "Cards"]);
        let views = ElementHandle::find_by_accessible_label(&window, "Sound")
            .find(|e| e.accessible_role() == Some(AccessibleRole::TabList))
            .unwrap();
        let volume = ElementHandle::find_by_accessible_label(&window, "Output volume").next().unwrap();
        // Above the hero's slider, at the right.
        assert!(views.absolute_position().y < volume.absolute_position().y);
        assert!(views.absolute_position().x > 1200.0 - 260.0, "{:?}", views.absolute_position());

        window.set_settings_section("appearance".into());
        window.set_settings_open(true);
        assert!(roles("Mode").contains(&AccessibleRole::RadioGroup));
    }

    /// The audio choice of a connected headset is a segmented control with a line under each
    /// option, and a choice goes to Rust.
    #[test]
    fn the_bluetooth_audio_choice_is_segmented() {
        let window = window();
        window.set_page("bluetooth".into());
        let acts = Rc::new(RefCell::new(Vec::new()));
        let seen = acts.clone();
        window.on_bt_act(move |verb, argument| seen.borrow_mut().push(format!("{verb} {argument}")));
        let strings = |v: &[&str]| super::model(v.iter().map(|&t| SharedString::from(t)).collect());
        window.set_bt(BtPage {
            state: "list".into(),
            powered: true,
            has_details: true,
            audio_labels: strings(&["High quality", "Headset", "Off"]),
            audio_details: strings(&["A2DP · LDAC", "HFP · microphone on", "Controls only"]),
            audio_selected: 1,
            ..BtPage::default()
        });
        let options = ElementHandle::find_by_accessible_label(&window, "Audio")
            .find(|e| e.accessible_role() == Some(AccessibleRole::RadioGroup))
            .expect("the audio choice")
            .query_descendants()
            .match_accessible_role(AccessibleRole::RadioButton)
            .find_all();
        let labels: Vec<_> = options.iter().filter_map(|e| e.accessible_label()).collect();
        assert_eq!(labels, ["High quality", "Headset", "Off"]);
        assert_eq!(options[1].accessible_checked(), Some(true));
        assert!(ElementHandle::find_by_accessible_label(&window, "HFP · microphone on").next().is_some());
        options[2].invoke_accessible_default_action();
        assert_eq!(*acts.borrow(), ["audio 2"]);
    }

    /// The message above a list is one banner: its title and text read together, and its
    /// button and Dismiss work.
    #[test]
    fn the_message_banner_has_its_button_and_dismiss() {
        let window = window();
        let log = Rc::new(RefCell::new(Vec::new()));
        let l = log.clone();
        window.on_message_action_clicked(move || l.borrow_mut().push("action"));
        let l = log.clone();
        window.on_dismiss_message(move || l.borrow_mut().push("dismiss"));
        window.set_message_tone("danger".into());
        window.set_message_title("Couldn't connect to Aster Café".into());
        window.set_message("The network rejected the password.".into());
        window.set_message_action("Try again".into());
        let found = |label: &str| ElementHandle::find_by_accessible_label(&window, label).next().expect(label);
        found("Couldn't connect to Aster Café The network rejected the password.");
        found("Try again").invoke_accessible_default_action();
        found("Dismiss").invoke_accessible_default_action();
        assert_eq!(*log.borrow(), ["action", "dismiss"]);
    }

    /// The hotspot page shows its own messages (why the switch did nothing, why the hotspot
    /// didn't start), not the next Wi-Fi page.
    #[test]
    fn the_hotspot_page_shows_its_own_messages() {
        let window = window();
        window.set_page("hotspot".into());
        window.set_hotspot_available(true);
        let text = "The hotspot needs a name (1 to 32 bytes) and a password of 8 to 63 characters.";
        window.set_message_tone("danger".into());
        window.set_message(text.into());
        assert!(ElementHandle::find_by_accessible_label(&window, text).next().is_some());
    }

    #[test]
    fn the_network_chevron_folds_its_pages() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        let entries = super::nav_entries(&super::App::default());
        let show = |folded: &[String]| {
            window.set_nav_groups(super::model(super::nav::groups(&entries, "", "bluetooth", folded)))
        };
        let calls = Rc::new(RefCell::new(Vec::new()));
        let c = calls.clone();
        window.on_nav_fold(move |id| c.borrow_mut().push(format!("fold {id}")));
        let c = calls.clone();
        window.on_navigate(move |id| c.borrow_mut().push(format!("go {id}")));
        show(&[]);
        window.show().unwrap();
        let hotspots = || ElementHandle::find_by_accessible_label(&window, "Hotspot").count();
        let shown = hotspots();

        let chevron = ElementHandle::find_by_accessible_label(&window, "Network pages, expanded").next().unwrap();
        assert_eq!(chevron.accessible_expanded(), Some(true));
        chevron.invoke_accessible_default_action();
        assert_eq!(*calls.borrow(), ["fold network"]);

        show(&["network".to_owned()]);
        let chevron = ElementHandle::find_by_accessible_label(&window, "Network pages, collapsed").next().unwrap();
        assert_eq!(chevron.accessible_expanded(), Some(false));
        // The Hotspot item is gone.
        assert!(hotspots() < shown, "{} {shown}", hotspots());
    }

    /// Settings is a dialog over the page (D-102): its sections on the left, the one picked
    /// beside them; it fits the smallest window, and is 1120 × 760 in the owner's.
    #[test]
    fn settings_is_a_dialog_with_its_sections_on_the_left() {
        let window = window();
        window.set_ap_follow_available(true);
        window.set_config_path("~/.config/lituus/config.toml".into());
        window.set_settings_section("appearance".into());
        window.set_settings_open(true);
        let at = |label: &str| {
            let e = ElementHandle::find_by_accessible_label(&window, label).next().expect(label);
            (e.absolute_position().x, e.absolute_position().y)
        };
        for (w, h) in [(1040.0, 600.0), (2000.0, 1070.0)] {
            window.window().set_size(LogicalSize::new(w, h));
            mock_elapsed_time(Duration::from_millis(50));
            let (follow, gradient, files) =
                (at("Follow wallpaper"), at("Hero gradient"), at("Read in order; the first usable one wins"));
            // The section beside the list of sections, Follow wallpaper first, the colour files last.
            assert!(at("Updates").0 < follow.0 && follow.1 < gradient.1 && gradient.1 < files.1, "{w}: {follow:?}");
            assert!(follow.1 < h - 40.0, "{w}: {follow:?}");
        }
        let close = control(&window, "Close", AccessibleRole::Button);
        // At the dialog's top right: 1120 px wide, in the middle of 2000.
        assert!(
            (close.absolute_position().x - (1000.0 + 560.0 - 28.0 - close.size().width)).abs() < 8.0,
            "{:?}",
            close.absolute_position()
        );

        // Another section: the list stays, the section changes.
        control(&window, "Passwords", AccessibleRole::Tab).invoke_accessible_default_action();
        assert_eq!(window.get_settings_section(), "passwords");
        // Tab goes round the dialog's controls: the sections, Close, and the section shown, not the
        // hidden ones'.
        window.set_settings_section("general".into());
        window.set_options(super::model(vec![
            view::toggle("tray", "Tray icon", "", true),
            view::toggle("keep_running", "Close to tray", "", true),
            view::toggle("notifications", "Notifications", "", true),
        ]));
        let stops = tab_to(&window, "General");
        let round = tab_to(&window, "General");
        assert!(round <= 11, "{stops} then {round} stops: the hidden sections' controls take the focus");
    }

    /// The Mode control is as wide as its options, at the end of its row like the switches.
    #[test]
    fn the_mode_control_is_as_wide_as_its_options() {
        let window = window();
        window.set_settings_section("appearance".into());
        window.set_settings_open(true);
        // The left and right edges of the elements with this label, together.
        let span = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label).fold((f32::MAX, f32::MIN), |(l, r), e| {
                (l.min(e.absolute_position().x), r.max(e.absolute_position().x + e.size().width))
            })
        };
        for (w, h) in [(1040.0, 600.0), (1200.0, 760.0), (2000.0, 1070.0)] {
            window.window().set_size(LogicalSize::new(w, h));
            mock_elapsed_time(Duration::from_millis(50));
            let (auto, light, gradient) = (span("Auto"), span("Light"), span("Hero gradient"));
            assert!(light.1 - auto.0 < 240.0, "{w}: {auto:?} {light:?}");
            assert!((light.1 - gradient.1).abs() < 8.0, "{w}: {light:?} {gradient:?}");
        }
    }

    /// The control with this label, not its name's text.
    fn control(window: &MainWindow, label: &str, role: AccessibleRole) -> ElementHandle {
        ElementHandle::find_by_accessible_label(window, label).find(|e| e.accessible_role() == Some(role)).expect(label)
    }

    /// In the owner's window the list stops at 520 px beside the details, a switch in the pane
    /// stays near its name, and buttons and fields keep their kind's width instead of the row's.
    #[test]
    fn wide_windows_keep_controls_near_their_names() {
        let window = window();
        window.set_has_details(true);
        window.set_details(super::Details {
            title: "Lumen Home".into(),
            toggles: super::model(vec![view::toggle("autoconnect", "Connect automatically", "", true)]),
            ..Default::default()
        });
        window.set_bottom_label("Connect to hidden network…".into());
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        let list = ElementHandle::find_by_element_id(&window, "MainWindow::list-card").next().expect("the list");
        assert!(list.size().width <= 520.0, "{}", list.size().width);
        let name = control(&window, "Connect automatically", AccessibleRole::Text).absolute_position().x;
        let switch = control(&window, "Connect automatically", AccessibleRole::Switch);
        assert!(switch.absolute_position().x - name < 720.0, "{} {name}", switch.absolute_position().x);
        // Drawn 20 px tall, in a 24 px target.
        assert_eq!(switch.size().height, 24.0);
        let hidden = control(&window, "Connect to hidden network…", AccessibleRole::Button).size().width;
        assert!(hidden < 300.0, "{hidden}");

        window.set_page("hotspot".into());
        window.set_hotspot_available(true);
        for field in ["Network name", "Password"] {
            let width = control(&window, field, AccessibleRole::TextInput).size().width;
            assert!(width <= 360.0, "{field}: {width}");
        }

        window.set_page("displays".into());
        window.set_displays(super::DisplaysView { state: "list".into(), ..Default::default() });
        mock_elapsed_time(Duration::from_millis(50));
        let resolution = control(&window, "Resolution", AccessibleRole::Combobox).size().width;
        assert!(resolution <= 360.0, "{resolution}");
        // Turned off, Apply is a grey button, not a faded accent one.
        let apply = control(&window, "Apply", AccessibleRole::Button);
        assert_eq!((apply.accessible_enabled(), apply.computed_opacity()), (Some(false), 1.0));
    }

    /// Settings: "Follow wallpaper" is turned off (not only faded) while there are no wallpaper
    /// colours, the passwords line isn't a setting row, and Esc closes the dialog.
    #[test]
    fn settings_follow_needs_wallpaper_colours_and_esc_closes() {
        let window = window();
        let acted = Rc::new(RefCell::new(Vec::new()));
        let a = acted.clone();
        window.on_ap_act(move |verb, _| a.borrow_mut().push(verb.to_string()));
        let closed = Rc::new(RefCell::new(0));
        let c = closed.clone();
        window.on_settings_closed(move || *c.borrow_mut() += 1);
        window.set_keyring_label("Kept in KWallet".into());
        window.set_ap_follow_available(false);
        window.set_settings_section("appearance".into());
        window.set_settings_open(true);
        let follow = control(&window, "Follow wallpaper", AccessibleRole::Switch);
        assert_eq!(follow.accessible_enabled(), Some(false));
        follow.invoke_accessible_default_action();
        assert!(acted.borrow().is_empty(), "{:?}", acted.borrow());
        window.set_settings_section("passwords".into());
        assert!(
            ElementHandle::find_by_accessible_label(&window, "Passwords \"for me only\": Kept in KWallet.")
                .next()
                .is_some()
        );
        press(&window, Key::Escape);
        assert_eq!(*closed.borrow(), 1);
    }

    /// Clicks reach the controls of the section shown: its switches, Mode's options, the
    /// theme swatches, About's buttons, and the dialog's Close (T-233).
    #[test]
    fn settings_controls_take_clicks() {
        let window = window();
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        let got = Rc::new(RefCell::new(Vec::new()));
        let g = got.clone();
        window.on_option_toggled(move |id| g.borrow_mut().push(format!("option {id}")));
        let g = got.clone();
        window.on_ap_act(move |verb, i| g.borrow_mut().push(format!("{verb} {i}")));
        let g = got.clone();
        window.on_settings_link(move |what| g.borrow_mut().push(format!("open {what}")));
        let g = got.clone();
        window.on_settings_closed(move || g.borrow_mut().push("closed".into()));
        window.set_options(super::model(vec![view::toggle("notifications", "Notifications", "", true)]));
        window.set_login(super::StartAtLogin { on: true, enabled: true, ..Default::default() });
        window.set_ap_swatches(super::model(vec![
            super::ThemeSwatch { name: "Teal".into(), ..Default::default() },
            super::ThemeSwatch { name: "Blue".into(), ..Default::default() },
        ]));
        window.set_settings_section("general".into());
        window.set_settings_open(true);
        mock_elapsed_time(Duration::from_millis(50));
        let click = |label: &str, role: AccessibleRole| {
            control(&window, label, role).mock_single_click(PointerEventButton::Left);
            mock_elapsed_time(Duration::from_millis(50));
        };
        click("Notifications", AccessibleRole::Switch);
        click("Start at login", AccessibleRole::Switch);
        window.set_settings_section("appearance".into());
        mock_elapsed_time(Duration::from_millis(50));
        click("Blue", AccessibleRole::Button);
        click("Hero gradient", AccessibleRole::Switch);
        let light = ElementHandle::find_by_accessible_label(&window, "Light").last().expect("Light");
        light.mock_single_click(PointerEventButton::Left);
        mock_elapsed_time(Duration::from_millis(50));
        window.set_settings_section("about".into());
        mock_elapsed_time(Duration::from_millis(50));
        let open = ElementHandle::find_by_accessible_label(&window, "Open")
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .count();
        assert_eq!(open, 2, "About's two Open buttons");
        ElementHandle::find_by_accessible_label(&window, "Open")
            .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .unwrap()
            .mock_single_click(PointerEventButton::Left);
        mock_elapsed_time(Duration::from_millis(50));
        click("Close", AccessibleRole::Button);
        assert_eq!(
            *got.borrow(),
            ["option notifications", "option login", "theme 1", "gradient 0", "mode 2", "open config", "closed"]
        );
    }

    #[test]
    fn navigation_ids_open_settings_at_a_section() {
        assert_eq!(super::settings_section("settings"), Some("general"));
        assert_eq!(super::settings_section("settings/updates"), Some("updates"));
        assert_eq!(super::settings_section("settings/nowhere"), None);
        assert_eq!(super::settings_section("settingsx"), None);
        assert_eq!(super::settings_section("wifi"), None);
    }

    /// Two providers both call their file client.ovpn (most do): each connection keeps its own
    /// certificates and key, and forgetting one takes only its own.
    #[test]
    fn a_second_openvpn_file_with_the_same_name_keeps_the_first_one_s_key() {
        let home = std::env::temp_dir().join(format!("lituus-ovpn-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let file = |key: &str| format!("client\nremote vpn.example.org 1194\n<ca>\nCA\n</ca>\n<key>\n{key}\n</key>\n");
        // What import_file does with the chosen file, for a new connection.
        let import = |text: &str, path: &str| {
            let uuid = super::secrets::new_uuid();
            let imported = super::openvpn::import(text, path, &super::openvpn::cert_dir(&home, &uuid)).unwrap();
            for (path, contents) in &imported.files {
                lituus_fs::write_private(path, contents).unwrap();
            }
            (uuid, std::path::PathBuf::from(imported.form.key))
        };
        let (first_uuid, first) = import(&file("KEY-A"), "/home/u/a/client.ovpn");
        let (_, second) = import(&file("KEY-B"), "/home/u/b/client.ovpn");
        let first_key = std::fs::read_to_string(&first).unwrap();
        super::openvpn::remove_files(&home, &first_uuid);
        let left = (first.exists(), second.exists());
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(first_key, "KEY-A\n", "the first connection's key file now holds the second one's key");
        assert_ne!(first, second, "both connections point at the same key file");
        assert_eq!(left, (false, true), "forgetting the first takes its files only");
    }

    /// A check box and a segmented control show the app's state, also after a click on them:
    /// the page's Revert (or the Keep timeout) puts the old value back.
    #[test]
    fn a_clicked_check_box_and_segmented_still_follow_the_app() {
        let window = window();
        window.set_page("displays".into());
        let shown =
            || super::DisplaysView { state: "list".into(), sel_enabled: true, rotation: 0, ..Default::default() };
        window.set_displays(shown());
        let enabled = || control(&window, "Enabled", AccessibleRole::Checkbox);
        let rotations = || {
            control(&window, "Rotation", AccessibleRole::RadioGroup)
                .query_descendants()
                .match_accessible_role(AccessibleRole::RadioButton)
                .find_all()
        };
        let rotation = || rotations().iter().position(|e| e.accessible_checked() == Some(true));
        assert_eq!((enabled().accessible_checked(), rotation()), (Some(true), Some(0)));
        enabled().invoke_accessible_default_action();
        rotations()[1].invoke_accessible_default_action();
        // Revert: the app's state is as before, and it says so.
        window.set_displays(super::DisplaysView { status: "No changes".into(), ..shown() });
        assert_eq!(enabled().accessible_checked(), Some(true), "Enabled");
        assert_eq!(rotation(), Some(0), "Rotation");
    }

    /// The same for a drop-down list, clicked with the mouse.
    #[test]
    fn a_clicked_select_still_follows_the_app() {
        let window = window();
        window.set_page("displays".into());
        let strings = |v: &[&str]| super::model(v.iter().map(|&t| SharedString::from(t)).collect());
        let shown = |scale| super::DisplaysView {
            state: "list".into(),
            scales: strings(&["100 %", "125 %", "150 %"]),
            scale,
            ..Default::default()
        };
        window.set_displays(shown(0));
        let chosen = Rc::new(RefCell::new(Vec::new()));
        let seen = chosen.clone();
        window.on_displays_act(move |verb, arg, _| seen.borrow_mut().push(format!("{verb} {arg}")));
        let select = || control(&window, "Scale", AccessibleRole::Combobox);
        assert_eq!(select().accessible_value().as_deref(), Some("100 %"));
        let (at, size) = (select().absolute_position(), select().size());
        click(&window, at.x + 20.0, at.y + size.height / 2.0);
        mock_elapsed_time(Duration::from_millis(50));
        // The list opens 4 px under the field, with 4 px of padding and 32 px per option: the second.
        click(&window, at.x + 20.0, at.y + size.height + 4.0 + 4.0 + 32.0 + 16.0);
        mock_elapsed_time(Duration::from_millis(50));
        assert_eq!(*chosen.borrow(), ["scale 1"]);
        // The 15 s ran out: Hyprland is back at 100 %, and the app says so.
        window.set_displays(super::DisplaysView { status: "No changes".into(), ..shown(0) });
        assert_eq!(select().accessible_value().as_deref(), Some("100 %"));
    }

    fn text_field(window: &MainWindow, label: &str) -> ElementHandle {
        control(window, label, AccessibleRole::TextInput)
    }

    /// The labels of an app's text fields in its details.
    const APP_FIELDS: [&str; 5] = ["Name", "Description", "Command", "Search words", "Window class"];

    fn an_app(id: &str, name: &str) -> super::AppsView {
        super::AppsView {
            state: "list".into(),
            has_app: true,
            id: id.into(),
            title: name.into(),
            name: name.into(),
            comment: format!("{name}'s description").into(),
            exec: format!("{id} %u").into(),
            keywords: format!("{id}; words").into(),
            wm_class: id.into(),
            ..Default::default()
        }
    }

    fn field_values(v: &super::AppsView) -> [SharedString; 5] {
        [v.name.clone(), v.comment.clone(), v.exec.clone(), v.keywords.clone(), v.wm_class.clone()]
    }

    /// Each text field of an app's details shows the selected app's value, also after it was
    /// typed in and saved.
    #[test]
    fn an_apps_field_follows_the_selected_app() {
        let window = window();
        window.window().set_size(LogicalSize::new(2000.0, 1400.0));
        window.set_page("apps".into());
        let mut stale = Vec::new();
        for (i, label) in APP_FIELDS.into_iter().enumerate() {
            window.set_apps(an_app("firefox", "Firefox"));
            text_field(&window, label).mock_single_click(PointerEventButton::Left);
            press(&window, "X");
            press(&window, Key::Return);
            let next = an_app("thunderbird", "Thunderbird");
            window.set_apps(next.clone());
            // The window's next turn.
            mock_elapsed_time(Duration::ZERO);
            let shown = text_field(&window, label).accessible_value().unwrap();
            if shown != field_values(&next)[i] {
                stale.push(format!("{label}: {shown:?}"));
            }
        }
        assert!(stale.is_empty(), "fields still showing what was typed for Firefox: {stale:?}");
    }

    /// Text typed for one app and not yet saved isn't saved to the app selected next, even when
    /// that app has the same text in the field (two apps without a window class, say).
    #[test]
    fn text_typed_for_one_app_isnt_saved_to_the_next() {
        let window = window();
        window.window().set_size(LogicalSize::new(2000.0, 1400.0));
        window.set_page("apps".into());
        let acted = Rc::new(RefCell::new(Vec::<String>::new()));
        let (a, w) = (acted.clone(), window.as_weak());
        // As apps::act does: the change goes to the app selected at that moment.
        window.on_apps_act(move |verb, arg| {
            a.borrow_mut().push(format!("{verb} {arg:?} -> {}", w.unwrap().get_apps().id))
        });
        let twin = super::AppsView { id: "librewolf".into(), ..an_app("firefox", "Firefox") };
        for next in [an_app("thunderbird", "Thunderbird"), twin] {
            for label in APP_FIELDS {
                window.set_apps(an_app("firefox", "Firefox"));
                text_field(&window, label).mock_single_click(PointerEventButton::Left);
                press(&window, "X");
                // A click on the next app's row: the field keeps the focus. Then the focus leaves it.
                window.set_apps(next.clone());
                press(&window, Key::Tab);
            }
        }
        let wrong: Vec<String> = acted.borrow().iter().filter(|a| !a.ends_with("-> firefox")).cloned().collect();
        assert!(wrong.is_empty(), "saved to another app: {wrong:?}");
    }

    /// A render with nothing changed leaves the text being typed in an update command, and the
    /// focus in it.
    #[test]
    fn typing_an_update_command_survives_a_render() {
        let window = window();
        window.window().set_size(LogicalSize::new(2000.0, 1400.0));
        super::APP.with(|app| {
            let mut app = app.borrow_mut();
            app.settings_open = true;
            app.system.updates.found = Some(vec![lituus_system::updates::Found {
                manager: lituus_system::updates::Manager::Pacman,
                program: "pacman".into(),
                source: "core, extra".into(),
                default_command: "sudo pacman -Syu".into(),
            }]);
        });
        window.set_settings_section("updates".into());
        super::render(&window);
        let field = || text_field(&window, "pacman update command");
        assert_eq!(field().accessible_value().unwrap(), "sudo pacman -Syu");
        field().mock_single_click(PointerEventButton::Left);
        press(&window, "x");
        assert_ne!(field().accessible_value().unwrap(), "sudo pacman -Syu", "the x was typed");
        // The next render, as anything that changes renders.
        super::render(&window);
        mock_elapsed_time(Duration::ZERO);
        assert_ne!(field().accessible_value().unwrap(), "sudo pacman -Syu", "the typed x is gone");
        press(&window, "y");
        assert!(field().accessible_value().unwrap().contains('y'), "the field lost the focus");
    }

    /// Every event renders (R3-1). Closed to the tray or started in the background, there's nobody
    /// to build the pages for: a hidden window's pages are left alone, and built when it's shown.
    #[test]
    fn a_hidden_window_builds_no_pages() {
        let window = window();
        super::APP.with(|app| {
            let mut app = app.borrow_mut();
            app.ui.page = view::Page::Sound;
            app.sound.not_running = true;
        });
        super::hide(&window);
        super::render(&window);
        assert_eq!(window.get_sound().state, "", "the Sound page was built behind a hidden window");
        super::show(&window);
        assert_eq!(window.get_sound().state, "not-running", "showing the window builds its page");
    }

    /// And in a window that shows, only the page that's open is built (R3-1): the others' views
    /// were built and handed to Slint on every event, whichever page was open.
    #[test]
    fn only_the_open_page_is_built() {
        let window = window();
        super::APP.with(|app| {
            let mut app = app.borrow_mut();
            app.sound.not_running = true;
            app.ui.page = view::Page::Bluetooth;
        });
        super::render(&window);
        assert_eq!(window.get_page(), "bluetooth");
        assert_eq!(window.get_sound().state, "", "the Sound page was built while Bluetooth was open");
        assert_eq!(window.get_empty_title(), "", "the Wi-Fi page was built while Bluetooth was open");
        super::APP.with(|app| app.borrow_mut().ui.page = view::Page::Sound);
        super::render(&window);
        assert_eq!(window.get_sound().state, "not-running");
        super::APP.with(|app| app.borrow_mut().ui.page = view::Page::Wifi);
        super::render(&window);
        assert_eq!(window.get_empty_title(), "Reading NetworkManager…");
    }

    /// The Printers page reads CUPS every few seconds while it's open (R3-2): not behind a hidden
    /// window, where it went on for as long as Lituus ran in the tray, and not on another page.
    /// Closing the window tells the worker at once, not at the next event.
    #[test]
    fn a_hidden_printers_page_is_not_open() {
        let window = window();
        let (commands, mut worker) = tokio::sync::mpsc::unbounded_channel();
        super::APP.with(|app| app.borrow_mut().printers.commands = Some(commands));
        let open = || super::APP.with(|app| app.borrow().printers.open);
        // What the worker was told last about the page showing.
        let mut told = || {
            let mut last = None;
            while let Ok(command) = worker.try_recv() {
                if let super::printers::Command::Shown(on) = command {
                    last = Some(on);
                }
            }
            last
        };
        super::APP.with(|app| app.borrow_mut().ui.page = view::Page::Printers);
        super::render(&window);
        assert!(open() && told() == Some(true), "open while the window shows");
        super::hide(&window);
        assert!(!open() && told() == Some(false), "still open behind a hidden window");
        super::show(&window);
        assert!(open() && told() == Some(true), "showing the window opens it again");
        super::APP.with(|app| app.borrow_mut().ui.page = view::Page::Sound);
        super::render(&window);
        assert!(!open() && told() == Some(false), "still open on another page");
    }

    /// Add takes the name as it stands in the field, not as it was last handed over.
    #[test]
    fn add_an_app_takes_the_name_being_typed() {
        let window = window();
        window.set_page("apps".into());
        let acted = Rc::new(RefCell::new(Vec::<String>::new()));
        let a = acted.clone();
        window.on_apps_act(move |verb, arg| a.borrow_mut().push(format!("{verb} {arg}")));
        window.set_apps(super::AppsView {
            state: "list".into(),
            add_open: true,
            add_program: "~/Applications/Game.AppImage".into(),
            add_name: "Game".into(),
            add_can_save: true,
            ..Default::default()
        });
        text_field(&window, "Name").mock_single_click(PointerEventButton::Left);
        press(&window, "X");
        control(&window, "Add", AccessibleRole::Button).mock_single_click(PointerEventButton::Left);
        assert_eq!(*acted.borrow(), ["add-name GameX", "add-save "]);
    }

    /// A website's Add waits for its address: one being typed counts, and Add hands it over
    /// first. The name it fills in isn't overwritten by the empty field's.
    #[test]
    fn add_a_website_takes_the_address_being_typed() {
        let window = window();
        window.set_page("apps".into());
        let acted = Rc::new(RefCell::new(Vec::<String>::new()));
        let (a, w) = (acted.clone(), window.as_weak());
        window.on_apps_act(move |verb, arg| {
            a.borrow_mut().push(format!("{verb} {arg}"));
            // As apps::act does: the address names the app, and then there's something to add.
            if verb == "add-address" {
                let w = w.unwrap();
                w.set_apps(super::AppsView {
                    add_address: arg,
                    add_name: "Todoist".into(),
                    add_can_save: true,
                    ..w.get_apps()
                });
            }
        });
        window.set_apps(super::AppsView {
            state: "list".into(),
            add_open: true,
            add_website: true,
            ..Default::default()
        });
        let add = || control(&window, "Add", AccessibleRole::Button);
        assert_eq!(add().accessible_enabled(), Some(false));
        text_field(&window, "Address").mock_single_click(PointerEventButton::Left);
        press(&window, "t");
        assert_eq!(add().accessible_enabled(), Some(true));
        add().mock_single_click(PointerEventButton::Left);
        assert_eq!(*acted.borrow(), ["add-address t", "add-save "]);
    }

    /// A press on a slider, a drag to `to` (a fraction of its width) and the release.
    fn drag(window: &impl ComponentHandle, slider: &ElementHandle, from: f32, to: f32) {
        let (p, s) = (slider.absolute_position(), slider.size());
        let at = |f: f32| LogicalPosition::new(p.x + s.width * f, p.y + s.height / 2.0);
        window.window().dispatch_event(WindowEvent::PointerMoved { position: at(from) });
        window
            .window()
            .dispatch_event(WindowEvent::PointerPressed { position: at(from), button: PointerEventButton::Left });
        window.window().dispatch_event(WindowEvent::PointerMoved { position: at((from + to) / 2.0) });
        window.window().dispatch_event(WindowEvent::PointerMoved { position: at(to) });
        window
            .window()
            .dispatch_event(WindowEvent::PointerReleased { position: at(to), button: PointerEventButton::Left });
    }

    fn volume(percent: f32) -> lituus_sound::Volume {
        lituus_sound::Volume { channels: vec![(lituus_sound::NORM as f32 * percent) as u32; 2], sides: vec![-1, 1] }
    }

    /// An app's volume slider (Sound › Apps) follows a drag past its first step: the render each
    /// step causes keeps the row, and with it the pointer's hold on the slider.
    #[test]
    fn an_app_volume_slider_can_be_dragged() {
        let window = window();
        super::APP.with(|app| {
            let mut app = app.borrow_mut();
            app.ui.page = view::Page::Sound;
            app.sound.snapshot = Some(lituus_sound::Snapshot {
                streams: vec![lituus_sound::Stream {
                    index: 7,
                    app: "Firefox".into(),
                    volume: volume(0.2),
                    ..Default::default()
                }],
                ..Default::default()
            });
        });
        window.set_sound_tab(0);
        super::render(&window);
        let got = Rc::new(RefCell::new(Vec::<f32>::new()));
        let (g, w) = (got.clone(), window.as_weak());
        // As the app does: the change renders at once, and PulseAudio's answer does again.
        window.on_sound_act(move |_, _, v| {
            g.borrow_mut().push(v);
            super::update(&w, |_| {});
            super::update(&w, |app| app.sound.snapshot.as_mut().unwrap().streams[0].volume = volume(v));
        });
        drag(&window, &control(&window, "Firefox volume", AccessibleRole::Slider), 0.3, 0.8);
        let last = *got.borrow().last().expect("the press moves it");
        assert!(last > 0.7, "the drag stopped at {last} ({:?})", got.borrow());
    }

    /// The balance moves with the arrow keys and a screen reader's steps (a step off the centre
    /// isn't snapped back to it), and a drag close to the centre lands on it (R5-5). A step up
    /// leaves a volume above the sliders' top where it is, rather than lowering it (R5-9).
    #[test]
    fn the_balance_steps_and_a_step_up_never_lowers_the_volume() {
        let window = window();
        window.set_page("sound".into());
        window.window().set_size(LogicalSize::new(2000.0, 1070.0));
        window.set_sound(super::SoundView {
            state: "list".into(),
            outputs_names: super::model(vec![SharedString::from("Speakers")]),
            output: 0,
            out_volume: 1.2,
            has_balance: true,
            max: 1.0,
            ..super::SoundView::default()
        });
        let acts = Rc::new(RefCell::new(Vec::<String>::new()));
        let a = acts.clone();
        window.on_sound_act(move |verb, _, v| a.borrow_mut().push(format!("{verb} {v:.2}")));
        let balance = control(&window, "Balance", AccessibleRole::Slider);
        balance.invoke_accessible_increment_action();
        balance.invoke_accessible_decrement_action();
        control(&window, "Output volume", AccessibleRole::Slider).invoke_accessible_increment_action();
        assert_eq!(*acts.borrow(), ["balance 0.05", "balance -0.05", "out-volume 1.20"]);
        acts.borrow_mut().clear();
        // Just right of the centre.
        drag(&window, &balance, 0.3, 0.51);
        assert_eq!(acts.borrow().last().map(String::as_str), Some("balance 0.00"), "{:?}", acts.borrow());
    }

    /// The same for an app's slider in the quick popup: it keeps its rows from one render to the
    /// next too.
    #[test]
    fn an_app_slider_in_the_quick_popup_can_be_dragged() {
        let window = window();
        super::APP.with(|app| {
            app.borrow_mut().sound.snapshot = Some(lituus_sound::Snapshot {
                default_sink: Some("speakers".into()),
                sinks: vec![lituus_sound::Device {
                    index: 40,
                    name: "speakers".into(),
                    description: "Speakers".into(),
                    volume: volume(0.5),
                    ..Default::default()
                }],
                streams: vec![lituus_sound::Stream {
                    index: 7,
                    app: "Firefox".into(),
                    device: 40,
                    volume: volume(0.2),
                    ..Default::default()
                }],
                ..Default::default()
            });
        });
        super::toggle_quick(&window, "sound");
        // Past the page's slide.
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        let popup = super::QUICK.with(|q| q.borrow().as_ref().map(|p| p.clone_strong())).expect("the popup");
        let got = Rc::new(RefCell::new(Vec::<f32>::new()));
        let (g, w) = (got.clone(), window.as_weak());
        // As the app does: the change renders at once, and PulseAudio's answer does again.
        popup.on_app_volume_moved(move |_, v| {
            g.borrow_mut().push(v);
            super::update(&w, |_| {});
            super::update(&w, |app| app.sound.snapshot.as_mut().unwrap().streams[0].volume = volume(v));
        });
        let slider = ElementHandle::find_by_accessible_label(&popup, "Firefox volume")
            .find(|e| e.accessible_role() == Some(AccessibleRole::Slider))
            .expect("Firefox's slider");
        drag(&popup, &slider, 0.3, 0.8);
        let last = *got.borrow().last().expect("the press moves it");
        assert!(last > 0.7, "the drag stopped at {last} ({:?})", got.borrow());
        super::hide_quick();
    }

    /// A drag on an app's slider in the quick popup while another app starts playing: the new app
    /// goes first (newest first), and the drag stays with its app (R6-3). `streams` are the apps
    /// playing before; the new one is "Bell" (9), and the drag is on Firefox (7).
    fn drag_in_the_quick_popup_while_an_app_starts(streams: &[(u32, &str)]) -> Vec<(String, f32)> {
        let window = window();
        let stream = |index: u32, app: &str| lituus_sound::Stream {
            index,
            app: app.into(),
            device: 40,
            volume: volume(0.2),
            ..Default::default()
        };
        let streams = streams.iter().map(|&(i, app)| stream(i, app)).collect();
        super::APP.with(|app| {
            app.borrow_mut().sound.snapshot = Some(lituus_sound::Snapshot {
                default_sink: Some("speakers".into()),
                sinks: vec![lituus_sound::Device {
                    index: 40,
                    name: "speakers".into(),
                    description: "Speakers".into(),
                    volume: volume(0.5),
                    ..Default::default()
                }],
                streams,
                ..Default::default()
            });
        });
        super::toggle_quick(&window, "sound");
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        let popup = super::QUICK.with(|q| q.borrow().as_ref().map(|p| p.clone_strong())).expect("the popup");
        let got = Rc::new(RefCell::new(Vec::<(String, f32)>::new()));
        let (g, w) = (got.clone(), window.as_weak());
        popup.on_app_volume_moved(move |id, v| {
            g.borrow_mut().push((id.to_string(), v));
            super::update(&w, |app| {
                let snap = app.sound.snapshot.as_mut().unwrap();
                if let Some(st) = snap.streams.iter_mut().find(|st| st.index.to_string() == id.as_str()) {
                    st.volume = volume(v);
                }
            });
        });
        let slider = ElementHandle::find_by_accessible_label(&popup, "Firefox volume")
            .find(|e| e.accessible_role() == Some(AccessibleRole::Slider))
            .expect("Firefox's slider");
        let (p, s) = (slider.absolute_position(), slider.size());
        let at = |f: f32| LogicalPosition::new(p.x + s.width * f, p.y + s.height / 2.0);
        let event = |e| popup.window().dispatch_event(e);
        event(WindowEvent::PointerMoved { position: at(0.3) });
        event(WindowEvent::PointerPressed { position: at(0.3), button: PointerEventButton::Left });
        event(WindowEvent::PointerMoved { position: at(0.4) });
        super::update(&window.as_weak(), |app| app.sound.snapshot.as_mut().unwrap().streams.push(stream(9, "Bell")));
        event(WindowEvent::PointerMoved { position: at(0.6) });
        event(WindowEvent::PointerMoved { position: at(0.8) });
        event(WindowEvent::PointerReleased { position: at(0.8), button: PointerEventButton::Left });
        super::hide_quick();
        got.take()
    }

    /// The popup full (three apps shown) when a fourth starts: the rows stay three, and matched
    /// by place the new app's row went into the one being dragged, so the drag went on as the
    /// new app (V6 of the third review).
    #[test]
    fn a_drag_in_a_full_quick_popup_stays_with_its_app() {
        let got = drag_in_the_quick_popup_while_an_app_starts(&[(5, "mpv"), (6, "Spotify"), (7, "Firefox")]);
        assert!(got.iter().all(|(id, _)| id == "7"), "the drag went to another app: {got:?}");
        assert!(got.last().is_some_and(|(_, v)| *v > 0.7), "the drag stopped: {got:?}");
    }

    /// One app, and a second starts: the rows went from one to two, and every row was built
    /// again, so the drag stopped (R6-3).
    #[test]
    fn a_drag_in_the_quick_popup_goes_on_when_a_second_app_starts() {
        let got = drag_in_the_quick_popup_while_an_app_starts(&[(7, "Firefox")]);
        assert!(got.iter().all(|(id, _)| id == "7"), "the drag went to another app: {got:?}");
        assert!(got.last().is_some_and(|(_, v)| *v > 0.7), "the drag stopped: {got:?}");
    }

    /// On the Sound page, an app above the one being dragged stops: the drag stays with its app
    /// (V6 of the third review).
    #[test]
    fn a_drag_on_the_sound_page_stays_when_an_app_above_stops() {
        let window = window();
        let stream = |index: u32, app: &str| lituus_sound::Stream {
            index,
            app: app.into(),
            volume: volume(0.2),
            ..Default::default()
        };
        super::APP.with(|app| {
            let mut app = app.borrow_mut();
            app.ui.page = view::Page::Sound;
            app.sound.snapshot = Some(lituus_sound::Snapshot {
                streams: vec![stream(3, "mpv"), stream(7, "Firefox")],
                ..Default::default()
            });
        });
        window.set_sound_tab(0);
        super::render(&window);
        let got = Rc::new(RefCell::new(Vec::<(String, f32)>::new()));
        let (g, w) = (got.clone(), window.as_weak());
        window.on_sound_act(move |_, id, v| {
            g.borrow_mut().push((id.to_string(), v));
            super::update(&w, |app| {
                let snap = app.sound.snapshot.as_mut().unwrap();
                if let Some(st) = snap.streams.iter_mut().find(|st| st.index.to_string() == id.as_str()) {
                    st.volume = volume(v);
                }
            });
        });
        let slider = control(&window, "Firefox volume", AccessibleRole::Slider);
        let (p, s) = (slider.absolute_position(), slider.size());
        let at = |f: f32| LogicalPosition::new(p.x + s.width * f, p.y + s.height / 2.0);
        let event = |e| window.window().dispatch_event(e);
        event(WindowEvent::PointerMoved { position: at(0.3) });
        event(WindowEvent::PointerPressed { position: at(0.3), button: PointerEventButton::Left });
        event(WindowEvent::PointerMoved { position: at(0.4) });
        // mpv stops: its row, above Firefox's, goes.
        super::update(&window.as_weak(), |app| app.sound.snapshot.as_mut().unwrap().streams.retain(|st| st.index != 3));
        event(WindowEvent::PointerMoved { position: at(0.6) });
        event(WindowEvent::PointerMoved { position: at(0.8) });
        event(WindowEvent::PointerReleased { position: at(0.8), button: PointerEventButton::Left });
        let got = got.borrow();
        assert!(got.iter().all(|(id, _)| id == "7"), "the drag went to another app: {got:?}");
        assert!(got.last().is_some_and(|(_, v)| *v > 0.7), "the drag stopped: {got:?}");
    }

    /// The same for a slider in a row of the command palette.
    #[test]
    fn a_palette_slider_can_be_dragged() {
        let window = window();
        super::connect_palette(&window);
        super::APP.with(|app| {
            let mut app = app.borrow_mut();
            app.sound.snapshot = Some(lituus_sound::Snapshot {
                default_sink: Some("speakers".into()),
                sinks: vec![lituus_sound::Device {
                    index: 40,
                    name: "speakers".into(),
                    description: "Speakers".into(),
                    volume: volume(0.2),
                    ..Default::default()
                }],
                ..Default::default()
            });
            super::palette::open(&mut app.command);
            super::palette::edited(&mut app.command, "output volume");
        });
        super::render(&window);
        let got = Rc::new(RefCell::new(Vec::<f32>::new()));
        let (g, w) = (got.clone(), window.as_weak());
        // The Sound page's part: PulseAudio takes the volume, and its answer renders.
        window.on_sound_act(move |_, _, v| {
            g.borrow_mut().push(v);
            super::update(&w, |app| app.sound.snapshot.as_mut().unwrap().sinks[0].volume = volume(v));
        });
        drag(&window, &control(&window, "Output volume", AccessibleRole::Slider), 0.3, 0.8);
        let last = *got.borrow().last().expect("the press moves it");
        assert!(last > 0.7, "the drag stopped at {last} ({:?})", got.borrow());
    }

    /// The app picker of Default apps, open with Firefox in it; what it was asked to do. Like the
    /// app, "Another app…" lists every app and leaves it open, Cancel closes it.
    fn picker(window: &MainWindow) -> Rc<RefCell<Vec<String>>> {
        window.set_page("default-apps".into());
        let acted = Rc::new(RefCell::new(Vec::<String>::new()));
        let (a, w) = (acted.clone(), window.as_weak());
        window.on_default_apps_act(move |verb, _| {
            a.borrow_mut().push(verb.to_string());
            let w = w.unwrap();
            let v = w.get_default_apps();
            match verb.as_str() {
                "picker-all" => w.set_default_apps(super::DefaultAppsView { picker_all: true, ..v }),
                "picker-close" => w.set_default_apps(super::DefaultAppsView { picker_open: false, ..v }),
                _ => {}
            }
        });
        window.set_default_apps(picker_view());
        mock_elapsed_time(Duration::ZERO);
        acted
    }

    fn picker_view() -> super::DefaultAppsView {
        let firefox = super::AppChoice { id: "firefox.desktop".into(), name: "Firefox".into(), ..Default::default() };
        super::DefaultAppsView {
            state: "list".into(),
            picker_open: true,
            picker_title: "Open web pages with".into(),
            picker_apps: super::model(vec![firefox]),
            ..Default::default()
        }
    }

    /// Past the window's checks for a focus that went away (150 ms each).
    fn wait_for_the_focus() {
        for _ in 0..3 {
            mock_elapsed_time(Duration::from_millis(200));
        }
    }

    /// Esc closes the app picker as long as nothing was done in it.
    #[test]
    fn esc_closes_the_app_picker() {
        let window = window();
        let acted = picker(&window);
        press(&window, Key::Escape);
        assert_eq!(*acted.borrow(), ["picker-close"]);
    }

    /// After "Another app…" (which goes away) the picker still has the keyboard: Esc closes it.
    #[test]
    fn the_app_picker_keeps_the_keyboard_after_another_app() {
        let window = window();
        let acted = picker(&window);
        tab_to(&window, "Another app…");
        press(&window, " ");
        wait_for_the_focus();
        press(&window, Key::Escape);
        assert_eq!(*acted.borrow(), ["picker-all", "picker-close"]);
    }

    /// Nor does Tab leave it for the page behind then.
    #[test]
    fn tab_stays_in_the_app_picker_after_another_app() {
        let window = window();
        let _acted = picker(&window);
        tab_to(&window, "Another app…");
        press(&window, " ");
        wait_for_the_focus();
        for _ in 0..6 {
            press(&window, Key::Tab);
            assert!(ring_on(&window, "Firefox") || ring_on(&window, "Cancel"), "the focus is behind the dialog");
        }
    }

    /// A render while a row of the picker has the focus (its rows are built again) leaves the
    /// keyboard on that row.
    #[test]
    fn the_app_picker_keeps_the_keyboard_through_a_render() {
        let window = window();
        let acted = picker(&window);
        tab_to(&window, "Firefox");
        // default_apps::render builds the picker's apps afresh.
        window.set_default_apps(picker_view());
        wait_for_the_focus();
        assert!(ring_on(&window, "Firefox"));
        press(&window, Key::Escape);
        assert_eq!(*acted.borrow(), ["picker-close"]);
    }

    /// A dialog's button that a render takes away while it has the focus: the dialog keeps the
    /// keyboard (Esc), and the page behind gets none of it.
    #[test]
    fn a_dialog_keeps_the_keyboard_when_its_focused_button_goes() {
        let window = window();
        let moved = Rc::new(RefCell::new(0));
        let m = moved.clone();
        window.on_move_selection(move |_| *m.borrow_mut() += 1);
        let acted = picker(&window);
        tab_to(&window, "Another app…");
        // Gone with the next render, as after "Another app…".
        window.set_default_apps(super::DefaultAppsView { picker_all: true, ..picker_view() });
        wait_for_the_focus();
        press(&window, Key::DownArrow);
        assert_eq!(*moved.borrow(), 0, "↓ moved the list behind the dialog");
        press(&window, Key::Escape);
        assert_eq!(*acted.borrow(), ["picker-close"]);
    }

    /// When Slint drops the focus of a control that scrolls out of sight, the window takes it:
    /// its keys (Ctrl K here) keep working.
    #[test]
    fn the_window_keeps_its_keys_when_the_focused_row_scrolls_away() {
        let window = window();
        window.set_page("wifi".into());
        let section = super::Section { title: "AVAILABLE".into(), rows: super::model(wifi_rows(30, 0)) };
        window.set_sections(super::model(vec![section]));
        let opened = Rc::new(RefCell::new(0));
        let o = opened.clone();
        window.on_palette_open(move || *o.borrow_mut() += 1);
        tab_to(&window, "Network 0, WPA2 · 5 GHz");
        let row = ElementHandle::find_by_accessible_label(&window, "Network 3, WPA2 · 5 GHz").next().unwrap();
        row.scroll(0.0, -3000.0);
        // Slint drops the focus at the next pointer event.
        window.window().dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(700.0, 400.0) });
        assert!(!ring_on(&window, "Network 0, WPA2 · 5 GHz"), "the row didn't scroll away");
        wait_for_the_focus();
        window.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Control.into() });
        press(&window, "k");
        window.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Control.into() });
        assert_eq!(*opened.borrow(), 1, "Ctrl K went nowhere");
    }

    /// Set up… (D-44) is a dialog like the others: Tab stays in it, and the focus goes back to
    /// Set up… after it.
    #[test]
    fn the_setup_dialog_gives_the_focus_back_to_set_up() {
        let window = window();
        window.set_page("shortcuts".into());
        window.set_shortcuts(super::ShortcutsView { state: "list".into(), not_loaded: true, ..Default::default() });
        let w = window.as_weak();
        window.global::<super::Setup>().on_open(move || {
            let window = w.unwrap();
            let setup = window.global::<super::Setup>();
            setup.set_steps(super::model(vec![super::SetupStep {
                id: "hyprland".into(),
                title: "Hyprland loads Lituus's settings".into(),
                chosen: true,
                ..Default::default()
            }]));
            setup.set_ready(true);
            setup.set_shown(true);
        });
        tab_to(&window, "Set up…");
        press(&window, Key::Return);
        assert!(window.global::<super::Setup>().get_shown());
        tab_to(&window, "Not now");
        for _ in 0..4 {
            press(&window, Key::Tab);
            assert!(
                ring_on(&window, "Not now")
                    || ring_on(&window, "Set up")
                    || ring_on(&window, "Hyprland loads Lituus's settings"),
                "the focus is behind the dialog"
            );
        }
        tab_to(&window, "Not now");
        press(&window, Key::Return);
        assert!(!window.global::<super::Setup>().get_shown());
        mock_elapsed_time(Duration::ZERO);
        assert!(ring_on(&window, "Set up…"));
    }

    /// Clicks a palette row's slider, then presses ↓, a letter and Esc: what the palette got of
    /// them, and its search text. `rebuilt`: the change replaced the rows, as a render does.
    fn keys_after_a_click_on_a_palette_slider(rebuilt: bool) -> (Vec<String>, String) {
        let window = window();
        let got = Rc::new(RefCell::new(Vec::<String>::new()));
        let g = got.clone();
        window.on_palette_key(move |key| g.borrow_mut().push(key.to_string()));
        let rows = || {
            super::model(vec![super::PaletteRow {
                kind: "slider".into(),
                id: "repeat-delay".into(),
                title: "Repeat delay".into(),
                pre: "Repeat delay".into(),
                value: 0.5,
                maximum: 1.0,
                step: 0.1,
                selected: true,
                ..Default::default()
            }])
        };
        window.set_palette_view(super::PaletteView {
            open: true,
            keys: super::model(vec![super::Hint::new("Esc", "Close")]),
            ..Default::default()
        });
        window.global::<super::PaletteRows>().set_rows(rows());
        let w = window.as_weak();
        window.on_palette_set(move |_, _| {
            if rebuilt {
                w.unwrap().global::<super::PaletteRows>().set_rows(rows());
            }
        });
        let slider = control(&window, "Repeat delay", AccessibleRole::Slider);
        let (p, s) = (slider.absolute_position(), slider.size());
        click(&window, p.x + s.width * 0.3, p.y + s.height / 2.0);
        wait_for_the_focus();
        press(&window, Key::DownArrow);
        press(&window, "d");
        press(&window, Key::Escape);
        let got = got.borrow().clone();
        (got, window.get_palette_query().to_string())
    }

    /// A click on a palette row's slider leaves the keyboard with the palette: ↑↓ and Esc still
    /// reach it, and typing goes to the search.
    #[test]
    fn the_palette_keeps_the_keyboard_after_a_click_on_its_slider() {
        assert_eq!(
            keys_after_a_click_on_a_palette_slider(false),
            (vec!["down".to_owned(), "esc".into()], "d".to_owned())
        );
    }

    /// Also when the change rebuilt the row, and the slider that took the focus is gone.
    #[test]
    fn the_palette_keeps_the_keyboard_after_its_slider_is_rebuilt() {
        assert_eq!(
            keys_after_a_click_on_a_palette_slider(true),
            (vec!["down".to_owned(), "esc".into()], "d".to_owned())
        );
    }

    /// Shortcuts with two of the user's own (Open Kitty, Close window); what was done to them.
    fn shortcuts_with_two_rows(window: &MainWindow) -> Rc<RefCell<Vec<String>>> {
        let acted = Rc::new(RefCell::new(Vec::new()));
        let a = acted.clone();
        window.on_shortcuts_act(move |verb, arg| a.borrow_mut().push(format!("{verb} {arg}")));
        window.set_page("shortcuts".into());
        let row = |id: &str, title: &str| super::ShortcutRow {
            id: id.into(),
            title: title.into(),
            keys: super::model(vec![SharedString::from("Super"), "Q".into()]),
            on: true,
            can_delete: true,
            ..Default::default()
        };
        window.set_shortcuts(super::ShortcutsView { state: "list".into(), editable: true, ..Default::default() });
        window.global::<super::ShortcutsRows>().set_rows(super::model(vec![
            super::ShortcutRow { label: "APPS".into(), ..Default::default() },
            row("c0", "Open Kitty"),
            row("c1", "Close window"),
        ]));
        mock_elapsed_time(Duration::from_millis(50));
        acted
    }

    /// When the shortcut dialog stops listening, the box that had the keyboard goes: the dialog
    /// takes it back, so the next Esc closes it (it went nowhere before).
    #[test]
    fn the_shortcut_dialog_keeps_the_keyboard_after_listening() {
        let window = window();
        let acted = shortcuts_with_two_rows(&window);
        let mut view = window.get_shortcuts();
        view.dialog = super::ShortcutDialog { open: true, listening: true, ..Default::default() };
        window.set_shortcuts(view.clone());
        mock_elapsed_time(Duration::from_millis(50));
        press(&window, Key::Escape);
        // The listening box takes the press (and reports the release, as it does every key's).
        assert!(acted.borrow().iter().any(|a| a == "d-stop "));
        // The app stops listening, as d-stop does.
        view.dialog.listening = false;
        window.set_shortcuts(view);
        mock_elapsed_time(Duration::from_millis(50));
        press(&window, Key::Escape);
        assert_eq!(acted.borrow().last().map(String::as_str), Some("d-cancel "));
    }

    /// A shortcut's ⋯ menu is worked from the keyboard: Enter opens it, ↓ and Enter choose from
    /// it, and the focus is back on ⋯ after it.
    #[test]
    fn a_shortcuts_menu_is_worked_from_the_keyboard() {
        let window = window();
        let acted = shortcuts_with_two_rows(&window);
        tab_to(&window, "More for Open Kitty");
        press(&window, Key::Return);
        mock_elapsed_time(Duration::from_millis(50));
        press(&window, Key::DownArrow);
        press(&window, Key::Return);
        assert_eq!(*acted.borrow(), ["toggle c0"]);
        assert!(ring_on(&window, "More for Open Kitty"));
        // Esc closes it without a choice, Delete… is the last one.
        press(&window, Key::Return);
        press(&window, Key::Escape);
        press(&window, Key::Return);
        for _ in 0..5 {
            press(&window, Key::DownArrow);
        }
        press(&window, Key::Return);
        assert_eq!(*acted.borrow(), ["toggle c0", "delete c0"]);
    }

    /// While the menu is open the keys are its own: Tab and Enter don't reach the rows behind it.
    #[test]
    fn an_open_shortcuts_menu_keeps_the_keys_from_the_page() {
        let window = window();
        let acted = shortcuts_with_two_rows(&window);
        tab_to(&window, "More for Open Kitty");
        press(&window, Key::Return);
        mock_elapsed_time(Duration::from_millis(50));
        press(&window, Key::Tab);
        // The menu keeps the focus too: the window doesn't take it back.
        wait_for_the_focus();
        press(&window, Key::Tab);
        press(&window, Key::Return);
        assert_eq!(*acted.borrow(), ["open c0"]);
    }

    /// "Add a port" (a bridge's or a bond's): Tab reaches a device that can be one, and Enter
    /// adds it; one that can't isn't a stop.
    #[test]
    fn a_port_is_added_from_the_keyboard() {
        let window = window();
        let chosen = Rc::new(RefCell::new(Vec::new()));
        let c = chosen.clone();
        window.on_editor_port_chosen(move |interface| c.borrow_mut().push(interface.to_string()));
        window.set_editor_open(true);
        mock_elapsed_time(Duration::ZERO);
        mock_elapsed_time(Duration::from_millis(300));
        window.set_editor_options(super::EditorOptions {
            candidates: super::model(vec![
                super::PortCandidateUi {
                    interface: "wlp2s0".into(),
                    meta: "Wi-Fi".into(),
                    blocked: "Wi-Fi can't be a port.".into(),
                    ..Default::default()
                },
                super::PortCandidateUi { interface: "enp3s0".into(), meta: "Ethernet".into(), ..Default::default() },
            ]),
            ..Default::default()
        });
        window.set_editor_ports_open(true);
        mock_elapsed_time(Duration::from_millis(50));
        assert_eq!(tab_to(&window, "enp3s0, Ethernet"), 1, "the blocked device was a stop");
        press(&window, Key::Return);
        assert_eq!(*chosen.borrow(), ["enp3s0"]);
    }

    /// The app's icon is a button the keyboard reaches: it opens the icon chooser.
    #[test]
    fn an_apps_icon_is_a_button() {
        let window = window();
        window.window().set_size(LogicalSize::new(2000.0, 1400.0));
        window.set_page("apps".into());
        let acted = Rc::new(RefCell::new(Vec::<String>::new()));
        let a = acted.clone();
        window.on_apps_act(move |verb, _| a.borrow_mut().push(verb.to_string()));
        window.set_apps(an_app("firefox", "Firefox"));
        control(&window, "Change icon", AccessibleRole::Button).invoke_accessible_default_action();
        tab_to(&window, "Change icon");
        press(&window, Key::Return);
        assert_eq!(*acted.borrow(), ["icon-open", "icon-open"]);
    }

    /// In the icon chooser the search has the keyboard when it opens, and Tab reaches the icons
    /// it found: Enter picks one.
    #[test]
    fn an_icon_is_chosen_from_the_keyboard() {
        let window = window();
        window.window().set_size(LogicalSize::new(2000.0, 1400.0));
        window.set_page("apps".into());
        let acted = Rc::new(RefCell::new(Vec::<String>::new()));
        let a = acted.clone();
        window.on_apps_act(move |verb, arg| a.borrow_mut().push(format!("{verb} {arg}")));
        let icon =
            |id: &str| super::AppChoice { id: id.into(), name: id.into(), letter: "F".into(), ..Default::default() };
        window.set_apps(super::AppsView {
            icon_open: true,
            icon_title: "Firefox's icon".into(),
            icon_results: super::model(vec![icon("firefox"), icon("firefox-esr")]),
            ..an_app("firefox", "Firefox")
        });
        mock_elapsed_time(Duration::ZERO);
        press(&window, "f");
        assert_eq!(*acted.borrow(), ["icon-query f"]);
        tab_to(&window, "firefox-esr");
        press(&window, Key::Return);
        assert_eq!(acted.borrow().last().unwrap(), "icon-pick firefox-esr");
    }

    /// The hero's pill switches are what a screen reader hears when they have the focus: a
    /// switch with its name and state (the switch drawn in them is only a picture).
    #[test]
    fn a_pill_switch_is_announced_as_a_switch() {
        let window = window();
        let switched = Rc::new(RefCell::new(0));
        let s = switched.clone();
        window.on_wifi_switched(move || *s.borrow_mut() += 1);
        window.set_wifi_available(true);
        window.set_wifi_on(true);
        let switches: Vec<ElementHandle> = ElementHandle::find_by_accessible_label(&window, "Wi-Fi")
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Switch))
            .collect();
        assert_eq!(switches.len(), 1, "one switch named Wi-Fi");
        assert_eq!(switches[0].accessible_checked(), Some(true));
        // Tab reaches that switch itself: the ring, 2 px around the control with the focus, is
        // around it.
        let (p, ps) = (switches[0].absolute_position(), switches[0].size());
        let on_it = (0..60).any(|_| {
            press(&window, Key::Tab);
            ElementHandle::find_by_element_id(&window, "Focusable::ring").next().is_some_and(|ring| {
                let (r, rs) = (ring.absolute_position(), ring.size());
                (r.x + 4.0 - p.x).abs() < 0.5
                    && (r.y + 4.0 - p.y).abs() < 0.5
                    && (rs.width - ps.width - 8.0).abs() < 0.5
            })
        });
        assert!(on_it, "the switch never had the focus");
        switches[0].invoke_accessible_default_action();
        assert_eq!(*switched.borrow(), 1);
    }

    /// Apps' filter chips say which one is on, to a screen reader too; a category is a value,
    /// not a filter.
    #[test]
    fn a_filter_chip_says_whether_its_on() {
        let window = window();
        window.window().set_size(LogicalSize::new(2000.0, 1400.0));
        window.set_page("apps".into());
        let filter = |id: &str, label: &str, selected: bool| super::AppFilter {
            id: id.into(),
            label: label.into(),
            selected,
            ..Default::default()
        };
        window.set_apps(super::AppsView {
            filters: super::model(vec![filter("all", "All", false), filter("changed", "Edited", true)]),
            ..an_app("blender", "Blender")
        });
        window
            .global::<super::AppsRows>()
            .set_category_lines(super::model(vec![super::ChipLine { items: super::model(vec!["Graphics".into()]) }]));
        let chip = |label: &str| control(&window, label, AccessibleRole::Button);
        assert_eq!((chip("All").accessible_checkable(), chip("All").accessible_checked()), (Some(true), Some(false)));
        assert_eq!(chip("Edited").accessible_checked(), Some(true));
        assert_eq!(chip("Graphics").accessible_checkable(), Some(false));
    }

    /// Wallpaper from the keyboard: a folder used before, from the folder button's menu, and the
    /// monitors a picture goes on (Enter picks one, Ctrl+Enter adds another, as Ctrl+click does).
    #[test]
    fn wallpapers_folders_and_monitors_are_chosen_from_the_keyboard() {
        let window = window();
        window.window().set_size(LogicalSize::new(2000.0, 1400.0));
        window.set_page("wallpaper".into());
        let acted = Rc::new(RefCell::new(Vec::<String>::new()));
        let a = acted.clone();
        window.on_wallpaper_act(move |verb, arg, value| a.borrow_mut().push(format!("{verb} {arg} {value}")));
        let monitor = |name: &str, x: f32| super::WallpaperMonitor {
            name: name.into(),
            model: "Dell U2720Q".into(),
            x,
            w: 0.5,
            h: 1.0,
            ..Default::default()
        };
        let view = || super::WallpaperView {
            state: "list".into(),
            aspect: 3.5,
            folder: "~/Pictures".into(),
            recent: super::model(vec![SharedString::from("~/Pictures"), "~/Wallpapers".into()]),
            monitors: super::model(vec![monitor("DP-3", 0.0), monitor("DP-5", 0.5)]),
            ..Default::default()
        };
        window.set_wallpaper(view());
        tab_to(&window, "Folder");
        press(&window, Key::Return);
        press(&window, Key::DownArrow);
        press(&window, Key::Return);
        // Include pictures in subfolders keeps the menu open; Esc closes it.
        press(&window, Key::Return);
        press(&window, Key::DownArrow);
        press(&window, Key::DownArrow);
        press(&window, " ");
        press(&window, Key::Escape);
        assert!(ring_on(&window, "Folder"));
        tab_to(&window, "DP-3, Dell U2720Q");
        press(&window, Key::Return);
        tab_to(&window, "DP-5, Dell U2720Q");
        // A render builds the monitors again: the focus stays on DP-5.
        window.set_wallpaper(view());
        wait_for_the_focus();
        assert!(ring_on(&window, "DP-5, Dell U2720Q"));
        window.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Control.into() });
        press(&window, Key::Return);
        window.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Control.into() });
        assert_eq!(*acted.borrow(), ["folder ~/Wallpapers 0", "subfolders  0", "target  1", "target-add  2"]);
    }

    /// A wallpaper's tile keeps the focus through a render, which builds the tiles again (after
    /// Random, Tab went to a tile, and the next render dropped the focus to the window).
    #[test]
    fn a_wallpaper_tile_keeps_the_focus_through_a_render() {
        let window = window();
        window.window().set_size(LogicalSize::new(2000.0, 1400.0));
        window.set_page("wallpaper".into());
        let view = || super::WallpaperView {
            state: "list".into(),
            aspect: 1.8,
            folder: "~/Pictures".into(),
            tiles: super::model(vec![super::WallpaperTile {
                id: "/home/u/Pictures/teal.png".into(),
                name: "teal.png".into(),
                sub: "320 × 180".into(),
                ..Default::default()
            }]),
            ..Default::default()
        };
        window.set_wallpaper(view());
        tab_to(&window, "Random");
        press(&window, Key::Tab);
        assert!(ring_on(&window, "teal.png, 320 × 180"));
        window.set_wallpaper(view());
        wait_for_the_focus();
        assert!(ring_on(&window, "teal.png, 320 × 180"), "the focus went with the old tile");
    }
}
