//! The subset of Android Auto protobuf messages a basic head unit needs (proto2).
//! Field numbers follow the public protocol as documented by the aasdk project.
//! Enums are carried as plain `i32` and named by the constants below.

#![allow(clippy::derive_partial_eq_without_eq)]

use prost::Message;

/// Message ids.
pub mod id {
    // Control channel.
    pub const VERSION_REQUEST: u16 = 1;
    pub const VERSION_RESPONSE: u16 = 2;
    pub const ENCAPSULATED_SSL: u16 = 3;
    pub const AUTH_COMPLETE: u16 = 4;
    pub const SERVICE_DISCOVERY_REQUEST: u16 = 5;
    pub const SERVICE_DISCOVERY_RESPONSE: u16 = 6;
    pub const CHANNEL_OPEN_REQUEST: u16 = 7;
    pub const CHANNEL_OPEN_RESPONSE: u16 = 8;
    pub const CHANNEL_CLOSE_NOTIFICATION: u16 = 9;
    pub const PING_REQUEST: u16 = 11;
    pub const PING_RESPONSE: u16 = 12;
    pub const NAV_FOCUS_REQUEST: u16 = 13;
    pub const NAV_FOCUS_NOTIFICATION: u16 = 14;
    pub const BYEBYE_REQUEST: u16 = 15;
    pub const BYEBYE_RESPONSE: u16 = 16;
    pub const VOICE_SESSION_NOTIFICATION: u16 = 17;
    pub const AUDIO_FOCUS_REQUEST: u16 = 18;
    pub const AUDIO_FOCUS_NOTIFICATION: u16 = 19;

    // Media channels (sink and source).
    pub const MEDIA_DATA: u16 = 0x0000;
    pub const MEDIA_CODEC_CONFIG: u16 = 0x0001;
    pub const MEDIA_SETUP: u16 = 0x8000;
    pub const MEDIA_START: u16 = 0x8001;
    pub const MEDIA_STOP: u16 = 0x8002;
    pub const MEDIA_CONFIG: u16 = 0x8003;
    pub const MEDIA_ACK: u16 = 0x8004;
    pub const MICROPHONE_REQUEST: u16 = 0x8005;
    pub const MICROPHONE_RESPONSE: u16 = 0x8006;
    pub const VIDEO_FOCUS_REQUEST: u16 = 0x8007;
    pub const VIDEO_FOCUS_NOTIFICATION: u16 = 0x8008;

    // Sensor channel.
    pub const SENSOR_REQUEST: u16 = 0x8001;
    pub const SENSOR_RESPONSE: u16 = 0x8002;
    pub const SENSOR_BATCH: u16 = 0x8003;

    // Input channel.
    pub const INPUT_REPORT: u16 = 0x8001;
    pub const KEY_BINDING_REQUEST: u16 = 0x8002;
    pub const KEY_BINDING_RESPONSE: u16 = 0x8003;
}

pub mod codec {
    pub const AUDIO_PCM: i32 = 1;
    pub const VIDEO_H264_BP: i32 = 3;
}

pub mod audio_stream {
    pub const GUIDANCE: i32 = 1;
    pub const SYSTEM: i32 = 2;
    pub const MEDIA: i32 = 3;
    pub const TELEPHONY: i32 = 4;
}

pub mod sensor_type {
    pub const NIGHT_MODE: i32 = 10;
    pub const DRIVING_STATUS: i32 = 13;
}

pub mod audio_focus {
    // Requests.
    pub const GAIN: i32 = 1;
    pub const GAIN_TRANSIENT: i32 = 2;
    pub const GAIN_TRANSIENT_MAY_DUCK: i32 = 3;
    pub const RELEASE: i32 = 4;
    // States.
    pub const STATE_GAIN: i32 = 1;
    pub const STATE_GAIN_TRANSIENT: i32 = 2;
    pub const STATE_LOSS: i32 = 3;
}

pub mod pointer_action {
    pub const DOWN: i32 = 0;
    pub const UP: i32 = 1;
    pub const MOVED: i32 = 2;
}

pub mod video_focus {
    pub const PROJECTED: i32 = 1;
    pub const NATIVE: i32 = 2;
}

pub mod resolution {
    pub const R800X480: i32 = 1;
    pub const R1280X720: i32 = 2;
    pub const R1920X1080: i32 = 3;

    /// The phone only renders a fixed set of sizes.
    pub fn for_height(h: u32) -> (i32, u32, u32) {
        match h {
            0..=599 => (R800X480, 800, 480),
            600..=899 => (R1280X720, 1280, 720),
            _ => (R1920X1080, 1920, 1080),
        }
    }
}

/// Android key codes we expose.
pub mod keycode {
    pub const HOME: i32 = 3;
    pub const BACK: i32 = 4;
    pub const CALL: i32 = 5;
    pub const ENDCALL: i32 = 6;
    pub const DPAD_UP: i32 = 19;
    pub const DPAD_DOWN: i32 = 20;
    pub const DPAD_LEFT: i32 = 21;
    pub const DPAD_RIGHT: i32 = 22;
    pub const DPAD_CENTER: i32 = 23;
    pub const ENTER: i32 = 66;
    pub const MEDIA_PLAY_PAUSE: i32 = 85;
    pub const MEDIA_NEXT: i32 = 87;
    pub const MEDIA_PREVIOUS: i32 = 88;
    pub const SEARCH: i32 = 84;
    pub const MEDIA_PLAY: i32 = 126;
    pub const MEDIA_PAUSE: i32 = 127;
    pub const ROTARY_CONTROLLER: i32 = 65536;
}

// ---- control ----

#[derive(Clone, PartialEq, Message)]
pub struct AuthResponse {
    #[prost(int32, required, tag = "1")]
    pub status: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct ServiceDiscoveryRequest {
    #[prost(string, optional, tag = "4")]
    pub label_text: Option<String>,
    #[prost(string, optional, tag = "5")]
    pub device_name: Option<String>,
}

#[derive(Clone, PartialEq, Message)]
pub struct HeadUnitInfo {
    #[prost(string, optional, tag = "1")]
    pub make: Option<String>,
    #[prost(string, optional, tag = "2")]
    pub model: Option<String>,
    #[prost(string, optional, tag = "3")]
    pub year: Option<String>,
    #[prost(string, optional, tag = "4")]
    pub vehicle_id: Option<String>,
    #[prost(string, optional, tag = "5")]
    pub head_unit_make: Option<String>,
    #[prost(string, optional, tag = "6")]
    pub head_unit_model: Option<String>,
    #[prost(string, optional, tag = "7")]
    pub head_unit_software_build: Option<String>,
    #[prost(string, optional, tag = "8")]
    pub head_unit_software_version: Option<String>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ServiceDiscoveryResponse {
    #[prost(message, repeated, tag = "1")]
    pub services: Vec<Service>,
    // Deprecated duplicates of HeadUnitInfo; older phones still read them.
    #[prost(string, optional, tag = "2")]
    pub make: Option<String>,
    #[prost(string, optional, tag = "3")]
    pub model: Option<String>,
    #[prost(string, optional, tag = "4")]
    pub year: Option<String>,
    #[prost(string, optional, tag = "5")]
    pub vehicle_id: Option<String>,
    #[prost(int32, optional, tag = "6")]
    pub driver_position: Option<i32>,
    #[prost(string, optional, tag = "7")]
    pub head_unit_make: Option<String>,
    #[prost(string, optional, tag = "8")]
    pub head_unit_model: Option<String>,
    #[prost(string, optional, tag = "9")]
    pub head_unit_software_build: Option<String>,
    #[prost(string, optional, tag = "10")]
    pub head_unit_software_version: Option<String>,
    #[prost(bool, optional, tag = "11")]
    pub can_play_native_media_during_vr: Option<bool>,
    #[prost(string, optional, tag = "14")]
    pub display_name: Option<String>,
    #[prost(message, optional, tag = "17")]
    pub headunit_info: Option<HeadUnitInfo>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Service {
    #[prost(int32, required, tag = "1")]
    pub id: i32,
    #[prost(message, optional, tag = "2")]
    pub sensor_source: Option<SensorSourceService>,
    #[prost(message, optional, tag = "3")]
    pub media_sink: Option<MediaSinkService>,
    #[prost(message, optional, tag = "4")]
    pub input_source: Option<InputSourceService>,
    #[prost(message, optional, tag = "5")]
    pub media_source: Option<MediaSourceService>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Sensor {
    #[prost(int32, required, tag = "1")]
    pub sensor_type: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct SensorSourceService {
    #[prost(message, repeated, tag = "1")]
    pub sensors: Vec<Sensor>,
}

#[derive(Clone, PartialEq, Message)]
pub struct AudioConfiguration {
    #[prost(uint32, required, tag = "1")]
    pub sampling_rate: u32,
    #[prost(uint32, required, tag = "2")]
    pub number_of_bits: u32,
    #[prost(uint32, required, tag = "3")]
    pub number_of_channels: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct VideoConfiguration {
    #[prost(int32, optional, tag = "1")]
    pub codec_resolution: Option<i32>,
    /// 1 = 60 fps, 2 = 30 fps.
    #[prost(int32, optional, tag = "2")]
    pub frame_rate: Option<i32>,
    #[prost(uint32, optional, tag = "3")]
    pub width_margin: Option<u32>,
    #[prost(uint32, optional, tag = "4")]
    pub height_margin: Option<u32>,
    #[prost(uint32, optional, tag = "5")]
    pub density: Option<u32>,
    #[prost(int32, optional, tag = "10")]
    pub video_codec_type: Option<i32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct MediaSinkService {
    #[prost(int32, optional, tag = "1")]
    pub available_type: Option<i32>,
    #[prost(int32, optional, tag = "2")]
    pub audio_type: Option<i32>,
    #[prost(message, repeated, tag = "3")]
    pub audio_configs: Vec<AudioConfiguration>,
    #[prost(message, repeated, tag = "4")]
    pub video_configs: Vec<VideoConfiguration>,
    #[prost(bool, optional, tag = "5")]
    pub available_while_in_call: Option<bool>,
}

#[derive(Clone, PartialEq, Message)]
pub struct MediaSourceService {
    #[prost(int32, optional, tag = "1")]
    pub available_type: Option<i32>,
    #[prost(message, optional, tag = "2")]
    pub audio_config: Option<AudioConfiguration>,
    #[prost(bool, optional, tag = "3")]
    pub available_while_in_call: Option<bool>,
}

#[derive(Clone, PartialEq, Message)]
pub struct TouchScreen {
    #[prost(int32, required, tag = "1")]
    pub width: i32,
    #[prost(int32, required, tag = "2")]
    pub height: i32,
    /// 1 = capacitive.
    #[prost(int32, optional, tag = "3")]
    pub touch_type: Option<i32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct InputSourceService {
    #[prost(int32, repeated, packed = "true", tag = "1")]
    pub keycodes_supported: Vec<i32>,
    #[prost(message, repeated, tag = "2")]
    pub touchscreen: Vec<TouchScreen>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ChannelOpenRequest {
    #[prost(sint32, required, tag = "1")]
    pub priority: i32,
    #[prost(int32, required, tag = "2")]
    pub service_id: i32,
}

/// Also used for SensorResponse, KeyBindingResponse.
#[derive(Clone, PartialEq, Message)]
pub struct StatusResponse {
    #[prost(int32, required, tag = "1")]
    pub status: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct PingRequest {
    #[prost(int64, required, tag = "1")]
    pub timestamp: i64,
}

#[derive(Clone, PartialEq, Message)]
pub struct AudioFocusRequest {
    #[prost(int32, required, tag = "1")]
    pub audio_focus_type: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct AudioFocusNotification {
    #[prost(int32, required, tag = "1")]
    pub focus_state: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct NavFocusNotification {
    /// 2 = projected.
    #[prost(int32, required, tag = "1")]
    pub focus_type: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct ByeByeRequest {
    #[prost(int32, required, tag = "1")]
    pub reason: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct Empty {}

// ---- media ----

#[derive(Clone, PartialEq, Message)]
pub struct MediaSetup {
    #[prost(int32, required, tag = "1")]
    pub codec: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct MediaConfig {
    /// 1 = wait, 2 = ready.
    #[prost(int32, required, tag = "1")]
    pub status: i32,
    #[prost(uint32, optional, tag = "2")]
    pub max_unacked: Option<u32>,
    #[prost(uint32, repeated, packed = "false", tag = "3")]
    pub configuration_indices: Vec<u32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct MediaStart {
    #[prost(int32, required, tag = "1")]
    pub session_id: i32,
    #[prost(uint32, required, tag = "2")]
    pub configuration_index: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct MediaAck {
    #[prost(int32, required, tag = "1")]
    pub session_id: i32,
    #[prost(uint32, optional, tag = "2")]
    pub ack: Option<u32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct MicrophoneRequest {
    #[prost(bool, required, tag = "1")]
    pub open: bool,
    #[prost(int32, optional, tag = "4")]
    pub max_unacked: Option<i32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct MicrophoneResponse {
    #[prost(int32, required, tag = "1")]
    pub status: i32,
    #[prost(int32, optional, tag = "2")]
    pub session_id: Option<i32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct VideoFocusRequest {
    #[prost(int32, optional, tag = "2")]
    pub mode: Option<i32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct VideoFocusNotification {
    #[prost(int32, optional, tag = "1")]
    pub focus: Option<i32>,
    #[prost(bool, optional, tag = "2")]
    pub unsolicited: Option<bool>,
}

// ---- sensors ----

#[derive(Clone, PartialEq, Message)]
pub struct SensorRequest {
    #[prost(int32, required, tag = "1")]
    pub sensor_type: i32,
    #[prost(int64, required, tag = "2")]
    pub min_update_period: i64,
}

#[derive(Clone, PartialEq, Message)]
pub struct DrivingStatusData {
    /// 0 = unrestricted.
    #[prost(int32, required, tag = "1")]
    pub status: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct NightModeData {
    #[prost(bool, optional, tag = "1")]
    pub night_mode: Option<bool>,
}

#[derive(Clone, PartialEq, Message)]
pub struct SensorBatch {
    #[prost(message, repeated, tag = "10")]
    pub night_mode_data: Vec<NightModeData>,
    #[prost(message, repeated, tag = "13")]
    pub driving_status_data: Vec<DrivingStatusData>,
}

// ---- input ----

#[derive(Clone, PartialEq, Message)]
pub struct Pointer {
    #[prost(uint32, required, tag = "1")]
    pub x: u32,
    #[prost(uint32, required, tag = "2")]
    pub y: u32,
    #[prost(uint32, required, tag = "3")]
    pub pointer_id: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct TouchEvent {
    #[prost(message, repeated, tag = "1")]
    pub pointer_data: Vec<Pointer>,
    #[prost(uint32, optional, tag = "2")]
    pub action_index: Option<u32>,
    #[prost(int32, optional, tag = "3")]
    pub action: Option<i32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Key {
    #[prost(uint32, required, tag = "1")]
    pub keycode: u32,
    #[prost(bool, required, tag = "2")]
    pub down: bool,
    #[prost(uint32, required, tag = "3")]
    pub metastate: u32,
    #[prost(bool, optional, tag = "4")]
    pub longpress: Option<bool>,
}

#[derive(Clone, PartialEq, Message)]
pub struct KeyEvent {
    #[prost(message, repeated, tag = "1")]
    pub keys: Vec<Key>,
}

#[derive(Clone, PartialEq, Message)]
pub struct RelativeEvent {
    #[prost(message, repeated, tag = "1")]
    pub data: Vec<RelativeInput>,
}

#[derive(Clone, PartialEq, Message)]
pub struct RelativeInput {
    #[prost(uint32, required, tag = "1")]
    pub keycode: u32,
    #[prost(int32, required, tag = "2")]
    pub delta: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct InputReport {
    #[prost(uint64, required, tag = "1")]
    pub timestamp: u64,
    #[prost(message, optional, tag = "3")]
    pub touch_event: Option<TouchEvent>,
    #[prost(message, optional, tag = "4")]
    pub key_event: Option<KeyEvent>,
    #[prost(message, optional, tag = "6")]
    pub relative_event: Option<RelativeEvent>,
}

#[derive(Clone, PartialEq, Message)]
pub struct KeyBindingRequest {
    #[prost(int32, repeated, packed = "true", tag = "1")]
    pub keycodes: Vec<i32>,
}

pub fn encode(m: &impl Message) -> Vec<u8> {
    m.encode_to_vec()
}
