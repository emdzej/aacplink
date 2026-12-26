//! The head-unit side of an Android Auto session, without any I/O: feed it the bytes the
//! phone sent with [`HeadUnit::receive`], send what [`HeadUnit::take_outgoing`] returns,
//! and act on [`HeadUnit::events`].

use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

use prost::Message as _;
use tracing::{debug, info, warn};

use crate::{
    Error, Result,
    frame::{FrameReader, Message, Reassembler, encode_message},
    proto::{self, *},
    tls::{Identity, Tls},
};

/// Channel ids we assign to our services (channel == service id).
pub mod ch {
    pub const CONTROL: u8 = 0;
    pub const SENSOR: u8 = 1;
    pub const VIDEO: u8 = 3;
    pub const MEDIA_AUDIO: u8 = 4;
    pub const GUIDANCE_AUDIO: u8 = 5;
    pub const SYSTEM_AUDIO: u8 = 6;
    pub const INPUT: u8 = 8;
    pub const MICROPHONE: u8 = 9;
}

const VERSION: (u16, u16) = (1, 6);
const PING_EVERY: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone)]
pub struct HeadUnitConfig {
    /// Requested video height; the phone renders 800x480, 1280x720 or 1920x1080.
    pub video_height: u32,
    pub fps60: bool,
    pub dpi: u32,
    /// Shown on the phone.
    pub name: String,
    pub night: bool,
    pub identity: Identity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioStream {
    Media,
    Guidance,
    System,
}

impl AudioStream {
    fn of_channel(c: u8) -> Option<Self> {
        match c {
            ch::MEDIA_AUDIO => Some(Self::Media),
            ch::GUIDANCE_AUDIO => Some(Self::Guidance),
            ch::SYSTEM_AUDIO => Some(Self::System),
            _ => None,
        }
    }

    /// (sample rate, channels) we announce for the stream.
    pub fn format(self) -> (u32, u16) {
        match self {
            Self::Media => (48_000, 2),
            Self::Guidance | Self::System => (16_000, 1),
        }
    }
}

#[derive(Debug)]
pub enum Event {
    /// Version agreed and TLS up.
    Authenticated,
    /// The phone finished service discovery.
    Connected {
        phone: Option<String>,
    },
    /// Annex-B H.264 (codec config or a frame).
    Video(Vec<u8>),
    /// Interleaved S16 PCM in `stream.format()`.
    Audio {
        stream: AudioStream,
        pcm: Vec<i16>,
    },
    AudioStopped(AudioStream),
    /// The phone wants (true) or no longer wants (false) the microphone.
    Microphone(bool),
    /// The phone ended the session.
    ByeBye,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Init,
    Version,
    Handshake,
    Running,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touch {
    Down,
    Move,
    Up,
}

pub struct HeadUnit {
    cfg: HeadUnitConfig,
    video: (i32, u32, u32),
    state: State,
    tls: Tls,
    reader: FrameReader,
    asm: Reassembler,
    out: Vec<u8>,
    events: VecDeque<Event>,
    sessions: HashMap<u8, i32>,
    mic_session: Option<i32>,
    next_ping: Option<Instant>,
    epoch: Instant,
}

impl HeadUnit {
    pub fn new(cfg: HeadUnitConfig) -> Result<Self> {
        let tls = Tls::new(&cfg.identity)?;
        let video = proto::resolution::for_height(cfg.video_height);
        Ok(Self {
            cfg,
            video,
            state: State::Init,
            tls,
            reader: FrameReader::default(),
            asm: Reassembler::default(),
            out: Vec::new(),
            events: VecDeque::new(),
            sessions: HashMap::new(),
            mic_session: None,
            next_ping: None,
            epoch: Instant::now(),
        })
    }

    /// Video size the phone will send.
    pub fn video_size(&self) -> (u32, u32) {
        (self.video.1, self.video.2)
    }

    /// Begin the session (send the version request).
    pub fn start(&mut self) {
        let mut b = Vec::new();
        b.extend_from_slice(&VERSION.0.to_be_bytes());
        b.extend_from_slice(&VERSION.1.to_be_bytes());
        self.send_plain(id::VERSION_REQUEST, &b);
        self.state = State::Version;
    }

    pub fn take_outgoing(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    pub fn events(&mut self) -> impl Iterator<Item = Event> + '_ {
        self.events.drain(..)
    }

    /// Call regularly (e.g. every 100 ms): keeps the session alive.
    pub fn tick(&mut self, now: Instant) {
        if self.state != State::Running {
            return;
        }
        match self.next_ping {
            Some(t) if now < t => {}
            _ => {
                let ts = self.micros() as i64;
                self.send(
                    ch::CONTROL,
                    false,
                    id::PING_REQUEST,
                    &PingRequest { timestamp: ts },
                );
                self.next_ping = Some(now + PING_EVERY);
            }
        }
    }

    pub fn receive(&mut self, data: &[u8]) -> Result<()> {
        self.reader.push(data);
        while let Some(f) = self.reader.next_frame() {
            let plain = if f.header.encrypted() {
                self.tls.feed(&f.payload)?
            } else {
                f.payload
            };
            if let Some(m) = self.asm.push(&f.header, plain) {
                self.handle(m)?;
            }
        }
        Ok(())
    }

    // ---- input from the car ----

    /// `x`, `y` normalised to 0..=1 over the video picture.
    pub fn touch(&mut self, action: Touch, x: f32, y: f32) {
        let (w, h) = self.video_size();
        let report = InputReport {
            timestamp: self.micros(),
            touch_event: Some(TouchEvent {
                pointer_data: vec![Pointer {
                    x: (x.clamp(0.0, 1.0) * (w - 1) as f32) as u32,
                    y: (y.clamp(0.0, 1.0) * (h - 1) as f32) as u32,
                    pointer_id: 0,
                }],
                action_index: Some(0),
                action: Some(match action {
                    Touch::Down => pointer_action::DOWN,
                    Touch::Move => pointer_action::MOVED,
                    Touch::Up => pointer_action::UP,
                }),
            }),
            key_event: None,
            relative_event: None,
        };
        self.send_running(ch::INPUT, id::INPUT_REPORT, &report);
    }

    /// An Android key code (see `proto::keycode`), pressed and released.
    pub fn key(&mut self, keycode: i32) {
        for down in [true, false] {
            let report = InputReport {
                timestamp: self.micros(),
                touch_event: None,
                key_event: Some(KeyEvent {
                    keys: vec![Key {
                        keycode: keycode as u32,
                        down,
                        metastate: 0,
                        longpress: Some(false),
                    }],
                }),
                relative_event: None,
            };
            self.send_running(ch::INPUT, id::INPUT_REPORT, &report);
        }
    }

    /// Rotary knob: negative = counter-clockwise.
    pub fn rotate(&mut self, delta: i32) {
        let report = InputReport {
            timestamp: self.micros(),
            touch_event: None,
            key_event: None,
            relative_event: Some(RelativeEvent {
                data: vec![RelativeInput {
                    keycode: keycode::ROTARY_CONTROLLER as u32,
                    delta,
                }],
            }),
        };
        self.send_running(ch::INPUT, id::INPUT_REPORT, &report);
    }

    pub fn set_night(&mut self, night: bool) {
        self.cfg.night = night;
        if self.state == State::Running {
            self.send_sensor(sensor_type::NIGHT_MODE);
        }
    }

    /// 16 kHz mono microphone samples.
    pub fn microphone(&mut self, pcm: &[i16]) {
        if self.mic_session.is_none() || self.state != State::Running {
            return;
        }
        let mut b = Vec::with_capacity(8 + pcm.len() * 2);
        b.extend_from_slice(&self.micros().to_be_bytes());
        for s in pcm {
            b.extend_from_slice(&s.to_le_bytes());
        }
        self.send_raw(ch::MICROPHONE, false, id::MEDIA_DATA, &b);
    }

    /// Tell the phone we are going away.
    pub fn bye(&mut self) {
        self.send_running(
            ch::CONTROL,
            id::BYEBYE_REQUEST,
            &ByeByeRequest { reason: 1 },
        );
    }

    // ---- internals ----

    fn micros(&self) -> u64 {
        self.epoch.elapsed().as_micros() as u64
    }

    fn send_plain(&mut self, id: u16, body: &[u8]) {
        let wire = encode_message(ch::CONTROL, false, false, id, body, |c| c.to_vec());
        self.out.extend_from_slice(&wire);
    }

    fn send_raw(&mut self, channel: u8, control: bool, id: u16, body: &[u8]) {
        let tls = &mut self.tls;
        let wire = encode_message(channel, control, true, id, body, |c| tls.encrypt(c));
        self.out.extend_from_slice(&wire);
    }

    fn send(&mut self, channel: u8, control: bool, id: u16, m: &impl prost::Message) {
        self.send_raw(channel, control, id, &m.encode_to_vec());
    }

    fn send_running(&mut self, channel: u8, id: u16, m: &impl prost::Message) {
        if self.state == State::Running {
            self.send(channel, false, id, m);
        }
    }

    fn flush_handshake(&mut self) {
        let hs = self.tls.take_outgoing();
        if !hs.is_empty() {
            self.send_plain(id::ENCAPSULATED_SSL, &hs);
        }
    }

    fn handle(&mut self, m: Message) -> Result<()> {
        match self.state {
            State::Init => Err(Error::Protocol("data before start()".into())),
            State::Version => {
                if m.channel != ch::CONTROL || m.id != id::VERSION_RESPONSE || m.body.len() < 6 {
                    return Err(Error::Protocol(format!(
                        "expected version response, got {}",
                        m.id
                    )));
                }
                let major = u16::from_be_bytes([m.body[0], m.body[1]]);
                let minor = u16::from_be_bytes([m.body[2], m.body[3]]);
                let status = u16::from_be_bytes([m.body[4], m.body[5]]);
                info!("phone protocol {major}.{minor}, status {status}");
                if status != 0 {
                    return Err(Error::Protocol(
                        "phone rejected our protocol version".into(),
                    ));
                }
                self.state = State::Handshake;
                self.flush_handshake();
                Ok(())
            }
            State::Handshake => {
                if m.id != id::ENCAPSULATED_SSL {
                    return Err(Error::Protocol(format!(
                        "expected TLS handshake, got {}",
                        m.id
                    )));
                }
                self.tls.feed(&m.body)?;
                self.flush_handshake();
                if !self.tls.is_handshaking() {
                    info!("TLS established");
                    self.send_plain(
                        id::AUTH_COMPLETE,
                        &AuthResponse { status: 0 }.encode_to_vec(),
                    );
                    self.state = State::Running;
                    self.events.push_back(Event::Authenticated);
                }
                Ok(())
            }
            State::Running => self.handle_running(m),
        }
    }

    fn handle_running(&mut self, m: Message) -> Result<()> {
        let c = m.channel;
        // Channel open arrives on the service channel with the CONTROL flag.
        if m.control && m.id == id::CHANNEL_OPEN_REQUEST {
            let req = ChannelOpenRequest::decode(m.body.as_slice())?;
            debug!("open channel {c} (service {})", req.service_id);
            self.send(
                c,
                true,
                id::CHANNEL_OPEN_RESPONSE,
                &StatusResponse { status: 0 },
            );
            return Ok(());
        }
        match c {
            ch::CONTROL => self.handle_control(m),
            ch::SENSOR => {
                if m.id == id::SENSOR_REQUEST {
                    let r = SensorRequest::decode(m.body.as_slice())?;
                    self.send(c, false, id::SENSOR_RESPONSE, &StatusResponse { status: 0 });
                    self.send_sensor(r.sensor_type);
                }
                Ok(())
            }
            ch::INPUT => {
                if m.id == id::KEY_BINDING_REQUEST {
                    self.send(
                        c,
                        false,
                        id::KEY_BINDING_RESPONSE,
                        &StatusResponse { status: 0 },
                    );
                }
                Ok(())
            }
            ch::MICROPHONE => {
                match m.id {
                    id::MICROPHONE_REQUEST => {
                        let r = MicrophoneRequest::decode(m.body.as_slice())?;
                        let session = if r.open { 1 } else { 0 };
                        self.mic_session = r.open.then_some(session);
                        self.send(
                            c,
                            false,
                            id::MICROPHONE_RESPONSE,
                            &MicrophoneResponse {
                                status: 0,
                                session_id: Some(session),
                            },
                        );
                        self.events.push_back(Event::Microphone(r.open));
                    }
                    id::MEDIA_SETUP => self.media_config(c),
                    id::MEDIA_ACK => {}
                    other => debug!("mic message {other:#x}"),
                }
                Ok(())
            }
            ch::VIDEO | ch::MEDIA_AUDIO | ch::GUIDANCE_AUDIO | ch::SYSTEM_AUDIO => {
                self.handle_media(m)
            }
            other => {
                debug!("message {:#x} on unknown channel {other}", m.id);
                Ok(())
            }
        }
    }

    fn handle_control(&mut self, m: Message) -> Result<()> {
        match m.id {
            id::SERVICE_DISCOVERY_REQUEST => {
                let req = ServiceDiscoveryRequest::decode(m.body.as_slice())?;
                info!("service discovery from {:?}", req.device_name);
                let resp = self.service_discovery();
                self.send(ch::CONTROL, false, id::SERVICE_DISCOVERY_RESPONSE, &resp);
                self.events.push_back(Event::Connected {
                    phone: req.device_name,
                });
            }
            id::PING_REQUEST => {
                let p = PingRequest::decode(m.body.as_slice())?;
                self.send(ch::CONTROL, false, id::PING_RESPONSE, &p);
            }
            id::PING_RESPONSE => {}
            id::AUDIO_FOCUS_REQUEST => {
                let r = AudioFocusRequest::decode(m.body.as_slice())?;
                let state = match r.audio_focus_type {
                    audio_focus::GAIN => audio_focus::STATE_GAIN,
                    audio_focus::GAIN_TRANSIENT | audio_focus::GAIN_TRANSIENT_MAY_DUCK => {
                        audio_focus::STATE_GAIN_TRANSIENT
                    }
                    _ => audio_focus::STATE_LOSS,
                };
                self.send(
                    ch::CONTROL,
                    false,
                    id::AUDIO_FOCUS_NOTIFICATION,
                    &AudioFocusNotification { focus_state: state },
                );
            }
            id::NAV_FOCUS_REQUEST => {
                self.send(
                    ch::CONTROL,
                    false,
                    id::NAV_FOCUS_NOTIFICATION,
                    &NavFocusNotification { focus_type: 2 },
                );
            }
            id::BYEBYE_REQUEST => {
                self.send(ch::CONTROL, false, id::BYEBYE_RESPONSE, &Empty {});
                self.events.push_back(Event::ByeBye);
            }
            id::BYEBYE_RESPONSE => self.events.push_back(Event::ByeBye),
            id::VOICE_SESSION_NOTIFICATION | id::CHANNEL_CLOSE_NOTIFICATION => {}
            other => debug!("control message {other:#x} ({} bytes)", m.body.len()),
        }
        Ok(())
    }

    fn media_config(&mut self, c: u8) {
        self.send(
            c,
            false,
            id::MEDIA_CONFIG,
            &MediaConfig {
                status: 2, // ready
                max_unacked: Some(1),
                configuration_indices: vec![0],
            },
        );
    }

    fn handle_media(&mut self, m: Message) -> Result<()> {
        let c = m.channel;
        match m.id {
            id::MEDIA_SETUP => {
                let s = MediaSetup::decode(m.body.as_slice())?;
                debug!("media setup on {c}: codec {}", s.codec);
                self.media_config(c);
                if c == ch::VIDEO {
                    self.video_focus();
                }
            }
            id::MEDIA_START => {
                let s = MediaStart::decode(m.body.as_slice())?;
                self.sessions.insert(c, s.session_id);
            }
            id::MEDIA_STOP => {
                if let Some(s) = AudioStream::of_channel(c) {
                    self.events.push_back(Event::AudioStopped(s));
                }
            }
            id::VIDEO_FOCUS_REQUEST => self.video_focus(),
            id::MEDIA_DATA | id::MEDIA_CODEC_CONFIG => {
                // Data carries an 8-byte timestamp; codec config does not.
                let payload = if m.id == id::MEDIA_DATA && m.body.len() >= 8 {
                    &m.body[8..]
                } else {
                    &m.body[..]
                };
                if c == ch::VIDEO {
                    self.events.push_back(Event::Video(payload.to_vec()));
                } else if let Some(stream) = AudioStream::of_channel(c)
                    && m.id == id::MEDIA_DATA
                {
                    let pcm = payload
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| i16::from_le_bytes(*b))
                        .collect();
                    self.events.push_back(Event::Audio { stream, pcm });
                }
                let session = self.sessions.get(&c).copied().unwrap_or(0);
                self.send(
                    c,
                    false,
                    id::MEDIA_ACK,
                    &MediaAck {
                        session_id: session,
                        ack: Some(1),
                    },
                );
            }
            other => warn!("media message {other:#x} on channel {c}"),
        }
        Ok(())
    }

    fn video_focus(&mut self) {
        self.send(
            ch::VIDEO,
            false,
            id::VIDEO_FOCUS_NOTIFICATION,
            &VideoFocusNotification {
                focus: Some(video_focus::PROJECTED),
                unsolicited: Some(false),
            },
        );
    }

    fn send_sensor(&mut self, sensor: i32) {
        let batch = match sensor {
            sensor_type::DRIVING_STATUS => SensorBatch {
                night_mode_data: vec![],
                driving_status_data: vec![DrivingStatusData { status: 0 }],
            },
            sensor_type::NIGHT_MODE => SensorBatch {
                night_mode_data: vec![NightModeData {
                    night_mode: Some(self.cfg.night),
                }],
                driving_status_data: vec![],
            },
            _ => return,
        };
        self.send(ch::SENSOR, false, id::SENSOR_BATCH, &batch);
    }

    fn service_discovery(&self) -> ServiceDiscoveryResponse {
        let (res, w, h) = self.video;
        let audio = |c: u8, t: i32, s: AudioStream| {
            let (rate, chans) = s.format();
            Service {
                id: c as i32,
                media_sink: Some(MediaSinkService {
                    available_type: Some(codec::AUDIO_PCM),
                    audio_type: Some(t),
                    audio_configs: vec![AudioConfiguration {
                        sampling_rate: rate,
                        number_of_bits: 16,
                        number_of_channels: chans as u32,
                    }],
                    video_configs: vec![],
                    available_while_in_call: Some(true),
                }),
                ..empty_service(c)
            }
        };
        let services = vec![
            Service {
                sensor_source: Some(SensorSourceService {
                    sensors: vec![
                        Sensor {
                            sensor_type: sensor_type::DRIVING_STATUS,
                        },
                        Sensor {
                            sensor_type: sensor_type::NIGHT_MODE,
                        },
                    ],
                }),
                ..empty_service(ch::SENSOR)
            },
            Service {
                media_sink: Some(MediaSinkService {
                    available_type: Some(codec::VIDEO_H264_BP),
                    audio_type: None,
                    audio_configs: vec![],
                    video_configs: vec![VideoConfiguration {
                        codec_resolution: Some(res),
                        frame_rate: Some(if self.cfg.fps60 { 1 } else { 2 }),
                        width_margin: Some(0),
                        height_margin: Some(0),
                        density: Some(self.cfg.dpi),
                        video_codec_type: Some(codec::VIDEO_H264_BP),
                    }],
                    available_while_in_call: Some(true),
                }),
                ..empty_service(ch::VIDEO)
            },
            audio(ch::MEDIA_AUDIO, audio_stream::MEDIA, AudioStream::Media),
            audio(
                ch::GUIDANCE_AUDIO,
                audio_stream::GUIDANCE,
                AudioStream::Guidance,
            ),
            audio(ch::SYSTEM_AUDIO, audio_stream::SYSTEM, AudioStream::System),
            Service {
                input_source: Some(InputSourceService {
                    keycodes_supported: vec![
                        keycode::HOME,
                        keycode::BACK,
                        keycode::CALL,
                        keycode::ENDCALL,
                        keycode::DPAD_UP,
                        keycode::DPAD_DOWN,
                        keycode::DPAD_LEFT,
                        keycode::DPAD_RIGHT,
                        keycode::DPAD_CENTER,
                        keycode::ENTER,
                        keycode::MEDIA_PLAY_PAUSE,
                        keycode::MEDIA_PLAY,
                        keycode::MEDIA_PAUSE,
                        keycode::MEDIA_NEXT,
                        keycode::MEDIA_PREVIOUS,
                        keycode::SEARCH,
                        keycode::ROTARY_CONTROLLER,
                    ],
                    touchscreen: vec![TouchScreen {
                        width: w as i32,
                        height: h as i32,
                        touch_type: Some(1),
                    }],
                }),
                ..empty_service(ch::INPUT)
            },
            Service {
                media_source: Some(MediaSourceService {
                    available_type: Some(codec::AUDIO_PCM),
                    audio_config: Some(AudioConfiguration {
                        sampling_rate: 16_000,
                        number_of_bits: 16,
                        number_of_channels: 1,
                    }),
                    available_while_in_call: Some(true),
                }),
                ..empty_service(ch::MICROPHONE)
            },
        ];
        let name = self.cfg.name.clone();
        let s = |v: &str| Some(v.to_owned());
        ServiceDiscoveryResponse {
            services,
            make: s("aacplink"),
            model: s(&name),
            year: s("2026"),
            vehicle_id: s("aacplink-0001"),
            driver_position: Some(0),
            head_unit_make: s("aacplink"),
            head_unit_model: s(&name),
            head_unit_software_build: s("1"),
            head_unit_software_version: s(env!("CARGO_PKG_VERSION")),
            can_play_native_media_during_vr: Some(false),
            display_name: s(&name),
            headunit_info: Some(HeadUnitInfo {
                make: s("aacplink"),
                model: s(&name),
                year: s("2026"),
                vehicle_id: s("aacplink-0001"),
                head_unit_make: s("aacplink"),
                head_unit_model: s(&name),
                head_unit_software_build: s("1"),
                head_unit_software_version: s(env!("CARGO_PKG_VERSION")),
            }),
        }
    }
}

fn empty_service(c: u8) -> Service {
    Service {
        id: c as i32,
        sensor_source: None,
        media_sink: None,
        input_source: None,
        media_source: None,
    }
}
