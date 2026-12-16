//! The video view on macOS. mpv's own Mac video output, embedded with `wid`, waits on
//! the main thread while it starts, and the main thread waits on mpv: a deadlock at the
//! first frame (measured: both threads stuck in vo_create and mp_dispatch_lock). So mpv
//! runs with vo=libmpv and draws through its render API into a CAOpenGLLayer of ours,
//! in a view below the interface views. The layer is asynchronous: Core Animation asks
//! it each display refresh whether to draw, and it says yes after mpv's update callback.

use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};

use objc2::{
    class, ffi, msg_send,
    runtime::{AnyClass, AnyObject, Bool, Imp, Sel},
    sel,
};
use objc2_foundation::NSRect;

type Cgl = *mut c_void;

#[link(name = "OpenGL", kind = "framework")]
extern "C" {
    fn CGLChoosePixelFormat(attrs: *const c_int, pix: *mut Cgl, n: *mut c_int) -> c_int;
    fn CGLCreateContext(pix: Cgl, share: Cgl, ctx: *mut Cgl) -> c_int;
    fn CGLSetCurrentContext(ctx: Cgl) -> c_int;
    fn CGLRetainContext(ctx: Cgl) -> Cgl;
    fn CGLRetainPixelFormat(pix: Cgl) -> Cgl;
    fn CGLLockContext(ctx: Cgl) -> c_int;
    fn CGLUnlockContext(ctx: Cgl) -> c_int;
    fn glGetIntegerv(name: u32, out: *mut c_int);
    fn glFlush();
    fn glGenFramebuffers(n: c_int, ids: *mut u32);
    fn glBindFramebuffer(target: u32, id: u32);
    fn glGenTextures(n: c_int, ids: *mut u32);
    fn glBindTexture(target: u32, id: u32);
    fn glTexImage2D(target: u32, level: c_int, internal: c_int, w: c_int, h: c_int, border: c_int, format: u32, ty: u32, data: *const c_void);
    fn glReadPixels(x: c_int, y: c_int, w: c_int, h: c_int, format: u32, ty: u32, data: *mut c_void);
    fn glFramebufferTexture2D(target: u32, attach: u32, textarget: u32, tex: u32, level: c_int);
}
extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
}

#[repr(C)]
struct Param {
    kind: c_int,
    data: *mut c_void,
}
#[repr(C)]
struct GlInit {
    get_proc_address: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    ctx: *mut c_void,
}
#[repr(C)]
struct Fbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

type RenderCreate = unsafe extern "C" fn(*mut *mut c_void, *mut c_void, *mut Param) -> c_int;
type RenderSetCb = unsafe extern "C" fn(*mut c_void, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
type RenderUpdate = unsafe extern "C" fn(*mut c_void) -> u64;
type Render = unsafe extern "C" fn(*mut c_void, *mut Param) -> c_int;
type RenderSwap = unsafe extern "C" fn(*mut c_void);
type RenderFree = unsafe extern "C" fn(*mut c_void);

struct Api {
    update: RenderUpdate,
    render: Render,
    swap: RenderSwap,
    free: RenderFree,
}
static mut API: Option<Api> = None;
static RCTX: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
/// the mpv handle the render context belongs to: only its end frees it (the duration
/// reader's mpv, dropped after a failed start, once freed the player's picture)
static OWNER: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static PIX: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static CTX: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static DIRTY: AtomicBool = AtomicBool::new(true);
/// The spare drawer rendered a frame the window has not shown: the layer draws it next
/// (paused, a zoom or filter change was otherwise drawn only into the spare texture).
static UNSHOWN: AtomicBool = AtomicBool::new(false);
/// test hook (ARKVID_LOG_DRAWS): layer and spare draws so far
static DRAWS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Layer draws and spare draws so far.
pub fn draws() -> (u64, u64) {
    (DRAWS[0].load(Ordering::Relaxed), DRAWS[1].load(Ordering::Relaxed))
}
/// the drawable size last drawn, w << 32 | h: a new size draws again
static DRAWN: AtomicU64 = AtomicU64::new(0);
static LAYER: AtomicPtr<AnyObject> = AtomicPtr::new(std::ptr::null_mut());
/// when the layer last drew (ms since start)
static LAST_DRAW: AtomicU64 = AtomicU64::new(0);
/// The next spare draw renders now and saves its pixels: at `size`, else the layer's.
struct Dump {
    path: String,
    size: Option<(c_int, c_int)>,
    done: Option<std::sync::mpsc::Sender<Result<(), String>>>,
}
static DUMP: std::sync::Mutex<Option<Dump>> = std::sync::Mutex::new(None);

/// Test hook: render the current frame as the layer would, at its size, to a PNG.
pub fn dump_to(path: &str) {
    *DUMP.lock().unwrap() = Some(Dump { path: path.to_string(), size: None, done: None });
}

/// Render the current frame through the player's own renderer (filters, colour, HDR)
/// at `w` x `h` to a PNG; the result comes back on the receiver.
pub fn render_to(path: &str, w: u32, h: u32) -> std::sync::mpsc::Receiver<Result<(), String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    *DUMP.lock().unwrap() = Some(Dump { path: path.to_string(), size: Some((w as c_int, h as c_int)), done: Some(tx) });
    rx
}

fn now_ms() -> u64 {
    static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    T0.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

unsafe extern "C" fn proc_address(_: *mut c_void, name: *const c_char) -> *mut c_void {
    static GL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    let mut h = GL.load(Ordering::Relaxed);
    if h.is_null() {
        h = dlopen(c"/System/Library/Frameworks/OpenGL.framework/OpenGL".as_ptr(), 1);
        GL.store(h, Ordering::Relaxed);
    }
    dlsym(h, name)
}

unsafe extern "C" fn on_update(_: *mut c_void) {
    DIRTY.store(true, Ordering::Release);
    if EXTERNAL.load(Ordering::Acquire) {
        let w = WAKE.load(Ordering::Acquire);
        if w != 0 {
            let f: fn() = std::mem::transmute(w);
            f();
        }
    }
}

/// Smooth motion draws the frames (smooth_mac.rs): the layer and the spare drawer stand
/// down, and mpv's update callback calls `WAKE`.
static EXTERNAL: AtomicBool = AtomicBool::new(false);
static WAKE: AtomicUsize = AtomicUsize::new(0);
/// the plain view that holds the layer, for views that go just above it
static VIEW: AtomicPtr<AnyObject> = AtomicPtr::new(std::ptr::null_mut());

/// The video view (an NSView), 0 before `attach`.
pub fn video_view() -> isize {
    VIEW.load(Ordering::Acquire) as isize
}

/// Hand drawing to another renderer (on) or take it back (off: the layer draws the
/// current frame at once). `wake` runs on mpv's thread on each update callback.
pub fn set_external(on: bool, wake: Option<fn()>) {
    WAKE.store(wake.map(|f| f as usize).unwrap_or(0), Ordering::Release);
    EXTERNAL.store(on, Ordering::Release);
    if !on {
        DIRTY.store(true, Ordering::Release);
        UNSHOWN.store(true, Ordering::Release);
    }
}

/// Run `f` with the render context's CGL context locked and current; None before
/// `attach` or after `free`. Inside, `update`, `render_fbo` and `report_swap` drive mpv.
pub fn locked<R>(f: impl FnOnce(Cgl) -> R) -> Option<R> {
    if RCTX.load(Ordering::Acquire).is_null() {
        return None;
    }
    let ctx = CTX.load(Ordering::Acquire);
    unsafe {
        CGLLockContext(ctx);
        CGLSetCurrentContext(ctx);
        let r = f(ctx);
        CGLSetCurrentContext(std::ptr::null_mut());
        CGLUnlockContext(ctx);
        Some(r)
    }
}

/// mpv_render_context_update: bit 1 is a new frame. Call inside `locked`.
pub unsafe fn update() -> u64 {
    let r = RCTX.load(Ordering::Acquire);
    #[allow(static_mut_refs)]
    match (r.is_null(), API.as_ref()) {
        (false, Some(api)) => {
            DIRTY.store(false, Ordering::Release);
            (api.update)(r)
        }
        _ => 0,
    }
}

/// Render the current frame into `fbo` (`w` x `h`), flipped when `flip`, then glFlush.
/// Call inside `locked`.
pub unsafe fn render_fbo(fbo: u32, w: i32, h: i32, flip: bool) {
    let r = RCTX.load(Ordering::Acquire);
    #[allow(static_mut_refs)]
    let (false, Some(api)) = (r.is_null(), API.as_ref()) else { return };
    let mut f = Fbo { fbo: fbo as c_int, w, h, internal_format: 0 };
    let mut fl: c_int = flip as c_int;
    let mut ps = [
        Param { kind: 3, data: &mut f as *mut Fbo as *mut c_void },
        Param { kind: 4, data: &mut fl as *mut c_int as *mut c_void },
        Param { kind: 0, data: std::ptr::null_mut() },
    ];
    (api.render)(r, ps.as_mut_ptr());
    glFlush();
}

/// mpv_render_context_report_swap. Call inside `locked`.
pub unsafe fn report_swap() {
    let r = RCTX.load(Ordering::Acquire);
    #[allow(static_mut_refs)]
    if let (false, Some(api)) = (r.is_null(), API.as_ref()) {
        (api.swap)(r);
    }
}

unsafe extern "C-unwind" fn copy_pix(_this: *mut AnyObject, _: Sel, _mask: u32) -> Cgl {
    CGLRetainPixelFormat(PIX.load(Ordering::Acquire))
}
unsafe extern "C-unwind" fn copy_ctx(_this: *mut AnyObject, _: Sel, _pix: Cgl) -> Cgl {
    CGLRetainContext(CTX.load(Ordering::Acquire))
}
unsafe extern "C-unwind" fn can_draw(this: *mut AnyObject, _: Sel, _ctx: Cgl, _pix: Cgl, _t: f64, _ts: *const c_void) -> Bool {
    let b: NSRect = msg_send![this, bounds];
    let s: f64 = msg_send![this, contentsScale];
    let size = (((b.size.width * s) as u64) << 32) | (b.size.height * s) as u64;
    if EXTERNAL.load(Ordering::Acquire) {
        return Bool::NO;
    }
    Bool::new(DIRTY.load(Ordering::Acquire) || UNSHOWN.load(Ordering::Acquire) || size != DRAWN.load(Ordering::Relaxed))
}
unsafe extern "C-unwind" fn draw(_this: *mut AnyObject, _: Sel, ctx: Cgl, _pix: Cgl, _t: f64, _ts: *const c_void) {
    let r = RCTX.load(Ordering::Acquire);
    #[allow(static_mut_refs)]
    let Some(api) = API.as_ref() else { return };
    CGLSetCurrentContext(ctx);
    let mut vp = [0 as c_int; 4];
    glGetIntegerv(0x0BA2, vp.as_mut_ptr()); // GL_VIEWPORT
    if r.is_null() {
        glFlush();
        return;
    }
    DIRTY.store(false, Ordering::Release);
    UNSHOWN.store(false, Ordering::Release);
    DRAWS[0].fetch_add(1, Ordering::Relaxed);
    (api.update)(r);
    let mut fbo: c_int = 0;
    glGetIntegerv(0x8CA6, &mut fbo); // GL_DRAW_FRAMEBUFFER_BINDING
    let mut f = Fbo { fbo, w: vp[2], h: vp[3], internal_format: 0 };
    let mut flip: c_int = 1;
    let mut ps = [
        Param { kind: 3, data: &mut f as *mut Fbo as *mut c_void },   // OPENGL_FBO
        Param { kind: 4, data: &mut flip as *mut c_int as *mut c_void }, // FLIP_Y
        Param { kind: 0, data: std::ptr::null_mut() },
    ];
    (api.render)(r, ps.as_mut_ptr());
    glFlush();
    (api.swap)(r);
    DRAWN.store(((vp[2] as u64) << 32) | vp[3] as u64, Ordering::Relaxed);
    LAST_DRAW.store(now_ms(), Ordering::Relaxed);
}

/// macOS stops drawing a layer whose window is covered, minimized or on another
/// Space, and mpv then waits 200 ms for each frame to be drawn, holding its lock: every
/// call from the main thread stalled 200 to 325 ms (measured, "slow backup step"), and
/// back steps skipped frames. So a frame the layer has not drawn within 50 ms is
/// drawn here, into a texture nobody shows, at the layer's size (mpv's window-mode
/// screenshots take the size of the last draw; tests read them).
fn spare_drawer() {
    std::thread::spawn(|| {
        let (mut fbo, mut tex, mut size) = (0u32, 0u32, 0u64);
        loop {
            std::thread::sleep(std::time::Duration::from_millis(15));
            let r = RCTX.load(Ordering::Acquire);
            if r.is_null() {
                continue;
            }
            let dump = DUMP.lock().unwrap().take();
            // smooth motion renders every frame itself; only a dump comes here then
            if dump.is_none() && EXTERNAL.load(Ordering::Acquire) {
                continue;
            }
            if dump.is_none() && (!DIRTY.load(Ordering::Acquire) || now_ms().saturating_sub(LAST_DRAW.load(Ordering::Relaxed)) < 50) {
                continue;
            }
            #[allow(static_mut_refs)]
            let Some(api) = (unsafe { API.as_ref() }) else { continue };
            let ctx = CTX.load(Ordering::Acquire);
            unsafe {
                CGLLockContext(ctx);
                CGLSetCurrentContext(ctx);
                let want = match (dump.as_ref().and_then(|d| d.size), DRAWN.load(Ordering::Relaxed)) {
                    (Some((w, h)), _) => ((w as u64) << 32) | h as u64,
                    (None, 0) => (16u64 << 32) | 16,
                    (None, d) => d,
                };
                let (w, h) = ((want >> 32) as c_int, (want & 0xffff_ffff) as c_int);
                if fbo == 0 {
                    glGenTextures(1, &mut tex);
                    glGenFramebuffers(1, &mut fbo);
                }
                if size != want {
                    glBindTexture(0x0DE1, tex); // GL_TEXTURE_2D
                    glTexImage2D(0x0DE1, 0, 0x8058, w, h, 0, 0x1908, 0x1401, std::ptr::null()); // RGBA8
                    glBindFramebuffer(0x8D40, fbo); // GL_FRAMEBUFFER
                    glFramebufferTexture2D(0x8D40, 0x8CE0, 0x0DE1, tex, 0); // COLOR_ATTACHMENT0
                    size = want;
                }
                glBindFramebuffer(0x8D40, fbo);
                DIRTY.store(false, Ordering::Release);
                (api.update)(r);
                let mut f = Fbo { fbo: fbo as c_int, w, h, internal_format: 0 };
                let mut flip: c_int = 1;
                let mut ps = [
                    Param { kind: 3, data: &mut f as *mut Fbo as *mut c_void },
                    Param { kind: 4, data: &mut flip as *mut c_int as *mut c_void },
                    Param { kind: 0, data: std::ptr::null_mut() },
                ];
                (api.render)(r, ps.as_mut_ptr());
                glFlush();
                (api.swap)(r);
                if let Some(Dump { path, done, .. }) = &dump {
                    let mut px = vec![0u8; (w * h * 4) as usize];
                    glBindFramebuffer(0x8D40, fbo); // mpv leaves another one bound
                    glReadPixels(0, 0, w, h, 0x1908, 0x1401, px.as_mut_ptr() as *mut c_void); // RGBA
                    if let Some(mut pm) = resvg::tiny_skia::Pixmap::new(w as u32, h as u32) {
                        // GL rows run bottom up
                        for (y, row) in px.chunks_exact(w as usize * 4).enumerate() {
                            let dst = (h as usize - 1 - y) * w as usize * 4;
                            pm.data_mut()[dst..dst + row.len()].copy_from_slice(row);
                        }
                        for p in pm.data_mut().chunks_exact_mut(4) {
                            p[3] = 255;
                        }
                        let r = pm.save_png(path).map_err(|e| e.to_string());
                        if let Some(tx) = done {
                            let _ = tx.send(r);
                        }
                    } else if let Some(tx) = done {
                        let _ = tx.send(Err("picture too large".into()));
                    }
                }
                glBindFramebuffer(0x8D40, 0);
                CGLSetCurrentContext(std::ptr::null_mut());
                CGLUnlockContext(ctx);
            }
            LAST_DRAW.store(now_ms(), Ordering::Relaxed);
            DRAWS[1].fetch_add(1, Ordering::Relaxed);
            UNSHOWN.store(true, Ordering::Release);
        }
    });
}

unsafe fn add(cls: *mut AnyClass, s: Sel, imp: Imp, types: &std::ffi::CStr) {
    ffi::class_addMethod(cls, s, imp, types.as_ptr());
}

fn layer_class() -> *const AnyClass {
    static CLS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CLS.get_or_init(|| unsafe {
        let cls = ffi::objc_allocateClassPair(class!(CAOpenGLLayer), c"ArkVidVideoLayer".as_ptr(), 0);
        add(cls, sel!(copyCGLPixelFormatForDisplayMask:), std::mem::transmute(copy_pix as unsafe extern "C-unwind" fn(_, _, _) -> _), c"^v@:I");
        add(cls, sel!(copyCGLContextForPixelFormat:), std::mem::transmute(copy_ctx as unsafe extern "C-unwind" fn(_, _, _) -> _), c"^v@:^v");
        add(
            cls,
            sel!(canDrawInCGLContext:pixelFormat:forLayerTime:displayTime:),
            std::mem::transmute(can_draw as unsafe extern "C-unwind" fn(_, _, _, _, _, _) -> _),
            c"B@:^v^vd^v",
        );
        add(
            cls,
            sel!(drawInCGLContext:pixelFormat:forLayerTime:displayTime:),
            std::mem::transmute(draw as unsafe extern "C-unwind" fn(_, _, _, _, _, _)),
            c"v@:^v^vd^v",
        );
        ffi::objc_registerClassPair(cls);
        cls as usize
    }) as *const AnyClass
}

/// Make the render context for `mpv` and the view that shows it, below every other
/// subview of `parent` (winit's NSView). Call after mpv_initialize, before force-window.
pub fn attach(mpv: &crate::mpv::Mpv, parent: isize) -> Result<(), String> {
    unsafe {
        let sym = |n: &str| mpv.sym(n).ok_or(format!("libmpv lacks {n}"));
        let create: RenderCreate = std::mem::transmute(sym("mpv_render_context_create")?);
        let set_cb: RenderSetCb = std::mem::transmute(sym("mpv_render_context_set_update_callback")?);
        API = Some(Api {
            update: std::mem::transmute(sym("mpv_render_context_update")?),
            render: std::mem::transmute(sym("mpv_render_context_render")?),
            swap: std::mem::transmute(sym("mpv_render_context_report_swap")?),
            free: std::mem::transmute(sym("mpv_render_context_free")?),
        });
        // OpenGL 3.2 core, accelerated, any GPU (kCGLPFAOpenGLProfile, kCGLPFAAccelerated,
        // kCGLPFAColorSize, kCGLPFAAlphaSize, kCGLPFAAllowOfflineRenderers)
        let attrs: [c_int; 9] = [99, 0x3200, 73, 8, 24, 11, 8, 96, 0];
        let (mut pix, mut n, mut ctx) = (std::ptr::null_mut(), 0, std::ptr::null_mut());
        if CGLChoosePixelFormat(attrs.as_ptr(), &mut pix, &mut n) != 0 || pix.is_null() {
            return Err("no OpenGL pixel format".into());
        }
        if CGLCreateContext(pix, std::ptr::null_mut(), &mut ctx) != 0 || ctx.is_null() {
            return Err("no OpenGL context".into());
        }
        PIX.store(pix, Ordering::Release);
        CTX.store(ctx, Ordering::Release);
        CGLLockContext(ctx);
        CGLSetCurrentContext(ctx);
        let mut init = GlInit { get_proc_address: proc_address, ctx: std::ptr::null_mut() };
        let mut ps = [
            Param { kind: 1, data: c"opengl".as_ptr() as *mut c_void }, // API_TYPE
            Param { kind: 2, data: &mut init as *mut GlInit as *mut c_void }, // OPENGL_INIT_PARAMS
            Param { kind: 0, data: std::ptr::null_mut() },
        ];
        let mut r = std::ptr::null_mut();
        let rc = create(&mut r, mpv.handle(), ps.as_mut_ptr());
        CGLSetCurrentContext(std::ptr::null_mut());
        CGLUnlockContext(ctx);
        crate::log(&format!("mpv render context: {rc}"));
        if rc < 0 || r.is_null() {
            return Err(format!("mpv render context: error {rc}"));
        }
        set_cb(r, Some(on_update), std::ptr::null_mut());
        OWNER.store(mpv.handle(), Ordering::Release);
        RCTX.store(r, Ordering::Release);
        spare_drawer();

        let parent = parent as *mut AnyObject;
        let layer: *mut AnyObject = msg_send![layer_class(), new];
        let _: () = msg_send![layer, setAsynchronous: true];
        let _: () = msg_send![layer, setOpaque: true];
        let _: () = msg_send![layer, setNeedsDisplayOnBoundsChange: true];
        let b: NSRect = msg_send![parent, bounds];
        let view: *mut AnyObject = msg_send![class!(NSView), alloc];
        let view: *mut AnyObject = msg_send![view, initWithFrame: b];
        let _: () = msg_send![view, setLayer: layer];
        let _: () = msg_send![view, setWantsLayer: true];
        let _: () = msg_send![view, setAutoresizingMask: 18usize]; // width | height sizable
        let nil: *mut AnyObject = std::ptr::null_mut();
        let _: () = msg_send![parent, addSubview: view, positioned: -1isize, relativeTo: nil]; // below all
        LAYER.store(layer, Ordering::Release);
        VIEW.store(view, Ordering::Release);
        let win: *mut AnyObject = msg_send![parent, window];
        if !win.is_null() {
            let s: f64 = msg_send![win, backingScaleFactor];
            set_scale(s);
        }
        Ok(())
    }
}

/// The screen's pixels per point, for a sharp picture on Retina screens.
pub fn set_scale(s: f64) {
    let l = LAYER.load(Ordering::Acquire);
    if !l.is_null() {
        unsafe {
            let _: () = msg_send![l, setContentsScale: s];
        }
    }
}

/// Free the render context when `handle` owns it; mpv requires it before
/// mpv_terminate_destroy of that handle.
pub fn free(handle: *mut c_void) {
    if handle.is_null() || OWNER.load(Ordering::Acquire) != handle {
        return;
    }
    let r = RCTX.swap(std::ptr::null_mut(), Ordering::AcqRel);
    #[allow(static_mut_refs)]
    if let (false, Some(api)) = (r.is_null(), unsafe { API.as_ref() }) {
        let ctx = CTX.load(Ordering::Acquire);
        unsafe {
            CGLLockContext(ctx);
            CGLSetCurrentContext(ctx);
            (api.free)(r);
            CGLSetCurrentContext(std::ptr::null_mut());
            CGLUnlockContext(ctx);
        }
    }
}
