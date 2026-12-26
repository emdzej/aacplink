//! Wired transport: switch an Android phone into Android Open Accessory (AOA) mode, then
//! run a [`HeadUnit`] over the accessory's bulk endpoints.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crossbeam_channel::{Receiver, Sender, unbounded};
use rusb::{Context, Device, DeviceHandle, Direction, TransferType, UsbContext};
use tracing::{debug, info, warn};

use crate::{
    Error, Result,
    headunit::{Event, HeadUnit, HeadUnitConfig, Touch},
};

const GOOGLE: u16 = 0x18D1;
/// AOA product ids (accessory, + ADB, + audio, ...).
const AOA_PIDS: std::ops::RangeInclusive<u16> = 0x2D00..=0x2D05;

/// Vendors of Android phones. We only send AOA requests to these, so other USB gear on
/// the machine never sees an unexpected vendor request.
const ANDROID_VENDORS: &[u16] = &[
    0x18D1, // Google
    0x04E8, // Samsung
    0x22B8, // Motorola
    0x1004, // LG
    0x0BB4, // HTC
    0x0FCE, // Sony
    0x12D1, // Huawei
    0x2717, // Xiaomi
    0x2A70, // OnePlus
    0x22D9, // OPPO / realme
    0x2D95, // vivo
    0x0B05, // ASUS
    0x2E04, // HMD / Nokia
    0x19D2, // ZTE
    0x17EF, // Lenovo
    0x2AE5, // Fairphone
    0x2B0E, // Nothing
    0x1EBF, // Honor
];

const ACC_GET_PROTOCOL: u8 = 51;
const ACC_SEND_STRING: u8 = 52;
const ACC_START: u8 = 53;
const CTRL_TIMEOUT: Duration = Duration::from_secs(1);
const IO_TIMEOUT: Duration = Duration::from_millis(20);

/// Identification strings. "Android Auto" as model makes the phone start Android Auto.
const AOA_STRINGS: [&str; 6] = [
    "Android",
    "Android Auto",
    "Android Auto",
    "2.0.1",
    "https://emdzej.pl",
    "HU-AACPLINK001",
];

/// What the app can send to a running session.
#[derive(Debug)]
pub enum Input {
    Touch(Touch, f32, f32),
    Key(i32),
    Rotate(i32),
    Microphone(Vec<i16>),
    Night(bool),
}

#[derive(Debug)]
pub enum AaEvent {
    /// No Android phone found yet.
    Searching,
    /// Human-readable progress.
    Status(String),
    /// The session ended; we will look for the phone again.
    Disconnected(String),
    Session(Event),
}

#[derive(Clone)]
pub struct AaHandle {
    tx: Sender<Input>,
    stop: Arc<AtomicBool>,
}

impl AaHandle {
    pub fn send(&self, i: Input) {
        let _ = self.tx.send(i);
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub struct AaSession;

impl AaSession {
    pub fn spawn(cfg: HeadUnitConfig) -> (AaHandle, Receiver<AaEvent>) {
        let (tx, rx) = unbounded();
        let (ev_tx, ev_rx) = unbounded();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        thread::Builder::new()
            .name("android-auto".into())
            .spawn(move || supervise(cfg, rx, ev_tx, s))
            .expect("spawn AA thread");
        (AaHandle { tx, stop }, ev_rx)
    }
}

fn supervise(cfg: HeadUnitConfig, rx: Receiver<Input>, ev: Sender<AaEvent>, stop: Arc<AtomicBool>) {
    let ctx = match Context::new() {
        Ok(c) => c,
        Err(e) => {
            let _ = ev.send(AaEvent::Disconnected(format!("libusb init failed: {e}")));
            return;
        }
    };
    let mut searching = false;
    while !stop.load(Ordering::Relaxed) {
        while rx.try_recv().is_ok() {}
        match find(&ctx) {
            Ok(Found::Accessory(dev)) => {
                searching = false;
                let _ = ev.send(AaEvent::Status("phone in accessory mode".into()));
                let why = match run(&dev, &cfg, &rx, &ev, &stop) {
                    Ok(()) => "session ended".to_string(),
                    Err(e) => e.to_string(),
                };
                warn!("Android Auto: {why}");
                let _ = ev.send(AaEvent::Disconnected(why));
                // Give the phone time to drop out of accessory mode before searching.
                thread::sleep(Duration::from_secs(2));
            }
            Ok(Found::Phone(dev)) => {
                searching = false;
                let _ = ev.send(AaEvent::Status("switching phone to accessory mode".into()));
                if let Err(e) = switch_to_accessory(&dev) {
                    warn!("AOA switch failed: {e}");
                    thread::sleep(Duration::from_secs(2));
                } else {
                    // The phone re-enumerates as 18d1:2d0x.
                    thread::sleep(Duration::from_millis(1500));
                }
            }
            Ok(Found::Nothing) => {
                if !searching {
                    info!("waiting for an Android phone");
                    let _ = ev.send(AaEvent::Searching);
                    searching = true;
                }
                thread::sleep(Duration::from_millis(500));
            }
            Err(e) => {
                warn!("USB enumeration: {e}");
                thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

enum Found {
    Accessory(Device<Context>),
    Phone(Device<Context>),
    Nothing,
}

fn find(ctx: &Context) -> Result<Found> {
    let mut phone = None;
    for dev in ctx.devices()?.iter() {
        let Ok(d) = dev.device_descriptor() else {
            continue;
        };
        if d.vendor_id() == GOOGLE && AOA_PIDS.contains(&d.product_id()) {
            return Ok(Found::Accessory(dev));
        }
        if phone.is_none() && ANDROID_VENDORS.contains(&d.vendor_id()) && d.class_code() != 0x09 {
            phone = Some(dev);
        }
    }
    Ok(phone.map_or(Found::Nothing, Found::Phone))
}

fn switch_to_accessory(dev: &Device<Context>) -> Result<()> {
    let h = dev.open()?;
    let vendor_in = rusb::request_type(
        Direction::In,
        rusb::RequestType::Vendor,
        rusb::Recipient::Device,
    );
    let vendor_out = rusb::request_type(
        Direction::Out,
        rusb::RequestType::Vendor,
        rusb::Recipient::Device,
    );
    let mut ver = [0u8; 2];
    h.read_control(vendor_in, ACC_GET_PROTOCOL, 0, 0, &mut ver, CTRL_TIMEOUT)?;
    let version = u16::from_le_bytes(ver);
    info!("phone supports AOA v{version}");
    if version == 0 {
        return Err(Error::Protocol(
            "phone does not support Android Open Accessory".into(),
        ));
    }
    for (i, s) in AOA_STRINGS.iter().enumerate() {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        h.write_control(vendor_out, ACC_SEND_STRING, 0, i as u16, &b, CTRL_TIMEOUT)?;
    }
    h.write_control(vendor_out, ACC_START, 0, 0, &[], CTRL_TIMEOUT)?;
    Ok(())
}

struct Accessory {
    h: DeviceHandle<Context>,
    iface: u8,
    ep_in: u8,
    ep_out: u8,
}

impl Accessory {
    fn open(dev: &Device<Context>) -> Result<Self> {
        let h = dev.open()?;
        let _ = h.set_auto_detach_kernel_driver(true);
        let config = dev.active_config_descriptor()?;
        // Interface 0 is the accessory (bulk in + out); others are ADB / audio.
        let alt = config
            .interfaces()
            .next()
            .and_then(|i| i.descriptors().next())
            .ok_or(Error::Protocol("accessory has no interface".into()))?;
        let mut ep_in = None;
        let mut ep_out = None;
        for ep in alt.endpoint_descriptors() {
            if ep.transfer_type() == TransferType::Bulk {
                match ep.direction() {
                    Direction::In => ep_in = ep_in.or(Some(ep.address())),
                    Direction::Out => ep_out = ep_out.or(Some(ep.address())),
                }
            }
        }
        let (Some(ep_in), Some(ep_out)) = (ep_in, ep_out) else {
            return Err(Error::Protocol("accessory has no bulk endpoints".into()));
        };
        let iface = alt.interface_number();
        h.claim_interface(iface)?;
        Ok(Self {
            h,
            iface,
            ep_in,
            ep_out,
        })
    }

    fn write(&self, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            let n = self
                .h
                .write_bulk(self.ep_out, data, Duration::from_secs(2))?;
            data = &data[n..];
        }
        Ok(())
    }
}

impl Drop for Accessory {
    fn drop(&mut self) {
        let _ = self.h.release_interface(self.iface);
    }
}

fn run(
    dev: &Device<Context>,
    cfg: &HeadUnitConfig,
    rx: &Receiver<Input>,
    ev: &Sender<AaEvent>,
    stop: &AtomicBool,
) -> Result<()> {
    let acc = Accessory::open(dev)?;
    let mut hu = HeadUnit::new(cfg.clone())?;
    hu.start();
    acc.write(&hu.take_outgoing())?;
    let mut buf = vec![0u8; 64 * 1024];
    let started = Instant::now();
    let mut authenticated = false;
    while !stop.load(Ordering::Relaxed) {
        match acc.h.read_bulk(acc.ep_in, &mut buf, IO_TIMEOUT) {
            Ok(n) => hu.receive(&buf[..n])?,
            Err(rusb::Error::Timeout) => {}
            Err(e) => return Err(e.into()),
        }
        for input in rx.try_iter() {
            match input {
                Input::Touch(a, x, y) => hu.touch(a, x, y),
                Input::Key(k) => hu.key(k),
                Input::Rotate(d) => hu.rotate(d),
                Input::Microphone(pcm) => hu.microphone(&pcm),
                Input::Night(n) => hu.set_night(n),
            }
        }
        hu.tick(Instant::now());
        let out = hu.take_outgoing();
        if !out.is_empty() {
            acc.write(&out)?;
        }
        for e in hu.events() {
            let bye = matches!(e, Event::ByeBye);
            authenticated |= matches!(e, Event::Authenticated);
            if !matches!(e, Event::Video(_) | Event::Audio { .. }) {
                debug!("AA event {e:?}");
            }
            if ev.send(AaEvent::Session(e)).is_err() || bye {
                return Ok(());
            }
        }
        if !authenticated && started.elapsed() > Duration::from_secs(15) {
            return Err(Error::Protocol(
                "no TLS session after 15 s: the phone probably rejected the head-unit certificate"
                    .into(),
            ));
        }
    }
    hu.bye();
    let _ = acc.write(&hu.take_outgoing());
    Ok(())
}
