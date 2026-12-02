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
    /// The whole range re-encoded to H.264 or H.265 at the source's own bitrate.
    H264,
    H265,
}

impl Mode {
    pub fn target(self) -> Option<&'static str> {
        match self {
            Mode::H264 => Some("h264"),
            Mode::H265 => Some("hevc"),
            _ => None,
        }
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

/// Container for a clip: the source's, but WebM holds neither H.264 nor H.265.
pub fn clip_container(src: &Path, mode: Mode) -> String {
    let e = container(src);
    if mode.target().is_some() && e == "webm" { "mp4".into() } else { e }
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

/// Encoders for `codec` (h264 | hevc) at `bps`, graphics card first. The pixel format,
/// colour tags and frame timing stay the source's.
fn target_encoders(s: &Stream, codec: &str, bps: u64) -> Vec<Vec<String>> {
    let pf = s.pix_fmt.as_str();
    let ten = pf.contains("10");
    let p420 = pf.starts_with("yuv420p") || pf == "nv12" || pf == "p010le";
    let (b, max, buf) = (bps.to_string(), (bps * 3 / 2).to_string(), (bps * 2).to_string());
    let rate = |v: &mut Vec<String>| v.extend(["-b:v".into(), b.clone(), "-maxrate".into(), max.clone(), "-bufsize".into(), buf.clone()]);
    let mut out: Vec<Vec<String>> = Vec::new();
    let hw_ok = std::env::var_os("ARKVID_NO_HW").is_none() && p420 && !pf.contains("12") && !(codec == "h264" && ten);
    if hw_ok {
        let pix = if ten { "p010le" } else { "nv12" };
        let only = std::env::var("ARKVID_HW").ok();
        let list: Vec<(String, Vec<&str>)> = ["nvenc", "qsv", "amf", "mf"].iter().map(|k| {
            let name = format!("{}_{k}", if codec == "h264" { "h264" } else { "hevc" });
            let extra: Vec<&str> = match *k {
                "nvenc" => vec!["-preset", "p7", "-tune", "hq", "-rc", "vbr", "-multipass", "fullres"],
                "qsv" => vec!["-preset", "veryslow"],
                "amf" => vec!["-quality", "quality", "-rc", "vbr_peak"],
                _ => vec!["-hw_encoding", "1", "-rate_control", "pc_vbr"],
            };
            (name, extra)
        }).collect();
        for (name, extra) in list {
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
    if codec == "h264" {
        v.extend(["-c:v", "libx264", "-preset", "slow"].map(String::from));
        let prof = if pf.contains("444") { "high444" } else if pf.contains("422") { "high422" } else if ten { "high10" } else { "high" };
        v.extend(["-profile:v".into(), prof.into()]);
    } else {
        v.extend(["-c:v", "libx265", "-preset", "slow", "-x265-params", "log-level=error"].map(String::from));
    }
    rate(&mut v);
    if !pf.is_empty() {
        v.extend(["-pix_fmt".into(), pf.into()]);
    }
    color_args(s, &mut v);
    out.push(v);
    out
}

#[derive(Debug)]
pub enum Progress {
    Step(String),
    Done(PathBuf),
    Failed(String),
}

fn stamp(t: f64) -> String {
    let s = t.max(0.0);
    format!("{:02}-{:02}-{:02}", (s / 3600.0) as u64, (s / 60.0) as u64 % 60, s as u64 % 60)
}

/// Where the clip goes: beside the source, or Videos when that folder is read-only.
pub fn out_path(src: &Path, a: f64, b: f64, scale: u8, ext: &str) -> PathBuf {
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "clip".into());
    let tag = if scale == 100 { String::new() } else { format!(" {scale}%") };
    let name = format!("{stem} [{} to {}]{tag}.{ext}", stamp(a), stamp(b));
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
/// Sync, AMD AMF, then Windows' Media Foundation for any other card), at near-lossless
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
            ]
        }
        "hevc" => {
            let prof = if ten { "main10" } else { "main" };
            vec![
                ("hevc_nvenc", vec!["-preset", "p7", "-tune", "hq", "-rc", "vbr", "-cq", "18", "-b:v", "0", "-profile:v", prof]),
                ("hevc_qsv", vec!["-preset", "veryslow", "-global_quality", "18", "-profile:v", prof]),
                ("hevc_amf", vec!["-quality", "quality", "-rc", "cqp", "-qp_i", "18", "-qp_p", "18"]),
                ("hevc_mf", vec!["-hw_encoding", "1", "-rate_control", "quality", "-quality", "95"]),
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
fn run_with(encs: &mut Vec<Vec<String>>, make: impl Fn(&[String]) -> std::process::Command) -> Result<(), String> {
    let mut last = String::from("no encoder for this video");
    for i in 0..encs.len() {
        match run(make(&encs[i])) {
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
pub fn export(src: PathBuf, a: f64, b: f64, mode: Mode, scale: u8, to: Option<PathBuf>, fx: Option<Effects>, tx: Sender<Progress>) {
    let r = export_inner(&src, a, b, mode, scale, to, fx, &tx);
    let _ = tx.send(match r {
        Ok(p) => Progress::Done(p),
        Err(e) => Progress::Failed(e),
    });
}

#[allow(clippy::too_many_arguments)]
fn export_inner(src: &Path, a: f64, b: f64, mode: Mode, scale: u8, to: Option<PathBuf>, fx: Option<Effects>, tx: &Sender<Progress>) -> Result<PathBuf, String> {
    if b <= a {
        return Err("B must come after A".into());
    }
    let ext = clip_container(src, mode);
    let out = to.unwrap_or_else(|| out_path(src, a, b, scale, &ext));
    let st = probe(src)?;

    // a new codec, or the on-screen effects: the whole range is encoded
    if mode.target().is_some() || fx.is_some() {
        let codec = mode.target().unwrap_or(st.codec.as_str()).to_string();
        let what = match mode.target() { Some("h264") => "H.264", Some(_) => "H.265", None => "the source format" };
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
            let bps = range_bitrate(src, a, b).unwrap_or(8_000_000);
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
        let n = packets(src, a - 1.0, b + 1.0)?.iter().filter(|p| p.pts >= a - 1e-4 && p.pts < b - 1e-4).count().max(1);
        let mp4 = matches!(ext.as_str(), "mp4" | "mov" | "m4v");
        let vf = chain.join(",");
        crate::log(&format!("export filter: {vf}"));
        let r = run_with(&mut encs, |e| {
            let mut c = cmd("ffmpeg");
            c.current_dir(&tmp);
            c.args(["-v", "error", "-y", "-ss", &secs(a), "-to", &secs(b), "-i"]).arg(src);
            c.args(["-frames:v", &n.to_string(), "-fps_mode", "passthrough"]);
            c.args(["-map", "0:v:0", "-map", "0:a?"]);
            if !vf.is_empty() {
                c.args(["-vf", &vf]);
            }
            c.args(strip(e));
            if mp4 && codec == "hevc" {
                c.args(["-tag:v", "hvc1"]);
            }
            c.args(["-c:a", "copy"]).arg(&out);
            c
        });
        let _ = std::fs::remove_dir_all(&tmp);
        if r.is_err() {
            let _ = std::fs::remove_file(&out);
        }
        r?;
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
        run_with(&mut encs, |e| {
            let mut c = cmd("ffmpeg");
            c.args(["-v", "error", "-y", "-ss", &secs(a), "-to", &secs(b), "-i"]).arg(src);
            c.args(["-frames:v", &n.to_string(), "-fps_mode", "passthrough"]);
            c.args(["-map", "0:v:0", "-map", "0:a?", "-vf", &vf]);
            c.args(strip(e));
            c.args(["-c:a", "copy"]).arg(&out);
            c
        })?;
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
        Mode::Lossless | Mode::H264 | Mode::H265 => {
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
        })?;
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
                Mode::Lossless | Mode::H264 | Mode::H265 => (v_from, v_to) = (k1, tail_from),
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
    let mut c = cmd("ffmpeg");
    c.args(["-v", "error", "-y", "-itsoffset", &secs(-vstart), "-i"]).arg(&joined);
    c.args(["-ss", &secs(v_from), "-to", &secs(v_to), "-i"]).arg(src);
    // audio packets before A (codec pre-roll) would shift every stream: drop them
    c.args(["-map", "0:v:0", "-map", "1:a?", "-c", "copy", "-bsf:a", "trim=start=0"]);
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
