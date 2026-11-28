//! Media keys and Now Playing on macOS. mpv's own support (media-controls) lives in its
//! Mac video output, which ArkVid does not use (mac_video.rs), so the keys did nothing
//! (the user's report). ArkVid registers with MPRemoteCommandCenter itself: play,
//! pause, play/pause, stop, next, previous and the position slider in Control Center
//! become the same "arkvid-media" messages Windows gets from mpv's key bindings, and
//! MPNowPlayingInfoCenter shows the title, the time and whether it plays. macOS sends
//! the media keys to the app that last published Now Playing info while playing.

use block2::RcBlock;
use objc2::{class, msg_send, runtime::AnyObject};
use objc2_foundation::NSString;
use std::sync::Mutex;

#[link(name = "MediaPlayer", kind = "framework")]
extern "C" {
    static MPMediaItemPropertyTitle: *mut AnyObject;
    static MPMediaItemPropertyPlaybackDuration: *mut AnyObject;
    static MPNowPlayingInfoPropertyElapsedPlaybackTime: *mut AnyObject;
    static MPNowPlayingInfoPropertyPlaybackRate: *mut AnyObject;
}

/// Register the commands; `send` gets "playpause", "play", "pause", "stop", "next",
/// "prev" or "seekto <seconds>". Call once, on the main thread.
pub fn start(send: Box<dyn Fn(String) + Send + Sync>) {
    let send: &'static (dyn Fn(String) + Send + Sync) = Box::leak(send);
    unsafe {
        let cc: *mut AnyObject = msg_send![class!(MPRemoteCommandCenter), sharedCommandCenter];
        let simple: [(&str, &str); 6] = [
            ("togglePlayPauseCommand", "playpause"),
            ("playCommand", "play"),
            ("pauseCommand", "pause"),
            ("stopCommand", "stop"),
            ("nextTrackCommand", "next"),
            ("previousTrackCommand", "prev"),
        ];
        for (getter, msg) in simple {
            let cmd: *mut AnyObject = match getter {
                "togglePlayPauseCommand" => msg_send![cc, togglePlayPauseCommand],
                "playCommand" => msg_send![cc, playCommand],
                "pauseCommand" => msg_send![cc, pauseCommand],
                "stopCommand" => msg_send![cc, stopCommand],
                "nextTrackCommand" => msg_send![cc, nextTrackCommand],
                _ => msg_send![cc, previousTrackCommand],
            };
            if cmd.is_null() {
                continue;
            }
            let _: () = msg_send![cmd, setEnabled: true];
            let block = RcBlock::new(move |_ev: *mut AnyObject| -> isize {
                send(msg.to_string());
                0 // MPRemoteCommandHandlerStatusSuccess
            });
            let _: *mut AnyObject = msg_send![cmd, addTargetWithHandler: &*block];
            std::mem::forget(block);
        }
        // the position slider in Control Center
        let cmd: *mut AnyObject = msg_send![cc, changePlaybackPositionCommand];
        if !cmd.is_null() {
            let _: () = msg_send![cmd, setEnabled: true];
            let block = RcBlock::new(move |ev: *mut AnyObject| -> isize {
                let t: f64 = msg_send![ev, positionTime];
                send(format!("seekto {t:.3}"));
                0
            });
            let _: *mut AnyObject = msg_send![cmd, addTargetWithHandler: &*block];
            std::mem::forget(block);
        }
    }
}

/// What Now Playing last showed: title, duration, playing, speed, and where the
/// position was expected to be (rounded to 0.5 s).
static LAST: Mutex<Option<(String, i64, bool, i64, i64)>> = Mutex::new(None);

/// Publish what plays. Sent again only when the title, duration, play state or speed
/// change, or the position jumps: macOS moves the time on by itself from the rate.
pub fn update(title: &str, dur: f64, pos: f64, playing: bool, speed: f64) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let anchor = ((pos - if playing { now * speed } else { 0.0 }) * 2.0).round() as i64;
    let key = (title.to_string(), dur.round() as i64, playing, (speed * 100.0).round() as i64, anchor);
    {
        let mut last = LAST.lock().unwrap();
        if last.as_ref() == Some(&key) {
            return;
        }
        *last = Some(key);
    }
    unsafe {
        let center: *mut AnyObject = msg_send![class!(MPNowPlayingInfoCenter), defaultCenter];
        if title.is_empty() {
            let nil: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![center, setNowPlayingInfo: nil];
            let _: () = msg_send![center, setPlaybackState: 3usize]; // stopped
            return;
        }
        let num = |v: f64| -> *mut AnyObject { msg_send![class!(NSNumber), numberWithDouble: v] };
        let t = NSString::from_str(title);
        let keys = [MPMediaItemPropertyTitle, MPMediaItemPropertyPlaybackDuration, MPNowPlayingInfoPropertyElapsedPlaybackTime, MPNowPlayingInfoPropertyPlaybackRate];
        let vals = [&*t as *const NSString as *mut AnyObject, num(dur.max(0.0)), num(pos.max(0.0)), num(if playing { speed } else { 0.0 })];
        let dict: *mut AnyObject = msg_send![class!(NSDictionary), dictionaryWithObjects: vals.as_ptr(), forKeys: keys.as_ptr(), count: 4usize];
        let _: () = msg_send![center, setNowPlayingInfo: dict];
        let _: () = msg_send![center, setPlaybackState: if playing { 1usize } else { 2usize }];
    }
}
