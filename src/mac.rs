//! macOS integration: the cursor test, RAM size, alerts, files sent by Finder, the
//! window's zoomed and full-screen state, and the Keychain.

use std::sync::{Mutex, OnceLock};

use objc2::{
    class, ffi, msg_send,
    runtime::{AnyClass, AnyObject, Bool, Imp, Sel},
    sel,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSString, NSURL};

fn window_of(view: isize) -> *mut AnyObject {
    let view = view as *mut AnyObject;
    if view.is_null() {
        return std::ptr::null_mut();
    }
    unsafe { msg_send![view, window] }
}

/// The cursor is outside the window's content view.
pub fn cursor_outside(view: isize) -> bool {
    let win = window_of(view);
    if win.is_null() {
        return true;
    }
    unsafe {
        let p: NSPoint = msg_send![win, mouseLocationOutsideOfEventStream];
        let cv: *mut AnyObject = msg_send![win, contentView];
        let f: NSRect = msg_send![cv, frame];
        !(p.x >= f.origin.x && p.y >= f.origin.y && p.x < f.origin.x + f.size.width && p.y < f.origin.y + f.size.height)
    }
}

/// Installed RAM (sysctl hw.memsize).
pub fn ram_bytes() -> Option<u64> {
    extern "C" {
        fn sysctlbyname(name: *const i8, old: *mut std::ffi::c_void, oldlen: *mut usize, new: *const std::ffi::c_void, newlen: usize) -> i32;
    }
    let mut v: u64 = 0;
    let mut n = std::mem::size_of::<u64>();
    let rc = unsafe { sysctlbyname(c"hw.memsize".as_ptr(), &mut v as *mut u64 as *mut _, &mut n, std::ptr::null(), 0) };
    (rc == 0 && v > 0).then_some(v)
}

/// A modal alert with one button.
pub fn alert(title: &str, text: &str) {
    unsafe {
        let _: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let a: *mut AnyObject = msg_send![class!(NSAlert), new];
        let _: () = msg_send![a, setMessageText: &*NSString::from_str(title)];
        let _: () = msg_send![a, setInformativeText: &*NSString::from_str(text)];
        let _: isize = msg_send![a, runModal];
        let _: () = msg_send![a, release];
    }
}

/// A modal question; true for `yes`.
pub fn ask(title: &str, text: &str, yes: &str, no: &str) -> bool {
    unsafe {
        let _: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let a: *mut AnyObject = msg_send![class!(NSAlert), new];
        let _: () = msg_send![a, setMessageText: &*NSString::from_str(title)];
        let _: () = msg_send![a, setInformativeText: &*NSString::from_str(text)];
        let _: *mut AnyObject = msg_send![a, addButtonWithTitle: &*NSString::from_str(yes)];
        let _: *mut AnyObject = msg_send![a, addButtonWithTitle: &*NSString::from_str(no)];
        let r: isize = msg_send![a, runModal];
        let _: () = msg_send![a, release];
        r == 1000 // NSAlertFirstButtonReturn
    }
}

static OPEN: OnceLock<Mutex<Box<dyn Fn(Vec<String>) + Send>>> = OnceLock::new();

/// Finder sends files to the app as `application:openURLs:` (double-click, Open With, a
/// drop on the Dock icon), also the files a launch from Finder starts with; they are not
/// on the command line. winit 0.30 does not forward it, so the method goes onto winit's
/// application delegate. Call once the event loop is built (the delegate exists then)
/// and before it runs (the launch's files come during startup).
pub fn hook_open_files(on_open: Box<dyn Fn(Vec<String>) + Send>) {
    if OPEN.set(Mutex::new(on_open)).is_err() {
        return;
    }
    unsafe extern "C-unwind" fn open_urls(_this: *mut AnyObject, _cmd: Sel, _app: *mut AnyObject, urls: *mut NSArray<NSURL>) {
        let Some(urls) = (unsafe { urls.as_ref() }) else { return };
        let files: Vec<String> = urls.iter().filter_map(|u| u.path().map(|p| p.to_string())).collect();
        crate::log(&format!("openURLs {files:?}"));
        if let Some(f) = OPEN.get().and_then(|f| f.lock().ok()) {
            f(files);
        }
    }
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let del: *mut AnyObject = msg_send![app, delegate];
        crate::log(&format!("open hook: delegate {}", if del.is_null() { "missing" } else { "found" }));
        let Some(del) = del.as_ref() else { return };
        let cls = del.class() as *const AnyClass as *mut AnyClass;
        let imp: Imp = std::mem::transmute(open_urls as unsafe extern "C-unwind" fn(_, _, _, _));
        ffi::class_addMethod(cls, sel!(application:openURLs:), imp, c"v@:@@".as_ptr());
    }
}

static TERM: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Cmd+Q, the Dock's Quit and logout end the app through NSApp terminate:, which exits
/// without the close path (settings, sidecar, backup goodbye). Answer "cancel" and ask
/// the window to quit its own way instead.
pub fn hook_terminate(on_quit: Box<dyn Fn() + Send + Sync>) {
    if TERM.set(on_quit).is_err() {
        return;
    }
    unsafe extern "C-unwind" fn should_terminate(_this: *mut AnyObject, _cmd: Sel, _app: *mut AnyObject) -> usize {
        if let Some(f) = TERM.get() {
            f();
        }
        0 // NSTerminateCancel
    }
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let del: *mut AnyObject = msg_send![app, delegate];
        let Some(del) = del.as_ref() else { return };
        let cls = del.class() as *const AnyClass as *mut AnyClass;
        let imp: Imp = std::mem::transmute(should_terminate as unsafe extern "C-unwind" fn(_, _, _) -> _);
        ffi::class_replaceMethod(cls, sel!(applicationShouldTerminate:), imp, c"Q@:@".as_ptr());
    }
}

/// The window is in native full screen (NSWindowStyleMaskFullScreen, 1 << 14).
pub fn is_fullscreen(view: isize) -> bool {
    let win = window_of(view);
    if win.is_null() {
        return false;
    }
    let mask: usize = unsafe { msg_send![win, styleMask] };
    mask & (1 << 14) != 0
}

/// Enter native full screen, as the green button does.
pub fn enter_fullscreen(view: isize) {
    let win = window_of(view);
    if win.is_null() || is_fullscreen(view) {
        return;
    }
    unsafe {
        let nil: *mut AnyObject = std::ptr::null_mut();
        let _: () = msg_send![win, toggleFullScreen: nil];
    }
}

/// NSWindow isZoomed, read without touching the style mask (winit's is_maximized
/// briefly adds a title bar to a window without one).
pub fn is_zoomed(view: isize) -> bool {
    let win = window_of(view);
    if win.is_null() {
        return false;
    }
    unsafe {
        let mask: usize = msg_send![win, styleMask];
        let z: Bool = msg_send![win, isZoomed];
        mask & 1 != 0 && z.as_bool()
    }
}

/// Zoom the window to fill the screen's visible area (the green button's maximize).
pub fn zoom(view: isize) {
    let win = window_of(view);
    if win.is_null() || is_zoomed(view) {
        return;
    }
    unsafe {
        let nil: *mut AnyObject = std::ptr::null_mut();
        let _: () = msg_send![win, zoom: nil];
    }
}

// ---------------------------------------------------------------- Keychain

#[link(name = "Security", kind = "framework")]
extern "C" {
    fn SecKeychainAddGenericPassword(kc: *const std::ffi::c_void, sl: u32, s: *const u8, al: u32, a: *const u8, pl: u32, p: *const u8, item: *mut *const std::ffi::c_void) -> i32;
    fn SecKeychainFindGenericPassword(kc: *const std::ffi::c_void, sl: u32, s: *const u8, al: u32, a: *const u8, pl: *mut u32, p: *mut *mut std::ffi::c_void, item: *mut *const std::ffi::c_void) -> i32;
    fn SecKeychainItemModifyAttributesAndData(item: *const std::ffi::c_void, attrs: *const std::ffi::c_void, len: u32, data: *const u8) -> i32;
    fn SecKeychainItemFreeContent(attrs: *const std::ffi::c_void, data: *mut std::ffi::c_void) -> i32;
}
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSetIntegerValueField(ev: *mut std::ffi::c_void, field: u32, v: i64);
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(p: *const std::ffi::c_void);
}

const SERVICE: &str = "ArkVid";

/// Store `secret` under `account` in the login Keychain; true on success.
pub fn keychain_set(account: &str, secret: &str) -> bool {
    unsafe {
        let mut item: *const std::ffi::c_void = std::ptr::null();
        let rc = SecKeychainFindGenericPassword(
            std::ptr::null(), SERVICE.len() as u32, SERVICE.as_ptr(), account.len() as u32, account.as_ptr(),
            std::ptr::null_mut(), std::ptr::null_mut(), &mut item,
        );
        if rc == 0 && !item.is_null() {
            let rc = SecKeychainItemModifyAttributesAndData(item, std::ptr::null(), secret.len() as u32, secret.as_ptr());
            CFRelease(item);
            return rc == 0;
        }
        SecKeychainAddGenericPassword(
            std::ptr::null(), SERVICE.len() as u32, SERVICE.as_ptr(), account.len() as u32, account.as_ptr(),
            secret.len() as u32, secret.as_ptr(), std::ptr::null_mut(),
        ) == 0
    }
}

/// The secret stored under `account`, if any.
pub fn keychain_get(account: &str) -> Option<String> {
    unsafe {
        let mut len: u32 = 0;
        let mut data: *mut std::ffi::c_void = std::ptr::null_mut();
        let rc = SecKeychainFindGenericPassword(
            std::ptr::null(), SERVICE.len() as u32, SERVICE.as_ptr(), account.len() as u32, account.as_ptr(),
            &mut len, &mut data, std::ptr::null_mut(),
        );
        if rc != 0 || data.is_null() {
            return None;
        }
        let s = String::from_utf8(std::slice::from_raw_parts(data as *const u8, len as usize).to_vec()).ok();
        SecKeychainItemFreeContent(std::ptr::null(), data);
        s
    }
}

/// CGEventRef, typed for the Objective-C encoding check.
#[repr(C)]
struct CgEvent {
    _p: [u8; 0],
}
unsafe impl objc2::encode::RefEncode for CgEvent {
    const ENCODING_REF: objc2::encode::Encoding = objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("__CGEvent", &[]));
}

/// Test hook: mouse events at window pixel (x, y) from the top left, queued on the
/// window as AppKit sends them. `kind`: left, right, down, up, move or drag.
pub fn test_mouse(view: isize, x: f64, y: f64, kind: &str) {
    let win = window_of(view);
    if win.is_null() {
        return;
    }
    unsafe {
        let s: f64 = msg_send![win, backingScaleFactor];
        let cv: *mut AnyObject = msg_send![win, contentView];
        let f: NSRect = msg_send![cv, frame];
        let p = NSPoint::new(x / s, f.size.height - y / s);
        let num: isize = msg_send![win, windowNumber];
        // NSEventType: LeftMouseDown 1, Up 2, RightMouseDown 3, Up 4, MouseMoved 5
        let types: &[usize] = match kind {
            "right" => &[5, 3, 4],
            "down" => &[5, 1],
            "up" => &[2],
            "move" => &[5],
            "drag" => &[6],
            _ => &[5, 1, 2],
        };
        for (i, &t) in types.iter().enumerate() {
            let nil: *mut AnyObject = std::ptr::null_mut();
            let clicks: isize = if t == 5 { 0 } else { 1 };
            let mut ev: *mut AnyObject = msg_send![class!(NSEvent), mouseEventWithType: t, location: p, modifierFlags: 0usize, timestamp: 0.0f64, windowNumber: num, context: nil, eventNumber: 0isize, clickCount: clicks, pressure: 1.0f32];
            // the class method cannot set the button number, and winit reads it
            if t == 3 || t == 4 {
                let cg: *mut CgEvent = msg_send![ev, CGEvent];
                CGEventSetIntegerValueField(cg as *mut std::ffi::c_void, 3, 1); // kCGMouseEventButtonNumber: right
                ev = msg_send![class!(NSEvent), eventWithCGEvent: cg];
            }
            let _: () = msg_send![win, performSelector: sel!(sendEvent:), withObject: ev, afterDelay: 0.03 * i as f64];
        }
    }
}

/// Test hook: a key press and release by name (space, left, right, up, down, pgup, pgdn,
/// esc, return, backspace, delete, or one letter or `,` `.` `[` `]`), queued on the window as
/// AppKit sends them. Held modifiers come from the `arkvid-mods` hook instead.
pub fn test_key(view: isize, name: &str) {
    let win = window_of(view);
    if win.is_null() {
        return;
    }
    // macOS virtual key codes (US layout)
    let (code, ch): (u16, &str) = match name {
        "space" => (49, " "),
        "left" => (123, "\u{f702}"),
        "right" => (124, "\u{f703}"),
        "down" => (125, "\u{f701}"),
        "up" => (126, "\u{f700}"),
        "pgup" => (116, "\u{f72c}"),
        "pgdn" => (121, "\u{f72d}"),
        "esc" => (53, "\u{1b}"),
        "return" => (36, "\r"),
        "backspace" => (51, "\u{7f}"),
        "delete" => (117, "\u{f728}"),
        "," => (43, ","),
        "." => (47, "."),
        "[" => (33, "["),
        "]" => (30, "]"),
        "<" => (43, "<"),
        ">" => (47, ">"),
        "+" => (24, "+"),
        "=" => (24, "="),
        "-" => (27, "-"),
        c => {
            const LETTERS: &[(char, u16)] = &[('0', 29), ('1', 18), ('2', 19), ('3', 20), ('4', 21), ('5', 23), ('6', 22), ('7', 26), ('8', 28), ('9', 25), ('a', 0), ('s', 1), ('d', 2), ('f', 3), ('h', 4), ('g', 5), ('z', 6), ('x', 7), ('c', 8), ('v', 9), ('b', 11), ('q', 12), ('w', 13), ('e', 14), ('r', 15), ('y', 16), ('t', 17), ('o', 31), ('u', 32), ('i', 34), ('p', 35), ('l', 37), ('j', 38), ('k', 40), ('n', 45), ('m', 46)];
            match LETTERS.iter().find(|(l, _)| c.len() == 1 && c.starts_with(*l)) {
                Some((_, k)) => (*k, c),
                None => return,
            }
        }
    };
    unsafe {
        let num: isize = msg_send![win, windowNumber];
        let chars = NSString::from_str(ch);
        for (i, t) in [10usize, 11].iter().enumerate() {
            let nil: *mut AnyObject = std::ptr::null_mut();
            let ev: *mut AnyObject = msg_send![class!(NSEvent), keyEventWithType: *t, location: NSPoint::new(0.0, 0.0), modifierFlags: 0usize, timestamp: 0.0f64, windowNumber: num, context: nil, characters: &*chars, charactersIgnoringModifiers: &*chars, isARepeat: false, keyCode: code];
            let _: () = msg_send![win, performSelector: sel!(sendEvent:), withObject: ev, afterDelay: 0.03 * i as f64];
        }
    }
}
