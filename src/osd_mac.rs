//! The OSD on macOS: the same pill as osd.rs, in the window's upper left. The frost is
//! the system's: an NSVisualEffectView, blending within the window, blurs the video
//! layer under it; the pill's tint and text come from main.rs as premultiplied RGBA,
//! drawn on a layer above the blur. Both views let the mouse through.

use objc2::{
    class, msg_send,
    runtime::{AnyClass, AnyObject, ClassBuilder, Sel},
    sel,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

pub const H: f32 = 48.0;
pub const PAD: f32 = 20.0;
pub const MARGIN: f32 = 16.0;
pub const TEXT_PX: f32 = 18.0;
pub const TINT: [u8; 3] = [0x10, 0x10, 0x10];
pub const TINT_A: f32 = 150.0 / 255.0;

extern "C-unwind" fn no_hit(_: &AnyObject, _: Sel, _: NSPoint) -> *mut AnyObject {
    std::ptr::null_mut()
}

fn class_of(name: &std::ffi::CStr, sup: &AnyClass) -> &'static AnyClass {
    if let Some(c) = AnyClass::get(name) {
        return c;
    }
    let mut b = ClassBuilder::new(name, sup).expect("class name free");
    unsafe {
        b.add_method(sel!(hitTest:), no_hit as extern "C-unwind" fn(_, _, _) -> _);
        b.add_method(sel!(isFlipped), crate_yes as extern "C-unwind" fn(_, _) -> _);
    }
    b.register()
}

extern "C-unwind" fn crate_yes(_: &AnyObject, _: Sel) -> objc2::runtime::Bool {
    objc2::runtime::Bool::YES
}

pub struct Osd {
    parent: *mut AnyObject,
    blur: *mut AnyObject,
    pic: *mut AnyObject,
    shown: bool,
}

impl Osd {
    /// `owner` is winit's NSView.
    pub fn new(owner: isize) -> Self {
        let parent = owner as *mut AnyObject;
        unsafe {
            let r = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
            let blur: *mut AnyObject = msg_send![class_of(c"ArkVidOsdBlur", class!(NSVisualEffectView)), alloc];
            let blur: *mut AnyObject = msg_send![blur, initWithFrame: r];
            let _: () = msg_send![blur, setBlendingMode: 1isize]; // within window
            let _: () = msg_send![blur, setMaterial: 13isize]; // HUD window
            let _: () = msg_send![blur, setState: 1isize]; // always active
            let _: () = msg_send![blur, setAppearance: dark()];
            let _: () = msg_send![blur, setWantsLayer: true];
            let _: () = msg_send![blur, setHidden: true];
            let pic: *mut AnyObject = msg_send![class_of(c"ArkVidOsdPic", class!(NSView)), alloc];
            let pic: *mut AnyObject = msg_send![pic, initWithFrame: r];
            let _: () = msg_send![pic, setWantsLayer: true];
            let _: () = msg_send![pic, setAutoresizingMask: 18usize];
            let _: () = msg_send![blur, addSubview: pic];
            let _: () = msg_send![parent, addSubview: blur];
            Osd { parent, blur, pic, shown: false }
        }
    }

    /// Show premultiplied RGBA `px` (w x h) at window pixel (x, y) with fade `alpha`.
    pub fn present(&mut self, px: &[u8], w: i32, h: i32, x: i32, y: i32, alpha: u8) {
        if w <= 0 || h <= 0 {
            return;
        }
        unsafe {
            let win: *mut AnyObject = msg_send![self.parent, window];
            let s: f64 = if win.is_null() { 1.0 } else { msg_send![win, backingScaleFactor] };
            let flipped: objc2::runtime::Bool = msg_send![self.parent, isFlipped];
            let pb: NSRect = msg_send![self.parent, bounds];
            let (fw, fh) = (w as f64 / s, h as f64 / s);
            let fy = if flipped.as_bool() { y as f64 / s } else { pb.size.height - y as f64 / s - fh };
            let _: () = msg_send![class!(CATransaction), begin];
            let _: () = msg_send![class!(CATransaction), setDisableActions: true];
            let _: () = msg_send![self.blur, setFrame: NSRect::new(NSPoint::new(x as f64 / s, fy), NSSize::new(fw, fh))];
            let bl: *mut AnyObject = msg_send![self.blur, layer];
            let _: () = msg_send![bl, setCornerRadius: fh / 2.0];
            let _: () = msg_send![bl, setMasksToBounds: true];
            let _: () = msg_send![self.blur, setAlphaValue: alpha as f64 / 255.0];
            let pl: *mut AnyObject = msg_send![self.pic, layer];
            let img = crate::overlay_win::cg_image(px, w, h);
            let _: () = msg_send![pl, setContents: img as *mut AnyObject];
            crate::overlay_win::cg_release(img);
            let _: () = msg_send![pl, setContentsScale: s];
            let _: () = msg_send![class!(CATransaction), commit];
            if !self.shown {
                let _: () = msg_send![self.blur, setHidden: false];
                // above the video and the bar's siblings (NSWindowAbove, relative to nil)
                let nil: *mut AnyObject = std::ptr::null_mut();
                let _: () = msg_send![self.parent, addSubview: self.blur, positioned: 1isize, relativeTo: nil];
                self.shown = true;
            }
        }
    }

    pub fn hide(&mut self) {
        if self.shown {
            unsafe {
                let _: () = msg_send![self.blur, setHidden: true];
            }
            self.shown = false;
        }
    }
}

fn dark() -> *mut AnyObject {
    let name = objc2_foundation::NSString::from_str("NSAppearanceNameDarkAqua");
    unsafe { msg_send![class!(NSAppearance), appearanceNamed: &*name] }
}
