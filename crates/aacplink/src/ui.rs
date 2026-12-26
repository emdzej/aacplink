//! The window: shows the latest decoded frame letterboxed, turns mouse and keyboard
//! into touch and button input for the phone.

use std::{num::NonZeroU32, rc::Rc};

use aacplink_protocol::{Command, TouchAction};
use softbuffer::{Context, Surface};
use tracing::warn;
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition},
    event::{ElementState, KeyEvent, MouseButton, WindowEvent},
    event_loop::ActiveEventLoop,
    keyboard::{Key, NamedKey},
    window::{Window, WindowId},
};

use crate::video::FrameSlot;

/// Wakes the event loop from other threads.
#[derive(Debug)]
pub enum UiEvent {
    /// A new picture is in the frame slot.
    Frame,
    /// Connection state, shown in the title bar.
    Status(String),
    /// Now playing, shown in the title bar.
    NowPlaying(Option<String>),
    /// Stream ended (file playback) or the session stopped.
    Quit,
}

/// Where user input goes. `None` (file playback) ignores it.
pub trait InputSink {
    fn touch(&self, action: TouchAction, x: f32, y: f32);
    fn command(&self, c: Command);
    /// The app is quitting: end the phone session.
    fn shutdown(&self) {}
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

type Surf = Surface<Rc<Window>, Rc<Window>>;

pub struct App {
    slot: FrameSlot,
    input: Option<Box<dyn InputSink>>,
    initial_size: LogicalSize<u32>,
    window: Option<Rc<Window>>,
    surface: Option<Surf>,
    status: String,
    now_playing: Option<String>,
    cursor: PhysicalPosition<f64>,
    touching: bool,
    /// Where the video was last drawn, in window pixels (for touch mapping).
    video_rect: Rect,
    /// Cached source column for each destination column of `video_rect`.
    xmap: Vec<usize>,
    xmap_key: (usize, usize),
}

impl App {
    pub fn new(
        slot: FrameSlot,
        input: Option<Box<dyn InputSink>>,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            slot,
            input,
            initial_size: LogicalSize::new(width, height),
            window: None,
            surface: None,
            status: "starting".into(),
            now_playing: None,
            cursor: PhysicalPosition::default(),
            touching: false,
            video_rect: Rect::default(),
            xmap: Vec::new(),
            xmap_key: (0, 0),
        }
    }

    fn update_title(&self) {
        if let Some(w) = &self.window {
            let mut t = format!("aacplink — {}", self.status);
            if let Some(np) = &self.now_playing {
                t.push_str(" — ");
                t.push_str(np);
            }
            w.set_title(&t);
        }
    }

    fn draw(&mut self) {
        let (Some(window), Some(surface)) = (&self.window, &mut self.surface) else {
            return;
        };
        let size = window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return;
        };
        if let Err(e) = surface.resize(w, h) {
            warn!("surface resize: {e}");
            return;
        }
        let mut buf = match surface.buffer_mut() {
            Ok(b) => b,
            Err(e) => {
                warn!("surface buffer: {e}");
                return;
            }
        };
        let (w, h) = (w.get() as usize, h.get() as usize);
        let frame = self.slot.lock().unwrap();
        if frame.width == 0 {
            buf.fill(0x0010_1012);
            drop(frame);
            let _ = buf.present();
            return;
        }
        let (fw, fh) = (frame.width, frame.height);
        // Letterbox: largest rect with the video's aspect ratio that fits.
        let (dw, dh) = if w * fh <= h * fw {
            (w, (w * fh / fw).max(1))
        } else {
            ((h * fw / fh).max(1), h)
        };
        let rect = Rect {
            x: (w - dw) / 2,
            y: (h - dh) / 2,
            w: dw,
            h: dh,
        };
        if self.xmap_key != (dw, fw) {
            self.xmap = (0..dw).map(|x| x * fw / dw).collect();
            self.xmap_key = (dw, fw);
        }
        self.video_rect = rect;

        for y in 0..h {
            let row = &mut buf[y * w..(y + 1) * w];
            if y < rect.y || y >= rect.y + rect.h {
                row.fill(0);
                continue;
            }
            row[..rect.x].fill(0);
            row[rect.x + rect.w..].fill(0);
            let sy = (y - rect.y) * fh / rect.h;
            let src = &frame.pixels[sy * fw..(sy + 1) * fw];
            for (d, &sx) in row[rect.x..rect.x + rect.w].iter_mut().zip(&self.xmap) {
                *d = src[sx];
            }
        }
        drop(frame);
        if let Err(e) = buf.present() {
            warn!("present: {e}");
        }
    }

    /// Window position to normalised video coordinates.
    fn to_video(&self, p: PhysicalPosition<f64>) -> Option<(f32, f32)> {
        let r = self.video_rect;
        if r.w == 0 {
            return None;
        }
        let x = (p.x as f32 - r.x as f32) / r.w as f32;
        let y = (p.y as f32 - r.y as f32) / r.h as f32;
        Some((x, y))
    }

    fn touch(&mut self, action: TouchAction) {
        let (Some(input), Some((x, y))) = (&self.input, self.to_video(self.cursor)) else {
            return;
        };
        let inside = (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y);
        match action {
            TouchAction::Down if !inside => return,
            TouchAction::Down => self.touching = true,
            TouchAction::Move if !self.touching => return,
            TouchAction::Up if !self.touching => return,
            TouchAction::Up => self.touching = false,
            TouchAction::Move => {}
        }
        input.touch(action, x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
    }

    fn key(&self, event: &KeyEvent) {
        let Some(input) = &self.input else { return };
        let pressed = event.state == ElementState::Pressed;
        // Enter maps to the knob's press and release.
        if let Key::Named(NamedKey::Enter) = event.logical_key {
            if !event.repeat {
                input.command(if pressed {
                    Command::SelectDown
                } else {
                    Command::SelectUp
                });
            }
            return;
        }
        if !pressed {
            return;
        }
        let c = match &event.logical_key {
            Key::Named(NamedKey::ArrowLeft) => Command::Left,
            Key::Named(NamedKey::ArrowRight) => Command::Right,
            Key::Named(NamedKey::ArrowUp) => Command::Up,
            Key::Named(NamedKey::ArrowDown) => Command::Down,
            Key::Named(NamedKey::Escape | NamedKey::Backspace) => Command::Back,
            Key::Named(NamedKey::Space) => Command::PlayOrPause,
            Key::Character(s) => match s.as_str() {
                "h" => Command::Home,
                "n" => Command::Next,
                "p" => Command::Prev,
                "s" => Command::Siri,
                "a" => Command::AcceptPhone,
                "r" => Command::RejectPhone,
                "f" => Command::Frame,
                "d" => Command::EnableNightMode,
                "l" => Command::DisableNightMode,
                _ => return,
            },
            _ => return,
        };
        input.command(c);
    }
}

impl ApplicationHandler<UiEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("aacplink")
            .with_inner_size(self.initial_size);
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                warn!("create window: {e}");
                event_loop.exit();
                return;
            }
        };
        let surface = Context::new(window.clone()).and_then(|c| Surface::new(&c, window.clone()));
        match surface {
            Ok(s) => self.surface = Some(s),
            Err(e) => {
                warn!("create surface: {e}");
                event_loop.exit();
                return;
            }
        }
        self.window = Some(window);
        self.update_title();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UiEvent) {
        match event {
            UiEvent::Frame => {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            UiEvent::Status(s) => {
                self.status = s;
                self.update_title();
            }
            UiEvent::NowPlaying(n) => {
                self.now_playing = n;
                self.update_title();
            }
            UiEvent::Quit => event_loop.exit(),
        }
    }

    /// Runs however the app quits: window closed, Cmd+Q, Ctrl+C.
    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(input) = &self.input {
            input.shutdown();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(_) => {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = position;
                self.touch(TouchAction::Move);
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => self.touch(match state {
                ElementState::Pressed => TouchAction::Down,
                ElementState::Released => TouchAction::Up,
            }),
            WindowEvent::KeyboardInput { event, .. } => self.key(&event),
            _ => {}
        }
    }
}
