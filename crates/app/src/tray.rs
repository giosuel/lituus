//! The tray icon: a StatusNotifierItem (what Waybar's `tray` module, KDE and most bars show),
//! with the menu as DBusMenu items the bar draws itself. Left-click opens the quick popup.
//!
//! It runs on a thread of its own; the window's event loop sends it what to show, and gets back
//! what was picked.

use std::sync::Arc;

use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, MenuItem, RadioGroup, RadioItem, StandardItem, SubMenu};

use crate::quick::{NETWORKS, Quick};
use crate::theme::Rgb;

/// What the user did in the tray.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Left-click on the icon.
    Activate,
    /// A network, by its row ID: connect to it (nothing, if it's the connected one).
    Connect(String),
    /// A VPN, by its row ID: connect, or disconnect a connected one.
    Toggle(String),
    SetWifi(bool),
    SetAirplane(bool),
    Open,
    Settings,
    Quit,
}

type Sink = Arc<dyn Fn(Event) + Send + Sync>;

struct Tray {
    quick: Quick,
    sink: Sink,
    /// The theme's accent, which the icon is painted in, and the icon in it.
    accent: Option<Rgb>,
    pixmap: Vec<ksni::Icon>,
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        crate::APP_ID.into()
    }

    fn title(&self) -> String {
        "Lituus".into()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::Hardware
    }

    /// Lituus's logo as a badge in the theme's accent, always (D-103, D-110), and no icon name:
    /// the icon theme's symbolic network icons were drawn in the theme's grey for the desktop to
    /// recolour, and Waybar's tray doesn't, so on a dark bar they were dark shapes. The connection
    /// is in the tooltip and the menu.
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.pixmap.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let (title, description) = tool_tip(&self.quick);
        ksni::ToolTip { title, description, ..Default::default() }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        (self.sink)(Event::Activate);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        menu(&self.quick)
    }
}

fn item(label: &str, event: Event) -> MenuItem<Tray> {
    StandardItem {
        label: label.into(),
        activate: Box::new(move |t: &mut Tray| (t.sink)(event.clone())),
        ..Default::default()
    }
    .into()
}

fn check(label: &str, checked: bool, enabled: bool, event: Event) -> MenuItem<Tray> {
    CheckmarkItem {
        label: label.into(),
        checked,
        enabled,
        activate: Box::new(move |t: &mut Tray| (t.sink)(event.clone())),
        ..Default::default()
    }
    .into()
}

fn info(label: &str) -> MenuItem<Tray> {
    StandardItem { label: label.into(), enabled: false, ..Default::default() }.into()
}

/// The tooltip: the Wi-Fi line, as at the top of the menu, then what else is on.
fn tool_tip(q: &Quick) -> (String, String) {
    let mut more = Vec::new();
    if q.wired {
        more.push("Wired: connected".to_owned());
    }
    more.extend(q.vpns.iter().filter(|v| v.connected).map(|v| format!("VPN: {}", v.name)));
    if q.airplane {
        more.push("Airplane mode".to_owned());
    }
    (q.status.clone(), more.join("\n"))
}

/// The menu as the mockup has it: status, Wi-Fi switch, networks (connected one selected), VPNs,
/// airplane mode, then the window.
fn menu(q: &Quick) -> Vec<MenuItem<Tray>> {
    let mut items = vec![info(&q.status), check("Wi-Fi", q.wifi_on, q.wifi_available, Event::SetWifi(!q.wifi_on))];
    if !q.networks.is_empty() {
        items.push(MenuItem::Separator);
        let (first, rest) = q.networks.split_at(q.networks.len().min(NETWORKS - 2));
        items.push(networks(first));
        if !rest.is_empty() {
            items.push(
                SubMenu { label: "More networks".into(), submenu: vec![networks(rest)], ..Default::default() }.into(),
            );
        }
    }
    if !q.vpns.is_empty() {
        items.push(MenuItem::Separator);
        for v in &q.vpns {
            items.push(check(&v.name, v.on, true, Event::Toggle(v.id.clone())));
        }
    }
    items.push(MenuItem::Separator);
    items.push(check("Airplane mode", q.airplane, true, Event::SetAirplane(!q.airplane)));
    items.push(MenuItem::Separator);
    items.push(item("Open Lituus", Event::Open));
    items.push(item("Settings", Event::Settings));
    items.push(item("Quit", Event::Quit));
    items
}

/// Networks as radio items, the connected one selected.
fn networks(list: &[crate::quick::QuickNetwork]) -> MenuItem<Tray> {
    let ids: Vec<String> = list.iter().map(|n| n.id.clone()).collect();
    RadioGroup {
        selected: list.iter().position(|n| n.active).unwrap_or(usize::MAX),
        select: Box::new(move |t: &mut Tray, i| {
            if let Some(id) = ids.get(i) {
                (t.sink)(Event::Connect(id.clone()));
            }
        }),
        options: list
            .iter()
            .map(|n| RadioItem {
                label: format!("{}  {}", n.name, "▂▄▆█".chars().take(n.bars as usize).collect::<String>()),
                ..Default::default()
            })
            .collect(),
    }
    .into()
}

enum Update {
    Quick(Quick),
    Accent(Rgb),
}

/// The tray's handle: [`Handle::show`] and [`Handle::paint`] update it, and dropping it removes
/// the icon.
pub struct Handle {
    updates: std::sync::mpsc::Sender<Update>,
}

impl Handle {
    pub fn show(&self, quick: Quick) {
        let _ = self.updates.send(Update::Quick(quick));
    }

    /// The theme's accent changed: the icon follows it.
    pub fn paint(&self, accent: Rgb) {
        let _ = self.updates.send(Update::Accent(accent));
    }
}

/// Starts the tray on its own thread. `None` when no tray host (StatusNotifierWatcher) runs:
/// then there's nothing to close the window to.
pub fn spawn(quick: Quick, accent: Option<Rgb>, sink: impl Fn(Event) + Send + Sync + 'static) -> Option<Handle> {
    let (started, ready) = std::sync::mpsc::channel();
    let (updates, received) = std::sync::mpsc::channel::<Update>();
    std::thread::spawn(move || {
        let tray = Tray { quick, sink: Arc::new(sink), accent, pixmap: pixmap(accent) };
        // Registered by its unique bus name rather than org.kde.StatusNotifierItem-<pid>-<n>:
        // a Flatpak sandbox doesn't let it own that name, and hosts take either.
        let handle = match tray.disable_dbus_name(true).spawn() {
            Ok(handle) => handle,
            Err(error) => {
                eprintln!("lituus: no tray icon: {error}");
                let _ = started.send(false);
                return;
            }
        };
        let _ = started.send(true);
        while let Ok(first) = received.recv() {
            // Only the latest of each matters.
            let (mut quick, mut accent) = (None, None);
            for update in std::iter::once(first).chain(received.try_iter()) {
                match update {
                    Update::Quick(q) => quick = Some(q),
                    Update::Accent(a) => accent = Some(a),
                }
            }
            let updated = handle.update(|t| {
                if let Some(q) = quick {
                    t.quick = q;
                }
                if let Some(a) = accent.filter(|a| t.accent != Some(*a)) {
                    t.accent = Some(a);
                    t.pixmap = pixmap(Some(a));
                }
            });
            if updated.is_none() {
                return;
            }
        }
        // The handle was dropped: the tray was turned off.
        handle.shutdown().wait();
    });
    ready.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or(false).then_some(Handle { updates })
}

const WATCHER: &str = "org.kde.StatusNotifierWatcher";

/// Calls `appeared` whenever a tray host may have come: a StatusNotifierWatcher took its name
/// (a bar started after Lituus, as at login, or restarted), or a host registered with it. ksni
/// gives up at the start when there's none, so then the tray is started again.
pub fn watch_for_hosts(appeared: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a tokio runtime");
        runtime.block_on(async move {
            if let Ok(conn) = zbus::Connection::session().await {
                let _ = hosts(&conn, appeared).await;
            }
        });
    });
}

async fn hosts(conn: &zbus::Connection, appeared: impl Fn()) -> zbus::Result<()> {
    use futures_util::StreamExt;
    use zbus::message::Type;
    let owners = zbus::MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, WATCHER)?
        .build();
    let hosts = zbus::MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(WATCHER)?
        .member("StatusNotifierHostRegistered")?
        .build();
    let owners = zbus::MessageStream::for_match_rule(owners, conn, Some(16)).await?;
    let hosts = zbus::MessageStream::for_match_rule(hosts, conn, Some(16)).await?;
    // One that came while this was being set up.
    if zbus::fdo::DBusProxy::new(conn).await?.name_has_owner(WATCHER.try_into()?).await? {
        appeared();
    }
    let mut both = futures_util::stream::select(owners, hosts);
    while let Some(Ok(message)) = both.next().await {
        let gone = message.header().member().is_some_and(|m| m == "NameOwnerChanged")
            && message.body().deserialize::<(String, String, String)>().is_ok_and(|(_, _, new)| new.is_empty());
        if !gone {
            appeared();
        }
    }
    Ok(())
}

/// The colour `tray-logo.svg` is drawn in, which [`pixmap`] paints over.
const TRAY_COLOUR: &str = "#5cc8b0";

/// The tray icon at the sizes bars ask for: the badge (generated by docs/assets/logo.py), in the
/// theme's accent, or as drawn before there's a theme.
fn pixmap(accent: Option<Rgb>) -> Vec<ksni::Icon> {
    const SVG: &str = include_str!("tray-logo.svg");
    let svg = match accent {
        Some(Rgb(r, g, b)) => SVG.replace(TRAY_COLOUR, &format!("#{r:02x}{g:02x}{b:02x}")),
        None => SVG.to_owned(),
    };
    let Ok(tree) = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()) else { return Vec::new() };
    [22u32, 32, 48]
        .into_iter()
        .filter_map(|size| {
            let mut canvas = resvg::tiny_skia::Pixmap::new(size, size)?;
            let scale = size as f32 / 128.0;
            resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut canvas.as_mut());
            // tiny-skia is premultiplied RGBA; SNI wants ARGB32 in network byte order.
            let data = canvas
                .pixels()
                .iter()
                .flat_map(|p| {
                    let c = p.demultiply();
                    [c.alpha(), c.red(), c.green(), c.blue()]
                })
                .collect();
            Some(ksni::Icon { width: size as i32, height: size as i32, data })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::tests::home;

    fn labels(items: &[MenuItem<Tray>]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                MenuItem::Standard(s) => s.label.clone(),
                MenuItem::Checkmark(c) => format!("[{}] {}", if c.checked { "x" } else { " " }, c.label),
                MenuItem::RadioGroup(g) => g
                    .options
                    .iter()
                    .enumerate()
                    .map(|(n, o)| format!("({}) {}", if n == g.selected { "*" } else { " " }, o.label))
                    .collect::<Vec<_>>()
                    .join(" | "),
                MenuItem::SubMenu(s) => format!("{} >", s.label),
                MenuItem::Separator => "--".into(),
            })
            .collect()
    }

    #[test]
    fn menu_follows_the_mockup() {
        let q = crate::quick::build(Some(&home()), false, &[]);
        assert_eq!(
            labels(&menu(&q)),
            [
                "Wi-Fi: Lumen Home",
                "[x] Wi-Fi",
                "--",
                "(*) Lumen Home  ▂▄▆█ | ( ) Aster Café  ▂▄▆ | ( ) Bibliothek-Free  ▂▄",
                "--",
                "[ ] Airplane mode",
                "--",
                "Open Lituus",
                "Settings",
                "Quit",
            ]
        );
    }

    #[test]
    fn the_tooltip_says_what_is_on() {
        let mut q = crate::quick::build(Some(&home()), false, &[]);
        assert_eq!(tool_tip(&q), ("Wi-Fi: Lumen Home".to_owned(), String::new()));
        q.wired = true;
        q.airplane = true;
        q.vpns.push(crate::quick::QuickVpn {
            id: "conn:1".into(),
            name: "Work".into(),
            meta: String::new(),
            on: true,
            connected: true,
            last_used: 0,
        });
        assert_eq!(tool_tip(&q).1, "Wired: connected\nVPN: Work\nAirplane mode");
    }

    /// A bar that starts after Lituus, as at login: its watcher is noticed, so the tray icon can
    /// be shown then, not never (03-2).
    #[test]
    fn a_tray_host_that_comes_later_is_noticed() {
        use std::io::BufRead;
        if std::env::var("LITUUS_DBUSMOCK").as_deref() != Ok("1") {
            eprintln!("skipped: set LITUUS_DBUSMOCK=1 (scripts/test.sh does) to run on a private bus");
            return;
        }
        let mut daemon = std::process::Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("dbus-daemon runs");
        let mut address = String::new();
        std::io::BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let seen = runtime.block_on(async {
            let connect = || zbus::connection::Builder::address(address.trim()).unwrap().build();
            let lituus = connect().await.unwrap();
            let watch = tokio::spawn(async move { hosts(&lituus, move || tx.send(()).unwrap()).await });
            let bar = connect().await.unwrap();
            bar.request_name(WATCHER).await.unwrap();
            let seen = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while rx.try_recv().is_err() {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await;
            watch.abort();
            seen
        });
        let _ = daemon.kill();
        let _ = daemon.wait();
        assert!(seen.is_ok(), "the bar's watcher went unnoticed");
    }

    #[test]
    fn the_badge_renders_as_argb_in_the_accent_with_the_spiral_cut_out() {
        assert_eq!(include_str!("tray-logo.svg").matches(TRAY_COLOUR).count(), 1, "one colour to paint over");
        let argb = |icons: &[ksni::Icon], x: usize, y: usize| {
            let i = &icons[2];
            assert_eq!((i.width, i.data.len()), (48, 48 * 48 * 4));
            let at = (y * 48 + x) * 4;
            i.data[at..at + 4].to_vec()
        };
        let drawn = pixmap(None);
        assert_eq!(drawn.iter().map(|i| i.width).collect::<Vec<_>>(), [22, 32, 48]);
        // Above the spiral, in the middle: opaque, as A, R, G, B.
        assert_eq!(argb(&drawn, 24, 6), [255, 0x5c, 0xc8, 0xb0]);
        let painted = pixmap(Some(Rgb(0x12, 0x34, 0x56)));
        assert_eq!(argb(&painted, 24, 6), [255, 0x12, 0x34, 0x56]);
        // On the spiral's first arc: cut out, so the bar shows through.
        assert_eq!(argb(&painted, 13, 20)[0], 0);
    }
}
