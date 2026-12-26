//! Decode an Annex-B file with VideoToolbox and write the pictures as raw BGRA (`bgr0`),
//! to compare with another decoder: `vtcheck session.h264 out.raw`.
#[cfg(target_os = "macos")]
#[path = "../src/vt.rs"]
mod vt;

#[cfg(target_os = "macos")]
fn main() {
    use std::{io::Write, time::Instant};
    let mut args = std::env::args().skip(1);
    let data = std::fs::read(args.next().expect("input")).unwrap();
    let mut out =
        std::io::BufWriter::new(std::fs::File::create(args.next().expect("output")).unwrap());
    let mut starts: Vec<usize> = data
        .windows(3)
        .enumerate()
        .filter(|(_, w)| *w == [0, 0, 1])
        .map(|(i, _)| i + 3)
        .collect();
    starts.push(data.len() + 3);
    let (mut d, mut px) = (vt::Decoder::default(), Vec::new());
    let (mut ok, mut err, mut ms, mut worst) = (0, 0, 0f32, 0f32);
    for s in starts.windows(2) {
        let mut nal = &data[s[0]..s[1] - 3];
        while let [rest @ .., 0] = nal {
            nal = rest;
        }
        let t = Instant::now();
        match d.decode(std::iter::once(nal), &mut px) {
            Ok(Some(_)) => {
                let e = t.elapsed().as_secs_f32() * 1e3;
                (ok, ms, worst) = (ok + 1, ms + e, worst.max(e));
                let bytes: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
                out.write_all(&bytes).unwrap();
            }
            Ok(None) => {}
            Err(e) => {
                err += 1;
                eprintln!("{e}");
            }
        }
    }
    eprintln!(
        "{ok} pictures, {err} errors, avg {:.2} ms, worst {worst:.1} ms",
        ms / ok.max(1) as f32
    );
}

#[cfg(not(target_os = "macos"))]
fn main() {}
