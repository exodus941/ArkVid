//! A-B clip export with ffmpeg (SPEC: A-B loop and clip export), and black bar
//! detection. Runs ffmpeg as a child process; nothing here touches playback.
//!
//! Smart cut: the frames from A to the first keyframe, and from the last keyframe
//! to B, are re-encoded with the source's codec, profile, pixel format and colour
//! tags at a very high quality; the middle is copied. The pieces join as MPEG-TS
//! with in-band parameter sets, then remux into the source's container.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const NO_WINDOW: u32 = 0x0800_0000;

/// ffmpeg / ffprobe: beside the exe, then the unpacked copy, then PATH.
pub fn tool(name: &str) -> PathBuf {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        let p = d.join(&exe);
        if p.exists() {
            return p;
        }
    }
    let p = crate::config::local_dir().join("bin").join(&exe);
    if p.exists() {
        return p;
    }
    PathBuf::from(exe)
}

fn cmd(name: &str) -> Command {
    let mut c = Command::new(tool(name));
    #[cfg(windows)]
    c.creation_flags(NO_WINDOW);
    // macOS: ffmpeg loads Vulkan (MoltenVK, for the libplacebo filter) by its bare name,
    // which dyld finds only on the fallback path; MoltenVK logs errors only
    #[cfg(target_os = "macos")]
    if let Some(fw) = tool(name).parent().map(|d| d.join("../Frameworks")).filter(|d| d.join("libMoltenVK.dylib").exists()) {
        c.env("DYLD_FALLBACK_LIBRARY_PATH", fw);
        c.env("MVK_CONFIG_LOG_LEVEL", "1");
    }
    c.stdin(Stdio::null());
    c
}

fn run(mut c: Command) -> Result<String, String> {
    let out = c.output().map_err(|e| format!("cannot run {:?}: {e}", c.get_program()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
        return Err(format!("{:?} failed: {last}", c.get_program()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[derive(Clone, Debug, Default)]
pub struct Stream {
    pub codec: String,
    pub profile: String,
    pub pix_fmt: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub primaries: String,
    pub trc: String,
    pub space: String,
    pub range: String,
    pub level: i32,
}

/// A snapshot: the frame shown at `t` (mpv's time-pos), at the video's own resolution,
/// as a lossless PNG at `out`. Not mpv's screenshot: that crops with the black-bar
/// crop and stretches non-square pixels (measured: 1280x600 from 1280x720, 853x480
/// from 720x480); the user wants the stored frame 1:1. 16-bit PNG above 8 bits.
/// Colours: the stream's matrix and range, or BT.709 above 576 lines when untagged,
/// as mpv shows it (swscale's untagged default, BT.601, measured 23 dB off mpv).
pub fn snapshot(src: &Path, t: f64, out: &Path) -> Result<(), String> {
    let s = probe(src)?;
    if s.trc == "smpte2084" || s.trc == "arib-std-b67" {
        return snapshot_hdr(src, t, out, &s);
    }
    let matrix = match s.space.as_str() {
        "bt709" => "bt709",
        "bt470bg" | "smpte170m" => "bt601",
        "bt2020nc" | "bt2020c" => "bt2020",
        _ if s.height > 576 => "bt709",
        _ => "bt601",
    };
    let range = if s.range == "pc" { "pc" } else { "tv" };
    let deep = ["10", "12", "16"].iter().any(|b| s.pix_fmt.contains(b));
    let fps = if s.fps > 0.0 { s.fps } else { 30.0 };
    // a quarter frame early: -ss takes the first frame at or after it, the one shown
    let ss = (t - 0.25 / fps).max(0.0);
    let vf = format!(
        "scale=in_color_matrix={matrix}:in_range={range}:out_range=pc:flags=accurate_rnd+full_chroma_int+bicubic,format={}",
        if deep { "rgb48be" } else { "rgb24" }
    );
    let mut c = cmd("ffmpeg");
    c.args(["-v", "error", "-y", "-ss", &format!("{ss:.6}"), "-i"]).arg(src);
    c.args(["-map", "0:v:0", "-frames:v", "1", "-an", "-sn", "-vf", &vf, "-c:v", "png"]).arg(out);
    run(c).map(|_| ())
}

/// An HDR frame (PQ or HLG) tone-mapped to a normal 8-bit PNG, the user's choice: raw
/// HDR values look washed out in ordinary viewers. ffmpeg decodes it to 16-bit
/// BT.2020 RGB; here it becomes light in nits, BT.709 primaries, then a soft roll-off
/// that keeps HDR reference white (203 nits) near SDR white and fits highlights up
/// to 1000 nits, and sRGB.
fn snapshot_hdr(src: &Path, t: f64, out: &Path, s: &Stream) -> Result<(), String> {
    let (w, h) = (s.width as usize, s.height as usize);
    let fps = if s.fps > 0.0 { s.fps } else { 30.0 };
    let ss = (t - 0.25 / fps).max(0.0);
    let range = if s.range == "pc" { "pc" } else { "tv" };
    let mut c = cmd("ffmpeg");
    c.args(["-v", "error", "-ss", &format!("{ss:.6}"), "-i"]).arg(src);
    c.args(["-map", "0:v:0", "-frames:v", "1", "-an", "-sn", "-vf"]);
    c.arg(format!("scale=in_color_matrix=bt2020:in_range={range}:out_range=pc:flags=accurate_rnd+full_chroma_int+bicubic,format=rgb48le"));
    c.args(["-f", "rawvideo", "-"]);
    let o = c.output().map_err(|e| format!("cannot run ffmpeg: {e}"))?;
    if !o.status.success() || o.stdout.len() < w * h * 6 {
        return Err("ffmpeg could not decode the frame".into());
    }
    let pq = s.trc == "smpte2084";
    let mut pm = resvg::tiny_skia::Pixmap::new(w as u32, h as u32).ok_or("no image")?;
    for (px, d) in o.stdout.chunks_exact(6).zip(pm.data_mut().chunks_exact_mut(4)) {
        let v = |i: usize| u16::from_le_bytes([px[i], px[i + 1]]) as f64 / 65535.0;
        let lin = [v(0), v(2), v(4)].map(|e| if pq { pq_nits(e) } else { hlg_nits(e) });
        let rgb = hdr_to_sdr(lin);
        for k in 0..3 {
            d[k] = (srgb(rgb[k]) * 255.0).round() as u8;
        }
        d[3] = 255;
    }
    pm.save_png(out).map_err(|e| format!("cannot write the snapshot: {e}"))
}

/// PQ (SMPTE ST 2084) signal to nits.
fn pq_nits(e: f64) -> f64 {
    let (m1, m2, c1, c2, c3) = (0.1593017578125, 78.84375, 0.8359375, 18.8515625, 18.6875);
    let p = e.max(0.0).powf(1.0 / m2);
    10000.0 * ((p - c1).max(0.0) / (c2 - c3 * p)).powf(1.0 / m1)
}

/// HLG signal to nits on a 1000-nit display (inverse OETF, then the system gamma of 1.2,
/// applied per channel as an approximation).
fn hlg_nits(e: f64) -> f64 {
    let (a, b, c) = (0.17883277, 0.28466892, 0.55991073);
    let s = if e <= 0.5 { e * e / 3.0 } else { (((e - c) / a).exp() + b) / 12.0 };
    1000.0 * s.powf(1.2)
}

/// BT.2020 light in nits to BT.709 light where 1.0 is SDR white.
fn hdr_to_sdr(l: [f64; 3]) -> [f64; 3] {
    const WHITE: f64 = 203.0;
    let x = l.map(|v| v / WHITE);
    let r = 1.6605 * x[0] - 0.5876 * x[1] - 0.0728 * x[2];
    let g = -0.1246 * x[0] + 1.1329 * x[1] - 0.0083 * x[2];
    let b = -0.0182 * x[0] - 0.1006 * x[1] + 1.1187 * x[2];
    let rgb = [r.max(0.0), g.max(0.0), b.max(0.0)];
    // on the brightest channel, so hue holds: unchanged up to KNEE, then a soft
    // roll-off toward 1.0 (white at 203 nits lands at 0.93, 1000 nits at 1.0)
    const KNEE: f64 = 0.8;
    let m = rgb[0].max(rgb[1]).max(rgb[2]);
    if m <= KNEE {
        return rgb;
    }
    let mm = KNEE + (1.0 - KNEE) * (1.0 - (-(m - KNEE) / (1.0 - KNEE)).exp());
    let k = mm / m;
    rgb.map(|v| (v * k).min(1.0))
}

fn srgb(v: f64) -> f64 {
    if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// The first video stream's facts.
pub fn probe(src: &Path) -> Result<Stream, String> {
    let mut c = cmd("ffprobe");
    c.args(["-v", "error", "-select_streams", "v:0", "-show_entries",
        "stream=codec_name,profile,pix_fmt,width,height,avg_frame_rate,r_frame_rate,color_primaries,color_transfer,color_space,color_range,level",
        "-of", "default=nw=0"]);
    c.arg(src);
    let out = run(c)?;
    let mut s = Stream::default();
    for l in out.lines() {
        let Some((k, v)) = l.split_once('=') else { continue };
        match k {
            "codec_name" => s.codec = v.into(),
            "profile" => s.profile = v.into(),
            "pix_fmt" => s.pix_fmt = v.into(),
            "width" => s.width = v.parse().unwrap_or(0),
            "height" => s.height = v.parse().unwrap_or(0),
            "avg_frame_rate" | "r_frame_rate" if s.fps == 0.0 => {
                let (a, b) = v.split_once('/').unwrap_or((v, "1"));
                let (a, b): (f64, f64) = (a.parse().unwrap_or(0.0), b.parse().unwrap_or(1.0));
                if b > 0.0 && a > 0.0 {
                    s.fps = a / b;
                }
            }
            "color_primaries" => s.primaries = v.into(),
            "color_transfer" => s.trc = v.into(),
            "color_space" => s.space = v.into(),
            "color_range" => s.range = v.into(),
            "level" => s.level = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    if s.codec.is_empty() {
        return Err("The file has no video.".into());
    }
    Ok(s)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Lossless,
    Smart,
    /// The whole range re-encoded to a new format: H.264, H.265 and AV1 at the
    /// source's own bitrate, ProRes 422 HQ (4444 for a 4:4:4 source) in MOV.
    H264,
    H265,
    ProRes,
    Av1,
}

impl Mode {
    pub fn target(self) -> Option<&'static str> {
        match self {
            Mode::H264 => Some("h264"),
            Mode::H265 => Some("hevc"),
            Mode::ProRes => Some("prores"),
            Mode::Av1 => Some("av1"),
            _ => None,
        }
    }

    /// The format menus' order: 0 Source, 1 H.264, 2 H.265, 3 ProRes, 4 AV1.
    pub fn from_index(i: u8) -> Mode {
        match i {
            1 => Mode::H264,
            2 => Mode::H265,
            3 => Mode::ProRes,
            4 => Mode::Av1,
            _ => Mode::Smart,
        }
    }

    pub fn label(i: u8) -> &'static str {
        ["Source", "H.264", "H.265", "MOV (ProRes)", "AV1"][i.min(4) as usize]
    }
}

/// The format menu index of a codec, when it is one of the targets.
pub fn index_of_codec(codec: &str) -> Option<u8> {
    match codec {
        "h264" => Some(1),
        "hevc" => Some(2),
        "prores" => Some(3),
        "av1" => Some(4),
        _ => None,
    }
}

/// The format word in an output name.
fn tag(codec: &str) -> String {
    match codec {
        "hevc" => "h265".into(),
        c => c.to_string(),
    }
}

/// The on-screen picture settings, for a clip exported with them applied.
#[derive(Clone, Debug, Default)]
pub struct Effects {
    /// mpv's -100..100 values
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    pub gamma: i32,
    /// a .cube file for libplacebo's own LUT stage
    pub lut: String,
    /// mpv user shaders, in mpv's order
    pub shaders: Vec<String>,
    /// mpv's glsl-shader-opts: name=value,...
    pub opts: String,
    /// the HDR fixer: tone-map with peak detection, else clip
    pub hdr_fix: bool,
    /// Smooth motion: the export gets EZS-Core's made frames, at twice the frame rate
    pub smooth: bool,
    /// the Mac: the made frames come from Apple's frame interpolation, not EZS-Core
    pub smooth_apple: bool,
}

/// The frame maker an export uses: push a frame, get whether a made frame goes before it
/// (Some(true) made, Some(false) held at a shot change, None the first frame).
#[cfg(any(windows, target_os = "macos"))]
enum Doubler {
    Ezs(ezs_core::Stream),
    #[cfg(target_os = "macos")]
    Apple(crate::apple_fi::AppleFi),
}

#[cfg(any(windows, target_os = "macos"))]
impl Doubler {
    fn push(&mut self, frame: &[u8]) -> Result<Option<bool>, String> {
        match self {
            Doubler::Ezs(s) => Ok(s.push_bgra(frame).map_err(|e| e.to_string())?.map(|p| p.show)),
            #[cfg(target_os = "macos")]
            Doubler::Apple(a) => a.push_bgra(frame),
        }
    }

    fn read_made(&self) -> Result<Vec<u8>, String> {
        match self {
            Doubler::Ezs(s) => s.read_made().map_err(|e| e.to_string()),
            #[cfg(target_os = "macos")]
            Doubler::Apple(a) => a.read_made(),
        }
    }
}

/// Smooth motion for an export (the user's call: generated frames go in when the effects
/// do). The finished file's picture runs through EZS-Core: every real frame stays, a made
/// frame goes between each two (the frame before again across a shot change), at twice
/// the rate. Sound, subtitles, chapters and tags are copied from the finished file.
#[cfg(any(windows, target_os = "macos"))]
fn double_frames(out: &Path, tx: &Sender<Progress>, apple: bool) -> Result<(), String> {
    use std::io::{Read, Write};
    let st = probe(out)?;
    let (w, h) = (st.width, st.height);
    let fps = if st.fps > 0.0 { st.fps } else { 30.0 };
    let tmp = out.with_extension(format!("smooth.{}", out.extension().and_then(|e| e.to_str()).unwrap_or("mkv")));
    let _ = tx.send(Progress::Step("EZS Smooth Motion: making frames".into()));
    let mut dec = cmd("ffmpeg");
    dec.args(["-v", "error", "-i"]).arg(out).args(["-map", "0:v:0", "-f", "rawvideo", "-pix_fmt", "bgra", "-"]);
    dec.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut dec = dec.spawn().map_err(|e| e.to_string())?;
    let mut enc_args: Vec<String> = encoders(&st).into_iter().next().unwrap_or_else(|| ["-c:v", "libx264", "-crf", "16"].map(String::from).to_vec());
    color_args(&st, &mut enc_args);
    let mut enc = cmd("ffmpeg");
    enc.args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "bgra", "-s", &format!("{w}x{h}"), "-r", &format!("{}", fps * 2.0), "-i", "-", "-i"]).arg(out);
    enc.args(["-map", "0:v:0", "-map", "1", "-map", "-1:v", "-map_metadata", "1", "-map_chapters", "1", "-c", "copy"]);
    enc.args(&enc_args);
    // the encoder's own pixel format when it names one (nvenc: nv12)
    if !enc_args.iter().any(|a| a == "-pix_fmt") {
        enc.args(["-pix_fmt", if st.pix_fmt.contains("10") { "yuv420p10le" } else { "yuv420p" }]);
    }
    enc.arg(&tmp).stdin(Stdio::piped()).stderr(Stdio::piped());
    crate::log(&format!("smooth export: {w}x{h} at {} fps, {:?}", fps * 2.0, enc));
    let mut enc = enc.spawn().map_err(|e| e.to_string())?;
    let r = (|| -> Result<(u32, u32), String> {
        // EZS-Core's Core lives as long as its Stream, as before the Mac port
        let _core: Option<ezs_core::Core>;
        let mut s = if apple {
            #[cfg(target_os = "macos")]
            {
                let dev = objc2_metal::MTLCreateSystemDefaultDevice().ok_or("no Metal device")?;
                Doubler::Apple(crate::apple_fi::AppleFi::new(&dev, w, h)?)
            }
            #[cfg(not(target_os = "macos"))]
            unreachable!()
        } else {
            let core = ezs_core::Core::new(None).map_err(|e| e.to_string())?;
            let st = ezs_core::Stream::new(&core, w, h, ezs_core::Detail::Auto).map_err(|e| e.to_string())?;
            _core = Some(core);
            Doubler::Ezs(st)
        };
        let mut input = dec.stdout.take().ok_or("no frames")?;
        let mut output = std::io::BufWriter::new(enc.stdin.take().ok_or("no encoder")?);
        let mut frame = vec![0u8; (w * h * 4) as usize];
        let mut before: Vec<u8> = Vec::new();
        let (mut made, mut held, mut n) = (0u32, 0u32, 0u64);
        let total = (file_duration(out) * fps).max(1.0);
        while input.read_exact(&mut frame).is_ok() {
            if CANCEL.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(CANCELLED.into());
            }
            if let Some(show) = s.push(&frame)? {
                if show {
                    made += 1;
                    output.write_all(&s.read_made()?).map_err(|e| e.to_string())?;
                } else {
                    held += 1;
                    output.write_all(&before).map_err(|e| e.to_string())?;
                }
            }
            output.write_all(&frame).map_err(|e| e.to_string())?;
            before.clone_from(&frame);
            n += 1;
            if n % 30 == 0 {
                let _ = tx.send(Progress::Step(format!("EZS Smooth Motion {}%", ((n as f64 / total) * 100.0).min(99.0) as i64)));
            }
        }
        output.flush().map_err(|e| e.to_string())?;
        Ok((made, held))
    })();
    let _ = dec.kill();
    let _ = dec.wait();
    let ok = enc.wait().map(|s| s.success()).unwrap_or(false);
    match r {
        Ok((made, held)) if ok => {
            crate::log(&format!("smooth export: {made} made, {held} held at shot changes"));
            std::fs::rename(&tmp, out).map_err(|e| e.to_string())
        }
        Ok(_) => {
            let mut e = String::new();
            if let Some(mut s) = enc.stderr.take() {
                let _ = s.read_to_string(&mut e);
            }
            let _ = std::fs::remove_file(&tmp);
            Err(format!("smooth motion encode failed: {}", e.lines().last().unwrap_or("")))
        }
        Err(e) => {
            let _ = enc.kill();
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// A copy of an mpv shader with each //!PARAM default set to its value in `opts`.
fn shader_with(src: &str, opts: &[(String, String)]) -> String {
    let mut out = String::new();
    let mut want: Option<String> = None;
    for l in src.lines() {
        let t = l.trim_start();
        if let Some(name) = t.strip_prefix("//!PARAM") {
            want = opts.iter().find(|(k, _)| k == name.trim()).map(|(_, v)| v.clone());
        } else if want.is_some() && !t.starts_with("//!") {
            out.push_str(&want.take().unwrap());
            out.push('\n');
            continue;
        }
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// The libplacebo filter chain for `fx`. Writes the shaders and LUT into `dir`; ffmpeg
/// runs there, so the filter names files without drive colons. HDR goes to SDR BT.709
/// as on screen; `st` gets the output's colour tags.
fn fx_chain(fx: &Effects, st: &mut Stream, dir: &Path) -> Result<String, String> {
    let opts: Vec<(String, String)> = fx.opts.split(',').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
    let mut parts: Vec<String> = Vec::new();
    for (i, s) in fx.shaders.iter().enumerate() {
        let text = std::fs::read_to_string(s).map_err(|e| format!("shader {s}: {e}"))?;
        let name = format!("fx{i}.glsl");
        std::fs::write(dir.join(&name), shader_with(&text, &opts)).map_err(|e| e.to_string())?;
        parts.push(format!("libplacebo=custom_shader_path={name}"));
    }
    let gamma = (8f64.ln() * fx.gamma as f64 / 100.0).exp();
    let mut last = format!(
        "libplacebo=brightness={:.4}:contrast={:.4}:saturation={:.4}:gamma={:.4}",
        fx.brightness as f64 / 100.0,
        (fx.contrast + 100) as f64 / 100.0,
        (fx.saturation + 100) as f64 / 100.0,
        gamma
    );
    if !fx.lut.is_empty() {
        std::fs::copy(&fx.lut, dir.join("fx.cube")).map_err(|e| format!("LUT: {e}"))?;
        last.push_str(":lut=fx.cube");
    }
    if st.trc == "smpte2084" || st.trc == "arib-std-b67" {
        last.push_str(if fx.hdr_fix { ":tonemapping=auto:peak_detect=1" } else { ":tonemapping=clip:peak_detect=0" });
        last.push_str(":colorspace=bt709:color_primaries=bt709:color_trc=bt709");
        st.trc = "bt709".into();
        st.primaries = "bt709".into();
        st.space = "bt709".into();
    }
    if !st.pix_fmt.is_empty() {
        last.push_str(&format!(":format={}", st.pix_fmt));
    }
    parts.push(last);
    Ok(parts.join(","))
}

/// Container for an export: ProRes goes in MOV; a new format keeps an MKV source in
/// MKV (all its tracks fit) and puts any other in MP4 (the user, 2026-12-02); Source and
/// Lossless keep the source's.
pub fn clip_container(src: &Path, mode: Mode) -> String {
    let e = container(src);
    match mode.target() {
        Some("prores") => "mov".into(),
        Some(_) if e == "mkv" => e,
        Some(_) => "mp4".into(),
        None => e,
    }
}

/// Video bits per second over [a, b], from the packet sizes there.
fn range_bitrate(src: &Path, a: f64, b: f64) -> Option<u64> {
    let mut c = cmd("ffprobe");
    c.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "packet=pts_time,size", "-of", "csv=p=0"]);
    c.args(["-read_intervals", &format!("{:.3}%{:.3}", a.max(0.0), b)]);
    c.arg(src);
    let out = run(c).ok()?;
    let mut bytes = 0u64;
    for l in out.lines() {
        let mut it = l.split(',');
        let (Some(t), Some(sz)) = (it.next().and_then(|x| x.trim().parse::<f64>().ok()), it.next().and_then(|x| x.trim().parse::<u64>().ok())) else { continue };
        if t >= a - 1e-4 && t < b - 1e-4 {
            bytes += sz;
        }
    }
    let bps = (bytes as f64 * 8.0 / (b - a)) as u64;
    (bps > 0).then_some(bps)
}

/// The video stream's bits per second over the whole file: its tag, else the file's
/// rate less its audio.
fn file_bitrate(src: &Path) -> Option<u64> {
    let mut c = cmd("ffprobe");
    c.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=bit_rate:format=duration", "-of", "default=nw=1"]);
    c.arg(src);
    let out = run(c).ok()?;
    let get = |k: &str| out.lines().find_map(|l| l.strip_prefix(k)).and_then(|v| v.trim().parse::<f64>().ok());
    if let Some(b) = get("bit_rate=").filter(|b| *b > 0.0) {
        return Some(b as u64);
    }
    let dur = get("duration=").filter(|d| *d > 0.0)?;
    let size = std::fs::metadata(src).ok()?.len() as f64;
    let audio: u64 = tracks(src).iter().filter(|t| t.kind == 'a').map(|t| t.bps).sum();
    Some(((size * 8.0 / dur) as u64).saturating_sub(audio).max(100_000))
}

/// Encoders for `codec` (h264 | hevc | av1 | prores) at `bps`, graphics card first.
/// The frame timing and colour tags stay the source's; the pixel format too, where the
/// encoder takes it (ProRes is 10-bit 4:2:2, or 4:4:4 from a 4:4:4 source).
fn target_encoders(s: &Stream, codec: &str, bps: u64) -> Vec<Vec<String>> {
    let pf = s.pix_fmt.as_str();
    let ten = pf.contains("10") || pf.contains("12");
    let p444 = pf.contains("444");
    let p420 = pf.starts_with("yuv420p") || pf == "nv12" || pf == "p010le";
    let (b, max, buf) = (bps.to_string(), (bps * 3 / 2).to_string(), (bps * 2).to_string());
    let rate = |v: &mut Vec<String>| v.extend(["-b:v".into(), b.clone(), "-maxrate".into(), max.clone(), "-bufsize".into(), buf.clone()]);
    let only = std::env::var("ARKVID_HW").ok();
    let no_hw = std::env::var_os("ARKVID_NO_HW").is_some();
    let mut out: Vec<Vec<String>> = Vec::new();
    if codec == "prores" {
        // ProRes has no target bitrate: its profile sets the rate
        let (pix, ks, vt) = if p444 { ("yuv444p10le", "4", "4444") } else { ("yuv422p10le", "3", "hq") };
        if !no_hw && only.as_deref().is_none_or(|o| o == "prores_videotoolbox") && hw_works("prores_videotoolbox", "p210le") {
            let mut v: Vec<String> = ["-c:v", "prores_videotoolbox", "-profile:v", vt].map(String::from).to_vec();
            v.extend(["-pix_fmt".into(), if p444 { "p410le".into() } else { "p210le".into() }]);
            color_args(s, &mut v);
            out.push(v);
        }
        let mut v: Vec<String> = ["-c:v", "prores_ks", "-profile:v", ks, "-vendor", "apl0", "-pix_fmt", pix].map(String::from).to_vec();
        color_args(s, &mut v);
        out.push(v);
        return out;
    }
    let hw_ok = !no_hw && p420 && !pf.contains("12") && !(codec == "h264" && ten);
    if hw_ok {
        let pix = if ten { "p010le" } else { "nv12" };
        let kinds: &[&str] = if codec == "av1" { &["nvenc", "qsv", "amf"] } else { &["nvenc", "qsv", "amf", "mf", "videotoolbox"] };
        for k in kinds {
            let name = format!("{codec}_{k}");
            let extra: Vec<&str> = match *k {
                "nvenc" => vec!["-preset", "p7", "-tune", "hq", "-rc", "vbr", "-multipass", "fullres"],
                "qsv" => vec!["-preset", "veryslow"],
                "amf" => vec!["-quality", "quality", "-rc", "vbr_peak"],
                // the Mac's own encoder; it takes -b:v as its target
                "videotoolbox" => vec!["-allow_sw", "0", "-prio_speed", "0"],
                _ => vec!["-hw_encoding", "1", "-rate_control", "pc_vbr"],
            };
            if only.as_deref().is_some_and(|o| o != name) || !hw_works(&name, pix) {
                continue;
            }
            let mut v: Vec<String> = vec!["-c:v".into(), name.clone()];
            v.extend(extra.iter().map(|x| x.to_string()));
            rate(&mut v);
            if codec == "hevc" {
                v.extend(["-profile:v".into(), if ten { "main10" } else { "main" }.into()]);
            }
            v.extend(["-pix_fmt".into(), pix.into()]);
            color_args(s, &mut v);
            out.push(v);
        }
    }
    let mut v: Vec<String> = Vec::new();
    let mut pix = pf.to_string();
    match codec {
        "h264" => {
            v.extend(["-c:v", "libx264", "-preset", "slow"].map(String::from));
            let prof = if p444 { "high444" } else if pf.contains("422") { "high422" } else if ten { "high10" } else { "high" };
            v.extend(["-profile:v".into(), prof.into()]);
        }
        "hevc" => v.extend(["-c:v", "libx265", "-preset", "slow", "-x265-params", "log-level=error"].map(String::from)),
        // SVT-AV1 takes 4:2:0 only; libaom keeps 4:2:2 and 4:4:4
        _ if p420 && has_encoder("libsvtav1") => {
            v.extend(["-c:v", "libsvtav1", "-preset", "6"].map(String::from));
            pix = if ten { "yuv420p10le".into() } else { "yuv420p".into() };
        }
        _ => v.extend(["-c:v", "libaom-av1", "-cpu-used", "6", "-row-mt", "1"].map(String::from)),
    }
    if v.get(1).is_some_and(|e| e == "libsvtav1") {
        // SVT-AV1 4.3 refuses -maxrate with a target rate ("Invalid argument", no packets)
        v.extend(["-b:v".into(), b.clone()]);
    } else {
        rate(&mut v);
    }
    if !pix.is_empty() {
        v.extend(["-pix_fmt".into(), pix]);
    }
    color_args(s, &mut v);
    out.push(v);
    out
}

/// One audio or subtitle track of the source.
#[derive(Clone, Debug, Default)]
struct Track {
    kind: char,
    codec: String,
    bps: u64,
}

fn tracks(src: &Path) -> Vec<Track> {
    let mut c = cmd("ffprobe");
    c.args(["-v", "error", "-show_entries", "stream=codec_type,codec_name,bit_rate", "-of", "csv=p=0"]);
    c.arg(src);
    let out = run(c).unwrap_or_default();
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            let (codec, kind, bps) = (f.first()?.to_string(), f.get(1)?, f.get(2).and_then(|b| b.trim().parse().ok()).unwrap_or(0));
            let k = match *kind {
                "audio" => 'a',
                "subtitle" => 's',
                _ => return None,
            };
            Some(Track { kind: k, codec, bps })
        })
        .collect()
}

/// Maps and codecs for every audio and subtitle track, the chapters and the metadata.
/// Copied where the container holds them; otherwise the nearest: lossless audio to ALAC,
/// lossy audio to AAC at its own rate, text subtitles to MP4 text. Picture subtitles
/// cannot go in MP4 or MOV and stay out. `inp`: the source's input number; `subs`: the
/// input that holds the subtitles (None: leave them out); `chap`: the input with the
/// chapters (a clip's own list from `clip_chapters`).
/// whether track_args kept a subtitle track
fn has_subs(keep: &[String]) -> bool {
    keep.iter().any(|x| x.contains(":s:"))
}

fn track_args(src: &Path, ext: &str, inp: usize, subs: Option<usize>, chap: usize) -> Vec<String> {
    let mut v: Vec<String> = vec!["-map_metadata".into(), inp.to_string(), "-map_chapters".into(), chap.to_string()];
    let mkv = ext == "mkv";
    let (mut ai, mut si) = (0, 0);
    for t in tracks(src) {
        if t.kind == 'a' {
            v.extend(["-map".into(), format!("{inp}:a:{ai}")]);
            let ok = mkv
                || match ext {
                    "mov" => matches!(t.codec.as_str(), "aac" | "alac" | "mp3" | "ac3" | "eac3") || t.codec.starts_with("pcm_"),
                    _ => matches!(t.codec.as_str(), "aac" | "alac" | "mp3" | "ac3" | "eac3" | "opus" | "flac"),
                };
            let o = format!("-c:a:{ai}");
            if ok {
                v.extend([o, "copy".into()]);
            } else if matches!(t.codec.as_str(), "flac" | "truehd" | "mlp") || t.codec.starts_with("pcm_") {
                v.extend([o, "alac".into()]);
            } else {
                let bps = if t.bps > 0 { t.bps } else { 256_000 };
                v.extend([o, "aac".into(), format!("-b:a:{ai}"), bps.max(96_000).to_string()]);
            }
            ai += 1;
        } else {
            let text = matches!(t.codec.as_str(), "subrip" | "ass" | "ssa" | "mov_text" | "webvtt" | "text");
            if let (Some(sn), true) = (subs, mkv || text) {
                v.extend(["-map".into(), format!("{sn}:s:{si}")]);
                v.extend([format!("-c:s:{}", v.iter().filter(|x| x.starts_with(&format!("{sn}:s:"))).count() - 1), if mkv { "copy".into() } else { "mov_text".into() }]);
            }
            si += 1;
        }
    }
    if mkv {
        // the fonts a styled subtitle names
        v.extend(["-map".into(), format!("{inp}:t?"), "-c:t".into(), "copy".into()]);
    }
    v
}

#[derive(Debug)]
pub enum Progress {
    Step(String),
    Done(PathBuf),
    Failed(String),
}

/// 83.5 s at 24 fps: "00h01m23s12f".
fn stamp(t: f64, fps: f64) -> String {
    let t = t.max(0.0);
    let whole = (t + 1e-6).floor();
    let fps = if fps > 0.0 { fps } else { 30.0 };
    let f = (((t - whole) * fps).round() as u64).min(fps.ceil() as u64 - 1);
    let w = whole as u64;
    format!("{:02}h{:02}m{:02}s{:02}f", w / 3600, w / 60 % 60, w % 60, f)
}

/// A clip's name: "<name>_<in>-<out>-<format>.<ext>" (the user, 2026-12-02).
/// `range` None is a whole-file convert: "<name>_<format>.<ext>".
pub fn out_name(src: &Path, range: Option<(f64, f64)>, mode: Mode, ext: &str) -> String {
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "clip".into());
    let st = probe(src).unwrap_or_default();
    let fmt = tag(mode.target().unwrap_or(st.codec.as_str()));
    match range {
        Some((a, b)) => format!("{stem}_{}-{}-{fmt}.{ext}", stamp(a, st.fps), stamp(b, st.fps)),
        None => format!("{stem}_{fmt}.{ext}"),
    }
}

/// Where an export goes by default: beside the source, or Videos when that folder is
/// read-only.
pub fn out_path(src: &Path, range: Option<(f64, f64)>, mode: Mode, ext: &str) -> PathBuf {
    let name = out_name(src, range, mode, ext);
    let dir = src.parent().map(Path::to_path_buf).unwrap_or_default();
    let probe = dir.join(".arkvid-write-test");
    if std::fs::write(&probe, b"").is_ok() {
        let _ = std::fs::remove_file(&probe);
        return unique(dir.join(name));
    }
    let videos = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default().join("Videos");
    let _ = std::fs::create_dir_all(&videos);
    unique(videos.join(name))
}

fn unique(p: PathBuf) -> PathBuf {
    if !p.exists() {
        return p;
    }
    let stem = p.file_stem().unwrap().to_string_lossy().into_owned();
    let ext = p.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    for n in 2.. {
        let q = p.with_file_name(format!("{stem} ({n}).{ext}"));
        if !q.exists() {
            return q;
        }
    }
    unreachable!()
}

pub fn container(src: &Path) -> String {
    let e = src.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match e.as_str() {
        "mkv" | "webm" | "mp4" | "mov" | "m4v" => e,
        _ => "mkv".into(),
    }
}

/// Whether the ffmpeg in use has this encoder (asked once per run).
/// Whether the bundled ffmpeg has filter `name` (libplacebo runs the effects export).
/// Asked once; the first call runs ffmpeg, so `warm` asks it at start on a thread.
pub fn has_filter(name: &str) -> bool {
    static LIST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let list = LIST.get_or_init(|| {
        let mut c = cmd("ffmpeg");
        c.args(["-hide_banner", "-filters"]);
        run(c).unwrap_or_default()
    });
    list.split_whitespace().any(|w| w == name)
}

/// Whether the effects export can run: ffmpeg has the libplacebo filter and a Vulkan
/// device starts (MoltenVK needs macOS 12). One tiny real run, asked once.
fn fx_works() -> bool {
    *FX_OK.get_or_init(|| {
        has_filter("libplacebo") && {
            let mut c = cmd("ffmpeg");
            c.args(["-v", "error", "-init_hw_device", "vulkan", "-f", "lavfi", "-i", "testsrc2=s=64x64:d=0.04", "-vf", "libplacebo=w=64:h=64", "-frames:v", "1", "-f", "null", "-"]);
            run(c).is_ok()
        }
    })
}

static FX_OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// `fx_works` without the wait, for the window's thread: until the check at the start has
/// answered, yes. A panel opened during the check froze the window 7.9 s.
pub fn fx_ready() -> bool {
    FX_OK.get().copied().unwrap_or(true)
}

/// Ask once, off the main thread, whether the effects export can run.
pub fn warm() {
    std::thread::spawn(|| {
        let ok = fx_works();
        crate::log(&format!("effects export (libplacebo): {ok}"));
    });
}

fn has_encoder(name: &str) -> bool {
    static LIST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let list = LIST.get_or_init(|| {
        let mut c = cmd("ffmpeg");
        c.args(["-hide_banner", "-encoders"]);
        run(c).unwrap_or_default()
    });
    list.split_whitespace().any(|w| w == name)
}

/// Whether a hardware encoder works here: one tiny real encode, asked once per encoder
/// and pixel format. A listed encoder can still fail (no such card, an old driver).
fn hw_works(name: &str, pix: &str) -> bool {
    static SEEN: std::sync::Mutex<Vec<(String, bool)>> = std::sync::Mutex::new(Vec::new());
    let key = format!("{name}/{pix}");
    if let Some((_, ok)) = SEEN.lock().unwrap().iter().find(|(k, _)| *k == key) {
        return *ok;
    }
    let ok = has_encoder(name) && {
        let mut c = cmd("ffmpeg");
        c.args(["-v", "error", "-f", "lavfi", "-i", "nullsrc=s=256x256:d=0.1", "-pix_fmt", pix, "-c:v", name, "-f", "null", "-"]);
        run(c).is_ok()
    };
    SEEN.lock().unwrap().push((key, ok));
    ok
}

/// Graphics-card encoders for the source codec, best first (NVIDIA NVENC, Intel Quick
/// Sync, AMD AMF, then Windows' Media Foundation for any other card; the Mac's
/// VideoToolbox), at near-lossless
/// quality. None for formats they cannot keep (H.264 10-bit, 4:2:2, 4:4:4) or codecs
/// they do not make here. ARKVID_NO_HW turns them off; ARKVID_HW=<encoder> keeps only
/// that one (tests).
fn hw_encoders(s: &Stream) -> Vec<Vec<String>> {
    if std::env::var_os("ARKVID_NO_HW").is_some() {
        return Vec::new();
    }
    let pf = s.pix_fmt.as_str();
    let ten = pf.contains("10");
    // the cards take 4:2:0 in NV12 or P010 only
    if !(pf.starts_with("yuv420p") || pf == "nv12" || pf == "p010le") || pf.contains("12") {
        return Vec::new();
    }
    let pix = if ten { "p010le" } else { "nv12" };
    let p = s.profile.to_lowercase();
    let list: Vec<(&str, Vec<&str>)> = match s.codec.as_str() {
        "h264" if !ten && !p.contains("4:4") && !p.contains("4:2:2") => {
            let prof = if p.contains("high") { "high" } else if p.contains("main") { "main" } else { "baseline" };
            vec![
                ("h264_nvenc", vec!["-preset", "p7", "-tune", "hq", "-rc", "vbr", "-cq", "16", "-b:v", "0", "-profile:v", prof]),
                ("h264_qsv", vec!["-preset", "veryslow", "-global_quality", "16", "-profile:v", prof]),
                ("h264_amf", vec!["-quality", "quality", "-rc", "cqp", "-qp_i", "16", "-qp_p", "16", "-qp_b", "16"]),
                // Windows' Media Foundation: the card's own encoder, whatever its maker
                ("h264_mf", vec!["-hw_encoding", "1", "-rate_control", "quality", "-quality", "95"]),
                // the Mac's own encoder, at constant quality
                ("h264_videotoolbox", vec!["-allow_sw", "0", "-q:v", "90", "-profile:v", prof]),
            ]
        }
        "hevc" => {
            let prof = if ten { "main10" } else { "main" };
            vec![
                ("hevc_nvenc", vec!["-preset", "p7", "-tune", "hq", "-rc", "vbr", "-cq", "18", "-b:v", "0", "-profile:v", prof]),
                ("hevc_qsv", vec!["-preset", "veryslow", "-global_quality", "18", "-profile:v", prof]),
                ("hevc_amf", vec!["-quality", "quality", "-rc", "cqp", "-qp_i", "18", "-qp_p", "18"]),
                ("hevc_mf", vec!["-hw_encoding", "1", "-rate_control", "quality", "-quality", "95"]),
                ("hevc_videotoolbox", vec!["-allow_sw", "0", "-q:v", "90", "-profile:v", prof]),
            ]
        }
        "av1" => vec![
            ("av1_nvenc", vec!["-preset", "p7", "-tune", "hq", "-rc", "vbr", "-cq", "22", "-b:v", "0"]),
            ("av1_qsv", vec!["-preset", "veryslow", "-global_quality", "22"]),
            ("av1_amf", vec!["-quality", "quality", "-rc", "cqp", "-qp_i", "22", "-qp_p", "22"]),
        ],
        _ => Vec::new(),
    };
    let only = std::env::var("ARKVID_HW").ok();
    list.into_iter()
        .filter(|(name, _)| only.as_deref().is_none_or(|o| o == *name))
        .filter(|(name, _)| hw_works(name, pix))
        .map(|(name, args)| {
            let mut v: Vec<String> = vec!["-c:v".into(), name.into()];
            v.extend(args.iter().map(|a| a.to_string()));
            v.extend(["-pix_fmt".into(), pix.into()]);
            color_args(s, &mut v);
            v
        })
        .collect()
}

fn color_args(s: &Stream, v: &mut Vec<String>) {
    for (flag, val) in [("-color_primaries", &s.primaries), ("-color_trc", &s.trc), ("-colorspace", &s.space), ("-color_range", &s.range)] {
        if !val.is_empty() && val != "unknown" {
            v.extend([flag.to_string(), val.clone()]);
        }
    }
}

/// Encoders to try in order: the graphics card's first, then the CPU's.
fn encoders(s: &Stream) -> Vec<Vec<String>> {
    let mut v = hw_encoders(s);
    if let Some(cpu) = encoder(s) {
        v.push(cpu);
    }
    v
}

/// Run `make(args)` with each encoder in turn until one works; the one that worked
/// moves to the front, so the next piece starts with it.
/// Set by the Cancel button; the running encode stops at its next progress line.
static CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub const CANCELLED: &str = "Cancelled";

/// Stop the export that is running (the Loop Cutter's or Quick Convert's Cancel).
pub fn cancel() {
    CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// What a long encode reports: its step name, the output's length in seconds, the channel.
type Watch<'a> = Option<(&'a str, f64, &'a Sender<Progress>)>;

/// Run ffmpeg with `-progress` on stdout: the step shows its percentage ("Encoding to
/// H.265 42%"), and Cancel kills it. A 2 h convert ran 20 min with no sign of life.
fn run_watched(c: Command, label: &str, dur: f64, tx: &Sender<Progress>) -> Result<String, String> {
    use std::io::{BufRead, BufReader, Read};
    // cmd() takes the bare name ("ffmpeg"): the full path got ".exe" added twice
    let name = Path::new(c.get_program()).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut w = cmd(&name);
    w.args(["-progress", "pipe:1", "-nostats"]).args(c.get_args());
    if let Some(d) = c.get_current_dir() {
        w.current_dir(d);
    }
    w.stdout(Stdio::piped()).stderr(Stdio::piped());
    // the exact command, so a failed export can be run again by hand
    crate::log(&format!("export run: {:?}", w));
    let mut child = w.spawn().map_err(|e| format!("cannot run {:?}: {e}", c.get_program()))?;
    let mut err = child.stderr.take();
    let errs = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = err.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    let mut shown = -1i64;
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if CANCEL.load(std::sync::atomic::Ordering::SeqCst) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CANCELLED.into());
            }
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                let pct = if dur > 0.0 { (us / 1e6 / dur * 100.0).clamp(0.0, 99.0) as i64 } else { 0 };
                if pct != shown {
                    shown = pct;
                    let _ = tx.send(Progress::Step(format!("{label} {pct}%")));
                }
            }
        }
    }
    let st = child.wait().map_err(|e| e.to_string())?;
    let err = errs.join().unwrap_or_default();
    if CANCEL.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(CANCELLED.into());
    }
    if !st.success() {
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
        return Err(format!("{:?} failed: {last}", c.get_program()));
    }
    Ok(String::new())
}

fn run_with(encs: &mut Vec<Vec<String>>, make: impl Fn(&[String]) -> std::process::Command, watch: Watch) -> Result<(), String> {
    let mut last = String::from("no encoder for this video");
    for i in 0..encs.len() {
        let r = match watch {
            Some((label, dur, tx)) => run_watched(make(&encs[i]), label, dur, tx),
            None => run(make(&encs[i])),
        };
        if r.as_ref().err().map(String::as_str) == Some(CANCELLED) {
            return Err(CANCELLED.into());
        }
        match r {
            Ok(_) => {
                if i > 0 {
                    let e = encs.remove(i);
                    encs.insert(0, e);
                }
                crate::log(&format!("export encoder: {}", encs[0].get(1).cloned().unwrap_or_default()));
                return Ok(());
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// CPU encoder arguments that match the source stream at very high quality.
fn encoder(s: &Stream) -> Option<Vec<String>> {
    let mut v: Vec<String> = Vec::new();
    match s.codec.as_str() {
        "h264" => {
            v.extend(["-c:v", "libx264", "-preset", "slow", "-crf", "10"].map(String::from));
            let p = s.profile.to_lowercase();
            let prof = if p.contains("high 4:4:4") { "high444" } else if p.contains("high 10") { "high10" } else if p.contains("high 4:2:2") { "high422" } else if p.contains("high") { "high" } else if p.contains("main") { "main" } else { "baseline" };
            v.extend(["-profile:v".into(), prof.into()]);
            if s.level > 0 {
                v.extend(["-level:v".into(), format!("{:.1}", s.level as f64 / 10.0)]);
            }
            v.extend(["-x264-params".into(), "repeat-headers=1".into()]);
        }
        "hevc" => {
            v.extend(["-c:v", "libx265", "-preset", "slow", "-crf", "12"].map(String::from));
            v.extend(["-x265-params".into(), "repeat-headers=1:log-level=error".into()]);
            if s.profile.to_lowercase().contains("10") {
                v.extend(["-profile:v".into(), "main10".into()]);
            }
        }
        "av1" if has_encoder("libsvtav1") => v.extend(["-c:v", "libsvtav1", "-preset", "6", "-crf", "16"].map(String::from)),
        "av1" => v.extend(["-c:v", "libaom-av1", "-crf", "16", "-cpu-used", "6", "-row-mt", "1"].map(String::from)),
        "vp9" => v.extend(["-c:v", "libvpx-vp9", "-crf", "12", "-b:v", "0", "-row-mt", "1"].map(String::from)),
        "mpeg2video" => v.extend(["-c:v", "mpeg2video", "-q:v", "2"].map(String::from)),
        _ => return None,
    }
    if !s.pix_fmt.is_empty() {
        v.extend(["-pix_fmt".into(), s.pix_fmt.clone()]);
    }
    color_args(s, &mut v);
    Some(v)
}

fn annexb(codec: &str) -> Option<&'static str> {
    match codec {
        "h264" => Some("h264_mp4toannexb"),
        "hevc" => Some("hevc_mp4toannexb"),
        _ => None,
    }
}

/// Where a whole-range encode starts reading: 5 s before A, then it drops to A on the
/// output side. A seek straight to A copied audio and subtitles into MKV from the file's
/// start and left the video at A's time (8 s clip: 12 s of audio, video from 4 s).
fn pre_roll(a: f64) -> f64 {
    (a - 5.0).max(0.0)
}

fn secs(t: f64) -> String {
    format!("{t:.6}")
}

/// Encoder arguments without -x264-params / -x265-params and their values: a whole
/// encode needs no repeated headers. Dropping only the flag left its value as a
/// stray argument, which ffmpeg read as a second output ("Invalid argument").
fn strip_params(e: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = e.iter();
    while let Some(x) = it.next() {
        if x == "-x264-params" || x == "-x265-params" {
            it.next();
            continue;
        }
        out.push(x.clone());
    }
    out
}

/// Export [a, b] of `src`. Sends progress on `tx`; returns when done.
/// `to`: the file the user chose; None takes `out_path`'s. `fx`: the on-screen picture
/// settings, applied over the whole range.
#[allow(clippy::too_many_arguments)]
/// `range` None converts the whole file (Quick Convert).
pub fn export(src: PathBuf, range: Option<(f64, f64)>, mode: Mode, scale: u8, to: Option<PathBuf>, fx: Option<Effects>, tx: Sender<Progress>) {
    CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
    let r = export_inner(&src, range, mode, scale, to, fx, &tx);
    let _ = tx.send(match r {
        Ok(p) => Progress::Done(p),
        Err(e) => Progress::Failed(e),
    });
}

#[allow(clippy::too_many_arguments)]
fn export_inner(src: &Path, range: Option<(f64, f64)>, mode: Mode, scale: u8, to: Option<PathBuf>, fx: Option<Effects>, tx: &Sender<Progress>) -> Result<PathBuf, String> {
    let (a, b) = range.unwrap_or((0.0, 0.0));
    if range.is_some() && b <= a {
        return Err("B must come after A".into());
    }
    let ext = clip_container(src, mode);
    let out = to.unwrap_or_else(|| out_path(src, range, mode, &ext));
    let st = probe(src)?;

    // a new codec, the on-screen effects, or a whole-file convert: everything is encoded
    if mode.target().is_some() || fx.is_some() || range.is_none() {
        let codec = mode.target().unwrap_or(st.codec.as_str()).to_string();
        let what = match mode.target() {
            Some("h264") => "H.264",
            Some("hevc") => "H.265",
            Some("prores") => "ProRes",
            Some(_) => "AV1",
            None => "the source format",
        };
        let _ = tx.send(Progress::Step(format!("Encoding to {what}")));
        let f = scale as f64 / 100.0;
        let tmp = std::env::temp_dir().join(format!("arkvid-fx-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let mut so = st.clone();
        let mut chain: Vec<String> = Vec::new();
        if scale != 100 {
            chain.push(format!("scale=trunc(iw*{f}/2)*2:-2:flags=lanczos"));
        }
        if let Some(fx) = &fx {
            chain.push(fx_chain(fx, &mut so, &tmp)?);
        }
        let mut encs = if mode.target().is_some() {
            // the source's own rate over the range; scaled clips get the share of pixels
            let bps = match range {
                Some(_) => range_bitrate(src, a, b),
                None => file_bitrate(src),
            }
            .unwrap_or(8_000_000);
            let bps = ((bps as f64) * f * f).max(100_000.0) as u64;
            crate::log(&format!("export target {codec} at {bps} b/s"));
            target_encoders(&so, &codec, bps)
        } else {
            let mut e = encoders(&so);
            if e.is_empty() {
                e.push(["-c:v", "libx264", "-crf", "16"].map(String::from).to_vec());
            }
            e
        };
        let strip = |e: &[String]| -> Vec<String> { strip_params(e) };
        let n = match range {
            Some(_) => packets(src, a - 1.0, b + 1.0)?.iter().filter(|p| p.pts >= a - 1e-4 && p.pts < b - 1e-4).count().max(1),
            None => 0,
        };
        let mp4 = matches!(ext.as_str(), "mp4" | "mov" | "m4v");
        let vf = chain.join(",");
        let chap = range.map(|_| clip_chapters(src, a, b, &tmp));
        let keep = track_args(src, &ext, 0, Some(0), if chap.is_some() { 1 } else { 0 });
        crate::log(&format!("export filter: {vf}"));
        let r = run_with(&mut encs, |e| {
            let mut c = cmd("ffmpeg");
            c.current_dir(&tmp);
            // macOS: the libplacebo there has no Vulkan loader to make its own device
            // ("Generic error in an external library"); ffmpeg's device, on MoltenVK
            if fx.is_some() && cfg!(target_os = "macos") {
                c.args(["-init_hw_device", "vulkan"]);
            }
            c.args(["-v", "error", "-y"]);
            if range.is_some() {
                c.args(["-ss", &secs(pre_roll(a))]);
            }
            c.arg("-i").arg(src);
            if let Some(p) = &chap {
                // the output seek below moves these too: start them that much later
                c.args(["-itsoffset", &secs(a - pre_roll(a)), "-i"]).arg(p);
            }
            if range.is_some() {
                c.args(["-ss", &secs(a - pre_roll(a)), "-t", &secs(b - a)]);
                // -frames:v ends the mux before a frame-holding encoder (VideoToolbox,
                // SVT-AV1) flushes, which drops the subtitle packets: keep subtitles,
                // accept a frame more
                if !has_subs(&keep) {
                    c.args(["-frames:v", &n.to_string()]);
                }
            }
            c.args(["-fps_mode", "passthrough", "-map", "0:v:0"]);
            c.args(&keep);
            if !vf.is_empty() {
                c.args(["-vf", &vf]);
            }
            c.args(strip(e));
            if mp4 && codec == "hevc" {
                c.args(["-tag:v", "hvc1"]);
            }
            c.arg(&out);
            c
        }, Some((&format!("Encoding to {what}"), range.map_or_else(|| file_duration(src), |_| b - a), tx)));
        let _ = std::fs::remove_dir_all(&tmp);
        if r.is_err() {
            let _ = std::fs::remove_file(&out);
        }
        r?;
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(f) = fx.as_ref().filter(|f| f.smooth) {
            if let Err(e) = double_frames(&out, tx, f.smooth_apple) {
                let _ = std::fs::remove_file(&out);
                return Err(e);
            }
        }
        return Ok(out);
    }

    if scale != 100 {
        let _ = tx.send(Progress::Step(format!("Encoding at {scale}%")));
        let f = scale as f64 / 100.0;
        let mut encs = encoders(&st);
        if encs.is_empty() {
            encs.push(["-c:v", "libx264", "-crf", "16"].map(String::from).to_vec());
        }
        let strip = |e: &[String]| -> Vec<String> { strip_params(e) };
        let vf = format!("scale=trunc(iw*{f}/2)*2:-2:flags=lanczos");
        // the frames shown in [a, b), from the packet list: -to on the output rounded
        // to one frame more (554 of 553)
        let n = packets(src, a - 1.0, b + 1.0)?.iter().filter(|p| p.pts >= a - 1e-4 && p.pts < b - 1e-4).count().max(1);
        let tmp = std::env::temp_dir().join(format!("arkvid-scale-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let chap = clip_chapters(src, a, b, &tmp);
        let keep = track_args(src, &ext, 0, Some(0), 1);
        let r = run_with(&mut encs, |e| {
            let mut c = cmd("ffmpeg");
            c.args(["-v", "error", "-y", "-ss", &secs(pre_roll(a)), "-i"]).arg(src);
            c.args(["-itsoffset", &secs(a - pre_roll(a)), "-i"]).arg(&chap);
            c.args(["-ss", &secs(a - pre_roll(a)), "-t", &secs(b - a), "-fps_mode", "passthrough"]);
            if !has_subs(&keep) {
                c.args(["-frames:v", &n.to_string()]);
            }
            c.args(["-map", "0:v:0"]).args(&keep).args(["-vf", &vf]);
            c.args(strip(e));
            c.arg(&out);
            c
        }, Some((&format!("Encoding at {scale}%"), b - a, tx)));
        let _ = std::fs::remove_dir_all(&tmp);
        if r.is_err() {
            let _ = std::fs::remove_file(&out);
        }
        r?;
        return Ok(out);
    }

    let tmp = std::env::temp_dir().join(format!("arkvid-cut-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp);
    let r = cut(src, a, b, mode, &st, &ext, &out, &tmp, tx);
    if r.is_err() {
        let _ = std::fs::remove_file(&out); // no half-written clip
    }
    if std::env::var_os("ARKVID_KEEP_CUT").is_none() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    r?;
    Ok(out)
}

#[derive(Clone, Copy, Debug)]
pub struct Pkt {
    pub pts: f64,
    pub dts: f64,
    pub key: bool,
}

/// Video packets in decode order around [from, to].
pub fn packets(src: &Path, from: f64, to: f64) -> Result<Vec<Pkt>, String> {
    let mut c = cmd("ffprobe");
    c.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "packet=pts_time,dts_time,flags", "-of", "csv=p=0"]);
    c.args(["-read_intervals", &format!("{:.3}%{:.3}", from.max(0.0), to)]);
    c.arg(src);
    let out = run(c)?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let mut it = l.split(',');
            let pts = it.next()?.trim().parse().ok()?;
            let dts = it.next()?.trim().parse().ok()?;
            let key = it.next().map(|f| f.contains('K')).unwrap_or(false);
            Some(Pkt { pts, dts, key })
        })
        .collect())
}

/// Lossless and smart cut share one plan: copy whole groups of packets, and
/// (smart only) re-encode the frames before the first copied keyframe and after
/// the last copied frame. Open-GOP HEVC keyframes (CRA) carry leading frames
/// that reference the group before. A copied run that starts the file drops
/// them; behind a re-encoded head they break the join, so smart cut encodes
/// the whole range for such files.
#[allow(clippy::too_many_arguments)]
fn cut(src: &Path, a: f64, b: f64, mode: Mode, st: &Stream, ext: &str, out: &Path, tmp: &Path, tx: &Sender<Progress>) -> Result<(), String> {
    let fps = if st.fps > 0.0 { st.fps } else { 25.0 };
    let eps = 0.5 / fps;
    let pk = packets(src, a - 30.0, b + 30.0)?;
    let keys: Vec<usize> = (0..pk.len()).filter(|&i| pk[i].key).collect();
    let encs = std::cell::RefCell::new(if mode == Mode::Smart {
        let e = encoders(st);
        if e.is_empty() {
            return Err(format!("Smart cut cannot cut this kind of video ({}). Use Lossless.", st.codec));
        }
        e
    } else {
        Vec::new()
    });
    // copied packets [i1, i2) in decode order
    let (i1, i2) = match mode {
        Mode::Smart => {
            let i1 = keys.iter().copied().find(|&i| pk[i].pts >= a - eps);
            let i2 = keys.iter().copied().rev().find(|&i| pk[i].pts <= b + eps);
            match (i1, i2) {
                (Some(x), Some(y)) if y > x => (Some(x), y),
                _ => (None, 0),
            }
        }
        Mode::Lossless | Mode::H264 | Mode::H265 | Mode::ProRes | Mode::Av1 => {
            let i0 = keys.iter().copied().rev().find(|&i| pk[i].pts <= a + eps).or(keys.first().copied());
            let iend = keys.iter().copied().find(|&i| pk[i].pts > b - eps).unwrap_or(pk.len());
            (i0, iend)
        }
    };
    // the source frames shown in [from, to): counted from the packet list, as ffmpeg's
    // seek keeps them. The rounded duration counted one frame too many when A fell
    // between two frames (3.37 s at 30 fps), so the head also held the first copied
    // keyframe and the clip showed it twice.
    let frames = |from: f64, to: f64| pk.iter().filter(|p| p.pts >= from - 1e-4 && p.pts < to - 1e-4).count().max(1) as u64;
    // TS carries in-band parameter sets for the Annex B codecs; AV1 and VP9 go in MKV
    let fmt = if matches!(st.codec.as_str(), "h264" | "hevc" | "mpeg2video") { "mpegts" } else { "matroska" };
    let encode = |from: f64, to: f64, name: &str| -> Result<PathBuf, String> {
        let p = tmp.join(name);
        run_with(&mut encs.borrow_mut(), |e| {
            let mut c = cmd("ffmpeg");
            c.args(["-v", "error", "-y", "-ss", &secs(from), "-i"]).arg(src);
            c.args(["-frames:v", &frames(from, to).to_string(), "-map", "0:v:0", "-an", "-sn"]);
            // keep the source's frame timing: no frame added or dropped (variable-rate sources)
            c.args(["-fps_mode", "passthrough"]);
            c.args(e);
            c.args(["-f", fmt]).arg(&p);
            c
        }, (to - from > 30.0).then_some(("Encoding", to - from, tx)))?;
        Ok(p)
    };
    // Copy packets [from, to) in decode order. A seek may land on any earlier
    // keyframe, so it aims early, keeps the source timestamps, and the trim
    // filter keeps exactly the packets by decode time.
    let copy = |from: usize, to: usize, name: &str| -> Result<PathBuf, String> {
        let p = tmp.join(name);
        let ms = |i: usize| (pk[i].dts * 1000.0).round() as i64;
        let start = ms(from);
        let end = if to < pk.len() { ms(to) - 1 } else { i64::MAX };
        let mut c = cmd("ffmpeg");
        let mut bsf: Vec<String> = Vec::new();
        if st.codec == "hevc" {
            // HEVC CRA keyframes are often missing from the seek index
            c.args(["-v", "error", "-y", "-copyts", "-ss", &secs((pk[from].pts - 10.0).max(0.0)), "-i"]).arg(src);
            c.args(["-map", "0:v:0", "-an", "-sn", "-c:v", "copy"]);
            bsf.push(format!("trim=start={start}:start_type=msec_dt:end={end}:end_type=msec_dt"));
            // then drop the keyframe's leading frames: the only packets shown
            // before it, and their references were cut off
            bsf.push(format!("trim=start={}:start_type=msec_pt", (pk[from].pts * 1000.0).round() as i64));
        } else {
            // the seek lands on this keyframe: aim half a frame past it
            c.args(["-v", "error", "-y", "-ss", &secs(pk[from].pts + eps), "-i"]).arg(src);
            c.args(["-frames:v", &(to - from).to_string(), "-map", "0:v:0", "-an", "-sn", "-c:v", "copy"]);
        }
        if let Some(f) = annexb(&st.codec) {
            bsf.push(f.to_string());
        }
        if !bsf.is_empty() {
            c.args(["-bsf:v", &bsf.join(",")]);
        }
        c.args(["-f", fmt]).arg(&p);
        run(c)?;
        Ok(p)
    };

    let mut parts: Vec<PathBuf> = Vec::new();
    let (v_from, v_to);
    match i1 {
        None => {
            if mode == Mode::Lossless {
                return Err("Could not find a cut point here. Use Lossless.".into());
            }
            let _ = tx.send(Progress::Step("Encoding (no keyframe inside A-B)".into()));
            parts.push(encode(a, b, "all.ts")?);
            (v_from, v_to) = (a, b);
        }
        Some(i1) => {
            let k1 = pk[i1].pts;
            let j = keys.iter().copied().find(|&i| i > i1).unwrap_or(pk.len()).min(i2);
            // leading frames of the first copied keyframe: shown before it, decoded after
            let leading: Vec<usize> = (i1 + 1..j).filter(|&i| pk[i].pts < k1 - eps).collect();
            let open = !leading.is_empty() && st.codec == "hevc";
            // Open-GOP HEVC (CRA keyframes): a copied run that follows a
            // re-encoded piece does not join cleanly yet, so smart cut encodes
            // the whole range. Lossless copies one run that starts the file,
            // where decoders skip the cut-off leading frames on their own.
            if open && mode == Mode::Smart {
                let _ = tx.send(Progress::Step("Encoding (open-GOP HEVC)".into()));
                parts.push(encode(a, b, "all.ts")?);
                return finish(src, &parts, a, b, st, ext, out, tmp, tx);
            }

            if mode == Mode::Smart && k1 > a + eps {
                let _ = tx.send(Progress::Step("Encoding the start".into()));
                parts.push(encode(a, k1, "head.ts")?);
            }
            let _ = tx.send(Progress::Step("Copying".into()));
            parts.push(copy(i1, i2, "mid.ts")?);
            // the last frame the copy shows
            let last = (i1..i2).map(|i| pk[i].pts).fold(k1, f64::max);
            let tail_from = last + 1.0 / fps;
            match mode {
                Mode::Smart => {
                    if b > tail_from + eps {
                        let _ = tx.send(Progress::Step("Encoding the end".into()));
                        parts.push(encode(tail_from, b, "tail.ts")?);
                    }
                    (v_from, v_to) = (a, b);
                }
                Mode::Lossless | Mode::H264 | Mode::H265 | Mode::ProRes | Mode::Av1 => (v_from, v_to) = (k1, tail_from),
            }
        }
    }

    finish(src, &parts, v_from, v_to, st, ext, out, tmp, tx)
}

/// Join the pieces and mux them with the source audio from `v_from` to `v_to`.
#[allow(clippy::too_many_arguments)]
fn finish(src: &Path, parts: &[PathBuf], v_from: f64, v_to: f64, st: &Stream, ext: &str, out: &Path, tmp: &Path, tx: &Sender<Progress>) -> Result<(), String> {
    let _ = tx.send(Progress::Step("Joining".into()));
    let joined = tmp.join("video.mkv");
    {
        // The concat demuxer chains the pieces' timestamps end to start.
        let list_path = tmp.join("list.txt");
        let list: String = parts.iter().map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\\', "/"))).collect();
        std::fs::write(&list_path, list).map_err(|e| e.to_string())?;
        let mut c = cmd("ffmpeg");
        c.args(["-v", "error", "-y", "-f", "concat", "-safe", "0", "-i"]).arg(&list_path);
        c.args(["-c", "copy"]).arg(&joined);
        run(c)?;
    }

    // Video and audio both start at 0: the video's own start is subtracted,
    // and the audio is cut to the span the video shows.
    let vstart = start_time(&joined)?;
    let subs = clip_subs(src, v_from, v_to, tmp);
    let mut c = cmd("ffmpeg");
    c.args(["-v", "error", "-y", "-itsoffset", &secs(-vstart), "-i"]).arg(&joined);
    c.args(["-ss", &secs(v_from), "-to", &secs(v_to), "-i"]).arg(src);
    c.arg("-i").arg(clip_chapters(src, v_from, v_to, tmp));
    if let Some(p) = &subs {
        c.arg("-i").arg(p);
    }
    // every audio and subtitle track, the chapters and the metadata, as the encodes keep
    // them; audio packets before A (codec pre-roll) would shift every stream: drop them
    c.args(["-map", "0:v:0", "-c", "copy"]).args(track_args(src, ext, 1, subs.as_ref().map(|_| 3), 2)).args(["-bsf:a", "trim=start=0"]);
    if ext == "mp4" || ext == "mov" || ext == "m4v" {
        c.args(["-movflags", "+faststart"]);
        if st.codec == "hevc" {
            c.args(["-tag:v", "hvc1"]);
        }
    }
    c.arg(out);
    run(c)?;
    Ok(())
}

/// The source's chapters cut to `a`..`b` and timed from 0, as an FFMETADATA file. ffmpeg's
/// own copy kept a chapter that ends at A with no length, and a copy with an input seek
/// left the last one ending at its file time (12 s in a 4 s clip).
fn clip_chapters(src: &Path, a: f64, b: f64, tmp: &Path) -> PathBuf {
    let mut c = cmd("ffprobe");
    c.args(["-v", "error", "-show_chapters", "-of", "json"]).arg(src);
    let j: serde_json::Value = run(c).ok().and_then(|o| serde_json::from_str(&o).ok()).unwrap_or_default();
    let esc = |t: &str| t.chars().flat_map(|ch| if matches!(ch, '=' | ';' | '#' | '\\' | '\n') { vec!['\\', ch] } else { vec![ch] }).collect::<String>();
    let mut m = String::from(";FFMETADATA1\n");
    for ch in j["chapters"].as_array().into_iter().flatten() {
        let num = |k: &str| ch[k].as_str().and_then(|v| v.parse::<f64>().ok());
        let (Some(s0), Some(e0)) = (num("start_time"), num("end_time")) else { continue };
        let (s1, e1) = (s0.max(a) - a, e0.min(b) - a);
        // shorter than a millisecond: a chapter that ends at A or starts at B
        if e1 - s1 < 0.001 {
            continue;
        }
        m += &format!("[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\n", (s1 * 1000.0).round(), (e1 * 1000.0).round());
        if let Some(t) = ch["tags"]["title"].as_str() {
            m += &format!("title={}\n", esc(t));
        }
    }
    let p = tmp.join("chapters.txt");
    let _ = std::fs::write(&p, m);
    p
}

/// The source's subtitles from `a` to `b`, timed from 0, in a file of their own. A copy
/// with an input seek keeps their file times (a 5 s clip from 5 s got lines at 1 s and
/// 9 s); the seek on the output side moves them. None: no subtitles, or none in the span.
fn clip_subs(src: &Path, a: f64, b: f64, tmp: &Path) -> Option<PathBuf> {
    if !tracks(src).iter().any(|t| t.kind == 's') {
        return None;
    }
    let p = tmp.join("subs.mkv");
    let mut c = cmd("ffmpeg");
    c.args(["-v", "error", "-y", "-ss", &secs(pre_roll(a)), "-i"]).arg(src);
    c.args(["-ss", &secs(a - pre_roll(a)), "-t", &secs(b - a), "-map", "0:s", "-c", "copy"]).arg(&p);
    run(c).ok()?;
    let mut q = cmd("ffprobe");
    q.args(["-v", "error", "-show_entries", "packet=pts", "-of", "csv=p=0"]).arg(&p);
    run(q).ok().filter(|o| !o.trim().is_empty()).map(|_| p)
}

/// The file's length in seconds (0 when ffprobe cannot tell).
fn file_duration(src: &Path) -> f64 {
    let mut c = cmd("ffprobe");
    c.args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(src);
    run(c).ok().and_then(|o| o.trim().parse().ok()).unwrap_or(0.0)
}

/// The first video frame's presentation time.
fn start_time(p: &Path) -> Result<f64, String> {
    let mut c = cmd("ffprobe");
    c.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=start_time", "-of", "csv=p=0"]).arg(p);
    Ok(run(c)?.trim().parse().unwrap_or(0.0))
}

/// Black bars: run cropdetect at three points and keep the union of the boxes,
/// so one dark scene cannot over-crop. Returns mpv's video-crop "WxH+X+Y".
pub fn detect_bars(src: &Path, pos: f64, dur: f64) -> Result<Option<String>, String> {
    let st = probe(src)?;
    let mut pts = vec![pos, dur * 0.25, dur * 0.5, dur * 0.75];
    pts.retain(|t| *t >= 0.0 && (dur <= 0.0 || *t < dur - 2.0));
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    let mut found = false;
    for t in pts {
        let mut c = cmd("ffmpeg");
        c.args(["-v", "info", "-hide_banner", "-nostats", "-ss", &secs(t), "-i"]).arg(src);
        c.args(["-t", "2", "-an", "-sn", "-vf", "cropdetect=limit=24:round=2:reset=0", "-f", "null", "-"]);
        let out = c.output().map_err(|e| format!("cannot run ffmpeg: {e}"))?;
        let err = String::from_utf8_lossy(&out.stderr);
        if let Some(l) = err.lines().rev().find(|l| l.contains("crop=")) {
            let spec = l.rsplit("crop=").next().unwrap_or("");
            let n: Vec<u32> = spec.split(':').filter_map(|v| v.trim().parse().ok()).collect();
            if n.len() == 4 && n[0] > 0 && n[1] > 0 {
                found = true;
                x0 = x0.min(n[2]);
                y0 = y0.min(n[3]);
                x1 = x1.max(n[2] + n[0]);
                y1 = y1.max(n[3] + n[1]);
            }
        }
    }
    if !found {
        return Ok(None);
    }
    let (w, h) = (x1 - x0, y1 - y0);
    // ignore crops under 1% of the frame: no real bars
    if w as f64 >= st.width as f64 * 0.99 && h as f64 >= st.height as f64 * 0.99 {
        return Ok(None);
    }
    Ok(Some(format!("{w}x{h}+{x0}+{y0}")))
}
