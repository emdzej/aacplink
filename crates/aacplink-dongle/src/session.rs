use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use aacplink_protocol::{Command, Incoming, Outgoing, PhoneType, SessionConfig, startup_sequence};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};
use rusb::Context;
use tracing::{info, warn};

use crate::{Dongle, Result};

const POLL: Duration = Duration::from_millis(500);
const HEARTBEAT: Duration = Duration::from_secs(2);
const WIFI_CONNECT_AFTER: Duration = Duration::from_secs(1);
const PAIR_AFTER: Duration = Duration::from_secs(15);
/// Longest wait for the session thread to close the adapter (a read may be pending).
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_CONSECUTIVE_ERRORS: u32 = 5;

#[derive(Debug)]
pub enum Event {
    /// No adapter on the bus; still looking.
    Searching,
    /// Adapter opened and initialised; waiting for a phone.
    Connected,
    /// Adapter went away (unplugged, USB error). The session will look for it again.
    Disconnected(String),
    Message(Incoming),
}

/// Sends input to the adapter. Call `stop()` to end the session.
#[derive(Clone)]
pub struct SessionHandle {
    tx: Sender<Outgoing>,
    stop: Arc<AtomicBool>,
    /// Disconnects when the session thread ends.
    done: Receiver<()>,
}

impl SessionHandle {
    /// Queue a message. Messages sent while no adapter is connected are dropped.
    pub fn send(&self, msg: Outgoing) {
        let _ = self.tx.send(msg);
    }

    pub fn command(&self, c: Command) {
        self.send(Outgoing::Command(c));
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// `stop()`, then wait until the phone is disconnected and the adapter closed.
    pub fn shutdown(&self) {
        self.stop();
        if self.done.recv_timeout(SHUTDOWN_TIMEOUT) == Err(RecvTimeoutError::Timeout) {
            warn!("adapter did not close in time");
        }
    }
}

pub struct Session;

impl Session {
    /// Start the session thread. Events arrive on the returned receiver until `stop()`.
    pub fn spawn(config: SessionConfig) -> (SessionHandle, Receiver<Event>) {
        let (cmd_tx, cmd_rx) = unbounded();
        let (ev_tx, ev_rx) = unbounded();
        let stop = Arc::new(AtomicBool::new(false));
        let (done_tx, done) = bounded(0);
        let s = stop.clone();
        thread::Builder::new()
            .name("dongle".into())
            .spawn(move || {
                let _done = done_tx;
                supervise(config, cmd_rx, ev_tx, s)
            })
            .expect("spawn dongle thread");
        (
            SessionHandle {
                tx: cmd_tx,
                stop,
                done,
            },
            ev_rx,
        )
    }
}

fn supervise(
    config: SessionConfig,
    cmd_rx: Receiver<Outgoing>,
    ev: Sender<Event>,
    stop: Arc<AtomicBool>,
) {
    let ctx = match Context::new() {
        Ok(c) => c,
        Err(e) => {
            let _ = ev.send(Event::Disconnected(format!("libusb init failed: {e}")));
            return;
        }
    };
    let mut announced_search = false;
    while !stop.load(Ordering::Relaxed) {
        // Input aimed at a previous connection is stale.
        while cmd_rx.try_recv().is_ok() {}

        let dev = match Dongle::find(&ctx) {
            Ok(Some(d)) => d,
            Ok(None) => {
                if !announced_search {
                    info!("waiting for adapter");
                    let _ = ev.send(Event::Searching);
                    announced_search = true;
                }
                thread::sleep(POLL);
                continue;
            }
            Err(e) => {
                warn!("USB enumeration failed: {e}");
                thread::sleep(POLL);
                continue;
            }
        };
        announced_search = false;

        let reason = match run_connection(&ctx, &dev, &config, &cmd_rx, &ev, &stop) {
            Ok(()) => "stopped".to_string(),
            Err(e) => e.to_string(),
        };
        if stop.load(Ordering::Relaxed) {
            break;
        }
        warn!("adapter disconnected: {reason}");
        let _ = ev.send(Event::Disconnected(reason));
        thread::sleep(Duration::from_secs(1));
    }
}

fn run_connection(
    ctx: &Context,
    dev: &rusb::Device<Context>,
    config: &SessionConfig,
    cmd_rx: &Receiver<Outgoing>,
    ev: &Sender<Event>,
    stop: &Arc<AtomicBool>,
) -> Result<()> {
    info!("resetting adapter");
    Dongle::reset(dev)?;
    // It re-enumerates after the reset; wait for it to come back.
    let deadline = Instant::now() + Duration::from_secs(10);
    thread::sleep(Duration::from_millis(1500));
    let dev = loop {
        if let Some(d) = Dongle::find(ctx)? {
            break d;
        }
        if Instant::now() > deadline || stop.load(Ordering::Relaxed) {
            return Err(rusb::Error::NoDevice.into());
        }
        thread::sleep(Duration::from_millis(250));
    };
    // Opening immediately after it reappears is flaky on macOS.
    thread::sleep(Duration::from_millis(500));
    let dongle = Arc::new(Dongle::open(&dev)?);

    for m in startup_sequence(config, now_ms()) {
        dongle.send(&m)?;
    }
    let _ = ev.send(Event::Connected);

    let alive = Arc::new(AtomicBool::new(true));
    let phone: Arc<Mutex<Option<PhoneType>>> = Arc::default();
    let writer = {
        let (d, a, p, rx, s) = (
            dongle.clone(),
            alive.clone(),
            phone.clone(),
            cmd_rx.clone(),
            stop.clone(),
        );
        thread::Builder::new()
            .name("dongle-tx".into())
            .spawn(move || writer_loop(&d, &rx, &a, &p, &s))
            .expect("spawn writer")
    };

    let mut errors = 0;
    let result = loop {
        if stop.load(Ordering::Relaxed) || !alive.load(Ordering::Relaxed) {
            break Ok(());
        }
        match dongle.recv(POLL) {
            Ok(Some(msg)) => {
                errors = 0;
                match &msg {
                    Incoming::Plugged { phone: p, wifi } => {
                        info!("phone plugged: {p:?} (wifi: {wifi:?})");
                        *phone.lock().unwrap() = Some(*p);
                    }
                    Incoming::Unplugged => {
                        info!("phone unplugged");
                        *phone.lock().unwrap() = None;
                    }
                    // Auto-reconnect to the remembered phone failed: open pairing right
                    // away instead of waiting for the fallback timer.
                    Incoming::Command(Command::DeviceNotFound)
                        if phone.lock().unwrap().is_none() =>
                    {
                        info!("remembered phone not found, entering pairing mode");
                        dongle.send(&Outgoing::Command(Command::WifiPair))?;
                    }
                    Incoming::Bluetooth(state) => info!("Bluetooth: {state:?}"),
                    _ => {}
                }
                if ev.send(Event::Message(msg)).is_err() {
                    break Ok(()); // nobody listens any more
                }
            }
            Ok(None) => {}
            Err(crate::Error::Usb(e @ (rusb::Error::NoDevice | rusb::Error::Io))) => {
                break Err(e.into());
            }
            Err(e) => {
                errors += 1;
                warn!("read error {errors}/{MAX_CONSECUTIVE_ERRORS}: {e}");
                if errors >= MAX_CONSECUTIVE_ERRORS {
                    break Err(e);
                }
            }
        }
    };
    alive.store(false, Ordering::Relaxed);
    let _ = writer.join();
    if stop.load(Ordering::Relaxed) {
        // Say goodbye, or the adapter keeps the old session and is slow to reconnect.
        info!("closing adapter");
        for m in [Outgoing::DisconnectPhone, Outgoing::CloseDongle] {
            if let Err(e) = dongle.send(&m) {
                warn!("close adapter: {e}");
                break;
            }
        }
    }
    result
}

fn writer_loop(
    dongle: &Dongle,
    rx: &Receiver<Outgoing>,
    alive: &AtomicBool,
    phone: &Mutex<Option<PhoneType>>,
    stop: &AtomicBool,
) {
    let start = Instant::now();
    let mut next_heartbeat = start + HEARTBEAT;
    let mut wifi_connect_sent = false;
    let mut pair_sent = false;
    let mut ever_plugged = false;

    while alive.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        ever_plugged |= phone.lock().unwrap().is_some();

        let mut timed: Vec<Outgoing> = Vec::new();
        if now >= next_heartbeat {
            timed.push(Outgoing::HeartBeat);
            next_heartbeat = now + HEARTBEAT;
        }
        if !wifi_connect_sent && now >= start + WIFI_CONNECT_AFTER {
            timed.push(Outgoing::Command(Command::WifiConnect));
            wifi_connect_sent = true;
        }
        if !pair_sent && !ever_plugged && now >= start + PAIR_AFTER {
            info!("no phone yet, asking adapter to pair");
            timed.push(Outgoing::Command(Command::WifiPair));
            pair_sent = true;
        }

        let queued = match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                // The app dropped every handle: shut down.
                stop.store(true, Ordering::Relaxed);
                None
            }
        };
        for m in timed.iter().chain(queued.iter()) {
            if let Err(e) = dongle.send(m) {
                warn!("write failed: {e}");
                alive.store(false, Ordering::Relaxed);
                return;
            }
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
