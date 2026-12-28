//! Interface views on macOS: layer-backed NSViews above mpv's video view, one per
//! window id (bar 0, panel 1, drawer 2, tooltip 3, menus from MENU0). The same API as
//! overlay_win.rs. Coordinates are the window's physical pixels, top-left origin, as winit
//! gives them; each view converts to points. The picture is the layer's CGImage; a fade
//! is the layer's opacity, so a fade step needs no redraw.

use std::sync::{Mutex, OnceLock};

use objc2::{
    class, ffi, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Imp, Sel},
    sel,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSURL};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Move(f32, f32),
    Down(f32, f32, bool), // x, y, right button
    Up(f32, f32),
    Wheel(f32),
    Leave,
    /// the press ended and its release never came (check_lost)
    Lost,
}

#[derive(Clone, Copy, Debug)]
pub struct OvEvent {
    pub id: u8,
    pub kind: Kind,
}

static EVENTS: Mutex<Vec<OvEvent>> = Mutex::new(Vec::new());
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// The tooltip's id: the mouse goes through it (see overlay_win.rs).
const TIP_ID: u8 = 3;
/// The seek line (main.rs LINE) lets the mouse through too.
const LINE_ID: u8 = 7;
/// the FPS counter: the mouse goes through it
const FPS_ID: u8 = 8;

pub fn take_events() -> Vec<OvEvent> {
    std::mem::take(&mut *EVENTS.lock().unwrap())
}

/// Set once: how an interface view wakes the event loop.
pub fn set_wake(wake: Box<dyn Fn() + Send + Sync>) {
    let _ = WAKE.set(wake);
}

/// The interface view a mouse button went down on, until its release, and since when no
/// button is down.
static PRESSED: Mutex<Option<(u8, Option<std::time::Instant>)>> = Mutex::new(None);

fn buttons() -> usize {
    unsafe { msg_send![class!(NSEvent), pressedMouseButtons] }
}

/// Note a press. A posted test press holds no real button, so nothing would tell it from a
/// lost one; ARKVID_TEST_REAL_PRESS=1 counts it as real.
fn pressed(this: &AnyObject) {
    if buttons() != 0 || std::env::var_os("ARKVID_TEST_REAL_PRESS").is_some() {
        *PRESSED.lock().unwrap() = Some((id_of(this), None));
    }
}

/// Each tick: a press whose button is up, and whose release has not come for 200 ms, is
/// lost (a system dialog or the lock screen took the mouse). A seek drag kept the sound
/// silent and the video paused from then on.
pub fn check_lost() {
    let mut p = PRESSED.lock().unwrap();
    let Some((id, up)) = *p else { return };
    if buttons() != 0 {
        *p = Some((id, None));
        return;
    }
    match up {
        None => *p = Some((id, Some(std::time::Instant::now()))),
        Some(t) if t.elapsed().as_millis() >= 200 => {
            *p = None;
            EVENTS.lock().unwrap().push(OvEvent { id, kind: Kind::Lost });
        }
        _ => {}
    }
}

/// A press on the title bar since the last `take_title_press`.
static TITLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn take_title_press() -> bool {
    TITLE.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// The window class's own sendEvent:, which `send_event` calls on.
static SEND: OnceLock<Imp> = OnceLock::new();

/// Every event of the window passes here first: a press above the content is one on the
/// title bar (its text or its buttons). AppKit drags the window itself and tells no one.
unsafe extern "C-unwind" fn send_event(this: *mut AnyObject, cmd: Sel, ev: *mut AnyObject) {
    let kind: usize = msg_send![ev, type];
    // NSEventTypeLeftMouseDown 1, RightMouseDown 3
    if kind == 1 || kind == 3 {
        let p: NSPoint = msg_send![ev, locationInWindow];
        let r: NSRect = msg_send![this, contentLayoutRect];
        if p.y >= r.origin.y + r.size.height {
            TITLE.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(w) = WAKE.get() {
                w();
            }
        }
    }
    if let Some(f) = SEND.get() {
        let f: unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) = std::mem::transmute(*f);
        f(this, cmd, ev);
    }
}

fn id_of(this: &AnyObject) -> u8 {
    let ivar = this.class().instance_variable(c"arkId").expect("arkId ivar");
    unsafe { *ivar.load::<u8>(this) }
}

fn push(this: &AnyObject, kind: Kind) {
    EVENTS.lock().unwrap().push(OvEvent { id: id_of(this), kind });
    if let Some(w) = WAKE.get() {
        w();
    }
}

/// The event's point in the view, in physical pixels from the top left.
unsafe fn at(this: &AnyObject, ev: *mut AnyObject) -> (f32, f32) {
    let p: NSPoint = msg_send![ev, locationInWindow];
    let nil: *mut AnyObject = std::ptr::null_mut();
    let q: NSPoint = msg_send![this, convertPoint: p, fromView: nil];
    let s = scale_of(this);
    ((q.x * s) as f32, (q.y * s) as f32)
}

unsafe fn scale_of(view: &AnyObject) -> f64 {
    let win: *mut AnyObject = msg_send![view, window];
    if win.is_null() {
        return 1.0;
    }
    msg_send![win, backingScaleFactor]
}

extern "C-unwind" fn yes(_: &AnyObject, _: Sel) -> Bool {
    Bool::YES
}
extern "C-unwind" fn no(_: &AnyObject, _: Sel) -> Bool {
    Bool::NO
}
extern "C-unwind" fn first_mouse(_: &AnyObject, _: Sel, _: *mut AnyObject) -> Bool {
    Bool::YES
}
extern "C-unwind" fn hit_test(this: &AnyObject, _: Sel, p: NSPoint) -> *mut AnyObject {
    if id_of(this) == TIP_ID || id_of(this) == LINE_ID || id_of(this) == FPS_ID {
        return std::ptr::null_mut();
    }
    let hidden: Bool = unsafe { msg_send![this, isHidden] };
    let sup: *mut AnyObject = unsafe { msg_send![this, superview] };
    if hidden.as_bool() || sup.is_null() {
        return std::ptr::null_mut();
    }
    // p is in the superview's coordinates
    let q: NSPoint = unsafe { msg_send![this, convertPoint: p, fromView: sup] };
    let b: NSRect = unsafe { msg_send![this, bounds] };
    let inside = q.x >= b.origin.x && q.y >= b.origin.y && q.x < b.origin.x + b.size.width && q.y < b.origin.y + b.size.height;
    // picture-in-picture: the bar's bottom and side edges pass the press to the window,
    // which resizes from its edges (set_bar_edge)
    let edge = BAR_EDGE.load(std::sync::atomic::Ordering::Relaxed) as f64;
    if inside && id_of(this) == 0 && edge > 0.0 {
        let e = edge / unsafe { scale_of(this) };
        if q.x < b.origin.x + e || q.x >= b.origin.x + b.size.width - e || q.y >= b.origin.y + b.size.height - e {
            return std::ptr::null_mut();
        }
    }
    if inside {
        this as *const AnyObject as *mut AnyObject
    } else {
        std::ptr::null_mut()
    }
}
extern "C-unwind" fn on_move(this: &AnyObject, _: Sel, ev: *mut AnyObject) {
    let (x, y) = unsafe { at(this, ev) };
    push(this, Kind::Move(x, y));
}
extern "C-unwind" fn on_down(this: &AnyObject, _: Sel, ev: *mut AnyObject) {
    let (x, y) = unsafe { at(this, ev) };
    pressed(this);
    push(this, Kind::Down(x, y, false));
}
extern "C-unwind" fn on_rdown(this: &AnyObject, _: Sel, ev: *mut AnyObject) {
    let (x, y) = unsafe { at(this, ev) };
    pressed(this);
    push(this, Kind::Down(x, y, true));
}
extern "C-unwind" fn on_up(this: &AnyObject, _: Sel, ev: *mut AnyObject) {
    let (x, y) = unsafe { at(this, ev) };
    *PRESSED.lock().unwrap() = None;
    push(this, Kind::Up(x, y));
}
extern "C-unwind" fn on_exit(this: &AnyObject, _: Sel, _ev: *mut AnyObject) {
    push(this, Kind::Leave);
}
extern "C-unwind" fn on_enter(_: &AnyObject, _: Sel, _ev: *mut AnyObject) {}
extern "C-unwind" fn on_wheel(this: &AnyObject, _: Sel, ev: *mut AnyObject) {
    // vertical only: a sideways swipe does nothing (mac-handoff.md, item 8)
    let precise: Bool = unsafe { msg_send![ev, hasPreciseScrollingDeltas] };
    let dy: f64 = unsafe { msg_send![ev, scrollingDeltaY] };
    let d = if precise.as_bool() { dy / 40.0 } else { dy };
    if d != 0.0 {
        push(this, Kind::Wheel(d as f32));
    }
}

fn view_class() -> &'static AnyClass {
    static CLS: OnceLock<&'static AnyClass> = OnceLock::new();
    CLS.get_or_init(|| unsafe {
        let mut b = ClassBuilder::new(c"ArkVidOverlayView", class!(NSView)).expect("class name free");
        b.add_ivar::<u8>(c"arkId");
        b.add_method(sel!(isFlipped), yes as extern "C-unwind" fn(_, _) -> _);
        b.add_method(sel!(acceptsFirstResponder), no as extern "C-unwind" fn(_, _) -> _);
        b.add_method(sel!(acceptsFirstMouse:), first_mouse as extern "C-unwind" fn(_, _, _) -> _);
        b.add_method(sel!(hitTest:), hit_test as extern "C-unwind" fn(_, _, _) -> _);
        let mv = on_move as extern "C-unwind" fn(_, _, _);
        b.add_method(sel!(mouseMoved:), mv);
        b.add_method(sel!(mouseDragged:), mv);
        b.add_method(sel!(rightMouseDragged:), mv);
        b.add_method(sel!(mouseDown:), on_down as extern "C-unwind" fn(_, _, _));
        b.add_method(sel!(rightMouseDown:), on_rdown as extern "C-unwind" fn(_, _, _));
        b.add_method(sel!(mouseUp:), on_up as extern "C-unwind" fn(_, _, _));
        b.add_method(sel!(rightMouseUp:), on_up as extern "C-unwind" fn(_, _, _));
        b.add_method(sel!(mouseExited:), on_exit as extern "C-unwind" fn(_, _, _));
        b.add_method(sel!(mouseEntered:), on_enter as extern "C-unwind" fn(_, _, _));
        b.add_method(sel!(scrollWheel:), on_wheel as extern "C-unwind" fn(_, _, _));
        b.register()
    })
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> *mut std::ffi::c_void;
    fn CGColorSpaceRelease(cs: *mut std::ffi::c_void);
    fn CGDataProviderCreateWithCFData(data: *const std::ffi::c_void) -> *mut std::ffi::c_void;
    fn CGDataProviderRelease(p: *mut std::ffi::c_void);
    fn CGImageCreate(
        w: usize, h: usize, bpc: usize, bpp: usize, stride: usize, cs: *mut std::ffi::c_void, info: u32,
        provider: *mut std::ffi::c_void, decode: *const f64, interpolate: bool, intent: i32,
    ) -> *mut std::ffi::c_void;
    fn CGImageRelease(i: *mut std::ffi::c_void);
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataCreate(alloc: *const std::ffi::c_void, bytes: *const u8, len: isize) -> *const std::ffi::c_void;
    fn CFRelease(p: *const std::ffi::c_void);
}

/// A CGImage of premultiplied RGBA; the caller releases it.
pub(crate) fn cg_image(px: &[u8], w: i32, h: i32) -> *mut std::ffi::c_void {
    unsafe {
        let data = CFDataCreate(std::ptr::null(), px.as_ptr(), (w * h * 4) as isize);
        let prov = CGDataProviderCreateWithCFData(data);
        let cs = CGColorSpaceCreateDeviceRGB();
        // kCGImageAlphaPremultipliedLast, bytes in R G B A order
        let img = CGImageCreate(w as usize, h as usize, 8, 32, (w * 4) as usize, cs, 1, prov, std::ptr::null(), false, 0);
        CGColorSpaceRelease(cs);
        CGDataProviderRelease(prov);
        CFRelease(data);
        img
    }
}

pub(crate) fn cg_release(img: *mut std::ffi::c_void) {
    unsafe { CGImageRelease(img) }
}

pub struct Overlay {
    view: *mut AnyObject,
    parent: *mut AnyObject,
    shown: bool,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    alpha: std::cell::Cell<u8>,
}

impl Overlay {
    pub fn id(&self) -> isize {
        self.view as isize
    }

    /// `parent` is winit's NSView.
    pub fn new(parent: isize, id: u8) -> Self {
        let parent = parent as *mut AnyObject;
        unsafe {
            let a: *mut AnyObject = msg_send![view_class(), alloc];
            let r = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
            let view: *mut AnyObject = msg_send![a, initWithFrame: r];
            let ivar = view_class().instance_variable(c"arkId").unwrap();
            *ivar.load_mut::<u8>(&mut *view) = id;
            let _: () = msg_send![view, setWantsLayer: true];
            let layer: *mut AnyObject = msg_send![view, layer];
            let _: () = msg_send![layer, setOpacity: 0.0f32];
            let _: () = msg_send![view, setHidden: true];
            // moves, enters and exits anywhere in the view, whatever window is in front
            // (MouseEnteredAndExited | MouseMoved | ActiveAlways | InVisibleRect)
            let opts: usize = 0x01 | 0x02 | 0x80 | 0x200;
            let ta: *mut AnyObject = msg_send![class!(NSTrackingArea), alloc];
            let nil: *mut AnyObject = std::ptr::null_mut();
            let ta: *mut AnyObject = msg_send![ta, initWithRect: r, options: opts, owner: view, userInfo: nil];
            let _: () = msg_send![view, addTrackingArea: ta];
            let _: () = msg_send![ta, release];
            let _: () = msg_send![parent, addSubview: view];
            Overlay { view, parent, shown: false, x: 0, y: 0, w: 0, h: 0, alpha: std::cell::Cell::new(0) }
        }
    }

    /// A menu: on the Mac also a view in the window, so it stays inside it (main.rs
    /// gives it a work area of the window's own size).
    pub fn new_popup(owner: isize, id: u8) -> Self {
        Self::new(owner, id)
    }

    /// Put this view above every sibling (mpv adds its video view after ours).
    pub fn raise(&self) {
        unsafe {
            let nil: *mut AnyObject = std::ptr::null_mut();
            // NSWindowAbove = 1, relative to nil: above all
            let _: () = msg_send![self.parent, addSubview: self.view, positioned: 1isize, relativeTo: nil];
        }
    }

    pub fn visible(&self) -> bool {
        self.shown
    }

    pub fn set_visible(&mut self, v: bool) {
        if v != self.shown {
            self.shown = v;
            unsafe {
                let _: () = msg_send![self.view, setHidden: !v];
            }
            if v {
                self.raise();
            }
        }
    }

    /// Show premultiplied RGBA `px` (w x h) at window pixel (x, y) with fade `alpha`.
    pub fn present(&mut self, px: &[u8], w: i32, h: i32, x: i32, y: i32, alpha: u8) {
        self.x = x;
        self.y = y;
        self.w = w;
        self.h = h;
        self.alpha.set(alpha);
        if w <= 0 || h <= 0 || px.len() < (w * h * 4) as usize {
            return;
        }
        unsafe {
            let s = scale_of(&*self.parent);
            let flipped: Bool = msg_send![self.parent, isFlipped];
            let pb: NSRect = msg_send![self.parent, bounds];
            let (fw, fh) = (w as f64 / s, h as f64 / s);
            let fy = if flipped.as_bool() { y as f64 / s } else { pb.size.height - y as f64 / s - fh };
            let frame = NSRect::new(NSPoint::new(x as f64 / s, fy), NSSize::new(fw, fh));
            let _: () = msg_send![class!(CATransaction), begin];
            let _: () = msg_send![class!(CATransaction), setDisableActions: true];
            let _: () = msg_send![self.view, setFrame: frame];
            let layer: *mut AnyObject = msg_send![self.view, layer];
            let img = cg_image(px, w, h);
            let _: () = msg_send![layer, setContents: img as *mut AnyObject];
            CGImageRelease(img);
            let _: () = msg_send![layer, setContentsScale: s];
            let _: () = msg_send![layer, setOpacity: alpha as f32 / 255.0];
            let _: () = msg_send![class!(CATransaction), commit];
        }
    }

    /// Change only the fade alpha; keeps the last picture.
    pub fn fade(&self, alpha: u8) {
        if self.alpha.get() == alpha {
            return;
        }
        self.alpha.set(alpha);
        unsafe {
            let _: () = msg_send![class!(CATransaction), begin];
            let _: () = msg_send![class!(CATransaction), setDisableActions: true];
            let layer: *mut AnyObject = msg_send![self.view, layer];
            let _: () = msg_send![layer, setOpacity: alpha as f32 / 255.0];
            let _: () = msg_send![class!(CATransaction), commit];
        }
    }
}

/// The open-file panel. The first filter's extensions limit it, unless it is "*.*".
pub fn open_files(_owner: isize, title: &str, filter: &[(&str, &str)], multi: bool) -> Vec<String> {
    unsafe {
        let p: *mut AnyObject = msg_send![class!(NSOpenPanel), openPanel];
        let _: () = msg_send![p, setMessage: &*NSString::from_str(title)];
        let _: () = msg_send![p, setCanChooseFiles: true];
        let _: () = msg_send![p, setCanChooseDirectories: false];
        let _: () = msg_send![p, setAllowsMultipleSelection: multi];
        let exts: Vec<Retained<NSString>> = filter
            .first()
            .map(|(_, pat)| pat.split(';').filter_map(|e| e.trim().strip_prefix("*.")).filter(|e| *e != "*").map(NSString::from_str).collect())
            .unwrap_or_default();
        if !exts.is_empty() {
            let arr = NSArray::from_retained_slice(&exts);
            let _: () = msg_send![p, setAllowedFileTypes: &*arr];
        }
        let r: isize = msg_send![p, runModal];
        if r != 1 {
            return Vec::new();
        }
        let urls: *mut NSArray<NSURL> = msg_send![p, URLs];
        let Some(urls) = urls.as_ref() else { return Vec::new() };
        urls.iter().filter_map(|u| u.path().map(|s| s.to_string())).collect()
    }
}

/// The save panel, opened in `dir` with `name` filled in; it asks before it replaces a
/// file and keeps the ".<ext>" ending. None: cancelled.
pub fn save_file(_owner: isize, title: &str, dir: &str, name: &str, ext: &str, _kind: &str) -> Option<String> {
    unsafe {
        let p: *mut AnyObject = msg_send![class!(NSSavePanel), savePanel];
        let _: () = msg_send![p, setMessage: &*NSString::from_str(title)];
        let exts = NSArray::from_retained_slice(&[NSString::from_str(ext)]);
        let _: () = msg_send![p, setAllowedFileTypes: &*exts];
        let _: () = msg_send![p, setNameFieldStringValue: &*NSString::from_str(name)];
        if !dir.is_empty() {
            let url = NSURL::fileURLWithPath(&NSString::from_str(dir));
            let _: () = msg_send![p, setDirectoryURL: &*url];
        }
        let r: isize = msg_send![p, runModal];
        if r != 1 {
            return None;
        }
        let url: *mut NSURL = msg_send![p, URL];
        url.as_ref().and_then(|u| u.path()).map(|s| s.to_string())
    }
}

/// Select `path` in a Finder window.
pub fn reveal(path: &str) {
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let arr = NSArray::from_retained_slice(&[url]);
    unsafe {
        let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let _: () = msg_send![ws, activateFileViewerSelectingURLs: &*arr];
    }
}

/// The system's clipboard; in a unit test one of its own, never the user's.
fn pasteboard() -> *mut AnyObject {
    unsafe {
        if cfg!(test) {
            let n = NSString::from_str(&format!("arkvid-test-{}", std::process::id()));
            return msg_send![class!(NSPasteboard), pasteboardWithName: &*n];
        }
        msg_send![class!(NSPasteboard), generalPasteboard]
    }
}

/// The clipboard's text, if any.
pub fn clipboard_text() -> Option<String> {
    unsafe {
        let pb = pasteboard();
        let t = NSString::from_str("public.utf8-plain-text");
        let s: *mut NSString = msg_send![pb, stringForType: &*t];
        s.as_ref().map(|s| s.to_string())
    }
}

/// Put `text` on the clipboard. Returns whether it is there.
pub fn set_clipboard_text(text: &str, _window: isize) -> bool {
    unsafe {
        let pb = pasteboard();
        let _: isize = msg_send![pb, clearContents];
        let (s, t) = (NSString::from_str(text), NSString::from_str("public.utf8-plain-text"));
        msg_send![pb, setString: &*s, forType: &*t]
    }
}

/// The cursor is over a text field, or no longer: it shows the text cursor there.
pub fn text_cursor(_h: isize, on: bool) {
    static WAS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if WAS.swap(on, std::sync::atomic::Ordering::Relaxed) == on {
        return;
    }
    unsafe {
        let c: *mut AnyObject = if on { msg_send![class!(NSCursor), IBeamCursor] } else { msg_send![class!(NSCursor), arrowCursor] };
        let _: () = msg_send![c, set];
    }
}

/// Open `url` in the default browser.
pub fn open_url(url: &str) {
    let _ = std::process::Command::new("/usr/bin/open").arg(url).spawn();
}

/// A borderless Mac window has square corners already; picture-in-picture keeps the
/// system shadow (WinClaude's 24 px shadow replaces Windows' heavier one only).
pub fn square_corners(hwnd: isize, square: bool) {
    let view = hwnd as *mut AnyObject;
    if view.is_null() || !square {
        return;
    }
    unsafe {
        let win: *mut AnyObject = msg_send![view, window];
        let Some(win) = win.as_ref() else { return };
        let _: () = msg_send![win, setHasShadow: true];
        let _: () = msg_send![win, invalidateShadow];
        let on: Bool = msg_send![win, hasShadow];
        crate::log(&format!("picture-in-picture shadow {}", on.as_bool()));
    }
}

/// Picture-in-picture: the bar's bottom and side `px` (window pixels) belong to the
/// window's resize edges, not the bar (0: off).
static BAR_EDGE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
pub fn set_bar_edge(px: i32) {
    BAR_EDGE.store(px, std::sync::atomic::Ordering::Relaxed);
}

pub fn sizing() -> bool {
    false
}

static MAIN_VIEW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Picture-in-picture keeps the video's shape while the user resizes: the window's
/// content aspect ratio. 0 clears it (resize increments of 1 replace a ratio).
pub fn set_aspect(a: f32) {
    let view = MAIN_VIEW.load(std::sync::atomic::Ordering::Relaxed) as *mut AnyObject;
    if view.is_null() {
        return;
    }
    unsafe {
        let win: *mut AnyObject = msg_send![view, window];
        let Some(win) = win.as_ref() else { return };
        if a > 0.0 {
            let _: () = msg_send![win, setContentAspectRatio: NSSize::new(a as f64, 1.0)];
        } else {
            let _: () = msg_send![win, setContentResizeIncrements: NSSize::new(1.0, 1.0)];
        }
    }
}

/// Remember the main window's content view for set_aspect, and watch its title bar.
pub fn hook_main(hwnd: isize) {
    MAIN_VIEW.store(hwnd, std::sync::atomic::Ordering::Relaxed);
    let Some(win) = (unsafe { crate::mac::window_of(hwnd).as_ref() }) else { return };
    unsafe {
        let cls = win.class() as *const AnyClass as *mut AnyClass;
        let Some(own) = win.class().instance_method(sel!(sendEvent:)).map(|m| m.implementation()) else { return };
        if SEND.set(own).is_ok() {
            let imp: Imp = std::mem::transmute(send_event as unsafe extern "C-unwind" fn(_, _, _));
            ffi::class_replaceMethod(cls, sel!(sendEvent:), imp, c"v@:@".as_ptr());
        }
    }
}

/// Move `path` to the Trash (NSFileManager trashItemAtURL).
pub fn trash(path: &str) -> Result<(), String> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    unsafe {
        let fm: *mut AnyObject = msg_send![class!(NSFileManager), defaultManager];
        let ok: bool = msg_send![fm, trashItemAtURL: &*url, resultingItemURL: std::ptr::null_mut::<*mut AnyObject>(), error: std::ptr::null_mut::<*mut AnyObject>()];
        if ok { Ok(()) } else { Err("the Trash refused it".into()) }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn text_goes_to_the_clipboard_and_back() {
        for s in ["Movie 2.srt", "caf\u{e9} \u{1f3ac} \u{6620}\u{753b}"] {
            assert!(super::set_clipboard_text(s, 0));
            assert_eq!(super::clipboard_text().as_deref(), Some(s));
        }
    }
}
