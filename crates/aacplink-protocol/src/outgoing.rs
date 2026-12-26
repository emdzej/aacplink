//! Messages sent by the host to the adapter.

use crate::{Command, HEADER_LEN, Header, MessageType};

/// Files the adapter firmware reads its settings from (written with `SendFile`).
pub mod files {
    pub const DPI: &str = "/tmp/screen_dpi";
    pub const NIGHT_MODE: &str = "/tmp/night_mode";
    pub const HAND_DRIVE_MODE: &str = "/tmp/hand_drive_mode";
    pub const CHARGE_MODE: &str = "/tmp/charge_mode";
    pub const BOX_NAME: &str = "/etc/box_name";
    pub const OEM_ICON: &str = "/etc/oem_icon.png";
    pub const AIRPLAY_CONFIG: &str = "/etc/airplay.conf";
    pub const ICON_120: &str = "/etc/icon_120x120.png";
    pub const ICON_180: &str = "/etc/icon_180x180.png";
    pub const ICON_256: &str = "/etc/icon_256x256.png";
    pub const ANDROID_WORK_MODE: &str = "/etc/android_work_mode";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandDrive {
    Left = 0,
    Right = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiBand {
    Ghz24,
    Ghz5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicSource {
    /// Host captures audio and sends it as `AudioData`.
    Host,
    /// The adapter's built-in microphone.
    Adapter,
}

/// Parameters of a session, sent at start-up.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub dpi: u32,
    pub format: u32,
    pub ibox_version: u32,
    pub phone_work_mode: u32,
    pub packet_max: u32,
    /// Shown on the phone as the car's name (max 16 ASCII chars).
    pub box_name: String,
    pub night_mode: bool,
    pub hand: HandDrive,
    pub media_delay_ms: u32,
    /// `true`: phone audio goes over Bluetooth to the car, not through us.
    pub audio_transfer: bool,
    pub wifi: WifiBand,
    pub mic: MicSource,
    /// `Some(true)` for Android phones: must be sent on every connection or Android Auto
    /// pairing fails. It starts the adapter's AA link daemon, so leave it off for iPhones.
    pub android_work_mode: Option<bool>,
    /// Clear the adapter's remembered phone so it advertises to new ones.
    pub forget_paired_phone: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            fps: 30,
            dpi: 160,
            format: 5,
            ibox_version: 2,
            phone_work_mode: 2,
            packet_max: 49_152,
            box_name: "aacplink".into(),
            night_mode: false,
            hand: HandDrive::Left,
            media_delay_ms: 300,
            audio_transfer: false,
            wifi: WifiBand::Ghz5,
            mic: MicSource::Host,
            android_work_mode: None,
            forget_paired_phone: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchAction {
    Down = 14,
    Move = 15,
    Up = 16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiTouchAction {
    Up = 0,
    Down = 1,
    Move = 2,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchPoint {
    /// Normalised 0.0..=1.0.
    pub x: f32,
    pub y: f32,
    pub action: MultiTouchAction,
    pub id: u32,
}

/// A host → adapter message.
#[derive(Debug, Clone)]
pub enum Outgoing {
    Open(SessionConfig),
    Command(Command),
    /// Single touch, coordinates normalised to 0.0..=1.0.
    Touch {
        action: TouchAction,
        x: f32,
        y: f32,
    },
    MultiTouch(Vec<TouchPoint>),
    /// Microphone audio: 16 kHz mono S16LE.
    Microphone(Vec<i16>),
    SendFile {
        path: String,
        content: Vec<u8>,
    },
    BoxSettings(serde_json::Value),
    HeartBeat,
    /// Ends the phone session; the adapter stays open and the phone may reconnect.
    DisconnectPhone,
    /// Disconnects the phone and closes the adapter; `Open` must be sent again.
    CloseDongle,
    /// Make the adapter forget its remembered phone.
    ForgetBluetoothAddr,
}

impl Outgoing {
    pub fn file_u32(path: &str, v: u32) -> Self {
        Self::SendFile {
            path: path.into(),
            content: v.to_le_bytes().to_vec(),
        }
    }

    pub fn file_bool(path: &str, v: bool) -> Self {
        Self::file_u32(path, v as u32)
    }

    pub fn file_str(path: &str, v: &str) -> Self {
        Self::SendFile {
            path: path.into(),
            content: v.as_bytes().to_vec(),
        }
    }

    pub fn kind(&self) -> MessageType {
        match self {
            Self::Open(_) => MessageType::Open,
            Self::Command(_) => MessageType::Command,
            Self::Touch { .. } => MessageType::Touch,
            Self::MultiTouch(_) => MessageType::MultiTouch,
            Self::Microphone(_) => MessageType::AudioData,
            Self::SendFile { .. } => MessageType::SendFile,
            Self::BoxSettings(_) => MessageType::BoxSettings,
            Self::HeartBeat => MessageType::HeartBeat,
            Self::DisconnectPhone => MessageType::DisconnectPhone,
            Self::CloseDongle => MessageType::CloseDongle,
            Self::ForgetBluetoothAddr => MessageType::ForgetBluetoothAddr,
        }
    }

    fn payload(&self) -> Vec<u8> {
        let mut p = Vec::new();
        let mut put = |v: u32| p.extend_from_slice(&v.to_le_bytes());
        match self {
            Self::Open(c) => {
                for v in [
                    c.width,
                    c.height,
                    c.fps,
                    c.format,
                    c.packet_max,
                    c.ibox_version,
                    c.phone_work_mode,
                ] {
                    put(v);
                }
            }
            Self::Command(c) => put(u32::from(*c)),
            Self::Touch { action, x, y } => {
                put(*action as u32);
                put((x.clamp(0.0, 1.0) * 10_000.0) as u32);
                put((y.clamp(0.0, 1.0) * 10_000.0) as u32);
                put(0);
            }
            Self::MultiTouch(points) => {
                for t in points {
                    p.extend_from_slice(&t.x.clamp(0.0, 1.0).to_le_bytes());
                    p.extend_from_slice(&t.y.clamp(0.0, 1.0).to_le_bytes());
                    p.extend_from_slice(&(t.action as u32).to_le_bytes());
                    p.extend_from_slice(&t.id.to_le_bytes());
                }
            }
            Self::Microphone(samples) => {
                put(5); // decode type: 16 kHz mono
                p.extend_from_slice(&0f32.to_le_bytes());
                p.extend_from_slice(&3u32.to_le_bytes()); // audio type: voice
                for s in samples {
                    p.extend_from_slice(&s.to_le_bytes());
                }
            }
            Self::SendFile { path, content } => {
                let name_len = path.len() as u32 + 1;
                p.extend_from_slice(&name_len.to_le_bytes());
                p.extend_from_slice(path.as_bytes());
                p.push(0);
                p.extend_from_slice(&(content.len() as u32).to_le_bytes());
                p.extend_from_slice(content);
            }
            Self::BoxSettings(v) => p = serde_json::to_vec(v).expect("JSON value serialises"),
            Self::HeartBeat
            | Self::DisconnectPhone
            | Self::CloseDongle
            | Self::ForgetBluetoothAddr => {}
        }
        p
    }

    /// Header + payload, ready for a bulk OUT transfer.
    pub fn encode(&self) -> Vec<u8> {
        let payload = self.payload();
        let header = Header {
            kind: self.kind(),
            len: payload.len() as u32,
        };
        let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
        out.extend_from_slice(&header.encode());
        out.extend_from_slice(&payload);
        out
    }
}

/// The messages that bring an adapter from "opened" to "waiting for a phone".
/// `now_ms` is the host's wall clock (the adapter syncs its time to it).
pub fn startup_sequence(c: &SessionConfig, now_ms: u64) -> Vec<Outgoing> {
    let mut name = c.box_name.clone();
    name.truncate(16);
    let mut v = vec![
        Outgoing::file_u32(files::DPI, c.dpi),
        Outgoing::Open(c.clone()),
        Outgoing::file_bool(files::NIGHT_MODE, c.night_mode),
        Outgoing::file_u32(files::HAND_DRIVE_MODE, c.hand as u32),
        Outgoing::file_bool(files::CHARGE_MODE, true),
        Outgoing::file_str(files::BOX_NAME, &name),
        Outgoing::BoxSettings(serde_json::json!({
            "mediaDelay": c.media_delay_ms,
            "syncTime": now_ms,
            "androidAutoSizeW": c.width,
            "androidAutoSizeH": c.height,
        })),
        Outgoing::Command(Command::WifiEnable),
        Outgoing::Command(match c.wifi {
            WifiBand::Ghz5 => Command::Wifi5g,
            WifiBand::Ghz24 => Command::Wifi24g,
        }),
        Outgoing::Command(match c.mic {
            MicSource::Host => Command::Mic,
            MicSource::Adapter => Command::BoxMic,
        }),
        Outgoing::Command(if c.audio_transfer {
            Command::AudioTransferOn
        } else {
            Command::AudioTransferOff
        }),
    ];
    if let Some(m) = c.android_work_mode {
        v.push(Outgoing::file_bool(files::ANDROID_WORK_MODE, m));
    }
    if c.forget_paired_phone {
        v.push(Outgoing::ForgetBluetoothAddr);
        v.push(Outgoing::Command(Command::WifiPair));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HEADER_LEN, Header};

    #[test]
    fn command_encoding() {
        let b = Outgoing::Command(Command::Frame).encode();
        let h = Header::parse(b[..HEADER_LEN].try_into().unwrap()).unwrap();
        assert_eq!(h.kind, MessageType::Command);
        assert_eq!(h.len, 4);
        assert_eq!(&b[HEADER_LEN..], &12u32.to_le_bytes());
    }

    #[test]
    fn send_file_layout() {
        let b = Outgoing::file_u32(files::DPI, 160).encode();
        let p = &b[HEADER_LEN..];
        assert_eq!(&p[0..4], &16u32.to_le_bytes()); // "/tmp/screen_dpi\0"
        assert_eq!(&p[4..19], b"/tmp/screen_dpi");
        assert_eq!(p[19], 0);
        assert_eq!(&p[20..24], &4u32.to_le_bytes());
        assert_eq!(&p[24..28], &160u32.to_le_bytes());
    }

    #[test]
    fn touch_is_scaled_to_10k() {
        let b = Outgoing::Touch {
            action: TouchAction::Down,
            x: 0.5,
            y: 2.0,
        }
        .encode();
        let p = &b[HEADER_LEN..];
        assert_eq!(&p[0..4], &14u32.to_le_bytes());
        assert_eq!(&p[4..8], &5000u32.to_le_bytes());
        assert_eq!(&p[8..12], &10_000u32.to_le_bytes());
    }

    #[test]
    fn heartbeat_is_header_only() {
        assert_eq!(Outgoing::HeartBeat.encode().len(), HEADER_LEN);
    }
}
