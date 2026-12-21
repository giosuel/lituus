//! cupsd's own signals on the system bus (com.redhat.PrinterSpooler: a printer added or removed, a
//! queue or a printer's state changed, a job queued or started), sent without a subscription
//! whenever cupsd is built with D-Bus. Each only says "something changed": read again.

use std::collections::HashMap;

use futures_util::stream::{self, Stream, StreamExt};
use zbus::fdo::DBusProxy;
use zbus::message::Type as MessageType;
use zbus::names::BusName;
use zbus::{Connection, MatchRule, MessageStream};

use crate::Error;

pub const INTERFACE: &str = "com.redhat.PrinterSpooler";

/// cupsd's signals, from root's connections (or this user's own: the mock buses, a cupsd of
/// one's own). cupsd has no name on the bus to match them by, and the bus lets every user send
/// signals: those of other users would keep the page reading (the third review's R4-13).
pub async fn changes(conn: &Connection) -> Result<impl Stream<Item = ()> + Unpin + use<>, Error> {
    let rule = MatchRule::builder().msg_type(MessageType::Signal).interface(INTERFACE)?.build();
    let messages = MessageStream::for_match_rule(rule, conn, Some(64)).await?;
    let dbus = DBusProxy::new(conn).await?;
    let me = std::fs::metadata("/proc/self").map(|m| std::os::unix::fs::MetadataExt::uid(&m)).ok();
    // Whose each sender is, asked once: unique names aren't given twice.
    let senders: HashMap<String, bool> = HashMap::new();
    let changes = stream::unfold((messages, dbus, senders), move |(mut messages, dbus, mut senders)| async move {
        loop {
            let Ok(m) = messages.next().await? else { continue };
            let Some(sender) = m.header().sender().map(|s| s.to_string()) else { continue };
            let trusted = match senders.get(&sender) {
                Some(&t) => t,
                None => {
                    let uid = match BusName::try_from(sender.as_str()) {
                        Ok(name) => dbus.get_connection_unix_user(name).await.ok(),
                        Err(_) => None,
                    };
                    let t = uid.is_some_and(|uid| uid == 0 || Some(uid) == me);
                    // Connections come and go; the names of those gone needn't be kept.
                    if senders.len() >= 256 {
                        senders.clear();
                    }
                    senders.insert(sender, t);
                    t
                }
            };
            if trusted {
                return Some(((), (messages, dbus, senders)));
            }
        }
    });
    Ok(changes.boxed())
}
