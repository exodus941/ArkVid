//! Smooth motion (Windows): 2x frame generation by EZS-Core (github.com/mhassan999/EZS-Core),
//! per file, off by default.
//!
//! While it is on, mpv runs with vo=libmpv and draws each frame, with every effect
//! (colour, filters, HDR Fixer, zoom, crop), through its OpenGL render API into a Direct3D
//! 11 texture of EZS-Core's device (WGL_NV_DX_interop2). EZS-Core makes the frame between
//! each two, and this thread shows the made frame, then the real one half a frame later,
//! in a window of its own under the interface. The picture is late by half a frame plus
//! the model's time; `latency()` says how much, and the caller delays the sound by it.
//! Off, mpv goes back to its own window output (gpu-next) and this thread ends.

use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use ezs_core::windows::core::Interface;
use ezs_core::windows::Win32::Foundation::HWND as WHWND;
use ezs_core::windows::Win32::Graphics::Direct3D11::*;
use ezs_core::windows::Win32::Graphics::Dxgi::Common::*;
use ezs_core::windows::Win32::Graphics::Dxgi::*;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::GetDC;
use windows_sys::Win32::Graphics::OpenGL::*;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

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

// WGL_NV_DX_interop2
type DxOpen = unsafe extern "system" fn(*mut c_void) -> *mut c_void;
type DxClose = unsafe extern "system" fn(*mut c_void) -> i32;
type DxRegister = unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32) -> *mut c_void;
type DxUnregister = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;
type DxLock = unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> i32;
type GenFb = unsafe extern "system" fn(i32, *mut u32);
type BindFb = unsafe extern "system" fn(u32, u32);
type FbTex = unsafe extern "system" fn(u32, u32, u32, u32, i32);

const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const WGL_ACCESS_WRITE_DISCARD_NV: u32 = 2;
/// mpv_render_update: a new frame is due
const UPDATE_FRAME: u64 = 1;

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
    /// made and held pairs, for the log
    made: AtomicU32,
    held: AtomicU32,
    /// pictures shown, made and real
    presents: AtomicU32,
    stop: Mutex<bool>,
    /// frames mpv announced (the update callback)
    rings: AtomicU32,
    /// why the thread ended or cannot show pictures (`failure`)
    error: Mutex<Option<String>>,
    /// test hook (pipe arkvid-smooth-break): 1 an error, 2 a hang
    test_break: AtomicU32,
}

pub struct Smooth {
    shared: Arc<Shared>,
    out: HWND,
    thread: Option<std::thread::JoinHandle<()>>,
}

unsafe extern "C" fn on_update(p: *mut c_void) {
    let s = &*(p as *const Shared);
    s.rings.fetch_add(1, Ordering::Relaxed);
    *s.rang.lock().unwrap() = true;
    s.cv.notify_one();
}

unsafe extern "system" fn out_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCHITTEST {
        return HTTRANSPARENT as LRESULT;
    }
    DefWindowProcW(h, msg, wp, lp)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The graphics card EZS-Core would use, and whether it is a built-in (integrated) one:
/// Intel, or an AMD card with under 1 GB of its own memory.
pub fn adapter() -> (String, bool) {
    unsafe {
        let Ok(f) = CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) else { return (String::new(), false) };
        let Ok(a) = f.EnumAdapterByGpuPreference::<IDXGIAdapter1>(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) else { return (String::new(), false) };
        let Ok(d) = a.GetDesc1() else { return (String::new(), false) };
        let name = String::from_utf16_lossy(&d.Description).trim_end_matches('\0').to_string();
        let integrated = d.VendorId == 0x8086 || (d.VendorId == 0x1002 && d.DedicatedVideoMemory < (1 << 30));
        (name, integrated)
    }
}

/// The warning for a built-in graphics card: true goes on. Runs on a thread of its own.
pub fn ask_integrated(card: &str) -> bool {
    let text = wide(&format!(
        "This computer's graphics ({card}) may not be powerful enough for reliable frame generation. The picture can stutter or fall behind.\n\nTurn on EZS Smooth Motion for this video anyway?"
    ));
    let title = wide("EZS Smooth Motion");
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONWARNING | MB_SETFOREGROUND) == IDYES }
}

/// The lowest refresh rate of the monitors that the window `hwnd` overlaps.
pub fn lowest_refresh(hwnd: isize) -> u32 {
    use windows_sys::Win32::Foundation::{BOOL, LPARAM as LP, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, DEVMODEW, ENUM_CURRENT_SETTINGS, HDC, HMONITOR, MONITORINFOEXW};
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, data: LP) -> BOOL {
        let mut mi: MONITORINFOEXW = std::mem::zeroed();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(m, &mut mi as *mut MONITORINFOEXW as *mut _) != 0 {
            let mut dm: DEVMODEW = std::mem::zeroed();
            dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            if EnumDisplaySettingsW(mi.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dm) != 0 && dm.dmDisplayFrequency > 1 {
                let low = &mut *(data as *mut u32);
                *low = if *low == 0 { dm.dmDisplayFrequency } else { (*low).min(dm.dmDisplayFrequency) };
            }
        }
        1
    }
    let mut r: RECT = unsafe { std::mem::zeroed() };
    let mut low = 0u32;
    unsafe {
        // the client area, never the window rectangle: a maximized window's rectangle
        // reaches 8 px past its screen (the invisible border), and the screen beside it
        // (100 Hz) capped smoothing on the user's 180 Hz screen
        if windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd as HWND, &mut r) != 0 {
            let mut tl = windows_sys::Win32::Foundation::POINT { x: r.left, y: r.top };
            let mut br = windows_sys::Win32::Foundation::POINT { x: r.right, y: r.bottom };
            windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd as HWND, &mut tl);
            windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd as HWND, &mut br);
            let r = RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y };
            // only the monitors the picture touches
            EnumDisplayMonitors(std::ptr::null_mut(), &r, Some(each), &mut low as *mut u32 as LP);
        }
    }
    low
}

impl Smooth {
    /// Start smoothing on `mpv`, drawing into a new window over `parent`'s client area
    /// (`w` x `h`). The caller then sets mpv's vo to libmpv.
    /// `cards`: the graphics cards chosen in the menu (empty: EZS-Core picks the fastest).
    pub fn start(mpv: Arc<crate::mpv::Mpv>, parent: isize, w: u32, h: u32, cards: Vec<String>) -> Result<Smooth, String> {
        let out = unsafe {
            let inst = GetModuleHandleW(std::ptr::null());
            let class = wide("ArkVidSmooth");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(out_proc),
                hInstance: inst,
                lpszClassName: class.as_ptr(),
                hCursor: std::ptr::null_mut(),
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), WS_CHILD | WS_VISIBLE | WS_DISABLED | WS_CLIPSIBLINGS, 0, 0, w as i32, h as i32, parent as HWND, std::ptr::null_mut(), inst, std::ptr::null());
            if hwnd.is_null() {
                return Err("no output window".into());
            }
            // under every overlay (they are children of the same window)
            SetWindowPos(hwnd, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            hwnd
        };
        let shared = Arc::new(Shared {
            rang: Mutex::new(true),
            cv: Condvar::new(),
            size: AtomicU64::new(((w as u64) << 32) | h as u64),
            latency_us: AtomicU64::new(0),
            max_hz: AtomicU32::new(0),
            made: AtomicU32::new(0),
            held: AtomicU32::new(0),
            presents: AtomicU32::new(0),
            stop: Mutex::new(false),
            rings: AtomicU32::new(0),
            error: Mutex::new(None),
            test_break: AtomicU32::new(0),
        });
        let (tx, rx) = mpsc::channel::<Result<(), String>>();
        let sh = shared.clone();
        let sh_err = shared.clone();
        let out_i = out as isize;
        let thread = std::thread::Builder::new()
            .name("smooth".into())
            .spawn(move || {
                let err = &sh_err.error;
                if let Err(e) = run(mpv, out_i, sh, &tx, &cards) {
                    let _ = tx.send(Err(e.clone()));
                    *err.lock().unwrap() = Some(e);
                }
            })
            .map_err(|e| e.to_string())?;
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => Ok(Smooth { shared, out, thread: Some(thread) }),
            r => {
                unsafe { DestroyWindow(out) };
                Err(match r {
                    Ok(Err(e)) => e,
                    _ => "smooth motion did not start".into(),
                })
            }
        }
    }

    pub fn resize(&self, w: u32, h: u32) {
        unsafe { SetWindowPos(self.out, HWND_BOTTOM, 0, 0, w as i32, h as i32, SWP_NOACTIVATE) };
        self.shared.size.store(((w as u64) << 32) | h as u64, Ordering::Relaxed);
        self.ring();
    }

    /// How late the picture is: half a frame plus the model's time.
    /// The refresh rate the made frames must fit: the lowest of the monitors the window
    /// touches (the user's call). Above it the made frames are skipped.
    pub fn set_max_hz(&self, hz: u32) {
        if self.shared.max_hz.swap(hz, Ordering::Relaxed) != hz {
            crate::log(&format!("smooth motion: lowest refresh {hz} Hz"));
        }
    }

    pub fn latency(&self) -> Duration {
        Duration::from_micros(self.shared.latency_us.load(Ordering::Relaxed))
    }

    /// Why smoothing stopped working, if it did: the thread ended, or the screen output
    /// failed. The caller restarts it.
    pub fn failure(&self) -> Option<String> {
        self.shared.error.lock().unwrap().clone()
    }

    /// Frames mpv announced so far, and pictures shown: the first moving while the second
    /// stands still is a hang.
    pub fn progress(&self) -> (u32, u32) {
        (self.shared.rings.load(Ordering::Relaxed), self.shared.presents.load(Ordering::Relaxed))
    }

    /// Test hook: 1 ends the thread with an error, 2 hangs it.
    pub fn test_break(&self, how: u32) {
        self.shared.test_break.store(how, Ordering::Relaxed);
    }

    /// Made and held pairs so far.
    pub fn counts(&self) -> (u32, u32, u32) {
        (self.shared.made.load(Ordering::Relaxed), self.shared.held.load(Ordering::Relaxed), self.shared.presents.load(Ordering::Relaxed))
    }

    fn ring(&self) {
        *self.shared.rang.lock().unwrap() = true;
        self.shared.cv.notify_one();
    }

    /// End the thread (after the caller gave mpv its own output back) and the window.
    /// False: the thread hangs (a graphics driver fault). It is left behind, and no new
    /// one can start: mpv allows one render context.
    pub fn stop(mut self) -> bool {
        *self.shared.stop.lock().unwrap() = true;
        self.ring();
        let mut ended = true;
        if let Some(t) = self.thread.take() {
            let t0 = Instant::now();
            while !t.is_finished() && t0.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(5));
            }
            ended = t.is_finished();
            if ended {
                let _ = t.join();
            }
        }
        unsafe { DestroyWindow(self.out) };
        ended
    }
}

unsafe extern "C" fn gl_proc(_: *mut c_void, name: *const c_char) -> *mut c_void {
    let p = wglGetProcAddress(name as *const u8);
    if let Some(p) = p {
        let v = p as usize;
        if v > 3 && v != usize::MAX {
            return v as *mut c_void;
        }
    }
    static GL: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
    let lib = *GL.get_or_init(|| LoadLibraryW(wide("opengl32.dll").as_ptr()) as isize);
    GetProcAddress(lib as _, name as *const u8).map(|f| f as *mut c_void).unwrap_or(std::ptr::null_mut())
}

/// Wait until `due`, to well under a millisecond: sleep while more than 2 ms are left
/// (with the system timer at 1 ms, see `run`), then spin.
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

unsafe fn ext<T>(name: &str) -> Result<T, String> {
    let n = std::ffi::CString::new(name).unwrap();
    let p = gl_proc(std::ptr::null_mut(), n.as_ptr());
    if p.is_null() {
        return Err(format!("the graphics driver lacks {name}"));
    }
    Ok(std::mem::transmute_copy(&p))
}

/// A COM object handed to the presenter thread (the device is multithread protected).
struct SendCom<T>(T);
unsafe impl<T> Send for SendCom<T> {}

enum Job {
    /// a picture and when it is due
    Show(SendCom<ID3D11Texture2D>, Instant),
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

/// Show each picture at its time, in order.
fn present_loop(chain: SendCom<IDXGISwapChain1>, ctx: SendCom<ID3D11DeviceContext4>, jobs: mpsc::Receiver<Job>, sh: Arc<Shared>, probe: bool) {
    let (chain, ctx) = (chain.0, ctx.0);
    let mut shown_at: Vec<Instant> = Vec::new();
    let mut stats: Vec<(u32, u32)> = Vec::new();
    let mut last_stat = (0u32, 0u32);
    for job in jobs {
        match job {
            Job::Stop => break,
            Job::Resize(w, h) => unsafe {
                if let Err(e) = chain.ResizeBuffers(2, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0)) {
                    // the pictures no longer fit the output: nothing would show
                    *sh.error.lock().unwrap() = Some(format!("the output would not resize to {w}x{h}: {e}"));
                }
            },
            Job::Show(tex, due) => unsafe {
                let Ok(back) = chain.GetBuffer::<ID3D11Texture2D>(0) else { continue };
                ctx.CopyResource(&back, &tex.0);
                wait_until(due);
                let hr = chain.Present(0, DXGI_PRESENT(0));
                // a failure, not a status such as "the window is covered"
                if hr.0 < 0 {
                    *sh.error.lock().unwrap() = Some(format!("the graphics card stopped showing pictures ({:#x})", hr.0));
                }
                sh.presents.fetch_add(1, Ordering::Relaxed);
                if probe {
                    let now = Instant::now();
                    shown_at.push(now);
                    // what the screen did: the refresh each shown picture first appeared on
                    let mut st = DXGI_FRAME_STATISTICS::default();
                    if chain.GetFrameStatistics(&mut st).is_ok() && st.PresentCount != last_stat.0 {
                        stats.push((st.PresentCount, st.SyncRefreshCount));
                        last_stat = (st.PresentCount, st.SyncRefreshCount);
                    }
                    if now - shown_at[0] >= Duration::from_secs(2) {
                        crate::log(&format!("smooth pacing: {}", spread(&shown_at)));
                        // refreshes each picture stayed on screen: count of 1, 2, 3 ... ;
                        // a picture never shown counts as lost
                        let mut hist = std::collections::BTreeMap::<u32, u32>::new();
                        let mut lost = 0;
                        for w in stats.windows(2) {
                            let (dp, dr) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
                            if dp == 1 {
                                *hist.entry(dr).or_default() += 1;
                            } else {
                                lost += dp.saturating_sub(1);
                            }
                        }
                        crate::log(&format!("smooth refreshes per picture: {hist:?}, lost {lost}, presents {}", shown_at.len()));
                        stats.clear();
                        shown_at.clear();
                    }
                }
            },
        }
    }
}

/// The output texture of one size: on EZS-Core's device, shared with OpenGL.
struct Target {
    w: u32,
    h: u32,
    tex: ID3D11Texture2D,
    gl_tex: u32,
    fbo: u32,
    handle: *mut c_void,
    stream: ezs_core::Stream,
}

/// Which card draws and which works out the motion, for the cards chosen in the menu.
/// mpv draws through OpenGL, which shares only with a Direct3D device on its own card
/// (`gl`): so that card always draws. A chosen card other than it works out the motion;
/// with no such card, `gl` does all. No choice: EZS-Core's own pick, as before.
/// A name the PC no longer has is dropped.
pub fn card_plan(cards: &[String], have: &[String], gl: Option<String>) -> (Option<String>, Option<String>) {
    let c: Vec<&String> = cards.iter().filter(|n| have.contains(n)).collect();
    if c.is_empty() {
        return (None, None);
    }
    let make = c.iter().find(|n| Some(**n) != gl.as_ref()).map(|s| s.to_string());
    (gl, make)
}

fn run(mpv: Arc<crate::mpv::Mpv>, out: isize, sh: Arc<Shared>, ready: &mpsc::Sender<Result<(), String>>, cards: &[String]) -> Result<(), String> {
    unsafe {
        // OpenGL runs on the card of the main screen (the hidden window below opens there)
        let gl = {
            use ezs_core::windows::Win32::Foundation::POINT;
            use ezs_core::windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
            ezs_core::gpu::adapter_of_monitor(MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY))
        };
        let (show, make) = card_plan(cards, &ezs_core::gpu::adapters(), gl);
        let core = ezs_core::Core::new(show.as_deref()).map_err(|e| e.to_string())?;
        // the second card: a failure there leaves the work on the first
        let far = match make.as_deref().map(ezs_core::Far::spawn) {
            Some(Ok(f)) => Some(f),
            Some(Err(e)) => {
                crate::log(&format!("smooth motion: second card failed: {e}"));
                None
            }
            None => None,
        };
        crate::log(&format!("smooth motion: card {}{}", core.gpu.name, far.as_ref().map(|f| format!(", motion on {}", f.name())).unwrap_or_default()));
        // OpenGL: a hidden window's context, made current on this thread
        let class = wide("STATIC");
        let gl_win = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 16, 16, std::ptr::null_mut(), std::ptr::null_mut(), GetModuleHandleW(std::ptr::null()), std::ptr::null());
        let dc = GetDC(gl_win);
        let pfd = PIXELFORMATDESCRIPTOR {
            nSize: std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u16,
            nVersion: 1,
            dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
            iPixelType: PFD_TYPE_RGBA,
            cColorBits: 32,
            iLayerType: PFD_MAIN_PLANE as u8,
            ..std::mem::zeroed()
        };
        let pf = ChoosePixelFormat(dc, &pfd);
        SetPixelFormat(dc, pf, &pfd);
        let glc = wglCreateContext(dc);
        if glc.is_null() || wglMakeCurrent(dc, glc) == 0 {
            return Err("no OpenGL context".into());
        }
        let dx_open: DxOpen = ext("wglDXOpenDeviceNV")?;
        let dx_close: DxClose = ext("wglDXCloseDeviceNV")?;
        let dx_register: DxRegister = ext("wglDXRegisterObjectNV")?;
        let dx_unregister: DxUnregister = ext("wglDXUnregisterObjectNV")?;
        let dx_lock: DxLock = ext("wglDXLockObjectsNV")?;
        let dx_unlock: DxLock = ext("wglDXUnlockObjectsNV")?;
        let gen_fb: GenFb = ext("glGenFramebuffers")?;
        let bind_fb: BindFb = ext("glBindFramebuffer")?;
        let fb_tex: FbTex = ext("glFramebufferTexture2D")?;
        let dx = dx_open(core.gpu.dev.as_raw());
        if dx.is_null() {
            return Err("the graphics driver cannot share Direct3D 11 with OpenGL".into());
        }
        // mpv's render context
        let sym = |n: &str| mpv.sym(n).ok_or(format!("libmpv lacks {n}"));
        let create: RenderCreate = std::mem::transmute(sym("mpv_render_context_create")?);
        let set_cb: RenderSetCb = std::mem::transmute(sym("mpv_render_context_set_update_callback")?);
        let update: RenderUpdate = std::mem::transmute(sym("mpv_render_context_update")?);
        let render: Render = std::mem::transmute(sym("mpv_render_context_render")?);
        let swap: RenderSwap = std::mem::transmute(sym("mpv_render_context_report_swap")?);
        let free: RenderFree = std::mem::transmute(sym("mpv_render_context_free")?);
        let mut init = GlInit { get_proc_address: gl_proc, ctx: std::ptr::null_mut() };
        let mut ps = [
            Param { kind: 1, data: c"opengl".as_ptr() as *mut c_void },
            Param { kind: 2, data: &mut init as *mut GlInit as *mut c_void },
            Param { kind: 0, data: std::ptr::null_mut() },
        ];
        let mut rctx: *mut c_void = std::ptr::null_mut();
        // right after a restart mpv may still be letting the last context go (error -20
        // on a card change 0.5 s after a restart): a few tries, 100 ms apart
        let mut r = create(&mut rctx, mpv.handle(), ps.as_mut_ptr());
        for _ in 0..10 {
            if r >= 0 && !rctx.is_null() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            r = create(&mut rctx, mpv.handle(), ps.as_mut_ptr());
        }
        if r < 0 || rctx.is_null() {
            return Err(format!("mpv render context: error {r}"));
        }
        set_cb(rctx, Some(on_update), Arc::as_ptr(&sh) as *mut c_void);
        // the output window's swap chain
        let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(|e| e.to_string())?;
        let size0 = sh.size.load(Ordering::Relaxed);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: (size0 >> 32) as u32,
            Height: (size0 & 0xffff_ffff) as u32,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        let chain = factory.CreateSwapChainForHwnd(&core.gpu.dev, WHWND(out as _), &desc, None, None).map_err(|e| e.to_string())?;
        let mut chain_size = size0;
        // The presenter: its own thread shows each picture at its time. Timed on this thread,
        // the waits held mpv's next frame back (it arrived every 35 ms, not 33.3).
        let probe = std::env::var_os("ARKVID_SMOOTH_PROBE").is_some();
        let pacing_only = std::env::var("ARKVID_SMOOTH_PROBE").is_ok_and(|v| v == "pacing");
        let (jobs, jobs_rx) = mpsc::channel::<Job>();
        let presenter = {
            let chain = SendCom(chain.clone());
            let ctx = SendCom(core.gpu.ctx.clone());
            let sh = sh.clone();
            std::thread::Builder::new()
                .name("smooth-present".into())
                .spawn(move || present_loop(chain, ctx, jobs_rx, sh, probe))
                .map_err(|e| e.to_string())?
        };
        let _ = ready.send(Ok(()));
        crate::log("smooth motion: started");
        // the system timer at 1 ms while smoothing runs (wait_until), put back at the end
        ezs_core::windows::Win32::Media::timeBeginPeriod(1);

        let mut arrived: Vec<Instant> = Vec::new();
        // the steady frame clock: the last frame's slot
        let mut clock: Option<Instant> = None;
        let mut target: Option<Target> = None;
        let mut last_frame: Option<Instant> = None;
        let mut interval = Duration::from_millis(42);
        let mut model = Duration::from_millis(12);
        // pictures in flight to the presenter: a ring of copies, one slot each
        let mut ring: Vec<ID3D11Texture2D> = Vec::new();
        let mut next = 0usize;
        // every way out of the loop goes through the clean-up below: an error that left at
        // once kept mpv's render context, and the picture stayed frozen while the sound
        // played on
        let mut frames = || -> Result<(), String> { loop {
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
                return Ok(());
            }
            let size = sh.size.load(Ordering::Relaxed);
            let (w, h) = (((size >> 32) as u32).max(16), ((size & 0xffff_ffff) as u32).max(16));
            if size != chain_size {
                let _ = jobs.send(Job::Resize(w, h));
                chain_size = size;
            }
            if target.as_ref().is_none_or(|t| (t.w, t.h) != (w, h)) {
                if let Some(t) = target.take() {
                    dx_unregister(dx, t.handle);
                }
                let td = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    ..Default::default()
                };
                let mut tex = None;
                core.gpu.dev.CreateTexture2D(&td, None, Some(&mut tex)).map_err(|e| e.to_string())?;
                let tex = tex.unwrap();
                ring.clear();
                for _ in 0..8 {
                    let mut r = None;
                    core.gpu.dev.CreateTexture2D(&td, None, Some(&mut r)).map_err(|e| e.to_string())?;
                    ring.push(r.unwrap());
                }
                let mut gl_tex = 0u32;
                glGenTextures(1, &mut gl_tex);
                let handle = dx_register(dx, tex.as_raw(), gl_tex, GL_TEXTURE_2D, WGL_ACCESS_WRITE_DISCARD_NV);
                if handle.is_null() {
                    return Err("the graphics driver would not share the picture".into());
                }
                let mut fbo = 0u32;
                gen_fb(1, &mut fbo);
                let mut hs = [handle];
                dx_lock(dx, 1, hs.as_mut_ptr());
                bind_fb(GL_FRAMEBUFFER, fbo);
                fb_tex(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, gl_tex, 0);
                dx_unlock(dx, 1, hs.as_mut_ptr());
                let stream = match &far {
                    Some(f) => ezs_core::Stream::with_far(&core, f, w, h, ezs_core::Detail::Auto),
                    None => ezs_core::Stream::new(&core, w, h, ezs_core::Detail::Auto),
                }
                .map_err(|e| e.to_string())?;
                crate::log(&format!("smooth motion: {w}x{h}"));
                target = Some(Target { w, h, tex, gl_tex, fbo, handle, stream });
            }
            let t = target.as_mut().unwrap();
            let flags = update(rctx);
            if flags & UPDATE_FRAME == 0 {
                continue;
            }
            // mpv draws the frame, with every effect, into the shared texture
            let mut hs = [t.handle];
            if dx_lock(dx, 1, hs.as_mut_ptr()) == 0 {
                return Err("the graphics driver would not lend the picture to OpenGL".into());
            }
            let mut f = Fbo { fbo: t.fbo as c_int, w: w as c_int, h: h as c_int, internal_format: 0 };
            // mpv draws top row first into a GL texture shared with Direct3D: no flip (with
            // flip 1 the picture showed flipped vertically)
            let mut flip: c_int = 0;
            let mut rp = [
                Param { kind: 3, data: &mut f as *mut Fbo as *mut c_void },
                Param { kind: 4, data: &mut flip as *mut c_int as *mut c_void },
                Param { kind: 0, data: std::ptr::null_mut() },
            ];
            render(rctx, rp.as_mut_ptr());
            glFlush();
            dx_unlock(dx, 1, hs.as_mut_ptr());
            swap(rctx);
            // the frame's spacing: a gap over 4 frames is a pause or a seek, the pair is not
            // a pair
            let now = Instant::now();
            let gap = last_frame.map(|l| now - l);
            last_frame = Some(now);
            let fresh = gap.is_none_or(|g| g > interval * 4 || g > Duration::from_millis(250));
            if fresh {
                t.stream.reset();
            } else if let Some(g) = gap {
                // a steady clock from jittery arrivals
                interval = interval.mul_f64(0.9) + g.mul_f64(0.1);
            }
            let t0 = Instant::now();
            if probe {
                arrived.push(t0);
            }
            // A steady clock, locked to the arrivals: mpv hands frames over on the display's
            // refresh grid, 23 to 45 ms apart for a 30 fps video at 100 Hz. Each frame's slot
            // is the last slot plus one frame, pulled 10% toward its real arrival.
            let slot = match clock {
                Some(c) if !fresh => {
                    let c: Instant = c + interval;
                    if t0 >= c { c + (t0 - c).mul_f64(0.1) } else { c - (c - t0).mul_f64(0.1) }
                }
                _ => t0,
            };
            clock = Some(slot);
            // A fixed lead from the slot: the made frame at slot + lead, the real one half a
            // frame later. Shown as soon as made, the made frame came ~11 ms after its frame
            // and the real one 5.5 ms after that: gaps of 5.5 and 38 ms, not 16.7. The lead
            // covers the model and the arrivals' spread (12 ms either side of the slot).
            let lead = model.mul_f64(1.3) + Duration::from_millis(15);
            let pair = t.stream.push_texture(&t.tex).map_err(|e| e.to_string())?;
            model = model.mul_f64(0.9) + t0.elapsed().mul_f64(0.1);
            let half = interval / 2;
            let made_at = slot + lead;
            sh.latency_us.store((lead + half).as_micros() as u64, Ordering::Relaxed);
            // test hook (ARKVID_SMOOTH_PROBE): where a bright object sits in the frame before,
            // the made frame and the frame after; a made frame halfway between is motion
            // (ARKVID_SMOOTH_PROBE=pacing skips it: the reads stall the card)
            if probe && !pacing_only && pair.as_ref().is_some_and(|p| p.show) && sh.made.load(Ordering::Relaxed) % 15 == 0 {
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
                let g = &core.gpu;
                let (a, m, b) = (g.read_texture(t.stream.previous()), g.read_texture(t.stream.made()), g.read_texture(t.stream.current()));
                if let (Ok(a), Ok(m), Ok(b)) = (a, m, b) {
                    crate::log(&format!("smooth probe: before x {:.1}, made x {:.1}, after x {:.1}", cx(a), cx(m), cx(b)));
                }
            }
            // the made frame at its slot, the real one half a frame later (the presenter)
            let mut send = |tex: &ID3D11Texture2D, due: Instant| {
                let r = &ring[next % ring.len()];
                next += 1;
                core.gpu.ctx.CopyResource(r, tex);
                let _ = jobs.send(Job::Show(SendCom(r.clone()), due));
            };
            // twice the frame rate must fit the slowest monitor the window touches; above
            // it (a 60 fps video on a 60 Hz monitor) only the real frames are shown
            let hz = sh.max_hz.load(Ordering::Relaxed) as f64;
            let fits = hz <= 0.0 || 2.0 / interval.as_secs_f64() <= hz * 1.05;
            match pair {
                Some(p) if p.show && fits => {
                    sh.made.fetch_add(1, Ordering::Relaxed);
                    send(t.stream.made(), made_at);
                }
                Some(p) => {
                    sh.held.fetch_add(1, Ordering::Relaxed);
                    if probe {
                        crate::log(&format!("smooth held: {:?}{}", p.decision.why, if fits { "" } else { ", above the refresh cap" }));
                    }
                }
                None => {}
            }
            send(t.stream.current(), made_at + half);
            // test hook (ARKVID_SMOOTH_PROBE): the spacing of frames from mpv, every 2 s
            if probe && arrived.len() > 1 && t0 - arrived[0] >= Duration::from_secs(2) {
                crate::log(&format!("smooth arrivals: {}", spread(&arrived)));
                arrived.clear();
            }
        } };
        let ended = frames();
        if let Err(e) = &ended {
            // The main thread moves mpv to its own output first, then says stop. Freeing the
            // render context under a running output makes mpv turn the video track off: no
            // picture for the rest of the file, with the sound playing.
            *sh.error.lock().unwrap() = Some(e.clone());
            let t0 = Instant::now();
            while !*sh.stop.lock().unwrap() && t0.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let _ = jobs.send(Job::Stop);
        let _ = presenter.join();
        if let Some(t) = target.take() {
            dx_unregister(dx, t.handle);
            let _ = (t.gl_tex, t.fbo);
        }
        free(rctx);
        dx_close(dx);
        wglMakeCurrent(std::ptr::null_mut(), std::ptr::null_mut());
        wglDeleteContext(glc);
        DestroyWindow(gl_win);
        ezs_core::windows::Win32::Media::timeEndPeriod(1);
        crate::log("smooth motion: stopped");
        ended
    }
}
