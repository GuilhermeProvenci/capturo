//! Downloads FFmpeg from inside Capturo, for when it is not on the computer: the "essentials"
//! build from gyan.dev (the one winget installs), checked against the SHA-256 published next
//! to it. Only ffmpeg.exe is kept, in %LOCALAPPDATA%\Capturo\ffmpeg (removed by the
//! uninstaller). Nothing is downloaded unless the person asks.
//!
//! Like the updater, it uses Windows' own curl.exe, tar.exe (opens .zip files) and certutil.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

const URL: &str = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// About what the download is, to tell the person before it starts.
pub const SIZE_TEXT: &str = "cerca de 120 MB";

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    /// Bytes so far and in all (0 when not known yet).
    Downloading(u64, u64),
    Unpacking,
    Done(PathBuf),
    Failed(String),
}

static STATE: Mutex<State> = Mutex::new(State::Idle);

pub fn state() -> State {
    STATE.lock().unwrap().clone()
}

fn set(s: State, ctx: &egui::Context) {
    *STATE.lock().unwrap() = s;
    ctx.request_repaint();
}

pub fn busy() -> bool {
    matches!(state(), State::Downloading(..) | State::Unpacking)
}

/// Where the downloaded ffmpeg.exe lives (inside the test profile, for tests).
pub fn own_path() -> PathBuf {
    let base = match crate::settings::profile() {
        Some(p) => p,
        None => dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("Capturo"),
    };
    base.join("ffmpeg").join("ffmpeg.exe")
}

/// Developer check (`--get-ffmpeg`): downloads as the button would and says how it went.
pub fn download_blocking() -> Result<PathBuf, String> {
    let ctx = egui::Context::default();
    start(&ctx);
    let mut printed = u64::MAX;
    loop {
        match state() {
            State::Done(p) => return Ok(p),
            State::Failed(e) => return Err(e),
            State::Downloading(g, t) => {
                // a line every 20 MB
                if g / 20_971_520 != printed {
                    printed = g / 20_971_520;
                    println!("  {}", progress_text(g, t));
                }
            }
            State::Unpacking | State::Idle => {}
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Starts the download on another thread (once at a time); `state()` tells how it goes.
pub fn start(ctx: &egui::Context) {
    if busy() {
        return;
    }
    set(State::Downloading(0, 0), ctx);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let s = match run(&ctx) {
            Ok(p) => State::Done(p),
            Err(e) => State::Failed(e),
        };
        set(s, &ctx);
    });
}

fn quiet(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c.stdin(Stdio::null())
}

fn curl() -> Command {
    let mut c = Command::new("curl.exe");
    quiet(&mut c);
    c.args(["-sSfL", "--connect-timeout", "20", "-A", concat!("Capturo/", env!("CARGO_PKG_VERSION"))]);
    c
}

fn run(ctx: &egui::Context) -> Result<PathBuf, String> {
    let exe = own_path();
    let dir = exe.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&dir).map_err(|e| format!("não foi possível criar a pasta {}: {e}", dir.display()))?;
    let zip = dir.join("ffmpeg.zip.part");
    let _ = std::fs::remove_file(&zip);

    // the expected SHA-256 and the size (for the progress) first
    let out = curl().args(["--max-time", "60"]).arg(format!("{URL}.sha256")).output().map_err(|e| format!("não foi possível rodar o curl.exe: {e}"))?;
    let want = String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    if !out.status.success() || want.len() != 64 {
        return Err("não foi possível falar com o site do FFmpeg (gyan.dev)".into());
    }
    let total = content_length();
    set(State::Downloading(0, total), ctx);

    let mut child = curl().args(["--max-time", "1800", "-o"]).arg(&zip).arg(URL).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("não foi possível rodar o curl.exe: {e}"))?;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                let got = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
                set(State::Downloading(got, total), ctx);
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(e) => return Err(format!("download interrompido: {e}")),
        }
    }
    let out = child.wait_with_output().map_err(|e| format!("download interrompido: {e}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&zip);
        return Err(format!("o download falhou: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }

    set(State::Unpacking, ctx);
    let got = crate::updater::sha256(&zip)?;
    if got != want {
        let _ = std::fs::remove_file(&zip);
        return Err("o arquivo baixado não confere com o publicado (SHA-256)".into());
    }
    let result = unpack(&zip, &dir, &exe);
    let _ = std::fs::remove_file(&zip);
    result?;
    Ok(exe)
}

/// The download's size from the server's answer to a HEAD (the last one, after redirects).
fn content_length() -> u64 {
    let Ok(out) = curl().args(["--max-time", "30", "-I"]).arg(URL).output() else { return 0 };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<u64>().ok()).flatten()
        })
        .next_back()
        .unwrap_or(0)
}

/// Takes only bin\ffmpeg.exe out of the zip (it sits in a folder named after the version).
fn unpack(zip: &Path, dir: &Path, exe: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(exe);
    let mut c = Command::new("tar.exe");
    quiet(&mut c);
    let out = c
        .arg("-xf")
        .arg(zip)
        .arg("-C")
        .arg(dir)
        .args(["--strip-components", "2", "*/bin/ffmpeg.exe"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("não foi possível abrir o .zip (tar.exe): {e}"))?;
    if !out.status.success() || !exe.is_file() {
        return Err(format!("não foi possível tirar o ffmpeg.exe do .zip: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    // it has to run
    let mut c = Command::new(exe);
    quiet(&mut c);
    let ok = c.arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
    if !ok {
        let _ = std::fs::remove_file(exe);
        return Err("o ffmpeg.exe baixado não abriu".into());
    }
    Ok(())
}

/// "45 de 114 MB".
pub fn progress_text(got: u64, total: u64) -> String {
    let mb = |b: u64| b as f64 / 1_048_576.0;
    if total > 0 {
        format!("{:.0} de {:.0} MB", mb(got), mb(total))
    } else {
        format!("{:.0} MB", mb(got))
    }
}
