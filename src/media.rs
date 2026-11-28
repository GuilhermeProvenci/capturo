//! FFmpeg as the video editor's engine: a video's details, its frames (for the player and the
//! timeline) and its sound, and the edited result written as MP4 or GIF.
//!
//! Frames come out of FFmpeg as raw RGBA and are read straight into egui's pixel buffers on a
//! background thread (Color32 is four plain bytes), so the UI thread only hands finished images
//! to the GPU. Everything that builds FFmpeg's arguments is plain code with unit tests.

use egui::{Color32, ColorImage};
use std::io::{BufRead, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{sync_channel, Receiver};
use std::sync::Arc;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn ffmpeg(ff: &Path) -> Command {
    let mut c = Command::new(ff);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    c.stdin(Stdio::null());
    c
}

// ---------------------------------------------------------------- details

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
}

/// Reads the details from what `ffmpeg -i` prints (FFmpeg alone, no ffprobe: the copy Capturo
/// downloads has only ffmpeg.exe).
pub fn probe(ff: &Path, file: &Path) -> Result<Info, String> {
    let mut c = Command::new(ff);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    let out = c.args(["-hide_banner", "-i"]).arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output().map_err(|e| format!("não foi possível rodar o FFmpeg: {e}"))?;
    parse_info(&String::from_utf8_lossy(&out.stderr)).ok_or_else(|| "o arquivo não parece um vídeo".into())
}

fn parse_info(text: &str) -> Option<Info> {
    let duration = crate::video::parse_duration(text)?;
    let video = text.lines().find(|l| l.contains("Stream #") && l.contains("Video:"))?;
    let after = &video[video.find("Video:")? + 6..];
    // "640x480" (not the codec tag "0x31637661": its width would be 0)
    let (width, height) = after.split(", ").filter_map(|part| {
        let tok = part.split_whitespace().next()?;
        let (w, h) = tok.split_once('x')?;
        let (w, h) = (w.parse::<u32>().ok()?, h.parse::<u32>().ok()?);
        (w > 0 && h > 0).then_some((w, h))
    }).next()?;
    let rate = |unit: &str| after.split(", ").find_map(|p| p.strip_suffix(unit).and_then(|n| n.trim().parse::<f64>().ok()));
    let fps = rate(" fps").or_else(|| rate(" tbr")).filter(|f| *f > 0.0).unwrap_or(30.0);
    let has_audio = text.lines().any(|l| l.contains("Stream #") && l.contains("Audio:"));
    Some(Info { duration, width, height, fps, has_audio })
}

/// Size of the frames shown in the editor: the video fitted in `max` (never enlarged), with
/// even sides.
pub fn preview_size(info: &Info, max: [u32; 2]) -> [usize; 2] {
    let k = (max[0] as f64 / info.width as f64).min(max[1] as f64 / info.height as f64).min(1.0);
    let even = |v: f64| ((v.round() as usize) / 2 * 2).max(2);
    [even(info.width as f64 * k), even(info.height as f64 * k)]
}

/// The frame rate the player decodes at: the video's own, rounded, at most 60.
pub fn player_fps(info: &Info) -> f64 {
    info.fps.round().clamp(1.0, 60.0)
}

// ---------------------------------------------------------------- frames

pub struct Frame {
    /// Position in the video, seconds.
    pub t: f64,
    pub image: ColorImage,
}

/// Reads `size` RGBA frames from FFmpeg's output into Color32 buffers (no conversion: the
/// bytes land in the buffer egui uploads). None at the end of the stream.
fn read_frame(out: &mut impl Read, size: [usize; 2]) -> Option<ColorImage> {
    // all-zero pixels: the allocator hands out zeroed memory without filling it (BLACK, with
    // its alpha of 255, would be written over the whole frame first)
    let mut pixels = vec![Color32::TRANSPARENT; size[0] * size[1]];
    out.read_exact(bytemuck::cast_slice_mut(&mut pixels)).ok()?;
    Some(ColorImage::new(size, pixels))
}

fn raw_args(c: &mut Command, size: [usize; 2], extra_vf: &str) {
    let vf = format!("{extra_vf}scale={}:{}:flags=bilinear", size[0], size[1]);
    c.args(["-an", "-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgba", "-"]);
}

/// Frames from `start` on, decoded ahead on a thread (a few at most, so memory stays small).
/// Dropping it stops FFmpeg.
pub struct FrameStream {
    pub rx: Receiver<Frame>,
    child: Child,
}

impl FrameStream {
    pub fn start(ff: &Path, file: &Path, start: f64, size: [usize; 2], fps: f64, ctx: &egui::Context) -> Result<FrameStream, String> {
        let mut c = ffmpeg(ff);
        c.args(["-ss", &format!("{start:.3}"), "-i"]).arg(file);
        // a constant frame rate: frame n is at start + n / fps
        raw_args(&mut c, size, &format!("fps={fps},"));
        let mut child = c.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("não foi possível rodar o FFmpeg: {e}"))?;
        let mut out = child.stdout.take().expect("stdout");
        // ~4 frames ahead: enough to ride over a slow moment of the decoder
        let (tx, rx) = sync_channel::<Frame>(4);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut n = 0u64;
            while let Some(image) = read_frame(&mut out, size) {
                if tx.send(Frame { t: start + n as f64 / fps, image }).is_err() {
                    break;
                }
                // only the first frame wakes the UI: after that the player schedules its own
                // repaint for when the next frame is due (one repaint per frame, not two)
                if n == 0 {
                    ctx.request_repaint();
                }
                n += 1;
            }
        });
        Ok(FrameStream { rx, child })
    }
}

impl Drop for FrameStream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One frame at `t` (exact: FFmpeg decodes from the keyframe before it).
pub fn frame_at(ff: &Path, file: &Path, t: f64, size: [usize; 2]) -> Option<ColorImage> {
    let mut c = ffmpeg(ff);
    c.args(["-ss", &format!("{t:.3}"), "-i"]).arg(file).args(["-frames:v", "1"]);
    raw_args(&mut c, size, "");
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let img = read_frame(child.stdout.as_mut()?, size);
    let _ = child.wait();
    img
}

/// `n` small pictures spread over the video, for the timeline (one FFmpeg run for all).
pub fn thumbnails(ff: &Path, file: &Path, info: &Info, n: usize, height: u32) -> Vec<ColorImage> {
    let w = ((height as f64 * info.width as f64 / info.height as f64).round() as usize / 2 * 2).max(2);
    let size = [w, height as usize];
    let mut c = ffmpeg(ff);
    c.arg("-i").arg(file).args(["-frames:v", &n.to_string()]);
    raw_args(&mut c, size, &format!("fps={:.6},", n as f64 / info.duration.max(0.1)));
    let Ok(mut child) = c.stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return Vec::new() };
    let mut out = child.stdout.take().expect("stdout");
    let mut v = Vec::with_capacity(n);
    while v.len() < n {
        match read_frame(&mut out, size) {
            Some(img) => v.push(img),
            None => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    v
}

/// The sound from `start` on, as f32 stereo 48 kHz on FFmpeg's stdout (for audio::Playback).
pub fn sound_from(ff: &Path, file: &Path, start: f64) -> Result<Child, String> {
    let mut c = ffmpeg(ff);
    c.args(["-ss", &format!("{start:.3}"), "-i"])
        .arg(file)
        .args(["-vn", "-f", "f32le", "-ar", &crate::audio::RATE.to_string(), "-ac", &crate::audio::CHANNELS.to_string(), "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("não foi possível rodar o FFmpeg: {e}"))
}

// ---------------------------------------------------------------- editing

/// The parts of the video kept: from `start` to `end`, without the `removed` stretches.
/// Pieces shorter than a frame or two are dropped.
pub fn keep_ranges(start: f64, end: f64, removed: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut cuts: Vec<(f64, f64)> = removed.iter().map(|&(a, b)| (a.min(b), a.max(b))).collect();
    cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut keep = Vec::new();
    let mut at = start;
    for (a, b) in cuts {
        if b <= at {
            continue;
        }
        if a > at {
            keep.push((at, a.min(end)));
        }
        at = at.max(b);
        if at >= end {
            break;
        }
    }
    if at < end {
        keep.push((at, end));
    }
    keep.retain(|(a, b)| b - a >= 0.05);
    keep
}

pub fn kept_duration(keep: &[(f64, f64)]) -> f64 {
    keep.iter().map(|(a, b)| b - a).sum()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Quality {
    High,
    Medium,
    Small,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::High, Quality::Medium, Quality::Small];

    pub fn label(self) -> &'static str {
        match self {
            Quality::High => "Alta",
            Quality::Medium => "Média",
            Quality::Small => "Pequena",
        }
    }

    /// x264's CRF: lower is better and bigger (each +6 about halves the size).
    pub fn crf(self) -> u8 {
        match self {
            Quality::High => 18,
            Quality::Medium => 23,
            Quality::Small => 28,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    Mp4 {
        quality: Quality,
        /// Height in pixels (None keeps the size).
        height: Option<u32>,
        /// None keeps the frame rate.
        fps: Option<u32>,
        audio: bool,
    },
    Gif {
        /// Width in pixels (None keeps the size).
        width: Option<u32>,
        fps: u32,
        looped: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    /// Kept parts, in the video's time (see keep_ranges); at least one.
    pub keep: Vec<(f64, f64)>,
    /// Area kept (x, y, w, h in the video's pixels).
    pub crop: Option<[u32; 4]>,
}

/// FFmpeg's arguments to write `edit` of `input` into `output`, with progress on stdout.
pub fn export_args(edit: &Edit, out: &Output, info: &Info, input: &Path, output: &Path) -> Vec<String> {
    let s = |v: &str| v.to_string();
    let mut a: Vec<String> = vec![s("-hide_banner"), s("-loglevel"), s("error"), s("-nostdin"), s("-y")];
    // seek the input to the first kept moment (fast, and exact since FFmpeg decodes from the
    // keyframe before); the trims below count from there
    let base = edit.keep.first().map(|k| k.0).unwrap_or(0.0);
    a.extend([s("-ss"), format!("{base:.3}"), s("-i"), input.display().to_string()]);
    let audio = matches!(out, Output::Mp4 { audio: true, .. }) && info.has_audio;

    let mut graph = String::new();
    let n = edit.keep.len().max(1);
    for (i, (from, to)) in edit.keep.iter().enumerate() {
        let (from, to) = (from - base, to - base);
        graph.push_str(&format!("[0:v]trim=start={from:.3}:end={to:.3},setpts=PTS-STARTPTS[v{i}];"));
        if audio {
            graph.push_str(&format!("[0:a]atrim=start={from:.3}:end={to:.3},asetpts=PTS-STARTPTS[a{i}];"));
        }
    }
    for i in 0..n {
        graph.push_str(&format!("[v{i}]"));
        if audio {
            graph.push_str(&format!("[a{i}]"));
        }
    }
    graph.push_str(&format!("concat=n={n}:v=1:a={}[vc]", audio as u8));
    if audio {
        graph.push_str("[ac]");
    }
    // after the cuts: the area, the size, the frame rate
    let mut post: Vec<String> = Vec::new();
    if let Some([x, y, w, h]) = edit.crop {
        // even sides and corner for 4:2:0 video
        post.push(format!("crop={}:{}:{}:{}", w / 2 * 2, h / 2 * 2, x / 2 * 2, y / 2 * 2));
    }
    match out {
        Output::Mp4 { height, fps, .. } => {
            if let Some(h) = height {
                post.push(format!("scale=-2:{h}:flags=lanczos"));
            }
            if let Some(f) = fps {
                post.push(format!("fps={f}"));
            }
        }
        Output::Gif { width, fps, .. } => {
            post.push(format!("fps={fps}"));
            if let Some(w) = width {
                post.push(format!("scale={w}:-1:flags=lanczos"));
            }
        }
    }
    let chain = if post.is_empty() { s("null") } else { post.join(",") };
    match out {
        Output::Mp4 { quality, .. } => {
            graph.push_str(&format!(";[vc]{chain}[vout]"));
            a.extend([s("-filter_complex"), graph, s("-map"), s("[vout]")]);
            if audio {
                a.extend([s("-map"), s("[ac]"), s("-c:a"), s("aac"), s("-b:a"), s("160k")]);
            }
            a.extend([s("-c:v"), s("libx264"), s("-preset"), s("fast"), s("-crf"), quality.crf().to_string(), s("-pix_fmt"), s("yuv420p"), s("-movflags"), s("+faststart")]);
        }
        Output::Gif { looped, .. } => {
            // two passes in one: a palette made for this clip, then the frames mapped onto it
            // (only the changed rectangle is redrawn: screen recordings change little)
            graph.push_str(&format!(";[vc]{chain},split[g1][g2];[g1]palettegen=stats_mode=diff[pal];[g2][pal]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle[vout]"));
            a.extend([s("-filter_complex"), graph, s("-map"), s("[vout]"), s("-loop"), s(if *looped { "0" } else { "-1" })]);
        }
    }
    a.extend([s("-progress"), s("pipe:1"), s("-nostats"), output.display().to_string()]);
    a
}

/// A rough size of the result, in bytes, from the original file's bitrate (MP4) or from the
/// pixels per second (GIF). Shown as "≈".
pub fn estimate_bytes(edit: &Edit, out: &Output, info: &Info, file_bytes: u64) -> u64 {
    let dur = kept_duration(&edit.keep).max(0.0);
    let (src_w, src_h) = edit.crop.map(|c| (c[2] as f64, c[3] as f64)).unwrap_or((info.width as f64, info.height as f64));
    match out {
        Output::Mp4 { quality, height, fps, audio } => {
            let src_rate = file_bytes as f64 / info.duration.max(0.1);
            let area = (src_w * src_h) / (info.width as f64 * info.height as f64);
            let scale = height.map(|h| (h as f64 / src_h).powi(2).min(1.0)).unwrap_or(1.0);
            let fps_k = fps.map(|f| (f as f64 / info.fps).min(1.0).powf(0.7)).unwrap_or(1.0);
            // recordings are made at CRF 23
            let crf_k = 2f64.powf((23.0 - quality.crf() as f64) / 6.0);
            let audio_rate = if *audio && info.has_audio { 20_000.0 } else { 0.0 };
            ((src_rate * area * scale * fps_k * crf_k + audio_rate) * dur) as u64
        }
        Output::Gif { width, fps, .. } => {
            let w = width.map(|w| (w as f64).min(src_w)).unwrap_or(src_w);
            let h = src_h * w / src_w;
            // screen recordings with the changed-rectangle mode: ~0.06 bytes per pixel per frame
            (w * h * *fps as f64 * dur * 0.06) as u64
        }
    }
}

/// Runs an export built by export_args. `progress` gets thousandths of `total` seconds;
/// `cancel` stops it (the unfinished file is removed).
pub fn run_export(ff: &Path, args: &[String], output: &Path, total: f64, progress: &AtomicU32, cancel: &AtomicBool) -> Result<(), String> {
    let mut c = Command::new(ff);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("não foi possível rodar o FFmpeg: {e}"))?;
    // stderr on its own thread: a full pipe would stall FFmpeg
    let mut err = child.stderr.take().expect("stderr");
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let out = std::io::BufReader::new(child.stdout.take().expect("stdout"));
    for line in out.lines().map_while(Result::ok) {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            break;
        }
        if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
            let k = (us / 1e6 / total.max(0.01)).clamp(0.0, 1.0);
            progress.store((k * 1000.0) as u32, Ordering::Relaxed);
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let err = err_thread.join().unwrap_or_default();
    if cancel.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(output);
        return Err("cancelado".into());
    }
    if !status.success() || !output.is_file() {
        let _ = std::fs::remove_file(output);
        return Err(err.lines().last().unwrap_or("o FFmpeg parou com erro").to_string());
    }
    progress.store(1000, Ordering::Relaxed);
    Ok(())
}

/// A shared progress (thousandths) and cancel switch for an export on another thread.
#[derive(Default)]
pub struct Job {
    pub progress: AtomicU32,
    pub cancel: AtomicBool,
}

pub type JobHandle = Arc<Job>;

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'a.mp4':\n  Duration: 00:00:12.50, start: 0.000000, bitrate: 216 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(progressive), 1280x720 [SAR 1:1 DAR 16:9], 205 kb/s, 23.16 fps, 24 tbr, 12288 tbn (default)\n  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 2 kb/s (default)\n";

    #[test]
    fn reads_the_details() {
        let i = parse_info(SAMPLE).unwrap();
        assert_eq!((i.width, i.height), (1280, 720));
        assert!((i.duration - 12.5).abs() < 1e-9);
        assert!((i.fps - 23.16).abs() < 1e-9);
        assert!(i.has_audio);
        let no_audio = SAMPLE.lines().filter(|l| !l.contains("Audio:")).collect::<Vec<_>>().join("\n");
        assert!(!parse_info(&no_audio).unwrap().has_audio);
        assert!(parse_info("garbage").is_none());
    }

    #[test]
    fn fits_the_preview() {
        let i = parse_info(SAMPLE).unwrap();
        assert_eq!(preview_size(&i, [640, 640]), [640, 360]);
        assert_eq!(preview_size(&i, [4000, 4000]), [1280, 720]);
    }

    #[test]
    fn keeps_what_is_not_removed() {
        assert_eq!(keep_ranges(0.0, 10.0, &[]), vec![(0.0, 10.0)]);
        assert_eq!(keep_ranges(1.0, 9.0, &[(3.0, 4.0)]), vec![(1.0, 3.0), (4.0, 9.0)]);
        // overlapping and out-of-order cuts, one past the end
        assert_eq!(keep_ranges(0.0, 10.0, &[(6.0, 12.0), (2.0, 3.0), (2.5, 4.0)]), vec![(0.0, 2.0), (4.0, 6.0)]);
        assert!(keep_ranges(0.0, 1.0, &[(0.0, 1.0)]).is_empty());
    }

    #[test]
    fn export_graph_for_mp4_and_gif() {
        let i = parse_info(SAMPLE).unwrap();
        let edit = Edit { keep: vec![(2.0, 5.0), (7.0, 9.0)], crop: Some([101, 51, 641, 361]) };
        let mp4 = Output::Mp4 { quality: Quality::High, height: Some(480), fps: None, audio: true };
        let a = export_args(&edit, &mp4, &i, Path::new("in.mp4"), Path::new("out.mp4"));
        let j = a.join(" ");
        assert!(j.contains("-ss 2.000 -i in.mp4"), "{j}");
        assert!(j.contains("[0:v]trim=start=0.000:end=3.000"), "{j}");
        assert!(j.contains("[0:a]atrim=start=5.000:end=7.000"), "{j}");
        assert!(j.contains("concat=n=2:v=1:a=1[vc][ac]"), "{j}");
        assert!(j.contains("crop=640:360:100:50,scale=-2:480"), "{j}");
        assert!(j.contains("-crf 18"), "{j}");
        assert!(j.ends_with("-progress pipe:1 -nostats out.mp4"), "{j}");
        let gif = Output::Gif { width: Some(480), fps: 12, looped: true };
        let g = export_args(&Edit { keep: vec![(0.0, 4.0)], crop: None }, &gif, &i, Path::new("in.mp4"), Path::new("out.gif")).join(" ");
        assert!(g.contains("concat=n=1:v=1:a=0[vc];[vc]fps=12,scale=480:-1"), "{g}");
        assert!(g.contains("palettegen") && g.contains("-loop 0"), "{g}");
        assert!(!g.contains("[0:a]"), "{g}");
    }

    #[test]
    fn estimates_grow_with_quality() {
        let i = parse_info(SAMPLE).unwrap();
        let edit = Edit { keep: vec![(0.0, 10.0)], crop: None };
        let est = |q| estimate_bytes(&edit, &Output::Mp4 { quality: q, height: None, fps: None, audio: false }, &i, 1_000_000);
        assert!(est(Quality::High) > est(Quality::Medium) && est(Quality::Medium) > est(Quality::Small));
        // medium keeps about the original rate: 10 of 12.5 s of a 1 MB file
        assert!((est(Quality::Medium) as f64 - 800_000.0).abs() < 1_000.0);
    }
}
