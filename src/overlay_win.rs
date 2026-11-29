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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Move(f32, f32),
    Down(f32, f32, bool), // x, y, right button
    Up(f32, f32),
    Wheel(f32),
    Leave,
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

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCHITTEST && GetWindowLongPtrW(h, GWLP_USERDATA) == TIP_ID {
        return HTTRANSPARENT as LRESULT;
    }
    match msg {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT, // keys stay with the main window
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
            let (x, y) = xy(lp);
            push(h, Kind::Down(x, y, msg == WM_RBUTTONDOWN));
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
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
                if id as isize == TIP_ID { WS_EX_LAYERED | WS_EX_TRANSPARENT } else { WS_EX_LAYERED },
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

/// Open Explorer with `path` selected.
pub fn reveal(path: &str) {
    let _ = std::process::Command::new("explorer").arg(format!("/select,{path}")).spawn();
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

/// Open `url` in the default browser.
pub fn open_url(url: &str) {
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW: no console flashes up
    let _ = std::process::Command::new("cmd").raw_arg(format!("/C start \"\" \"{url}\"")).creation_flags(0x0800_0000).spawn();
}

/// Square corners on the window (picture-in-picture), or Windows 11's rounded default.
pub fn square_corners(hwnd: isize, square: bool) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_DONOTROUND};
    let pref = if square { DWMWCP_DONOTROUND } else { DWMWCP_DEFAULT };
    unsafe {
        DwmSetWindowAttribute(hwnd as _, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &pref as *const _ as *const _, std::mem::size_of_val(&pref) as u32);
    }
}
