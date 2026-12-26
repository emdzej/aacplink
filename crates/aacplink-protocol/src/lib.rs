//! Wire format of the Carlinkit "CPC200" family of USB adapters (Carlinkit, AutoKit,
//! "Magic-Car-Link"), which terminate wireless/wired CarPlay and Android Auto and forward
//! the decoded session (H.264 video, PCM audio) to the host over a USB bulk pipe.
//!
//! Every message is a 16-byte little-endian header followed by `length` payload bytes:
//!
//! ```text
//! u32 magic   = 0x55AA55AA
//! u32 length  (payload bytes)
//! u32 type
//! u32 check   = !type
//! ```
//!
//! Reverse-engineered by the node-CarPlay and pycarplay projects; this crate is a clean
//! re-implementation and does no I/O so it can be unit-tested and reused by any transport.

mod codes;
mod incoming;
mod outgoing;

pub use codes::*;
pub use incoming::*;
pub use outgoing::*;

/// Header magic.
pub const MAGIC: u32 = 0x55AA_55AA;
/// Size of the fixed header.
pub const HEADER_LEN: usize = 16;
/// Refuse payloads larger than this: a corrupt length would otherwise make us allocate GBs.
pub const MAX_PAYLOAD: u32 = 16 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("bad magic 0x{0:08x}")]
    BadMagic(u32),
    #[error("type check mismatch for type 0x{kind:x}: 0x{check:08x}")]
    BadCheck { kind: u32, check: u32 },
    #[error("payload of {0} bytes exceeds limit")]
    TooLarge(u32),
    #[error("{kind:?} payload too short: {len} bytes")]
    Short { kind: MessageType, len: usize },
    #[error("invalid JSON in {kind:?}: {source}")]
    Json {
        kind: MessageType,
        source: serde_json::Error,
    },
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub kind: MessageType,
    pub len: u32,
}

impl Header {
    pub fn parse(b: &[u8; HEADER_LEN]) -> Result<Self> {
        let magic = u32_at(b, 0);
        if magic != MAGIC {
            return Err(Error::BadMagic(magic));
        }
        let len = u32_at(b, 4);
        let kind = u32_at(b, 8);
        let check = u32_at(b, 12);
        if check != !kind {
            return Err(Error::BadCheck { kind, check });
        }
        if len > MAX_PAYLOAD {
            return Err(Error::TooLarge(len));
        }
        Ok(Self {
            kind: MessageType::from(kind),
            len,
        })
    }

    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let kind = u32::from(self.kind);
        let mut b = [0u8; HEADER_LEN];
        b[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        b[4..8].copy_from_slice(&self.len.to_le_bytes());
        b[8..12].copy_from_slice(&kind.to_le_bytes());
        b[12..16].copy_from_slice(&(!kind).to_le_bytes());
        b
    }
}

pub(crate) fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

pub(crate) fn f32_at(b: &[u8], off: usize) -> f32 {
    f32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_roundtrip() {
        let h = Header {
            kind: MessageType::VideoData,
            len: 1234,
        };
        let b = h.encode();
        assert_eq!(&b[..4], &[0xAA, 0x55, 0xAA, 0x55]);
        assert_eq!(Header::parse(&b).unwrap(), h);
    }

    #[test]
    fn header_rejects_bad_check() {
        let mut b = Header {
            kind: MessageType::Command,
            len: 4,
        }
        .encode();
        b[12] ^= 1;
        assert!(matches!(Header::parse(&b), Err(Error::BadCheck { .. })));
    }

    #[test]
    fn header_rejects_bad_magic() {
        let mut b = Header {
            kind: MessageType::Command,
            len: 4,
        }
        .encode();
        b[0] = 0;
        assert!(matches!(Header::parse(&b), Err(Error::BadMagic(_))));
    }
}
