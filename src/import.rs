//! Bringing everything over from Screenpresso: its captures folder (pictures and videos) and
//! the settings that mean something here, read from %AppData%\Learnpulse\Screenpresso\settings.xml.

use crate::gallery;
use crate::settings::Settings;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub struct Found {
    pub folder: PathBuf,
    pub files: Vec<PathBuf>,
    pub images: usize,
    pub videos: usize,
    pub bytes: u64,
    pub settings_file: Option<PathBuf>,
    pub last_region: Option<[i32; 4]>,
    pub capture_mouse: Option<bool>,
}

fn tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{name}>"))? + start;
    Some(xml[start..end].trim().to_string())
}

fn unescape(s: &str) -> String {
    s.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'")
}

pub fn settings_file() -> Option<PathBuf> {
    let p = dirs::config_dir()?.join("Learnpulse").join("Screenpresso").join("settings.xml");
    p.is_file().then_some(p)
}

/// Finds Screenpresso's captures folder and what is in it.
pub fn detect() -> Option<Found> {
    let settings_file = settings_file();
    let xml = settings_file.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(f) = tag(&xml, "TempFolderScreenShots") {
        candidates.push(PathBuf::from(unescape(&f)));
    }
    for base in [dirs::picture_dir(), dirs::document_dir(), dirs::desktop_dir()].into_iter().flatten() {
        candidates.push(base.join("Screenpresso"));
    }
    let folder = candidates.into_iter().find(|p| p.is_dir())?;
    Some(scan(folder, settings_file, &xml))
}

/// What a Screenpresso captures folder holds (also used when the person picks the folder).
pub fn scan(folder: PathBuf, settings_file: Option<PathBuf>, xml: &str) -> Found {
    let mut files = Vec::new();
    let (mut images, mut videos, mut bytes) = (0, 0, 0u64);
    if let Ok(rd) = std::fs::read_dir(&folder) {
        for e in rd.flatten() {
            let p = e.path();
            let Some(kind) = gallery::kind_of(&p) else { continue };
            let Ok(m) = e.metadata() else { continue };
            if !m.is_file() {
                continue;
            }
            match kind {
                gallery::ItemKind::Image => images += 1,
                gallery::ItemKind::Video => videos += 1,
            }
            bytes += m.len();
            files.push(p);
        }
    }
    files.sort();
    let last_region = tag(xml, "LastScreenshotRegion").and_then(|r| {
        let n = |t: &str| tag(&r, t).and_then(|v| v.parse::<i32>().ok());
        Some([n("X")?, n("Y")?, n("Width")?, n("Height")?])
    });
    let capture_mouse = tag(xml, "VideoCaptureMouse").map(|v| v != "0" && v != "false");
    Found { folder, files, images, videos, bytes, settings_file, last_region, capture_mouse }
}

pub fn scan_picked(folder: PathBuf) -> Found {
    let settings_file = settings_file();
    let xml = settings_file.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    scan(folder, settings_file, &xml)
}

/// Free space on the drive holding `path` (Windows); None when unknown.
pub fn free_space(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let mut probe = path.to_path_buf();
        while !probe.exists() {
            probe = probe.parent()?.to_path_buf();
        }
        let w: Vec<u16> = probe.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut free = 0u64;
        let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(free)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Settings that carry over. The captures folder is handled by the caller.
pub fn apply_settings(found: &Found, s: &mut Settings) {
    if let Some(r) = found.last_region {
        s.last_region = Some(r);
    }
    if let Some(m) = found.capture_mouse {
        s.video_mouse = m;
    }
}

#[derive(Default)]
pub struct Progress {
    pub total: AtomicUsize,
    pub done: AtomicUsize,
    pub copied: AtomicUsize,
    pub skipped: AtomicUsize,
    pub bytes: AtomicU64,
    pub finished: AtomicBool,
    pub errors: Mutex<Vec<String>>,
}

/// Copies the captures into `dest` in the background, keeping their dates. Files already
/// there with the same size are skipped, so running it twice is harmless.
pub fn copy_all(files: Vec<PathBuf>, dest: PathBuf, ctx: egui::Context) -> Arc<Progress> {
    let p = Arc::new(Progress::default());
    p.total.store(files.len(), Ordering::SeqCst);
    let prog = p.clone();
    std::thread::spawn(move || {
        let _ = std::fs::create_dir_all(&dest);
        for f in files {
            let Some(name) = f.file_name() else { continue };
            let target = dest.join(name);
            let src_len = std::fs::metadata(&f).map(|m| m.len()).unwrap_or(0);
            if target.exists() && std::fs::metadata(&target).map(|m| m.len()).unwrap_or(1) == src_len {
                prog.skipped.fetch_add(1, Ordering::SeqCst);
            } else {
                // std::fs::copy keeps the modification date on Windows (CopyFileExW)
                match std::fs::copy(&f, &target) {
                    Ok(n) => {
                        prog.copied.fetch_add(1, Ordering::SeqCst);
                        prog.bytes.fetch_add(n, Ordering::SeqCst);
                    }
                    Err(e) => prog.errors.lock().unwrap().push(format!("{}: {e}", name.to_string_lossy())),
                }
            }
            prog.done.fetch_add(1, Ordering::SeqCst);
            ctx.request_repaint();
        }
        prog.finished.store(true, Ordering::SeqCst);
        ctx.request_repaint();
    });
    p
}
