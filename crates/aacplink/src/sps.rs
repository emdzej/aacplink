//! Reads the one field of the H.264 sequence parameter set that the decoder doesn't expose.

/// MSB-first bit reader over a NAL payload with emulation prevention bytes removed.
struct Bits {
    data: Vec<u8>,
    pos: usize,
}

impl Bits {
    fn new(nal: &[u8]) -> Self {
        let mut data = Vec::with_capacity(nal.len());
        let mut zeros = 0;
        for &b in nal {
            if zeros >= 2 && b == 3 {
                zeros = 0;
                continue;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            data.push(b);
        }
        Self { data, pos: 0 }
    }

    fn bit(&mut self) -> Option<bool> {
        let byte = self.data.get(self.pos / 8)?;
        let bit = byte >> (7 - self.pos % 8) & 1;
        self.pos += 1;
        Some(bit == 1)
    }

    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0, |v, _| Some(v << 1 | self.bit()? as u32))
    }

    /// Exp-Golomb code. Signed values are only ever skipped, so this serves for both.
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.bit()? {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1 << zeros) - 1 + self.bits(zeros)?)
    }
}

/// `video_full_range_flag` of an SPS, starting at its `profile_idc` byte. `None` if the
/// stream doesn't say (which means limited range) or the SPS can't be parsed.
pub fn full_range(sps: &[u8]) -> Option<bool> {
    let mut b = Bits::new(sps);
    let profile = b.bits(8)?;
    b.bits(16)?; // constraint flags, level
    b.ue()?; // id
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128) {
        if b.ue()? == 3 {
            b.bit()?;
        }
        b.ue()?; // luma bit depth
        b.ue()?; // chroma bit depth
        b.bit()?;
        if b.bit()? {
            return None; // scaling matrices: not used by phones
        }
    }
    b.ue()?; // log2_max_frame_num
    match b.ue()? {
        0 => {
            b.ue()?;
        }
        1 => {
            b.bit()?;
            b.ue()?;
            b.ue()?;
            for _ in 0..b.ue()? {
                b.ue()?;
            }
        }
        _ => {}
    }
    b.ue()?; // reference frames
    b.bit()?;
    b.ue()?; // width
    b.ue()?; // height
    if !b.bit()? {
        b.bit()?;
    }
    b.bit()?;
    if b.bit()? {
        for _ in 0..4 {
            b.ue()?; // cropping
        }
    }
    if !b.bit()? {
        return None; // no VUI
    }
    if b.bit()? && b.bits(8)? == 255 {
        b.bits(32)?; // explicit aspect ratio
    }
    if b.bit()? {
        b.bit()?; // overscan
    }
    if !b.bit()? {
        return None; // no video signal type
    }
    b.bits(3)?;
    b.bit()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From an iPhone's CarPlay stream, 1280x720.
    const IPHONE: [u8; 23] = [
        0x64, 0x00, 0x1f, 0xac, 0x13, 0x14, 0x50, 0x14, 0x01, 0x6e, 0x9b, 0x80, 0x86, 0x83, 0x03,
        0x68, 0x22, 0x11, 0x96, 0x00, 0x00, 0x00, 0x01,
    ];

    #[test]
    fn iphone_is_full_range() {
        assert_eq!(full_range(&IPHONE), Some(true));
    }

    #[test]
    fn truncated_sps_is_none() {
        for n in 0..8 {
            assert_eq!(full_range(&IPHONE[..n]), None);
        }
    }
}
