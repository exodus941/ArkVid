//! The OSD (Windows): a frosted pill in the video's upper left corner.
//!
//! mpv draws the video on the GPU in its own window, so our pixels never hold it. Each
//! frame, the OSD copies the screen under itself (its own window is excluded from screen
//! capture, WDA_EXCLUDEFROMCAPTURE, so it never sees itself), blurs that, and draws
//! ArkImage's pill on it: the tint, the rounded ends and the text. A layered window shows
//! the result with per-pixel alpha, so the ends are smooth and the fade is one alpha.
//! DWM's own acrylic was tried first: on this popup it let 4% of the video through.
//! Sizes after MPC-HC's OSD, on ArkImage's pill style: 48 px tall, 20 px side padding,
//! 16 px from the video's edges, 18 px text.

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const H: f32 = 48.0;
pub const PAD: f32 = 20.0;
pub const MARGIN: f32 = 16.0;
pub const TEXT_PX: f32 = 18.0;
/// ArkImage's glass: a 32 px blur under #101010 at 150/255.
pub const BLUR: f32 = 32.0;
pub const TINT: [u8; 3] = [0x10, 0x10, 0x10];
pub const TINT_A: f32 = 150.0 / 255.0;

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        // clicks go through to the video
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub struct Osd {
    hwnd: HWND,
    shown: bool,
}

impl Osd {
    /// A layered popup owned by `owner` (the video window), hidden until `present`.
    pub fn new(owner: isize) -> Self {
        unsafe {
            let inst = GetModuleHandleW(std::ptr::null());
            let class = wide("ArkVidOsd");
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
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0, 0, 1, 1,
                owner as HWND,
                std::ptr::null_mut(),
                inst,
                std::ptr::null(),
            );
            // WDA_EXCLUDEFROMCAPTURE: the screen copy under the OSD never holds the OSD
            SetWindowDisplayAffinity(hwnd, 0x11);
            Osd { hwnd, shown: false }
        }
    }

    /// The screen at (x, y, w, h), as premultiplied RGBA (opaque).
    pub fn capture(x: i32, y: i32, w: i32, h: i32) -> Vec<u8> {
        let mut out = vec![0u8; (w * h * 4) as usize];
        unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let mem = CreateCompatibleDC(screen);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(mem, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if !bmp.is_null() {
                let old = SelectObject(mem, bmp);
                BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY);
                let src = std::slice::from_raw_parts(bits as *const u8, out.len());
                for (d, s) in out.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
                SelectObject(mem, old);
                DeleteObject(bmp);
            }
            DeleteDC(mem);
            ReleaseDC(std::ptr::null_mut(), screen);
        }
        out
    }

    /// Show premultiplied RGBA `px` (w x h) at screen (x, y) with fade `alpha`.
    pub fn present(&mut self, px: &[u8], w: i32, h: i32, x: i32, y: i32, alpha: u8) {
        unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let mem = CreateCompatibleDC(screen);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h;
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
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
                UpdateLayeredWindow(self.hwnd, screen, &pos, &size, mem, &src, 0, &blend, ULW_ALPHA);
                SelectObject(mem, old);
                DeleteObject(bmp);
            }
            DeleteDC(mem);
            ReleaseDC(std::ptr::null_mut(), screen);
            if !self.shown {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.shown = true;
            }
        }
    }

    pub fn hide(&mut self) {
        if self.shown {
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.shown = false;
        }
    }
}

/// Three box passes in each direction: close to a Gaussian of `radius` px.
pub fn blur(px: &mut [u8], w: usize, h: usize, radius: usize) {
    let r = (radius / 3).max(1);
    let mut tmp = vec![0u8; px.len()];
    for _ in 0..3 {
        box_pass(px, &mut tmp, w, h, r, true);
        box_pass(&tmp, px, w, h, r, false);
    }
}

fn box_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, horiz: bool) {
    let (n, lines) = if horiz { (w, h) } else { (h, w) };
    let idx = |line: usize, i: usize| if horiz { (line * w + i) * 4 } else { (i * w + line) * 4 };
    let span = (2 * r + 1) as u32;
    for line in 0..lines {
        for c in 0..4 {
            let at = |i: isize| src[idx(line, i.clamp(0, n as isize - 1) as usize) + c] as u32;
            let mut sum: u32 = (-(r as isize)..=r as isize).map(at).sum();
            for i in 0..n {
                dst[idx(line, i) + c] = (sum / span) as u8;
                sum += at(i as isize + r as isize + 1);
                sum -= at(i as isize - r as isize);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sharp black and white edge comes out as a ramp; flat areas stay flat.
    #[test]
    fn blur_softens_edges_only() {
        let (w, h) = (64, 4);
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in w / 2..w {
                px[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        blur(&mut px, w, h, 12);
        let at = |x: usize| px[(w + x) * 4];
        assert_eq!(at(0), 0);
        assert_eq!(at(w - 1), 255);
        assert!(at(w / 2) > 64 && at(w / 2) < 192, "edge {}", at(w / 2));
    }
}

