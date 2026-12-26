//! H.264 decoding on a dedicated thread. The newest picture is published as packed
//! `0x00RRGGBB` pixels in a [`FrameSlot`]; the UI only ever shows the latest one.

use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use crossbeam_channel::Receiver;
use openh264::{
    OpenH264API,
    decoder::{Decoder, DecoderConfig, Flush},
    formats::YUVSource,
};
use tracing::{debug, info, warn};

use crate::sps;
#[cfg(target_os = "macos")]
use crate::vt;

#[derive(Default)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    /// `width * height` pixels, `0x00RRGGBB`.
    pub pixels: Vec<u32>,
    /// Increments with every decoded picture.
    pub seq: u64,
}

pub type FrameSlot = Arc<Mutex<Frame>>;

/// What the decoder thread is fed.
pub enum VideoInput {
    /// Annex-B bytes: one or more complete NAL units.
    Data(Vec<u8>),
    /// A new phone session starts: drop decoder state.
    Reset,
}

/// Spawn the decoder: the hardware one if there is one, unless `software`. `on_frame` runs after each new picture (wake the UI);
/// `on_corrupt` runs, at most once a second, when the picture needs a key frame.
pub fn spawn_decoder(
    rx: Receiver<VideoInput>,
    slot: FrameSlot,
    software: bool,
    on_frame: impl Fn() + Send + 'static,
    on_corrupt: impl Fn() + Send + 'static,
) {
    thread::Builder::new()
        .name("h264".into())
        .spawn(move || {
            let mut decoder = match AnyDecoder::new(software) {
                Ok(d) => d,
                Err(e) => {
                    warn!("cannot create H.264 decoder: {e:#}");
                    return;
                }
            };
            let mut scratch: Vec<u32> = Vec::new();
            let mut last_keyframe_req = Instant::now();
            let mut logged_size = (0, 0);
            let mut stats = Stats::new();
            for input in rx {
                let data = match input {
                    VideoInput::Data(d) => d,
                    VideoInput::Reset => {
                        if let Ok(d) = AnyDecoder::new(software) {
                            decoder = d;
                        }
                        continue;
                    }
                };
                let failed = match decoder.decode(data, &mut scratch) {
                    Ok(Some((w, h))) => {
                        if (w, h) != logged_size {
                            info!("video {w}x{h}, {} decoder", decoder.name());
                            logged_size = (w, h);
                        }
                        {
                            let mut f = slot.lock().unwrap();
                            std::mem::swap(&mut f.pixels, &mut scratch);
                            f.width = w;
                            f.height = h;
                            f.seq += 1;
                        }
                        on_frame();
                        stats.picture();
                        false
                    }
                    Ok(None) => false,
                    Err(e) => {
                        debug!("decode error: {e:#}");
                        true
                    }
                };
                let wait = if failed {
                    Duration::from_secs(1)
                } else if decoder.drifts() {
                    DRIFT_KEYFRAME_EVERY
                } else {
                    continue;
                };
                if last_keyframe_req.elapsed() > wait {
                    last_keyframe_req = Instant::now();
                    on_corrupt();
                }
            }
        })
        .expect("spawn decoder");
}

/// How often to ask for a key frame while the decoder [drifts](AnyDecoder::drifts).
const DRIFT_KEYFRAME_EVERY: Duration = Duration::from_secs(5);

enum AnyDecoder {
    #[cfg(target_os = "macos")]
    VideoToolbox(vt::Decoder),
    OpenH264 {
        decoder: Box<Decoder>,
        full_range: bool,
        high_profile: bool,
    },
}

impl AnyDecoder {
    fn new(software: bool) -> anyhow::Result<Self> {
        #[cfg(target_os = "macos")]
        if !software {
            return Ok(Self::VideoToolbox(vt::Decoder::default()));
        }
        let _ = software; // the only choice elsewhere
        Ok(Self::OpenH264 {
            decoder: Box::new(new_decoder()?),
            full_range: false,
            high_profile: false,
        })
    }

    fn name(&self) -> &'static str {
        match self {
            #[cfg(target_os = "macos")]
            Self::VideoToolbox(_) => "VideoToolbox",
            Self::OpenH264 { .. } => "OpenH264",
        }
    }

    /// OpenH264 gets pictures that use long-term references wrong without reporting it, and
    /// the damage builds up until a key frame. iPhones use them, in High profile streams.
    fn drifts(&self) -> bool {
        match self {
            #[cfg(target_os = "macos")]
            Self::VideoToolbox(_) => false,
            Self::OpenH264 { high_profile, .. } => *high_profile,
        }
    }

    /// Decode at most one picture into `pixels`; returns its width and height.
    fn decode(
        &mut self,
        mut data: Vec<u8>,
        pixels: &mut Vec<u32>,
    ) -> anyhow::Result<Option<(usize, usize)>> {
        match self {
            #[cfg(target_os = "macos")]
            Self::VideoToolbox(d) => {
                let nals = split_nals(&data).into_iter().map(nal_payload);
                d.decode(nals, pixels).map_err(|e| anyhow::anyhow!("{e}"))
            }
            Self::OpenH264 {
                decoder,
                full_range,
                high_profile,
            } => {
                if let Some(sps) = prepare_sps(&mut data) {
                    *full_range = sps.full_range;
                    *high_profile = sps.high_profile;
                }
                let Some(yuv) = decoder.decode(&data)? else {
                    return Ok(None);
                };
                let (w, h) = yuv.dimensions();
                pixels.resize(w * h, 0);
                yuv_to_rgb(&yuv, *full_range, pixels);
                Ok(Some((w, h)))
            }
        }
    }
}

struct SpsInfo {
    /// Luma and chroma use 0-255.
    full_range: bool,
    high_profile: bool,
}

/// OpenH264 0.9.10 loses a picture buffer on every flush of a stream above Baseline
/// profile; when the pool runs dry it fails with "out of memory" (0x4000) and resets.
/// The wrapper flushes after each picture by default, so turn that off.
fn new_decoder() -> Result<Decoder, openh264::Error> {
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    Decoder::with_api_config(OpenH264API::from_source(), config)
}

/// Without flushing, OpenH264 holds each High profile picture back until the next one
/// arrives, in case B-frames need reordering. Phones send no B-frames, and send nothing
/// while the screen is still, so the last update would stay invisible. It outputs
/// at once for Scalable Baseline (83), whose SPS has the same syntax as High (100), and
/// nothing else in the decoder depends on the difference: relabel the SPS.
///
/// Returns what the SPS says, if `data` contains one.
fn prepare_sps(data: &mut [u8]) -> Option<SpsInfo> {
    const HIGH: u8 = 100;
    const SCALABLE_BASELINE: u8 = 83;
    let mut info = None;
    let mut i = 0;
    while i + 4 < data.len() {
        if data[i..i + 3] != [0, 0, 1] {
            i += 1;
            continue;
        }
        match data[i + 3] & 0x1F {
            7 => {
                let high_profile = data[i + 4] == HIGH;
                info = Some(SpsInfo {
                    full_range: sps::full_range(&data[i + 4..]).unwrap_or(false),
                    high_profile,
                });
                if high_profile {
                    data[i + 4] = SCALABLE_BASELINE;
                }
            }
            // Parameter sets come before the slices; don't scan the picture data.
            1 | 5 => break,
            _ => {}
        }
        i += 4;
    }
    info
}

/// Logs the picture rate and the longest gap once a second (debug level).
struct Stats {
    since: Instant,
    last: Instant,
    pictures: u32,
    longest: Duration,
}

impl Stats {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            since: now,
            last: now,
            pictures: 0,
            longest: Duration::ZERO,
        }
    }

    fn picture(&mut self) {
        let now = Instant::now();
        self.pictures += 1;
        self.longest = self.longest.max(now - self.last);
        self.last = now;
        if now - self.since >= Duration::from_secs(1) {
            debug!(
                "video: {:.0} fps, longest gap {} ms",
                self.pictures as f32 / (now - self.since).as_secs_f32(),
                self.longest.as_millis()
            );
            *self = Self::new();
        }
    }
}

/// BT.601 YUV 4:2:0 to `0x00RRGGBB`, in fixed point. Limited range has black at 16 and
/// white at 235; full range uses 0-255.
fn yuv_to_rgb(src: &impl YUVSource, full_range: bool, dst: &mut [u32]) {
    let (black, ky, rv, gu, gv, bu) = if full_range {
        (0, 256, 359, 88, 183, 454)
    } else {
        (16, 298, 409, 100, 208, 516)
    };
    let (w, h) = src.dimensions();
    let (sy, su, sv) = src.strides();
    let (yp, up, vp) = (src.y(), src.u(), src.v());
    for row in 0..h {
        let yr = &yp[row * sy..row * sy + w];
        let ur = &up[(row / 2) * su..];
        let vr = &vp[(row / 2) * sv..];
        let out = &mut dst[row * w..row * w + w];
        for (x, px) in out.iter_mut().enumerate() {
            let c = ky * (yr[x] as i32 - black);
            let d = ur[x / 2] as i32 - 128;
            let e = vr[x / 2] as i32 - 128;
            let r = ((c + rv * e + 128) >> 8).clamp(0, 255) as u32;
            let g = ((c - gu * d - gv * e + 128) >> 8).clamp(0, 255) as u32;
            let b = ((c + bu * d + 128) >> 8).clamp(0, 255) as u32;
            *px = (r << 16) | (g << 8) | b;
        }
    }
}

/// Split an Annex-B stream into NAL units (start codes kept).
pub fn split_nals(stream: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= stream.len() {
        if stream[i] == 0 && stream[i + 1] == 0 && stream[i + 2] == 1 {
            // Include the leading zero of a 4-byte start code.
            starts.push(if i > 0 && stream[i - 1] == 0 {
                i - 1
            } else {
                i
            });
            i += 3;
        } else {
            i += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(n, &s)| &stream[s..starts.get(n + 1).copied().unwrap_or(stream.len())])
        .collect()
}

/// A NAL without its start code and trailing zero bytes (padding, never part of a NAL).
#[cfg(target_os = "macos")]
fn nal_payload(nal: &[u8]) -> &[u8] {
    let mut p = &nal[if nal.starts_with(&[0, 0, 0, 1]) { 4 } else { 3 }..];
    while let [rest @ .., 0] = p {
        p = rest;
    }
    p
}

/// NAL unit type of a start-code-prefixed NAL.
pub fn nal_type(nal: &[u8]) -> Option<u8> {
    let off = if nal.starts_with(&[0, 0, 0, 1]) { 4 } else { 3 };
    nal.get(off).map(|b| b & 0x1F)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relabels_only_high_profile_sps() {
        // SPS (High), PPS, then a slice whose payload happens to look like an SPS.
        let mut s = [
            0, 0, 0, 1, 0x67, 100, 0, 31, 0, 0, 1, 0x68, 100, 0, 0, 1, 0x65, 9, 0, 0, 1, 0x67, 100,
            0,
        ];
        let before = s;
        prepare_sps(&mut s);
        assert_eq!(s[5], 83);
        assert_eq!(s[6..], before[6..]);

        let mut main = [0, 0, 1, 0x67, 77, 0, 31];
        prepare_sps(&mut main);
        assert_eq!(main[4], 77);
    }

    #[test]
    fn black_and_white_in_both_ranges() {
        use openh264::formats::YUVBuffer;
        for (full, black, white) in [(true, 0, 255), (false, 16, 235)] {
            for (y, want) in [(black, 0), (white, 0x00FF_FFFF)] {
                let yuv = YUVBuffer::from_vec(vec![y, y, y, y, 128, 128], 2, 2);
                let mut out = [1; 4];
                yuv_to_rgb(&yuv, full, &mut out);
                assert_eq!(out, [want; 4], "full {full}, luma {y}");
            }
        }
    }

    #[test]
    fn splits_mixed_start_codes() {
        let s = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65];
        let n = split_nals(&s);
        assert_eq!(n.len(), 3);
        assert_eq!(n[0], &[0, 0, 0, 1, 0x67, 1, 2]);
        assert_eq!(nal_type(n[1]), Some(8));
        assert_eq!(nal_type(n[2]), Some(5));
    }
}
