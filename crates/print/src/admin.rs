//! Changing printers: one interface with two ways behind it, chosen once from what's allowed.
//! CUPS's admins (its SystemGroup, or root) go through cupsd's socket, where PeerCred proves who
//! asks and no password is needed; anyone else goes through cups-pk-helper, which polkit lets
//! change printers as root after asking for the password. Both make the same changes: a printer
//! added either way is enabled, takes jobs, isn't shared and has the local paper.
//!
//! Reading, printing a test page and cancelling one's own job need neither: they're the
//! [`Client`]'s.

use zbus::Connection;

use crate::model::Defaults;
use crate::pkhelper::{self, PkHelper};
use crate::{Client, Device, Error, NewPrinter};

/// Who may change printers, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Access {
    /// Not asked yet: nothing is offered until it's known.
    #[default]
    Unknown,
    /// One of CUPS's admins: through the socket, no password.
    Admin,
    /// Through cups-pk-helper: polkit asks for the password.
    PkHelper,
    /// Neither: changes can't be made.
    None,
}

#[derive(Clone)]
enum Way {
    Socket,
    Helper(PkHelper),
}

/// The changes, made the way this user may make them.
#[derive(Clone)]
pub struct Admin {
    client: Client,
    way: Way,
}

impl Admin {
    /// Through cupsd's socket, as one of CUPS's admins.
    pub fn socket(client: Client) -> Self {
        Self { client, way: Way::Socket }
    }

    /// Through cups-pk-helper. `client` is still what reads (a new queue's options, a PPD).
    pub fn helper(client: Client, helper: PkHelper) -> Self {
        Self { client, way: Way::Helper(helper) }
    }

    /// The way this user may change printers: the socket when cupsd says so (asked, not guessed
    /// from group names: SystemGroup differs between distributions, and root is one too), else
    /// cups-pk-helper when it's on the system bus; None when neither.
    pub async fn choose(client: &Client, system: Option<&Connection>) -> Option<Self> {
        if client.can_admin().await {
            return Some(Self::socket(client.clone()));
        }
        let conn = system?;
        pkhelper::available(conn).await.then(|| Self::helper(client.clone(), PkHelper::new(conn.clone())))
    }

    pub fn access(&self) -> Access {
        match self.way {
            Way::Socket => Access::Admin,
            Way::Helper(_) => Access::PkHelper,
        }
    }

    /// Adds a printer ready to print: enabled, taking jobs, not shared, and with the paper this
    /// computer's locale uses (`paper`) when the printer has it. `new.ppd` is a driver's name, or
    /// "everywhere" for a driverless printer, which cupsd asks about itself.
    pub async fn add(&self, new: &NewPrinter, paper: &str) -> Result<(), Error> {
        // Asked of cupsd now, not of the page's list, which may be older: an add under a
        // printer's name changes that printer (CUPS-Add-Modify-Printer and PrinterAdd both do),
        // and the helper's way removes the queue again when a later step fails (R4-14). cupsd's
        // names don't tell case apart. A temporary queue (one cupsd made on its own for a printer
        // a print dialog found) is taken over through the socket, made permanent by
        // `printer-is-temporary=false` (R1-8); the helper can't clear the flag, so there the
        // queue would go minutes later, and its name is taken.
        let (printers, temporary, _) = self.client.printers_and_server().await?;
        let helper = matches!(self.way, Way::Helper(_));
        let mut taken = printers.iter().map(|p| &p.name).chain(temporary.iter().filter(|_| helper));
        if taken.any(|n| n.eq_ignore_ascii_case(&new.name)) {
            return Err(Error::Exists(new.name.clone()));
        }
        match &self.way {
            Way::Socket => self.client.add(new).await?,
            Way::Helper(pk) => pk.add(new).await?,
        }
        // The paper comes from the driver (or the printer) only now. It isn't worth failing the
        // add over: the queue prints either way.
        if let Ok(o) = self.client.options(&new.name).await
            && o.media.supported.iter().any(|m| m == paper)
            && o.media.default != paper
        {
            let _ =
                self.set_options(&new.name, &Defaults { media: Some(paper.to_string()), ..Defaults::default() }).await;
        }
        Ok(())
    }

    pub async fn remove(&self, name: &str) -> Result<(), Error> {
        match &self.way {
            Way::Socket => self.client.remove(name).await,
            Way::Helper(pk) => pk.remove(name).await,
        }
    }

    /// New defaults for what the printer prints: the IPP `*-default` attributes and the PPD's
    /// defaults, so apps that read either agree.
    pub async fn set_options(&self, name: &str, d: &Defaults) -> Result<(), Error> {
        match &self.way {
            Way::Socket => self.client.set_options(name, d).await,
            Way::Helper(pk) => {
                let (_, set) = self.client.ppd_choices(name, d).await?;
                pk.set_options(name, d, &set).await
            }
        }
    }

    /// Starts a paused printer again and lets it take jobs: what was waiting in its queue prints.
    pub async fn resume(&self, name: &str) -> Result<(), Error> {
        match &self.way {
            Way::Socket => self.client.resume(name).await,
            Way::Helper(pk) => pk.resume(name).await,
        }
    }

    /// A printer's name for people (printer-info).
    pub async fn set_info(&self, name: &str, info: &str) -> Result<(), Error> {
        match &self.way {
            Way::Socket => self.client.set_info(name, info).await,
            Way::Helper(pk) => pk.set_info(name, info).await,
        }
    }

    /// Cancels any user's job. One's own needs no rights: [`Client::cancel`].
    pub async fn cancel(&self, job: i32) -> Result<(), Error> {
        match &self.way {
            Way::Socket => self.client.cancel(job).await,
            Way::Helper(pk) => pk.cancel(job).await,
        }
    }

    /// The USB printers CUPS sees, with their IEEE 1284 device IDs.
    pub async fn usb_devices(&self) -> Result<Vec<Device>, Error> {
        match &self.way {
            Way::Socket => self.client.usb_devices().await,
            Way::Helper(pk) => pk.usb_devices().await,
        }
    }
}
