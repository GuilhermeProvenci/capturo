//! Automatic updates from the GitHub releases.
//!
//! A background thread asks GitHub for the latest release a little after start and then every
//! few hours. When it is newer than this program, the installer (`Capturo-Setup-<v>.exe`) is
//! downloaded to %TEMP%\Capturo-update and checked against the SHA-256 GitHub publishes. It is
//! installed when Capturo is in the tray with nothing going on (no recording, no editor open):
//! Capturo starts the installer in silent mode and quits; the installer replaces the program
//! and starts it again in the tray, which shows a "Capturo atualizado" notification.
//!
//! Downloads use Windows' own curl.exe and the hash check certutil.exe (both part of Windows 10
//! and 11), so no network library has to be built in. Only an installed Capturo (with the
//! installer's unins000.exe next to it) updates itself: runs from target\ or with
//! CAPTURO_PROFILE never do. `CAPTURO_UPDATE_FEED=<url>` reads the release from somewhere else
//! (file:///… works), for testing.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const FEED: &str = "https://api.github.com/repos/GuilhermeProvenci/capturo/releases/latest";
const FIRST_CHECK: Duration = Duration::from_secs(20);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Not checked yet.
    Idle,
    /// Not an installed Capturo (developer run): never updates.
    NotInstalled,
    Checking,
    UpToDate,
    Downloading(String),
    /// The installer of this version is downloaded and checked.
    Ready(String),
    Failed(String),
}

struct State {
    status: Status,
    setup: Option<PathBuf>,
    /// Ready was not reported to the window yet.
    announce: bool,
}

static STATE: Mutex<State> = Mutex::new(State { status: Status::Idle, setup: None, announce: false });
static AUTO: AtomicBool = AtomicBool::new(true);
/// Something the person is doing (editor open, recording, selecting) must not be interrupted.
static BUSY: AtomicBool = AtomicBool::new(false);
static WORKING: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);

pub fn status() -> Status {
    STATE.lock().unwrap().status.clone()
}

fn set_status(s: Status) {
    STATE.lock().unwrap().status = s;
}

/// True once when an update finished downloading, for a message in the window.
pub fn take_announce() -> Option<String> {
    let mut st = STATE.lock().unwrap();
    if !st.announce {
        return None;
    }
    st.announce = false;
    match &st.status {
        Status::Ready(v) => Some(v.clone()),
        _ => None,
    }
}

pub fn set_auto(on: bool) {
    AUTO.store(on, Ordering::SeqCst);
}

pub fn set_busy(on: bool) {
    BUSY.store(on, Ordering::SeqCst);
}

/// An installed Capturo: the installer's uninstaller sits next to the program.
pub fn installed() -> bool {
    crate::settings::profile().is_none()
        && std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("unins000.exe").is_file())).unwrap_or(false)
}

/// Starts the background checks (once). `auto` is the "atualizar automaticamente" setting.
pub fn start(auto: bool) {
    set_auto(auto);
    if !installed() {
        set_status(Status::NotInstalled);
        return;
    }
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(FIRST_CHECK);
        let mut last_check: Option<Instant> = None;
        loop {
            let auto = AUTO.load(Ordering::SeqCst);
            if auto && last_check.map(|t| t.elapsed() >= CHECK_EVERY).unwrap_or(true) {
                last_check = Some(Instant::now());
                check_and_download();
            }
            if auto && crate::tray::is_hidden() && !BUSY.load(Ordering::SeqCst) && ready_setup().is_some() {
                // in the tray with nothing going on: install now and come back in the tray
                if install(true, true) {
                    crate::tray::remove();
                    std::process::exit(0);
                }
            }
            std::thread::sleep(Duration::from_secs(30));
        }
    });
}

/// "Procurar atualização agora" in the settings: checks (and downloads) on another thread.
pub fn check_now() {
    if !installed() {
        set_status(Status::NotInstalled);
        return;
    }
    std::thread::spawn(check_and_download);
}

/// The checked installer, when an update is ready.
pub fn ready_setup() -> Option<PathBuf> {
    let st = STATE.lock().unwrap();
    match st.status {
        Status::Ready(_) => st.setup.clone(),
        _ => None,
    }
}

/// Starts the downloaded installer in silent mode a few seconds from now (time for this
/// Capturo to quit and free its files). `relaunch` starts Capturo again afterwards, in the tray
/// when `tray`. The caller quits right after a true.
pub fn install(relaunch: bool, tray: bool) -> bool {
    let Some(setup) = ready_setup() else { return false };
    let log = setup.with_extension("log");
    let mut args = format!("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /UPDATE /LOG=\"{}\"", log.display());
    if relaunch {
        args.push_str(" /RELAUNCH");
        if tray {
            args.push_str(" /TRAY");
        }
    }
    crate::trace!("update: installing {} {args}", setup.display());
    // ping waits ~3 s without a console window (timeout.exe needs one)
    let line = format!("/c ping -n 4 127.0.0.1 >nul & \"{}\" {args}", setup.display());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let ok = Command::new("cmd")
            .raw_arg(line)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok();
        ok
    }
    #[cfg(not(windows))]
    {
        let _ = line;
        false
    }
}

struct Release {
    version: String,
    url: String,
    name: String,
    size: u64,
    sha256: Option<String>,
}

fn check_and_download() {
    if WORKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let result = run_check();
    match result {
        Ok(s) => set_status(s),
        Err(e) => {
            crate::trace!("update: {e}");
            set_status(Status::Failed(e));
        }
    }
    WORKING.store(false, Ordering::SeqCst);
}

fn run_check() -> Result<Status, String> {
    // already downloaded: kept unless a newer one came out since
    let ready = match status() {
        Status::Ready(v) => Some(v),
        _ => None,
    };
    set_status(Status::Checking);
    let rel = match latest() {
        Ok(r) => r,
        Err(e) => return ready.map(Status::Ready).ok_or(e),
    };
    if let Some(v) = ready {
        if !newer(&rel.version, &v) {
            return Ok(Status::Ready(v));
        }
    }
    if !newer(&rel.version, CURRENT) {
        return Ok(Status::UpToDate);
    }
    set_status(Status::Downloading(rel.version.clone()));
    let path = download(&rel)?;
    let mut st = STATE.lock().unwrap();
    st.setup = Some(path);
    st.announce = true;
    Ok(Status::Ready(rel.version))
}

fn feed() -> String {
    std::env::var("CAPTURO_UPDATE_FEED").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| FEED.to_string())
}

fn curl() -> Command {
    let mut c = Command::new("curl.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c.args(["-sSfL", "--connect-timeout", "20", "-A", concat!("Capturo/", env!("CARGO_PKG_VERSION"))]);
    c.stdin(Stdio::null());
    c
}

/// The latest release and its installer.
fn latest() -> Result<Release, String> {
    let out = curl()
        .args(["--max-time", "60", "-H", "Accept: application/vnd.github+json"])
        .arg(feed())
        .output()
        .map_err(|e| format!("não foi possível rodar o curl.exe: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { "sem resposta do GitHub".into() } else { format!("GitHub: {err}") });
    }
    parse_release(&String::from_utf8_lossy(&out.stdout))
}

fn parse_release(json: &str) -> Result<Release, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("resposta inválida do GitHub: {e}"))?;
    let tag = v.get("tag_name").and_then(|t| t.as_str()).ok_or("a release não tem versão")?;
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    let asset = v
        .get("assets")
        .and_then(|a| a.as_array())
        .and_then(|a| {
            a.iter().find(|x| {
                let n = x.get("name").and_then(|n| n.as_str()).unwrap_or("");
                n.starts_with("Capturo-Setup-") && n.to_ascii_lowercase().ends_with(".exe")
            })
        })
        .ok_or_else(|| format!("a release {tag} não tem o instalador"))?;
    let s = |k: &str| asset.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    Ok(Release {
        version,
        url: s("browser_download_url"),
        name: s("name"),
        size: asset.get("size").and_then(|x| x.as_u64()).unwrap_or(0),
        sha256: asset.get("digest").and_then(|d| d.as_str()).and_then(|d| d.strip_prefix("sha256:")).map(|h| h.to_ascii_lowercase()),
    })
}

/// "1.10.0" > "1.9.2"; parts that are not numbers count as 0.
fn newer(candidate: &str, than: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        v.split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect()
    }
    let (mut a, mut b) = (parts(candidate), parts(than));
    a.resize(3, 0);
    b.resize(3, 0);
    a > b
}

fn update_dir() -> PathBuf {
    std::env::temp_dir().join("Capturo-update")
}

/// Downloads the installer (or reuses one already downloaded) and checks it.
fn download(rel: &Release) -> Result<PathBuf, String> {
    if rel.url.is_empty() || rel.name.contains(['/', '\\']) {
        return Err("endereço do instalador inválido".into());
    }
    let dir = update_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("pasta temporária: {e}"))?;
    let path = dir.join(&rel.name);
    if path.is_file() && verify(&path, rel).is_ok() {
        return Ok(path);
    }
    // older downloads are not needed any more
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let part = dir.join(format!("{}.part", rel.name));
    let out = curl()
        .args(["--max-time", "900", "-o"])
        .arg(&part)
        .arg(&rel.url)
        .output()
        .map_err(|e| format!("não foi possível rodar o curl.exe: {e}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&part);
        return Err(format!("download falhou: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    if let Err(e) = verify(&part, rel) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &path).map_err(|e| format!("não foi possível guardar o instalador: {e}"))?;
    Ok(path)
}

fn verify(path: &Path, rel: &Release) -> Result<(), String> {
    let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if len == 0 || (rel.size > 0 && len != rel.size) {
        return Err(format!("instalador incompleto ({len} de {} bytes)", rel.size));
    }
    if let Some(want) = &rel.sha256 {
        let got = sha256(path)?;
        if &got != want {
            return Err("o instalador baixado não confere com o publicado (SHA-256)".into());
        }
    }
    Ok(())
}

/// SHA-256 in lowercase hex, by certutil (part of Windows).
pub fn sha256(path: &Path) -> Result<String, String> {
    let mut c = Command::new("certutil");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    let out = c.arg("-hashfile").arg(path).arg("SHA256").stdin(Stdio::null()).output().map_err(|e| format!("certutil: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    // the hash is the line made only of hex digits (older Windows put spaces between them)
    text.lines()
        .map(|l| l.replace(' ', "").to_ascii_lowercase())
        .find(|l| l.len() == 64 && l.chars().all(|ch| ch.is_ascii_hexdigit()))
        .ok_or_else(|| "não foi possível conferir o instalador (certutil)".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("1.2.0", "1.1.0"));
        assert!(newer("v1.10.0".trim_start_matches('v'), "1.9.9"));
        assert!(newer("2.0", "1.9.9"));
        assert!(!newer("1.1.0", "1.1.0"));
        assert!(!newer("1.0.9", "1.1.0"));
    }

    #[test]
    fn release_json() {
        let json = r#"{"tag_name":"v1.2.0","assets":[
            {"name":"notes.txt","browser_download_url":"x","size":1},
            {"name":"Capturo-Setup-1.2.0.exe","browser_download_url":"https://example/Capturo-Setup-1.2.0.exe","size":42,"digest":"sha256:ABCDEF"}]}"#;
        let r = parse_release(json).unwrap();
        assert_eq!(r.version, "1.2.0");
        assert_eq!(r.name, "Capturo-Setup-1.2.0.exe");
        assert_eq!(r.size, 42);
        assert_eq!(r.sha256.as_deref(), Some("abcdef"));
        assert!(parse_release(r#"{"tag_name":"v1.2.0","assets":[]}"#).is_err());
    }
}
