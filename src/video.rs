//! Screen recording through FFmpeg's desktop grabber (gdigrab), 24 fps H.264 MP4 by default,
//! with the computer's sound and the microphone from audio.rs. A pause ends a piece (FFmpeg
//! cannot pause); at the end the pieces are joined without re-encoding and the sound mixed in.

use crate::audio;
use crate::capture::IRect;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// FFmpeg from the settings, Capturo's own copy (downloaded in the app, ffmpeg_get.rs), then
/// every place it is usually installed in. None when it is nowhere.
pub fn find_ffmpeg(custom: &str) -> Option<PathBuf> {
    ffmpeg_candidates(custom).into_iter().find(|p| p.is_file())
}

fn ffmpeg_candidates(custom: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if !custom.trim().is_empty() {
        v.push(PathBuf::from(custom.trim()));
    }
    v.push(crate::ffmpeg_get::own_path());
    // PATH as this program got it, then as Windows has it now: a Capturo started before FFmpeg
    // was installed (it starts with Windows) still has the old PATH
    let mut paths: Vec<String> = std::env::var("PATH").ok().into_iter().collect();
    paths.extend(registry_paths());
    for path in paths {
        for dir in std::env::split_paths(&path) {
            v.push(dir.join("ffmpeg.exe"));
        }
    }
    if let Some(local) = dirs::data_local_dir() {
        let winget = local.join("Microsoft").join("WinGet");
        // winget's links folder (the installer fetches FFmpeg this way), and its packages
        // folder itself for when the link is missing
        v.push(winget.join("Links").join("ffmpeg.exe"));
        if let Ok(pkgs) = std::fs::read_dir(winget.join("Packages")) {
            for pkg in pkgs.flatten().filter(|e| e.file_name().to_string_lossy().to_ascii_lowercase().contains("ffmpeg")) {
                if let Ok(builds) = std::fs::read_dir(pkg.path()) {
                    for b in builds.flatten() {
                        v.push(b.path().join("bin").join("ffmpeg.exe"));
                    }
                }
            }
        }
        // the original program's copy
        v.push(local.join("Learnpulse").join("Screenpresso").join("FFmpeg").join("ffmpeg.exe"));
    }
    for base in [std::env::var("ProgramFiles").ok(), std::env::var("ProgramFiles(x86)").ok()].into_iter().flatten() {
        v.push(PathBuf::from(&base).join("ffmpeg").join("bin").join("ffmpeg.exe"));
        v.push(PathBuf::from(&base).join("FFmpeg").join("ffmpeg.exe"));
    }
    v.push(PathBuf::from(r"C:\ffmpeg\bin\ffmpeg.exe"));
    v.push(PathBuf::from(r"C:\ffmpeg\ffmpeg.exe"));
    v.push(PathBuf::from(r"C:\ProgramData\chocolatey\bin\ffmpeg.exe"));
    if let Some(home) = dirs::home_dir() {
        v.push(home.join("scoop").join("shims").join("ffmpeg.exe"));
    }
    v
}

/// The user's and the machine's PATH as saved in the registry right now.
fn registry_paths() -> Vec<String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
        let read = |root: HKEY, key: &str| -> Option<String> {
            let key: Vec<u16> = format!("{key}\0").encode_utf16().collect();
            let val: Vec<u16> = "Path\0".encode_utf16().collect();
            let mut buf = vec![0u16; 32 * 1024];
            let mut size = (buf.len() * 2) as u32;
            // without RRF_NOEXPAND a REG_EXPAND_SZ comes back expanded, as a REG_SZ
            let r = unsafe { RegGetValueW(root, key.as_ptr(), val.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as _, &mut size) };
            (r == 0).then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
        };
        [read(HKEY_CURRENT_USER, "Environment"), read(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment")].into_iter().flatten().collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Which sound goes into the recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sound {
    pub system: bool,
    pub mic: bool,
}

/// A piece of the recording between a start (or "continuar") and a pause (or "parar"): its
/// own MP4 from FFmpeg and its own WAV files.
struct Segment {
    child: Child,
    video: PathBuf,
    system: Option<audio::Capture>,
    mic: Option<audio::Capture>,
    started: Instant,
}

/// A finished piece: its files and how many sound frames each WAV got.
struct Piece {
    video: PathBuf,
    system: Option<(PathBuf, u64)>,
    mic: Option<(PathBuf, u64)>,
}

pub struct Recorder {
    ffmpeg: PathBuf,
    fps: u32,
    mouse: bool,
    /// The final MP4.
    pub path: PathBuf,
    pub rect: IRect,
    /// The sound actually being recorded (a source that failed to open is off).
    pub sound: Sound,
    /// Why a sound source could not be recorded, to tell the person.
    pub warning: Option<String>,
    /// Temporary folder with the pieces.
    work: PathBuf,
    current: Option<Segment>,
    pieces: Vec<Piece>,
    /// Time recorded in the finished pieces.
    recorded: Duration,
}

impl Recorder {
    /// `rect` is in screen coordinates.
    pub fn start(ffmpeg: &Path, rect: IRect, fps: u32, mouse: bool, sound: Sound, out: PathBuf) -> Result<Recorder, String> {
        // yuv420p needs even sizes
        let w = (rect.w / 2 * 2).max(2);
        let h = (rect.h / 2 * 2).max(2);
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let work = work_dir(&out, &format!("capturo-gravacao-{}-{stamp}", std::process::id()))?;
        let mut rec = Recorder {
            ffmpeg: ffmpeg.to_path_buf(),
            fps,
            mouse,
            path: out,
            rect: IRect { x: rect.x, y: rect.y, w, h },
            sound,
            warning: None,
            work,
            current: None,
            pieces: Vec::new(),
            recorded: Duration::ZERO,
        };
        rec.begin_segment()?;
        Ok(rec)
    }

    fn begin_segment(&mut self) -> Result<(), String> {
        let n = self.pieces.len();
        // the sound starts first: what it records before FFmpeg's first frame is cut later
        let mut open = |on: &mut bool, source: audio::Source, name: &str| -> Option<audio::Capture> {
            if !*on {
                return None;
            }
            match audio::Capture::start(source, self.work.join(format!("{name}-{n:03}.wav"))) {
                Ok(c) => Some(c),
                Err(e) => {
                    *on = false;
                    self.warning = Some(e);
                    None
                }
            }
        };
        let mut sound = self.sound;
        let system = open(&mut sound.system, audio::Source::System, "sistema");
        let mic = open(&mut sound.mic, audio::Source::Microphone, "microfone");
        self.sound = sound;

        let video = self.work.join(format!("video-{n:03}.mp4"));
        let r = self.rect;
        let mut cmd = Command::new(&self.ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "gdigrab"])
            .args(["-framerate", &self.fps.to_string()])
            .args(["-draw_mouse", if self.mouse { "1" } else { "0" }])
            .args(["-offset_x", &r.x.to_string(), "-offset_y", &r.y.to_string()])
            .args(["-video_size", &format!("{}x{}", r.w, r.h)])
            .args(["-i", "desktop", "-c:v", "libx264", "-preset", "veryfast", "-crf", "23", "-pix_fmt", "yuv420p"])
            // a keyframe every 2 s (x264's default is 10 s): the video editor seeks (and
            // scrubs) from the keyframe before, so this keeps it quick for a slightly bigger file
            .args(["-g", &(self.fps * 2).to_string()])
            .arg(&video)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        quiet(&mut cmd);
        let child = cmd.spawn().map_err(|e| format!("Não foi possível iniciar o FFmpeg: {e}"))?;
        self.current = Some(Segment { child, video, system, mic, started: Instant::now() });
        Ok(())
    }

    /// Finishes the piece being recorded.
    fn end_segment(&mut self) {
        let Some(mut seg) = self.current.take() else { return };
        // "q" makes FFmpeg stop grabbing at once and finish the file; the sound stops at the
        // same moment
        if let Some(stdin) = seg.child.stdin.as_mut() {
            let _ = stdin.write_all(b"q");
            let _ = stdin.flush();
        }
        drop(seg.child.stdin.take());
        let finish = |c: Option<audio::Capture>| c.and_then(|c| {
            let path = c.path.clone();
            c.stop().ok().map(|frames| (path, frames))
        });
        let system = finish(seg.system.take());
        let mic = finish(seg.mic.take());
        self.recorded += seg.started.elapsed();
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            match seg.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
                _ => {
                    let _ = seg.child.kill();
                    break;
                }
            }
        }
        if seg.video.is_file() {
            self.pieces.push(Piece { video: seg.video, system, mic });
        }
    }

    pub fn pause(&mut self) {
        self.end_segment();
    }

    pub fn resume(&mut self) -> Result<(), String> {
        if self.current.is_none() {
            self.begin_segment()?;
        }
        Ok(())
    }

    pub fn is_paused(&self) -> bool {
        self.current.is_none()
    }

    /// Time recorded so far (pauses not counted).
    pub fn elapsed(&self) -> Duration {
        self.recorded + self.current.as_ref().map(|s| s.started.elapsed()).unwrap_or_default()
    }

    pub fn elapsed_text(&self) -> String {
        let s = self.elapsed().as_secs();
        format!("{:02}:{:02}", s / 60, s % 60)
    }

    /// Stops and puts the pieces and the sound together into the final MP4. `grab_ended` runs
    /// as soon as FFmpeg has stopped grabbing the screen (before the slow part).
    pub fn stop(mut self, grab_ended: impl FnOnce()) -> Result<PathBuf, String> {
        self.end_segment();
        grab_ended();
        let result = self.assemble();
        if result.is_ok() {
            let _ = std::fs::remove_dir_all(&self.work);
        }
        result
    }

    fn assemble(&self) -> Result<PathBuf, String> {
        if self.pieces.is_empty() {
            return Err("A gravação não gerou um arquivo.".into());
        }
        let any_sound = self.pieces.iter().any(|p| p.system.is_some() || p.mic.is_some());
        if self.pieces.len() == 1 && !any_sound {
            move_file(&self.pieces[0].video, &self.path)?;
            return Ok(self.path.clone());
        }
        // each piece of sound loses what it recorded before its video began, then the pieces
        // of each source are joined; a single piece goes in as it is, from that point on (no
        // copy of a file that has ~330 MB for 15 minutes)
        let mut joined: Vec<(PathBuf, f64)> = Vec::new();
        for (name, pick) in [("sistema", 0), ("microfone", 1)] {
            let parts: Vec<(PathBuf, u64)> = self
                .pieces
                .iter()
                .filter_map(|p| {
                    let (wav, frames) = if pick == 0 { p.system.clone()? } else { p.mic.clone()? };
                    let video_frames = (duration_secs(&self.ffmpeg, &p.video).unwrap_or(0.0) * audio::RATE as f64) as u64;
                    let skip = if video_frames > 0 { frames.saturating_sub(video_frames) } else { 0 };
                    Some((wav, skip))
                })
                .collect();
            if let [(wav, skip)] = parts.as_slice() {
                joined.push((wav.clone(), *skip as f64 / audio::RATE as f64));
                continue;
            }
            if parts.is_empty() {
                continue;
            }
            let out = self.work.join(format!("{name}.wav"));
            audio::join(&parts, &out).map_err(|e| format!("Não foi possível juntar o som: {e}"))?;
            joined.push((out, 0.0));
        }
        let list = self.work.join("partes.txt");
        let text: String = self.pieces.iter().map(|p| format!("file '{}'\n", p.video.display().to_string().replace('\'', "'\\''"))).collect();
        std::fs::write(&list, text).map_err(|e| format!("Não foi possível juntar o vídeo: {e}"))?;
        let mut cmd = Command::new(&self.ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0", "-i"]).arg(&list);
        for (wav, from) in &joined {
            // seeking in PCM is exact to the sample
            if *from > 0.0 {
                cmd.args(["-ss", &format!("{from:.6}")]);
            }
            cmd.arg("-i").arg(wav);
        }
        cmd.args(["-map", "0:v", "-c:v", "copy"]);
        match joined.len() {
            0 => {}
            1 => {
                cmd.args(["-filter_complex", "[1:a]apad[a]", "-map", "[a]", "-c:a", "aac", "-b:a", "192k", "-shortest"]);
            }
            _ => {
                // amix halves each input; volume=2 brings them back
                cmd.args(["-filter_complex", "[1:a][2:a]amix=inputs=2:duration=longest:dropout_transition=0,volume=2,apad[a]", "-map", "[a]", "-c:a", "aac", "-b:a", "192k", "-shortest"]);
            }
        }
        cmd.args(["-movflags", "+faststart"]).arg(&self.path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        quiet(&mut cmd);
        let out = cmd.output().map_err(|e| format!("Não foi possível rodar o FFmpeg: {e}"))?;
        if !out.status.success() || !self.path.is_file() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("Não foi possível montar o vídeo (as partes ficaram em {}): {}", self.work.display(), err.lines().last().unwrap_or("")));
        }
        Ok(self.path.clone())
    }

    /// FFmpeg is still recording (or the recording is paused).
    pub fn is_running(&mut self) -> bool {
        match &mut self.current {
            Some(s) => matches!(s.child.try_wait(), Ok(None)),
            None => true,
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if let Some(s) = &mut self.current {
            let _ = s.child.kill();
        }
    }
}

/// Renames, or copies when the folders are on different drives.
fn move_file(from: &Path, to: &Path) -> Result<(), String> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to).map_err(|e| format!("Não foi possível salvar o vídeo: {e}"))?;
    let _ = std::fs::remove_file(from);
    Ok(())
}

/// The folder for a recording's pieces: hidden next to the final file (the pieces become it
/// with a rename, not a copy between drives, and a long recording does not fill the system
/// drive's %TEMP%), else in %TEMP%.
fn work_dir(out: &Path, name: &str) -> Result<PathBuf, String> {
    if let Some(dir) = out.parent().map(|p| p.join(format!(".{name}"))) {
        if std::fs::create_dir_all(&dir).is_ok() {
            #[cfg(windows)]
            {
                let _ = quiet(Command::new("attrib").arg("+h").arg(&dir)).status();
            }
            return Ok(dir);
        }
    }
    let dir = std::env::temp_dir().join(name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Não foi possível criar a pasta temporária: {e}"))?;
    Ok(dir)
}

/// Length of a media file in seconds, read from what `ffmpeg -i` prints.
pub fn duration_secs(ffmpeg: &Path, file: &Path) -> Option<f64> {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-i"]).arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    quiet(&mut cmd);
    let out = cmd.output().ok()?;
    parse_duration(&String::from_utf8_lossy(&out.stderr))
}

pub fn parse_duration(text: &str) -> Option<f64> {
    let at = text.find("Duration: ")? + "Duration: ".len();
    let hms = text[at..].split(',').next()?.trim();
    let mut parts = hms.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let s: f64 = parts.next()?.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}

/// First frame of a video as a PNG for the gallery.
pub fn make_thumbnail(ffmpeg: &Path, video: &Path, out_png: &Path) {
    if let Some(dir) = out_png.parent() {
        let _ = std::fs::create_dir_all(dir);
        #[cfg(windows)]
        {
            // hide the thumbnail folder
            let _ = quiet(Command::new("attrib").arg("+h").arg(dir)).status();
        }
    }
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf", "scale=400:-2"])
        .arg(out_png)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    quiet(&mut cmd);
    let _ = cmd.status();
}

#[cfg(test)]
mod tests {
    #[test]
    fn duration_from_ffmpeg_text() {
        let text = "Input #0, mov,mp4 from 'a.mp4':\n  Duration: 00:01:03.58, start: 0.000000, bitrate: 216 kb/s\n";
        assert_eq!(super::parse_duration(text), Some(63.58));
        assert_eq!(super::parse_duration("nothing"), None);
    }

    /// One piece with the computer's sound: the WAV goes in as it is, from where the video began
    /// (no copy), and the result has both, as long as the video.
    #[test]
    fn puts_one_piece_and_its_sound_together() {
        use std::process::Command;
        let Some(ff) = super::find_ffmpeg("") else {
            eprintln!("FFmpeg não encontrado: teste pulado");
            return;
        };
        let dir = std::env::temp_dir().join(format!("capturo-montar-{}", std::process::id()));
        let out = dir.join("final.mp4");
        let _ = std::fs::create_dir_all(&dir);
        let work = super::work_dir(&out, "pecas").unwrap();
        assert_eq!(work, dir.join(".pecas"), "as peças ficam ao lado do arquivo final");
        let video = work.join("video-000.mp4");
        let made = Command::new(&ff).args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=160x120:r=24:d=2", "-c:v", "libx264", "-pix_fmt", "yuv420p"]).arg(&video).status().unwrap();
        assert!(made.success());
        // 0.5 s of sound before the video began, then 2 s
        let wav = work.join("sistema-000.wav");
        let mut w = crate::audio::WavWriter::create(&wav).unwrap();
        w.silence(crate::audio::RATE as u64 * 5 / 2).unwrap();
        let frames = w.finish().unwrap();
        let rec = super::Recorder {
            ffmpeg: ff.clone(),
            fps: 24,
            mouse: false,
            path: out.clone(),
            rect: crate::capture::IRect { x: 0, y: 0, w: 160, h: 120 },
            sound: super::Sound { system: true, mic: false },
            warning: None,
            work: work.clone(),
            current: None,
            pieces: vec![super::Piece { video, system: Some((wav, frames)), mic: None }],
            recorded: std::time::Duration::ZERO,
        };
        assert_eq!(rec.stop(|| ()).unwrap(), out);
        let text = String::from_utf8_lossy(&Command::new(&ff).args(["-hide_banner", "-i"]).arg(&out).output().unwrap().stderr).to_string();
        let d = super::parse_duration(&text).unwrap();
        assert!((d - 2.0).abs() < 0.1, "duração {d}: {text}");
        assert!(text.contains("Audio: aac"), "{text}");
        assert!(!work.exists(), "a pasta das peças some no fim");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_from_the_registry() {
        // the machine's PATH always has the Windows folder, with %SystemRoot% expanded
        let paths = super::registry_paths().join(";").to_ascii_lowercase();
        assert!(paths.contains("\\windows\\system32"), "{paths}");
        assert!(!paths.contains("%systemroot%"), "{paths}");
    }
}
