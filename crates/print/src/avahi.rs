//! Printers on the network, as Avahi finds them (mDNS/DNS-SD, `_ipp._tcp` and `_ipps._tcp`), over
//! its D-Bus API. CUPS's own device list needs admin rights and waits for its whole timeout, so
//! it's used only for USB. ipp-usb and Printer Applications advertise on the loopback interface:
//! those are USB printers that need no driver.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures_util::future::{self, BoxFuture, FutureExt};
use futures_util::stream::{self, Stream, StreamExt};
use zbus::message::Type as MessageType;
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, MatchRule, MessageStream};

use crate::Error;
use crate::model::Printer;

pub const NAME: &str = "org.freedesktop.Avahi";
const SERVER: &str = "org.freedesktop.Avahi.Server";
const BROWSER: &str = "org.freedesktop.Avahi.ServiceBrowser";
pub const TYPES: [&str; 2] = ["_ipp._tcp", "_ipps._tcp"];

/// A printer service Avahi resolved.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Service {
    /// The service's name ("Canon TS5300 series").
    pub name: String,
    /// `_ipp._tcp` or `_ipps._tcp`.
    pub kind: String,
    pub domain: String,
    pub host: String,
    pub port: u16,
    /// The network interface's index: on the loopback one, it's a USB printer (ipp-usb).
    pub interface: i32,
    /// IPv4 (0) or IPv6 (1): Avahi announces a printer once per interface and protocol.
    pub protocol: i32,
    pub txt: HashMap<String, String>,
}

/// One announcement of a service: Avahi announces a printer once per interface and protocol,
/// and takes each back on its own (its IPv6 record, the Wi-Fi while the cable stays).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    pub interface: i32,
    pub protocol: i32,
    pub name: String,
    pub kind: String,
    pub domain: String,
}

impl Service {
    pub fn key(&self) -> Key {
        Key {
            interface: self.interface,
            protocol: self.protocol,
            name: self.name.clone(),
            kind: self.kind.clone(),
            domain: self.domain.clone(),
        }
    }
}

/// Keeps `services` as Avahi announces them: one per announcement, which [`printers`] makes one
/// row per printer. An announcement taken back removes only itself (the third review's old R1-11:
/// one of a printer's took its row away while another still stood).
pub fn apply(services: &mut Vec<Service>, event: Event) {
    match event {
        Event::Found(s) => {
            let key = s.key();
            services.retain(|o| o.key() != key);
            services.push(s);
        }
        Event::Gone(key) => services.retain(|o| o.key() != key),
        Event::AllForNow => {}
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Found(Service),
    Gone(Key),
    /// Everything there was at the start has been found.
    AllForNow,
}

/// Avahi answers: it runs, or the bus started it for this call. That its name can be activated
/// says nothing: Arch installs Avahi with CUPS and leaves it disabled, where the name is
/// activatable and starting it fails.
pub async fn running(conn: &Connection) -> bool {
    // Ping: every service answers it, the mocks included, and it starts Avahi where the bus can.
    conn.call_method(Some(NAME), "/", Some("org.freedesktop.DBus.Peer"), "Ping", &()).await.is_ok()
}

/// Whether Avahi can look for printers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// It answers ([`running`]).
    Running,
    /// Installed, and not started (as on Arch, where it comes with CUPS): starting it is what's
    /// to do.
    NotRunning,
    /// Not installed: there's nothing to start.
    NotInstalled,
}

/// Whether Avahi runs on `conn` (None: no system bus), or else is installed.
pub async fn presence(conn: Option<&Connection>) -> Presence {
    match conn {
        Some(c) if running(c).await => Presence::Running,
        _ if installed() => Presence::NotRunning,
        _ => Presence::NotInstalled,
    }
}

/// avahi-daemon is installed, by the file on disk as for CUPS ([`crate::installed`]). Not by what
/// the system bus can start: a bus that can't start it (without systemd, or in a sandbox)
/// doesn't mean it isn't there.
pub fn installed() -> bool {
    ["/usr/bin/avahi-daemon", "/usr/sbin/avahi-daemon"].iter().any(|p| std::path::Path::new(p).exists())
}

fn txt(records: Vec<Vec<u8>>) -> HashMap<String, String> {
    records
        .into_iter()
        .map(|r| {
            let r = String::from_utf8_lossy(&r).into_owned();
            let (k, v) = r.split_once('=').unwrap_or((&r, ""));
            (k.to_ascii_lowercase(), v.to_string())
        })
        .collect()
}

type Resolved = (i32, i32, String, String, String, String, i32, String, u16, Vec<Vec<u8>>, u32);

/// The announcement's host, port and TXT record. It stays under the announcement's key, which
/// takes it back.
async fn resolve(conn: &Connection, key: Key) -> Option<Service> {
    let Key { interface, protocol, name, kind, domain } = key;
    let reply = conn
        .call_method(
            Some(NAME),
            "/",
            Some(SERVER),
            "ResolveService",
            &(interface, protocol, &name, &kind, &domain, -1i32, 0u32),
        )
        .await
        .ok()?;
    let (_, _, _, _, _, host, _, _address, port, records, _): Resolved = reply.body().deserialize().ok()?;
    Some(Service { name, kind, domain, host, port, interface, protocol, txt: txt(records) })
}

/// Avahi's printers as they come and go, for as long as the stream is kept.
pub async fn browse(conn: &Connection) -> Result<impl Stream<Item = Event> + Unpin + use<>, Error> {
    // Listen first, so nothing found before the browsers start is missed.
    let rule = MatchRule::builder().msg_type(MessageType::Signal).sender(NAME)?.interface(BROWSER)?.build();
    let signals = MessageStream::for_match_rule(rule, conn, Some(256)).await?;
    let mut browsers = Vec::new();
    for kind in TYPES {
        // ServiceBrowserPrepare (Avahi 0.8) waits for Start, so no item comes before the match
        // rule; ServiceBrowserNew starts at once.
        let prepared = conn
            .call_method(Some(NAME), "/", Some(SERVER), "ServiceBrowserPrepare", &(-1i32, -1i32, kind, "", 0u32))
            .await;
        let path: OwnedObjectPath = match prepared {
            Ok(reply) => {
                let path: OwnedObjectPath = reply.body().deserialize()?;
                conn.call_method(Some(NAME), path.as_str(), Some(BROWSER), "Start", &()).await?;
                path
            }
            Err(_) => conn
                .call_method(Some(NAME), "/", Some(SERVER), "ServiceBrowserNew", &(-1i32, -1i32, kind, "", 0u32))
                .await?
                .body()
                .deserialize()?,
        };
        browsers.push(path);
    }
    // Announcements are resolved side by side (old R1-11: one after another, a printer that
    // didn't resolve held up every one after it). One that was taken back, or announced again,
    // while it resolved is dropped: the newest event of each key counts.
    let conn = conn.clone();
    let newest: Arc<Mutex<HashMap<Key, u64>>> = Arc::default();
    let mut count = 0u64;
    // Resolves under way: AllForNow waits for them, or "none found" shows while they run.
    let (resolving, idle) = tokio::sync::watch::channel(0usize);
    let resolving = Arc::new(resolving);
    let events = signals
        .map(move |m| -> BoxFuture<'static, Option<Event>> {
            let Ok(m) = m else { return future::ready(None).boxed() };
            let member = m.header().member().map(|m| m.to_string()).unwrap_or_default();
            match member.as_str() {
                "ItemNew" | "ItemRemove" => {
                    let Ok((interface, protocol, name, kind, domain, _)) =
                        m.body().deserialize::<(i32, i32, String, String, String, u32)>()
                    else {
                        return future::ready(None).boxed();
                    };
                    let key = Key { interface, protocol, name, kind, domain };
                    count += 1;
                    let this = count;
                    newest.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), this);
                    if member == "ItemRemove" {
                        return future::ready(Some(Event::Gone(key))).boxed();
                    }
                    let (conn, newest, resolving) = (conn.clone(), newest.clone(), resolving.clone());
                    resolving.send_modify(|n| *n += 1);
                    async move {
                        let found = resolve(&conn, key.clone()).await;
                        resolving.send_modify(|n| *n -= 1);
                        let current = newest.lock().unwrap_or_else(|e| e.into_inner()).get(&key) == Some(&this);
                        found.filter(|_| current).map(Event::Found)
                    }
                    .boxed()
                }
                "AllForNow" => {
                    let mut idle = idle.clone();
                    async move {
                        let _ = idle.wait_for(|n| *n == 0).await;
                        Some(Event::AllForNow)
                    }
                    .boxed()
                }
                _ => future::ready(None).boxed(),
            }
        })
        .buffer_unordered(64)
        .filter_map(future::ready);
    // The browsers live as long as the stream: Avahi frees them when the connection closes.
    Ok(stream::unfold((events.boxed(), browsers), |(mut events, b)| async move {
        events.next().await.map(|e| (e, (events, b)))
    })
    .boxed())
}

// ---- one row per printer --------------------------------------------------------------------------

/// How a found printer is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Link {
    #[default]
    Network,
    Usb,
}

/// A printer that can be added.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Found {
    /// Stays the same while it's found: its UUID, or its service name.
    pub id: String,
    pub name: String,
    pub link: Link,
    /// The address CUPS keeps for it: DNS-SD's, which follows the printer when its IP changes;
    /// or a usb:// one.
    pub uri: String,
    /// IPP Everywhere or AirPrint: added with nothing installed.
    pub driverless: bool,
    /// A queue for it exists.
    pub added: bool,
    /// A driver that's installed for it (a PPD's name), for a USB printer.
    pub ppd: Option<String>,
    /// The package with its driver, when none is installed ("splix").
    pub needs: Option<String>,
    pub make_and_model: String,
    /// The host that announced it ("brother.local"), so two printers of one name are told apart
    /// (S1-10); empty for a USB one.
    pub host: String,
}

/// IPP Everywhere (pwg-raster) or AirPrint (URF): nothing to install.
pub fn driverless(txt: &HashMap<String, String>) -> bool {
    let pdl = txt.get("pdl").map(|p| p.to_ascii_lowercase()).unwrap_or_default();
    txt.contains_key("urf") || pdl.contains("image/pwg-raster") || pdl.contains("image/urf")
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// `ipps://Canon%20TS5300%20series._ipps._tcp.local/`: CUPS resolves it each time.
pub fn dnssd_uri(s: &Service) -> String {
    let scheme = if s.kind.starts_with("_ipps") { "ipps" } else { "ipp" };
    let domain = if s.domain.is_empty() { "local" } else { s.domain.as_str() };
    format!("{scheme}://{}.{}.{domain}/", encode(&s.name), s.kind)
}

fn decoded(uri: &str) -> String {
    let b = uri.as_bytes();
    let mut out = Vec::new();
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

/// An address's host (lower case, without a trailing dot), its port if it says one, and its path
/// without the leading slash.
fn host_port_path(uri: &str) -> Option<(String, Option<u16>, &str)> {
    let rest = uri.split_once("://")?.1;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (h, after) = v6.split_once(']')?;
            (h, after.strip_prefix(':'))
        }
        None => match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        },
    };
    let port = match port {
        Some(p) => Some(p.parse().ok()?),
        None => None,
    };
    Some((host.trim_end_matches('.').to_ascii_lowercase(), port, path.split(['?', '#']).next().unwrap_or("")))
}

/// A queue already prints to this service: by the name in a DNS-SD address, or by host and path.
fn has_queue(s: &Service, queues: &[Printer]) -> bool {
    let rp = s.txt.get("rp").map(String::as_str).unwrap_or("ipp/print").trim_start_matches('/');
    let host = s.host.trim_end_matches('.').to_ascii_lowercase();
    queues.iter().any(|q| {
        let uri = decoded(&q.device_uri);
        // The whole name, right after "dnssd://": "Office" isn't "Back Office" (the Fable
        // review's S1-10), and a service without a name matches nothing.
        let by_name = !s.name.is_empty()
            && (uri.contains(&format!("//{}.{}", s.name, s.kind)) || uri.contains(&format!("//{}._ipp", s.name)));
        // The whole host, not a part of it: "a.local" isn't "aa.local" (old R1-11).
        let by_host = !host.is_empty()
            && host_port_path(&uri)
                .is_some_and(|(h, port, path)| h == host && path == rp && port.is_none_or(|p| p == s.port));
        by_name || by_host
    })
}

/// The services as one row per printer (by UUID and host, else by name and host; `_ipps` preferred),
/// without this computer's own shared queues. `loopback` is the loopback interface's index. A
/// service on another host that repeats a printer's UUID gets its own row rather than taking
/// over that printer's (the Fable review's S1-10, S2-7).
pub fn printers(services: &[Service], queues: &[Printer], loopback: i32) -> Vec<Found> {
    let mut by_id: Vec<(String, &Service)> = Vec::new();
    for s in services {
        // CUPS's own shared queues carry "printer-type".
        if s.txt.contains_key("printer-type") {
            continue;
        }
        // Always with the host: by its name alone, a printer without a UUID lost its row to
        // another host's `_ipps` service of the same name.
        let host = s.host.trim_end_matches('.');
        let id = match s.txt.get("uuid").filter(|u| !u.is_empty()) {
            Some(uuid) => format!("{uuid}@{host}"),
            None => format!("{}@{host}", s.name),
        };
        match by_id.iter_mut().find(|(i, _)| *i == id) {
            Some(slot) if s.kind.starts_with("_ipps") => slot.1 = s,
            Some(_) => {}
            None => by_id.push((id, s)),
        }
    }
    let mut out: Vec<Found> = by_id
        .into_iter()
        .map(|(id, s)| Found {
            id,
            name: s.name.clone(),
            link: if s.interface == loopback { Link::Usb } else { Link::Network },
            uri: dnssd_uri(s),
            driverless: driverless(&s.txt),
            added: has_queue(s, queues),
            ppd: None,
            needs: None,
            make_and_model: s.txt.get("ty").cloned().unwrap_or_default(),
            host: if s.interface == loopback { String::new() } else { s.host.trim_end_matches('.').to_owned() },
        })
        .collect();
    out.sort_by_key(|f| (f.added, f.name.to_lowercase(), f.host.clone()));
    out
}

/// The loopback interface's index (usually 1).
pub fn loopback_index() -> i32 {
    std::fs::read_to_string("/sys/class/net/lo/ifindex").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svc(name: &str, kind: &str, txt: &[(&str, &str)], interface: i32) -> Service {
        Service {
            name: name.into(),
            kind: kind.into(),
            domain: "local".into(),
            host: format!("{}.local.", name.split(' ').next().unwrap().to_lowercase()),
            port: 631,
            interface,
            protocol: 0,
            txt: txt.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    /// A printer announced on two interfaces (or over IPv4 and IPv6) is one row, and stays while
    /// one announcement is taken back (old R1-11).
    #[test]
    fn a_printer_stays_while_one_of_its_announcements_goes() {
        let wired = svc("Brother HL", "_ipp._tcp", &[("uuid", "b")], 2);
        let wifi = Service { interface: 3, ..wired.clone() };
        let v6 = Service { protocol: 1, ..wired.clone() };
        let mut services = Vec::new();
        for s in [wired.clone(), wifi.clone(), v6.clone(), wired.clone()] {
            apply(&mut services, Event::Found(s));
        }
        assert_eq!(services.len(), 3);
        assert_eq!(printers(&services, &[], 1).len(), 1);
        apply(&mut services, Event::Gone(wired.key()));
        apply(&mut services, Event::Gone(v6.key()));
        assert_eq!(services, std::slice::from_ref(&wifi));
        assert_eq!(printers(&services, &[], 1)[0].name, "Brother HL");
        apply(&mut services, Event::Gone(wifi.key()));
        assert!(printers(&services, &[], 1).is_empty());
    }

    /// A queue matches a service by the whole host: "a.local" isn't "aa.local"; and by its port
    /// when the address says one (old R1-11).
    #[test]
    fn a_queue_is_matched_by_its_whole_host() {
        let s = Service { host: "a.local.".into(), ..svc("A", "_ipp._tcp", &[], 2) };
        let queue = |uri: &str| Printer { name: "Q".into(), device_uri: uri.into(), ..Printer::default() };
        let added = |uri: &str| printers(std::slice::from_ref(&s), &[queue(uri)], 1)[0].added;
        assert!(!added("ipp://aa.local/ipp/print"));
        assert!(!added("ipp://a.local.example/ipp/print"));
        assert!(added("ipp://a.local/ipp/print"));
        assert!(added("ipps://A.local.:631/ipp/print"));
        assert!(!added("ipp://a.local:8631/ipp/print"));
        assert!(!added("ipp://a.local/ipp/print/other"));
    }

    #[test]
    fn one_row_per_printer_and_its_kind() {
        let services = vec![
            svc(
                "Canon TS5300 series",
                "_ipp._tcp",
                &[("uuid", "u1"), ("pdl", "application/pdf,image/urf"), ("ty", "Canon TS5300")],
                2,
            ),
            svc("Canon TS5300 series", "_ipps._tcp", &[("uuid", "u1"), ("pdl", "application/pdf,image/urf")], 2),
            svc("Old Laser", "_ipp._tcp", &[("pdl", "application/postscript")], 2),
            svc("Office", "_ipp._tcp", &[("printer-type", "0x809006")], 2),
            svc("Epson ET-2850", "_ipp._tcp", &[("urf", "V1.4")], 1),
        ];
        let queue =
            Printer { name: "Old".into(), device_uri: "ipp://old.local:631/ipp/print".into(), ..Printer::default() };
        let found = printers(&services, &[queue], 1);
        let rows: Vec<_> =
            found.iter().map(|f| (f.name.as_str(), f.uri.as_str(), f.driverless, f.added, f.link)).collect();
        assert_eq!(
            rows,
            [
                ("Canon TS5300 series", "ipps://Canon%20TS5300%20series._ipps._tcp.local/", true, false, Link::Network),
                ("Epson ET-2850", "ipp://Epson%20ET-2850._ipp._tcp.local/", true, false, Link::Usb),
                ("Old Laser", "ipp://Old%20Laser._ipp._tcp.local/", false, true, Link::Network),
            ]
        );
    }

    #[test]
    fn a_dnssd_queue_counts_as_added() {
        let s = svc("Brother HL-L2350DW", "_ipp._tcp", &[], 2);
        let q = Printer { device_uri: "ipps://Brother%20HL-L2350DW._ipps._tcp.local/".into(), ..Printer::default() };
        assert!(has_queue(&s, &[q]));
        assert!(!has_queue(&s, &[]));
    }

    /// A queue counts for a service by its whole name, and a service without a name counts for
    /// none; a service on another host repeating a printer's UUID gets its own row (the Fable
    /// review's S1-10, S2-7).
    #[test]
    fn found_printers_are_matched_by_whole_name_and_host() {
        let q = Printer { device_uri: "ipp://Back%20Office._ipp._tcp.local/".into(), ..Printer::default() };
        assert!(!has_queue(&svc("Office", "_ipp._tcp", &[], 2), std::slice::from_ref(&q)));
        assert!(has_queue(&svc("Back Office", "_ipp._tcp", &[], 2), std::slice::from_ref(&q)));
        let mut nameless = svc("x", "_ipp._tcp", &[], 2);
        nameless.name.clear();
        assert!(!has_queue(&nameless, &[q]));
        let real = svc("Canon TS5300", "_ipp._tcp", &[("uuid", "u1")], 2);
        let mut other = svc("Canon TS5300", "_ipps._tcp", &[("uuid", "u1")], 2);
        other.host = "elsewhere.local.".into();
        let found = printers(&[real, other], &[], 1);
        let hosts: Vec<&str> = found.iter().map(|f| f.uri.as_str()).collect();
        assert_eq!(found.len(), 2, "{hosts:?}");
    }

    /// A printer without a UUID (older ones announce none) keeps its row when another host
    /// announces `_ipps` under its name: the rows merged by name alone, `_ipps` won, and the one
    /// row left was the other host's, under the printer's name.
    #[test]
    fn a_service_on_another_host_doesnt_take_over_a_printer_without_a_uuid() {
        let real = svc("Office", "_ipp._tcp", &[("pdl", "image/urf")], 2);
        let mut other = svc("Office", "_ipps._tcp", &[("pdl", "image/urf")], 2);
        other.host = "elsewhere.local.".into();
        let found = printers(&[real.clone(), other], &[], 1);
        let hosts: Vec<&str> = found.iter().map(|f| f.host.as_str()).collect();
        assert_eq!(hosts, ["elsewhere.local", "office.local"], "one row per host");
        // The printer's own two services are still one row, `_ipps` preferred.
        let own = svc("Office", "_ipps._tcp", &[("pdl", "image/urf")], 2);
        let found = printers(&[real, own], &[], 1);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].uri, "ipps://Office._ipps._tcp.local/");
    }

    #[test]
    fn txt_records_are_read() {
        let t = txt(vec![b"rp=ipp/print".to_vec(), b"URF=V1.4,W8".to_vec(), b"Color=T".to_vec(), b"bare".to_vec()]);
        assert_eq!(t.get("rp").map(String::as_str), Some("ipp/print"));
        assert_eq!(t.get("urf").map(String::as_str), Some("V1.4,W8"));
        assert_eq!(t.get("bare").map(String::as_str), Some(""));
        assert!(driverless(&t));
    }
}
