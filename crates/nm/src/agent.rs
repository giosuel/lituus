//! Lituus's secret agent: NetworkManager asks it for passwords it doesn't keep itself (the
//! "for me only" ones, which live in the user's keyring) and for passwords it doesn't have yet
//! (a new network, or a wrong one). The agent only passes the requests on, as [`AgentEvent`]s;
//! the app decides whether to answer from the keyring or ask the user.
//!
//! Method calls are read straight off the connection rather than through zbus's object server,
//! so that a request waiting for the user doesn't hold up `CancelGetSecrets` and the others.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use tokio::sync::{mpsc, oneshot};
use zbus::fdo::DBusProxy;
use zbus::message::{Header, Type as MessageType};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, MatchRule, Message, MessageStream};

use crate::props::bytes;
use crate::{BUS_NAME, Error};

/// Where NetworkManager looks for an agent on the agent's connection.
pub const AGENT_PATH: &str = "/org/freedesktop/NetworkManager/SecretAgent";
const AGENT_IFACE: &str = "org.freedesktop.NetworkManager.SecretAgent";
const AGENT_MANAGER: &str = "/org/freedesktop/NetworkManager/AgentManager";

/// A connection's settings as NetworkManager sends them (`a{sa{sv}}`).
pub type Settings = HashMap<String, HashMap<String, OwnedValue>>;

/// NMSecretAgentGetSecretsFlags.
pub mod request {
    /// The agent may ask the user.
    pub const ALLOW_INTERACTION: u32 = 0x1;
    /// The secrets NetworkManager has are wrong (a rejected password): ask for new ones.
    pub const REQUEST_NEW: u32 = 0x2;
    /// The user started this connection themselves.
    pub const USER_REQUESTED: u32 = 0x4;
}

/// NMSettingSecretFlags, the `<key>-flags` of each secret.
pub mod secret {
    /// Kept by an agent (the keyring), not by NetworkManager.
    pub const AGENT_OWNED: u32 = 0x1;
    /// Not kept anywhere: asked for on every connection.
    pub const NOT_SAVED: u32 = 0x2;
}

/// The connection a request is about, from the settings NetworkManager sent along.
#[derive(Clone, Debug)]
pub struct AgentConnection {
    pub path: String,
    pub uuid: String,
    pub id: String,
    /// `connection.type`, such as `802-11-wireless`.
    pub kind: String,
    /// For Wi-Fi.
    pub ssid: Vec<u8>,
    pub settings: Settings,
}

impl AgentConnection {
    fn new(settings: Settings, path: String) -> Self {
        let string = |group: &str, key: &str| {
            settings.get(group).and_then(|g| g.get(key)).and_then(|v| <&str>::try_from(&**v).ok()).map(str::to_owned)
        };
        Self {
            uuid: string("connection", "uuid").unwrap_or_default(),
            id: string("connection", "id").unwrap_or_default(),
            kind: string("connection", "type").unwrap_or_default(),
            ssid: settings.get("802-11-wireless").and_then(|g| g.get("ssid")).map(|v| bytes(v)).unwrap_or_default(),
            path,
            settings,
        }
    }

    /// A string setting, such as (`802-11-wireless-security`, `key-mgmt`).
    pub fn string(&self, setting: &str, key: &str) -> Option<&str> {
        self.settings.get(setting)?.get(key).and_then(|v| <&str>::try_from(&**v).ok())
    }

    /// The flags of a secret (its `<key>-flags`); for VPN secrets they're in `vpn.data`.
    pub fn secret_flags(&self, setting: &str, key: &str) -> u32 {
        secret_flags(&self.settings, setting, key)
    }

    /// Whether a saved copy of this secret may answer NetworkManager: see [`kept_by_agent`].
    pub fn kept_by_agent(&self, setting: &str, key: &str) -> bool {
        kept_by_agent(&self.settings, setting, key)
    }

    /// The secrets in these settings that an agent keeps, as (setting, key, value).
    fn agent_owned(&self) -> Vec<(String, String, String)> {
        kept_secrets(&self.settings)
    }
}

/// The flags of a secret (its `<key>-flags`); for VPN secrets they're in `vpn.data`.
pub fn secret_flags(settings: &Settings, setting: &str, key: &str) -> u32 {
    let flags = flags_key(key);
    let group = settings.get(setting);
    if setting == "vpn" {
        let data = group.and_then(|g| g.get("data")).and_then(|v| <HashMap<String, String>>::try_from(v.clone()).ok());
        return data.and_then(|d| d.get(&flags).and_then(|f| f.parse().ok())).unwrap_or(0);
    }
    group.and_then(|g| g.get(&flags)).and_then(|v| u32::try_from(&**v).ok()).unwrap_or(0)
}

/// Whether an agent keeps this secret, saved: agent-owned, and not asked for every time. Only
/// such a secret may be answered from the keyring. An item saved before the secret was switched
/// to "Ask each time" or to NetworkManager may still be there, and isn't an answer (nm-applet
/// skips it too).
pub fn kept_by_agent(settings: &Settings, setting: &str, key: &str) -> bool {
    let flags = secret_flags(settings, setting, key);
    flags & secret::AGENT_OWNED != 0 && flags & secret::NOT_SAVED == 0
}

/// The secrets in these settings that an agent keeps (see [`kept_by_agent`]), as (setting, key,
/// value), sorted.
pub fn kept_secrets(settings: &Settings) -> Vec<(String, String, String)> {
    let mut found = Vec::new();
    for (setting, values) in settings {
        if setting == "vpn" {
            let secrets = values.get("secrets").and_then(|v| <HashMap<String, String>>::try_from(v.clone()).ok());
            for (key, value) in secrets.unwrap_or_default() {
                if kept_by_agent(settings, setting, &key) {
                    found.push((setting.clone(), key, value));
                }
            }
            continue;
        }
        for (key, value) in values {
            let Ok(value) = <&str>::try_from(&**value) else { continue };
            if is_secret(setting, key) && values.contains_key(&flags_key(key)) && kept_by_agent(settings, setting, key)
            {
                found.push((setting.clone(), key.clone(), value.to_owned()));
            }
        }
    }
    found.sort();
    found
}

/// The secrets these settings say an agent keeps (see [`kept_by_agent`]), as (setting, key), by
/// their flags alone: whether the settings carry the secret itself or not (a saved connection's
/// don't). WEP's shared flags stand for `wep-key0`, the key Lituus keeps.
pub fn kept_keys(settings: &Settings) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for (setting, values) in settings {
        let flag_keys: Vec<String> = if setting == "vpn" {
            let data = values.get("data").and_then(|v| <HashMap<String, String>>::try_from(v.clone()).ok());
            data.unwrap_or_default().into_keys().collect()
        } else {
            values.keys().cloned().collect()
        };
        for flags in flag_keys {
            let Some(key) = flags.strip_suffix("-flags") else { continue };
            let key = if key == "wep-key" { "wep-key0" } else { key };
            if is_secret(setting, key) && kept_by_agent(settings, setting, key) {
                found.push((setting.clone(), key.to_owned()));
            }
        }
    }
    found.sort();
    found
}

/// Whether `key` of `setting` is one of NetworkManager's secrets (libnm's NM_SETTING_PARAM_SECRET
/// properties, as of NetworkManager 1.60); any key of a VPN's `vpn.data` with `-flags` is its plugin's secret's. Other keys
/// end in `-flags` too and aren't secrets' flags: `ipv4.dhcp-hostname-flags`,
/// `connection.mptcp-flags`, `802-1x.phase1-auth-flags`, DCB's. A WireGuard peer's pre-shared key
/// is inside `wireguard.peers`, not a key of its own.
fn is_secret(setting: &str, key: &str) -> bool {
    match setting {
        "vpn" => true,
        "802-11-wireless-security" => {
            matches!(key, "psk" | "wep-key0" | "wep-key1" | "wep-key2" | "wep-key3" | "leap-password")
        }
        "802-1x" => matches!(
            key,
            "password"
                | "password-raw"
                | "pin"
                | "private-key-password"
                | "phase2-private-key-password"
                | "ca-cert-password"
                | "phase2-ca-cert-password"
                | "client-cert-password"
                | "phase2-client-cert-password"
        ),
        "wireguard" => key == "private-key",
        "gsm" => matches!(key, "password" | "pin" | "initial-eps-bearer-password"),
        "wifi-p2p" => key == "wps-pin",
        "cdma" | "pppoe" | "adsl" => key == "password",
        "macsec" => key == "mka-cak",
        _ => false,
    }
}

/// A secret's value, if these settings carry it (in `vpn.secrets` for VPN secrets).
pub fn secret_value(settings: &Settings, setting: &str, key: &str) -> Option<String> {
    let group = settings.get(setting)?;
    if setting == "vpn" {
        let secrets = group.get("secrets").and_then(|v| <HashMap<String, String>>::try_from(v.clone()).ok())?;
        return secrets.get(key).cloned();
    }
    group.get(key).and_then(|v| <&str>::try_from(&**v).ok()).map(str::to_owned)
}

/// Puts a secret's value into these settings (in `vpn.secrets` for VPN secrets).
pub fn put_secret(settings: &mut Settings, setting: &str, key: &str, value: &str) {
    let group = settings.entry(setting.to_owned()).or_default();
    let (name, value) = if setting == "vpn" {
        let mut secrets =
            group.get("secrets").and_then(|v| <HashMap<String, String>>::try_from(v.clone()).ok()).unwrap_or_default();
        secrets.insert(key.to_owned(), value.to_owned());
        ("secrets".to_owned(), Value::from(secrets))
    } else {
        (key.to_owned(), Value::from(value))
    };
    group.insert(name, OwnedValue::try_from(value).expect("no file descriptors"));
}

/// Sets a secret's flags (in `vpn.data` for VPN secrets).
pub fn set_secret_flags(settings: &mut Settings, setting: &str, key: &str, flags: u32) {
    let group = settings.entry(setting.to_owned()).or_default();
    let (name, value) = if setting == "vpn" {
        let mut data =
            group.get("data").and_then(|v| <HashMap<String, String>>::try_from(v.clone()).ok()).unwrap_or_default();
        data.insert(flags_key(key), flags.to_string());
        ("data".to_owned(), Value::from(data))
    } else {
        (flags_key(key), Value::from(flags))
    };
    group.insert(name, OwnedValue::try_from(value).expect("no file descriptors"));
}

/// Where a secret's flags are: `<key>-flags`, except that WEP's four keys share `wep-key-flags`.
fn flags_key(key: &str) -> String {
    if matches!(key, "wep-key0" | "wep-key1" | "wep-key2" | "wep-key3") {
        "wep-key-flags".into()
    } else {
        format!("{key}-flags")
    }
}

/// Why the agent gave no secrets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// It has none, and couldn't (or wasn't allowed to) ask.
    NoSecrets,
    /// The user cancelled the password dialog.
    UserCanceled,
}

/// What a [`SecretRequest`] is answered with.
pub type Answer = Result<HashMap<String, String>, Refusal>;

/// NetworkManager wants secrets for one setting of a connection. Answer with [`Self::reply`];
/// dropping it refuses with [`Refusal::NoSecrets`].
#[derive(Debug)]
pub struct SecretRequest {
    pub connection: AgentConnection,
    /// The setting the secrets belong to, such as `802-11-wireless-security`.
    pub setting: String,
    /// Which secrets are missing, when NetworkManager knows.
    pub hints: Vec<String>,
    /// [`request`] flags.
    pub flags: u32,
    reply: oneshot::Sender<Answer>,
}

impl SecretRequest {
    /// The secrets of [`Self::setting`], by key.
    pub fn reply(self, secrets: Result<HashMap<String, String>, Refusal>) {
        let _ = self.reply.send(secrets);
    }

    pub fn interactive(&self) -> bool {
        self.flags & request::ALLOW_INTERACTION != 0
    }

    pub fn request_new(&self) -> bool {
        self.flags & request::REQUEST_NEW != 0
    }

    /// A request for tests of what answers it, with nobody waiting for the answer.
    #[doc(hidden)]
    pub fn for_tests(settings: Settings, setting: &str) -> Self {
        Self::for_tests_answered(settings, setting, request::ALLOW_INTERACTION).0
    }

    /// A request for tests, with these [`request`] flags, and where its answer goes.
    #[doc(hidden)]
    pub fn for_tests_answered(settings: Settings, setting: &str, flags: u32) -> (Self, oneshot::Receiver<Answer>) {
        let (reply, answer) = oneshot::channel();
        let request = Self {
            connection: AgentConnection::new(settings, "/test".into()),
            setting: setting.into(),
            hints: Vec::new(),
            flags,
            reply,
        };
        (request, answer)
    }
}

#[derive(Debug)]
pub enum AgentEvent {
    GetSecrets(SecretRequest),
    /// NetworkManager doesn't need the secrets any more (the connection attempt was stopped):
    /// close the dialog for it.
    Cancel {
        connection_path: String,
        setting: String,
    },
    /// Keep these agent-owned secrets, as (setting, key, value).
    Save {
        connection: AgentConnection,
        secrets: Vec<(String, String, String)>,
    },
    /// The connection was deleted: forget its secrets.
    Delete {
        connection: AgentConnection,
    },
}

impl crate::Client {
    /// Registers the agent under `identifier` (the app ID) and hands every request to the
    /// returned receiver. It registers whenever NetworkManager (re)appears: when it restarts, and
    /// when it isn't up yet as Lituus starts (a fast login). It stops when the receiver is dropped.
    /// An error is NetworkManager refusing the agent, such as outside a login session.
    pub async fn register_agent(&self, identifier: &str) -> Result<mpsc::UnboundedReceiver<AgentEvent>, Error> {
        let conn = self.connection().clone();
        let (events, receiver) = mpsc::unbounded_channel();
        let owner_rule = MatchRule::builder()
            .msg_type(MessageType::Signal)
            .sender("org.freedesktop.DBus")?
            .interface("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .arg(0, BUS_NAME)?
            .build();
        // Watched before NetworkManager is first looked for, so an appearance in between isn't
        // missed.
        let mut owners = MessageStream::for_match_rule(owner_rule, &conn, Some(16)).await?;
        // NetworkManager's unique name, the only caller the agent answers: read once, before the
        // stream of calls exists, and then kept current from `owners` (see `serve`).
        let dbus = DBusProxy::new(&conn).await?;
        let owner = dbus.get_name_owner(BUS_NAME.try_into().expect("a valid name")).await.ok();
        let owner = Arc::new(Mutex::new(owner.map(|o| o.to_string())));
        // Read from now on, so no call is missed; and drained from now on, so the registration's
        // own reply can't get stuck behind it.
        tokio::spawn(serve(conn.clone(), MessageStream::from(&conn), events.clone(), owner.clone()));
        // Not there: registered when it appears, below.
        match register_when_ready(&conn, identifier).await {
            Ok(()) | Err(Error::NotRunning) => {}
            Err(error) => return Err(error),
        }

        let identifier = identifier.to_owned();
        let (c, e) = (conn, events);
        tokio::spawn(async move {
            // NetworkManager forgets its agents when it stops, and has none when it starts.
            while let Some(Ok(message)) = owners.next().await {
                if e.is_closed() {
                    break;
                }
                let Ok((_, _, new_owner)) = message.body().deserialize::<(String, String, String)>() else { continue };
                *owner.lock().expect("never poisoned") = Some(new_owner.clone()).filter(|n| !n.is_empty());
                if !new_owner.is_empty() {
                    let _ = register_when_ready(&c, &identifier).await;
                }
            }
        });
        Ok(receiver)
    }
}

/// Registers, giving NetworkManager a few seconds when it has taken its name but doesn't answer
/// for its AgentManager yet.
async fn register_when_ready(conn: &Connection, identifier: &str) -> Result<(), Error> {
    let mut wait = std::time::Duration::from_millis(250);
    for _ in 0..5 {
        match register(conn, identifier).await {
            Err(Error::DBus(error)) if not_ready(&error) => {}
            other => return other,
        }
        tokio::time::sleep(wait).await;
        wait *= 2;
    }
    register(conn, identifier).await
}

/// NetworkManager is on the bus, but its AgentManager isn't (yet).
fn not_ready(error: &zbus::Error) -> bool {
    matches!(
        crate::client::error_name(error).as_deref().unwrap_or_default(),
        "org.freedesktop.DBus.Error.UnknownObject"
            | "org.freedesktop.DBus.Error.UnknownMethod"
            | "org.freedesktop.DBus.Error.UnknownInterface"
    )
}

async fn register(conn: &Connection, identifier: &str) -> Result<(), Error> {
    conn.call_method(
        Some(BUS_NAME),
        AGENT_MANAGER,
        Some("org.freedesktop.NetworkManager.AgentManager"),
        "RegisterWithCapabilities",
        &(identifier, 0u32),
    )
    .await
    .map_err(Error::from_dbus)?;
    Ok(())
}

/// For tools that introspect before calling (NetworkManager doesn't).
const INTROSPECTION: &str = r#"<node>
  <interface name="org.freedesktop.NetworkManager.SecretAgent">
    <method name="GetSecrets">
      <arg name="connection" type="a{sa{sv}}" direction="in"/>
      <arg name="connection_path" type="o" direction="in"/>
      <arg name="setting_name" type="s" direction="in"/>
      <arg name="hints" type="as" direction="in"/>
      <arg name="flags" type="u" direction="in"/>
      <arg name="secrets" type="a{sa{sv}}" direction="out"/>
    </method>
    <method name="CancelGetSecrets">
      <arg name="connection_path" type="o" direction="in"/>
      <arg name="setting_name" type="s" direction="in"/>
    </method>
    <method name="SaveSecrets">
      <arg name="connection" type="a{sa{sv}}" direction="in"/>
      <arg name="connection_path" type="o" direction="in"/>
    </method>
    <method name="DeleteSecrets">
      <arg name="connection" type="a{sa{sv}}" direction="in"/>
      <arg name="connection_path" type="o" direction="in"/>
    </method>
  </interface>
</node>"#;

/// Answers the calls to the agent. It reads the connection's unfiltered stream, which gets every
/// message (replies and signals too) and holds 64: while it's full, zbus reads nothing more off
/// the connection. So this loop never waits for the reply to a call of its own, which could be
/// stuck behind those 64 (a snapshot's answers, a burst of signals) with nothing left to drain
/// them: the whole Network page would hang. It only sends replies, and hands the rest to tasks.
async fn serve(
    conn: Connection,
    mut calls: MessageStream,
    events: mpsc::UnboundedSender<AgentEvent>,
    owner: Arc<Mutex<Option<String>>>,
) {
    while let Some(Ok(message)) = calls.next().await {
        if events.is_closed() {
            break;
        }
        let header = message.header();
        if header.message_type() != MessageType::MethodCall || header.path().map(|p| p.as_str()) != Some(AGENT_PATH) {
            continue;
        }
        if header.interface().map(|i| i.as_str()) == Some("org.freedesktop.DBus.Introspectable") {
            let _ = conn.reply(&header, &(INTROSPECTION,)).await;
            continue;
        }
        if header.interface().map(|i| i.as_str()) != Some(AGENT_IFACE) {
            let _ = conn.reply_error(&header, "org.freedesktop.DBus.Error.UnknownMethod", &("Unknown method",)).await;
            continue;
        }
        let (conn, events) = (conn.clone(), events.clone());
        // Only NetworkManager may ask: anyone else could show a password dialog of their own
        // making, or read the keyring through the agent.
        let from_nm =
            header.sender().is_some_and(|s| owner.lock().expect("never poisoned").as_deref() == Some(s.as_str()));
        tokio::spawn(async move {
            let header = message.header();
            if !from_nm {
                let _ = conn
                    .reply_error(&header, format!("{AGENT_IFACE}.NotAuthorized"), &("Only NetworkManager may ask",))
                    .await;
                return;
            }
            let result = handle(&message, &header, &events).await;
            let _ = match result {
                Ok(Some(secrets)) => conn.reply(&header, &(secrets,)).await,
                Ok(None) => conn.reply(&header, &()).await,
                Err((name, text)) => conn.reply_error(&header, format!("{AGENT_IFACE}.{name}"), &(text,)).await,
            };
        });
    }
}

/// Secrets to send back (for `GetSecrets`), nothing (for the others), or an error's name and text.
type Handled = Result<Option<HashMap<String, HashMap<String, Value<'static>>>>, (&'static str, &'static str)>;

async fn handle(message: &Message, header: &Header<'_>, events: &mpsc::UnboundedSender<AgentEvent>) -> Handled {
    const INVALID: (&str, &str) = ("InvalidConnection", "Couldn't read the request");
    let body = message.body();
    match header.member().map(|m| m.as_str()) {
        Some("GetSecrets") => {
            let (settings, path, setting, hints, flags): (Settings, OwnedObjectPath, String, Vec<String>, u32) =
                body.deserialize().map_err(|_| INVALID)?;
            let (reply, answer) = oneshot::channel();
            let connection = AgentConnection::new(settings, path.to_string());
            let request = SecretRequest { connection, setting: setting.clone(), hints, flags, reply };
            events.send(AgentEvent::GetSecrets(request)).map_err(|_| ("NoSecrets", "The agent is stopping"))?;
            match answer.await {
                Ok(Ok(secrets)) => Ok(Some(secrets_reply(&setting, secrets))),
                Ok(Err(Refusal::UserCanceled)) => Err(("UserCanceled", "The user cancelled")),
                Ok(Err(Refusal::NoSecrets)) | Err(_) => Err(("NoSecrets", "No secrets")),
            }
        }
        Some("CancelGetSecrets") => {
            let (path, setting): (OwnedObjectPath, String) = body.deserialize().map_err(|_| INVALID)?;
            let _ = events.send(AgentEvent::Cancel { connection_path: path.to_string(), setting });
            Ok(None)
        }
        Some("SaveSecrets") => {
            let (settings, path): (Settings, OwnedObjectPath) = body.deserialize().map_err(|_| INVALID)?;
            let connection = AgentConnection::new(settings, path.to_string());
            let secrets = connection.agent_owned();
            if !secrets.is_empty() {
                let _ = events.send(AgentEvent::Save { connection, secrets });
            }
            Ok(None)
        }
        Some("DeleteSecrets") => {
            let (settings, path): (Settings, OwnedObjectPath) = body.deserialize().map_err(|_| INVALID)?;
            let _ = events.send(AgentEvent::Delete { connection: AgentConnection::new(settings, path.to_string()) });
            Ok(None)
        }
        _ => Err(("InvalidConnection", "Unknown method")),
    }
}

/// `{setting: {key: value}}`; VPN secrets go in the VPN setting's `secrets` map instead.
fn secrets_reply(setting: &str, secrets: HashMap<String, String>) -> HashMap<String, HashMap<String, Value<'static>>> {
    let values = if setting == "vpn" {
        HashMap::from([("secrets".to_owned(), Value::from(secrets))])
    } else {
        secrets.into_iter().map(|(k, v)| (k, Value::from(v))).collect()
    };
    HashMap::from([(setting.to_owned(), values)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(groups: &[(&str, &[(&str, Value<'static>)])]) -> Settings {
        groups
            .iter()
            .map(|(g, kv)| {
                let values =
                    kv.iter().map(|(k, v)| ((*k).to_owned(), OwnedValue::try_from(v.clone()).unwrap())).collect();
                ((*g).to_owned(), values)
            })
            .collect()
    }

    #[test]
    fn agent_owned_secrets_are_picked_out() {
        let s = settings(&[
            ("connection", &[("id", "Aster Café".into()), ("uuid", "u1".into()), ("type", "802-11-wireless".into())]),
            ("802-11-wireless", &[("ssid", Value::from(b"Aster Caf\xc3\xa9".to_vec()))]),
            (
                "802-11-wireless-security",
                &[("key-mgmt", "wpa-psk".into()), ("psk", "secret!".into()), ("psk-flags", 1u32.into())],
            ),
            ("802-1x", &[("password", "system".into()), ("password-flags", 0u32.into())]),
        ]);
        let c = AgentConnection::new(s, "/c/1".into());
        assert_eq!((c.uuid.as_str(), c.id.as_str(), c.kind.as_str()), ("u1", "Aster Café", "802-11-wireless"));
        assert_eq!(c.ssid, "Aster Café".as_bytes());
        assert_eq!(c.string("802-11-wireless-security", "key-mgmt"), Some("wpa-psk"));
        assert_eq!(c.agent_owned(), vec![("802-11-wireless-security".into(), "psk".into(), "secret!".into())]);
    }

    /// The keyring answers only for what it is meant to keep. After the password is switched to
    /// "Ask each time" (2) or to NetworkManager (0), the item saved before may still be in the
    /// keyring, and answering with it would connect without asking, or with an old password.
    #[test]
    fn only_agent_kept_secrets_are_answered_from_the_keyring() {
        let wifi = |flags: u32| {
            let s = settings(&[(
                "802-11-wireless-security",
                &[("key-mgmt", "wpa-psk".into()), ("psk-flags", flags.into()), ("wep-key-flags", 1u32.into())],
            )]);
            AgentConnection::new(s, "/c/4".into())
        };
        assert!(wifi(1).kept_by_agent("802-11-wireless-security", "psk"));
        assert!(!wifi(2).kept_by_agent("802-11-wireless-security", "psk"), "ask each time");
        assert!(!wifi(3).kept_by_agent("802-11-wireless-security", "psk"), "ask each time");
        assert!(!wifi(0).kept_by_agent("802-11-wireless-security", "psk"), "NetworkManager's");
        assert!(wifi(0).kept_by_agent("802-11-wireless-security", "wep-key2"));
        let data =
            HashMap::from([("password-flags", "1"), ("otp-flags", "2")].map(|(k, v)| (k.to_owned(), v.to_owned())));
        let vpn = AgentConnection::new(settings(&[("vpn", &[("data", Value::from(data))])]), "/c/5".into());
        assert!(vpn.kept_by_agent("vpn", "password"));
        assert!(!vpn.kept_by_agent("vpn", "otp"));
    }

    /// Which secrets an agent keeps, by their flags, whether or not the secret is there; and
    /// changing a secret's flags, in `vpn.data` for a VPN's.
    #[test]
    fn kept_keys_come_from_the_flags() {
        let data = HashMap::from([("password-flags", "1"), ("otp-flags", "2"), ("remote", "vpn.example.org")]);
        let mut s = settings(&[
            ("connection", &[("mptcp-flags", 1u32.into())]),
            ("802-11-wireless-security", &[("key-mgmt", "none".into()), ("wep-key-flags", 1u32.into())]),
            ("802-1x", &[("password-flags", 0u32.into()), ("phase1-auth-flags", 1u32.into())]),
            ("vpn", &[("data", Value::from(data))]),
        ]);
        let pair = |s: &str, k: &str| (s.to_owned(), k.to_owned());
        assert_eq!(kept_keys(&s), [pair("802-11-wireless-security", "wep-key0"), pair("vpn", "password")]);
        set_secret_flags(&mut s, "vpn", "password", 0);
        set_secret_flags(&mut s, "802-1x", "password", 1);
        assert_eq!(kept_keys(&s), [pair("802-11-wireless-security", "wep-key0"), pair("802-1x", "password")]);
        let data = <HashMap<String, String>>::try_from(s["vpn"]["data"].clone()).unwrap();
        assert_eq!((data["password-flags"].as_str(), data["remote"].as_str()), ("0", "vpn.example.org"));
    }

    /// Only secrets' flags count. `ipv4.dhcp-hostname-flags` (NMDhcpHostnameFlags: 1 is
    /// fqdn-serv-update) and DCB's `app-fcoe-flags` end in `-flags` too: taken for secrets'
    /// flags, the DHCP hostname went to the keyring as a password, and without a keyring a save
    /// reset its flags to 0.
    #[test]
    fn only_secrets_flags_count() {
        let s = settings(&[
            ("ipv4", &[("dhcp-hostname", "thinkpad".into()), ("dhcp-hostname-flags", 1u32.into())]),
            ("dcb", &[("app-fcoe-flags", 1u32.into())]),
            (
                "802-11-wireless-security",
                &[("key-mgmt", "wpa-psk".into()), ("psk", "secret!".into()), ("psk-flags", 1u32.into())],
            ),
        ]);
        let psk = || ("802-11-wireless-security".to_owned(), "psk".to_owned());
        assert_eq!(kept_keys(&s), [psk()]);
        assert_eq!(kept_secrets(&s), [(psk().0, psk().1, "secret!".to_owned())]);
        // Newer secrets count too: an LTE bearer's password (NetworkManager 1.52).
        let lte = settings(&[("gsm", &[("initial-eps-bearer-password-flags", 1u32.into())])]);
        assert_eq!(kept_keys(&lte), [("gsm".to_owned(), "initial-eps-bearer-password".to_owned())]);
    }

    /// A secret is put where NetworkManager reads it, and read back from there: a VPN's in
    /// `vpn.secrets`, any other as a key of its setting.
    #[test]
    fn a_secret_is_put_and_read_where_networkmanager_keeps_it() {
        let mut s = settings(&[("802-11-wireless-security", &[("psk-flags", 0u32.into())])]);
        assert_eq!(secret_value(&s, "802-11-wireless-security", "psk"), None);
        put_secret(&mut s, "802-11-wireless-security", "psk", "pass1234");
        put_secret(&mut s, "vpn", "cert-pass", "key pass");
        put_secret(&mut s, "vpn", "password", "pw");
        assert_eq!(secret_value(&s, "802-11-wireless-security", "psk").as_deref(), Some("pass1234"));
        assert_eq!(secret_value(&s, "vpn", "cert-pass").as_deref(), Some("key pass"));
        assert_eq!(
            secret_value(&s, "vpn", "password").as_deref(),
            Some("pw"),
            "the second VPN secret replaced the first"
        );
    }

    /// A new WEP key from the password dialog goes to the keyring like a WPA one: its flags are
    /// WEP's shared `wep-key-flags`.
    #[test]
    fn wep_keys_share_one_flags_key() {
        let s = settings(&[(
            "802-11-wireless-security",
            &[("key-mgmt", "none".into()), ("wep-key0", "abcde".into()), ("wep-key-flags", 1u32.into())],
        )]);
        let c = AgentConnection::new(s, "/c/3".into());
        assert_eq!(c.secret_flags("802-11-wireless-security", "wep-key0"), 1);
        assert_eq!(c.agent_owned(), vec![("802-11-wireless-security".into(), "wep-key0".into(), "abcde".into())]);
    }

    #[test]
    fn vpn_secrets_use_the_data_flags() {
        let data = HashMap::from([("password-flags", "1"), ("cert-pass-flags", "0")]);
        let secrets = HashMap::from([("password", "vpn-pass"), ("cert-pass", "x")]);
        let s = settings(&[("vpn", &[("data", Value::from(data)), ("secrets", Value::from(secrets))])]);
        let c = AgentConnection::new(s, "/c/2".into());
        assert_eq!(c.secret_flags("vpn", "password"), 1);
        assert_eq!(c.agent_owned(), vec![("vpn".into(), "password".into(), "vpn-pass".into())]);
        let reply = secrets_reply("vpn", HashMap::from([("password".into(), "vpn-pass".into())]));
        assert!(matches!(reply["vpn"]["secrets"], Value::Dict(_)));
    }
}
