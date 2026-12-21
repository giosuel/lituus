//! Changes through cups-pk-helper, cupsd's change signals and Avahi's printers against python-dbusmock on
//! a private bus. Needs dbus-daemon and
//! python-dbusmock, so it runs only with LITUUS_DBUSMOCK=1 (scripts/test.sh and CI set it).

use std::process::Stdio;
use std::time::Duration;

use lituus_print::pkhelper::{self, PkHelper};
use lituus_print::{Access, Admin, Client, Defaults, Error, NewPrinter};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use zbus::Connection;
use zbus::zvariant::OwnedValue;

const MOCK: &str = "org.freedesktop.DBus.Mock";

struct Bus {
    address: String,
    _daemon: Child,
    _mock: Option<Child>,
}

async fn bus(with_helper: bool) -> Option<Bus> {
    if std::env::var("LITUUS_DBUSMOCK").as_deref() != Ok("1") {
        eprintln!("skipped: set LITUUS_DBUSMOCK=1 (scripts/test.sh does) to run against a mock cups-pk-helper");
        return None;
    }
    let mut daemon = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("dbus-daemon runs");
    let mut line = String::new();
    BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut line).await.unwrap();
    let address = line.trim().to_owned();
    let mock = if with_helper {
        let python = std::env::var("LITUUS_PYTHON").unwrap_or_else(|_| "python3".into());
        Some(
            Command::new(python)
                .args(["-m", "dbusmock", "--session", pkhelper::NAME, "/", pkhelper::NAME])
                .env("DBUS_SESSION_BUS_ADDRESS", &address)
                .stdout(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .expect("python-dbusmock runs"),
        )
    } else {
        None
    };
    let b = Bus { address, _daemon: daemon, _mock: mock };
    if with_helper {
        let conn = b.connect().await;
        let dbus = zbus::fdo::DBusProxy::new(&conn).await.unwrap();
        for _ in 0..100 {
            if dbus.name_has_owner(pkhelper::NAME.try_into().unwrap()).await.unwrap() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        for (name, sig, answer) in [
            ("PrinterDelete", "s", "''"),
            ("PrinterAddOptionDefault", "ssas", "''"),
            ("PrinterAddOption", "ssas", "''"),
            ("PrinterAdd", "sssss", "''"),
            ("PrinterSetEnabled", "sb", "''"),
            ("PrinterSetAcceptJobs", "sbs", "''"),
            ("PrinterSetShared", "sb", "''"),
            ("PrinterSetInfo", "ss", "''"),
            ("JobCancelPurge", "ib", "'Not authorized'"),
        ] {
            let _: () = b.call(MOCK, "AddMethod", &(pkhelper::NAME, name, sig, "s", format!("ret = {answer}"))).await;
        }
    }
    Some(b)
}

impl Bus {
    async fn connect(&self) -> Connection {
        zbus::connection::Builder::address(self.address.as_str()).unwrap().build().await.unwrap()
    }

    async fn call<B, R>(&self, iface: &str, method: &str, body: &B) -> R
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
        R: for<'d> serde::Deserialize<'d> + zbus::zvariant::Type,
    {
        let conn = self.connect().await;
        let reply = conn.call_method(Some(pkhelper::NAME), "/", Some(iface), method, body).await.unwrap();
        reply.body().deserialize().unwrap()
    }

    /// cups-pk-helper's `method` answers `answer` from now on.
    async fn answer(&self, method: &str, signature: &str, answer: &str) {
        let _: () =
            self.call(MOCK, "AddMethod", &(pkhelper::NAME, method, signature, "s", format!("ret = {answer}"))).await;
    }

    async fn calls(&self, method: &str) -> Vec<Vec<OwnedValue>> {
        let calls: Vec<(u64, Vec<OwnedValue>)> = self.call(MOCK, "GetMethodCalls", &(method,)).await;
        calls.into_iter().map(|(_, args)| args).collect()
    }
}

fn text(v: &OwnedValue) -> String {
    v.try_clone().ok().and_then(|v| String::try_from(v).ok()).unwrap_or_default()
}

fn texts(v: &OwnedValue) -> Vec<String> {
    v.try_clone().ok().and_then(|v| Vec::<String>::try_from(v).ok()).unwrap_or_default()
}

#[tokio::test]
async fn changes_go_through_cups_pk_helper() {
    let Some(b) = bus(true).await else { return };
    let conn = b.connect().await;
    assert!(pkhelper::available(&conn).await);
    let pk = PkHelper::new(conn);

    pk.remove("Office").await.unwrap();
    assert_eq!(b.calls("PrinterDelete").await.iter().map(|a| text(&a[0])).collect::<Vec<_>>(), ["Office"]);

    let d = Defaults { media: Some("iso_a4_210x297mm".into()), quality: Some("high".into()), ..Defaults::default() };
    pk.set_options("Office", &d, &[("PageSize".into(), "A4".into())]).await.unwrap();
    // The PPD's default goes through PrinterAddOption, which writes it into the PPD; the IPP
    // options' through PrinterAddOptionDefault (what cupsd does with each: tests/cups.rs with
    // LITUUS_CUPS_WAY=helper, against the real cups-pk-helper).
    let options = |calls: Vec<Vec<OwnedValue>>| -> Vec<(String, String, Vec<String>)> {
        calls.iter().map(|a| (text(&a[0]), text(&a[1]), texts(&a[2]))).collect()
    };
    let in_ppd = options(b.calls("PrinterAddOption").await);
    assert_eq!(in_ppd, [("Office".to_string(), "PageSize".to_string(), vec!["A4".to_string()])]);
    let set = options(b.calls("PrinterAddOptionDefault").await);
    let want = [("media", "iso_a4_210x297mm"), ("print-quality", "5")];
    assert_eq!(set.len(), want.len(), "{set:?}");
    for ((printer, option, values), (o, v)) in set.iter().zip(want) {
        assert_eq!((printer.as_str(), option.as_str(), values.as_slice()), ("Office", o, &[v.to_string()][..]));
    }

    pk.add(&new()).await.unwrap();
    let added = &b.calls("PrinterAdd").await[0];
    assert_eq!((text(&added[0]), text(&added[2])), ("New".to_string(), "everywhere".to_string()));

    // cups-pk-helper answers with the error's text.
    let got = pk.cancel(7).await;
    assert!(matches!(got, Err(Error::NotAllowed(_))), "{got:?}");
}

fn new() -> NewPrinter {
    NewPrinter {
        name: "New".into(),
        uri: "ipp://printer.local/ipp/print".into(),
        ppd: "everywhere".into(),
        info: "New printer".into(),
        location: String::new(),
    }
}

fn flag(v: &OwnedValue) -> Option<bool> {
    v.try_clone().ok().and_then(|v| bool::try_from(v).ok())
}

/// The way changes are made, through cups-pk-helper: with no cupsd to read from (the new
/// queue's paper is skipped).
/// The helper behind [`Admin`], as the app has it. (Adds go to [`PkHelper`] itself here:
/// [`Admin::add`] asks cupsd for the names first, and there's no cupsd; tests/cups.rs adds
/// through both against a real one.)
async fn helper(b: &Bus) -> Admin {
    let admin = Admin::helper(Client::new("/nonexistent/cups.sock", "anna"), PkHelper::new(b.connect().await));
    assert_eq!(admin.access(), Access::PkHelper);
    admin
}

/// cupsd makes a new queue stopped, refusing jobs and shared, and cups-pk-helper's PrinterAdd
/// leaves it so (checked on CUPS 2.4.20: `lp` answers "not accepting jobs"). A printer added
/// through the helper must be as ready as one added through the socket: enabled, taking jobs
/// and not shared (R1-1).
#[tokio::test]
async fn a_printer_added_through_cups_pk_helper_is_ready_to_print() {
    let Some(b) = bus(true).await else { return };
    PkHelper::new(b.connect().await).add(&new()).await.unwrap();
    for (method, want) in [("PrinterSetEnabled", true), ("PrinterSetAcceptJobs", true), ("PrinterSetShared", false)] {
        let calls = b.calls(method).await;
        let got: Vec<(String, Option<bool>)> = calls.iter().map(|a| (text(&a[0]), flag(&a[1]))).collect();
        assert_eq!(got, [("New".to_string(), Some(want))], "{method}");
    }
    assert!(b.calls("PrinterDelete").await.is_empty());
}

/// A step after PrinterAdd refused (the password prompt cancelled, say): the queue goes again
/// rather than stay paused, refusing jobs and shared, and the refusal is the answer.
#[tokio::test]
async fn a_refused_step_takes_the_half_added_printer_away() {
    let Some(b) = bus(true).await else { return };
    b.answer("PrinterSetAcceptJobs", "sbs", "'Not authorized'").await;
    let got = PkHelper::new(b.connect().await).add(&new()).await;
    assert!(matches!(got, Err(Error::NotAllowed(_))), "{got:?}");
    assert_eq!(b.calls("PrinterSetEnabled").await.len(), 1);
    assert!(b.calls("PrinterSetShared").await.is_empty());
    let removed: Vec<String> = b.calls("PrinterDelete").await.iter().map(|a| text(&a[0])).collect();
    assert_eq!(removed, ["New"]);
}

/// PrinterAdd itself refused: nothing was added, so nothing more is asked.
#[tokio::test]
async fn a_refused_add_asks_nothing_more() {
    let Some(b) = bus(true).await else { return };
    b.answer("PrinterAdd", "sssss", "'Not authorized'").await;
    let got = PkHelper::new(b.connect().await).add(&new()).await;
    assert!(matches!(got, Err(Error::NotAllowed(_))), "{got:?}");
    for method in ["PrinterSetEnabled", "PrinterSetAcceptJobs", "PrinterSetShared", "PrinterDelete"] {
        assert!(b.calls(method).await.is_empty(), "{method}");
    }
}

/// A change refused after its first step went through says so (R1-6): "nothing changed" would
/// be untrue. Refused at the first, nothing did.
#[tokio::test]
async fn a_change_refused_half_way_says_part_was_made() {
    let Some(b) = bus(true).await else { return };
    b.answer("PrinterSetAcceptJobs", "sbs", "'Not authorized'").await;
    let got = helper(&b).await.resume("Office").await;
    assert!(matches!(&got, Err(Error::Partly(e)) if matches!(**e, Error::NotAllowed(_))), "{got:?}");
    b.answer("PrinterSetEnabled", "sb", "'server-error-device-error'").await;
    let got = helper(&b).await.resume("Office").await;
    assert!(matches!(&got, Err(Error::Ipp { status: 0x0504, .. })), "{got:?}");
}

/// Resume, through cups-pk-helper: enabled, then taking jobs (D-114).
#[tokio::test]
async fn resume_through_cups_pk_helper_enables_and_accepts() {
    let Some(b) = bus(true).await else { return };
    helper(&b).await.resume("Brother").await.unwrap();
    for method in ["PrinterSetEnabled", "PrinterSetAcceptJobs"] {
        let calls = b.calls(method).await;
        let got: Vec<(String, Option<bool>)> = calls.iter().map(|a| (text(&a[0]), flag(&a[1]))).collect();
        assert_eq!(got, [("Brother".to_string(), Some(true))], "{method}");
    }
}

/// The other changes go to cups-pk-helper too: a name, another user's job.
#[tokio::test]
async fn the_helpers_way_names_printers_and_cancels_jobs() {
    let Some(b) = bus(true).await else { return };
    let admin = helper(&b).await;
    admin.set_info("New", "Brother HL-L2350DW").await.unwrap();
    let set: Vec<(String, String)> =
        b.calls("PrinterSetInfo").await.iter().map(|a| (text(&a[0]), text(&a[1]))).collect();
    assert_eq!(set, [("New".to_string(), "Brother HL-L2350DW".to_string())]);
    assert!(matches!(admin.cancel(7).await, Err(Error::NotAllowed(_))));
}

#[tokio::test]
async fn without_cups_pk_helper_nothing_is_offered() {
    let Some(b) = bus(false).await else { return };
    assert!(!pkhelper::available(&b.connect().await).await);
}

#[tokio::test]
async fn cupsds_signals_are_changes() {
    use futures_util::StreamExt;
    let Some(b) = bus(true).await else { return };
    let mut changes = lituus_print::changes(&b.connect().await).await.unwrap();
    let _: () = b
        .call(
            MOCK,
            "EmitSignal",
            &(lituus_print::SPOOLER, "QueueChanged", "s", vec![zbus::zvariant::Value::from("Office")]),
        )
        .await;
    let got = tokio::time::timeout(Duration::from_secs(5), changes.next()).await;
    assert!(matches!(got, Ok(Some(()))), "{got:?}");
}

/// Avahi installed but not started, as on Arch (it comes with CUPS; its bus name can be activated,
/// but the unit behind it isn't enabled): the name is activatable, yet nothing answers. That isn't
/// "running", and the Add dialog must say how to start it (R1-3).
#[tokio::test]
async fn avahi_that_cant_be_started_isnt_running() {
    if std::env::var("LITUUS_DBUSMOCK").as_deref() != Ok("1") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("lituus-print-avahi-off-{}", std::process::id()));
    let services = dir.join("services");
    std::fs::create_dir_all(&services).unwrap();
    std::fs::write(
        services.join("org.freedesktop.Avahi.service"),
        "[D-BUS Service]\nName=org.freedesktop.Avahi\nExec=/bin/false\n",
    )
    .unwrap();
    let config = format!(
        "<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><servicedir>{}</servicedir>\
         <policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/>\
         <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
        services.display()
    );
    std::fs::write(dir.join("bus.conf"), config).unwrap();
    let mut daemon = Command::new("dbus-daemon")
        .arg(format!("--config-file={}", dir.join("bus.conf").display()))
        .args(["--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("dbus-daemon runs");
    let mut line = String::new();
    BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut line).await.unwrap();
    let conn = zbus::connection::Builder::address(line.trim()).unwrap().build().await.unwrap();
    // The bus offers to start it, as Arch's does.
    let dbus = zbus::fdo::DBusProxy::new(&conn).await.unwrap();
    let names = dbus.list_activatable_names().await.unwrap();
    assert!(names.iter().any(|n| n.as_str() == "org.freedesktop.Avahi"), "{names:?}");
    assert!(!lituus_print::avahi::running(&conn).await);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A mock Avahi on a bus of its own: ServiceBrowserPrepare gives a browser for each type, whose
/// Start runs `start` (Python, `self` the browser) on the `_ipp._tcp` one; every service resolves
/// to canon.local. The daemon and the mock go with what's returned.
async fn mock_avahi(start: &str) -> Option<(zbus::Connection, tokio::process::Child, tokio::process::Child)> {
    if std::env::var("LITUUS_DBUSMOCK").as_deref() != Ok("1") {
        return None;
    }
    let mut daemon = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("dbus-daemon runs");
    let mut line = String::new();
    BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut line).await.unwrap();
    let address = line.trim().to_owned();
    let python = std::env::var("LITUUS_PYTHON").unwrap_or_else(|_| "python3".into());
    let mock = Command::new(python)
        .args(["-m", "dbusmock", "--session", "org.freedesktop.Avahi", "/", "org.freedesktop.Avahi.Server"])
        .env("DBUS_SESSION_BUS_ADDRESS", &address)
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("python-dbusmock runs");
    let conn = zbus::connection::Builder::address(address.as_str()).unwrap().build().await.unwrap();
    let dbus = zbus::fdo::DBusProxy::new(&conn).await.unwrap();
    for _ in 0..100 {
        if dbus.name_has_owner("org.freedesktop.Avahi".try_into().unwrap()).await.unwrap() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let call = |method: &'static str, body: (String, String, String, String, String)| {
        let conn = conn.clone();
        async move {
            conn.call_method(Some("org.freedesktop.Avahi"), "/", Some(MOCK), method, &body).await.unwrap();
        }
    };
    let start = format!(
        "if self.__dbus_object_path__ == '/b/ipp':\n{}",
        start.lines().map(|l| format!("    {l}\n")).collect::<String>()
    );
    for path in ["/b/ipp", "/b/ipps"] {
        conn.call_method(
            Some("org.freedesktop.Avahi"),
            "/",
            Some(MOCK),
            "AddObject",
            &(
                path,
                "org.freedesktop.Avahi.ServiceBrowser",
                std::collections::HashMap::<String, zbus::zvariant::Value>::new(),
                vec![("Start", "", "", start.as_str())],
            ),
        )
        .await
        .unwrap();
    }
    call(
        "AddMethod",
        (
            "org.freedesktop.Avahi.Server".into(),
            "ServiceBrowserPrepare".into(),
            "iissu".into(),
            "o".into(),
            "ret = dbus.ObjectPath('/b/ipp' if args[2] == '_ipp._tcp' else '/b/ipps')".into(),
        ),
    )
    .await;
    call(
        "AddMethod",
        (
            "org.freedesktop.Avahi.Server".into(),
            "ResolveService".into(),
            "iisssiu".into(),
            "iissssisqaayu".into(),
            "ret = (args[0], args[1], args[2], args[3], args[4], 'canon.local', 0, '192.168.1.50', dbus.UInt16(631), \
             [dbus.ByteArray(b'ty=Canon TS5300 series'), dbus.ByteArray(b'URF=V1.4'), dbus.ByteArray(b'UUID=u1')], dbus.UInt32(0))"
                .into(),
        ),
    )
    .await;
    Some((conn, daemon, mock))
}

/// ServiceBrowserPrepare gives a browser whose Start announces one printer.
#[tokio::test]
async fn avahi_finds_printers_and_resolves_them() {
    use futures_util::StreamExt;
    let Some((conn, _daemon, _mock)) = mock_avahi("self.EmitSignal('org.freedesktop.Avahi.ServiceBrowser', 'ItemNew', 'iisssu', [2, 0, 'Canon TS5300 series', '_ipp._tcp', 'local', dbus.UInt32(0)])\nself.EmitSignal('org.freedesktop.Avahi.ServiceBrowser', 'AllForNow', '', [])").await else { return };
    let mut events = lituus_print::avahi::browse(&conn).await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), events.next()).await.unwrap().unwrap();
    let lituus_print::avahi::Event::Found(s) = first else { panic!("{first:?}") };
    assert_eq!(
        (s.name.as_str(), s.kind.as_str(), s.host.as_str(), s.port),
        ("Canon TS5300 series", "_ipp._tcp", "canon.local", 631)
    );
    let found = lituus_print::avahi::printers(&[s], &[], 1);
    assert!(found[0].driverless && found[0].uri == "ipp://Canon%20TS5300%20series._ipp._tcp.local/", "{found:?}");
    let next = tokio::time::timeout(Duration::from_secs(5), events.next()).await.unwrap();
    assert_eq!(next, Some(lituus_print::avahi::Event::AllForNow));
}

/// A printer announced on two interfaces, one of which takes it back, stays: the announcement
/// that went is the one on its interface (old R1-11). AllForNow comes after what it was for.
#[tokio::test]
async fn avahi_takes_back_one_announcement_of_a_printer() {
    use futures_util::StreamExt;
    let item = |signal: &str, interface: i32| {
        format!(
            "self.EmitSignal('org.freedesktop.Avahi.ServiceBrowser', '{signal}', 'iisssu', [{interface}, 0, 'Canon TS5300 series', '_ipp._tcp', 'local', dbus.UInt32(0)])"
        )
    };
    let start = [
        item("ItemNew", 2),
        item("ItemNew", 3),
        item("ItemRemove", 2),
        "self.EmitSignal('org.freedesktop.Avahi.ServiceBrowser', 'AllForNow', '', [])".into(),
    ]
    .join("\n");
    let Some((conn, _daemon, _mock)) = mock_avahi(&start).await else { return };
    let mut events = lituus_print::avahi::browse(&conn).await.unwrap();
    let mut services = Vec::new();
    loop {
        let e = tokio::time::timeout(Duration::from_secs(5), events.next()).await.unwrap().unwrap();
        if e == lituus_print::avahi::Event::AllForNow {
            break;
        }
        lituus_print::avahi::apply(&mut services, e);
    }
    let interfaces: Vec<i32> = services.iter().map(|s| s.interface).collect();
    assert_eq!(interfaces, [3]);
    assert_eq!(lituus_print::avahi::printers(&services, &[], 1).len(), 1);
}
