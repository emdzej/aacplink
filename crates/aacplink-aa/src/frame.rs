//! Android Auto transport framing.
//!
//! ```text
//! u8   channel
//! u8   flags: bit0 FIRST, bit1 LAST, bit2 CONTROL (control message on a service channel),
//!             bit3 ENCRYPTED
//! u16  frame payload length (big-endian)
//! u32  total message length, only on a FIRST frame that is not also LAST
//! ...  payload (a TLS record when ENCRYPTED)
//! ```
//!
//! A message is `u16 message id (BE)` + body. Messages of 16 KiB or more are split into
//! FIRST / MIDDLE… / LAST frames, each encrypted on its own.

pub const FIRST: u8 = 0x01;
pub const LAST: u8 = 0x02;
pub const CONTROL: u8 = 0x04;
pub const ENCRYPTED: u8 = 0x08;

/// Largest plaintext carried in one frame.
pub const MAX_FRAME_PAYLOAD: usize = 0x4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub channel: u8,
    pub flags: u8,
    pub len: u16,
    /// Present on FIRST-but-not-LAST frames.
    pub total: Option<u32>,
}

impl FrameHeader {
    pub fn is_first(&self) -> bool {
        self.flags & FIRST != 0
    }
    pub fn is_last(&self) -> bool {
        self.flags & LAST != 0
    }
    pub fn encrypted(&self) -> bool {
        self.flags & ENCRYPTED != 0
    }
    pub fn control(&self) -> bool {
        self.flags & CONTROL != 0
    }

    fn header_len(flags: u8) -> usize {
        if flags & FIRST != 0 && flags & LAST == 0 {
            8
        } else {
            4
        }
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        out.push(self.channel);
        out.push(self.flags);
        out.extend_from_slice(&self.len.to_be_bytes());
        if Self::header_len(self.flags) == 8 {
            out.extend_from_slice(&self.total.unwrap_or(0).to_be_bytes());
        }
    }
}

/// One raw frame cut out of the byte stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFrame {
    pub header: FrameHeader,
    pub payload: Vec<u8>,
}

/// Cuts a byte stream (USB bulk transfers can split or merge frames) into frames.
#[derive(Default)]
pub struct FrameReader {
    buf: Vec<u8>,
}

impl FrameReader {
    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    pub fn next_frame(&mut self) -> Option<RawFrame> {
        if self.buf.len() < 4 {
            return None;
        }
        let flags = self.buf[1];
        let hl = FrameHeader::header_len(flags);
        if self.buf.len() < hl {
            return None;
        }
        let len = u16::from_be_bytes([self.buf[2], self.buf[3]]);
        if self.buf.len() < hl + len as usize {
            return None;
        }
        let total = (hl == 8).then(|| u32::from_be_bytes(self.buf[4..8].try_into().unwrap()));
        let payload = self.buf[hl..hl + len as usize].to_vec();
        let header = FrameHeader {
            channel: self.buf[0],
            flags,
            len,
            total,
        };
        self.buf.drain(..hl + len as usize);
        Some(RawFrame { header, payload })
    }
}

/// A complete, decrypted message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub channel: u8,
    /// Sent with the CONTROL flag (e.g. channel open on a service channel).
    pub control: bool,
    pub id: u16,
    pub body: Vec<u8>,
}

/// Collects decrypted frame payloads into messages, per channel.
#[derive(Default)]
pub struct Reassembler {
    partial: std::collections::HashMap<u8, Vec<u8>>,
}

impl Reassembler {
    /// `plain` is the frame payload after decryption.
    pub fn push(&mut self, h: &FrameHeader, plain: Vec<u8>) -> Option<Message> {
        let data = match (h.is_first(), h.is_last()) {
            (true, true) => plain,
            (true, false) => {
                let mut v = Vec::with_capacity(h.total.unwrap_or(0) as usize);
                v.extend_from_slice(&plain);
                self.partial.insert(h.channel, v);
                return None;
            }
            (false, last) => {
                let v = self.partial.get_mut(&h.channel)?;
                v.extend_from_slice(&plain);
                if !last {
                    return None;
                }
                self.partial.remove(&h.channel)?
            }
        };
        if data.len() < 2 {
            return None;
        }
        Some(Message {
            channel: h.channel,
            control: h.control(),
            id: u16::from_be_bytes([data[0], data[1]]),
            body: data[2..].to_vec(),
        })
    }
}

/// Split a message (id + body) into frame-sized plaintext chunks with their flags.
/// `encrypt` turns each chunk into its on-wire payload.
pub fn encode_message(
    channel: u8,
    control: bool,
    encrypted: bool,
    id: u16,
    body: &[u8],
    mut encrypt: impl FnMut(&[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let mut plain = Vec::with_capacity(2 + body.len());
    plain.extend_from_slice(&id.to_be_bytes());
    plain.extend_from_slice(body);
    let base = if control { CONTROL } else { 0 } | if encrypted { ENCRYPTED } else { 0 };
    let chunks: Vec<&[u8]> = plain.chunks(MAX_FRAME_PAYLOAD).collect();
    let n = chunks.len();
    let mut out = Vec::with_capacity(plain.len() + 64 * n);
    for (i, chunk) in chunks.into_iter().enumerate() {
        let mut flags = base;
        if i == 0 {
            flags |= FIRST;
        }
        if i == n - 1 {
            flags |= LAST;
        }
        let payload = if encrypted {
            encrypt(chunk)
        } else {
            chunk.to_vec()
        };
        FrameHeader {
            channel,
            flags,
            len: payload.len() as u16,
            total: Some(plain.len() as u32),
        }
        .write(&mut out);
        out.extend_from_slice(&payload);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(body_len: usize, split_at: usize) {
        let body: Vec<u8> = (0..body_len).map(|i| i as u8).collect();
        let wire = encode_message(3, true, false, 0x8001, &body, |c| c.to_vec());
        let mut r = FrameReader::default();
        let mut asm = Reassembler::default();
        let mut got = None;
        for part in [
            &wire[..split_at.min(wire.len())],
            &wire[split_at.min(wire.len())..],
        ] {
            r.push(part);
            while let Some(f) = r.next_frame() {
                if let Some(m) = asm.push(&f.header, f.payload) {
                    got = Some(m);
                }
            }
        }
        let m = got.expect("message");
        assert_eq!((m.channel, m.control, m.id), (3, true, 0x8001));
        assert_eq!(m.body, body);
    }

    #[test]
    fn single_frame() {
        roundtrip(10, 5);
    }

    #[test]
    fn multi_frame_split_anywhere() {
        roundtrip(50_000, 7);
        roundtrip(50_000, 16_390);
        roundtrip(MAX_FRAME_PAYLOAD - 2, 3); // exactly one full frame
    }

    #[test]
    fn first_frame_has_total() {
        let wire = encode_message(0, false, false, 1, &vec![0; 20_000], |c| c.to_vec());
        assert_eq!(wire[1], FIRST);
        assert_eq!(u32::from_be_bytes(wire[4..8].try_into().unwrap()), 20_002);
    }
}
