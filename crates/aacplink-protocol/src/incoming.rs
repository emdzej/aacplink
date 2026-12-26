//! Messages sent by the adapter to the host.

use crate::{
    AudioCommand, AudioFormat, Command, Error, Header, MessageType, PhoneType, Result, f32_at,
    u32_at,
};

/// Reply to `Open`: the session parameters the adapter accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenInfo {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub format: u32,
    pub packet_max: u32,
    pub ibox_version: u32,
    pub phone_work_mode: u32,
}

/// One H.264 access unit (Annex-B, start codes included).
#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub flags: u32,
    payload: Vec<u8>,
}

impl VideoFrame {
    pub const HEADER: usize = 20;

    /// The Annex-B H.264 bytes.
    pub fn data(&self) -> &[u8] {
        &self.payload[Self::HEADER..]
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AudioBody {
    Command(AudioCommand),
    /// Volume ramp ("ducking") duration, in seconds.
    VolumeDuration(f32),
    /// Interleaved S16LE samples in `AudioPacket::format`.
    Pcm(Vec<i16>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AudioPacket {
    pub decode_type: u32,
    pub volume: f32,
    /// Logical stream: 1 = media, 2 = navigation, 3 = voice/phone (observed values).
    pub audio_type: u32,
    pub body: AudioBody,
}

impl AudioPacket {
    pub fn format(&self) -> Option<AudioFormat> {
        AudioFormat::from_decode_type(self.decode_type)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BluetoothState {
    Connecting(String),
    Connected(String),
    Disconnected,
    /// Discoverable, waiting for a new phone.
    Listening,
    Pin(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum MediaInfo {
    /// Now-playing metadata (`MediaSongName`, `MediaArtistName`, ...).
    Metadata(serde_json::Value),
    /// Album art, usually a JPEG.
    AlbumCover(Vec<u8>),
    Other {
        kind: u32,
        data: Vec<u8>,
    },
}

/// A decoded adapter → host message.
#[derive(Debug, Clone)]
pub enum Incoming {
    Open(OpenInfo),
    Plugged {
        phone: PhoneType,
        wifi: Option<u32>,
    },
    Unplugged,
    Phase(u32),
    Video(VideoFrame),
    Audio(AudioPacket),
    Command(Command),
    BluetoothAddress(String),
    BluetoothPin(String),
    BluetoothDeviceName(String),
    WifiDeviceName(String),
    BluetoothPairedList(String),
    HiCarLink(String),
    /// Bluetooth link state of the adapter (address where the adapter sends one).
    Bluetooth(BluetoothState),
    ManufacturerInfo {
        a: u32,
        b: u32,
    },
    SoftwareVersion(String),
    BoxSettings(serde_json::Value),
    Media(MediaInfo),
    Unknown {
        kind: MessageType,
        payload: Vec<u8>,
    },
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b)
        .trim_end_matches('\0')
        .trim()
        .to_owned()
}

fn need(kind: MessageType, b: &[u8], n: usize) -> Result<()> {
    if b.len() < n {
        Err(Error::Short { kind, len: b.len() })
    } else {
        Ok(())
    }
}

impl Incoming {
    /// Decode a payload whose header has already been parsed.
    pub fn decode(header: Header, payload: Vec<u8>) -> Result<Self> {
        use MessageType as T;
        let k = header.kind;
        let p = payload.as_slice();
        Ok(match k {
            // Sent with no payload while the adapter resets or closes.
            T::Open if p.is_empty() => Self::Unknown { kind: k, payload },
            T::Open => {
                need(k, p, 28)?;
                Self::Open(OpenInfo {
                    width: u32_at(p, 0),
                    height: u32_at(p, 4),
                    fps: u32_at(p, 8),
                    format: u32_at(p, 12),
                    packet_max: u32_at(p, 16),
                    ibox_version: u32_at(p, 20),
                    phone_work_mode: u32_at(p, 24),
                })
            }
            T::Plugged => {
                need(k, p, 4)?;
                Self::Plugged {
                    phone: PhoneType::from(u32_at(p, 0)),
                    wifi: (p.len() >= 8).then(|| u32_at(p, 4)),
                }
            }
            T::Unplugged => Self::Unplugged,
            T::Phase => {
                need(k, p, 4)?;
                Self::Phase(u32_at(p, 0))
            }
            T::VideoData => {
                need(k, p, VideoFrame::HEADER)?;
                Self::Video(VideoFrame {
                    width: u32_at(p, 0),
                    height: u32_at(p, 4),
                    flags: u32_at(p, 8),
                    payload,
                })
            }
            T::AudioData => {
                need(k, p, 12)?;
                let rest = &p[12..];
                let body = match rest.len() {
                    1 => AudioBody::Command(AudioCommand::from(rest[0] as u32)),
                    4 => AudioBody::VolumeDuration(f32_at(rest, 0)),
                    _ => AudioBody::Pcm(
                        rest.as_chunks::<2>()
                            .0
                            .iter()
                            .map(|c| i16::from_le_bytes(*c))
                            .collect(),
                    ),
                };
                Self::Audio(AudioPacket {
                    decode_type: u32_at(p, 0),
                    volume: f32_at(p, 4),
                    audio_type: u32_at(p, 8),
                    body,
                })
            }
            T::Command => {
                need(k, p, 4)?;
                Self::Command(Command::from(u32_at(p, 0)))
            }
            T::BluetoothAddress => Self::BluetoothAddress(text(p)),
            T::BluetoothPin => Self::BluetoothPin(text(p)),
            T::BluetoothDeviceName => Self::BluetoothDeviceName(text(p)),
            T::WifiDeviceName => Self::WifiDeviceName(text(p)),
            T::BluetoothPairedList => Self::BluetoothPairedList(text(p)),
            T::HiCarLink => Self::HiCarLink(text(p)),
            T::BluetoothConnectStart => Self::Bluetooth(BluetoothState::Connecting(text(p))),
            T::BluetoothConnected => Self::Bluetooth(BluetoothState::Connected(text(p))),
            T::BluetoothDisconnect => Self::Bluetooth(BluetoothState::Disconnected),
            T::BluetoothListen => Self::Bluetooth(BluetoothState::Listening),
            T::ConnectionPinCode => Self::Bluetooth(BluetoothState::Pin(text(p))),
            T::SoftwareVersion => Self::SoftwareVersion(text(p)),
            T::ManufacturerInfo => {
                need(k, p, 8)?;
                Self::ManufacturerInfo {
                    a: u32_at(p, 0),
                    b: u32_at(p, 4),
                }
            }
            T::BoxSettings => Self::BoxSettings(json(k, p)?),
            T::MediaData => {
                need(k, p, 4)?;
                let kind = u32_at(p, 0);
                Self::Media(match kind {
                    1 => MediaInfo::Metadata(json(k, &p[4..])?),
                    3 => MediaInfo::AlbumCover(p[4..].to_vec()),
                    _ => MediaInfo::Other {
                        kind,
                        data: p[4..].to_vec(),
                    },
                })
            }
            kind => Self::Unknown { kind, payload },
        })
    }
}

fn json(kind: MessageType, p: &[u8]) -> Result<serde_json::Value> {
    // Strings from the adapter are frequently NUL-terminated.
    let end = p.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    serde_json::from_slice(&p[..end]).map_err(|source| Error::Json { kind, source })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hdr(kind: MessageType, len: usize) -> Header {
        Header {
            kind,
            len: len as u32,
        }
    }

    #[test]
    fn decodes_video() {
        let mut p = Vec::new();
        for v in [800u32, 480, 0, 6, 0] {
            p.extend_from_slice(&v.to_le_bytes());
        }
        p.extend_from_slice(&[0, 0, 0, 1, 0x67]);
        let Incoming::Video(f) = Incoming::decode(hdr(MessageType::VideoData, p.len()), p).unwrap()
        else {
            panic!()
        };
        assert_eq!((f.width, f.height), (800, 480));
        assert_eq!(f.data(), &[0, 0, 0, 1, 0x67]);
    }

    #[test]
    fn decodes_audio_variants() {
        let base = |extra: &[u8]| {
            let mut p = Vec::new();
            p.extend_from_slice(&4u32.to_le_bytes());
            p.extend_from_slice(&0.5f32.to_le_bytes());
            p.extend_from_slice(&1u32.to_le_bytes());
            p.extend_from_slice(extra);
            Incoming::decode(hdr(MessageType::AudioData, p.len()), p).unwrap()
        };
        let Incoming::Audio(a) = base(&[10]) else {
            panic!()
        };
        assert_eq!(a.body, AudioBody::Command(AudioCommand::MediaStart));
        assert_eq!(a.format().unwrap().sample_rate, 48_000);

        let Incoming::Audio(a) = base(&[1, 0, 0xFF, 0xFF, 0, 0x80]) else {
            panic!()
        };
        assert_eq!(a.body, AudioBody::Pcm(vec![1, -1, i16::MIN]));
    }

    #[test]
    fn decodes_nul_terminated_json() {
        let p = b"{\"uuid\":\"x\"}\0".to_vec();
        let Incoming::BoxSettings(v) =
            Incoming::decode(hdr(MessageType::BoxSettings, p.len()), p).unwrap()
        else {
            panic!()
        };
        assert_eq!(v["uuid"], "x");
    }

    #[test]
    fn short_payload_is_error() {
        assert!(Incoming::decode(hdr(MessageType::Open, 3), vec![0; 3]).is_err());
    }
}
