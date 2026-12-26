//! Audio output: every logical stream from the phone (media, navigation, voice) gets its
//! own jitter buffer, resampled to the device rate on arrival and mixed in the callback.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    thread,
};

use aacplink_protocol::AudioFormat;
use anyhow::{Context, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::{Sender, bounded};
use tracing::{info, warn};

/// Start playback once this much is buffered (absorbs USB / Wi-Fi jitter).
const PREBUFFER_MS: usize = 80;
/// Beyond this, drop the oldest audio so latency cannot grow without bound.
const MAX_BUFFER_MS: usize = 500;

struct Stream {
    format: AudioFormat,
    /// Stereo frames at the output rate.
    buf: VecDeque<[f32; 2]>,
    /// Waiting for PREBUFFER_MS before playing (again).
    priming: bool,
    // Linear resampler state.
    prev: [f32; 2],
    pos: f64,
}

struct Mixer {
    out_rate: u32,
    streams: HashMap<u32, Stream>,
}

impl Mixer {
    fn ms(&self, ms: usize) -> usize {
        self.out_rate as usize * ms / 1000
    }

    fn push(&mut self, audio_type: u32, format: AudioFormat, samples: &[i16]) {
        let out_rate = self.out_rate;
        let max = self.ms(MAX_BUFFER_MS);
        let s = self.streams.entry(audio_type).or_insert_with(|| Stream {
            format,
            buf: VecDeque::new(),
            priming: true,
            prev: [0.0; 2],
            pos: 0.0,
        });
        if s.format != format {
            s.format = format;
            s.prev = [0.0; 2];
            s.pos = 0.0;
        }
        let ch = format.channels as usize;
        let frames: Vec<[f32; 2]> = samples
            .chunks_exact(ch)
            .map(|f| {
                let l = f[0] as f32 / 32768.0;
                let r = if ch > 1 { f[1] as f32 / 32768.0 } else { l };
                [l, r]
            })
            .collect();
        if frames.is_empty() {
            return;
        }
        // Virtual input sequence: [prev, frames...]; emit at t = pos, pos + step, ...
        let step = format.sample_rate as f64 / out_rate as f64;
        let n = frames.len() as f64;
        let at = |i: usize| if i == 0 { s.prev } else { frames[i - 1] };
        let mut t = s.pos;
        let mut out = Vec::with_capacity((n / step) as usize + 2);
        while t < n {
            let i = t as usize;
            let frac = (t - i as f64) as f32;
            let (a, b) = (at(i), at(i + 1));
            out.push([a[0] + (b[0] - a[0]) * frac, a[1] + (b[1] - a[1]) * frac]);
            t += step;
        }
        s.pos = t - n;
        s.prev = *frames.last().unwrap();
        s.buf.extend(out);
        let excess = s.buf.len().saturating_sub(max);
        s.buf.drain(..excess);
    }

    fn fill(&mut self, out: &mut [f32], channels: usize) {
        out.fill(0.0);
        let prebuffer = self.ms(PREBUFFER_MS);
        for s in self.streams.values_mut() {
            if s.priming {
                if s.buf.len() < prebuffer {
                    continue;
                }
                s.priming = false;
            }
            for frame in out.chunks_exact_mut(channels) {
                let Some([l, r]) = s.buf.pop_front() else {
                    s.priming = true; // underrun: rebuffer before resuming
                    break;
                };
                if channels == 1 {
                    frame[0] += (l + r) * 0.5;
                } else {
                    frame[0] += l;
                    frame[1] += r;
                }
            }
        }
        for v in out.iter_mut() {
            *v = v.clamp(-1.0, 1.0);
        }
    }
}

/// Owns the output stream; dropping it stops playback.
pub struct AudioOut {
    mixer: Arc<Mutex<Mixer>>,
    _stream: cpal::Stream,
}

impl AudioOut {
    pub fn open() -> anyhow::Result<Self> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| anyhow!("no audio output device"))?;
        let supported = device
            .default_output_config()
            .context("query output config")?;
        let config = supported.config();
        let channels = config.channels as usize;
        info!(
            "audio out: {} Hz, {} ch, {:?}",
            config.sample_rate,
            channels,
            supported.sample_format()
        );
        let mixer = Arc::new(Mutex::new(Mixer {
            out_rate: config.sample_rate,
            streams: HashMap::new(),
        }));
        let m = mixer.clone();
        let stream = device
            .build_output_stream::<f32, _, _>(
                config,
                move |out: &mut [f32], _| m.lock().unwrap().fill(out, channels),
                |e| warn!("audio stream error: {e}"),
                None,
            )
            .context("open f32 output stream")?;
        stream.play().context("start audio")?;
        Ok(Self {
            mixer,
            _stream: stream,
        })
    }

    pub fn push(&self, audio_type: u32, format: AudioFormat, samples: &[i16]) {
        self.mixer.lock().unwrap().push(audio_type, format, samples);
    }

    /// The phone ended a stream: drop what is left of it.
    pub fn stop_stream(&self, audio_type: u32) {
        if let Some(s) = self.mixer.lock().unwrap().streams.get_mut(&audio_type) {
            s.buf.clear();
            s.priming = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixer(rate: u32) -> Mixer {
        Mixer {
            out_rate: rate,
            streams: HashMap::new(),
        }
    }

    #[test]
    fn resamples_rate_ratio() {
        let mut m = mixer(48_000);
        let fmt = AudioFormat {
            sample_rate: 16_000,
            channels: 1,
        };
        // 100 ms of input in uneven chunks must give ~100 ms of output.
        let input = vec![1000i16; 1600];
        for c in input.chunks(333) {
            m.push(3, fmt, c);
        }
        let got = m.streams[&3].buf.len() as i64;
        assert!((got - 4800).abs() <= 3, "{got}");
    }

    #[test]
    fn primes_then_mixes() {
        let mut m = mixer(48_000);
        let fmt = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let mut out = vec![0f32; 64];
        m.push(1, fmt, &[16384; 200]);
        m.fill(&mut out, 2);
        assert!(out.iter().all(|&v| v == 0.0), "should still be priming");
        m.push(1, fmt, &vec![16384; 48 * 2 * 100]);
        m.fill(&mut out, 2);
        assert!(out.iter().skip(2).all(|&v| (v - 0.5).abs() < 1e-3));
    }
}

/// Box-filter decimator from any input rate to 16 kHz mono S16 (what both the adapter and
/// Android Auto expect from the car microphone).
struct To16k {
    step: f64,
    pos: f64,
    sum: f32,
    n: u32,
    out: Vec<i16>,
}

impl To16k {
    const RATE: f64 = 16_000.0;

    fn new(in_rate: u32) -> Self {
        Self {
            step: in_rate as f64 / Self::RATE,
            pos: 0.0,
            sum: 0.0,
            n: 0,
            out: Vec::new(),
        }
    }

    /// `frames`: interleaved f32 with `channels` channels.
    fn push(&mut self, frames: &[f32], channels: usize) {
        for f in frames.chunks_exact(channels) {
            self.sum += f.iter().sum::<f32>() / channels as f32;
            self.n += 1;
            self.pos += 1.0;
            let mut emitted = false;
            while self.pos >= self.step {
                // n >= 1 here; upsampling (step < 1) repeats the same average.
                let v = self.sum / self.n as f32;
                self.out.push((v.clamp(-1.0, 1.0) * 32767.0) as i16);
                self.pos -= self.step;
                emitted = true;
            }
            if emitted {
                self.sum = 0.0;
                self.n = 0;
            }
        }
    }
}

/// Captures the default input device while it exists; dropping it stops capture.
///
/// The stream lives on its own thread: opening an input device can block for seconds
/// (macOS permission prompt, Bluetooth headset), and the caller also forwards video.
pub struct Microphone {
    /// Never sent on; disconnecting it ends the thread.
    _stop: Sender<()>,
}

/// 20 ms at 16 kHz.
pub const MIC_CHUNK: usize = 320;

impl Microphone {
    /// `sink` receives 16 kHz mono chunks of [`MIC_CHUNK`] samples.
    /// Returns at once; failure to open is logged.
    pub fn start(sink: impl Fn(Vec<i16>) + Send + 'static) -> anyhow::Result<Self> {
        let (stop, stopped) = bounded::<()>(0);
        thread::Builder::new()
            .name("microphone".into())
            .spawn(move || match Self::open(sink) {
                Ok(_stream) => {
                    let _ = stopped.recv();
                }
                Err(e) => warn!("microphone: {e:#}"),
            })
            .context("spawn microphone thread")?;
        Ok(Self { _stop: stop })
    }

    fn open(sink: impl Fn(Vec<i16>) + Send + 'static) -> anyhow::Result<cpal::Stream> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or_else(|| anyhow!("no audio input device"))?;
        let config = device
            .default_input_config()
            .context("query input config")?
            .config();
        let channels = config.channels as usize;
        info!("microphone: {} Hz, {channels} ch", config.sample_rate);
        let mut conv = To16k::new(config.sample_rate);
        let stream = device
            .build_input_stream::<f32, _, _>(
                config,
                move |data: &[f32], _| {
                    conv.push(data, channels);
                    while conv.out.len() >= MIC_CHUNK {
                        let chunk: Vec<i16> = conv.out.drain(..MIC_CHUNK).collect();
                        sink(chunk);
                    }
                },
                |e| warn!("microphone error: {e}"),
                None,
            )
            .context("open f32 input stream (microphone permission?)")?;
        stream.play().context("start microphone")?;
        Ok(stream)
    }
}

#[cfg(test)]
mod mic_tests {
    use super::*;

    #[test]
    fn decimates_48k_stereo_to_16k() {
        let mut c = To16k::new(48_000);
        c.push(&vec![0.5f32; 48_000 * 2], 2);
        assert_eq!(c.out.len(), 16_000);
        assert!(c.out.iter().all(|&s| (s - 16383).abs() <= 1));
    }

    #[test]
    fn handles_44k1() {
        let mut c = To16k::new(44_100);
        c.push(&vec![0.0f32; 44_100], 1);
        assert!((c.out.len() as i64 - 16_000).abs() <= 1);
    }
}
