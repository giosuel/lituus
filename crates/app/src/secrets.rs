//! Answering NetworkManager's secret agent requests: from the keyring when the password is
//! there, otherwise by asking the user (through the password dialog on the UI thread).

use std::collections::HashMap;
use std::sync::Arc;

use lituus_keyring::{Entry, Keyring};
use lituus_nm::{AgentConnection, AgentEvent, KeyMgmt, Refusal, SecretRequest};
use tokio::sync::{Mutex, oneshot};

use crate::openconnect::{self, SignIn, SignInError, SignIns};

/// The Wi-Fi password setting, the only one the password dialog asks for.
pub const WIFI_SECURITY: &str = "802-11-wireless-security";

/// The keyring, opened the first time it's needed (and tried again while there's none: gnome-keyring
/// may start after Lituus does).
#[derive(Clone, Default)]
pub struct Keyrings(Arc<Mutex<Option<Arc<Keyring>>>>);

/// How long opening the keyring may take. The bus starts a Secret Service on demand, and one that
/// never comes up would keep every caller waiting for the bus to give up (two minutes).
const OPENING: std::time::Duration = std::time::Duration::from_secs(5);

impl Keyrings {
    pub async fn get(&self) -> Option<Arc<Keyring>> {
        let mut keyring = self.0.lock().await;
        if keyring.is_none() {
            *keyring = tokio::time::timeout(OPENING, Keyring::session()).await.ok().flatten().map(Arc::new);
        }
        keyring.clone()
    }
}

/// A password the UI should ask for.
#[derive(Debug)]
pub struct Prompt {
    /// The connection's settings object, which `CancelGetSecrets` names.
    pub connection_path: String,
    pub title: String,
    pub subtitle: String,
    /// NetworkManager says the last password was wrong.
    pub retry: bool,
    pub key_mgmt: KeyMgmt,
    /// The password, or `None` when the user cancelled.
    pub reply: oneshot::Sender<Option<String>>,
}

/// What the agent needs from the UI thread.
pub trait Ui: Clone + Send + 'static {
    fn ask(&self, prompt: Prompt);
    /// A connection's sign-in window (OpenConnect's) opened or closed.
    fn signing_in(&self, uuid: String, on: bool);
    /// A note above the list.
    fn notice(&self, text: String);
    /// NetworkManager doesn't need the password any more: close its dialog.
    fn cancel(&self, connection_path: String);
    /// Connect again: NetworkManager stopped waiting for a sign-in that then finished, and its
    /// session waits in [`SignIns`].
    fn reconnect(&self, connection_path: String);
}

/// The secret key the dialog fills in for a Wi-Fi connection, by its key management.
fn wifi_secret(connection: &AgentConnection) -> Option<(KeyMgmt, &'static str)> {
    match connection.string(WIFI_SECURITY, "key-mgmt")? {
        "wpa-psk" => Some((KeyMgmt::WpaPsk, "psk")),
        "sae" => Some((KeyMgmt::Sae, "psk")),
        "none" => Some((KeyMgmt::Wep, "wep-key0")),
        _ => None,
    }
}

/// What the password dialog asks for, for a request: the secret's key, how it's checked (any
/// non-empty text, for sign-in passwords), and who it's for ("ab12cd@uzh.ch").
fn prompt_secret(request: &SecretRequest) -> Option<(KeyMgmt, &'static str, String)> {
    let c = &request.connection;
    match request.setting.as_str() {
        WIFI_SECURITY => wifi_secret(c).map(|(k, key)| (k, key, String::new())),
        "802-1x" => {
            let method = c
                .settings
                .get("802-1x")
                .and_then(|x| x.get("eap"))
                .and_then(|v| <Vec<String>>::try_from(v.try_clone().ok()?).ok())
                .and_then(|eap| eap.into_iter().next())
                .unwrap_or_default();
            let key = crate::editor::eap_secret(&method);
            Some((KeyMgmt::Sae, key, c.string("802-1x", "identity").unwrap_or_default().to_owned()))
        }
        // OpenVPN: the password, or the private key's password with certificates only. Other
        // plugins name their secrets their own way: they're left to an agent with the plugin's
        // own dialog (nm-applet, GNOME Shell), which NetworkManager asks next.
        "vpn" if crate::openvpn::is_openvpn(&c.settings) => {
            let data = c
                .settings
                .get("vpn")
                .and_then(|v| v.get("data"))
                .and_then(|d| <HashMap<String, String>>::try_from(d.clone()).ok())?;
            let connection_type = data.get("connection-type").map_or("password", String::as_str);
            let key = crate::openvpn::secret_keys(connection_type).first().copied().unwrap_or("password");
            Some((KeyMgmt::Sae, key, data.get("username").cloned().unwrap_or_default()))
        }
        _ => None,
    }
}

pub async fn handle(event: AgentEvent, keyrings: &Keyrings, sign_ins: &SignIns, ui: &impl Ui) {
    match event {
        AgentEvent::GetSecrets(request) => {
            if request.setting == "vpn" && openconnect::is_openconnect(&request.connection.settings) {
                openconnect_secrets(request, sign_ins, ui, openconnect::auth_dialog(), NM_WAITS).await;
            } else {
                get_secrets(request, keyrings, ui).await;
            }
        }
        AgentEvent::Cancel { connection_path, .. } => {
            sign_ins.cancel(&connection_path);
            ui.cancel(connection_path);
        }
        AgentEvent::Save { connection, secrets } => {
            if let Some(keyring) = keyrings.get().await {
                for (setting, key, value) in secrets {
                    let entry = Entry { uuid: &connection.uuid, setting: &setting, key: &key };
                    if let Err(error) = keyring.store(entry, &connection.id, &value).await {
                        eprintln!("lituus: couldn't save a password for {}: {error}", connection.id);
                    }
                }
            }
        }
        AgentEvent::Delete { connection } => {
            if let Some(keyring) = keyrings.get().await
                && let Err(error) = keyring.delete(&connection.uuid).await
            {
                eprintln!("lituus: couldn't delete the passwords of {}: {error}", connection.id);
            }
        }
    }
}

/// How long NetworkManager waits for an agent's answer (two minutes), less a margin: an answer
/// later than this goes nowhere.
const NM_WAITS: std::time::Duration = std::time::Duration::from_secs(110);

/// An OpenConnect VPN: the session Lituus signed in for before connecting, or (for a connection
/// started elsewhere, or one whose session was refused) the plugin's sign-in window now.
async fn openconnect_secrets(
    request: SecretRequest,
    sign_ins: &SignIns,
    ui: &impl Ui,
    dialog: Option<std::path::PathBuf>,
    nm_waits: std::time::Duration,
) {
    let uuid = request.connection.uuid.clone();
    let ready = sign_ins.take_ready(&uuid);
    if let (Some(session), false) = (ready, request.request_new()) {
        request.reply(Ok(session));
        return;
    }
    if !request.interactive() {
        request.reply(Err(Refusal::NoSecrets));
        return;
    }
    let Some(dialog) = dialog else {
        // In a Flatpak, NetworkManager asks the next agent (GNOME Shell's, nm-applet), which can
        // open the window.
        if !openconnect::in_flatpak() {
            ui.notice(openconnect_missing().into());
        }
        request.reply(Err(Refusal::NoSecrets));
        return;
    };
    // Its window is open already, for Lituus's own sign-in before connecting.
    let Some(started) = sign_ins.start(&uuid, &request.connection.path) else {
        request.reply(Err(Refusal::NoSecrets));
        return;
    };
    let settings = &request.connection.settings;
    let (data, kept) = (openconnect::data(settings), openconnect::secrets(settings));
    let begun = std::time::Instant::now();
    ui.signing_in(uuid.clone(), true);
    let result = openconnect::sign_in(
        &dialog,
        SignIn { uuid: &uuid, name: &request.connection.id, data: &data, secrets: &kept, again: request.request_new() },
        started.cancel,
    )
    .await;
    sign_ins.finish(started.id);
    ui.signing_in(uuid.clone(), false);
    match result {
        // NetworkManager gave up on this request: connect again, so the sign-in (and the MFA
        // approval in it) isn't wasted.
        Ok(session) if begun.elapsed() >= nm_waits => {
            sign_ins.set_ready(&uuid, session);
            ui.reconnect(request.connection.path.clone());
        }
        Ok(session) => request.reply(Ok(session)),
        Err(SignInError::Closed | SignInError::Cancelled) => request.reply(Err(Refusal::UserCanceled)),
        Err(SignInError::Failed(reason)) => {
            ui.notice(reason);
            request.reply(Err(Refusal::NoSecrets));
        }
    }
}

/// Why there's no sign-in window: the OpenConnect plugin (or its window) isn't installed, or
/// Lituus runs in a Flatpak, which can't start it.
pub fn openconnect_missing() -> &'static str {
    if openconnect::in_flatpak() {
        "No sign-in window came up. The Flatpak can't open NetworkManager-openconnect's window itself, so it leaves signing in to GNOME Shell or nm-applet, and neither answered. Start nm-applet, or use one of Lituus's other packages (AUR, .deb, .rpm, Nix)."
    } else {
        "Cisco AnyConnect needs NetworkManager's OpenConnect plugin, with its sign-in window: networkmanager-openconnect on Arch, network-manager-openconnect-gnome on Debian and Ubuntu, NetworkManager-openconnect-gnome on Fedora. Install it, then try again."
    }
}

async fn get_secrets(request: SecretRequest, keyrings: &Keyrings, ui: &impl Ui) {
    let keyring = keyrings.get().await;
    // A rejected password isn't looked up again.
    if !request.request_new()
        && let Some(keyring) = &keyring
    {
        match keyring.find(&request.connection.uuid, &request.setting).await {
            Ok(mut found) => {
                found.retain(|key, _| request.connection.kept_by_agent(&request.setting, key));
                if !found.is_empty() {
                    return request.reply(Ok(found));
                }
            }
            // The dialog asks, as if nothing were saved.
            Err(error) => eprintln!("lituus: couldn't read the password of {}: {error}", request.connection.id),
        }
    }
    let (Some((key_mgmt, key, user)), true) = (prompt_secret(&request), request.interactive()) else {
        request.reply(Err(Refusal::NoSecrets));
        return;
    };
    let name = String::from_utf8_lossy(&request.connection.ssid).into_owned();
    let name = if name.is_empty() { request.connection.id.clone() } else { name };
    let (reply, answer) = oneshot::channel();
    let sign_in = request.setting != WIFI_SECURITY;
    ui.ask(Prompt {
        connection_path: request.connection.path.clone(),
        title: if sign_in { format!("Sign in to {name}") } else { format!("Connect to {name}") },
        subtitle: match (request.request_new(), user.is_empty()) {
            (true, _) => "That password didn't work.".into(),
            (false, false) => format!("The password for {user}."),
            (false, true) => "The network needs its password.".into(),
        },
        retry: request.request_new(),
        key_mgmt,
        reply,
    });
    let Ok(Some(password)) = answer.await else {
        request.reply(Err(Refusal::UserCanceled));
        return;
    };
    // NetworkManager first: a slow keyring mustn't hold up the connection.
    let kept = request.connection.kept_by_agent(&request.setting, key);
    let (connection, setting) = (request.connection.clone(), request.setting.clone());
    request.reply(Ok(HashMap::from([(key.to_owned(), password.clone())])));
    // Passwords an agent keeps are ours to keep; NetworkManager keeps the others itself, and
    // one asked for each time isn't kept anywhere.
    if kept && let Some(keyring) = &keyring {
        let entry = Entry { uuid: &connection.uuid, setting: &setting, key };
        if let Err(error) = keyring.store(entry, &connection.id, &password).await {
            eprintln!("lituus: couldn't save the password for {name}: {error}");
        }
    }
}

/// What saving a connection in the editor changes in the keyring. The editor's save is the one
/// path for this, for every kind of secret: NetworkManager's `SaveSecrets` only says what an
/// agent keeps now, never what it stopped keeping.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyringChanges {
    /// Secrets the saved settings carry for an agent to keep, as (setting, key, value): they go
    /// to the keyring before the save, so NetworkManager finds them when it connects right after.
    pub store: Vec<(String, String, String)>,
    /// Secrets an agent keeps from this save on, and didn't before, as (setting, key).
    pub handed_over: Vec<(String, String)>,
    /// Secrets an agent kept before and doesn't now ("Ask each time", or NetworkManager keeps
    /// them): their keyring items go once the save is done.
    pub stale: Vec<(String, String)>,
    /// Of the stale ones, those NetworkManager keeps from now on and the save doesn't carry (the
    /// storage changed, nothing typed): the keyring's copy goes into the update, or it's lost.
    /// NetworkManager merges only the secrets it holds, and it holds an agent's only in memory,
    /// while it's connected.
    pub carried: Vec<(String, String)>,
}

impl KeyringChanges {
    /// The changes from a saved connection's settings (`None` for a new one) to the ones saved.
    pub fn new(before: Option<&lituus_nm::Settings>, after: &lituus_nm::Settings) -> Self {
        let kept_before = before.map(lituus_nm::agent::kept_keys).unwrap_or_default();
        let kept_after = lituus_nm::agent::kept_keys(after);
        let stale: Vec<(String, String)> = kept_before.iter().filter(|k| !kept_after.contains(k)).cloned().collect();
        let carried = stale
            .iter()
            // Not for a setting the connection no longer has (802.1X switched to a pre-shared key).
            .filter(|(setting, key)| {
                let flags = lituus_nm::agent::secret_flags(after, setting, key);
                after.contains_key(setting)
                    && flags & (lituus_nm::agent::secret::AGENT_OWNED | lituus_nm::agent::secret::NOT_SAVED) == 0
                    && lituus_nm::agent::secret_value(after, setting, key).is_none()
            })
            .cloned()
            .collect();
        Self {
            store: lituus_nm::agent::kept_secrets(after),
            handed_over: kept_after.iter().filter(|k| !kept_before.contains(k)).cloned().collect(),
            stale,
            carried,
        }
    }

    /// No keyring to keep them in: NetworkManager keeps the secrets this save hands to an agent
    /// instead (as joining a network does), and the connection stays the user's. Secrets an agent
    /// kept before and the save doesn't touch stay as they were, for the keyring to come back.
    /// Whether anything moved.
    pub fn without_keyring(&mut self, settings: &mut lituus_nm::Settings) -> bool {
        let mut moved: Vec<(String, String)> = self.store.drain(..).map(|(s, k, _)| (s, k)).collect();
        moved.append(&mut self.handed_over);
        moved.sort();
        moved.dedup();
        for (setting, key) in &moved {
            lituus_nm::agent::set_secret_flags(settings, setting, key, 0);
        }
        !moved.is_empty()
    }
}

/// The secret key a new connection's password goes in.
pub fn join_key(key_mgmt: KeyMgmt) -> &'static str {
    if key_mgmt == KeyMgmt::Wep { "wep-key0" } else { "psk" }
}

/// The user's login name, for a connection only they may use.
pub fn username() -> Option<String> {
    // The UID first, as the system knows it; $USER (anyone can set it, and `su` may keep it) only
    // for a user /etc/passwd doesn't list, from LDAP, say (the Fable review's S1-7).
    let from_uid = || {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let uid = status.lines().find_map(|l| l.strip_prefix("Uid:"))?.split_whitespace().next()?.to_owned();
        let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
        passwd.lines().find_map(|line| {
            let fields: Vec<&str> = line.split(':').collect();
            (fields.get(2) == Some(&uid.as_str())).then(|| fields[0].to_owned())
        })
    };
    from_uid().or_else(|| std::env::var("USER").ok().filter(|u| !u.is_empty()))
}

/// A random (version 4) UUID for a new connection.
pub fn new_uuid() -> String {
    let mut bytes = [0u8; 16];
    if let Ok(mut random) = std::fs::File::open("/dev/urandom") {
        let _ = std::io::Read::read_exact(&mut random, &mut bytes);
    }
    if bytes == [0; 16] {
        // No /dev/urandom: the clock is unique enough for a connection ID.
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        bytes = (nanos ^ (u128::from(std::process::id()) << 64)).to_le_bytes();
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuids_look_like_uuids() {
        let (a, b) = (new_uuid(), new_uuid());
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "4");
        assert!("89ab".contains(&a[19..20]));
    }

    fn request(settings: &[(&str, &str, zbus::zvariant::Value<'static>)], setting: &str) -> SecretRequest {
        let mut s: lituus_nm::Settings = HashMap::new();
        for (group, key, value) in settings {
            s.entry((*group).into())
                .or_default()
                .insert((*key).into(), zbus::zvariant::OwnedValue::try_from(value.clone()).unwrap());
        }
        SecretRequest::for_tests(s, setting)
    }

    #[test]
    fn what_the_dialog_asks_for() {
        let eap = request(
            &[("802-1x", "eap", vec!["peap".to_owned()].into()), ("802-1x", "identity", "ab12cd@uzh.ch".into())],
            "802-1x",
        );
        assert_eq!(prompt_secret(&eap).map(|(_, k, u)| (k, u)), Some(("password", "ab12cd@uzh.ch".to_owned())));
        let tls = request(&[("802-1x", "eap", vec!["tls".to_owned()].into())], "802-1x");
        assert_eq!(prompt_secret(&tls).unwrap().1, "private-key-password");
        let data = HashMap::from([("connection-type", "password"), ("username", "ab12cd")]);
        let vpn = request(
            &[("vpn", "service-type", crate::openvpn::SERVICE.into()), ("vpn", "data", data.clone().into())],
            "vpn",
        );
        assert_eq!(prompt_secret(&vpn).map(|(_, k, u)| (k, u)), Some(("password", "ab12cd".to_owned())));
        // vpnc wants "Xauth password", libreswan "xauthpassword": not Lituus's to ask.
        let vpnc = request(
            &[("vpn", "service-type", "org.freedesktop.NetworkManager.vpnc".into()), ("vpn", "data", data.into())],
            "vpn",
        );
        assert!(prompt_secret(&vpnc).is_none());
        let psk = request(&[(WIFI_SECURITY, "key-mgmt", "wpa-psk".into())], WIFI_SECURITY);
        assert_eq!(prompt_secret(&psk).unwrap().1, "psk");
    }

    /// What the agent told the UI.
    #[derive(Clone, Default)]
    struct Seen(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    impl Seen {
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    impl Ui for Seen {
        fn ask(&self, prompt: Prompt) {
            self.0.lock().unwrap().push(format!("ask {}", prompt.title));
        }
        fn signing_in(&self, uuid: String, on: bool) {
            self.0.lock().unwrap().push(format!("signing in {uuid} {on}"));
        }
        fn notice(&self, text: String) {
            self.0.lock().unwrap().push(format!("notice {text}"));
        }
        fn cancel(&self, connection_path: String) {
            self.0.lock().unwrap().push(format!("cancel {connection_path}"));
        }
        fn reconnect(&self, connection_path: String) {
            self.0.lock().unwrap().push(format!("reconnect {connection_path}"));
        }
    }

    /// NetworkManager's request for an AnyConnect VPN's secrets, with these flags.
    fn anyconnect(flags: u32) -> (SecretRequest, oneshot::Receiver<lituus_nm::agent::Answer>) {
        let mut s: lituus_nm::Settings = HashMap::new();
        let mut put = |group: &str, key: &str, value: zbus::zvariant::Value<'static>| {
            s.entry(group.into()).or_default().insert(key.into(), zbus::zvariant::OwnedValue::try_from(value).unwrap());
        };
        put("connection", "uuid", "u-uzh".into());
        put("connection", "id", "UZH VPN".into());
        put("connection", "type", "vpn".into());
        put("vpn", "service-type", openconnect::SERVICE.into());
        put("vpn", "data", HashMap::from([("gateway", "vpn.uzh.ch")]).into());
        SecretRequest::for_tests_answered(s, "vpn", flags)
    }

    const SESSION: &str = "cookie\\nwebvpn=abc\\ngateway\\nvpn.uzh.ch\\n\\n\\n";

    #[test]
    fn anyconnect_hands_over_the_session_it_signed_in_for() {
        use lituus_nm::agent::request::{ALLOW_INTERACTION, REQUEST_NEW};
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (sign_ins, ui) = (SignIns::default(), Seen::default());
        let dir = openconnect::tests::scratch("agent");
        let ok = openconnect::tests::fake_dialog(&dir, "ok", &openconnect::tests::answers(SESSION));
        let wait = std::time::Duration::from_secs(60);
        let answer = |flags: u32, dialog: Option<&std::path::Path>, wait: std::time::Duration| {
            let (request, answer) = anyconnect(flags);
            runtime.block_on(openconnect_secrets(request, &sign_ins, &ui, dialog.map(ToOwned::to_owned), wait));
            answer.blocking_recv()
        };
        let session = HashMap::from([("cookie".to_owned(), "from before".to_owned())]);

        // The session from signing in before connecting, once, even without interaction.
        sign_ins.set_ready("u-uzh", session.clone());
        assert_eq!(answer(0, None, wait), Ok(Ok(session.clone())));
        assert_eq!(answer(0, None, wait), Ok(Err(Refusal::NoSecrets)), "no window without interaction");
        assert!(ui.take().is_empty());

        // Not when NetworkManager says it didn't work: the window opens again.
        sign_ins.set_ready("u-uzh", session.clone());
        let new = answer(ALLOW_INTERACTION | REQUEST_NEW, Some(&ok), wait).unwrap().unwrap();
        assert_eq!(new["cookie"], "webvpn=abc");
        assert_eq!(ui.take(), ["signing in u-uzh true", "signing in u-uzh false"]);

        // A closed window is the user's cancel; one that fails says why.
        let closed = openconnect::tests::fake_dialog(&dir, "closed", &openconnect::tests::answers("\\n\\n"));
        assert_eq!(answer(ALLOW_INTERACTION, Some(&closed), wait), Ok(Err(Refusal::UserCanceled)));
        ui.take();
        let failed = openconnect::tests::fake_dialog(&dir, "failed", "echo 'No gateway configured' >&2\nexit 1");
        assert_eq!(answer(ALLOW_INTERACTION, Some(&failed), wait), Ok(Err(Refusal::NoSecrets)));
        assert_eq!(ui.take()[2], "notice The sign-in window stopped: No gateway configured.");

        // NetworkManager stopped waiting before the sign-in finished: no answer, but a new attempt
        // that the session waits for.
        let late = answer(ALLOW_INTERACTION, Some(&ok), std::time::Duration::ZERO);
        assert!(late.is_err(), "nobody to answer: {late:?} {:?}", ui.take());
        assert_eq!(ui.take()[2], "reconnect /test");
        assert_eq!(sign_ins.take_ready("u-uzh").unwrap()["cookie"], "webvpn=abc");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn networkmanager_cancelling_closes_the_sign_in_window() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (sign_ins, ui, keyrings) = (SignIns::default(), Seen::default(), Keyrings::default());
        let dir = openconnect::tests::scratch("agent-cancel");
        let open = openconnect::tests::fake_dialog(&dir, "open", openconnect::tests::STAYS_OPEN);
        let (request, answer) = anyconnect(lituus_nm::agent::request::ALLOW_INTERACTION);
        let begun = std::time::Instant::now();
        runtime.block_on(async {
            let cancel = async {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                let event = AgentEvent::Cancel { connection_path: "/test".into(), setting: "vpn".into() };
                handle(event, &keyrings, &sign_ins, &ui).await;
            };
            tokio::join!(openconnect_secrets(request, &sign_ins, &ui, Some(open), NM_WAITS), cancel);
        });
        assert_eq!(answer.blocking_recv(), Ok(Err(Refusal::UserCanceled)));
        assert!(begun.elapsed().as_secs() < 2, "{:?}", begun.elapsed());
        assert_eq!(ui.take(), ["signing in u-uzh true", "cancel /test", "signing in u-uzh false"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn flagged(groups: &[(&str, &str, zbus::zvariant::Value<'static>)]) -> lituus_nm::Settings {
        let mut s: lituus_nm::Settings = HashMap::new();
        for (group, key, value) in groups {
            s.entry((*group).into())
                .or_default()
                .insert((*key).into(), zbus::zvariant::OwnedValue::try_from(value.clone()).unwrap());
        }
        s
    }

    /// Saving in the editor keeps what an agent keeps in the keyring first, and says which
    /// items to delete: a password switched to "Ask each time" or to NetworkManager.
    #[test]
    fn what_a_save_changes_in_the_keyring() {
        const SEC: &str = WIFI_SECURITY;
        let pair = |s: &str, k: &str| (s.to_owned(), k.to_owned());
        let saved = flagged(&[(SEC, "psk-flags", 1u32.into()), ("802-1x", "password-flags", 1u32.into())]);
        // The Wi-Fi password is asked each time now, the 802.1X one typed again.
        let after = flagged(&[
            (SEC, "psk-flags", 2u32.into()),
            ("802-1x", "password-flags", 1u32.into()),
            ("802-1x", "password", "new".into()),
        ]);
        let changes = KeyringChanges::new(Some(&saved), &after);
        assert_eq!(changes.store, [("802-1x".to_owned(), "password".to_owned(), "new".to_owned())]);
        assert!(changes.handed_over.is_empty());
        assert_eq!(changes.stale, [pair(SEC, "psk")]);

        // A new connection: nothing to delete, everything handed over.
        let new = flagged(&[(SEC, "psk-flags", 1u32.into()), (SEC, "psk", "pass1234".into())]);
        let mut changes = KeyringChanges::new(None, &new);
        assert_eq!(changes.handed_over, [pair(SEC, "psk")]);
        assert!(changes.stale.is_empty());

        // Without a keyring, NetworkManager keeps what the save hands over, and nothing else.
        let mut settings = new.clone();
        assert!(changes.without_keyring(&mut settings));
        assert_eq!(lituus_nm::agent::secret_flags(&settings, SEC, "psk"), 0);
        assert_eq!(changes, KeyringChanges::default());
        let mut untouched = KeyringChanges::new(Some(&saved), &saved);
        let mut settings = saved.clone();
        assert!(!untouched.without_keyring(&mut settings));
        assert_eq!(settings, saved, "kept for the keyring to come back");
    }

    /// A password switched from "For me only" to "All users" without being typed again goes into
    /// the update from the keyring: NetworkManager merges only the secrets it holds (R5-3). One
    /// switched to "Ask each time", or typed again, isn't carried.
    #[test]
    fn a_password_handed_to_networkmanager_untyped_is_carried() {
        const SEC: &str = WIFI_SECURITY;
        let pair = |s: &str, k: &str| (s.to_owned(), k.to_owned());
        let saved = flagged(&[(SEC, "psk-flags", 1u32.into()), ("802-1x", "password-flags", 1u32.into())]);
        let after = flagged(&[(SEC, "psk-flags", 0u32.into()), ("802-1x", "password-flags", 2u32.into())]);
        let changes = KeyringChanges::new(Some(&saved), &after);
        assert_eq!(changes.stale, [pair(SEC, "psk"), pair("802-1x", "password")]);
        assert_eq!(changes.carried, [pair(SEC, "psk")]);
        // Typed again (and 802.1X gone from the connection): nothing to carry.
        let typed = flagged(&[(SEC, "psk-flags", 0u32.into()), (SEC, "psk", "new pass".into())]);
        assert!(KeyringChanges::new(Some(&saved), &typed).carried.is_empty());
    }

    #[test]
    fn there_is_a_user() {
        assert!(username().is_some_and(|u| !u.is_empty()));
    }
}
