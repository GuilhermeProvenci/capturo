//! Screen recording through FFmpeg's desktop grabber (gdigrab), 24 fps H.264 MP4 by default.

use crate::capture::IRect;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// FFmpeg from the settings, then PATH, then the folder the original program installs it in.
pub fn find_ffmpeg(custom: &str) -> Option<PathBuf> {
    if !custom.trim().is_empty() {
        let p = PathBuf::from(custom.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let p = dir.join("ffmpeg.exe");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Some(local) = dirs::data_local_dir() {
        // winget's links folder (the installer can fetch FFmpeg this way; a program started
        // right after doesn't see the updated PATH yet), then the original program's copy
        for p in [
            local.join("Microsoft").join("WinGet").join("Links").join("ffmpeg.exe"),
            local.join("Learnpulse").join("Screenpresso").join("FFmpeg").join("ffmpeg.exe"),
        ] {
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub struct Recorder {
    child: Child,
    pub path: PathBuf,
    pub started: Instant,
    pub rect: IRect,
}

impl Recorder {
    /// `rect` is in screen coordinates.
    pub fn start(ffmpeg: &Path, rect: IRect, fps: u32, mouse: bool, out: PathBuf) -> Result<Recorder, String> {
        // yuv420p needs even sizes
        let w = (rect.w / 2 * 2).max(2);
        let h = (rect.h / 2 * 2).max(2);
        let mut cmd = Command::new(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "gdigrab"])
            .args(["-framerate", &fps.to_string()])
            .args(["-draw_mouse", if mouse { "1" } else { "0" }])
            .args(["-offset_x", &rect.x.to_string(), "-offset_y", &rect.y.to_string()])
            .args(["-video_size", &format!("{w}x{h}")])
            .args(["-i", "desktop", "-c:v", "libx264", "-preset", "veryfast", "-crf", "23", "-pix_fmt", "yuv420p"])
            .arg(&out)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        quiet(&mut cmd);
        let child = cmd.spawn().map_err(|e| format!("Não foi possível iniciar o FFmpeg: {e}"))?;
        Ok(Recorder { child, path: out, started: Instant::now(), rect: IRect { x: rect.x, y: rect.y, w, h } })
    }

    pub fn elapsed_text(&self) -> String {
        let s = self.started.elapsed().as_secs();
        format!("{:02}:{:02}", s / 60, s % 60)
    }

    /// Asks FFmpeg to finish the file ("q") and waits for it.
    pub fn stop(mut self) -> Result<PathBuf, String> {
        if let Some(stdin) = self.child.stdin.as_mut() {
            let _ = stdin.write_all(b"q");
            let _ = stdin.flush();
        }
        drop(self.child.stdin.take());
        let deadline = Instant::now() + std::time::Duration::from_secs(8);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(50)),
                _ => {
                    let _ = self.child.kill();
                    break;
                }
            }
        }
        if self.path.is_file() {
            Ok(self.path)
        } else {
            Err("A gravação não gerou um arquivo.".into())
        }
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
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
