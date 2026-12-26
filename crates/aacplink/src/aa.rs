//! Native Android Auto backend: the phone connects over USB with no adapter.

use std::{fs::File, io::Write, path::Path, thread};

use aacplink_aa::{
    AaEvent, AaHandle, AaSession, AudioStream, Event, HeadUnitConfig, Identity, Input, Touch,
    proto::keycode,
};
use aacplink_protocol::{AudioFormat, Command, TouchAction};
use anyhow::Context as _;
use crossbeam_channel::{Receiver, Sender};
use tracing::{debug, info, warn};
use winit::event_loop::EventLoopProxy;

use crate::{
    audio::{AudioOut, Microphone},
    ui::{InputSink, UiEvent},
    video::VideoInput,
};

pub struct AaOptions<'a> {
    pub cert: &'a Path,
    pub key: &'a Path,
    pub height: u32,
    pub fps: u32,
    pub dpi: u32,
    pub name: &'a str,
    pub night: bool,
}

/// Start the session; returns the input sink and the (width, height) the phone will send.
pub fn start(
    o: AaOptions<'_>,
    video: Sender<VideoInput>,
    ui: EventLoopProxy<UiEvent>,
    dump: Option<File>,
    audio_enabled: bool,
) -> anyhow::Result<(Box<dyn InputSink>, (u32, u32))> {
    let identity = Identity::from_pem_files(o.cert, o.key).context("load head-unit certificate")?;
    let cfg = HeadUnitConfig {
        video_height: o.height,
        fps60: o.fps >= 60,
        dpi: o.dpi,
        name: o.name.to_owned(),
        night: o.night,
        identity,
    };
    let (_, width, height) = aacplink_aa::proto::resolution::for_height(o.height);
    let (handle, events) = AaSession::spawn(cfg);
    let h = handle.clone();
    thread::Builder::new()
        .name("aa-router".into())
        .spawn(move || route(events, video, ui, dump, audio_enabled, h))?;
    Ok((Box::new(AaInput(handle)), (width, height)))
}

struct AaInput(AaHandle);

impl InputSink for AaInput {
    fn touch(&self, action: TouchAction, x: f32, y: f32) {
        let a = match action {
            TouchAction::Down => Touch::Down,
            TouchAction::Move => Touch::Move,
            TouchAction::Up => Touch::Up,
        };
        self.0.send(Input::Touch(a, x, y));
    }

    fn command(&self, c: Command) {
        let key = |k| Input::Key(k);
        let input = match c {
            Command::Left => Input::Rotate(-1),
            Command::Right => Input::Rotate(1),
            Command::Up => key(keycode::DPAD_UP),
            Command::Down => key(keycode::DPAD_DOWN),
            // Enter sends press and release; one key event covers both.
            Command::SelectDown => key(keycode::DPAD_CENTER),
            Command::Back => key(keycode::BACK),
            Command::Home => key(keycode::HOME),
            Command::PlayOrPause => key(keycode::MEDIA_PLAY_PAUSE),
            Command::Next => key(keycode::MEDIA_NEXT),
            Command::Prev => key(keycode::MEDIA_PREVIOUS),
            Command::Siri => key(keycode::SEARCH),
            Command::AcceptPhone => key(keycode::CALL),
            Command::RejectPhone => key(keycode::ENDCALL),
            Command::EnableNightMode => Input::Night(true),
            Command::DisableNightMode => Input::Night(false),
            _ => return,
        };
        self.0.send(input);
    }
}

/// Stream ids for the mixer, apart from the adapter's.
fn mixer_id(s: AudioStream) -> u32 {
    match s {
        AudioStream::Media => 101,
        AudioStream::Guidance => 102,
        AudioStream::System => 103,
    }
}

fn route(
    events: Receiver<AaEvent>,
    video: Sender<VideoInput>,
    ui: EventLoopProxy<UiEvent>,
    mut dump: Option<File>,
    audio_enabled: bool,
    handle: AaHandle,
) {
    let audio = if audio_enabled {
        AudioOut::open()
            .inspect_err(|e| warn!("audio disabled: {e:#}"))
            .ok()
    } else {
        None
    };
    let mut mic: Option<Microphone> = None;
    let status = |s: &str| {
        let _ = ui.send_event(UiEvent::Status(s.to_owned()));
    };
    for ev in events {
        match ev {
            AaEvent::Searching => status("connect an Android phone by USB"),
            AaEvent::Status(s) => status(&s),
            AaEvent::Disconnected(why) => {
                mic = None;
                status(&format!("Android Auto ended ({why})"));
            }
            AaEvent::Session(e) => match e {
                Event::Authenticated => status("Android Auto: authenticated"),
                Event::Connected { phone } => {
                    let _ = video.send(VideoInput::Reset);
                    info!("Android Auto connected: {phone:?}");
                    status(&match phone {
                        Some(p) => format!("Android Auto — {p}"),
                        None => "Android Auto".into(),
                    });
                }
                Event::Video(data) => {
                    if let Some(d) = &mut dump {
                        let _ = d.write_all(&data);
                    }
                    let _ = video.send(VideoInput::Data(data));
                }
                Event::Audio { stream, pcm } => {
                    if let Some(out) = &audio {
                        let (sample_rate, channels) = stream.format();
                        let fmt = AudioFormat {
                            sample_rate,
                            channels,
                        };
                        out.push(mixer_id(stream), fmt, &pcm);
                    }
                }
                Event::AudioStopped(s) => {
                    if let Some(out) = &audio {
                        out.stop_stream(mixer_id(s));
                    }
                }
                Event::Microphone(true) if mic.is_none() => {
                    let h = handle.clone();
                    mic = Microphone::start(move |pcm| h.send(Input::Microphone(pcm)))
                        .inspect_err(|e| warn!("microphone: {e:#}"))
                        .ok();
                }
                Event::Microphone(open) => {
                    if !open {
                        mic = None;
                    }
                }
                Event::ByeBye => {
                    debug!("phone said bye-bye");
                    mic = None;
                }
            },
        }
    }
}
