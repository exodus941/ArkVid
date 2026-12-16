//! Apple's frame interpolation (VideoToolbox VTFrameProcessor) as the fallback engine for
//! EZS Smooth Motion on the Mac. One made frame halfway between each pair of pushed frames.
//!
//! - VTLowLatencyFrameInterpolation (macOS 26+, 420v) when the size fits (<= 1920 long side,
//!   <= 2,073,600 px, even sides), else VTFrameRateConversion (macOS 15.4+, 64RGBAHalf).
//! - Classes load at run time: the app runs on macOS 11.
//! - BGRA <-> 420v / RGhA conversions run as Metal compute passes on IOSurface buffers from the
//!   configuration's own CVPixelBufferPool, wrapped through CVMetalTextureCache.
//! - There is no shot-change test: every push after the first returns Some(true).
#![allow(non_upper_case_globals, non_snake_case, clippy::missing_safety_doc)]

use std::ffi::{c_void, CStr};
use std::ptr::{null, null_mut, NonNull};
use std::time::Instant;

use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool, ProtocolObject};
use objc2::{msg_send, sel};
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBlitCommandEncoder, MTLBuffer, MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue,
    MTLComputeCommandEncoder, MTLComputePipelineState, MTLDevice, MTLLibrary, MTLOrigin,
    MTLPixelFormat, MTLResourceOptions, MTLSize, MTLStorageMode, MTLTexture, MTLTextureDescriptor,
    MTLTextureUsage,
};

// ---- CoreFoundation / CoreVideo FFI ----

type CFTypeRef = *const c_void;
type CVReturn = i32;

#[repr(C)]
pub struct CVBufferOpaque {
    _p: [u8; 0],
}
unsafe impl RefEncode for CVBufferOpaque {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CVBuffer", &[]));
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}
unsafe impl Encode for CMTime {
    const ENCODING: Encoding =
        Encoding::Struct("?", &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING]);
}
fn cmtime(value: i64) -> CMTime {
    // timescale 2: pushed frames sit on even values, made frames on odd ones.
    CMTime { value, timescale: 2, flags: 1, epoch: 0 }
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: CFTypeRef);
}
#[link(name = "CoreVideo", kind = "framework")]
extern "C" {
    static kCVMetalTextureUsage: CFTypeRef;
    fn CVPixelBufferPoolCreate(
        alloc: CFTypeRef,
        pool_attrs: CFTypeRef,
        pb_attrs: CFTypeRef,
        out: *mut CFTypeRef,
    ) -> CVReturn;
    fn CVPixelBufferPoolCreatePixelBuffer(alloc: CFTypeRef, pool: CFTypeRef, out: *mut CFTypeRef) -> CVReturn;
    fn CVMetalTextureCacheCreate(
        alloc: CFTypeRef,
        cache_attrs: CFTypeRef,
        device: *const c_void,
        tex_attrs: CFTypeRef,
        out: *mut CFTypeRef,
    ) -> CVReturn;
    fn CVMetalTextureCacheCreateTextureFromImage(
        alloc: CFTypeRef,
        cache: CFTypeRef,
        image: CFTypeRef,
        tex_attrs: CFTypeRef,
        format: usize,
        width: usize,
        height: usize,
        plane: usize,
        out: *mut CFTypeRef,
    ) -> CVReturn;
    fn CVMetalTextureGetTexture(tex: CFTypeRef) -> *mut ProtocolObject<dyn MTLTexture>;
}
// The frameworks VTFrameProcessor lives in. Linking is safe on macOS 11: the classes
// are looked up at run time, never linked by symbol.
#[link(name = "VideoToolbox", kind = "framework")]
extern "C" {}
#[link(name = "CoreMedia", kind = "framework")]
extern "C" {}

/// An owned CoreFoundation object.
struct Cf(CFTypeRef);
impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}

// ---- run-time classes ----

const LLFI_CFG: &CStr = c"VTLowLatencyFrameInterpolationConfiguration";
const LLFI_PAR: &CStr = c"VTLowLatencyFrameInterpolationParameters";
const FRC_CFG: &CStr = c"VTFrameRateConversionConfiguration";
const FRC_PAR: &CStr = c"VTFrameRateConversionParameters";

fn class(name: &CStr) -> Result<&'static AnyClass, String> {
    AnyClass::get(name).ok_or_else(|| format!("{} missing", name.to_string_lossy()))
}

fn supported(name: &CStr) -> bool {
    match AnyClass::get(name) {
        Some(c) => unsafe {
            // isSupported is a class property: ask the class object, not its instances.
            let r: Bool = msg_send![c, respondsToSelector: sel!(isSupported)];
            r.as_bool() && {
                let b: Bool = msg_send![c, isSupported];
                b.as_bool()
            }
        },
        None => false,
    }
}

fn ns_error(err: *mut AnyObject) -> String {
    if err.is_null() {
        return "unknown error".into();
    }
    unsafe {
        let d: *mut NSString = msg_send![err, localizedDescription];
        if d.is_null() {
            "unknown error".into()
        } else {
            (*d).to_string()
        }
    }
}

/// Err(reason) when this Mac has no Apple frame interpolation.
pub fn available() -> Result<(), String> {
    if AnyClass::get(c"VTFrameProcessor").is_none() {
        return Err("needs macOS 15.4 or later".into());
    }
    if supported(LLFI_CFG) || supported(FRC_CFG) {
        Ok(())
    } else {
        Err("not supported on this Mac".into())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Auto,
    Llfi,
    Frc,
}

fn llfi_fits(w: u32, h: u32) -> bool {
    w % 2 == 0 && h % 2 == 0 && w.max(h) <= 1920 && (w as u64) * (h as u64) <= 2_073_600
}

const SHADERS: &str = r#"
#include <metal_stdlib>
using namespace metal;
// BT.709 video range, the same matrix both ways.
kernel void to420(texture2d<float, access::read> s [[texture(0)]],
                  texture2d<float, access::write> y [[texture(1)]],
                  texture2d<float, access::write> uv [[texture(2)]],
                  uint2 g [[thread_position_in_grid]]) {
    if (g.x >= uv.get_width() || g.y >= uv.get_height()) return;
    float3 acc = 0;
    for (uint j = 0; j < 2; j++) for (uint i = 0; i < 2; i++) {
        uint2 p = g * 2 + uint2(i, j);
        float3 c = s.read(p).rgb;
        float l = dot(c, float3(0.2126, 0.7152, 0.0722));
        y.write(float4(16.0/255.0 + l * 219.0/255.0), p);
        acc += c;
    }
    acc *= 0.25;
    float cb = dot(acc, float3(-0.114572, -0.385428, 0.5));
    float cr = dot(acc, float3(0.5, -0.454153, -0.045847));
    uv.write(float4(128.0/255.0 + cb * 224.0/255.0, 128.0/255.0 + cr * 224.0/255.0, 0, 0), g);
}
kernel void from420(texture2d<float, access::read> y [[texture(0)]],
                    texture2d<float, access::sample> uv [[texture(1)]],
                    texture2d<float, access::write> d [[texture(2)]],
                    uint2 g [[thread_position_in_grid]]) {
    if (g.x >= d.get_width() || g.y >= d.get_height()) return;
    constexpr sampler sm(coord::pixel, filter::linear, address::clamp_to_edge);
    float yy = (y.read(g).r - 16.0/255.0) * 255.0/219.0;
    float2 c = (uv.sample(sm, float2(g) * 0.5 + 0.25).rg - 128.0/255.0) * 255.0/224.0;
    float3 rgb = float3(yy + 1.5748 * c.y, yy - 0.187324 * c.x - 0.468124 * c.y, yy + 1.8556 * c.x);
    d.write(float4(saturate(rgb), 1), g);
}
kernel void copyk(texture2d<float, access::read> s [[texture(0)]],
                  texture2d<float, access::write> d [[texture(1)]],
                  uint2 g [[thread_position_in_grid]]) {
    if (g.x >= d.get_width() || g.y >= d.get_height()) return;
    float4 c = s.read(g);
    d.write(float4(saturate(c.rgb), 1), g);
}
"#;

type Tex = ProtocolObject<dyn MTLTexture>;
type Pipe = Retained<ProtocolObject<dyn MTLComputePipelineState>>;

/// A pool buffer with its Metal views (one per plane).
struct Buf {
    pb: Cf,
    views: Vec<Cf>,
}
impl Buf {
    fn tex(&self, i: usize) -> &Tex {
        unsafe { &*CVMetalTextureGetTexture(self.views[i].0) }
    }
}

pub struct AppleFi {
    llfi: bool,
    w: u32,
    h: u32,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    to420: Pipe,
    from420: Pipe,
    copyk: Pipe,
    processor: Retained<AnyObject>,
    _cache: Cf,
    _pools: (Cf, Cf),
    src: [Buf; 2],
    dst: Buf,
    idx: usize,
    have_prev: bool,
    random_next: bool,
    n: i64,
    cur: Retained<Tex>,
    made: Retained<Tex>,
    upload: Retained<ProtocolObject<dyn MTLBuffer>>,
    readback: Retained<ProtocolObject<dyn MTLBuffer>>,
    last_ms: f64,
    /// Time startSessionWithConfiguration took, in ms.
    pub start_ms: f64,
}

// Every object here is used from one thread at a time; Metal and VTFrameProcessor objects
// may move between threads.
unsafe impl Send for AppleFi {}

impl AppleFi {
    pub fn new(device: &ProtocolObject<dyn MTLDevice>, w: u32, h: u32) -> Result<AppleFi, String> {
        let mode = match std::env::var("ARKVID_APPLE_FI").as_deref() {
            Ok("llfi") => Mode::Llfi,
            Ok("frc") => Mode::Frc,
            _ => Mode::Auto,
        };
        Self::new_with(device, w, h, mode)
    }

    pub fn new_with(device: &ProtocolObject<dyn MTLDevice>, w: u32, h: u32, mode: Mode) -> Result<AppleFi, String> {
        available()?;
        if w == 0 || h == 0 {
            return Err("empty frame size".into());
        }
        let llfi = match mode {
            Mode::Llfi => {
                if !supported(LLFI_CFG) || !llfi_fits(w, h) {
                    return Err(format!("low-latency interpolation does not take {w}x{h} here"));
                }
                true
            }
            Mode::Frc => {
                if !supported(FRC_CFG) {
                    return Err("frame rate conversion not supported".into());
                }
                false
            }
            Mode::Auto => supported(LLFI_CFG) && llfi_fits(w, h),
        };
        if !llfi && !supported(FRC_CFG) {
            return Err(format!("{w}x{h} is too large for low-latency interpolation"));
        }

        // Configuration.
        let cfg: Retained<AnyObject> = unsafe {
            if llfi {
                let a: Allocated<AnyObject> = msg_send![class(LLFI_CFG)?, alloc];
                let r: Option<Retained<AnyObject>> = msg_send![a, initWithFrameWidth: w as isize,
                    frameHeight: h as isize, numberOfInterpolatedFrames: 1isize];
                r
            } else {
                let a: Allocated<AnyObject> = msg_send![class(FRC_CFG)?, alloc];
                let r: Option<Retained<AnyObject>> = msg_send![a, initWithFrameWidth: w as isize,
                    frameHeight: h as isize, usePrecomputedFlow: Bool::NO,
                    qualityPrioritization: 1isize, revision: 1isize];
                r
            }
        }
        .ok_or("configuration refused the frame size")?;

        // Session (loads the model; measured into start_ms).
        let t0 = Instant::now();
        let processor: Retained<AnyObject> = unsafe {
            let a: Allocated<AnyObject> = msg_send![class(c"VTFrameProcessor")?, alloc];
            let r: Option<Retained<AnyObject>> = msg_send![a, init];
            r.ok_or("VTFrameProcessor init failed")?
        };
        let mut err: *mut AnyObject = null_mut();
        let ok: Bool = unsafe { msg_send![&*processor, startSessionWithConfiguration: &*cfg, error: &mut err] };
        if !ok.as_bool() {
            return Err(format!("startSession: {}", ns_error(err)));
        }
        let start_ms = t0.elapsed().as_secs_f64() * 1000.0;

        // Pools and the Metal texture cache.
        let src_attrs: *mut AnyObject = unsafe { msg_send![&*cfg, sourcePixelBufferAttributes] };
        let dst_attrs: *mut AnyObject = unsafe { msg_send![&*cfg, destinationPixelBufferAttributes] };
        if src_attrs.is_null() || dst_attrs.is_null() {
            return Err("no pixel buffer attributes".into());
        }
        let mut sp: CFTypeRef = null();
        let mut dp: CFTypeRef = null();
        unsafe {
            if CVPixelBufferPoolCreate(null(), null(), src_attrs as CFTypeRef, &mut sp) != 0
                || CVPixelBufferPoolCreate(null(), null(), dst_attrs as CFTypeRef, &mut dp) != 0
            {
                CFRelease_opt(sp);
                CFRelease_opt(dp);
                return Err("pixel buffer pool failed".into());
            }
        }
        let pools = (Cf(sp), Cf(dp));
        let tex_attrs: Retained<AnyObject> = unsafe {
            // kCVMetalTextureUsage = ShaderRead | ShaderWrite
            let num: Retained<AnyObject> = msg_send![objc2::class!(NSNumber), numberWithUnsignedLong: 3usize];
            let key = kCVMetalTextureUsage as *const AnyObject;
            msg_send![objc2::class!(NSDictionary), dictionaryWithObject: &*num, forKey: key]
        };
        let mut cache: CFTypeRef = null();
        let rc = unsafe {
            CVMetalTextureCacheCreate(null(), null(), device as *const _ as *const c_void,
                Retained::as_ptr(&tex_attrs) as CFTypeRef, &mut cache)
        };
        if rc != 0 {
            return Err(format!("CVMetalTextureCache {rc}"));
        }
        let cache = Cf(cache);
        let planes: &[(MTLPixelFormat, u32)] = if llfi {
            &[(MTLPixelFormat::R8Unorm, 1), (MTLPixelFormat::RG8Unorm, 2)]
        } else {
            &[(MTLPixelFormat::RGBA16Float, 1)]
        };
        let make = |pool: &Cf| -> Result<Buf, String> {
            let mut pb: CFTypeRef = null();
            let rc = unsafe { CVPixelBufferPoolCreatePixelBuffer(null(), pool.0, &mut pb) };
            if rc != 0 {
                return Err(format!("pixel buffer {rc}"));
            }
            let pb = Cf(pb);
            let mut views = Vec::new();
            for (i, (fmt, div)) in planes.iter().enumerate() {
                let mut t: CFTypeRef = null();
                let rc = unsafe {
                    CVMetalTextureCacheCreateTextureFromImage(null(), cache.0, pb.0,
                        Retained::as_ptr(&tex_attrs) as CFTypeRef, fmt.0,
                        (w / div) as usize, (h / div) as usize, if llfi { i } else { 0 }, &mut t)
                };
                if rc != 0 || t.is_null() {
                    return Err(format!("Metal view of plane {i}: {rc}"));
                }
                views.push(Cf(t));
            }
            Ok(Buf { pb, views })
        };
        let src = [make(&pools.0)?, make(&pools.0)?];
        let dst = make(&pools.1)?;

        // Metal objects.
        let queue = device.newCommandQueue().ok_or("no command queue")?;
        let lib = device
            .newLibraryWithSource_options_error(&NSString::from_str(SHADERS), None)
            .map_err(|e| format!("shaders: {}", e.localizedDescription()))?;
        let pipe = |name: &str| -> Result<Pipe, String> {
            let f = lib.newFunctionWithName(&NSString::from_str(name)).ok_or("no kernel")?;
            device
                .newComputePipelineStateWithFunction_error(&f)
                .map_err(|e| format!("pipeline {name}: {}", e.localizedDescription()))
        };
        let tex = |usage: MTLTextureUsage| -> Result<Retained<Tex>, String> {
            let d = unsafe {
                MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                    MTLPixelFormat::BGRA8Unorm, w as usize, h as usize, false)
            };
            d.setUsage(usage);
            d.setStorageMode(MTLStorageMode::Private);
            device.newTextureWithDescriptor(&d).ok_or_else(|| "texture failed".to_string())
        };
        let rw = MTLTextureUsage::ShaderRead | MTLTextureUsage::ShaderWrite;
        let bytes = (w as usize) * (h as usize) * 4;
        let shared = MTLResourceOptions::StorageModeShared;
        Ok(AppleFi {
            llfi,
            w,
            h,
            to420: pipe("to420")?,
            from420: pipe("from420")?,
            copyk: pipe("copyk")?,
            queue,
            processor,
            _cache: cache,
            _pools: pools,
            src,
            dst,
            idx: 0,
            have_prev: false,
            random_next: true,
            n: 0,
            cur: tex(rw)?,
            made: tex(rw)?,
            upload: device.newBufferWithLength_options(bytes, shared).ok_or("buffer failed")?,
            readback: device.newBufferWithLength_options(bytes, shared).ok_or("buffer failed")?,
            last_ms: 0.0,
            start_ms,
        })
    }

    /// True when the low-latency engine runs, false for frame rate conversion.
    pub fn is_llfi(&self) -> bool {
        self.llfi
    }

    fn size(&self) -> MTLSize {
        MTLSize { width: self.w as usize, height: self.h as usize, depth: 1 }
    }

    fn dispatch(&self, cb: &ProtocolObject<dyn MTLCommandBuffer>, p: &Pipe, texs: &[&Tex], grid: (u32, u32)) -> Result<(), String> {
        let enc = cb.computeCommandEncoder().ok_or("no compute encoder")?;
        enc.setComputePipelineState(p);
        for (i, t) in texs.iter().enumerate() {
            unsafe { enc.setTexture_atIndex(Some(*t), i) };
        }
        enc.dispatchThreads_threadsPerThreadgroup(
            MTLSize { width: grid.0 as usize, height: grid.1 as usize, depth: 1 },
            MTLSize { width: 16, height: 16, depth: 1 },
        );
        enc.endEncoding();
        Ok(())
    }

    fn run(cb: Retained<ProtocolObject<dyn MTLCommandBuffer>>) -> Result<(), String> {
        cb.commit();
        cb.waitUntilCompleted();
        match cb.error() {
            Some(e) => Err(format!("GPU: {}", e.localizedDescription())),
            None => Ok(()),
        }
    }

    /// Encodes cur -> src[idx] in the engine's format.
    fn encode_in(&self, cb: &ProtocolObject<dyn MTLCommandBuffer>) -> Result<(), String> {
        let b = &self.src[self.idx];
        if self.llfi {
            self.dispatch(cb, &self.to420, &[&self.cur, b.tex(0), b.tex(1)], (self.w / 2, self.h / 2))
        } else {
            self.dispatch(cb, &self.copyk, &[&self.cur, b.tex(0)], (self.w, self.h))
        }
    }

    /// Pushes a BGRA8Unorm texture of w x h. Some(true): made() holds the frame halfway
    /// between the previous push and this one. None: first frame, nothing made yet.
    pub fn push_texture(&mut self, tex: &ProtocolObject<dyn MTLTexture>) -> Result<Option<bool>, String> {
        if tex.width() != self.w as usize || tex.height() != self.h as usize {
            return Err(format!("frame {}x{} != {}x{}", tex.width(), tex.height(), self.w, self.h));
        }
        let t0 = Instant::now();
        let cb = self.queue.commandBuffer().ok_or("no command buffer")?;
        let blit = cb.blitCommandEncoder().ok_or("no blit encoder")?;
        unsafe { blit.copyFromTexture_toTexture(tex, &self.cur) };
        blit.endEncoding();
        self.encode_in(&cb)?;
        Self::run(cb)?;
        self.after_in(t0)
    }

    /// Pushes w x h BGRA bytes, rows top first, no padding.
    pub fn push_bgra(&mut self, bgra: &[u8]) -> Result<Option<bool>, String> {
        let bytes = (self.w as usize) * (self.h as usize) * 4;
        if bgra.len() < bytes {
            return Err(format!("{} bytes, need {bytes}", bgra.len()));
        }
        let t0 = Instant::now();
        unsafe {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), self.upload.contents().as_ptr() as *mut u8, bytes);
        }
        let cb = self.queue.commandBuffer().ok_or("no command buffer")?;
        let blit = cb.blitCommandEncoder().ok_or("no blit encoder")?;
        unsafe {
            blit.copyFromBuffer_sourceOffset_sourceBytesPerRow_sourceBytesPerImage_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                &self.upload, 0, self.w as usize * 4, bytes, self.size(), &self.cur, 0, 0,
                MTLOrigin { x: 0, y: 0, z: 0 });
        }
        blit.endEncoding();
        self.encode_in(&cb)?;
        Self::run(cb)?;
        self.after_in(t0)
    }

    /// src[idx] holds the new frame; interpolate from the other one.
    fn after_in(&mut self, t0: Instant) -> Result<Option<bool>, String> {
        let cur_i = self.idx;
        self.idx ^= 1;
        self.n += 1;
        if !self.have_prev {
            self.have_prev = true;
            self.last_ms = t0.elapsed().as_secs_f64() * 1000.0;
            return Ok(None);
        }
        let prev = &self.src[cur_i ^ 1];
        let cur = &self.src[cur_i];
        let t = 2 * self.n;
        unsafe {
            let frame = |b: &Buf, v: i64| -> Result<Retained<AnyObject>, String> {
                let a: Allocated<AnyObject> = msg_send![class(c"VTFrameProcessorFrame")?, alloc];
                let pb = b.pb.0 as *const CVBufferOpaque;
                let r: Option<Retained<AnyObject>> = msg_send![a, initWithBuffer: pb, presentationTimeStamp: cmtime(v)];
                r.ok_or_else(|| "VTFrameProcessorFrame refused a buffer".to_string())
            };
            let f_prev = frame(prev, t - 2)?;
            let f_cur = frame(cur, t)?;
            let f_dst = frame(&self.dst, t - 1)?;
            let half: Retained<AnyObject> = msg_send![objc2::class!(NSNumber), numberWithFloat: 0.5f32];
            let phases: Retained<AnyObject> = msg_send![objc2::class!(NSArray), arrayWithObject: &*half];
            let dsts: Retained<AnyObject> = msg_send![objc2::class!(NSArray), arrayWithObject: &*f_dst];
            let params: Option<Retained<AnyObject>> = if self.llfi {
                let a: Allocated<AnyObject> = msg_send![class(LLFI_PAR)?, alloc];
                msg_send![a, initWithSourceFrame: &*f_cur, previousFrame: &*f_prev,
                    interpolationPhase: &*phases, destinationFrames: &*dsts]
            } else {
                let mode: isize = if self.random_next { 1 } else { 2 };
                let a: Allocated<AnyObject> = msg_send![class(FRC_PAR)?, alloc];
                msg_send![a, initWithSourceFrame: &*f_prev, nextFrame: &*f_cur,
                    opticalFlow: null_mut::<AnyObject>(), interpolationPhase: &*phases,
                    submissionMode: mode, destinationFrames: &*dsts]
            };
            let params = params.ok_or("parameters refused")?;
            let mut err: *mut AnyObject = null_mut();
            let ok: Bool = msg_send![&*self.processor, processWithParameters: &*params, error: &mut err];
            if !ok.as_bool() {
                self.random_next = true;
                return Err(format!("process: {}", ns_error(err)));
            }
        }
        self.random_next = false;
        let cb = self.queue.commandBuffer().ok_or("no command buffer")?;
        let d = &self.dst;
        if self.llfi {
            self.dispatch(&cb, &self.from420, &[d.tex(0), d.tex(1), &self.made], (self.w, self.h))?;
        } else {
            self.dispatch(&cb, &self.copyk, &[d.tex(0), &self.made], (self.w, self.h))?;
        }
        Self::run(cb)?;
        self.last_ms = t0.elapsed().as_secs_f64() * 1000.0;
        Ok(Some(true))
    }

    /// The made frame, BGRA8Unorm w x h.
    pub fn made(&self) -> &ProtocolObject<dyn MTLTexture> {
        &self.made
    }

    /// The frame just pushed, BGRA8Unorm w x h.
    pub fn current(&self) -> &ProtocolObject<dyn MTLTexture> {
        &self.cur
    }

    /// The made frame as BGRA bytes, rows top first.
    pub fn read_made(&self) -> Result<Vec<u8>, String> {
        let bytes = (self.w as usize) * (self.h as usize) * 4;
        let cb = self.queue.commandBuffer().ok_or("no command buffer")?;
        let blit = cb.blitCommandEncoder().ok_or("no blit encoder")?;
        unsafe {
            blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                &self.made, 0, 0, MTLOrigin { x: 0, y: 0, z: 0 }, self.size(), &self.readback, 0,
                self.w as usize * 4, bytes);
        }
        blit.endEncoding();
        Self::run(cb)?;
        let p: NonNull<c_void> = self.readback.contents();
        Ok(unsafe { std::slice::from_raw_parts(p.as_ptr() as *const u8, bytes) }.to_vec())
    }

    /// Forgets the previous frame (seek, file change). The next push makes nothing.
    pub fn reset(&mut self) {
        self.have_prev = false;
        self.random_next = true;
    }

    /// Wall time of the last push, in ms (upload, conversions, VideoToolbox, all waited).
    pub fn gpu_ms(&self) -> f64 {
        self.last_ms
    }
}

impl Drop for AppleFi {
    fn drop(&mut self) {
        unsafe {
            let _: () = msg_send![&*self.processor, endSession];
        }
    }
}

unsafe fn CFRelease_opt(p: CFTypeRef) {
    if !p.is_null() {
        CFRelease(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dark frame with a bright 64x64 square at x0.
    fn frame(w: u32, h: u32, x0: u32) -> Vec<u8> {
        let mut v = vec![0u8; (w * h * 4) as usize];
        for p in v.chunks_mut(4) {
            p.copy_from_slice(&[40, 40, 40, 255]);
        }
        let y0 = h / 2 - 32;
        for y in y0..y0 + 64 {
            for x in x0..x0 + 64 {
                let i = ((y * w + x) * 4) as usize;
                v[i..i + 4].copy_from_slice(&[230, 230, 230, 255]);
            }
        }
        v
    }

    fn centroid_x(v: &[u8], w: u32) -> f64 {
        let (mut s, mut n) = (0.0, 0.0);
        for (i, p) in v.chunks(4).enumerate() {
            if p[1] > 135 {
                s += (i as u32 % w) as f64;
                n += 1.0;
            }
        }
        s / n
    }

    #[test]
    #[ignore]
    fn apple_fi_pan() {
        println!("available: {:?}", available());
        let dev = objc2_metal::MTLCreateSystemDefaultDevice().expect("no Metal device");
        for mode in [Mode::Llfi, Mode::Frc] {
            for (w, h) in [(1280u32, 720u32), (1920, 1080)] {
                let mut fi = match AppleFi::new_with(&dev, w, h, mode) {
                    Ok(f) => f,
                    Err(e) => {
                        println!("{mode:?} {w}x{h}: {e}");
                        continue;
                    }
                };
                let x0 = w / 2 - 64;
                let a = frame(w, h, x0);
                let b = frame(w, h, x0 + 8);
                assert_eq!(fi.push_bgra(&a).unwrap(), None);
                assert_eq!(fi.push_bgra(&b).unwrap(), Some(true));
                let made = fi.read_made().unwrap();
                let (ca, cb, cm) = (centroid_x(&a, w), centroid_x(&b, w), centroid_x(&made, w));
                // Timing: alternate the two frames, 60 pushes.
                let mut ms = Vec::new();
                for i in 0..60 {
                    fi.push_bgra(if i % 2 == 0 { &a } else { &b }).unwrap();
                    ms.push(fi.gpu_ms());
                }
                ms.sort_by(|x, y| x.partial_cmp(y).unwrap());
                println!(
                    "{mode:?} {w}x{h}: start {:.1} ms, centroid a {ca:.2} b {cb:.2} made {cm:.2} (want {:.2}), push ms median {:.2} p95 {:.2} max {:.2}",
                    fi.start_ms, (ca + cb) / 2.0, ms[30], ms[57], ms[59]
                );
                assert!((cm - (ca + cb) / 2.0).abs() < 1.0, "made frame not halfway");
            }
        }
    }
}
