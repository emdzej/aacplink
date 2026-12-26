//! Decode a recorded Annex-B file with different OpenH264 settings and report errors,
//! pictures out, how many inputs gave no picture, and time per picture.
//! `cargo run --release --example h264bench -- session.h264`
use openh264::{
    OpenH264API,
    decoder::{Decoder, DecoderConfig, Flush},
    formats::YUVSource,
};
use std::time::Instant;

/// Split into access units: SPS/PPS/SEI stay with the slice that follows them.
fn access_units(s: &[u8], join_headers: bool) -> Vec<&[u8]> {
    let mut starts = vec![];
    let mut i = 0;
    while i + 3 < s.len() {
        if s[i..i + 3] == [0, 0, 1] {
            starts.push((
                if i > 0 && s[i - 1] == 0 { i - 1 } else { i },
                s[i + 3] & 31,
            ));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = vec![];
    let mut begin = None;
    for (n, &(p, t)) in starts.iter().enumerate() {
        let end = starts.get(n + 1).map_or(s.len(), |x| x.0);
        let b = *begin.get_or_insert(p);
        if matches!(t, 1 | 5) || (!join_headers && t == 8) {
            out.push(&s[b..end]);
            begin = None;
        }
    }
    out
}

/// High (100) -> Scalable Baseline (83) in every SPS.
fn relabel_sps(au: &mut [u8]) {
    for i in 0..au.len().saturating_sub(4) {
        if au[i..i + 3] == [0, 0, 1] && au[i + 3] & 31 == 7 && au[i + 4] == 100 {
            au[i + 4] = 83;
        }
    }
}

fn hash(y: &impl YUVSource) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let ((w, h), (sy, su, sv)) = (y.dimensions(), y.strides());
    let mut s = DefaultHasher::new();
    for r in 0..h {
        s.write(&y.y()[r * sy..r * sy + w]);
    }
    for r in 0..h / 2 {
        s.write(&y.u()[r * su..r * su + w / 2]);
        s.write(&y.v()[r * sv..r * sv + w / 2]);
    }
    s.finish()
}

fn main() {
    let data = std::fs::read(std::env::args().nth(1).expect("file")).unwrap();
    // Second argument: write the pictures as raw I420, to compare with another decoder.
    if let Some(out) = std::env::args().nth(2) {
        use std::io::Write;
        let mut f = std::io::BufWriter::new(std::fs::File::create(out).unwrap());
        let cfg = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
        let mut d = Decoder::with_api_config(OpenH264API::from_source(), cfg).unwrap();
        for au in access_units(&data, true) {
            let mut au = au.to_vec();
            if std::env::var_os("NO_RELABEL").is_none() {
                relabel_sps(&mut au);
            }
            if let Ok(Some(y)) = d.decode(&au) {
                let ((w, h), (sy, su, sv)) = (y.dimensions(), y.strides());
                for (p, s, w, h) in [
                    (y.y(), sy, w, h),
                    (y.u(), su, w / 2, h / 2),
                    (y.v(), sv, w / 2, h / 2),
                ] {
                    for r in 0..h {
                        f.write_all(&p[r * s..r * s + w]).unwrap();
                    }
                }
            }
        }
        return;
    }
    let mut reference: Vec<u64> = vec![];
    for (name, flush, join, relabel) in [
        ("no flush", false, true, false),
        ("flush", true, true, false),
        ("no flush, relabelled", false, true, true),
        ("  same, headers apart", false, false, true),
    ] {
        let mut hashes = vec![];
        let cfg = DecoderConfig::new().flush_after_decode(if flush {
            Flush::Flush
        } else {
            Flush::NoFlush
        });
        let mut d = Decoder::with_api_config(OpenH264API::from_source(), cfg).unwrap();
        let (mut ok, mut none, mut err, mut worst) = (0, 0, 0, 0f32);
        let t0 = Instant::now();
        for au in access_units(&data, join) {
            let t = Instant::now();
            let mut au = au.to_vec();
            if relabel {
                relabel_sps(&mut au);
            }
            match d.decode(&au) {
                Ok(Some(y)) => {
                    ok += 1;
                    hashes.push(hash(&y));
                }
                Ok(None) => none += 1,
                Err(_) => err += 1,
            }
            worst = worst.max(t.elapsed().as_secs_f32() * 1e3);
        }
        println!(
            "{name:24} pictures {ok:5}  none {none:4}  errors {err:3}  avg {:.2} ms  worst {worst:.1} ms",
            t0.elapsed().as_secs_f32() * 1e3 / ok.max(1) as f32
        );
        if reference.is_empty() {
            reference = hashes;
        } else {
            let same = reference
                .iter()
                .zip(&hashes)
                .filter(|(a, b)| a == b)
                .count();
            println!(
                "{:24} {same} of {} pictures identical to \"no flush\"",
                "",
                reference.len()
            );
        }
    }
}
