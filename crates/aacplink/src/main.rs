//! aacplink: a CarPlay / Android Auto receiver for Carlinkit USB adapters.

mod aa;
mod audio;
mod sps;
mod ui;
mod video;
#[cfg(target_os = "macos")]
mod vt;

use std::{fs::File, io::Write, path::PathBuf, sync::Arc, thread, time::Duration};

use aacplink_dongle::{Event, Session, SessionHandle};
use aacplink_protocol::{
    AudioBody, AudioCommand, Command, Incoming, MediaInfo, Outgoing, PhoneType, SessionConfig,
    TouchAction, WifiBand,
};
use anyhow::Context as _;
use clap::Parser;
use crossbeam_channel::{Sender, unbounded};
use tracing::{debug, info, warn};
use winit::event_loop::{EventLoop, EventLoopProxy};

use crate::{
    audio::{AudioOut, Microphone},
    ui::{App, InputSink, UiEvent},
    video::{FrameSlot, VideoInput},
};

#[derive(Parser, Debug)]
#[command(version, about)]
struct Args {
    /// Video width requested from the phone.
    #[arg(long, default_value_t = 1280)]
    width: u32,
    /// Video height requested from the phone.
    #[arg(long, default_value_t = 720)]
    height: u32,
    /// Frame rate requested from the phone.
    #[arg(long, default_value_t = 60)]
    fps: u32,
    #[arg(long, default_value_t = 160)]
    dpi: u32,
    /// Name the phone shows for this "car" (max 16 characters).
    #[arg(long, default_value = "aacplink")]
    name: String,
    /// Use 2.4 GHz Wi-Fi instead of 5 GHz for wireless sessions.
    #[arg(long)]
    wifi_24ghz: bool,
    /// Start in night (dark) mode.
    #[arg(long)]
    night: bool,
    /// The phone is Android (enables the adapter's Android Auto mode).
    #[arg(long)]
    android: bool,
    /// Make the adapter forget its remembered phone, so a new one can pair.
    #[arg(long)]
    forget_phone: bool,
    /// Decode video with OpenH264 even if there is a hardware decoder.
    #[arg(long)]
    software_decoder: bool,
    /// Disable audio output.
    #[arg(long)]
    no_audio: bool,
    /// Also write the received H.264 stream to this file (play it with `ffplay`).
    #[arg(long, value_name = "FILE")]
    dump_video: Option<PathBuf>,
    /// No adapter: run as a native Android Auto head unit over USB (needs --aa-cert/--aa-key).
    #[arg(long, requires_all = ["aa_cert", "aa_key"])]
    android_auto: bool,
    /// PEM head-unit certificate (chain) the phone will accept.
    #[arg(long, value_name = "PEM")]
    aa_cert: Option<PathBuf>,
    /// PEM private key of --aa-cert.
    #[arg(long, value_name = "PEM")]
    aa_key: Option<PathBuf>,
    /// No adapter: play an Annex-B .h264 file through the same window (for testing).
    #[arg(long, value_name = "FILE")]
    play: Option<PathBuf>,
}

struct DongleInput(SessionHandle);

impl InputSink for DongleInput {
    fn touch(&self, action: TouchAction, x: f32, y: f32) {
        self.0.send(Outgoing::Touch { action, x, y });
    }
    fn command(&self, c: Command) {
        debug!("key → {c:?}");
        self.0.command(c);
    }
    fn shutdown(&self) {
        self.0.shutdown();
    }
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args = Args::parse();

    let event_loop = EventLoop::<UiEvent>::with_user_event()
        .build()
        .context("create event loop")?;
    let proxy = event_loop.create_proxy();
    let slot: FrameSlot = Arc::default();
    let (video_tx, video_rx) = unbounded();

    let dump = match &args.dump_video {
        Some(p) => Some(File::create(p).with_context(|| format!("create {}", p.display()))?),
        None => None,
    };
    let mut window_size = (args.width, args.height);

    let input: Option<Box<dyn InputSink>> = if let Some(path) = &args.play {
        video::spawn_decoder(
            video_rx,
            slot.clone(),
            args.software_decoder,
            wake(&proxy),
            || {},
        );
        spawn_file_player(path.clone(), args.fps, video_tx, proxy.clone())?;
        None
    } else if args.android_auto {
        video::spawn_decoder(
            video_rx,
            slot.clone(),
            args.software_decoder,
            wake(&proxy),
            || {},
        );
        let (sink, size) = aa::start(
            aa::AaOptions {
                cert: args.aa_cert.as_deref().expect("required by clap"),
                key: args.aa_key.as_deref().expect("required by clap"),
                height: args.height,
                fps: args.fps,
                dpi: args.dpi,
                name: &args.name,
                night: args.night,
            },
            video_tx,
            proxy.clone(),
            dump,
            !args.no_audio,
        )?;
        window_size = size;
        Some(sink)
    } else {
        let config = SessionConfig {
            width: args.width,
            height: args.height,
            fps: args.fps,
            dpi: args.dpi,
            box_name: args.name.clone(),
            night_mode: args.night,
            wifi: if args.wifi_24ghz {
                WifiBand::Ghz24
            } else {
                WifiBand::Ghz5
            },
            android_work_mode: args.android.then_some(true),
            forget_paired_phone: args.forget_phone,
            ..SessionConfig::default()
        };
        let (handle, events) = Session::spawn(config);
        let h = handle.clone();
        video::spawn_decoder(
            video_rx,
            slot.clone(),
            args.software_decoder,
            wake(&proxy),
            move || h.command(Command::Frame),
        );
        let audio_enabled = !args.no_audio;
        let p = proxy.clone();
        thread::Builder::new().name("router".into()).spawn({
            let h = handle.clone();
            move || route(events, video_tx, p, dump, audio_enabled, h)
        })?;
        Some(Box::new(DongleInput(handle)))
    };

    let p = proxy.clone();
    ctrlc::set_handler(move || {
        let _ = p.send_event(UiEvent::Quit);
    })?;

    let mut app = App::new(slot, input, window_size.0, window_size.1);
    event_loop.run_app(&mut app)?;
    Ok(())
}

fn wake(proxy: &EventLoopProxy<UiEvent>) -> impl Fn() + Send + 'static {
    let p = proxy.clone();
    move || {
        let _ = p.send_event(UiEvent::Frame);
    }
}

/// Fan adapter events out to the decoder, the audio mixer and the UI.
fn route(
    events: crossbeam_channel::Receiver<Event>,
    video: Sender<VideoInput>,
    ui: EventLoopProxy<UiEvent>,
    mut dump: Option<File>,
    audio_enabled: bool,
    dongle: SessionHandle,
) {
    // The cpal stream is not `Send` on every platform, so it lives on this thread.
    let audio = if audio_enabled {
        AudioOut::open()
            .inspect_err(|e| warn!("audio disabled: {e:#}"))
            .ok()
    } else {
        None
    };
    // Open while the phone wants the car's microphone (Siri, calls).
    let mut mic: Option<Microphone> = None;
    let status = |s: &str| {
        let _ = ui.send_event(UiEvent::Status(s.to_owned()));
    };
    for ev in events {
        match ev {
            Event::Searching => status("plug in the adapter"),
            Event::Connected => status("adapter ready, connect a phone"),
            Event::Disconnected(why) => status(&format!("adapter lost ({why})")),
            Event::Message(m) => match m {
                Incoming::Video(f) => {
                    if let Some(d) = &mut dump {
                        let _ = d.write_all(f.data());
                    }
                    let _ = video.send(VideoInput::Data(f.data().to_vec()));
                }
                Incoming::Audio(a) => {
                    let Some(out) = &audio else { continue };
                    match a.body {
                        AudioBody::Pcm(ref pcm) => match a.format() {
                            Some(fmt) => out.push(a.audio_type, fmt, pcm),
                            None => debug!("unknown audio decode type {}", a.decode_type),
                        },
                        AudioBody::Command(c) => {
                            debug!("audio {c:?} (stream {})", a.audio_type);
                            match c {
                                AudioCommand::SiriStart | AudioCommand::PhonecallStart
                                    if mic.is_none() =>
                                {
                                    let d = dongle.clone();
                                    mic = Microphone::start(move |pcm| {
                                        d.send(Outgoing::Microphone(pcm))
                                    })
                                    .inspect_err(|e| warn!("microphone: {e:#}"))
                                    .ok();
                                }
                                AudioCommand::SiriStop | AudioCommand::PhonecallStop => {
                                    mic = None;
                                }
                                _ => {}
                            }
                            if matches!(
                                c,
                                AudioCommand::OutputStop
                                    | AudioCommand::MediaStop
                                    | AudioCommand::NaviStop
                                    | AudioCommand::SiriStop
                                    | AudioCommand::PhonecallStop
                                    | AudioCommand::AlertStop
                            ) {
                                out.stop_stream(a.audio_type);
                            }
                        }
                        AudioBody::VolumeDuration(_) => {}
                    }
                }
                Incoming::Plugged { phone, .. } => {
                    let _ = video.send(VideoInput::Reset);
                    status(match phone {
                        PhoneType::CarPlay => "CarPlay",
                        PhoneType::AndroidAuto => "Android Auto",
                        PhoneType::HiCar => "HiCar",
                        _ => "phone mirroring",
                    });
                }
                Incoming::Unplugged => {
                    mic = None;
                    let _ = ui.send_event(UiEvent::NowPlaying(None));
                    status("adapter ready, connect a phone");
                }
                Incoming::Media(MediaInfo::Metadata(v)) => {
                    let get = |k: &str| v.get(k).and_then(|x| x.as_str()).filter(|s| !s.is_empty());
                    if let Some(song) = get("MediaSongName") {
                        let np = match get("MediaArtistName") {
                            Some(a) => format!("{song} – {a}"),
                            None => song.to_owned(),
                        };
                        let _ = ui.send_event(UiEvent::NowPlaying(Some(np)));
                    }
                }
                Incoming::Open(o) => info!("adapter opened: {o:?}"),
                Incoming::SoftwareVersion(v) => info!("adapter firmware {v}"),
                Incoming::BoxSettings(v) => info!("adapter settings {v}"),
                Incoming::Phase(p) => debug!("phase {p}"),
                Incoming::Command(c) => debug!("adapter command {c:?}"),
                Incoming::BluetoothPin(p) => info!("Bluetooth PIN {p}"),
                Incoming::BluetoothDeviceName(n) => info!("Bluetooth name {n}"),
                Incoming::WifiDeviceName(n) => info!("Wi-Fi name {n}"),
                Incoming::Unknown { kind, payload } => {
                    let text: String = payload
                        .iter()
                        .map(|&b| {
                            if b.is_ascii_graphic() || b == b' ' {
                                b as char
                            } else {
                                '.'
                            }
                        })
                        .collect();
                    debug!(
                        "unhandled {kind:?} ({} bytes): {text:?} {payload:02x?}",
                        payload.len()
                    )
                }
                other => debug!("{other:?}"),
            },
        }
    }
}

/// Feed a raw H.264 file to the decoder at roughly `fps`.
fn spawn_file_player(
    path: PathBuf,
    fps: u32,
    video: Sender<VideoInput>,
    ui: EventLoopProxy<UiEvent>,
) -> anyhow::Result<()> {
    let data = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
    let _ = ui.send_event(UiEvent::Status(format!("playing {}", path.display())));
    thread::Builder::new()
        .name("player".into())
        .spawn(move || {
            let nals = video::split_nals(&data);
            info!("{} NAL units", nals.len());
            let frame_time = Duration::from_secs_f64(1.0 / fps.max(1) as f64);
            for nal in nals {
                let _ = video.send(VideoInput::Data(nal.to_vec()));
                // Pace on slices (IDR = 5, non-IDR = 1); parameter sets go straight through.
                if matches!(video::nal_type(nal), Some(1 | 5)) {
                    thread::sleep(frame_time);
                }
            }
            thread::sleep(Duration::from_secs(1));
            let _ = ui.send_event(UiEvent::Quit);
        })?;
    Ok(())
}
