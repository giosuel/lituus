//! lituus-print against a real cupsd with virtual printers: scripts/cups-test.sh here, CI's cups
//! job there. Skipped unless LITUUS_CUPS_SOCKET names cupsd's socket. LITUUS_CUPS_ADMIN=0 when
//! the user isn't one of CUPS's admins: then changes must be refused.
//!
//! The printers (scripts/cups-test.sh's reset_printers): Virtual (driverless, the system's
//! default), Held (stopped, so jobs wait), PDF (cups-pdf), Spare (to remove), Toner (paused with a
//! reason and refusing jobs), Failing (its job can't be sent, so CUPS stops it).
//!
//! LITUUS_CUPS_EMPTY=1: cupsd has no printers at all (scripts/cups-test.sh's no_printers), and
//! only the tests that say so run.

use std::time::Duration;

use lituus_print::{Admin, Client, Defaults, Driver, Error, JobState, NewPrinter, State, ppd};

fn client() -> Option<Client> {
    let Ok(socket) = std::env::var("LITUUS_CUPS_SOCKET") else {
        eprintln!("LITUUS_CUPS_SOCKET isn't set: skipped");
        return None;
    };
    Some(Client::new(socket, lituus_print::user::name()))
}

/// How these tests change printers, as scripts/cups-test.sh says: through the socket, as CUPS's
/// admins do (the default), or with LITUUS_CUPS_WAY=helper through the real cups-pk-helper on the
/// system bus, as a user who isn't an admin and whom polkit lets. Both ways are held to the same
/// tests against the same cupsd: that is what makes [`Admin`] one interface (tests/mock_bus.rs only
/// says which calls are made, not what cupsd does with them).
async fn way(c: &Client) -> Admin {
    if helper() {
        let bus = zbus::Connection::system().await.expect("a system bus with cups-pk-helper on it");
        Admin::helper(c.clone(), lituus_print::pkhelper::PkHelper::new(bus))
    } else {
        Admin::socket(c.clone())
    }
}

fn helper() -> bool {
    std::env::var("LITUUS_CUPS_WAY").is_ok_and(|v| v == "helper")
}

/// Changes are expected to work: for an admin through the socket, for anyone through the helper.
fn may_change() -> bool {
    admin() || helper()
}

fn admin() -> bool {
    std::env::var("LITUUS_CUPS_ADMIN").map(|v| v != "0").unwrap_or(true)
}

fn empty() -> bool {
    std::env::var("LITUUS_CUPS_EMPTY").is_ok_and(|v| v == "1")
}

#[tokio::test]
async fn no_printers_is_an_empty_list_not_an_error() {
    let Some(c) = client() else { return };
    if !empty() {
        eprintln!("LITUUS_CUPS_EMPTY isn't 1: skipped");
        return;
    }
    // cupsd answers "No destinations added." (not found) here, not an empty list.
    let s = c.snapshot().await.unwrap();
    assert!(s.printers.is_empty(), "{:?}", s.printers);
    assert_eq!((s.default, s.jobs.len()), (None, 0));
    assert!(s.server.starts_with("CUPS "), "{}", s.server);
}

#[tokio::test]
async fn the_printers_their_options_and_the_default_are_read() {
    let Some(c) = client() else { return };
    let snap = c.snapshot().await.unwrap();
    assert!(snap.server.starts_with("CUPS 2"), "{}", snap.server);
    let names: Vec<_> = snap.printers.iter().map(|p| p.name.as_str()).collect();
    for n in ["Virtual", "Held", "PDF"] {
        assert!(names.contains(&n), "{names:?}");
    }
    let virt = snap.printers.iter().find(|p| p.name == "Virtual").unwrap();
    assert_eq!((virt.title(), virt.location.as_str(), &virt.driver), ("Virtual Duplex", "Lab", &Driver::Driverless));
    assert!(virt.networked() && virt.accepting);
    let held = snap.printers.iter().find(|p| p.name == "Held").unwrap();
    assert_eq!(held.state, State::Stopped);
    let pdf = snap.printers.iter().find(|p| p.name == "PDF").unwrap();
    assert_eq!(pdf.driver, Driver::Pdf);
    // The server's default, unless this user has their own in ~/.cups/lpoptions.
    if lituus_print::lpoptions::read_default().is_none() {
        assert_eq!(snap.default.as_deref(), Some("Virtual"));
    }
    assert_eq!(c.server_default().await.unwrap().as_deref(), Some("Virtual"));

    let o = c.options("Virtual").await.unwrap();
    assert!(o.media.supported.iter().any(|m| m.starts_with("iso_a4")), "{:?}", o.media);
    assert!(o.media.supported.contains(&o.media.default), "{:?}", o.media);
    assert!(o.sides.supported.iter().any(|s| s == "two-sided-long-edge"), "{:?}", o.sides);
    assert!(o.quality.supported.iter().any(|q| q == "normal"), "{:?}", o.quality);
    assert!(!o.color.supported.is_empty(), "{:?}", o.color);
}

#[tokio::test]
async fn a_test_page_waits_on_a_stopped_printer_and_can_be_cancelled() {
    let Some(c) = client() else { return };
    let id = c.print_test_page("Held").await.unwrap();
    assert!(id > 0);
    let jobs = c.jobs().await.unwrap();
    let job = jobs.iter().find(|j| j.id == id).unwrap_or_else(|| panic!("{jobs:?}"));
    assert_eq!((job.printer.as_str(), job.name.as_str(), job.mine), ("Held", "Test page", true));
    assert!(matches!(job.state, JobState::Pending | JobState::Held), "{job:?}");
    assert!(job.created > 1_700_000_000, "{job:?}");
    let held = c.printers().await.unwrap().into_iter().find(|p| p.name == "Held").unwrap();
    assert!(held.queued >= 1, "{held:?}");

    // Anyone may cancel their own.
    c.cancel(id).await.unwrap();
    let mut gone = false;
    for _ in 0..20 {
        if !c.jobs().await.unwrap().iter().any(|j| j.id == id) {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(gone);
}

async fn printer(c: &Client, name: &str) -> lituus_print::Printer {
    let all = c.printers().await.unwrap();
    all.iter().find(|p| p.name == name).cloned().unwrap_or_else(|| panic!("no {name} in {all:?}"))
}

/// A printer someone paused with a reason (cupsdisable -r) and set to refuse jobs (cupsreject)
/// says so, and since when; Resume, an admin's, starts it and lets it take jobs again (D-114).
#[tokio::test]
async fn a_paused_printer_says_why_and_resumes() {
    let Some(c) = client() else { return };
    let toner = printer(&c, "Toner").await;
    assert_eq!(toner.state, State::Stopped, "{toner:?}");
    assert!(toner.reasons.iter().any(|r| r == "paused"), "{toner:?}");
    assert_eq!(toner.message, "Swapping the toner");
    assert!(!toner.accepting);
    assert!(toner.state_since > 1_700_000_000, "{toner:?}");
    let got = way(&c).await.resume("Toner").await;
    let after = printer(&c, "Toner").await;
    if may_change() {
        got.unwrap();
        assert!(after.state != State::Stopped && after.accepting, "{after:?}");
    } else {
        assert!(matches!(got, Err(Error::NotAllowed(_))), "{got:?}");
        assert_eq!((after.state, after.accepting), (State::Stopped, false));
    }
}

/// When a job can't be sent and the queue's error policy is stop-printer, CUPS stops the printer
/// with its own message, and the job, kept in the queue, has the same message: how Lituus tells
/// "a job failed" from "someone paused it".
#[tokio::test]
async fn a_job_that_cant_be_sent_stops_the_printer_with_cupss_message() {
    let Some(c) = client() else { return };
    let mut failing = printer(&c, "Failing").await;
    for _ in 0..100 {
        if failing.state == State::Stopped {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        failing = printer(&c, "Failing").await;
    }
    assert_eq!(failing.state, State::Stopped, "{failing:?}");
    assert!(failing.reasons.iter().any(|r| r == "paused"), "{failing:?}");
    assert!(!failing.message.is_empty() && failing.message != "Paused", "{failing:?}");
    let jobs = c.jobs().await.unwrap();
    let job = jobs.iter().find(|j| j.printer == "Failing").unwrap_or_else(|| panic!("{jobs:?}"));
    assert_eq!(job.printer_message, failing.message, "{job:?}");
}

#[tokio::test]
async fn removing_a_printer_needs_an_admin() {
    let Some(c) = client() else { return };
    let got = way(&c).await.remove("Spare").await;
    let still = c.printers().await.unwrap().iter().any(|p| p.name == "Spare");
    if may_change() {
        got.unwrap();
        assert!(!still);
    } else {
        assert!(matches!(got, Err(Error::NotAllowed(_))), "{got:?}");
        assert!(still);
    }
}

#[tokio::test]
async fn cupsd_says_who_may_change_printers() {
    let Some(c) = client() else { return };
    assert_eq!(c.can_admin().await, admin());
    // Without a system bus to find cups-pk-helper on, the socket or nothing.
    let way = Admin::choose(&c, None).await.map(|a| a.access());
    assert_eq!(way, admin().then_some(lituus_print::Access::Admin));
    // With cups-pk-helper on the bus, someone who isn't an admin goes through it.
    if helper() {
        let bus = zbus::Connection::system().await.unwrap();
        let way = Admin::choose(&c, Some(&bus)).await.map(|a| a.access());
        assert_eq!(way, Some(if admin() { lituus_print::Access::Admin } else { lituus_print::Access::PkHelper }));
    }
}

#[tokio::test]
async fn an_unknown_printer_is_an_ipp_error() {
    let Some(c) = client() else { return };
    let got = c.options("Nothing-here").await;
    assert!(matches!(got, Err(Error::Ipp { .. })), "{got:?}");
}

#[tokio::test]
async fn new_defaults_reach_both_ipp_and_the_ppd() {
    let Some(c) = client() else { return };
    let d = Defaults {
        media: Some("iso_a4_210x297mm".into()),
        sides: Some("two-sided-long-edge".into()),
        color: Some("monochrome".into()),
        quality: Some("high".into()),
    };
    let got = way(&c).await.set_options("Virtual", &d).await;
    if !may_change() {
        assert!(matches!(got, Err(Error::NotAllowed(_))), "{got:?}");
        return;
    }
    got.unwrap();
    let o = c.options("Virtual").await.unwrap();
    assert_eq!(
        (o.media.default.as_str(), o.sides.default.as_str(), o.color.default.as_str(), o.quality.default.as_str()),
        ("iso_a4_210x297mm", "two-sided-long-edge", "monochrome", "high")
    );
    let file = c.ppd("Virtual").await.unwrap().expect("a driverless queue has a PPD");
    for (key, want) in [
        ("PageSize", "A4"),
        ("PageRegion", "A4"),
        ("Duplex", "DuplexNoTumble"),
        ("ColorModel", "Gray"),
        ("cupsPrintQuality", "High"),
    ] {
        assert_eq!(ppd::default(&file, key).as_deref(), Some(want), "{key}");
    }
    // Only what's given changes.
    way(&c)
        .await
        .set_options("Virtual", &Defaults { sides: Some("one-sided".into()), ..Defaults::default() })
        .await
        .unwrap();
    let o = c.options("Virtual").await.unwrap();
    assert_eq!(
        (o.media.default.as_str(), o.sides.default.as_str(), o.color.default.as_str(), o.quality.default.as_str()),
        ("iso_a4_210x297mm", "one-sided", "monochrome", "high")
    );
    let file = c.ppd("Virtual").await.unwrap().unwrap();
    assert_eq!(ppd::default(&file, "Duplex").as_deref(), Some("None"));
    assert_eq!(ppd::default(&file, "cupsPrintQuality").as_deref(), Some("High"));
}

/// Vendors' names for the defaults reach the PPD too (old R1-9): OutputMode and ColorModel's
/// DeviceGray (Ghostscript's PPD for a Canon BJC-600), and JCLDuplex (pxlmono's PPD with its Duplex
/// renamed). Before, only the IPP default changed there, and cupsd went on reporting the PPD's
/// two-sided setting after it: the page showed the old value again.
#[tokio::test]
async fn new_defaults_reach_a_vendors_ppd_options() {
    let Some(c) = client() else { return };
    if empty() || !may_change() {
        return;
    }
    let d = Defaults { color: Some("monochrome".into()), quality: Some("draft".into()), ..Defaults::default() };
    way(&c).await.set_options("Canon", &d).await.unwrap();
    let file = c.ppd("Canon").await.unwrap().expect("its PPD");
    assert_eq!(
        (ppd::default(&file, "ColorModel").as_deref(), ppd::default(&file, "OutputMode").as_deref()),
        (Some("DeviceGray"), Some("Draft"))
    );
    for sides in ["two-sided-short-edge", "one-sided", "two-sided-long-edge"] {
        let d = Defaults { sides: Some(sides.into()), ..Defaults::default() };
        way(&c).await.set_options("Vendor", &d).await.unwrap();
        assert_eq!(c.options("Vendor").await.unwrap().sides.default, sides);
    }
    let file = c.ppd("Vendor").await.unwrap().expect("its PPD");
    assert_eq!(ppd::default(&file, "JCLDuplex").as_deref(), Some("DuplexNoTumble"));
}

#[tokio::test]
async fn a_raw_queue_has_no_ppd() {
    let Some(c) = client() else { return };
    assert!(c.ppd("Nothing-here").await.unwrap().is_none());
}

/// A new printer is ready to print: enabled, taking jobs, not shared, permanent (listed), and
/// with the local paper (R1-1, R1-2).
#[tokio::test]
async fn a_driverless_printer_is_added_ready_with_the_local_paper_and_not_shared() {
    let Some(c) = client() else { return };
    let new = NewPrinter {
        name: "Added".into(),
        uri: "ipp://localhost:8631/ipp/print".into(),
        ppd: "everywhere".into(),
        info: "Added printer".into(),
        location: String::new(),
    };
    let got = way(&c).await.add(&new, "iso_a4_210x297mm").await;
    if !may_change() {
        assert!(matches!(got, Err(Error::NotAllowed(_))), "{got:?}");
        return;
    }
    got.unwrap();
    let p = c.printers().await.unwrap().into_iter().find(|p| p.name == "Added").expect("added");
    assert_eq!((p.title(), &p.driver, p.shared), ("Added printer", &Driver::Driverless, false));
    assert_eq!((p.state, p.accepting), (State::Idle, true));
    assert_eq!(c.options("Added").await.unwrap().media.default, "iso_a4_210x297mm");
    // The paper is in the PPD too, where GTK, Qt and LibreOffice read it.
    let file = c.ppd("Added").await.unwrap().expect("a driverless queue has a PPD");
    assert_eq!(ppd::default(&file, "PageSize").as_deref(), Some("A4"));
    // Its name for people can be changed (an address's printer is named after its model).
    way(&c).await.set_info("Added", "Renamed printer").await.unwrap();
    assert_eq!(printer(&c, "Added").await.title(), "Renamed printer");
    way(&c).await.remove("Added").await.unwrap();
    assert!(!c.printers().await.unwrap().iter().any(|p| p.name == "Added"));
}

/// Makes a temporary queue, as cupsd does for a printer a print dialog found: one that isn't
/// listed and goes once it's been idle a while.
async fn temporary_queue(name: &str, uri: &str) {
    use ipp::model::{DelimiterTag, IppVersion, Operation};
    use ipp::prelude::{IppAttribute, IppRequestResponse, IppValue};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let socket = std::env::var("LITUUS_CUPS_SOCKET").unwrap();
    let mut req = IppRequestResponse::new(IppVersion::v2_0(), Operation::CupsCreateLocalPrinter, None).unwrap();
    let attrs = req.attributes_mut();
    let attr = |n: &str, v| IppAttribute::with_name(n, v).unwrap();
    // cupsd wants a printer-uri (its own), and the request from a local socket.
    attrs.add(DelimiterTag::OperationAttributes, attr("printer-uri", IppValue::new_uri("ipp://localhost/").unwrap()));
    attrs.add(
        DelimiterTag::OperationAttributes,
        attr("requesting-user-name", IppValue::new_name_without_language(lituus_print::user::name()).unwrap()),
    );
    attrs
        .add(DelimiterTag::PrinterAttributes, attr("printer-name", IppValue::new_name_without_language(name).unwrap()));
    attrs.add(DelimiterTag::PrinterAttributes, attr("device-uri", IppValue::new_uri(uri).unwrap()));
    let body = req.to_bytes().to_vec();
    let head = format!(
        "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/ipp\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let mut stream = tokio::net::UnixStream::connect(socket).await.unwrap();
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(&body).await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    let at = answer.windows(4).position(|w| w == b"\r\n\r\n").expect("an HTTP answer") + 4;
    let status = u16::from_be_bytes([answer[at + 2], answer[at + 3]]);
    assert!(status < 0x0100, "CUPS-Create-Local-Printer: {status:#06x}");
}

/// A temporary queue under the name a new printer gets is taken over through the socket: made
/// permanent, rather than a "Name_2" beside it that print dialogs show twice until the temporary
/// one goes (R1-8). cups-pk-helper can't clear the flag, so there the name is taken.
#[tokio::test]
async fn an_add_takes_a_temporary_queue_over_through_the_socket() {
    let Some(c) = client() else { return };
    if empty() || !may_change() {
        return;
    }
    // An address no queue has: cupsd otherwise answers with that queue ("already exists").
    let (name, uri) = ("Found_Printer", "ipp://127.0.0.1:8631/ipp/print");
    temporary_queue(name, uri).await;
    assert!(c.snapshot().await.unwrap().temporary.iter().any(|t| t == name));
    let new = NewPrinter {
        name: name.into(),
        uri: uri.into(),
        ppd: "everywhere".into(),
        info: "Found printer".into(),
        location: String::new(),
    };
    let got = way(&c).await.add(&new, "iso_a4_210x297mm").await;
    if helper() {
        assert!(matches!(&got, Err(Error::Exists(n)) if n == name), "{got:?}");
        return;
    }
    got.unwrap();
    let snap = c.snapshot().await.unwrap();
    assert!(!snap.temporary.iter().any(|t| t == name), "{:?}", snap.temporary);
    let p = snap.printers.iter().find(|p| p.name == name).expect("listed: it's permanent now");
    assert_eq!((p.title(), p.device_uri.as_str()), ("Found printer", uri));
    way(&c).await.remove(name).await.unwrap();
}

/// An add under the name of a printer there is already is refused, and leaves that printer as it
/// was, whichever way: it would have changed its address and driver, and the helper's way removed
/// the queue when a later step failed (R4-14). Names don't tell case apart.
#[tokio::test]
async fn an_add_doesnt_take_over_a_printer_there_is() {
    let Some(c) = client() else { return };
    let before = printer(&c, "Virtual").await;
    for name in ["Virtual", "virtual"] {
        let new = NewPrinter {
            name: name.into(),
            uri: "ipp://localhost:9/ipp/print".into(),
            ppd: "everywhere".into(),
            info: "Another printer".into(),
            location: String::new(),
        };
        let got = way(&c).await.add(&new, "iso_a4_210x297mm").await;
        assert!(matches!(&got, Err(Error::Exists(n)) if n == name), "{got:?}");
    }
    let after = printer(&c, "Virtual").await;
    assert_eq!((&after.device_uri, after.title()), (&before.device_uri, before.title()));
}

/// An add that fails leaves nothing behind, whichever way it was made: no queue in the list, and
/// none of cupsd's that the next add of the same name would trip over.
#[tokio::test]
async fn a_printer_that_cant_be_set_up_isnt_left_half_added() {
    let Some(c) = client() else { return };
    if !may_change() {
        return;
    }
    // Nothing listens on port 9, so cupsd can't ask the printer what it is.
    let new = NewPrinter {
        name: "Dead".into(),
        uri: "ipp://localhost:9/ipp/print".into(),
        ppd: "everywhere".into(),
        info: "Dead printer".into(),
        location: String::new(),
    };
    let got = way(&c).await.add(&new, "iso_a4_210x297mm").await;
    let snap = c.snapshot().await.unwrap();
    let left: Vec<_> = snap.printers.iter().filter(|p| p.name == "Dead").collect();
    assert!(got.is_err(), "the add said it worked; left: {left:?}");
    assert!(left.is_empty(), "{got:?} but the queue is there: {left:?}");
    assert!(!snap.temporary.iter().any(|n| n == "Dead"), "{:?}", snap.temporary);
}

/// Another user's job can be cancelled by whoever may change printers.
#[tokio::test]
async fn someone_elses_job_is_cancelled_by_an_admin() {
    let Some(c) = client() else { return };
    let jobs = c.jobs().await.unwrap();
    // scripts/cups-test.sh's reset_printers sends "invoice.txt" to Failing as root.
    let Some(job) = jobs.iter().find(|j| j.printer == "Failing" && !j.mine) else {
        eprintln!("no job of another user's on Failing: skipped ({jobs:?})");
        return;
    };
    let got = way(&c).await.cancel(job.id).await;
    let still = c.jobs().await.unwrap().iter().any(|j| j.id == job.id);
    if may_change() {
        got.unwrap();
        assert!(!still);
    } else {
        assert!(matches!(got, Err(Error::NotAllowed(_))), "{got:?}");
        assert!(still);
    }
}

#[tokio::test]
async fn an_address_that_doesnt_answer_is_told_within_seconds() {
    let started = std::time::Instant::now();
    assert!(!lituus_print::answers("10.255.255.1", 631).await);
    assert!(started.elapsed() < Duration::from_secs(7));
}
