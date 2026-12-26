//! A native Android Auto head unit: no adapter, the phone talks straight to this computer
//! over USB (Android Open Accessory).
//!
//! The protocol needs a head-unit certificate the phone trusts. None is shipped: pass
//! your own PEM certificate and key (see [`Identity::from_pem_files`]).

pub mod frame;
pub mod headunit;
pub mod proto;
pub mod tls;
mod usb;

pub use headunit::{AudioStream, Event, HeadUnit, HeadUnitConfig, Touch};
pub use tls::Identity;
pub use usb::{AaEvent, AaHandle, AaSession, Input};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("USB: {0}")]
    Usb(#[from] rusb::Error),
    #[error("TLS: {0}")]
    Tls(rustls::Error),
    #[error("I/O: {0}")]
    Io(std::io::Error),
    #[error("certificate: {0}")]
    Certificate(String),
    #[error("protobuf: {0}")]
    Decode(#[from] prost::DecodeError),
    #[error("protocol: {0}")]
    Protocol(String),
}

pub type Result<T> = std::result::Result<T, Error>;
