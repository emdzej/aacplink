//! USB transport for the Carlinkit adapter, plus a [`Session`] that keeps the adapter
//! alive: discovery, reset, start-up sequence, heartbeat, key-frame requests and
//! reconnects after an unplug.

mod session;
mod usb;

pub use session::{Event, Session, SessionHandle};
pub use usb::{Dongle, KNOWN_DEVICES};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("USB: {0}")]
    Usb(#[from] rusb::Error),
    #[error("protocol: {0}")]
    Protocol(#[from] aacplink_protocol::Error),
    #[error("adapter has no bulk IN/OUT endpoint pair")]
    NoEndpoints,
    #[error("short USB write: {written} of {len} bytes")]
    ShortWrite { written: usize, len: usize },
}

pub type Result<T> = std::result::Result<T, Error>;
