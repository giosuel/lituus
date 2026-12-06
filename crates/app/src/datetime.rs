//! The Date & language page (D-58, S-183 and S-184): the time zone and the time, set from the
//! internet (systemd-timesyncd) or by hand, through systemd-timedated; the language and the
//! formats, for the whole system, through systemd-localed (/etc/locale.conf). Every change asks
//! for the password through polkit, so without a polkit agent running the page says which to
//! install first (S-184). It's read on a thread when the page opens, and again when timedated or
//! localed says something changed. The time comes from the zone in-process (jiff, with the
//! system's tzdata), at each minute.

use std::collections::HashMap;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{Timestamp, Zoned, civil};
use slint::{ComponentHandle, SharedString};
use zbus::message::Type as MessageType;
use zbus::{Connection, MatchRule, MessageStream};

use crate::{DateView, HeroInfo, MainWindow, ZoneRow, model, update};

const TIMEDATE: &str = "org.freedesktop.timedate1";
const TIMEDATE_PATH: &str = "/org/freedesktop/timedate1";
const LOCALE: &str = "org.freedesktop.locale1";
const LOCALE_PATH: &str = "/org/freedesktop/locale1";

/// The formats: the categories apart from the language's messages (and its sorting).
const FORMATS: [&str; 5] = ["LC_TIME", "LC_NUMERIC", "LC_MONETARY", "LC_MEASUREMENT", "LC_PAPER"];

/// What timedated says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clock {
    pub zone: String,
    /// Set from the internet (timesyncd), whether that's possible, and whether it's in step.
    pub ntp: bool,
    pub can_ntp: bool,
    pub synced: bool,
}

/// Now, in the zone and the formats.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    /// "14:32", "Wednesday, 25 November 2026", "25.11.2026"; the zone's "CET" and its offset in
    /// seconds (3600); and the fields' "2026-11-25" and "14:32".
    pub time: String,
    pub long_date: String,
    pub short_date: String,
    pub abbrev: String,
    pub offset: i32,
    pub iso_date: String,
    pub iso_time: String,
}

/// The formats shown: a date, a time, a number and an amount of money.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preview {
    pub date: String,
    pub time: String,
    pub number: String,
    pub money: String,
}

/// Everything read for the page, on a thread.
#[derive(Clone, Debug, Default)]
pub struct Read {
    pub clock: Option<Clock>,
    pub locale: Vec<String>,
    pub locales: Vec<String>,
    pub languages: HashMap<String, String>,
    pub countries: HashMap<String, String>,
    pub zones: Vec<(String, String)>,
    /// The formats' LC_TIME (`locale -k`): the names of days and months, the date's and time's
    /// formats. Read with the page; the clock formats with them at each minute.
    pub time_keys: HashMap<String, String>,
    pub now: Now,
    pub next_change: Option<String>,
    pub preview: Preview,
    pub agent: bool,
}

#[derive(Default)]
pub struct State {
    /// Read once at least; `read.clock` is None when timedated doesn't answer.
    pub loaded: bool,
    pub read: Read,
    pub working: bool,
    pub error: Option<String>,
    /// The time-zone picker is open, and its search.
    pub picking: bool,
    pub search: String,
    /// Counts the entries refused: the fields show the values in use again.
    pub refused: i32,
    /// The page was opened: read it again.
    pub reread: bool,
}

// ---- reading -------------------------------------------------------------------------------------

/// Reads the page on a thread; the window follows.
pub fn spawn(weak: slint::Weak<MainWindow>) {
    std::thread::spawn(move || {
        let read = read_all();
        let w = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| {
            update(&w, |app| {
                let state = &mut app.date;
                state.read = read;
                state.loaded = true;
            })
        });
    });
}

/// Follows timedated and localed for as long as Lituus runs, on one connection: when either says
/// a property changed (the zone, set from the internet, the language or the formats, also changed
/// outside Lituus), the page is read again. Nothing is asked of them otherwise: both are started
/// on demand and exit when idle (R10-4, R3-3).
pub fn spawn_watch(weak: slint::Weak<MainWindow>) {
    std::thread::spawn(move || {
        block_on(async {
            let conn = Connection::system().await.ok()?;
            let changes = |name: &'static str, path: &'static str| -> zbus::Result<MatchRule<'static>> {
                Ok(MatchRule::builder()
                    .msg_type(MessageType::Signal)
                    .sender(name)?
                    .path(path)?
                    .interface("org.freedesktop.DBus.Properties")?
                    .member("PropertiesChanged")?
                    .build())
            };
            let timedate = MessageStream::for_match_rule(changes(TIMEDATE, TIMEDATE_PATH).ok()?, &conn, Some(16));
            let locale = MessageStream::for_match_rule(changes(LOCALE, LOCALE_PATH).ok()?, &conn, Some(16));
            let mut changed = futures_util::stream::select(timedate.await.ok()?, locale.await.ok()?);
            while changed.next().await.is_some() {
                let w = weak.clone();
                if weak.upgrade_in_event_loop(move |_| update(&w, |app| app.date.reread = true)).is_err() {
                    break;
                }
            }
            Some(())
        });
    });
}

/// The clock at each minute: the time, the date and the next change, from the zone in-process.
/// The window draws it when it shows. While the page says "not synced yet", it reads timedated
/// again too (timedated doesn't say when that changes).
pub fn start_clock(weak: slint::Weak<MainWindow>) {
    slint::Timer::single_shot(until_next_minute(SystemTime::now()), move || {
        let Some(window) = weak.upgrade() else { return };
        let shown = window.window().is_visible();
        crate::APP.with(|app| {
            let mut app = app.borrow_mut();
            tick(&mut app.date);
            let open = app.ui.page == crate::view::Page::DateLanguage;
            if shown && open && app.date.read.clock.as_ref().is_some_and(|c| c.ntp && !c.synced) {
                app.date.reread = true;
            }
        });
        if shown {
            crate::render(&window);
        }
        start_clock(weak);
    });
}

/// How long until the next minute begins (and a little, so it has).
fn until_next_minute(now: SystemTime) -> Duration {
    let into = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() % 60_000) as u64;
    Duration::from_millis(60_000 - into + 20)
}

/// The page's clock and its preview, now.
fn tick(state: &mut State) {
    if !state.loaded {
        return;
    }
    let zone = state.read.clock.as_ref().map(|c| c.zone.clone()).unwrap_or_default();
    let at = Timestamp::now().to_zoned(time_zone(&zone));
    let now = now_at(&at, &state.read.time_keys);
    state.read.preview.date = preview_date(&now);
    state.read.preview.time = now.time.clone();
    state.read.next_change = next_change(&zone, at.timestamp());
    state.read.now = now;
}

fn block_on<T>(future: impl std::future::Future<Output = Option<T>>) -> Option<T> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?.block_on(future)
}

/// Everything the page shows.
fn read_all() -> Read {
    let (clock, locale) = block_on(async {
        let conn = Connection::system().await.ok()?;
        Some((timedated(&conn).await, localed(&conn).await.unwrap_or_default()))
    })
    .unwrap_or_default();
    let zone = clock.as_ref().map(|c| c.zone.clone()).unwrap_or_default();
    let formats = current(&locale, "LC_TIME");
    let iso = |name: &str| std::fs::read_to_string(format!("/usr/share/iso-codes/json/{name}")).unwrap_or_default();
    let time_keys = locale_keys(&formats, "LC_TIME");
    let at = Timestamp::now().to_zoned(time_zone(&zone));
    let now = now_at(&at, &time_keys);
    Read {
        preview: preview(&now, &formats),
        next_change: next_change(&zone, at.timestamp()),
        now,
        time_keys,
        locales: installed_locales(),
        languages: iso_names(&iso("iso_639-3.json"), "639-3"),
        countries: iso_names(&iso("iso_3166-1.json"), "3166-1"),
        zones: zones(&zone, at.timestamp()),
        agent: crate::polkit::agent_running(),
        clock,
        locale,
    }
}

async fn get_all(conn: &Connection, dest: &str, path: &str) -> Option<HashMap<String, zbus::zvariant::OwnedValue>> {
    let reply =
        conn.call_method(Some(dest), path, Some("org.freedesktop.DBus.Properties"), "GetAll", &(dest,)).await.ok()?;
    reply.body().deserialize().ok()
}

/// timedated's zone and how the time is set; None when it doesn't answer.
async fn timedated(conn: &Connection) -> Option<Clock> {
    let props = get_all(conn, TIMEDATE, TIMEDATE_PATH).await?;
    let flag = |k: &str| props.get(k).and_then(|v| bool::try_from(v.clone()).ok()).unwrap_or(false);
    Some(Clock {
        zone: props.get("Timezone").and_then(|v| String::try_from(v.clone()).ok()).unwrap_or_default(),
        ntp: flag("NTP"),
        can_ntp: flag("CanNTP"),
        synced: flag("NTPSynchronized"),
    })
}

/// localed's settings: "LANG=en_GB.UTF-8", "LC_TIME=de_CH.UTF-8"…
async fn localed(conn: &Connection) -> Option<Vec<String>> {
    let props = get_all(conn, LOCALE, LOCALE_PATH).await?;
    props.get("Locale").and_then(|v| Vec::<String>::try_from(v.clone()).ok())
}

/// The locales generated on this system, as localed takes them ("en_GB.UTF-8").
fn installed_locales() -> Vec<String> {
    let out = Command::new("localectl").arg("list-locales").output().ok();
    let mut list: Vec<String> = out
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if list.is_empty()
        && let Ok(o) = Command::new("locale").arg("-a").output()
    {
        list = String::from_utf8_lossy(&o.stdout).lines().filter_map(canonical).collect();
    }
    list.sort();
    list.dedup();
    list
}

/// `locale -a`'s "en_GB.utf8" as localed's "en_GB.UTF-8"; none for C and POSIX's other names.
fn canonical(name: &str) -> Option<String> {
    let name = name.trim();
    let (base, codeset) = name.split_once('.').unwrap_or((name, ""));
    if base.is_empty() || base == "POSIX" || (base == "C" && codeset.is_empty()) {
        return None;
    }
    Some(match codeset.to_ascii_lowercase().replace('-', "").as_str() {
        "utf8" => format!("{base}.UTF-8"),
        "" => base.to_owned(),
        _ => name.to_owned(),
    })
}

/// The names in an iso-codes file: alpha-2 and alpha-3 codes to names (the common name first).
fn iso_names(json: &str, key: &str) -> HashMap<String, String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else { return HashMap::new() };
    let mut names = HashMap::new();
    for item in value.get(key).and_then(|v| v.as_array()).into_iter().flatten() {
        let name = item.get("common_name").or_else(|| item.get("name")).and_then(|v| v.as_str()).unwrap_or_default();
        for code in ["alpha_2", "alpha_3"] {
            if let Some(c) = item.get(code).and_then(|v| v.as_str()) {
                names.entry(c.to_owned()).or_insert_with(|| name.to_owned());
            }
        }
    }
    names
}

/// tzdata's tables of zones and their places. zone.tab first: it has every country's zones
/// (Europe/Oslo, Europe/Amsterdam…). zone1970.tab leaves out the hundred or so that have kept
/// another zone's clock since 1970, so the picker didn't offer them and Night light found no place
/// for them (R7-2); it's read after zone.tab, for a zone only it has.
const ZONE_TABS: [&str; 2] = ["/usr/share/zoneinfo/zone.tab", "/usr/share/zoneinfo/zone1970.tab"];

/// The texts of `ZONE_TABS` that are there.
pub(crate) fn zone_tabs() -> Vec<String> {
    ZONE_TABS.iter().filter_map(|p| std::fs::read_to_string(p).ok()).collect()
}

/// The zones in these tables, each once, in their order: (name, place as ISO 6709, "+5955+01045").
pub(crate) fn zone_rows(tabs: &[String]) -> Vec<(String, String)> {
    let mut seen = std::collections::HashSet::new();
    tabs.iter()
        .flat_map(|tab| tab.lines())
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut cols = l.split('\t');
            let (place, name) = (cols.nth(1)?, cols.next()?);
            Some((name.to_owned(), place.to_owned()))
        })
        .filter(|(name, _)| seen.insert(name.clone()))
        .collect()
}

/// The picker's zones: tzdata's (`zone_rows`), sorted, then UTC. The zone in use is always among
/// them, also when it's in neither table (a link name such as Asia/Calcutta), so it has its ticked
/// row (R10-2).
fn zone_names(tabs: &[String], current: &str) -> Vec<String> {
    let mut names: Vec<String> = zone_rows(tabs).into_iter().map(|(name, _)| name).collect();
    if !current.is_empty() && current != "UTC" && !names.iter().any(|n| n == current) {
        names.push(current.to_owned());
    }
    names.sort();
    names.push("UTC".into());
    names
}

/// The picker's zones (`zone_names`), each with its offset at `now` ("UTC+1"), from tzdata in
/// process (it was a `date` each: 300 to 400 processes per read, R10-4).
fn zones(current: &str, now: Timestamp) -> Vec<(String, String)> {
    zone_names(&zone_tabs(), current)
        .into_iter()
        .map(|name| {
            let offset = TimeZone::get(&name).map(|tz| utc(tz.to_offset(now).seconds())).unwrap_or_default();
            (name, offset)
        })
        .collect()
}

/// A zone by its name: the system's for none (timedated didn't answer), UTC for one tzdata doesn't
/// have (as `date` took it).
fn time_zone(zone: &str) -> TimeZone {
    if zone.is_empty() { TimeZone::system() } else { TimeZone::get(zone).unwrap_or(TimeZone::UTC) }
}

/// An offset in seconds as "UTC+1", "UTC+5:30", "UTC-3", or "UTC" for none.
fn utc(seconds: i32) -> String {
    let sign = if seconds < 0 { '-' } else { '+' };
    let minutes = seconds.unsigned_abs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => "UTC".into(),
        (h, 0) => format!("UTC{sign}{h}"),
        (h, m) => format!("UTC{sign}{h}:{m:02}"),
    }
}

/// Now at `at`, in the formats (their LC_TIME `keys`; none: the C locale's).
fn now_at(at: &Zoned, keys: &HashMap<String, String>) -> Now {
    let key = |k: &str| keys.get(k).filter(|f| !f.is_empty());
    let t_fmt = key("t_fmt").map(|f| without_seconds(f)).unwrap_or_else(|| "%H:%M".into());
    let d_fmt = key("d_fmt").cloned().unwrap_or_else(|| "%m/%d/%y".into());
    let f = |format: &str| strftime(format, keys, at);
    Now {
        time: f(&t_fmt),
        long_date: f("%A, %-d %B %Y"),
        short_date: f(&d_fmt),
        abbrev: f("%Z"),
        offset: at.offset().seconds(),
        iso_date: f("%Y-%m-%d"),
        iso_time: f("%H:%M"),
    }
}

/// `at` in a strftime format, with the names of days and months and AM/PM in the formats' language
/// (`keys`: "day", "abday", "mon", "abmon", "am_pm"); glibc's E and O modifiers are left out.
fn strftime(format: &str, keys: &HashMap<String, String>, at: &Zoned) -> String {
    let names = |key: &str, i: usize| -> Option<String> {
        let name = keys.get(key)?.split(';').nth(i)?;
        (!name.is_empty()).then(|| name.replace('%', "%%"))
    };
    let weekday = at.weekday().to_sunday_zero_offset() as usize;
    let month = at.month() as usize - 1;
    let pm = usize::from(at.hour() >= 12);
    let mut out = String::with_capacity(format.len());
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        // The flags and width ("%-d", "%02d"), then the conversion.
        let mut spec = String::from('%');
        while let Some(&f) = chars.peek().filter(|f| "-_0^#".contains(**f) || f.is_ascii_digit()) {
            spec.push(f);
            chars.next();
        }
        if chars.peek().is_some_and(|m| *m == 'E' || *m == 'O') {
            chars.next();
        }
        let Some(conversion) = chars.next() else { break };
        let name = match conversion {
            'A' => names("day", weekday),
            'a' => names("abday", weekday),
            'B' => names("mon", month),
            'b' | 'h' => names("abmon", month),
            'p' => names("am_pm", pm),
            'P' => names("am_pm", pm).map(|n| n.to_lowercase()),
            _ => None,
        };
        match name {
            Some(name) => out.push_str(&name),
            None => {
                out.push_str(&spec);
                out.push(conversion);
            }
        }
    }
    jiff::fmt::strtime::format(&out, at).unwrap_or_else(|_| at.strftime("%Y-%m-%d %H:%M").to_string())
}

/// A time format without its seconds: "%H:%M:%S" → "%H:%M", "%I:%M:%S %p" → "%I:%M %p", "%T" →
/// "%H:%M".
fn without_seconds(format: &str) -> String {
    format.replace("%T", "%H:%M").replace("%r", "%I:%M %p").replace(":%S", "").replace(".%S", "")
}

/// `locale -k <category>` in a locale: its keys and values, quotes taken off.
fn locale_keys(locale: &str, category: &str) -> HashMap<String, String> {
    if locale.is_empty() {
        return HashMap::new();
    }
    Command::new("locale")
        .args(["-k", category])
        .env("LC_ALL", locale)
        .output()
        .map(|o| parse_keys(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

fn parse_keys(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().trim_matches('"').to_owned()))
        .collect()
}

/// The preview in the formats: today's date with its day and the time (in the zone), 1234.56 and
/// 12.50 of money.
fn preview(now: &Now, formats: &str) -> Preview {
    Preview {
        date: preview_date(now),
        time: now.time.clone(),
        number: number(&locale_keys(formats, "LC_NUMERIC"), 1234, 56),
        money: money(&locale_keys(formats, "LC_MONETARY"), 12, 50),
    }
}

/// "Wednesday, 25.11.2026".
fn preview_date(now: &Now) -> String {
    format!("{}, {}", now.long_date.split(',').next().unwrap_or_default(), now.short_date)
}

/// A number as the formats write it: "1,234.56", "1’234.56", "1 234,56". (coreutils' printf
/// leaves out the grouping for decimals.)
fn number(keys: &HashMap<String, String>, units: u64, cents: u32) -> String {
    let point = keys.get("decimal_point").filter(|p| !p.is_empty()).map(String::as_str).unwrap_or(".");
    let sep = keys.get("thousands_sep").map(String::as_str).unwrap_or_default();
    // "3", or "3;2" (India): the first group, then the others' size.
    let sizes: Vec<usize> = keys
        .get("grouping")
        .map(|g| g.split(';').filter_map(|n| n.trim().parse().ok()).filter(|n| *n > 0).collect())
        .unwrap_or_default();
    let digits = units.to_string();
    let mut groups: Vec<&str> = Vec::new();
    let mut end = digits.len();
    let mut i = 0;
    while !sep.is_empty() && !sizes.is_empty() && end > 0 {
        let size = sizes[i.min(sizes.len() - 1)];
        let start = end.saturating_sub(size);
        groups.push(&digits[start..end]);
        end = start;
        i += 1;
    }
    let whole = if groups.is_empty() {
        digits.clone()
    } else {
        groups.reverse();
        groups.join(sep)
    };
    format!("{whole}{point}{cents:02}")
}

/// An amount as the formats write money: "CHF 12.50", "12,50 €", "£12.50".
fn money(keys: &HashMap<String, String>, units: u32, cents: u32) -> String {
    let symbol = keys.get("currency_symbol").map(String::as_str).unwrap_or_default();
    let point = keys.get("mon_decimal_point").filter(|p| !p.is_empty()).map(String::as_str).unwrap_or(".");
    let amount = format!("{units}{point}{cents:02}");
    if symbol.is_empty() {
        return amount;
    }
    let before = keys.get("p_cs_precedes").is_none_or(|v| v == "1");
    let space = if keys.get("p_sep_by_space").is_some_and(|v| v == "1") { " " } else { "" };
    if before { format!("{symbol}{space}{amount}") } else { format!("{amount}{space}{symbol}") }
}

/// The next time the clocks change after `now`: "clocks go forward on 29 March".
fn next_change(zone: &str, now: Timestamp) -> Option<String> {
    if zone.is_empty() {
        return None;
    }
    let (forward, day, month) = change_after(&time_zone(zone), now)?;
    Some(format!("clocks go {} on {day} {month}", if forward { "forward" } else { "back" }))
}

/// The first change of the clocks after `now`, within two years: whether they go forward, and the
/// local day and month it happens ("29", "March"). From the offset, not from whether it's summer
/// time: tzdata gives Ireland's winter the DST flag (negative DST), and Morocco's Ramadan (R7-4).
/// A change of only the abbreviation isn't one.
fn change_after(tz: &TimeZone, now: Timestamp) -> Option<(bool, i8, &'static str)> {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let until = now.checked_add(jiff::SignedDuration::from_hours(2 * 366 * 24)).ok()?;
    let mut before = tz.to_offset(now);
    for change in tz.following(now) {
        if change.timestamp() > until {
            break;
        }
        if change.offset() != before {
            let local = change.timestamp().to_zoned(tz.clone());
            return Some((change.offset() > before, local.day(), MONTHS[local.month() as usize - 1]));
        }
        before = change.offset();
    }
    None
}

// ---- locales -------------------------------------------------------------------------------------

/// A category's locale in localed's settings: the category's own, else LANG's.
fn current(locale: &[String], key: &str) -> String {
    let get =
        |k: &str| locale.iter().find_map(|l| l.strip_prefix(k).and_then(|v| v.strip_prefix('='))).map(str::to_owned);
    get(key).or_else(|| get("LANG")).unwrap_or_default()
}

/// localed's settings with the language or the formats changed. The formats are left out when
/// they're the language's own; other categories (LC_MESSAGES…) stay.
fn with(locale: &[String], language: Option<&str>, formats: Option<&str>) -> Vec<String> {
    let lang = language.map(str::to_owned).unwrap_or_else(|| current(locale, "LANG"));
    let formats = formats.map(str::to_owned).unwrap_or_else(|| current(locale, "LC_TIME"));
    let mut out = vec![format!("LANG={lang}")];
    out.extend(
        locale
            .iter()
            .filter(|l| !l.starts_with("LANG=") && !FORMATS.iter().any(|f| l.starts_with(&format!("{f}="))))
            .cloned(),
    );
    if formats != lang && !formats.is_empty() {
        out.extend(FORMATS.iter().map(|f| format!("{f}={formats}")));
    }
    out
}

/// "en_GB.UTF-8" → ("en", "GB").
fn split(locale: &str) -> (&str, &str) {
    let base = locale.split(['.', '@']).next().unwrap_or(locale);
    base.split_once('_').unwrap_or((base, ""))
}

/// "English (United Kingdom)" for a language.
fn language_name(locale: &str, read: &Read) -> String {
    let (lang, country) = split(locale);
    match (read.languages.get(lang), read.countries.get(country)) {
        (Some(l), Some(c)) => format!("{l} ({c})"),
        (Some(l), None) => l.clone(),
        _ => locale.to_owned(),
    }
}

/// "Switzerland (German)" for formats.
fn formats_name(locale: &str, read: &Read) -> String {
    let (lang, country) = split(locale);
    match (read.countries.get(country), read.languages.get(lang)) {
        (Some(c), Some(l)) => format!("{c} ({l})"),
        (None, Some(l)) => l.clone(),
        _ => locale.to_owned(),
    }
}

// ---- changing ------------------------------------------------------------------------------------

/// Why a call failed, in words.
fn problem(e: zbus::Error) -> String {
    crate::polkit::problem(e, "nothing changed")
}

/// A change to timedated or localed, on a thread; then the page is read again, or says why not.
fn change(weak: &slint::Weak<MainWindow>, state: &mut State, call: Call) {
    state.working = true;
    state.error = None;
    let weak = weak.clone();
    std::thread::spawn(move || {
        let done = block_on(async {
            let conn = match Connection::system().await {
                Ok(c) => c,
                Err(e) => return Some(Err(e.to_string())),
            };
            // `true`: polkit may ask for the password (interactive).
            let reply = match &call {
                Call::Zone(z) => {
                    conn.call_method(Some(TIMEDATE), TIMEDATE_PATH, Some(TIMEDATE), "SetTimezone", &(z.as_str(), true))
                        .await
                }
                Call::Ntp(on) => {
                    conn.call_method(Some(TIMEDATE), TIMEDATE_PATH, Some(TIMEDATE), "SetNTP", &(*on, true)).await
                }
                Call::Time(usec) => {
                    conn.call_method(Some(TIMEDATE), TIMEDATE_PATH, Some(TIMEDATE), "SetTime", &(*usec, false, true))
                        .await
                }
                Call::Locale(l) => {
                    conn.call_method(Some(LOCALE), LOCALE_PATH, Some(LOCALE), "SetLocale", &(l, true)).await
                }
            };
            Some(reply.map(|_| ()).map_err(problem))
        })
        .unwrap_or_else(|| Err("Couldn't reach the system bus.".into()));
        let read = read_all();
        let w = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |_| {
            update(&w, |app| {
                let state = &mut app.date;
                state.working = false;
                state.read = read;
                if let Err(e) = done {
                    state.error = Some(e);
                    state.refused += 1;
                }
            })
        });
    });
}

enum Call {
    Zone(String),
    Ntp(bool),
    /// Microseconds since 1970, UTC.
    Time(i64),
    Locale(Vec<String>),
}

/// "2026-11-25" or "25.11.2026" as (year, month, day).
fn parse_date(text: &str) -> Option<(i32, u32, u32)> {
    let t = text.trim();
    let (y, m, d) = if let Some((y, rest)) = t.split_once('-') {
        let (m, d) = rest.split_once('-')?;
        (y, m, d)
    } else {
        let mut p = t.split('.');
        let (d, m, y) = (p.next()?, p.next()?, p.next()?);
        (y, m, d)
    };
    let (y, m, d) = (y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    ((1970..=2100).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d)).then_some((y, m, d))
}

/// "14:32" as (hours, minutes).
fn parse_clock(text: &str) -> Option<(u32, u32)> {
    let (h, m) = text.trim().split_once(':')?;
    let (h, m) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// A local date and time in the zone as microseconds since 1970; none for one that doesn't exist
/// there (31 February, or in the hour the clocks skip).
fn local_usec(tz: &TimeZone, (y, mo, d): (i32, u32, u32), (h, mi, s): (u32, u32, u32)) -> Option<i64> {
    let dt = civil::DateTime::new(
        i16::try_from(y).ok()?,
        i8::try_from(mo).ok()?,
        i8::try_from(d).ok()?,
        i8::try_from(h).ok()?,
        i8::try_from(mi).ok()?,
        i8::try_from(s).ok()?,
        0,
    )
    .ok()?;
    let at = tz.to_ambiguous_timestamp(dt);
    if matches!(at.offset(), AmbiguousOffset::Gap { .. }) {
        return None;
    }
    Some(at.compatible().ok()?.as_microsecond())
}

/// The time of day in the zone right now, seconds and all.
fn clock_now(tz: &TimeZone) -> (u32, u32, u32) {
    let now = Timestamp::now().to_zoned(tz.clone());
    (now.hour() as u32, now.minute() as u32, now.second() as u32)
}

/// What a click or an entry on the page does: (verb, number, text).
pub fn act(weak: &slint::Weak<MainWindow>, state: &mut State, verb: &str, value: i32, text: &str) {
    let zone = state.read.clock.as_ref().map(|c| c.zone.clone()).unwrap_or_default();
    match verb {
        "dismiss" | "copied" => state.error = None,
        "automatic" => {
            let on = !state.read.clock.as_ref().is_some_and(|c| c.ntp);
            change(weak, state, Call::Ntp(on));
        }
        "zone-open" => {
            state.picking = true;
            state.search.clear();
        }
        "zone-search" => state.search = text.to_owned(),
        "zone-close" => state.picking = false,
        "zone" => {
            state.picking = false;
            if text != zone {
                change(weak, state, Call::Zone(text.to_owned()));
            }
        }
        "date" | "time" => {
            let date = if verb == "date" { text } else { &state.read.now.iso_date };
            let time = if verb == "time" {
                parse_clock(text).map(|(h, m)| (h, m, 0))
            } else {
                // A new date keeps the time of day as it is now, seconds and all: the page's clock
                // has no seconds, so it set the clock back by up to a minute (C1-6).
                Some(clock_now(&time_zone(&zone)))
            };
            match (parse_date(date), time) {
                (Some(d), Some(t)) => match local_usec(&time_zone(&zone), d, t) {
                    Some(usec) => change(weak, state, Call::Time(usec)),
                    None => state.error = Some("That date and time don't exist in this time zone.".into()),
                },
                (None, _) => {
                    state.error = Some("Type a date as 2026-11-25.".into());
                    state.refused += 1;
                }
                (_, None) => {
                    state.error = Some("Type a time as 14:32.".into());
                    state.refused += 1;
                }
            }
        }
        "language" | "formats" => {
            let Some(chosen) = state.read.locales.get(value as usize).cloned() else { return };
            let locale = if verb == "language" {
                with(&state.read.locale, Some(&chosen), None)
            } else {
                with(&state.read.locale, None, Some(&chosen))
            };
            if locale != state.read.locale {
                change(weak, state, Call::Locale(locale));
            }
        }
        _ => {}
    }
}

// ---- the page ------------------------------------------------------------------------------------

fn s(text: impl AsRef<str>) -> SharedString {
    SharedString::from(text.as_ref())
}

/// The sidebar's status: the time.
pub fn status(state: &State) -> String {
    state.read.now.time.clone()
}

/// "Set automatically · English (United Kingdom), Swiss formats".
fn sub(state: &State) -> String {
    let read = &state.read;
    let how = match &read.clock {
        Some(c) if c.ntp => "Set automatically",
        Some(_) => "Set by hand",
        None => return String::new(),
    };
    let lang = current(&read.locale, "LANG");
    let formats = current(&read.locale, "LC_TIME");
    if lang.is_empty() {
        return how.to_owned();
    }
    let mut line = format!("{how} · {}", language_name(&lang, read));
    if formats != lang {
        let (_, country) = split(&formats);
        let place = read.countries.get(country).cloned().unwrap_or_else(|| formats.clone());
        line.push_str(&format!(", {place} formats"));
    }
    line
}

pub fn view(state: &State) -> DateView {
    let mut v = DateView { error: s(state.error.clone().unwrap_or_default()), ..DateView::default() };
    let read = &state.read;
    if !state.loaded {
        v.state = s("loading");
        return v;
    }
    let Some(clock) = &read.clock else {
        v.state = s("missing");
        v.hero = HeroInfo {
            icon: s("clock"),
            name: s(&read.now.time),
            meta: s(&read.now.long_date),
            tone: s("muted"),
            detail: s("systemd-timedated isn't running"),
        };
        return v;
    };
    v.state = s("list");
    v.sub = s(sub(state));
    let zone_line = format!("{}, {}", read.now.abbrev, utc(read.now.offset));
    v.hero = HeroInfo {
        icon: s("clock"),
        name: s(&read.now.time),
        meta: s(format!("{} · {}", read.now.long_date, clock.zone)),
        tone: s("accent"),
        detail: s(format!(
            "{zone_line} · {}",
            match (clock.ntp, clock.synced) {
                (true, true) => "synced",
                (true, false) => "not synced yet",
                (false, _) => "set by hand",
            }
        )),
    };
    v.working = state.working;
    v.agent = read.agent;
    v.automatic = clock.ntp;
    v.can_ntp = clock.can_ntp;
    v.zone = s(&clock.zone);
    v.zone_text = s(match &read.next_change {
        Some(next) => format!("{zone_line}; {next}"),
        None => zone_line,
    });
    v.date = s(&read.now.short_date);
    v.time = s(&read.now.time);
    v.date_input = s(&read.now.iso_date);
    v.time_input = s(&read.now.iso_time);
    let lang = current(&read.locale, "LANG");
    let formats = current(&read.locale, "LC_TIME");
    v.languages = model(read.locales.iter().map(|l| s(language_name(l, read))).collect());
    v.formats = model(read.locales.iter().map(|l| s(formats_name(l, read))).collect());
    v.language = read.locales.iter().position(|l| *l == lang).map_or(-1, |i| i as i32);
    v.format = read.locales.iter().position(|l| *l == formats).map_or(-1, |i| i as i32);
    v.preview_date = s(&read.preview.date);
    v.preview_time = s(&read.preview.time);
    v.preview_number = s(&read.preview.number);
    v.preview_money = s(&read.preview.money);
    v.refused = state.refused;
    v.picking = state.picking;
    v.search = s(&state.search);
    let search = state.search.to_lowercase().replace(' ', "_");
    v.zones = model(
        read.zones
            .iter()
            .filter(|(z, o)| {
                search.is_empty() || z.to_lowercase().contains(&search) || o.to_lowercase().contains(&search)
            })
            .map(|(z, o)| ZoneRow { name: s(z), detail: s(o), selected: *z == clock.zone })
            .collect(),
    );
    v
}

pub fn render(window: &MainWindow, state: &State) {
    window.set_date(view(state));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new date keeps the seconds of the time of day (C1-6): they reach the timestamp, and the
    /// time of day is read as it is now. A time the clocks skip doesn't exist.
    #[test]
    fn a_new_date_keeps_the_seconds() {
        let at = |s| local_usec(&TimeZone::UTC, (2026, 11, 25), (14, 32, s)).unwrap();
        assert_eq!(at(55) - at(0), 55_000_000);
        assert_eq!(at(0), 1_795_617_120_000_000);
        let (h, m, s) = clock_now(&TimeZone::UTC);
        assert!(h < 24 && m < 60 && s < 61);
        let zurich = TimeZone::posix(ZURICH).unwrap();
        assert_eq!(local_usec(&zurich, (2026, 3, 29), (2, 30, 0)), None);
        assert_eq!(local_usec(&zurich, (2026, 2, 31), (12, 0, 0)), None);
        assert_eq!(local_usec(&zurich, (2026, 3, 29), (3, 0, 0)), Some(1_774_746_000_000_000));
    }

    #[test]
    fn locale_names_and_settings() {
        assert_eq!(canonical("en_GB.utf8").as_deref(), Some("en_GB.UTF-8"));
        assert_eq!(canonical("C.utf8").as_deref(), Some("C.UTF-8"));
        assert_eq!(canonical("POSIX"), None);
        assert_eq!(canonical("C"), None);
        assert_eq!(split("de_CH.UTF-8"), ("de", "CH"));
        assert_eq!(split("ca_ES@valencia"), ("ca", "ES"));
        let read = Read {
            languages: [("en".into(), "English".into()), ("de".into(), "German".into())].into(),
            countries: [("GB".into(), "United Kingdom".into()), ("CH".into(), "Switzerland".into())].into(),
            ..Read::default()
        };
        assert_eq!(language_name("en_GB.UTF-8", &read), "English (United Kingdom)");
        assert_eq!(formats_name("de_CH.UTF-8", &read), "Switzerland (German)");
        assert_eq!(language_name("C.UTF-8", &read), "C.UTF-8");
        // The formats go with the language until they're another, and other categories stay.
        let locale = vec!["LANG=en_GB.UTF-8".to_owned(), "LC_MESSAGES=en_GB.UTF-8".to_owned()];
        let swiss = with(&locale, None, Some("de_CH.UTF-8"));
        assert_eq!(swiss[0], "LANG=en_GB.UTF-8");
        assert!(swiss.contains(&"LC_MESSAGES=en_GB.UTF-8".to_owned()));
        assert!(
            swiss.contains(&"LC_TIME=de_CH.UTF-8".to_owned()) && swiss.contains(&"LC_MONETARY=de_CH.UTF-8".to_owned())
        );
        assert_eq!(current(&swiss, "LC_TIME"), "de_CH.UTF-8");
        let back = with(&swiss, None, Some("en_GB.UTF-8"));
        assert_eq!(back, locale);
        assert_eq!(with(&swiss, Some("de_CH.UTF-8"), None)[0], "LANG=de_CH.UTF-8");
        let names = iso_names(
            r#"{"3166-1": [{"alpha_2": "GB", "alpha_3": "GBR", "name": "United Kingdom of Great Britain and Northern Ireland", "common_name": "United Kingdom"}]}"#,
            "3166-1",
        );
        assert_eq!(names.get("GB").map(String::as_str), Some("United Kingdom"));
    }

    #[test]
    fn formats_preview_parts() {
        let keys = parse_keys("currency_symbol=\"CHF\"\nmon_decimal_point=\".\"\np_cs_precedes=1\np_sep_by_space=1\n");
        assert_eq!(money(&keys, 12, 50), "CHF 12.50");
        let euro = parse_keys("currency_symbol=\"€\"\nmon_decimal_point=\",\"\np_cs_precedes=0\np_sep_by_space=1\n");
        assert_eq!(money(&euro, 12, 50), "12,50 €");
        let pound = parse_keys("currency_symbol=\"£\"\nmon_decimal_point=\".\"\np_cs_precedes=1\np_sep_by_space=0\n");
        assert_eq!(money(&pound, 12, 50), "£12.50");
        assert_eq!(without_seconds("%H:%M:%S"), "%H:%M");
        assert_eq!(without_seconds("%T"), "%H:%M");
        assert_eq!(without_seconds("%I:%M:%S %p"), "%I:%M %p");
        assert_eq!(without_seconds("%r"), "%I:%M %p");
        let us = parse_keys("decimal_point=\".\"\nthousands_sep=\",\"\ngrouping=3\n");
        assert_eq!(number(&us, 1234, 56), "1,234.56");
        let swiss = parse_keys("decimal_point=\".\"\nthousands_sep=\"’\"\ngrouping=3;3\n");
        assert_eq!(number(&swiss, 1234567, 5), "1’234’567.05");
        let india = parse_keys("decimal_point=\".\"\nthousands_sep=\",\"\ngrouping=3;2\n");
        assert_eq!(number(&india, 1234567, 0), "12,34,567.00");
        assert_eq!(number(&parse_keys(""), 1234, 56), "1234.56");
        assert_eq!(utc(3600), "UTC+1");
        assert_eq!(utc(19_800), "UTC+5:30");
        assert_eq!(utc(-10_800), "UTC-3");
        assert_eq!(utc(-9_000), "UTC-2:30");
        assert_eq!(utc(0), "UTC");
    }

    /// tzdata's rules for Zurich and Dublin, as their files end (POSIX TZ): the tests don't need
    /// the system's tzdata.
    const ZURICH: &str = "CET-1CEST,M3.5.0,M10.5.0/3";
    const DUBLIN: &str = "IST-1GMT0,M10.5.0,M3.5.0/1";

    fn on(date: &str) -> Timestamp {
        format!("{date}T12:00:00Z").parse().unwrap()
    }

    #[test]
    fn the_next_change_of_the_clocks() {
        let zurich = TimeZone::posix(ZURICH).unwrap();
        // 25 November 2025: forward next, on 29 March; 1 May 2026: back, on 25 October.
        assert_eq!(change_after(&zurich, on("2025-11-25")), Some((true, 29, "March")));
        assert_eq!(change_after(&zurich, on("2026-05-01")), Some((false, 25, "October")));
        // UTC, and a zone without changes, have none.
        assert_eq!(change_after(&TimeZone::UTC, on("2025-11-25")), None);
        assert_eq!(change_after(&TimeZone::fixed(jiff::tz::offset(9)), on("2025-11-25")), None);
    }

    /// The picker's offsets come from tzdata in process (R10-4); the zone's own when it has one.
    #[test]
    fn every_zone_has_its_offset() {
        let zones = zones("Europe/Zurich", on("2026-01-15"));
        assert_eq!(zones.last(), Some(&("UTC".to_owned(), "UTC".to_owned())));
        if let Some((_, offset)) = zones.iter().find(|(z, _)| z == "Asia/Kolkata") {
            assert_eq!(offset, "UTC+5:30");
        }
        if let Some((_, offset)) = zones.iter().find(|(z, _)| z == "Europe/Zurich") {
            assert_eq!(offset, "UTC+1");
        }
    }

    /// The clock in the zone and the formats, in process (R10-4): the names of days and months
    /// in the formats' language, their date and time without seconds, the zone's abbreviation.
    #[test]
    fn the_clock_in_the_formats() {
        let zurich = TimeZone::posix(ZURICH).unwrap();
        let at = "2026-03-29T14:05:09Z".parse::<Timestamp>().unwrap().to_zoned(zurich);
        let german = parse_keys(
            "abday=\"So;Mo;Di;Mi;Do;Fr;Sa\"\nday=\"Sonntag;Montag;Dienstag;Mittwoch;Donnerstag;Freitag;Samstag\"\n\
             abmon=\"Jan;Feb;Mär;Apr;Mai;Jun;Jul;Aug;Sep;Okt;Nov;Dez\"\n\
             mon=\"Januar;Februar;März;April;Mai;Juni;Juli;August;September;Oktober;November;Dezember\"\n\
             am_pm=\";\"\nd_fmt=\"%d.%m.%Y\"\nt_fmt=\"%T\"\n",
        );
        let now = now_at(&at, &german);
        assert_eq!(now.time, "16:05");
        assert_eq!(now.long_date, "Sonntag, 29 März 2026");
        assert_eq!(now.short_date, "29.03.2026");
        assert_eq!((now.abbrev.as_str(), now.offset), ("CEST", 7200));
        assert_eq!((now.iso_date.as_str(), now.iso_time.as_str()), ("2026-03-29", "16:05"));
        assert_eq!(preview_date(&now), "Sonntag, 29.03.2026");
        // The US: 12 hours with AM/PM; glibc's O modifier; a name with a % in it stays as it is.
        let us = parse_keys("am_pm=\"AM;PM\"\nd_fmt=\"%m/%d/%Y\"\nt_fmt=\"%r\"\nabmon=\"J%n;F\"\n");
        assert_eq!(now_at(&at, &us).time, "04:05 PM");
        assert_eq!(strftime("%OH:%M %b", &us, &at), "16:05 Mar");
        let january = "2026-01-02T08:00:00Z".parse::<Timestamp>().unwrap().to_zoned(TimeZone::UTC);
        assert_eq!(strftime("%b", &us, &january), "J%n");
        // No formats: the C locale's.
        let c = now_at(&at, &HashMap::new());
        assert_eq!(
            (c.time.as_str(), c.long_date.as_str(), c.short_date.as_str()),
            ("16:05", "Sunday, 29 March 2026", "03/29/26")
        );
    }

    #[test]
    fn the_clock_turns_with_the_minute() {
        let at = |ms: u64| UNIX_EPOCH + Duration::from_millis(ms);
        assert_eq!(until_next_minute(at(1_800_000_000_000)), Duration::from_millis(60_020));
        assert_eq!(until_next_minute(at(1_800_000_059_500)), Duration::from_millis(520));
    }

    /// The picker offers every country's zone once: zone.tab's (Europe/Oslo, Europe/Amsterdam…),
    /// then those only zone1970.tab has (R7-2).
    #[test]
    fn every_countrys_zone_is_offered_once() {
        let tabs = [
            "NO\t+5955+01045\tEurope/Oslo\nDE\t+5230+01322\tEurope/Berlin\tmost of Germany\n".to_owned(),
            "# zone1970.tab\nDE,DK,NO,SE,SJ\t+5230+01322\tEurope/Berlin\nCH,DE,LI\t+4723+00832\tEurope/Zurich\n"
                .to_owned(),
        ];
        let names: Vec<String> = zone_rows(&tabs).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["Europe/Oslo", "Europe/Berlin", "Europe/Zurich"]);
        // Sorted, UTC last; the zone in use is listed also when it's in neither table (R10-2).
        assert_eq!(zone_names(&tabs, "Europe/Oslo"), ["Europe/Berlin", "Europe/Oslo", "Europe/Zurich", "UTC"]);
        assert_eq!(
            zone_names(&tabs, "Asia/Calcutta"),
            ["Asia/Calcutta", "Europe/Berlin", "Europe/Oslo", "Europe/Zurich", "UTC"]
        );
        assert_eq!(zone_names(&tabs, "UTC").len(), 4);
    }

    /// Ireland's summer time is its standard time (IST), and tzdata gives its winter the "DST"
    /// flag (negative DST): read from isdst, the page said "standard time from 29 March". Whether
    /// the clocks go forward or back comes from the offset (R7-4).
    #[test]
    fn irelands_clocks_go_forward_in_march() {
        let dublin = TimeZone::posix(DUBLIN).unwrap();
        assert_eq!(change_after(&dublin, on("2025-11-25")), Some((true, 29, "March")));
        assert_eq!(change_after(&dublin, on("2026-05-01")), Some((false, 25, "October")));
        // And with the system's tzdata, where it has Dublin.
        if let Ok(dublin) = TimeZone::get("Europe/Dublin") {
            assert_eq!(change_after(&dublin, on("2025-11-25")), Some((true, 29, "March")));
        }
    }

    /// A service's answer to a change: the error `name` with its `text`.
    fn refusal(name: &str, text: &str) -> zbus::Error {
        let call = zbus::Message::method_call(TIMEDATE_PATH, "SetTimezone").unwrap().build(&()).unwrap();
        zbus::Error::MethodError(zbus::names::OwnedErrorName::try_from(name).unwrap(), Some(text.to_owned()), call)
    }

    /// What systemd answers when polkit refuses (R10-3): AccessDenied when the password prompt was
    /// closed without the password (shown as "Access denied"), InteractiveAuthorizationRequired
    /// when there was no prompt to ask with (said to be a password not given).
    #[test]
    fn polkit_refusals_say_what_happened() {
        assert_eq!(
            problem(refusal("org.freedesktop.DBus.Error.AccessDenied", "Access denied")),
            "The password wasn't given, so nothing changed."
        );
        let no_prompt = problem(refusal(
            "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired",
            "Interactive authentication required.",
        ));
        assert!(no_prompt.starts_with("No password prompt is running"), "{no_prompt}");
        let other = problem(refusal("org.freedesktop.DBus.Error.InvalidArgs", "Invalid or unknown time zone 'Mars'"));
        assert_eq!(other, "Invalid or unknown time zone 'Mars'");
    }

    #[test]
    fn typed_dates_and_times() {
        assert_eq!(parse_date("2026-11-25"), Some((2026, 11, 25)));
        assert_eq!(parse_date("25.11.2026"), Some((2026, 11, 25)));
        assert_eq!(parse_date("2026-13-01"), None);
        assert_eq!(parse_date("tomorrow"), None);
        assert_eq!(parse_clock("14:32"), Some((14, 32)));
        assert_eq!(parse_clock("24:00"), None);
    }
}
