//! cups-pk-helper (on the system bus, as root): changes for users outside CUPS's admin group,
//! after polkit asks for the password, as GNOME Settings does it. Each call answers with an
//! error text, empty when it worked. [`crate::Admin`] is what uses it.
//!
//! polkit asks once for a whole add, not once per call. cups-pk-helper checks each call against
//! several actions and asks (with the prompt) only for the last, most specific one: for every
//! call on a printer that is `printer-local-edit` (USB, parallel) or `printer-remote-edit` (all
//! others), whose default (auth_admin_keep) keeps the answer for a few minutes. So PrinterAdd
//! and the calls after it share one prompt. Another user's job (`job-not-owned-edit`) and the
//! device list (`devices-get`) are actions of their own, with a prompt each. (Read from polkit's
//! log with cups-pk-helper 0.2.7 and polkit 128, the third review's R1.)

use zbus::Connection;
use zbus::proxy::MethodFlags;

use crate::model::Defaults;
use crate::{Error, NewPrinter};

pub const NAME: &str = "org.opensuse.CupsPkHelper.Mechanism";
const PATH: &str = "/";

/// Whether cups-pk-helper is there (running, or started on the first call).
pub async fn available(conn: &Connection) -> bool {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(conn).await else { return false };
    if let Ok(name) = NAME.try_into()
        && dbus.name_has_owner(name).await.unwrap_or(false)
    {
        return true;
    }
    dbus.list_activatable_names().await.map(|names| names.iter().any(|n| n.as_str() == NAME)).unwrap_or(false)
}

/// polkit's refusal, by its D-Bus error name ("InteractiveAuthorizationRequired": no password
/// prompt ran); the app words it.
fn refused(e: &zbus::Error) -> Option<&'static str> {
    let s = e.to_string();
    ["NotPrivileged", "AccessDenied", "AuthFailed", "NotAuthorized", "InteractiveAuthorizationRequired"]
        .into_iter()
        .find(|k| s.contains(k))
}

#[derive(Clone)]
pub struct PkHelper {
    conn: Connection,
}

impl PkHelper {
    pub fn new(conn: Connection) -> Self {
        Self { conn }
    }

    async fn call<B>(&self, method: &str, body: &B) -> Result<(), Error>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        let proxy = zbus::Proxy::new(&self.conn, NAME, PATH, NAME).await?;
        let answer: Option<String> = proxy
            .call_with_flags(method, MethodFlags::AllowInteractiveAuth.into(), body)
            .await
            .map_err(|e| refused(&e).map_or(Error::DBus(e), |name| Error::NotAllowed(name.into())))?;
        match answer.unwrap_or_default() {
            e if e.is_empty() => Ok(()),
            e if e.to_lowercase().contains("not authorized") || e.to_lowercase().contains("forbidden") => {
                Err(Error::NotAllowed(e))
            }
            e => Err(Error::Ipp { status: 0, message: e }),
        }
    }

    pub async fn remove(&self, name: &str) -> Result<(), Error> {
        self.call("PrinterDelete", &(name,)).await
    }

    pub async fn cancel(&self, job: i32) -> Result<(), Error> {
        self.call("JobCancelPurge", &(job, false)).await
    }

    /// Adds a printer as the socket's one request does: ready to print, taking jobs, not shared.
    /// PrinterAdd sends only the name, address, driver and texts, and cupsd makes such a queue
    /// stopped, refusing jobs and shared (CUPS 2.4.20: `lp` answers "not accepting jobs"), so the
    /// rest is set after it (R1-1). If that fails, the queue is removed again rather than left
    /// half-added, and the first error is the answer.
    pub async fn add(&self, new: &NewPrinter) -> Result<(), Error> {
        let name = new.name.as_str();
        self.call("PrinterAdd", &(name, new.uri.as_str(), new.ppd.as_str(), new.info.as_str(), new.location.as_str()))
            .await?;
        let ready = async {
            self.call("PrinterSetEnabled", &(name, true)).await?;
            self.call("PrinterSetAcceptJobs", &(name, true, "")).await?;
            self.call("PrinterSetShared", &(name, false)).await
        };
        if let Err(e) = ready.await {
            let _ = self.remove(name).await;
            return Err(e);
        }
        Ok(())
    }

    /// Starts a paused printer again and lets it take jobs.
    pub async fn resume(&self, name: &str) -> Result<(), Error> {
        self.call("PrinterSetEnabled", &(name, true)).await?;
        self.call("PrinterSetAcceptJobs", &(name, true, "")).await
    }

    /// A printer's name for people (printer-info).
    pub async fn set_info(&self, name: &str, info: &str) -> Result<(), Error> {
        self.call("PrinterSetInfo", &(name, info)).await
    }

    /// USB printers, for users who aren't admins: cups-pk-helper asks CUPS as root.
    pub async fn usb_devices(&self) -> Result<Vec<crate::Device>, Error> {
        let proxy = zbus::Proxy::new(&self.conn, NAME, PATH, NAME).await?;
        let reply: Option<(String, std::collections::HashMap<String, String>)> = proxy
            .call_with_flags(
                "DevicesGet",
                MethodFlags::AllowInteractiveAuth.into(),
                &(5i32, 0i32, vec!["usb"], Vec::<&str>::new()),
            )
            .await
            .map_err(|e| refused(&e).map_or(Error::DBus(e), |name| Error::NotAllowed(name.into())))?;
        let (error, fields) = reply.unwrap_or_default();
        if !error.is_empty() {
            return Err(Error::Ipp { status: 0, message: error });
        }
        Ok(devices(&fields))
    }

    /// New defaults: the PPD's, then the IPP options'. PrinterAddOption is what writes a default
    /// into the PPD (for PageSize also PageRegion, ImageableArea and PaperDimension, as cupsd's
    /// own tools do). PrinterAddOptionDefault only sets an IPP `<option>-default`, which a PPD's
    /// own default hides: cupsd reports the PPD's after it, and apps follow the PPD. The IPP
    /// options come last because cupsd takes print-quality-default back whenever a PPD is
    /// written. (Checked against cups-pk-helper 0.2.7 and CUPS 2.4.21 in scripts/cups-test.sh.)
    pub async fn set_options(&self, name: &str, d: &Defaults, ppd_choices: &[(String, String)]) -> Result<(), Error> {
        for (key, choice) in ppd_choices {
            self.call("PrinterAddOption", &(name, key.as_str(), vec![choice.clone()])).await?;
        }
        let ipp =
            [("media", &d.media), ("sides", &d.sides), ("print-color-mode", &d.color), ("print-quality", &d.quality)];
        for (option, value) in ipp {
            if let Some(v) = value {
                let v = if option == "print-quality" {
                    crate::model::quality_value(v).map(|n| n.to_string()).unwrap_or_else(|| v.clone())
                } else {
                    v.clone()
                };
                self.call("PrinterAddOptionDefault", &(name, option, vec![v])).await?;
            }
        }
        Ok(())
    }
}
/// cupsd's device list as cups-pk-helper flattens it: "device-uri:0", "device-id:0", …
fn devices(fields: &std::collections::HashMap<String, String>) -> Vec<crate::Device> {
    let mut out = Vec::new();
    for i in 0.. {
        let get = |k: &str| fields.get(&format!("{k}:{i}")).cloned();
        let Some(uri) = get("device-uri") else { break };
        if uri.starts_with("usb://") {
            out.push(crate::Device {
                uri,
                id: get("device-id").unwrap_or_default(),
                make_and_model: get("device-make-and-model").unwrap_or_default(),
                info: get("device-info").unwrap_or_default(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_flattened_device_list_is_read() {
        let fields = [
            ("device-uri:0", "usb://Samsung/ML-2160%20Series?serial=1"),
            ("device-id:0", "MFG:Samsung;MDL:ML-2160 Series;CMD:SPL;"),
            ("device-uri:1", "socket://10.0.0.5"),
            ("device-uri:2", "usb://HP/LaserJet%201020"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let d = super::devices(&fields);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].id, "MFG:Samsung;MDL:ML-2160 Series;CMD:SPL;");
        assert_eq!(d[1].uri, "usb://HP/LaserJet%201020");
    }
}
