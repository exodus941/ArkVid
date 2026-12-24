//! Interface windows on Windows: layered child windows above mpv's video window
//! (the bar, a panel, the playlist drawer, a tooltip). Per-pixel alpha comes from
//! UpdateLayeredWindow; fades use its constant alpha, so a fade step needs no redraw.

use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_MOUSELEAVE: u32 = 0x02A3;

/// Picture-in-picture: the bar window's bottom and side edges this many pixels wide
/// resize the main window (0: off). Handled in the bar's own window procedure, so the
/// press reaches the system's sizing loop before the bar takes the mouse.
static BAR_EDGE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// The bar started a resize of the main window and it has not ended (it activates
/// the window, which must not read as a taskbar click).
static SIZING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static SIZED_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// A bar resize runs, or ended under 600 ms ago (its activation can come late).
pub fn sizing() -> bool {
    SIZING.load(std::sync::atomic::Ordering::Relaxed)
        || SIZED_AT.lock().ok().and_then(|t| *t).is_some_and(|t| t.elapsed().as_millis() < 600)
}

/// The interface window a mouse button went down on, until its release.
static PRESSED: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// A press on the title bar since the last `take_title_press`.
static TITLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn take_title_press() -> bool {
    TITLE.swap(false, std::sync::atomic::Ordering::Relaxed)
}

pub fn set_bar_edge(px: i32) {
    BAR_EDGE.store(px, std::sync::atomic::Ordering::Relaxed);
}

/// The sizing direction (WMSZ_*) of bar pixel (x, y), or 0.
unsafe fn bar_edge_at(h: HWND, x: i32, y: i32) -> u32 {
    let e = BAR_EDGE.load(std::sync::atomic::Ordering::Relaxed);
    if e <= 0 || GetWindowLongPtrW(h, GWLP_USERDATA) != 0 {
        return 0;
    }
    let mut r: RECT = std::mem::zeroed();
    GetClientRect(h, &mut r);
    let (l, rt, b) = (x < e, x >= r.right - e, y >= r.bottom - e);
    match (l, rt, b) {
        (true, _, true) => WMSZ_BOTTOMLEFT,
        (_, true, true) => WMSZ_BOTTOMRIGHT,
        (true, ..) => WMSZ_LEFT,
        (_, true, _) => WMSZ_RIGHT,
        (.., true) => WMSZ_BOTTOM,
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Move(f32, f32),
    Down(f32, f32, bool), // x, y, right button
    Up(f32, f32),
    Wheel(f32),
    Leave,
    /// the press ended without a release: another window took the mouse
    Lost,
}

#[derive(Clone, Copy, Debug)]
pub struct OvEvent {
    pub id: u8,
    pub kind: Kind,
}

static EVENTS: Mutex<Vec<OvEvent>> = Mutex::new(Vec::new());
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

pub fn take_events() -> Vec<OvEvent> {
    std::mem::take(&mut *EVENTS.lock().unwrap())
}

fn push(h: HWND, kind: Kind) {
    let id = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as u8;
    EVENTS.lock().unwrap().push(OvEvent { id, kind });
    if let Some(w) = WAKE.get() {
        w();
    }
}

fn xy(lp: LPARAM) -> (f32, f32) {
    ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32)
}

/// The tooltip's window id: it lets the mouse through, so a pointer moving over it does
/// not leave the bar (the bar then hid the tip, and the tip came back: a blink).
const TIP_ID: isize = 3;
/// The seek line (main.rs LINE) lets the mouse through too.
const LINE_ID: isize = 7;
/// the FPS counter: the mouse goes through it
const FPS_ID: isize = 8;

/// The overlay whose cursor is over a text field: it shows the text cursor there.
static TEXT_CURSOR: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// The cursor of overlay `h` is over a text field, or no longer.
pub fn text_cursor(h: isize, on: bool) {
    let was = TEXT_CURSOR.swap(if on { h } else { 0 }, std::sync::atomic::Ordering::Relaxed);
    // the move that brought the cursor here has set the old shape already
    if (was != 0) != on {
        unsafe {
            let mut p: POINT = std::mem::zeroed();
            GetCursorPos(&mut p);
            if WindowFromPoint(p) as isize == h {
                SetCursor(LoadCursorW(std::ptr::null_mut(), if on { IDC_IBEAM } else { IDC_ARROW }));
            }
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCHITTEST && matches!(GetWindowLongPtrW(h, GWLP_USERDATA), TIP_ID | LINE_ID | FPS_ID) {
        return HTTRANSPARENT as LRESULT;
    }
    match msg {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT, // keys stay with the main window
        WM_SETCURSOR => {
            let mut p: POINT = std::mem::zeroed();
            GetCursorPos(&mut p);
            ScreenToClient(h, &mut p);
            let id = match bar_edge_at(h, p.x, p.y) {
                WMSZ_BOTTOMLEFT | WMSZ_BOTTOMRIGHT => if bar_edge_at(h, p.x, p.y) == WMSZ_BOTTOMLEFT { IDC_SIZENESW } else { IDC_SIZENWSE },
                WMSZ_LEFT | WMSZ_RIGHT => IDC_SIZEWE,
                WMSZ_BOTTOM => IDC_SIZENS,
                _ if TEXT_CURSOR.load(std::sync::atomic::Ordering::Relaxed) == h as isize => IDC_IBEAM,
                _ => IDC_ARROW,
            };
            SetCursor(LoadCursorW(std::ptr::null_mut(), id));
            return 1;
        }
        WM_LBUTTONDOWN if bar_edge_at(h, xy(lp).0 as i32, xy(lp).1 as i32) != 0 => {
            // the system sizes the main window while the button stays down
            let dir = bar_edge_at(h, xy(lp).0 as i32, xy(lp).1 as i32);
            let root = GetAncestor(h, GA_ROOT);
            ReleaseCapture();
            SIZING.store(true, std::sync::atomic::Ordering::Relaxed);
            SendMessageW(root, WM_SYSCOMMAND, (SC_SIZE + dir) as WPARAM, lp);
            SIZING.store(false, std::sync::atomic::Ordering::Relaxed);
            if let Ok(mut t) = SIZED_AT.lock() {
                *t = Some(std::time::Instant::now());
            }
            push(h, Kind::Leave);
            return 0;
        }
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut t);
            let (x, y) = xy(lp);
            push(h, Kind::Move(x, y));
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            SetCapture(h);
            PRESSED.store(h as isize, std::sync::atomic::Ordering::Relaxed);
            let (x, y) = xy(lp);
            push(h, Kind::Down(x, y, msg == WM_RBUTTONDOWN));
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            PRESSED.store(0, std::sync::atomic::Ordering::Relaxed);
            ReleaseCapture();
            let (x, y) = xy(lp);
            push(h, Kind::Up(x, y));
        }
        WM_MOUSEWHEEL => {
            let d = ((wp >> 16) & 0xFFFF) as i16 as f32 / 120.0;
            push(h, Kind::Wheel(d));
            return 0;
        }
        WM_MOUSELEAVE => push(h, Kind::Leave),
        // Alt+Tab or a window in front mid-drag: no release comes. A seek drag kept the
        // sound silent and the video paused from then on.
        WM_CAPTURECHANGED if lp != h as isize && PRESSED.swap(0, std::sync::atomic::Ordering::Relaxed) == h as isize => push(h, Kind::Lost),
        _ => {}
    }
    DefWindowProcW(h, msg, wp, lp)
}

pub struct Overlay {
    hwnd: HWND,
    shown: bool,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// the fade alpha last given to Windows: an unchanged one is not sent again (each
    /// call makes Windows post messages that wake the event loop)
    alpha: std::cell::Cell<u8>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Set once: how an interface window wakes the event loop.
pub fn set_wake(wake: Box<dyn Fn() + Send + Sync>) {
    let _ = WAKE.set(wake);
}

impl Overlay {
    pub fn id(&self) -> isize {
        self.hwnd as isize
    }

    pub fn new(parent: isize, id: u8) -> Self {
        unsafe {
            let inst = GetModuleHandleW(std::ptr::null());
            let class = wide("ArkVidOverlay");
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: inst,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&wc); // fails harmlessly after the first window
            let hwnd = CreateWindowExW(
                if matches!(id as isize, TIP_ID | LINE_ID | FPS_ID) { WS_EX_LAYERED | WS_EX_TRANSPARENT } else { WS_EX_LAYERED },
                class.as_ptr(),
                std::ptr::null(),
                WS_CHILD,
                0, 0, 1, 1,
                parent as HWND,
                std::ptr::null_mut(),
                inst,
                std::ptr::null(),
            );
            assert!(!hwnd.is_null(), "overlay window: error {}", GetLastError());
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, id as isize);
            Overlay { hwnd, shown: false, x: 0, y: 0, w: 0, h: 0, alpha: std::cell::Cell::new(0) }
        }
    }

    /// A menu window: a layered popup owned by `owner`, so it can reach past the video
    /// window's edges; `present` takes screen coordinates for it. It never takes focus.
    pub fn new_popup(owner: isize, id: u8) -> Self {
        unsafe {
            let inst = GetModuleHandleW(std::ptr::null());
            let class = wide("ArkVidOverlay");
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0, 0, 1, 1,
                owner as HWND,
                std::ptr::null_mut(),
                inst,
                std::ptr::null(),
            );
            assert!(!hwnd.is_null(), "menu window: error {}", GetLastError());
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, id as isize);
            Overlay { hwnd, shown: false, x: 0, y: 0, w: 0, h: 0, alpha: std::cell::Cell::new(0) }
        }
    }

    /// Picture-in-picture's shadow: a click-through layered top-level window that sits
    /// just under the main window (`below`).
    pub fn new_shadow() -> Self {
        unsafe {
            let inst = GetModuleHandleW(std::ptr::null());
            let class = wide("ArkVidOverlay");
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0, 0, 1, 1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                inst,
                std::ptr::null(),
            );
            assert!(!hwnd.is_null(), "shadow window: error {}", GetLastError());
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 99);
            Overlay { hwnd, shown: false, x: 0, y: 0, w: 0, h: 0, alpha: std::cell::Cell::new(0) }
        }
    }

    /// Put this window directly under `main` in the z-order.
    pub fn below(&self, main: isize) {
        unsafe {
            SetWindowPos(self.hwnd, main as HWND, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    /// Put this window above every sibling (mpv's video window comes and goes).
    pub fn raise(&self) {
        unsafe {
            SetWindowPos(self.hwnd, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    pub fn visible(&self) -> bool {
        self.shown
    }

    pub fn set_visible(&mut self, v: bool) {
        if v != self.shown {
            self.shown = v;
            unsafe { ShowWindow(self.hwnd, if v { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
            if v {
                self.raise();
            }
        }
    }

    /// Show premultiplied RGBA `px` (w x h) at parent-client (x, y) with fade `alpha`.
    pub fn present(&mut self, px: &[u8], w: i32, h: i32, x: i32, y: i32, alpha: u8) {
        self.x = x;
        self.y = y;
        self.w = w;
        self.h = h;
        self.alpha.set(alpha);
        unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let mem = CreateCompatibleDC(screen);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h; // top-down
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(mem, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if !bmp.is_null() {
                let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
                for (d, s) in dst.chunks_exact_mut(4).zip(px.chunks_exact(4)) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = s[3];
                }
                let old = SelectObject(mem, bmp);
                let pos = POINT { x, y };
                let size = SIZE { cx: w, cy: h };
                let src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: alpha,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                UpdateLayeredWindow(self.hwnd, screen, &pos, &size, mem, &src, 0, &blend, ULW_ALPHA);
                SelectObject(mem, old);
                DeleteObject(bmp);
            }
            DeleteDC(mem);
            ReleaseDC(std::ptr::null_mut(), screen);
        }
    }

    /// Change only the fade alpha; keeps the last picture.
    pub fn fade(&self, alpha: u8) {
        if self.alpha.get() == alpha {
            return;
        }
        self.alpha.set(alpha);
        unsafe {
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                self.hwnd, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(),
                std::ptr::null_mut(), std::ptr::null(), 0, &blend, ULW_ALPHA,
            );
        }
    }
}

/// The open-file dialog, several files allowed. Returns the chosen paths.
pub fn open_files(owner: isize, title: &str, filter: &[(&str, &str)], multi: bool) -> Vec<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let _quiet = crate::stackdump::Quiet::new();
    let mut f: Vec<u16> = Vec::new();
    for (name, pat) in filter {
        f.extend(name.encode_utf16());
        f.push(0);
        f.extend(pat.encode_utf16());
        f.push(0);
    }
    f.push(0);
    let title = wide(title);
    let mut buf = vec![0u16; 65536];
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner as HWND;
    ofn.lpstrFilter = f.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | if multi { OFN_ALLOWMULTISELECT } else { 0 };
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 {
        return Vec::new();
    }
    let parts: Vec<String> = buf
        .split(|&c| c == 0)
        .take_while(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect();
    match parts.len() {
        0 => Vec::new(),
        1 => parts,
        _ => parts[1..].iter().map(|n| format!("{}\\{}", parts[0], n)).collect(),
    }
}

/// The save-file dialog, opened in `dir` with `name` filled in; it asks before it
/// replaces a file. A typed name without ".<ext>" gets it; `kind` names the type
/// ("PNG image"). None: cancelled.
pub fn save_file(owner: isize, title: &str, dir: &str, name: &str, ext: &str, kind: &str) -> Option<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let _quiet = crate::stackdump::Quiet::new();
    let filter: Vec<u16> = format!("{kind}\0*.{ext}\0\0").encode_utf16().collect();
    let title = wide(title);
    let dir = wide(dir);
    let ext = wide(ext);
    let mut buf = vec![0u16; 32768];
    for (i, c) in name.encode_utf16().take(buf.len() - 1).enumerate() {
        buf[i] = c;
    }
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner as HWND;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrInitialDir = dir.as_ptr();
    ofn.lpstrDefExt = ext.as_ptr();
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR;
    if unsafe { GetSaveFileNameW(&mut ofn) } == 0 {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// Open Explorer with `path` selected.
pub fn reveal(path: &str) {
    // Explorer reads `/select,"path"` only as written: an argument quoted whole (Rust
    // quotes one with spaces) opened the default folder with nothing selected
    use std::os::windows::process::CommandExt;
    let p = path.replace('/', "\\");
    let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{p}\"")).spawn();
}

/// The clipboard's text (CF_UNICODETEXT), if any.
pub fn clipboard_text() -> Option<String> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let h = GetClipboardData(CF_UNICODETEXT);
        let mut out = None;
        if !h.is_null() {
            let p = GlobalLock(h as _) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                GlobalUnlock(h as _);
            }
        }
        CloseClipboard();
        out
    }
}

/// Put `text` on the clipboard (CF_UNICODETEXT), which window `hwnd` then owns. Returns
/// whether it is there.
pub fn set_clipboard_text(text: &str, hwnd: isize) -> bool {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
        let p = GlobalLock(mem) as *mut u16;
        if p.is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
        GlobalUnlock(mem);
        // another program may hold the clipboard for a moment
        for _ in 0..10 {
            // a window owns it: SetClipboardData fails after an EmptyClipboard with none
            if OpenClipboard(hwnd as _) != 0 {
                EmptyClipboard();
                // the clipboard owns the memory from here
                let ok = !SetClipboardData(CF_UNICODETEXT, mem as _).is_null();
                CloseClipboard();
                return ok;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    false
}

/// Open `url` in the default browser.
pub fn open_url(url: &str) {
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW: no console flashes up
    let _ = std::process::Command::new("cmd").raw_arg(format!("/C start \"\" \"{url}\"")).creation_flags(0x0800_0000).spawn();
}

/// Picture-in-picture keeps the window at the video's shape while it is resized: the
/// width over height, as f32 bits (0: free).
static ASPECT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static MAIN_PROC: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

pub fn set_aspect(a: f32) {
    ASPECT.store(if a > 0.0 { a.to_bits() } else { 0 }, std::sync::atomic::Ordering::Relaxed);
}

/// Wrap the main window's procedure once, to shape the sizing rect (WM_SIZING).
pub fn hook_main(hwnd: isize) {
    use std::sync::atomic::Ordering::Relaxed;
    if MAIN_PROC.load(Relaxed) != 0 {
        return;
    }
    unsafe {
        let old = SetWindowLongPtrW(hwnd as HWND, GWLP_WNDPROC, main_proc as *const () as usize as isize);
        MAIN_PROC.store(old, Relaxed);
    }
}

unsafe extern "system" fn main_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use std::sync::atomic::Ordering::Relaxed;
    // a press on the title bar (its caption, icon or buttons) closes an open panel
    if matches!(msg, WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN) && matches!(wp as u32, HTCAPTION | HTSYSMENU | HTMINBUTTON | HTMAXBUTTON) {
        TITLE.store(true, Relaxed);
        if let Some(w) = WAKE.get() {
            w();
        }
    }
    // Alt+Enter (fullscreen) has no menu to open: Windows would sound its error chime
    if msg == WM_SYSCHAR && wp == 13 {
        return 0;
    }
    let bits = ASPECT.load(Relaxed);
    if msg == WM_SIZING && bits != 0 {
        let a = f32::from_bits(bits) as f64;
        let r = &mut *(lp as *mut RECT);
        let (w, hh) = ((r.right - r.left) as f64, (r.bottom - r.top) as f64);
        match wp as u32 {
            // a side edge sets the width; the height follows, from the top
            WMSZ_LEFT | WMSZ_RIGHT => r.bottom = r.top + (w / a).round() as i32,
            // the bottom edge sets the height; the width follows, from the left
            WMSZ_TOP | WMSZ_BOTTOM => r.right = r.left + (hh * a).round() as i32,
            // a corner: the larger change wins, the opposite corner stays
            e => {
                let (nw, nh) = if w / a >= hh { (w, w / a) } else { (hh * a, hh) };
                let (nw, nh) = (nw.round() as i32, nh.round() as i32);
                if matches!(e, WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT) { r.left = r.right - nw } else { r.right = r.left + nw }
                if matches!(e, WMSZ_TOPLEFT | WMSZ_TOPRIGHT) { r.top = r.bottom - nh } else { r.bottom = r.top + nh }
            }
        }
        return 1;
    }
    let old: WNDPROC = std::mem::transmute(MAIN_PROC.load(Relaxed));
    CallWindowProcW(old, h, msg, wp, lp)
}

/// Square corners on the window (picture-in-picture), or Windows 11's rounded default.
pub fn square_corners(hwnd: isize, square: bool) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_DONOTROUND};
    let pref = if square { DWMWCP_DONOTROUND } else { DWMWCP_DEFAULT };
    unsafe {
        DwmSetWindowAttribute(hwnd as _, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &pref as *const _ as *const _, std::mem::size_of_val(&pref) as u32);
    }
}

/// Move `path` to the Recycle Bin, with no dialog of Windows' own.
pub fn trash(path: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW};
    let from: Vec<u16> = path.encode_utf16().chain([0, 0]).collect();
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16;
    let r = unsafe { SHFileOperationW(&mut op) };
    if r != 0 || op.fAnyOperationsAborted != 0 {
        return Err(format!("the Recycle Bin refused it (code {r})"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text goes to the clipboard and comes back. In a window station of its own, which has
    /// its own clipboard: the user's stays as it is. It moves the whole process there, so it
    /// runs alone: cargo test -- --ignored clipboard
    #[test]
    #[ignore]
    fn clipboard_round_trip() {
        use windows_sys::Win32::System::StationsAndDesktops::{CreateDesktopW, CreateWindowStationW, SetProcessWindowStation, SetThreadDesktop};
        unsafe {
            let st = CreateWindowStationW(std::ptr::null(), 0, 0x37F, std::ptr::null());
            assert!(!st.is_null() && SetProcessWindowStation(st) != 0, "no window station: the user's clipboard is not touched");
            let name = wide("clip");
            let d = CreateDesktopW(name.as_ptr(), std::ptr::null(), std::ptr::null(), 0, 0x1FF, std::ptr::null());
            assert!(!d.is_null() && SetThreadDesktop(d) != 0);
            let class = wide("STATIC");
            let h = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 8, 8, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
            assert!(!h.is_null());
            assert_eq!(clipboard_text(), None, "a new station's clipboard is empty");
            for t in ["Gundam 00 - 21", "caf\u{e9} \u{1F600} \u{65e5}\u{672c}", "x"] {
                assert!(set_clipboard_text(t, h as isize));
                assert_eq!(clipboard_text().as_deref(), Some(t));
            }
        }
    }
}
