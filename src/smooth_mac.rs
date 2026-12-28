//! Smooth motion (macOS): 2x frame generation by EZS-Core's Metal port, or by Apple's
//! VideoToolbox frame interpolation (apple_fi.rs), per file, off by default.
//!
//! While it is on, mac_video's layer stands down and this thread renders each mpv frame,
//! with every effect, through mpv's OpenGL render API into an IOSurface that Metal also
//! reads. The engine makes the frame between each two; a presenter thread shows the made
//! frame, then the real one half a frame later, in a CAMetalLayer just above the video
//! view and below the interface views. The frame clock and pairing are smooth_win.rs's.

use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject, Sel};
use objc2::{class, ffi, msg_send, sel};
use objc2_foundation::{NSPoint, NSRect, NSString};
use objc2_metal::*;

#[link(name = "OpenGL", kind = "framework")]
extern "C" {
    fn CGLTexImageIOSurface2D(ctx: *mut c_void, target: u32, internal: u32, w: c_int, h: c_int, format: u32, ty: u32, surf: *mut c_void, plane: u32) -> c_int;
    fn glGenFramebuffers(n: c_int, ids: *mut u32);
    fn glDeleteFramebuffers(n: c_int, ids: *const u32);
    fn glBindFramebuffer(target: u32, id: u32);
    fn glGenTextures(n: c_int, ids: *mut u32);
    fn glDeleteTextures(n: c_int, ids: *const u32);
    fn glBindTexture(target: u32, id: u32);
    fn glFramebufferTexture2D(target: u32, attach: u32, textarget: u32, tex: u32, level: c_int);
    fn glCheckFramebufferStatus(target: u32) -> u32;
    fn glFinish();
}
#[link(name = "IOSurface", kind = "framework")]
extern "C" {
    fn IOSurfaceCreate(props: *const c_void) -> *mut c_void;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(p: *const c_void);
}
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGDisplayCopyDisplayMode(display: u32) -> *mut c_void;
    fn CGDisplayModeGetRefreshRate(mode: *mut c_void) -> f64;
    fn CGDisplayModeRelease(mode: *mut c_void);
}
extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_sync_f(q: *const c_void, ctx: *mut c_void, f: extern "C" fn(*mut c_void));
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(p: *mut c_void);
}

/// An autorelease pool for one loop pass, drained on every exit (continue, break, `?`).
/// Metal's command buffers and encoders are autoreleased; a thread with no pool of its
/// own kept them until the thread ended.
struct Pool(*mut c_void);
impl Pool {
    fn new() -> Pool {
        Pool(unsafe { objc_autoreleasePoolPush() })
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        unsafe { objc_autoreleasePoolPop(self.0) }
    }
}

const GL_TEXTURE_RECTANGLE: u32 = 0x84F5;
const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_RGBA: u32 = 0x1908;
const GL_BGRA: u32 = 0x80E1;
const GL_UNSIGNED_INT_8_8_8_8_REV: u32 = 0x8367;
/// mpv_render_update: a new frame is due
const UPDATE_FRAME: u64 = 1;
/// Metal's BGRA8Unorm
const BGRA8: usize = 80;

/// Which engine makes the frames.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Engine {
    Ezs,
    Apple,
}

/// What the main thread shares with the smoothing thread.
struct Shared {
    /// the render update callback rang
    rang: Mutex<bool>,
    cv: Condvar,
    /// the output's size, w << 32 | h
    size: AtomicU64,
    /// half a frame plus the model's time, in microseconds: the sound's delay
    latency_us: AtomicU64,
    /// the lowest refresh rate (Hz) of the monitors the window touches; 0: unknown
    max_hz: AtomicU32,
    /// the video's display size, w << 32 | h; 0: unknown
    video: AtomicU64,
    /// the video's own frame rate in mHz (mpv's container-fps); 0: unknown
    fps_milli: AtomicU32,
    /// made and held pairs, for the log
    made: AtomicU32,
    held: AtomicU32,
    /// pictures shown, made and real
    presents: AtomicU32,
    /// frames mpv drew for smoothing
    drawn: AtomicU32,
    /// when the thread took the drawing over from the GL layer
    taken: Mutex<Option<Instant>>,
    /// why the thread ended, for the OSD
    error: Mutex<Option<String>>,
    stop: Mutex<bool>,
    /// frames mpv announced (the update callback)
    rings: AtomicU32,
    /// test hook (pipe arkvid-smooth-break): 1 an error, 2 a hang
    test_break: AtomicU32,
}

impl Shared {
    fn ring(&self) {
        *self.rang.lock().unwrap() = true;
        self.cv.notify_one();
    }
}

/// The running instance, for mpv's update callback (mac_video calls `wake`).
static CURRENT: Mutex<Option<Arc<Shared>>> = Mutex::new(None);

/// The video's display size for the next `Smooth::start`, w << 32 | h (`start_video`).
static START_VIDEO: AtomicU64 = AtomicU64::new(0);

/// The video's display size, given before `Smooth::start`: Apple's first session then
/// starts at the size it keeps. Started at the window's size, a 720p video moved to
/// 1280x780 at once, and that second session took 1275 ms.
pub fn start_video(w: u32, h: u32) {
    START_VIDEO.store(((w as u64) << 32) | h as u64, Ordering::Relaxed);
}

fn wake() {
    if let Some(s) = CURRENT.lock().unwrap().as_ref() {
        s.rings.fetch_add(1, Ordering::Relaxed);
        s.ring();
    }
}

/// An Objective-C object handed between threads (Metal objects are thread safe).
struct SendObj<T>(T);
unsafe impl<T> Send for SendObj<T> {}

pub struct Smooth {
    shared: Arc<Shared>,
    /// the Metal view (retained by its superview)
    view: *mut AnyObject,
    thread: Option<std::thread::JoinHandle<()>>,
    born: Instant,
    /// since when mpv plays in a window that can be seen (`failure`)
    playing_at: std::cell::Cell<Option<Instant>>,
}

/// Take the drawing over from the GL layer, unless this instance was stopped or
/// replaced. CURRENT's lock orders it against `stop`: a thread still building when
/// it was stopped never takes the layer's drawing away.
fn take_over(sh: &Arc<Shared>) -> bool {
    let cur = CURRENT.lock().unwrap();
    if *sh.stop.lock().unwrap() || !cur.as_ref().is_some_and(|c| Arc::ptr_eq(c, sh)) {
        return false;
    }
    crate::mac_video::set_external(true, Some(wake));
    *sh.taken.lock().unwrap() = Some(Instant::now());
    true
}

/// Give the drawing back to the GL layer, if this instance still has it.
fn give_back(sh: &Arc<Shared>) {
    let mut cur = CURRENT.lock().unwrap();
    if cur.as_ref().is_some_and(|c| Arc::ptr_eq(c, sh)) {
        *cur = None;
        crate::mac_video::set_external(false, None);
    }
}

/// hitTest: returns nil, so clicks reach the views below (the window's own handling)
unsafe extern "C-unwind" fn hit_none(_this: *mut AnyObject, _: Sel, _p: NSPoint) -> *mut AnyObject {
    std::ptr::null_mut()
}

fn view_class() -> *const AnyClass {
    static CLS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CLS.get_or_init(|| unsafe {
        let cls = ffi::objc_allocateClassPair(class!(NSView), c"ArkVidSmoothView".as_ptr(), 0);
        ffi::class_addMethod(cls, sel!(hitTest:), std::mem::transmute(hit_none as unsafe extern "C-unwind" fn(_, _, _) -> _), c"@@:{CGPoint=dd}".as_ptr());
        ffi::objc_registerClassPair(cls);
        cls as usize
    }) as *const AnyClass
}

fn system_device() -> Option<Retained<ProtocolObject<dyn MTLDevice>>> {
    MTLCreateSystemDefaultDevice()
}

/// The graphics card EZS-Core would use, and whether it is a built-in (low power) one.
pub fn adapter() -> (String, bool) {
    match system_device() {
        Some(d) => (d.name().to_string(), d.isLowPower()),
        None => (String::new(), false),
    }
}

struct Ask {
    text: String,
    yes: bool,
}

extern "C" fn ask_main(p: *mut c_void) {
    let a = unsafe { &mut *(p as *mut Ask) };
    unsafe {
        let alert: *mut AnyObject = msg_send![class!(NSAlert), new];
        let title = NSString::from_str("EZS Smooth Motion");
        let info = NSString::from_str(&a.text);
        let _: () = msg_send![alert, setMessageText: &*title];
        let _: () = msg_send![alert, setInformativeText: &*info];
        let _: () = msg_send![alert, setAlertStyle: 0usize]; // warning
        let yes = NSString::from_str("Yes");
        let no = NSString::from_str("No");
        let _: *mut AnyObject = msg_send![alert, addButtonWithTitle: &*yes];
        let _: *mut AnyObject = msg_send![alert, addButtonWithTitle: &*no];
        let r: isize = msg_send![alert, runModal];
        a.yes = r == 1000; // NSAlertFirstButtonReturn
        let _: () = msg_send![alert, release];
    }
}

/// The warning for a built-in graphics card: true goes on. Called from a thread of its
/// own; AppKit shows the alert on the main thread, and this thread waits for the answer.
pub fn ask_integrated(card: &str) -> bool {
    let mut a = Ask {
        text: format!("This computer's graphics ({card}) may not be powerful enough for reliable frame generation. The picture can stutter or fall behind.\n\nTurn on EZS Smooth Motion for this video anyway?"),
        yes: false,
    };
    unsafe {
        let main: bool = msg_send![class!(NSThread), isMainThread];
        if main {
            ask_main(&mut a as *mut Ask as *mut c_void);
        } else {
            dispatch_sync_f(&_dispatch_main_q, &mut a as *mut Ask as *mut c_void, ask_main);
        }
    }
    a.yes
}

/// The lowest refresh rate of the screens that the window of `view` overlaps.
pub fn lowest_refresh(view: isize) -> u32 {
    let mut low = 0u32;
    unsafe {
        let view = view as *mut AnyObject;
        if view.is_null() {
            return 0;
        }
        let win: *mut AnyObject = msg_send![view, window];
        if win.is_null() {
            return 0;
        }
        // the picture's own area, not the window with its title bar: a screen that only the
        // title bar touches does not cap smoothing
        let b: NSRect = msg_send![view, bounds];
        let nil: *mut AnyObject = std::ptr::null_mut();
        let b: NSRect = msg_send![view, convertRect: b, toView: nil];
        let wf: NSRect = msg_send![win, convertRectToScreen: b];
        let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
        let n: usize = msg_send![screens, count];
        let key = NSString::from_str("NSScreenNumber");
        for i in 0..n {
            let s: *mut AnyObject = msg_send![screens, objectAtIndex: i];
            let f: NSRect = msg_send![s, frame];
            let overlap = wf.origin.x < f.origin.x + f.size.width && f.origin.x < wf.origin.x + wf.size.width && wf.origin.y < f.origin.y + f.size.height && f.origin.y < wf.origin.y + wf.size.height;
            if !overlap {
                continue;
            }
            let mut hz = 0f64;
            let desc: *mut AnyObject = msg_send![s, deviceDescription];
            let num: *mut AnyObject = msg_send![desc, objectForKey: &*key];
            if !num.is_null() {
                let id: u32 = msg_send![num, unsignedIntValue];
                let mode = CGDisplayCopyDisplayMode(id);
                if !mode.is_null() {
                    hz = CGDisplayModeGetRefreshRate(mode);
                    CGDisplayModeRelease(mode);
                }
            }
            // built-in panels report 0 there; macOS 12+ knows their rate
            if hz < 1.0 {
                let has: bool = msg_send![s, respondsToSelector: sel!(maximumFramesPerSecond)];
                if has {
                    let m: isize = msg_send![s, maximumFramesPerSecond];
                    hz = m as f64;
                }
            }
            if hz > 1.0 {
                let hz = hz.round() as u32;
                low = if low == 0 { hz } else { low.min(hz) };
            }
        }
    }
    low
}

impl Smooth {
    /// Start smoothing with `engine`, drawing into a new Metal view just above the video
    /// view inside `view` (winit's NSView), `w` x `h` drawable pixels. Main thread.
    pub fn start(engine: Engine, view: isize, w: u32, h: u32) -> Result<Smooth, String> {
        if engine == Engine::Apple {
            crate::apple_fi::available()?;
        }
        let device = system_device().ok_or("no Metal device")?;
        let parent = view as *mut AnyObject;
        let below = crate::mac_video::video_view() as *mut AnyObject;
        if parent.is_null() || below.is_null() {
            return Err("no video view".into());
        }
        let (mview, layer) = unsafe {
            let layer: *mut AnyObject = msg_send![class!(CAMetalLayer), new];
            let _: () = msg_send![layer, setDevice: &*device];
            let _: () = msg_send![layer, setPixelFormat: BGRA8];
            let _: () = msg_send![layer, setFramebufferOnly: false];
            let _: () = msg_send![layer, setOpaque: true];
            let has: bool = msg_send![layer, respondsToSelector: sel!(setDisplaySyncEnabled:)];
            if has {
                let _: () = msg_send![layer, setDisplaySyncEnabled: true];
            }
            let _: () = msg_send![layer, setMaximumDrawableCount: 3usize];
            let _: () = msg_send![layer, setDrawableSize: objc2_foundation::NSSize::new(w.max(1) as f64, h.max(1) as f64)];
            let b: NSRect = msg_send![parent, bounds];
            let v: *mut AnyObject = msg_send![view_class(), alloc];
            let v: *mut AnyObject = msg_send![v, initWithFrame: b];
            let _: () = msg_send![v, setLayer: layer];
            let _: () = msg_send![v, setWantsLayer: true];
            let _: () = msg_send![v, setAutoresizingMask: 18usize]; // width | height sizable
            let win: *mut AnyObject = msg_send![parent, window];
            if !win.is_null() {
                let s: f64 = msg_send![win, backingScaleFactor];
                let _: () = msg_send![layer, setContentsScale: s];
                // mpv's GL layer is untagged: its values go to the screen as they are. The
                // same colour space as the screen keeps the Metal layer's colours equal.
                let scr: *mut AnyObject = msg_send![win, screen];
                if !scr.is_null() {
                    let ns: *mut AnyObject = msg_send![scr, colorSpace];
                    if !ns.is_null() {
                        let cg: *mut CGColorSpaceOpaque = msg_send![ns, CGColorSpace];
                        if !cg.is_null() {
                            let _: () = msg_send![layer, setColorspace: cg];
                        }
                    }
                }
            }
            // just above the video view, under every interface view
            let _: () = msg_send![parent, addSubview: v, positioned: 1isize, relativeTo: below];
            let _: () = msg_send![v, release];
            (v, layer)
        };
        let shared = Arc::new(Shared {
            rang: Mutex::new(true),
            cv: Condvar::new(),
            size: AtomicU64::new(((w as u64) << 32) | h as u64),
            latency_us: AtomicU64::new(0),
            max_hz: AtomicU32::new(0),
            video: AtomicU64::new(START_VIDEO.swap(0, Ordering::Relaxed)),
            fps_milli: AtomicU32::new(0),
            made: AtomicU32::new(0),
            held: AtomicU32::new(0),
            presents: AtomicU32::new(0),
            drawn: AtomicU32::new(0),
            taken: Mutex::new(None),
            error: Mutex::new(None),
            stop: Mutex::new(false),
            rings: AtomicU32::new(0),
            test_break: AtomicU32::new(0),
        });
        *CURRENT.lock().unwrap() = Some(shared.clone());
        // The engine's shaders take seconds to build (4.8 s measured): the thread takes the
        // drawing over from the GL layer only once they are ready, so the window never
        // waits. Until then, and after a failure, the GL layer keeps drawing.
        let (tx, rx) = mpsc::channel::<Result<(), String>>();
        let sh = shared.clone();
        // the threads' own hold on the layer: a thread that hangs outlives the view
        unsafe {
            let _: *mut AnyObject = msg_send![layer, retain];
            // `new` gave this function one too; the view and the threads keep theirs
            let _: () = msg_send![layer, release];
        }
        let job = SendObj((device, layer as usize));
        let spawned = std::thread::Builder::new().name("smooth".into()).spawn(move || {
            let SendObj((device, layer)) = job;
            if let Err(e) = run(engine, device, layer, sh.clone(), &tx) {
                crate::log(&format!("smooth motion: {e}"));
                give_back(&sh);
                *sh.error.lock().unwrap() = Some(e.clone());
                let _ = tx.send(Err(e));
            }
            unsafe {
                let _: () = msg_send![layer as *mut AnyObject, release];
            }
        });
        let undo = |shared: &Arc<Shared>| {
            *shared.stop.lock().unwrap() = true;
            shared.ring();
            give_back(shared);
            unsafe {
                let _: () = msg_send![mview, removeFromSuperview];
            }
        };
        let thread = match spawned {
            Ok(t) => t,
            Err(e) => {
                undo(&shared);
                unsafe {
                    let _: () = msg_send![layer, release];
                }
                return Err(e.to_string());
            }
        };
        // a failure the thread already met (none expected this soon) still undoes it here
        match rx.try_recv() {
            Ok(Err(e)) => {
                undo(&shared);
                Err(e)
            }
            _ => Ok(Smooth { shared, view: mview, thread: Some(thread), born: Instant::now(), playing_at: std::cell::Cell::new(None) }),
        }
    }

    /// Why smoothing failed, if it did: the thread ended with an error, no picture came
    /// within 3 s of the take-over while mpv plays and announced frames (a music file with
    /// a cover announces none), or the engine took over 20 s to build.
    /// `playing`: mpv is not paused or waiting, and the window can be seen.
    pub fn failure(&self, playing: bool) -> Option<String> {
        let since = if playing { Some(self.playing_at.get().unwrap_or_else(Instant::now)) } else { None };
        self.playing_at.set(since);
        if let Some(e) = self.shared.error.lock().unwrap().clone() {
            return Some(e);
        }
        let taken = *self.shared.taken.lock().unwrap();
        match taken {
            Some(t) if self.shared.rings.load(Ordering::Relaxed) >= 2 && t.elapsed() > Duration::from_secs(3) && since.is_some_and(|s| s.elapsed() > Duration::from_secs(3)) && self.shared.presents.load(Ordering::Relaxed) == 0 => {
                Some(if self.shared.drawn.load(Ordering::Relaxed) == 0 { "no frame from mpv within 3 s".into() } else { "no picture shown within 3 s".into() })
            }
            None if self.born.elapsed() > Duration::from_secs(20) => Some("the engine did not start within 20 s".into()),
            _ => None,
        }
    }

    pub fn resize(&self, w: u32, h: u32) {
        self.shared.size.store(((w as u64) << 32) | h as u64, Ordering::Relaxed);
        self.shared.ring();
    }

    /// The refresh rate the made frames must fit: the lowest of the screens the window
    /// touches (the user's call). Above it the made frames are skipped.
    pub fn set_max_hz(&self, hz: u32) {
        if self.shared.max_hz.swap(hz, Ordering::Relaxed) != hz {
            crate::log(&format!("smooth motion: lowest refresh {hz} Hz"));
        }
    }

    /// The video's display size (mpv's video-params/dw, dh): the engine needs no more
    /// pixels than the video has.
    pub fn set_video(&self, w: u32, h: u32) {
        let v = ((w as u64) << 32) | h as u64;
        if self.shared.video.swap(v, Ordering::Relaxed) != v {
            self.shared.ring();
        }
    }

    /// The video's own frame rate (mpv's container-fps). The 2x rate must fit the screen
    /// by this rate too: an engine too slow for the video makes mpv drop frames, which
    /// stretches the measured interval (a 60 fps video measured 44 ms) and passed the test.
    pub fn set_fps(&self, fps: f64) {
        let m = if fps.is_finite() && fps > 0.0 { (fps * 1000.0) as u32 } else { 0 };
        self.shared.fps_milli.store(m, Ordering::Relaxed);
    }

    /// How late the picture is: half a frame plus the model's time.
    pub fn latency(&self) -> Duration {
        Duration::from_micros(self.shared.latency_us.load(Ordering::Relaxed))
    }

    /// Made and held pairs, and pictures shown, so far.
    pub fn counts(&self) -> (u32, u32, u32) {
        (self.shared.made.load(Ordering::Relaxed), self.shared.held.load(Ordering::Relaxed), self.shared.presents.load(Ordering::Relaxed))
    }

    /// Frames mpv announced so far, and pictures shown: the first moving while the second
    /// stands still is a hang.
    pub fn progress(&self) -> (u32, u32) {
        (self.shared.rings.load(Ordering::Relaxed), self.shared.presents.load(Ordering::Relaxed))
    }

    /// Test hook: 1 ends the thread with an error, 2 hangs it.
    pub fn test_break(&self, how: u32) {
        self.shared.test_break.store(how, Ordering::Relaxed);
        self.shared.ring();
    }

    /// End the threads, remove the Metal view and give the layer the drawing back.
    /// False: the thread hangs; it is left behind. Main thread.
    pub fn stop(mut self) -> bool {
        *self.shared.stop.lock().unwrap() = true;
        self.shared.ring();
        // A thread still building the engine (seconds) is left to end on its own: it
        // sees `stop` and never takes the drawing over (`take_over`). Joined, the window
        // waited for the build.
        let building = self.shared.taken.lock().unwrap().is_none();
        let mut ended = true;
        if let Some(t) = self.thread.take() {
            if !building {
                let t0 = Instant::now();
                while !t.is_finished() && t0.elapsed() < Duration::from_secs(2) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                ended = t.is_finished();
                if ended {
                    let _ = t.join();
                }
            }
        }
        give_back(&self.shared);
        // the layer draws again even if a stopped instance held the drawing
        if CURRENT.lock().unwrap().is_none() {
            crate::mac_video::set_external(false, None);
        }
        unsafe {
            let _: () = msg_send![self.view, removeFromSuperview];
        }
        ended
    }
}

/// Wait until `due`, to well under a millisecond: sleep while more than 2 ms are left,
/// then spin.
fn wait_until(due: Instant) {
    loop {
        let left = due.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        if left > Duration::from_millis(2) {
            std::thread::sleep(left - Duration::from_millis(2));
        } else {
            std::hint::spin_loop();
        }
    }
}

type Tex = Retained<ProtocolObject<dyn MTLTexture>>;

enum Job {
    /// a picture and when it is due
    Show(SendObj<Tex>, Instant),
    Resize(u32, u32),
    Stop,
}

/// Gaps between instants: count, mean, spread, least and most, in ms.
fn spread(at: &[Instant]) -> String {
    let g: Vec<f64> = at.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1000.0).collect();
    let mean = g.iter().sum::<f64>() / g.len().max(1) as f64;
    let sd = (g.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / g.len().max(1) as f64).sqrt();
    let (lo, hi) = g.iter().fold((f64::MAX, 0f64), |(a, b), x| (a.min(*x), b.max(*x)));
    format!("{} gaps, mean {mean:.1} ms, sd {sd:.1}, min {lo:.1}, max {hi:.1}", g.len())
}

/// Show each picture at its time, in order. Only this thread waits for a drawable, so
/// a covered window never holds the render thread (and mpv) back.
fn present_loop(queue: SendObj<Retained<ProtocolObject<dyn MTLCommandQueue>>>, layer: usize, jobs: mpsc::Receiver<Job>, sh: Arc<Shared>, probe: bool) {
    let queue = queue.0;
    let layer = layer as *mut AnyObject;
    let mut shown_at: Vec<Instant> = Vec::new();
    let shot = std::env::var("ARKVID_SMOOTH_SHOT").ok();
    // test hook: show nothing, as a stuck drawable would (the 3 s check must fire)
    let blind = std::env::var_os("ARKVID_TEST_SMOOTH_BLIND").is_some();
    for job in jobs {
        match job {
            Job::Stop => break,
            Job::Resize(w, h) => unsafe {
                let _: () = msg_send![layer, setDrawableSize: objc2_foundation::NSSize::new(w as f64, h as f64)];
            },
            Job::Show(tex, due) => objc2::rc::autoreleasepool(|_| unsafe {
                let tex = tex.0;
                wait_until(due);
                if blind {
                    return;
                }
                let drawable: *mut AnyObject = msg_send![layer, nextDrawable];
                if drawable.is_null() {
                    return;
                }
                let dt: *mut ProtocolObject<dyn MTLTexture> = msg_send![drawable, texture];
                let Some(dt) = dt.as_ref() else { return };
                // a picture from before a resize does not fit the new drawables
                if (dt.width(), dt.height()) != (tex.width(), tex.height()) {
                    return;
                }
                let Some(cb) = queue.commandBuffer() else { return };
                let Some(blit) = cb.blitCommandEncoder() else { return };
                blit.copyFromTexture_toTexture(&tex, dt);
                // test hook (ARKVID_SMOOTH_SHOT=<file>): the 300th picture shown, as raw
                // BGRA, read from the drawable itself (screen capture is not always allowed)
                let shot = match &shot {
                    Some(p) if sh.presents.load(Ordering::Relaxed) == 300 => {
                        let d = MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(MTLPixelFormat::BGRA8Unorm, dt.width(), dt.height(), false);
                        d.setStorageMode(MTLStorageMode::Shared);
                        queue.device().newTextureWithDescriptor(&d).map(|t| {
                            blit.copyFromTexture_toTexture(dt, &t);
                            (p.clone(), t)
                        })
                    }
                    _ => None,
                };
                blit.endEncoding();
                let _: () = msg_send![&*cb, presentDrawable: drawable];
                cb.commit();
                if let Some((p, t)) = shot {
                    cb.waitUntilCompleted();
                    let (w, h) = (t.width(), t.height());
                    let mut px = vec![0u8; w * h * 4];
                    t.getBytes_bytesPerRow_fromRegion_mipmapLevel(std::ptr::NonNull::new(px.as_mut_ptr() as *mut c_void).unwrap(), w * 4, MTLRegion { origin: MTLOrigin { x: 0, y: 0, z: 0 }, size: MTLSize { width: w, height: h, depth: 1 } }, 0);
                    let _ = std::fs::write(&p, &px);
                    crate::log(&format!("smooth shot: {w}x{h} to {p}"));
                }
                sh.presents.fetch_add(1, Ordering::Relaxed);
                if probe {
                    let now = Instant::now();
                    shown_at.push(now);
                    if now - shown_at[0] >= Duration::from_secs(2) {
                        crate::log(&format!("smooth pacing: {}", spread(&shown_at)));
                        shown_at.clear();
                    }
                }
            }),
        }
    }
}

/// The engine making the frames.
enum Gen {
    Ezs(ezs_core::Core, ezs_core::Stream),
    Apple(crate::apple_fi::AppleFi),
}

/// A pair's outcome, as smooth_win reads ezs_core::Pair.
struct PairOut {
    show: bool,
    /// the verdict, for the probe log
    why: String,
    /// the model's GPU time (EZS-Core), ms
    gpu: f64,
}

impl Gen {
    fn push(&mut self, t: &ProtocolObject<dyn MTLTexture>) -> Result<Option<PairOut>, String> {
        match self {
            Gen::Ezs(_, s) => Ok(s.push_texture(t).map_err(|e| e.to_string())?.map(|p| PairOut { show: p.show, why: format!("gpu {:.1} ms, {:?}", p.gpu_ms, p.decision), gpu: p.gpu_ms })),
            Gen::Apple(a) => Ok(a.push_texture(t)?.map(|show| PairOut { show, why: String::new(), gpu: 0.0 })),
        }
    }
    fn reset(&mut self) {
        match self {
            Gen::Ezs(_, s) => s.reset(),
            Gen::Apple(a) => a.reset(),
        }
    }
    fn made(&self) -> &ProtocolObject<dyn MTLTexture> {
        match self {
            Gen::Ezs(_, s) => s.made(),
            Gen::Apple(a) => a.made(),
        }
    }
}

/// The output of one size: an IOSurface that OpenGL draws into and Metal reads.
struct Target {
    w: u32,
    h: u32,
    surf: *mut c_void,
    gl_tex: u32,
    fbo: u32,
    tex: Tex,
}

/// The engine at its own size: mpv's frame is scaled down to it, the engine makes its
/// frame there, and the made frame is scaled up to the window.
struct Eng {
    w: u32,
    h: u32,
    gen: Gen,
}

/// The two scaling passes: an area average down, Catmull-Rom up.
const SCALE_SRC: &str = r#"
#include <metal_stdlib>
using namespace metal;
constexpr sampler lin(coord::normalized, filter::linear, address::clamp_to_edge);
kernel void down(texture2d<float, access::sample> src [[texture(0)]], texture2d<float, access::write> dst [[texture(1)]], uint2 id [[thread_position_in_grid]]) {
    if (id.x >= dst.get_width() || id.y >= dst.get_height()) return;
    float2 sz = float2(dst.get_width(), dst.get_height());
    float2 r = float2(src.get_width(), src.get_height()) / sz;
    // each linear tap averages 2 x 2 source pixels: n x n taps cover the footprint
    int n = clamp(int(ceil(max(r.x, r.y) * 0.5)), 1, 4);
    float4 acc = 0.0;
    for (int j = 0; j < n; j++) {
        for (int i = 0; i < n; i++) {
            float2 o = (float2(i, j) + 0.5) / float(n) - 0.5;
            acc += src.sample(lin, (float2(id) + 0.5 + o) / sz);
        }
    }
    dst.write(acc / float(n * n), id);
}
kernel void up(texture2d<float, access::sample> src [[texture(0)]], texture2d<float, access::write> dst [[texture(1)]], uint2 id [[thread_position_in_grid]]) {
    if (id.x >= dst.get_width() || id.y >= dst.get_height()) return;
    float2 ss = float2(src.get_width(), src.get_height());
    float2 p = (float2(id) + 0.5) * ss / float2(dst.get_width(), dst.get_height());
    float2 tc = floor(p - 0.5) + 0.5;
    float2 f = p - tc;
    float2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    float2 w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    float2 w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    float2 w3 = f * f * (-0.5 + 0.5 * f);
    float2 w12 = w1 + w2;
    float2 t0 = (tc - 1.0) / ss;
    float2 t3 = (tc + 2.0) / ss;
    float2 t12 = (tc + w2 / w12) / ss;
    float4 c = src.sample(lin, float2(t0.x, t0.y)) * w0.x * w0.y
             + src.sample(lin, float2(t12.x, t0.y)) * w12.x * w0.y
             + src.sample(lin, float2(t3.x, t0.y)) * w3.x * w0.y
             + src.sample(lin, float2(t0.x, t12.y)) * w0.x * w12.y
             + src.sample(lin, float2(t12.x, t12.y)) * w12.x * w12.y
             + src.sample(lin, float2(t3.x, t12.y)) * w3.x * w12.y
             + src.sample(lin, float2(t0.x, t3.y)) * w0.x * w3.y
             + src.sample(lin, float2(t12.x, t3.y)) * w12.x * w3.y
             + src.sample(lin, float2(t3.x, t3.y)) * w3.x * w3.y;
    dst.write(clamp(c, 0.0, 1.0), id);
}
"#;

type Pso = Retained<ProtocolObject<dyn MTLComputePipelineState>>;

fn scalers(device: &ProtocolObject<dyn MTLDevice>) -> Result<(Pso, Pso), String> {
    let lib = device.newLibraryWithSource_options_error(&NSString::from_str(SCALE_SRC), None).map_err(|e| format!("scaler shader: {}", e.localizedDescription()))?;
    let pso = |name: &str| -> Result<Pso, String> {
        let f = lib.newFunctionWithName(&NSString::from_str(name)).ok_or("scaler shader has no kernel")?;
        device.newComputePipelineStateWithFunction_error(&f).map_err(|e| format!("scaler pipeline: {}", e.localizedDescription()))
    };
    Ok((pso("down")?, pso("up")?))
}

/// Scale `src` into all of `dst` with `pso`.
fn scale(cb: &ProtocolObject<dyn MTLCommandBuffer>, pso: &Pso, src: &ProtocolObject<dyn MTLTexture>, dst: &ProtocolObject<dyn MTLTexture>) -> Result<(), String> {
    let e = cb.computeCommandEncoder().ok_or("could not make a Metal compute encoder")?;
    e.setComputePipelineState(pso);
    unsafe {
        e.setTexture_atIndex(Some(src), 0);
        e.setTexture_atIndex(Some(dst), 1);
    }
    let tg = MTLSize { width: 16, height: 16, depth: 1 };
    let n = MTLSize { width: dst.width().div_ceil(16), height: dst.height().div_ceil(16), depth: 1 };
    e.dispatchThreadgroups_threadsPerThreadgroup(n, tg);
    e.endEncoding();
    Ok(())
}

/// The engine's largest size for a `dw` x `dh` drawable: the drawable's shape, no more
/// pixels than the video shows (`vw` x `vh`, 0 unknown) and at most 1920 x 1080 of area.
/// Apple's engine also fits 1920 x 1080 (long side x short side).
fn engine_cap(dw: u32, dh: u32, vw: u32, vh: u32, apple: bool) -> (u32, u32) {
    let (w, h) = (dw as f64, dh as f64);
    let mut s = 1.0f64;
    if vw > 0 && vh > 0 {
        let fit = (w / vw as f64).min(h / vh as f64);
        if fit > 1.0 {
            s = 1.0 / fit;
        }
    }
    let cap = 1920.0 * 1080.0;
    let area = w * h * s * s;
    if area > cap {
        s *= (cap / area).sqrt();
    }
    // Apple's low-latency engine takes 1920 x 1080 at most: at 1844 x 1124 its session
    // started, then each frame failed ("Processor is not initialized")
    if apple {
        s = s.min(1920.0 / w.max(h)).min(1080.0 / w.min(h));
    }
    (even(w * s), even(h * s))
}

/// An even size of at least 64.
fn even(x: f64) -> u32 {
    ((x.round() as u32) & !1).max(64)
}

/// Full detail while the model sees at most about 0.6 million pixels, else half.
fn detail_for(w: u32, h: u32) -> ezs_core::Detail {
    if w as u64 * h as u64 <= 600_000 { ezs_core::Detail::Full } else { ezs_core::Detail::Half }
}

fn make_eng(core: &Option<ezs_core::Core>, device: &ProtocolObject<dyn MTLDevice>, w: u32, h: u32, early: &mut Option<crate::apple_fi::AppleFi>) -> Result<Eng, String> {
    let gen = match core {
        Some(c) => Gen::Ezs(c.clone(), ezs_core::Stream::new(c, w, h, detail_for(w, h)).map_err(|e| e.to_string())?),
        None => match early.take() {
            // the session started before the loop, if the size still fits
            Some(a) if (a.made().width(), a.made().height()) == (w as usize, h as usize) => Gen::Apple(a),
            _ => Gen::Apple(crate::apple_fi::AppleFi::new(device, w, h)?),
        },
    };
    Ok(Eng { w, h, gen })
}

impl Target {
    fn free_gl(&self) {
        unsafe {
            glDeleteFramebuffers(1, &self.fbo);
            glDeleteTextures(1, &self.gl_tex);
        }
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        unsafe { CFRelease(self.surf) };
    }
}

/// IOSurfaceRef as Metal's method signature names it (objc2 checks the type code).
#[repr(C)]
struct IOSurfaceOpaque {
    _p: [u8; 0],
}
unsafe impl objc2::encode::RefEncode for IOSurfaceOpaque {
    const ENCODING_REF: objc2::encode::Encoding = objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("__IOSurface", &[]));
}

/// CGColorSpaceRef as CAMetalLayer's setColorspace: names it.
#[repr(C)]
struct CGColorSpaceOpaque {
    _p: [u8; 0],
}
unsafe impl objc2::encode::RefEncode for CGColorSpaceOpaque {
    const ENCODING_REF: objc2::encode::Encoding = objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGColorSpace", &[]));
}

/// A BGRA IOSurface of `w` x `h`.
unsafe fn surface(w: u32, h: u32) -> Result<*mut c_void, String> {
    let d: *mut AnyObject = msg_send![class!(NSMutableDictionary), new];
    let put = |k: &str, v: u32| {
        let key = NSString::from_str(k);
        let n: *mut AnyObject = msg_send![class!(NSNumber), numberWithUnsignedInt: v];
        let _: () = msg_send![d, setObject: n, forKey: &*key];
    };
    put("IOSurfaceWidth", w);
    put("IOSurfaceHeight", h);
    put("IOSurfaceBytesPerElement", 4);
    put("IOSurfaceBytesPerRow", w * 4);
    put("IOSurfacePixelFormat", 0x4247_5241); // 'BGRA'
    let s = IOSurfaceCreate(d as *const c_void);
    let _: () = msg_send![d, release];
    if s.is_null() {
        return Err("no IOSurface".into());
    }
    Ok(s)
}

fn texture(device: &ProtocolObject<dyn MTLDevice>, w: u32, h: u32, private: bool) -> Result<Tex, String> {
    let d = unsafe { MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(MTLPixelFormat::BGRA8Unorm, w as usize, h as usize, false) };
    d.setUsage(MTLTextureUsage::ShaderRead | MTLTextureUsage::ShaderWrite);
    if private {
        d.setStorageMode(MTLStorageMode::Private);
    }
    device.newTextureWithDescriptor(&d).ok_or_else(|| "could not make a Metal texture".to_string())
}

fn run(engine: Engine, device: Retained<ProtocolObject<dyn MTLDevice>>, layer: usize, sh: Arc<Shared>, ready: &mpsc::Sender<Result<(), String>>) -> Result<(), String> {
    // EZS-Core on the same device the layer shows on
    let core = match engine {
        Engine::Ezs => {
            // one build at a time: turned on and off 8 times on a cold shader cache, 8 builds
            // ran at once and the last took over 14 s. The next one finds the cache warm.
            static BUILD: Mutex<()> = Mutex::new(());
            let _one = BUILD.lock().unwrap_or_else(|e| e.into_inner());
            if *sh.stop.lock().unwrap() {
                return Ok(());
            }
            let gpu = ezs_core::Gpu::with_device(device.clone()).map_err(|e| e.to_string())?;
            let shaders = ezs_core::rife::Shaders::new(&gpu).map_err(|e| e.to_string())?;
            let weights = ezs_core::rife::Weights::new(&gpu).map_err(|e| e.to_string())?;
            Some(ezs_core::Core { gpu, shaders, weights })
        }
        Engine::Apple => None,
    };
    let queue = match &core {
        Some(c) => c.gpu.queue.clone(),
        None => device.newCommandQueue().ok_or("could not make a Metal command queue")?,
    };
    // test hook: mpv's FLIP_Y for the IOSurface. 0 (the default, as on Windows) puts the
    // top row first in Metal's view of the surface; 1 showed the picture upside down.
    let flip = std::env::var("ARKVID_SMOOTH_FLIP").is_ok_and(|v| v != "0");
    let probe = std::env::var_os("ARKVID_SMOOTH_PROBE").is_some();
    let (jobs, jobs_rx) = mpsc::channel::<Job>();
    let presenter = {
        let q = SendObj(queue.clone());
        let sh = sh.clone();
        std::thread::Builder::new()
            .name("smooth-present".into())
            .spawn(move || present_loop(q, layer, jobs_rx, sh, probe))
            .map_err(|e| e.to_string())?
    };
    if *sh.stop.lock().unwrap() {
        let _ = jobs.send(Job::Stop);
        let _ = presenter.join();
        return Ok(());
    }
    // Apple's session takes seconds to start (2.7 s measured): start it for the current
    // size before the GL layer stands down, so the picture keeps moving meanwhile
    let mut early: Option<crate::apple_fi::AppleFi> = None;
    if core.is_none() {
        let size = sh.size.load(Ordering::Relaxed);
        let v = sh.video.load(Ordering::Relaxed);
        let (w, h) = engine_cap(((size >> 32) as u32).max(64), ((size & 0xffff_ffff) as u32).max(64), (v >> 32) as u32, (v & 0xffff_ffff) as u32, true);
        let t = Instant::now();
        early = Some(crate::apple_fi::AppleFi::new(&device, w, h)?);
        crate::log(&format!("smooth motion: Apple session {w}x{h} started in {} ms", t.elapsed().as_millis()));
        if *sh.stop.lock().unwrap() {
            let _ = jobs.send(Job::Stop);
            let _ = presenter.join();
            return Ok(());
        }
    }
    if !take_over(&sh) {
        let _ = jobs.send(Job::Stop);
        let _ = presenter.join();
        crate::log("smooth motion: stopped while building");
        return Ok(());
    }
    let _ = ready.send(Ok(()));
    crate::log(&format!("smooth motion: started ({engine:?}, {})", device.name()));

    // none yet: the first frame sets the drawable size (the window may have changed size
    // while the engine was built)
    let mut chain_size = u64::MAX;
    let mut arrived: Vec<Instant> = Vec::new();
    // the steady frame clock: the last frame's slot
    let mut clock: Option<Instant> = None;
    let mut target: Option<Target> = None;
    let mut last_frame: Option<Instant> = None;
    let mut interval = Duration::from_millis(42);
    // real pictures in flight to the presenter: a ring of copies, one slot each
    let mut ring: Vec<Tex> = Vec::new();
    let mut next = 0usize;
    // the engine's copies at its own size, and that size (w << 32 | h)
    let mut smalls: Vec<Tex> = Vec::new();
    let mut small_size = 0u64;
    let mut next_small = 0usize;
    // probe: mpv draw time, hand-over time, frames
    let mut times = [0f64; 3];
    let (down, up) = scalers(&device)?;
    // The engine runs on a thread of its own, and this thread waits for each frame to be
    // done. Overlapping mpv's next frame with the engine (test hook ARKVID_SMOOTH_OVERLAP=1)
    // measured worse: OpenGL and Metal then share the GPU, mpv's draw took 28 ms instead of
    // 7, and 25% of made frames came late (pacing sd 11 ms against 4 to 6 ms in turn).
    // Apple's engine overlaps by default (ARKVID_SMOOTH_OVERLAP=0 turns it off): it takes
    // about 20 ms a pair at any size (1280x780 and 1772x1080 alike), so in turn mpv got
    // 24 of 30 frames a second (1080p, 3420x2084 window); overlapped, 30 of 30, 60 shown.
    let overlap = match std::env::var("ARKVID_SMOOTH_OVERLAP").ok().as_deref() {
        Some(v) => v == "1",
        None => engine == Engine::Apple,
    };
    let eng_size = Arc::new(AtomicU64::new(0));
    let model_us = Arc::new(AtomicU64::new(12_000));
    let (frames, frames_rx) = mpsc::sync_channel::<Frame>(1);
    let (done_tx, done) = mpsc::sync_channel::<()>(4);
    let worker = {
        let job = SendObj((core, early.take(), device.clone(), queue.clone(), up, jobs.clone()));
        let (sh, eng_size, model_us) = (sh.clone(), eng_size.clone(), model_us.clone());
        std::thread::Builder::new()
            .name("smooth-engine".into())
            .spawn(move || {
                // the whole wrapper moves (a pattern would capture its non-Send parts)
                let job = job;
                let SendObj((core, early, device, queue, up, jobs)) = job;
                engine_loop(Worker { core, early, device, queue, up, jobs, sh, eng_size, model_us, probe, done: done_tx }, frames_rx)
            })
            .map_err(|e| e.to_string())?
    };
    let result = (|| -> Result<(), String> {
        loop {
            let _pool = Pool::new();
            match sh.test_break.swap(0, Ordering::Relaxed) {
                1 => return Err("test: broken on purpose".into()),
                2 => loop {
                    std::thread::sleep(Duration::from_secs(3600));
                },
                _ => {}
            }
            {
                let mut g = sh.rang.lock().unwrap();
                while !*g {
                    g = sh.cv.wait_timeout(g, Duration::from_millis(100)).unwrap().0;
                    if *sh.stop.lock().unwrap() {
                        break;
                    }
                }
                *g = false;
            }
            if *sh.stop.lock().unwrap() {
                break;
            }
            let size = sh.size.load(Ordering::Relaxed);
            // EZS-Core's stream takes 64 x 64 and up
            let (w, h) = (((size >> 32) as u32).max(64), ((size & 0xffff_ffff) as u32).max(64));
            if size != chain_size {
                let _ = jobs.send(Job::Resize(w, h));
                chain_size = size;
            }
            if target.as_ref().is_none_or(|t| (t.w, t.h) != (w, h)) {
                if let Some(t) = target.take() {
                    crate::mac_video::locked(|_| t.free_gl());
                }
                let surf = unsafe { surface(w, h)? };
                let tex: Option<Tex> = unsafe {
                    let d = MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(MTLPixelFormat::BGRA8Unorm, w as usize, h as usize, false);
                    d.setUsage(MTLTextureUsage::ShaderRead);
                    msg_send![&*device, newTextureWithDescriptor: &*d, iosurface: surf as *mut IOSurfaceOpaque, plane: 0usize]
                };
                let Some(tex) = tex else {
                    unsafe { CFRelease(surf) };
                    return Err("Metal could not read the IOSurface".into());
                };
                ring.clear();
                for _ in 0..8 {
                    ring.push(texture(&device, w, h, true)?);
                }
                let gl = crate::mac_video::locked(|ctx| unsafe {
                    let (mut gl_tex, mut fbo) = (0u32, 0u32);
                    glGenTextures(1, &mut gl_tex);
                    glBindTexture(GL_TEXTURE_RECTANGLE, gl_tex);
                    let e = CGLTexImageIOSurface2D(ctx, GL_TEXTURE_RECTANGLE, GL_RGBA, w as c_int, h as c_int, GL_BGRA, GL_UNSIGNED_INT_8_8_8_8_REV, surf, 0);
                    glGenFramebuffers(1, &mut fbo);
                    glBindFramebuffer(GL_FRAMEBUFFER, fbo);
                    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_RECTANGLE, gl_tex, 0);
                    let st = glCheckFramebufferStatus(GL_FRAMEBUFFER);
                    glBindFramebuffer(GL_FRAMEBUFFER, 0);
                    glBindTexture(GL_TEXTURE_RECTANGLE, 0);
                    (gl_tex, fbo, e, st)
                });
                let Some((gl_tex, fbo, e, st)) = gl else {
                    unsafe { CFRelease(surf) };
                    return Err("no mpv render context".into());
                };
                let t = Target { w, h, surf, gl_tex, fbo, tex };
                if e != 0 || st != GL_FRAMEBUFFER_COMPLETE {
                    crate::mac_video::locked(|_| t.free_gl());
                    return Err(format!("OpenGL could not draw into the IOSurface (error {e}, status {st:#x})"));
                }
                crate::log(&format!("smooth motion: {w}x{h}"));
                last_frame = None;
                target = Some(t);
            }
            // the engine's copies follow the size the engine thread chose
            let es = eng_size.load(Ordering::Relaxed);
            if es != small_size {
                smalls.clear();
                if es != 0 {
                    for _ in 0..4 {
                        smalls.push(texture(&device, (es >> 32) as u32, (es & 0xffff_ffff) as u32, true)?);
                    }
                }
                small_size = es;
            }
            let t = target.as_ref().unwrap();
            let r0 = Instant::now();
            // mpv draws the frame, with every effect, into the IOSurface; Metal reads it
            // only after the GPU finished (glFinish)
            let drawn = crate::mac_video::locked(|_| unsafe {
                let flags = crate::mac_video::update();
                if flags & UPDATE_FRAME == 0 {
                    return false;
                }
                crate::mac_video::render_fbo(t.fbo, w as i32, h as i32, flip);
                glFinish();
                crate::mac_video::report_swap();
                true
            });
            if drawn != Some(true) {
                continue;
            }
            sh.drawn.fetch_add(1, Ordering::Relaxed);
            // the frame's spacing: a gap over 4 frames is a pause or a seek, the pair is not
            // a pair
            let now = Instant::now();
            let gap = last_frame.map(|l| now - l);
            last_frame = Some(now);
            let fresh = gap.is_none_or(|g| g > interval * 4 || g > Duration::from_millis(250));
            if !fresh {
                let g = gap.unwrap_or_default();
                // a steady clock from jittery arrivals
                interval = interval.mul_f64(0.9) + g.mul_f64(0.1);
            }
            let t0 = Instant::now();
            if probe {
                arrived.push(t0);
            }
            // A steady clock, locked to the arrivals: each frame's slot is the last slot
            // plus one frame, pulled 10% toward its real arrival.
            let slot = match clock {
                Some(c) if !fresh => {
                    let c: Instant = c + interval;
                    if t0 >= c { c + (t0 - c).mul_f64(0.1) } else { c - (c - t0).mul_f64(0.1) }
                }
                _ => t0,
            };
            clock = Some(slot);
            // A fixed lead from the slot: the made frame at slot + lead, the real one half a
            // frame later. The lead covers the model and the arrivals' spread.
            // the lead uses the engine's measured time (the engine thread keeps it)
            let model = Duration::from_micros(model_us.load(Ordering::Relaxed));
            let lead = model.mul_f64(1.3) + Duration::from_millis(15);
            let half = interval / 2;
            let made_at = slot + lead;
            sh.latency_us.store((lead + half).as_micros() as u64, Ordering::Relaxed);
            // one GPU pass, waited for (mpv's next frame overwrites the IOSurface): the
            // engine's copy at its size, and the real frame's copy at full size
            let real = ring[next % ring.len()].clone();
            next += 1;
            let small = if smalls.is_empty() { None } else { Some(smalls[next_small % smalls.len()].clone()) };
            next_small += 1;
            {
                let cb = queue.commandBuffer().ok_or("could not make a Metal command buffer")?;
                if let Some(s) = &small {
                    scale(&cb, &down, &t.tex, s)?;
                }
                let blit = cb.blitCommandEncoder().ok_or("could not make a Metal blit encoder")?;
                unsafe { blit.copyFromTexture_toTexture(&t.tex, &real) };
                blit.endEncoding();
                cb.commit();
                cb.waitUntilCompleted();
            }
            let f = Frame { small, real, fresh, t0, made_at, half, interval, w, h };
            // the engine thread ended (an error): stop
            if frames.send(f).is_err() {
                break;
            }
            if !overlap && done.recv().is_err() {
                break;
            }
            if probe {
                times[0] += (t0 - r0).as_secs_f64();
                times[1] += t0.elapsed().as_secs_f64();
                times[2] += 1.0;
            }
            // test hook (ARKVID_SMOOTH_PROBE): the spacing of frames from mpv, every 2 s
            if probe && arrived.len() > 1 && t0 - arrived[0] >= Duration::from_secs(2) {
                crate::log(&format!(
                    "smooth arrivals: {}; per frame: mpv draw {:.1} ms, copies and hand-over {:.1} ms",
                    spread(&arrived),
                    times[0] * 1000.0 / times[2],
                    times[1] * 1000.0 / times[2]
                ));
                times = [0.0; 3];
                arrived.clear();
            }
        }
        Ok(())
    })();
    // the engine thread ends when its frames end; then the presenter
    drop(frames);
    let worked = worker.join().unwrap_or_else(|_| Err("the engine thread stopped".into()));
    let _ = jobs.send(Job::Stop);
    let _ = presenter.join();
    if let Some(t) = target.take() {
        crate::mac_video::locked(|_| t.free_gl());
    }
    crate::log("smooth motion: stopped");
    result.and(worked)
}

/// One frame for the engine thread.
struct Frame {
    /// mpv's frame at the engine's size; None before the engine has a size
    small: Option<Tex>,
    /// mpv's frame at full size, for the presenter
    real: Tex,
    /// a pause or seek came before it: no pair
    fresh: bool,
    /// when mpv's frame was drawn: the model's time counts from here
    t0: Instant,
    made_at: Instant,
    half: Duration,
    interval: Duration,
    /// the drawable
    w: u32,
    h: u32,
}
unsafe impl Send for Frame {}

/// What the engine thread owns.
struct Worker {
    core: Option<ezs_core::Core>,
    early: Option<crate::apple_fi::AppleFi>,
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    up: Pso,
    jobs: mpsc::Sender<Job>,
    sh: Arc<Shared>,
    /// the engine's size, w << 32 | h, for the render thread's copies
    eng_size: Arc<AtomicU64>,
    /// the engine's time per pair (average), microseconds: the lead
    model_us: Arc<AtomicU64>,
    probe: bool,
    /// one per frame done (dropped when nobody waits)
    done: mpsc::SyncSender<()>,
}

/// The engine thread: picks the engine's size, makes the frame between each two, scales
/// it up to the window and hands both pictures to the presenter.
fn engine_loop(wk: Worker, frames: mpsc::Receiver<Frame>) -> Result<(), String> {
    let Worker { core, mut early, device, queue, up, jobs, sh, eng_size, model_us, probe, done } = wk;
    let apple_engine = core.is_none();
    let probe_timing = std::env::var("ARKVID_SMOOTH_PROBE").is_ok_and(|v| v == "timing");
    // the engine at its own size; `cap` its largest, `step` the share of it in use (the
    // adaptation steps it), `key` the drawable and video the cap was worked out for
    let mut eng: Option<Eng> = None;
    let mut cap = (0u32, 0u32);
    let mut key = (u64::MAX, u64::MAX);
    let mut step = 1.0f64;
    // the last step down: the share and engine ms before it; the lowest share that helped
    let mut down_from: Option<(f64, f64)> = None;
    let mut min_step = 0.0f64;
    // engine ms per pair, its average and how many pairs ran over or under
    let mut eng_ms: Option<f64> = None;
    let (mut over, mut under) = (0u32, 0u32);
    let mut model = Duration::from_millis(12);
    // the last pair did not fit the screen: the engine starts fresh once it does
    let mut unfit = false;
    // made pictures in flight to the presenter, at the drawable's size
    let mut ring: Vec<Tex> = Vec::new();
    let mut ring_size = (0u32, 0u32);
    let mut next = 0usize;
    // probe: engine ms, model GPU ms, pairs; scale up ms, made frames, made frames late
    let mut times = [0f64; 6];
    // probe: per made frame, ms from mpv's frame to the made frame ready, and to the engine's start
    let mut ready_ms: Vec<(f64, f64)> = Vec::new();
    let mut log_at = Instant::now();
    let err = |e: String| {
        crate::log(&format!("smooth motion: {e}"));
        e
    };
    for f in frames {
        let _pool = Pool::new();
        let (w, h) = (f.w, f.h);
        if ring_size != (w, h) {
            ring.clear();
            for _ in 0..8 {
                ring.push(texture(&device, w, h, true).map_err(err)?);
            }
            ring_size = (w, h);
        }
        // the engine's size: its cap follows the drawable and the video (Apple's session
        // starts in 77 to 101 ms on an M4, so it follows the video too)
        let size = ((w as u64) << 32) | h as u64;
        let video = sh.video.load(Ordering::Relaxed);
        let mut rebuild = false;
        if key != (size, video) {
            key = (size, video);
            let c = engine_cap(w, h, (video >> 32) as u32, (video & 0xffff_ffff) as u32, apple_engine);
            if c != cap {
                cap = c;
                step = 1.0;
                min_step = 0.0;
                down_from = None;
                rebuild = true;
            }
        }
        // Adapt to the measured engine time: over 55% of a frame for 10 pairs steps the
        // size down by 0.8 (640 wide at least), under 25% for 120 pairs steps it up by 1.25.
        // A step down that did not cut the time by 10% is undone, and the size stays
        // there: the model's time has a floor that a smaller picture does not lower.
        if !apple_engine && eng.is_some() {
            let floor = (640.0 / cap.0 as f64).min(1.0).max(min_step);
            let now_ms = eng_ms.unwrap_or(0.0);
            if over >= 10 {
                match down_from.take() {
                    Some((s0, ms0)) if now_ms >= ms0 * 0.9 => {
                        crate::log(&format!("smooth engine: a smaller size did not help ({ms0:.1} ms to {now_ms:.1} ms), back up"));
                        step = s0;
                        min_step = s0;
                        rebuild = true;
                    }
                    _ if step > floor => {
                        down_from = Some((step, now_ms));
                        step = (step * 0.8).max(floor);
                        rebuild = true;
                    }
                    _ => {}
                }
            } else if under >= 120 && step < 1.0 {
                down_from = None;
                step = (step * 1.25).min(1.0);
                rebuild = true;
            }
        }
        if rebuild || eng.is_none() {
            let (ew, eh) = (even(cap.0 as f64 * step), even(cap.1 as f64 * step));
            if eng.as_ref().map(|e| (e.w, e.h)) != Some((ew, eh)) {
                let tb = Instant::now();
                // the old engine goes first: both at once would hold twice the memory
                drop(eng.take());
                eng = Some(make_eng(&core, &device, ew, eh, &mut early).map_err(err)?);
                eng_size.store(((ew as u64) << 32) | eh as u64, Ordering::Relaxed);
                let d = if apple_engine { "apple".to_string() } else { format!("{:?}", detail_for(ew, eh)) };
                crate::log(&format!(
                    "smooth engine {ew}x{eh} detail {d} (model {:.1} ms, interval {:.1} ms, built in {:.1} ms, window {w}x{h})",
                    eng_ms.unwrap_or(0.0),
                    f.interval.as_secs_f64() * 1000.0,
                    tb.elapsed().as_secs_f64() * 1000.0
                ));
            }
            eng_ms = None;
            over = 0;
            under = 0;
        }
        let en = eng.as_mut().unwrap();
        let show_real = |jobs: &mpsc::Sender<Job>| {
            let _ = jobs.send(Job::Show(SendObj(f.real.clone()), f.made_at + f.half));
        };
        // a copy from before the engine had this size: the real frame only
        let Some(small) = f.small.as_ref().filter(|s| (s.width(), s.height()) == (en.w as usize, en.h as usize)) else {
            en.gen.reset();
            show_real(&jobs);
            let _ = done.try_send(());
            continue;
        };
        // twice the frame rate must fit the slowest screen the window touches; above
        // it (a 60 fps video on a 60 Hz screen) only the real frames are shown. The
        // video's own rate counts too (`set_fps`). The engine then does no work: its
        // time would only make mpv drop real frames.
        let hz = sh.max_hz.load(Ordering::Relaxed) as f64;
        // (the measured interval only while the rate is unknown: its average dips below a
        // 30 fps frame after late frames, and 22 of 200 pairs were held for it)
        let fps = match sh.fps_milli.load(Ordering::Relaxed) {
            0 => 1.0 / f.interval.as_secs_f64(),
            m => m as f64 / 1000.0,
        };
        let fits = hz <= 0.0 || 2.0 * fps <= hz * 1.05;
        if !fits {
            let n = sh.held.fetch_add(1, Ordering::Relaxed);
            if probe && n % 30 == 0 {
                crate::log(&format!("smooth held: does not fit {hz} Hz, {fps:.2} fps"));
            }
            unfit = true;
            show_real(&jobs);
            let _ = done.try_send(());
            continue;
        }
        if f.fresh || unfit {
            en.gen.reset();
            unfit = false;
        }
        let t0 = Instant::now();
        let pair = en.gen.push(small).map_err(err)?;
        let took = t0.elapsed();
        if let Some(p) = &pair {
            let ms = took.as_secs_f64() * 1000.0;
            if probe {
                times[0] += ms;
                times[1] += p.gpu;
                times[2] += 1.0;
            }
            let avg = eng_ms.map_or(ms, |a| a * 0.9 + ms * 0.1);
            eng_ms = Some(avg);
            let iv = f.interval.as_secs_f64() * 1000.0;
            if avg > 0.55 * iv {
                over += 1;
                under = 0;
            } else if avg < 0.25 * iv {
                under += 1;
                over = 0;
            } else {
                over = 0;
                under = 0;
            }
        }
        // test hook (ARKVID_SMOOTH_PROBE): where a bright object sits in the frame before,
        // the made frame and the frame after (engine pixels); halfway between is motion
        // ARKVID_SMOOTH_PROBE=timing skips it: each reading stalls the engine thread (about
        // 80 ms at 1180 x 718 in a debug build) and spoils the pacing numbers
        if probe && !probe_timing && pair.as_ref().is_some_and(|p| p.show) && sh.made.load(Ordering::Relaxed) % 15 == 0 {
            if let Gen::Ezs(c, s) = &en.gen {
                let w = en.w;
                let cx = |px: Vec<u8>| -> f64 {
                    let (mut sum, mut n) = (0f64, 0f64);
                    for (i, p) in px.chunks_exact(4).enumerate() {
                        if p[0] > 200 && p[1] > 200 && p[2] > 200 {
                            sum += (i as u32 % w) as f64;
                            n += 1.0;
                        }
                    }
                    if n > 0.0 { sum / n } else { -1.0 }
                };
                let g = &c.gpu;
                let (a, m, b) = (g.read_texture(s.previous()), g.read_texture(s.made()), g.read_texture(s.current()));
                if let (Ok(a), Ok(m), Ok(b)) = (a, m, b) {
                    crate::log(&format!("smooth probe: before x {:.1}, made x {:.1}, after x {:.1}", cx(a), cx(m), cx(b)));
                }
            }
        }
        match pair {
            Some(p) if p.show => {
                // the made frame scaled up to the window, at its slot; waited for, as
                // Apple's engine works on a queue of its own
                let r = ring[next % ring.len()].clone();
                next += 1;
                let ts = Instant::now();
                let cb = queue.commandBuffer().ok_or("could not make a Metal command buffer").map_err(|e| err(e.into()))?;
                scale(&cb, &up, en.gen.made(), &r).map_err(err)?;
                cb.commit();
                cb.waitUntilCompleted();
                if probe {
                    times[3] += ts.elapsed().as_secs_f64() * 1000.0;
                    times[4] += 1.0;
                }
                sh.made.fetch_add(1, Ordering::Relaxed);
                // the model's time for the lead: from mpv's frame to the made frame ready,
                // the hand-over and the scaling included
                model = model.mul_f64(0.9) + f.t0.elapsed().mul_f64(0.1);
                model_us.store(model.as_micros() as u64, Ordering::Relaxed);
                if probe {
                    if f.made_at < Instant::now() {
                        times[5] += 1.0;
                    }
                    ready_ms.push((f.t0.elapsed().as_secs_f64() * 1000.0, (t0 - f.t0).as_secs_f64() * 1000.0));
                }
                let _ = jobs.send(Job::Show(SendObj(r), f.made_at));
            }
            Some(p) => {
                let n = sh.held.fetch_add(1, Ordering::Relaxed);
                if probe && n % 30 == 0 {
                    crate::log(&format!("smooth held: interval {:.1} ms, {}", f.interval.as_secs_f64() * 1000.0, p.why));
                }
            }
            None => {}
        }
        // the real frame half a frame later
        show_real(&jobs);
        let _ = done.try_send(());
        if probe && log_at.elapsed() >= Duration::from_secs(2) {
            log_at = Instant::now();
            let n = times[2].max(1.0);
            crate::log(&format!(
                "smooth engine thread: per pair engine {:.1} ms, model gpu {:.1} ms; scale up {:.1} ms; lead {:.1} ms, made frames late {} of {}",
                times[0] / n,
                times[1] / n,
                times[3] / times[4].max(1.0),
                (model.mul_f64(1.3) + Duration::from_millis(15)).as_secs_f64() * 1000.0,
                times[5],
                times[4]
            ));
            times = [0.0; 6];
            ready_ms.sort_by(|a, b| a.0.total_cmp(&b.0));
            let q = |p: f64| ready_ms.get(((ready_ms.len() as f64 - 1.0) * p) as usize).copied().unwrap_or_default();
            crate::log(&format!(
                "smooth ready: frame to made frame p50 {:.1} ms, p90 {:.1} ms, max {:.1} ms (wait before the engine at those: {:.1}, {:.1}, {:.1})",
                q(0.5).0,
                q(0.9).0,
                q(1.0).0,
                q(0.5).1,
                q(0.9).1,
                q(1.0).1
            ));
            ready_ms.clear();
        }
    }
    Ok(())
}
