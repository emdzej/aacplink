//! H.264 decoding with Apple's VideoToolbox (hardware). Unlike OpenH264 it handles the
//! long-term reference pictures an iPhone's CarPlay stream uses.

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
};

use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime,
    CMVideoFormatDescriptionCreateFromH264ParameterSets, kCMBlockBufferAssureMemoryNowFlag,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_32BGRA,
};
use objc2_video_toolbox::{
    VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionOutputCallbackRecord,
    VTDecompressionSession,
};

/// A VideoToolbox / Core Media error code.
#[derive(Debug)]
pub struct Error(&'static str, i32);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "VideoToolbox {}: {}", self.0, self.1)
    }
}

fn check(what: &'static str, status: i32) -> Result<(), Error> {
    if status == 0 {
        Ok(())
    } else {
        Err(Error(what, status))
    }
}

/// Takes ownership of a "Create rule" out-pointer.
fn created<T: objc2_core_foundation::Type>(
    what: &'static str,
    p: *mut T,
) -> Result<CFRetained<T>, Error> {
    let p = NonNull::new(p).ok_or(Error(what, 0))?;
    // SAFETY: the create functions return a +1 reference that we now own.
    Ok(unsafe { CFRetained::from_raw(p) })
}

struct Session {
    session: CFRetained<VTDecompressionSession>,
    format: CFRetained<CMFormatDescription>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: valid session, not used afterwards.
        unsafe { self.session.invalidate() };
    }
}

#[derive(Default)]
pub struct Decoder {
    sps: Vec<u8>,
    pps: Vec<u8>,
    session: Option<Session>,
}

/// Where the output callback puts the picture of the current `decode_frame` call.
#[derive(Default)]
struct Output {
    status: i32,
    image: Option<CFRetained<CVImageBuffer>>,
}

unsafe extern "C-unwind" fn on_picture(
    _: *mut c_void,
    output: *mut c_void,
    status: i32,
    _: VTDecodeInfoFlags,
    image: *mut CVImageBuffer,
    _: CMTime,
    _: CMTime,
) {
    // SAFETY: `output` is the `Output` on `decode`'s stack; decoding is synchronous, so
    // this runs before `decode_frame` returns. The image is only borrowed: retain it.
    unsafe {
        let output = &mut *output.cast::<Output>();
        output.status = status;
        output.image = NonNull::new(image).map(|p| CFRetained::retain(p));
    }
}

impl Decoder {
    /// Decode the NAL units (without start codes) of at most one picture. Fills `pixels`
    /// with `0x00RRGGBB` and returns its width and height if there was one.
    pub fn decode<'a>(
        &mut self,
        nals: impl Iterator<Item = &'a [u8]>,
        pixels: &mut Vec<u32>,
    ) -> Result<Option<(usize, usize)>, Error> {
        // VideoToolbox wants each NAL prefixed by its length instead of a start code.
        let mut picture = Vec::new();
        for nal in nals {
            let Some(first) = nal.first() else { continue };
            let set = match first & 0x1F {
                1 | 5 => {
                    picture.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    picture.extend_from_slice(nal);
                    continue;
                }
                7 => &mut self.sps,
                8 => &mut self.pps,
                _ => continue,
            };
            if set != nal {
                *set = nal.to_vec();
                self.session = None;
            }
        }
        if picture.is_empty() || self.sps.is_empty() || self.pps.is_empty() {
            return Ok(None);
        }
        let session = match &mut self.session {
            Some(s) => s,
            none => none.insert(Session::new(&self.sps, &self.pps)?),
        };
        let result = session.decode(&picture, pixels);
        if result.is_err() {
            // The session may be dead (sleep, GPU reset); the next key frame starts afresh.
            self.session = None;
        }
        result
    }
}

impl Session {
    fn new(sps: &[u8], pps: &[u8]) -> Result<Self, Error> {
        let sets = [
            NonNull::from(sps).cast::<u8>(),
            NonNull::from(pps).cast::<u8>(),
        ];
        let sizes = [sps.len(), pps.len()];
        let mut format: *const CMFormatDescription = ptr::null();
        // SAFETY: both arrays have two entries that outlive the call.
        check("format", unsafe {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                2,
                NonNull::from(&sets).cast(),
                NonNull::from(&sizes).cast(),
                4,
                NonNull::from(&mut format),
            )
        })?;
        let format = created("format", format.cast_mut())?;

        let bgra = CFNumber::new_i32(kCVPixelFormatType_32BGRA as i32);
        // SAFETY: a constant exported by Core Video.
        let key: &CFString = unsafe { kCVPixelBufferPixelFormatTypeKey };
        let attributes = CFDictionary::from_slices(&[key], &[&*bgra]);
        let callback = VTDecompressionOutputCallbackRecord {
            decompressionOutputCallback: Some(on_picture),
            decompressionOutputRefCon: ptr::null_mut(),
        };
        let mut session = ptr::null_mut();
        // SAFETY: the callback matches the contract described at `on_picture`.
        check("session", unsafe {
            VTDecompressionSession::create(
                None,
                &format,
                None,
                Some(attributes.as_opaque()),
                &callback,
                NonNull::from(&mut session),
            )
        })?;
        Ok(Self {
            session: created("session", session)?,
            format,
        })
    }

    fn decode(
        &self,
        picture: &[u8],
        pixels: &mut Vec<u32>,
    ) -> Result<Option<(usize, usize)>, Error> {
        let len = picture.len();
        let mut block = ptr::null_mut();
        // SAFETY: asks Core Media to allocate `len` bytes, then copies exactly that many.
        let block = unsafe {
            check(
                "block",
                CMBlockBuffer::create_with_memory_block(
                    None,
                    ptr::null_mut(),
                    len,
                    None,
                    ptr::null(),
                    0,
                    len,
                    kCMBlockBufferAssureMemoryNowFlag,
                    NonNull::from(&mut block),
                ),
            )?;
            let block = created("block", block)?;
            check(
                "copy",
                CMBlockBuffer::replace_data_bytes(NonNull::from(picture).cast(), &block, 0, len),
            )?;
            block
        };
        let mut sample = ptr::null_mut();
        // SAFETY: one sample of `len` bytes, no timing information.
        check("sample", unsafe {
            CMSampleBuffer::create_ready(
                None,
                Some(&block),
                Some(&self.format),
                1,
                0,
                ptr::null(),
                1,
                &len,
                NonNull::from(&mut sample),
            )
        })?;
        let sample = created("sample", sample)?;

        let mut output = Output::default();
        // SAFETY: no asynchronous flag, so `output` is only used during this call.
        check("decode", unsafe {
            self.session.decode_frame(
                &sample,
                VTDecodeFrameFlags::empty(),
                (&raw mut output).cast(),
                ptr::null_mut(),
            )
        })?;
        check("decode", output.status)?;
        output.image.map(|i| copy_pixels(&i, pixels)).transpose()
    }
}

fn copy_pixels(image: &CVImageBuffer, pixels: &mut Vec<u32>) -> Result<(usize, usize), Error> {
    let flags = CVPixelBufferLockFlags::ReadOnly;
    // SAFETY: the base address is valid between lock and unlock, for `height` rows of
    // `stride` bytes, each starting with `width` 4-byte pixels.
    unsafe {
        check("lock", CVPixelBufferLockBaseAddress(image, flags))?;
        let (w, h) = (CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image));
        let stride = CVPixelBufferGetBytesPerRow(image);
        let base = CVPixelBufferGetBaseAddress(image).cast::<u8>().cast_const();
        pixels.clear();
        if !base.is_null() {
            pixels.reserve(w * h);
            for y in 0..h {
                let row = std::slice::from_raw_parts(base.add(y * stride).cast::<u32>(), w);
                // BGRA bytes are 0xAARRGGBB as a little-endian word.
                pixels.extend(row.iter().map(|p| p & 0x00FF_FFFF));
            }
        }
        CVPixelBufferUnlockBaseAddress(image, flags);
        if base.is_null() {
            return Err(Error("pixels", 0));
        }
        Ok((w, h))
    }
}
