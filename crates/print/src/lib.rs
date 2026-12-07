//! Printers through CUPS. cupsd is spoken to with IPP over its domain socket (not port 631, not
//! libcups): reading needs nothing, and CUPS's admins (wheel, lpadmin) change printers without a
//! password through PeerCred; anyone else through cups-pk-helper ([`admin`] has both). Only the parts that are CUPS 2's alone (PPD defaults, the
//! `CUPS-*` operations, PeerCred) are in modules of their own, so CUPS 3 can be added beside them.

pub mod admin;
pub mod avahi;
mod changes;
mod client;
pub mod drivers;
mod http;
pub mod lpoptions;
pub mod media;
mod model;
pub mod pkhelper;
pub mod ppd;
mod proto;
pub mod user;

pub use admin::{Access, Admin};
pub use changes::{INTERFACE as SPOOLER, changes};
pub use client::{
    Client, Device, Error, NewPrinter, SOCKET, address, answers, elsewhere, installed, printer_uri, queue_name,
};
pub use model::{Choices, Defaults, Driver, Job, JobState, Options, Printer, Snapshot, State};
