//! What the tray menu and the quick popup show: the Wi-Fi switch, the nearest networks, the VPNs
//! and airplane mode. Their rows use the main window's row IDs, so picking one runs the same
//! action as the list does (a password dialog for a new secured network, and so on).

use lituus_nm::{ActiveState, ConnectionKind, DeviceKind, Snapshot};

use crate::view;

/// How many networks the popup lists; the tray menu puts the rest under "More networks".
pub const NETWORKS: usize = 5;

/// The popup's overview and pages, as `lituus --quick PAGE` names them and its window has them.
pub const PAGES: [&str; 6] = ["overview", "wifi", "vpn", "bluetooth", "sound", "microphone"];

/// `name` as one of `PAGES` (the overview for anything else).
pub fn page(name: &str) -> &'static str {
    PAGES.iter().copied().find(|p| *p == name).unwrap_or("overview")
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Quick {
    /// There's a Wi-Fi card.
    pub wifi_device: bool,
    /// There's a Wi-Fi card, and no hardware switch blocks it.
    pub wifi_available: bool,
    pub wifi_on: bool,
    /// The Wi-Fi line of the tray menu, such as "Wi-Fi: Lumen Home".
    pub status: String,
    pub networks: Vec<QuickNetwork>,
    pub vpns: Vec<QuickVpn>,
    pub airplane: bool,
    /// An Ethernet connection is up: the tray's tooltip says so.
    pub wired: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuickNetwork {
    /// The main window's row ID (`wifi:…`).
    pub id: String,
    pub name: String,
    /// "WPA2 · 2.4 / 5 GHz", "Saved · 5 GHz", "Connected · 5 GHz".
    pub meta: String,
    pub bars: u8,
    pub active: bool,
    pub connecting: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuickVpn {
    /// The main window's row ID (`conn:…`).
    pub id: String,
    pub name: String,
    pub meta: String,
    /// Connected or connecting.
    pub on: bool,
    pub connected: bool,
    /// When it was last connected (seconds since 1970; 0 if never): the overview's VPN tile
    /// switches the one used last.
    pub last_used: u64,
}

/// The popup's and the tray's rows; `airplane` is whether airplane mode is on (see `airplane.rs`),
/// and `signing_in` are the connections (by UUID) whose sign-in window is open.
pub fn build(snap: Option<&Snapshot>, airplane: bool, signing_in: &[String]) -> Quick {
    let Some(snap) = snap else {
        return Quick { status: "NetworkManager isn't running".into(), airplane, ..Quick::default() };
    };
    let device = view::wifi_device(snap);
    let wifi_available = device.is_some() && snap.wireless_hardware_enabled;
    let wifi_on = wifi_available && snap.wireless_enabled;
    let mut networks = Vec::new();
    if let Some(device) = device.filter(|_| wifi_on) {
        let connecting = device.state.is_connecting();
        let found = snap.networks().into_iter().find(|(p, _)| *p == device.path).map(|(_, n)| n).unwrap_or_default();
        for n in found {
            let bands: Vec<&str> = n.bands.iter().map(|b| b.label().trim_end_matches(" GHz")).collect();
            let bands = if bands.is_empty() { String::new() } else { format!(" · {} GHz", bands.join(" / ")) };
            // The connected one says so first, as rows do.
            let what = match () {
                _ if n.active && connecting => "Connecting…",
                _ if n.active => "Connected",
                _ if n.saved.is_some() => "Saved",
                _ => n.security.label(),
            };
            networks.push(QuickNetwork {
                id: view::network_id(&n),
                name: n.name(),
                meta: format!("{what}{bands}"),
                // The access point in use, for the connected one (and the tray's icon).
                bars: lituus_nm::bars(n.current().strength),
                active: n.active,
                connecting: n.active && connecting,
            });
        }
    }
    let active_state = |uuid: &str| snap.active.iter().find(|a| a.uuid == uuid).map(|a| a.state);
    let vpns: Vec<QuickVpn> = snap
        .connections
        .iter()
        .filter(|c| matches!(c.kind, ConnectionKind::WireGuard | ConnectionKind::Vpn { .. }))
        .map(|c| {
            let state = active_state(&c.uuid);
            let signing_in = signing_in.contains(&c.uuid);
            let kind = if c.kind == ConnectionKind::WireGuard { "WireGuard" } else { "VPN" };
            let meta = match state {
                _ if signing_in => format!("Signing in… · {kind}"),
                Some(ActiveState::Activated) => format!("Connected · {kind}"),
                Some(ActiveState::Activating) => format!("Connecting… · {kind}"),
                _ => kind.to_owned(),
            };
            QuickVpn {
                id: format!("conn:{}", c.uuid),
                name: c.id.clone(),
                meta,
                on: signing_in || matches!(state, Some(ActiveState::Activated | ActiveState::Activating)),
                connected: state == Some(ActiveState::Activated),
                last_used: c.timestamp,
            }
        })
        .collect();
    let connected = networks.iter().find(|n| n.active);
    // The card runs the hotspot: it isn't on a network.
    let hotspot = device
        .and_then(|d| snap.active_connection(d.active_connection.as_deref()?))
        .is_some_and(|a| view::is_hotspot(snap, a));
    let status = if device.is_none() {
        "Wi-Fi: no device".to_owned()
    } else if !snap.wireless_hardware_enabled {
        "Wi-Fi: blocked".to_owned()
    } else if !snap.wireless_enabled {
        "Wi-Fi: off".to_owned()
    } else if hotspot {
        "Wi-Fi: hotspot".to_owned()
    } else {
        match connected {
            Some(n) if n.connecting => format!("Wi-Fi: connecting to {}…", n.name),
            Some(n) => format!("Wi-Fi: {}", n.name),
            None => "Wi-Fi: not connected".to_owned(),
        }
    };
    Quick {
        wifi_device: device.is_some(),
        wifi_available,
        wifi_on,
        status,
        networks,
        vpns,
        airplane,
        wired: wired(snap),
    }
}

/// A tile of the popup's overview (D-106): `page` is where its › leads, "" for none.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub id: &'static str,
    pub name: &'static str,
    pub line: String,
    pub icon: &'static str,
    pub on: bool,
    pub page: &'static str,
}

/// The overview's tiles: Wi-Fi with a card, Bluetooth with an adapter, VPN with one set up, Night
/// light with hyprsunset, the microphone with one, and Airplane mode. `bt` and `night` are what
/// `bluetooth::quick` and `night::quick` give; `mic` the microphone's mute, if there is one.
pub fn tiles(
    q: &Quick,
    bt: &(Option<bool>, Vec<crate::bluetooth::QuickDevice>),
    night: &(bool, bool, String),
    mic: Option<bool>,
) -> Vec<Tile> {
    let mut tiles = Vec::new();
    if q.wifi_device {
        let line = q.status.strip_prefix("Wi-Fi: ").unwrap_or(&q.status);
        tiles.push(Tile {
            id: "wifi",
            name: "Wi-Fi",
            line: capitalised(line),
            icon: "wifi",
            on: q.wifi_on,
            page: "wifi",
        });
    }
    if let Some(on) = bt.0 {
        let connected: Vec<&str> = bt.1.iter().filter(|d| d.connected).map(|d| d.name.as_str()).collect();
        let line = match connected.as_slice() {
            _ if !on => "Off".to_owned(),
            [] => "On".to_owned(),
            [one] => (*one).to_owned(),
            all => format!("{} connected", all.len()),
        };
        tiles.push(Tile { id: "bluetooth", name: "Bluetooth", line, icon: "bluetooth", on, page: "bluetooth" });
    }
    if !q.vpns.is_empty() {
        let on: Vec<&QuickVpn> = q.vpns.iter().filter(|v| v.on).collect();
        let line = match on.as_slice() {
            [] => "Not connected".to_owned(),
            [one] if !one.connected => one.meta.split(" · ").next().unwrap_or_default().to_owned(),
            [one] => one.name.clone(),
            all => format!("{} connected", all.len()),
        };
        tiles.push(Tile { id: "vpn", name: "VPN", line, icon: "vpn", on: !on.is_empty(), page: "vpn" });
    }
    let (installed, night_on, night_line) = night;
    if *installed {
        tiles.push(Tile {
            id: "night",
            name: "Night light",
            line: night_line.clone(),
            icon: "moon",
            on: *night_on,
            page: "",
        });
    }
    if let Some(muted) = mic {
        let line = if muted { "Muted" } else { "On" };
        let icon = if muted { "mic-off" } else { "mic" };
        tiles.push(Tile {
            id: "microphone",
            name: "Microphone",
            line: line.into(),
            icon,
            on: !muted,
            page: "microphone",
        });
    }
    let line = if q.airplane { "On" } else { "Off" };
    tiles.push(Tile {
        id: "airplane",
        name: "Airplane mode",
        line: line.into(),
        icon: "plane",
        on: q.airplane,
        page: "",
    });
    tiles
}

/// What the VPN tile switches: the VPNs that are on (to turn them off), or else the one used
/// last (to connect it), by their row IDs.
pub fn vpn_tile(q: &Quick) -> (Vec<String>, Option<String>) {
    let on: Vec<String> = q.vpns.iter().filter(|v| v.on).map(|v| v.id.clone()).collect();
    if !on.is_empty() {
        return (on, None);
    }
    // The first listed when none was ever used: max_by_key keeps the last of equals.
    let last = q.vpns.iter().rev().max_by_key(|v| v.last_used).map(|v| v.id.clone());
    (Vec::new(), last)
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Puts `networks` in the order `before` had them, new ones after. While the popup is open, a
/// scan landing as the pointer goes to a row would otherwise move another network under it,
/// and a click joins that one (an open network at once).
pub fn keep_order(networks: &mut [QuickNetwork], before: &[QuickNetwork]) {
    networks.sort_by_key(|n| before.iter().position(|b| b.id == n.id).unwrap_or(usize::MAX));
}

fn wired(snap: &Snapshot) -> bool {
    snap.devices.iter().any(|d| {
        d.kind == DeviceKind::Ethernet
            && d.active_connection
                .as_deref()
                .and_then(|a| snap.active_connection(a))
                .is_some_and(|a| a.state == ActiveState::Activated)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::tests::home;

    #[test]
    fn home_network_and_its_neighbours() {
        let q = build(Some(&home()), false, &[]);
        assert!(q.wifi_on);
        assert_eq!(q.status, "Wi-Fi: Lumen Home");
        let names: Vec<&str> = q.networks.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["Lumen Home", "Aster Café", "Bibliothek-Free"]);
        assert_eq!(q.networks[0].meta, "Connected · 5 GHz");
        assert_eq!(q.networks[1].meta, "WPA2 · 2.4 GHz");
        assert!(q.networks[0].active && !q.networks[1].active);
        assert_eq!(q.networks[0].bars, 4);
        assert!(!q.wired);
    }

    #[test]
    fn the_open_popup_keeps_its_order() {
        let before = build(Some(&home()), false, &[]).networks;
        let mut snap = home();
        let wifi = snap.devices[0].wifi.as_mut().unwrap();
        // The library comes into reach, a new network appears, and the café fades.
        wifi.access_points[2].strength = 90;
        wifi.access_points[1].strength = 20;
        wifi.access_points.push(crate::view::tests::ap("/ap/7", "Nachbar", 2437, 80, lituus_nm::Security::Wpa2));
        let mut q = build(Some(&snap), false, &[]);
        assert_eq!(names(&q), ["Lumen Home", "Bibliothek-Free", "Nachbar", "Aster Café"]);
        keep_order(&mut q.networks, &before);
        assert_eq!(names(&q), ["Lumen Home", "Aster Café", "Bibliothek-Free", "Nachbar"]);
        // Only the order is kept: the bars are the new ones.
        assert_eq!(q.networks[1].bars, 1);
    }

    fn names(q: &Quick) -> Vec<&str> {
        q.networks.iter().map(|n| n.name.as_str()).collect()
    }

    #[test]
    fn a_vpn_signing_in_is_on() {
        let mut snap = home();
        let kind = ConnectionKind::Vpn {
            service: crate::openconnect::SERVICE.into(),
            gateway: "vpn.uzh.ch".into(),
            protocol: "anyconnect".into(),
        };
        snap.connections.push(crate::view::tests::saved("u-uzh", "UZH VPN", kind, "", None));
        let vpn = |q: &Quick| q.vpns.iter().find(|v| v.id == "conn:u-uzh").cloned().unwrap();
        let off = vpn(&build(Some(&snap), false, &[]));
        assert_eq!((off.meta.as_str(), off.on), ("VPN", false));
        let signing_in = vpn(&build(Some(&snap), false, &["u-uzh".into()]));
        assert_eq!((signing_in.meta.as_str(), signing_in.on, signing_in.connected), ("Signing in… · VPN", true, false));
    }

    #[test]
    fn the_overviews_tiles() {
        let q = build(Some(&home()), false, &[]);
        let bt = (Some(true), Vec::new());
        let night = (true, false, "Off".to_owned());
        let t = tiles(&q, &bt, &night, Some(false));
        let ids: Vec<&str> = t.iter().map(|t| t.id).collect();
        assert_eq!(ids, ["wifi", "bluetooth", "night", "microphone", "airplane"], "no VPN set up: no VPN tile");
        assert_eq!((t[0].line.as_str(), t[0].on, t[0].page), ("Lumen Home", true, "wifi"));
        assert_eq!((t[1].line.as_str(), t[1].page), ("On", "bluetooth"));
        assert_eq!((t[2].page, t[4].page), ("", ""), "Night light and Airplane mode have no page");
        assert_eq!((t[3].line.as_str(), t[3].icon, t[3].on), ("On", "mic", true));
        // No Bluetooth adapter, no microphone, no hyprsunset: those tiles aren't there.
        let t = tiles(&q, &(None, Vec::new()), &(false, false, String::new()), None);
        let ids: Vec<&str> = t.iter().map(|t| t.id).collect();
        assert_eq!(ids, ["wifi", "airplane"]);
        // Wi-Fi off says so.
        let mut off = home();
        off.wireless_enabled = false;
        let t = tiles(&build(Some(&off), false, &[]), &bt, &night, Some(true));
        assert_eq!((t[0].line.as_str(), t[0].on), ("Off", false));
        assert_eq!((t[3].line.as_str(), t[3].icon), ("Muted", "mic-off"));
    }

    #[test]
    fn the_vpn_tile_switches_the_one_used_last() {
        let vpn = |id: &str, on: bool, last_used: u64| QuickVpn {
            id: id.into(),
            name: id.into(),
            meta: "WireGuard".into(),
            on,
            connected: on,
            last_used,
        };
        let mut q = Quick {
            vpns: vec![vpn("conn:a", false, 10), vpn("conn:b", false, 30), vpn("conn:c", false, 20)],
            ..Quick::default()
        };
        assert_eq!(vpn_tile(&q), (Vec::new(), Some("conn:b".to_owned())));
        q.vpns[2].on = true;
        assert_eq!(vpn_tile(&q), (vec!["conn:c".to_owned()], None));
        // Never used: the first.
        let q = Quick { vpns: vec![vpn("conn:a", false, 0), vpn("conn:b", false, 0)], ..Quick::default() };
        assert_eq!(vpn_tile(&q).1.as_deref(), Some("conn:a"));
        let t = tiles(
            &Quick { vpns: vec![vpn("conn:a", true, 0)], ..Quick::default() },
            &(None, Vec::new()),
            &(false, false, String::new()),
            None,
        );
        assert_eq!((t[0].id, t[0].line.as_str(), t[0].on), ("vpn", "conn:a", true));
    }

    #[test]
    fn wifi_off_and_airplane_mode() {
        let mut snap = home();
        snap.wireless_enabled = false;
        snap.active.clear();
        snap.devices[0].active_connection = None;
        snap.wwan_enabled = false;
        let q = build(Some(&snap), false, &[]);
        assert_eq!(q.status, "Wi-Fi: off");
        assert!(q.networks.is_empty());
        // Wi-Fi off isn't airplane mode, even with mobile broadband off too.
        assert!(!q.airplane);
        assert!(build(Some(&snap), true, &[]).airplane);
    }
}
