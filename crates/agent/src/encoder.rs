//! Hardware H.264 encoding with VideoToolbox.
#![allow(non_upper_case_globals)]

use std::{
    ffi::c_void,
    ptr,
    sync::{Mutex, PoisonError},
    time::Instant,
};

use anyhow::{Context, Result, anyhow, ensure};

use crate::{h264, screen::Surface};

const CODEC_H264: u32 = u32::from_be_bytes(*b"avc1");
/// 4:2:0 in two planes with video range, what the encoder works with.
const PIXEL_FORMAT: u32 = u32::from_be_bytes(*b"420v");
const BITS_PER_SECOND: i32 = 20_000_000;
const FRAMES_PER_SECOND: i32 = 60;
/// The connection loses nothing, so key frames are only needed when the stream starts.
const KEY_FRAME_INTERVAL: i32 = 3600;

type CfRef = *const c_void;
type Callback = unsafe extern "C" fn(*mut c_void, *mut c_void, i32, u32, CfRef);

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

impl CMTime {
    const INVALID: Self = Self {
        value: 0,
        timescale: 0,
        flags: 0,
        epoch: 0,
    };

    fn micros(value: i64) -> Self {
        Self {
            value,
            timescale: 1_000_000,
            flags: 1, // valid
            epoch: 0,
        }
    }
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: CfRef;
    static kCFBooleanFalse: CfRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;

    fn CFRelease(object: CfRef);
    fn CFNumberCreate(allocator: CfRef, kind: isize, value: *const c_void) -> CfRef;
    fn CFDictionaryCreate(
        allocator: CfRef,
        keys: *const CfRef,
        values: *const CfRef,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CfRef;
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    static kCVPixelBufferIOSurfacePropertiesKey: CfRef;
    static kCVImageBufferYCbCrMatrix_ITU_R_601_4: CfRef;

    fn CVPixelBufferCreate(
        allocator: CfRef,
        width: usize,
        height: usize,
        format: u32,
        attributes: CfRef,
        output: *mut CfRef,
    ) -> i32;
    fn CVPixelBufferCreateWithIOSurface(
        allocator: CfRef,
        surface: *const c_void,
        attributes: CfRef,
        output: *mut CfRef,
    ) -> i32;
    fn CVPixelBufferGetWidth(buffer: CfRef) -> usize;
    fn CVPixelBufferGetHeight(buffer: CfRef) -> usize;
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMSampleBufferGetFormatDescription(sample: CfRef) -> CfRef;
    fn CMSampleBufferGetDataBuffer(sample: CfRef) -> CfRef;
    fn CMBlockBufferGetDataLength(block: CfRef) -> usize;
    fn CMBlockBufferCopyDataBytes(
        block: CfRef,
        offset: usize,
        length: usize,
        output: *mut c_void,
    ) -> i32;
    fn CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
        format: CfRef,
        index: usize,
        set: *mut *const u8,
        size: *mut usize,
        count: *mut usize,
        length_size: *mut i32,
    ) -> i32;
}

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    static kVTCompressionPropertyKey_RealTime: CfRef;
    static kVTCompressionPropertyKey_ProfileLevel: CfRef;
    static kVTCompressionPropertyKey_AllowFrameReordering: CfRef;
    static kVTCompressionPropertyKey_AverageBitRate: CfRef;
    static kVTCompressionPropertyKey_ExpectedFrameRate: CfRef;
    static kVTCompressionPropertyKey_MaxKeyFrameInterval: CfRef;
    static kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel: CfRef;
    static kVTPixelTransferPropertyKey_DestinationYCbCrMatrix: CfRef;

    fn VTSessionSetProperty(session: CfRef, key: CfRef, value: CfRef) -> i32;
    fn VTCompressionSessionCreate(
        allocator: CfRef,
        width: i32,
        height: i32,
        codec: u32,
        specification: CfRef,
        source_attributes: CfRef,
        data_allocator: CfRef,
        callback: Callback,
        context: *mut c_void,
        output: *mut CfRef,
    ) -> i32;
    fn VTCompressionSessionEncodeFrame(
        session: CfRef,
        image: CfRef,
        timestamp: CMTime,
        duration: CMTime,
        properties: CfRef,
        frame_context: *mut c_void,
        flags: *mut u32,
    ) -> i32;
    fn VTCompressionSessionCompleteFrames(session: CfRef, until: CMTime) -> i32;
    fn VTCompressionSessionInvalidate(session: CfRef);
    fn VTPixelTransferSessionCreate(allocator: CfRef, output: *mut CfRef) -> i32;
    fn VTPixelTransferSessionTransferImage(session: CfRef, from: CfRef, to: CfRef) -> i32;
    fn VTPixelTransferSessionInvalidate(session: CfRef);
}

/// An owned CoreFoundation object.
struct Cf(CfRef);

impl Cf {
    /// Runs a function that returns a status and stores a new object in its argument.
    fn create(what: &str, create: impl FnOnce(*mut CfRef) -> i32) -> Result<Self> {
        let mut object = ptr::null();
        check(what, create(&mut object))?;
        ensure!(!object.is_null(), "{what} returned nothing");
        Ok(Self(object))
    }

    fn number(value: i32) -> Self {
        const SINT32: isize = 3;
        // SAFETY: the value is an i32, as its type says.
        Self(unsafe { CFNumberCreate(ptr::null(), SINT32, (&raw const value).cast()) })
    }

    fn dictionary(entries: &[(CfRef, CfRef)]) -> Self {
        let (keys, values): (Vec<_>, Vec<_>) = entries.iter().copied().unzip();
        // SAFETY: both arrays have `entries.len()` CoreFoundation objects, which get retained.
        Self(unsafe {
            CFDictionaryCreate(
                ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                entries.len() as isize,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            )
        })
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: this owns one reference.
            unsafe { CFRelease(self.0) };
        }
    }
}

fn check(what: &str, status: i32) -> Result<()> {
    ensure!(status == 0, "{what} failed with status {status}");
    Ok(())
}

/// Where the callback leaves the picture that was just encoded.
type Slot = Mutex<Option<Result<Vec<u8>>>>;

pub struct Encoder {
    session: Cf,
    transfer: Cf,
    /// The picture being encoded, converted from the surface.
    picture: Cf,
    source_size: (usize, usize),
    slot: Box<Slot>,
    start: Instant,
}

impl Encoder {
    /// Encodes the surface and waits for the result. The encoder may choose to drop a picture, in
    /// which case this returns `None`.
    pub fn encode(
        current: &mut Option<Self>,
        surface: &Surface,
        max_height: usize,
    ) -> Result<Option<Vec<u8>>> {
        // SAFETY: `surface` is a valid IOSurface.
        let source = Cf::create("CVPixelBufferCreateWithIOSurface", |output| unsafe {
            CVPixelBufferCreateWithIOSurface(ptr::null(), surface.as_ptr(), ptr::null(), output)
        })?;
        // SAFETY: `source` is a pixel buffer.
        let size = unsafe {
            (
                CVPixelBufferGetWidth(source.0),
                CVPixelBufferGetHeight(source.0),
            )
        };
        if current.as_ref().is_none_or(|e| e.source_size != size) {
            *current = Some(Self::new(size, max_height)?);
        }
        let encoder = current.as_mut().context("there is no encoder")?;
        encoder.encode_buffer(&source)
    }

    fn new(source_size: (usize, usize), max_height: usize) -> Result<Self> {
        let (width, height) = h264::picture_size(source_size, max_height);
        ensure!(width > 0 && height > 0, "the screen has no size");
        let slot = Box::<Slot>::default();

        // SAFETY: every argument has the type that its function declares. The slot is boxed, so its
        // address stays valid until `drop` has invalidated the session.
        unsafe {
            let empty = Cf::dictionary(&[]);
            let attributes = Cf::dictionary(&[(kCVPixelBufferIOSurfacePropertiesKey, empty.0)]);
            let picture = Cf::create("CVPixelBufferCreate", |output| {
                CVPixelBufferCreate(
                    ptr::null(),
                    width,
                    height,
                    PIXEL_FORMAT,
                    attributes.0,
                    output,
                )
            })?;
            let transfer = Cf::create("VTPixelTransferSessionCreate", |output| {
                VTPixelTransferSessionCreate(ptr::null(), output)
            })?;
            let session = Cf::create("VTCompressionSessionCreate", |output| {
                VTCompressionSessionCreate(
                    ptr::null(),
                    width as i32,
                    height as i32,
                    CODEC_H264,
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    on_encoded,
                    (&raw const *slot).cast_mut().cast(),
                    output,
                )
            })?;
            let encoder = Self {
                session,
                transfer,
                picture,
                source_size,
                slot,
                start: Instant::now(),
            };

            // The client's decoder assumes this matrix.
            check(
                "setting the color matrix",
                VTSessionSetProperty(
                    encoder.transfer.0,
                    kVTPixelTransferPropertyKey_DestinationYCbCrMatrix,
                    kCVImageBufferYCbCrMatrix_ITU_R_601_4,
                ),
            )?;
            check(
                "setting the H.264 profile",
                encoder.set(
                    kVTCompressionPropertyKey_ProfileLevel,
                    kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel,
                ),
            )?;
            check(
                "disabling frame reordering",
                encoder.set(
                    kVTCompressionPropertyKey_AllowFrameReordering,
                    kCFBooleanFalse,
                ),
            )?;
            // These only tune the encoder, and not every one accepts them.
            encoder.set(kVTCompressionPropertyKey_RealTime, kCFBooleanTrue);
            for (key, value) in [
                (kVTCompressionPropertyKey_AverageBitRate, BITS_PER_SECOND),
                (
                    kVTCompressionPropertyKey_ExpectedFrameRate,
                    FRAMES_PER_SECOND,
                ),
                (
                    kVTCompressionPropertyKey_MaxKeyFrameInterval,
                    KEY_FRAME_INTERVAL,
                ),
            ] {
                encoder.set(key, Cf::number(value).0);
            }
            Ok(encoder)
        }
    }

    /// # Safety
    /// `key` must be a compression property and `value` an object of its type.
    unsafe fn set(&self, key: CfRef, value: CfRef) -> i32 {
        // SAFETY: guaranteed by the caller.
        unsafe { VTSessionSetProperty(self.session.0, key, value) }
    }

    fn encode_buffer(&mut self, source: &Cf) -> Result<Option<Vec<u8>>> {
        let timestamp = CMTime::micros(self.start.elapsed().as_micros() as i64);
        // SAFETY: all the objects are alive and have the types these functions declare.
        unsafe {
            // Scales, and also takes a snapshot so that the simulator cannot draw over it while it is encoded.
            check(
                "VTPixelTransferSessionTransferImage",
                VTPixelTransferSessionTransferImage(self.transfer.0, source.0, self.picture.0),
            )?;
            check(
                "VTCompressionSessionEncodeFrame",
                VTCompressionSessionEncodeFrame(
                    self.session.0,
                    self.picture.0,
                    timestamp,
                    CMTime::INVALID,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                ),
            )?;
            check(
                "VTCompressionSessionCompleteFrames",
                VTCompressionSessionCompleteFrames(self.session.0, CMTime::INVALID),
            )?;
        }
        self.slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .transpose()
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: both sessions are valid. Once invalidated they do not use the slot again.
        unsafe {
            VTCompressionSessionInvalidate(self.session.0);
            VTPixelTransferSessionInvalidate(self.transfer.0);
        }
    }
}

unsafe extern "C" fn on_encoded(
    context: *mut c_void,
    _frame_context: *mut c_void,
    status: i32,
    _flags: u32,
    sample: CfRef,
) {
    // SAFETY: the context is the encoder's slot, which outlives the session.
    let slot = unsafe { &*context.cast::<Slot>() };
    let picture = if status != 0 {
        Some(Err(anyhow!("the encoder failed with status {status}")))
    } else if sample.is_null() {
        None
    } else {
        // SAFETY: VideoToolbox passes a valid sample for the duration of the call.
        Some(unsafe { read_sample(sample) })
    };
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = picture;
}

/// # Safety
/// `sample` must be a valid sample buffer with H.264 video.
unsafe fn read_sample(sample: CfRef) -> Result<Vec<u8>> {
    // SAFETY: guaranteed by the caller. The parameter sets belong to the format description, which
    // lives as long as the sample.
    unsafe {
        let block = CMSampleBufferGetDataBuffer(sample);
        let format = CMSampleBufferGetFormatDescription(sample);
        ensure!(
            !block.is_null() && !format.is_null(),
            "the encoder produced no data"
        );
        let mut data = vec![0u8; CMBlockBufferGetDataLength(block)];
        check(
            "CMBlockBufferCopyDataBytes",
            CMBlockBufferCopyDataBytes(block, 0, data.len(), data.as_mut_ptr().cast()),
        )?;

        let mut sets: Vec<&[u8]> = Vec::new();
        let (mut count, mut length_size) = (1, 0);
        while sets.len() < count {
            let (mut set, mut size) = (ptr::null(), 0);
            check(
                "reading the H.264 parameter sets",
                CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    format,
                    sets.len(),
                    &mut set,
                    &mut size,
                    &mut count,
                    &mut length_size,
                ),
            )?;
            ensure!(!set.is_null(), "an H.264 parameter set is missing");
            sets.push(std::slice::from_raw_parts(set, size));
        }
        h264::annex_b(&data, length_size as usize, &sets)
            .context("the encoder produced malformed H.264")
    }
}
