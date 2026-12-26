//! Hardware probe: start the adapter, then send the commands given as arguments, one
//! every few seconds, printing everything the adapter says.
//! Arguments: `cmd:N` (Command N), `type:N[:text]` (raw message type, optional text payload),
//! `sleep:S`.
use std::{
    thread,
    time::{Duration, Instant},
};

use aacplink_dongle::Dongle;
use aacplink_protocol::{
    Command, Header, Incoming, MessageType, Outgoing, SessionConfig, startup_sequence,
};

fn raw(kind: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = Header {
        kind: MessageType::from(kind),
        len: payload.len() as u32,
    }
    .encode()
    .to_vec();
    v.extend_from_slice(payload);
    v
}

fn main() {
    let ctx = rusb::Context::new().unwrap();
    let dev = Dongle::find(&ctx).unwrap().expect("adapter");
    Dongle::reset(&dev).unwrap();
    thread::sleep(Duration::from_secs(3));
    let dev = Dongle::find(&ctx).unwrap().expect("adapter after reset");
    let d = std::sync::Arc::new(Dongle::open(&dev).unwrap());
    let t0 = Instant::now();
    let r = d.clone();
    thread::spawn(move || {
        loop {
            match r.recv(Duration::from_millis(500)) {
                Ok(Some(Incoming::Video(_))) => {}
                Ok(Some(m)) => println!("{:6.1}s  IN  {m:?}", t0.elapsed().as_secs_f32()),
                Ok(None) => {}
                Err(e) => {
                    println!("read error {e}");
                    thread::sleep(Duration::from_millis(200));
                }
            }
        }
    });
    for m in startup_sequence(&SessionConfig::default(), 0) {
        d.send(&m).unwrap();
    }
    let hb = d.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(2));
            let _ = hb.send(&Outgoing::HeartBeat);
        }
    });
    thread::sleep(Duration::from_secs(1));
    d.send(&Outgoing::Command(Command::WifiConnect)).unwrap();
    _ = &ctx;
    for a in std::env::args().skip(1) {
        let parts: Vec<&str> = a.splitn(3, ':').collect();
        match parts[0] {
            "sleep" => {
                thread::sleep(Duration::from_secs(parts[1].parse().unwrap()));
                continue;
            }
            "cmd" => {
                let n: u32 = parts[1].parse().unwrap();
                d.send(&Outgoing::Command(Command::from(n))).unwrap();
            }
            "type" => {
                let n: u32 = parts[1].parse().unwrap();
                let mut p = parts
                    .get(2)
                    .map(|s| s.as_bytes().to_vec())
                    .unwrap_or_default();
                if !p.is_empty() {
                    p.push(0);
                }
                // Raw write through a one-off handle is not exposed; reuse SendFile-free path:
                d.send_raw(&raw(n, &p)).unwrap();
            }
            _ => panic!("bad arg {a}"),
        }
        println!("{:6.1}s  OUT {a}", t0.elapsed().as_secs_f32());
    }
}
