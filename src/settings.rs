//! Persistent settings. Defaults follow MECHANICS.md (values read from the original's
//! settings constructors).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum AfterCapture {
    Gallery,
    Editor,
    Nothing,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
    /// Follow Windows' "app mode" (Settings > Personalization > Colors).
    System,
}

impl Theme {
    pub fn is_dark(self) -> bool {
        match self {
            Theme::Light => false,
            Theme::Dark => true,
            Theme::System => windows_prefers_dark(),
        }
    }
}

/// HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme = 0.
pub fn windows_prefers_dark() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
        let key: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0".encode_utf16().collect();
        let val: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
        let mut data: u32 = 1;
        let mut size = 4u32;
        let r = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut data as *mut u32 as _, &mut size)
        };
        r == 0 && data == 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// What happens when a recording stops.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum AfterVideo {
    /// The MP4 goes to the folder and the gallery (as before).
    Save,
    /// The video editor opens with it, to cut and choose the format.
    Editor,
}

/// The last choices made when saving from the video editor.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct ExportPrefs {
    /// GIF was the last format chosen (else MP4).
    pub gif: bool,
    pub quality: crate::media::Quality,
    pub height: Option<u32>,
    pub fps: Option<u32>,
    pub audio: bool,
    pub gif_width: Option<u32>,
    pub gif_fps: u32,
    pub gif_loop: bool,
}

impl Default for ExportPrefs {
    fn default() -> Self {
        ExportPrefs { gif: false, quality: crate::media::Quality::Medium, height: None, fps: None, audio: true, gif_width: Some(640), gif_fps: 15, gif_loop: true }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum FilenameType {
    Date,
    Number,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub folder: PathBuf,
    pub after_capture: AfterCapture,
    pub copy_to_clipboard: bool,
    pub delay_secs: u32,
    pub magnifier: bool,
    pub magnifier_grid: bool,
    pub video_fps: u32,
    pub video_mouse: bool,
    pub ffmpeg_path: String,
    /// Record the computer's sound / the microphone (the switches on the video selection).
    pub video_system_audio: bool,
    pub video_mic: bool,
    pub after_video: AfterVideo,
    pub video_export: ExportPrefs,
    pub last_region: Option<[i32; 4]>,
    pub file_ext: String,
    pub jpeg_quality: u8,
    pub filename_type: FilenameType,
    pub filename_pattern: String,
    pub confirm_delete: bool,
    pub use_recycle_bin: bool,
    pub hotkeys_enabled: bool,
    /// Old on/off switch, kept so earlier settings files still load; `theme` replaces it.
    pub dark_mode: bool,
    pub theme: Theme,
    /// Closing the window keeps Capturo running in the notification area (as the original).
    pub close_to_tray: bool,
    pub start_with_windows: bool,
    pub tray_hint_shown: bool,
    /// Keyboard shortcuts the user changed (action id -> "Ctrl+Shift+PrintScreen", "" for
    /// none); the others keep their defaults (shortcuts.rs).
    pub shortcuts: BTreeMap<String, String>,
    /// Looks for new versions in the GitHub releases and installs them (updater.rs).
    pub auto_update: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            folder: default_folder(),
            after_capture: AfterCapture::Gallery, // ScreenshotAction 0 = OpenWorkspace
            copy_to_clipboard: true,              // clipboardContent = ImageAndImageFilePath
            delay_secs: 5,                        // screenshotCaptureDelay = 5
            magnifier: true,
            magnifier_grid: true,
            video_fps: 24,     // videoFps = 24
            video_mouse: true, // videoCaptureMouse = 1
            ffmpeg_path: String::new(),
            video_system_audio: true,
            video_mic: false,
            after_video: AfterVideo::Save,
            video_export: ExportPrefs::default(),
            last_region: None,
            file_ext: "png".into(), // screenshotDefaultExt = ".png"
            jpeg_quality: 90,       // screenshotQuality = 90
            filename_type: FilenameType::Date,
            filename_pattern: "screenshot_{num}".into(),
            confirm_delete: true,
            use_recycle_bin: true,
            hotkeys_enabled: true,
            dark_mode: false,
            theme: Theme::System,
            close_to_tray: true,
            start_with_windows: false,
            tray_hint_shown: false,
            shortcuts: BTreeMap::new(),
            auto_update: true,
        }
    }
}

/// CustomSettings::GetDefaultWorkspaceFolder (0x060016FD): the Pictures folder itself
/// (GetFolderPath 39 = MyPictures), else the Documents folder, else %TEMP%\<app name>.
pub fn default_folder() -> PathBuf {
    [dirs::picture_dir(), dirs::document_dir()]
        .into_iter()
        .flatten()
        .find(|p| p.is_dir())
        .unwrap_or_else(|| std::env::temp_dir().join("Capturo"))
}

/// `CAPTURO_PROFILE=<folder>`: a separate Capturo (its own settings file, single-instance
/// lock and tray icon), so automated tests can run next to the one in use.
pub fn profile() -> Option<PathBuf> {
    std::env::var_os("CAPTURO_PROFILE").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Added to the names Windows sees (lock, tray window class): empty for the normal program.
pub fn instance_suffix() -> String {
    use std::hash::{Hash, Hasher};
    match profile() {
        Some(p) => {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            p.hash(&mut h);
            format!("-{:016x}", h.finish())
        }
        None => String::new(),
    }
}

fn settings_path() -> Option<PathBuf> {
    match profile() {
        Some(p) => Some(p.join("settings.json")),
        None => dirs::config_dir().map(|d| d.join("Capturo").join("settings.json")),
    }
}

impl Settings {
    pub fn load() -> Settings {
        let Some(text) = settings_path().and_then(|p| std::fs::read_to_string(p).ok()) else {
            return Settings::default();
        };
        let mut s: Settings = serde_json::from_str(&text).unwrap_or_default();
        // files from before the theme choice: carry the old switch over
        let has_theme = serde_json::from_str::<serde_json::Value>(&text).ok().map(|v| v.get("theme").is_some()).unwrap_or(false);
        if !has_theme {
            s.theme = if s.dark_mode { Theme::Dark } else { Theme::Light };
        }
        s
    }

    pub fn save(&self) {
        if let Some(p) = settings_path() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(s) = serde_json::to_string_pretty(self) {
                let _ = std::fs::write(p, s);
            }
        }
    }

    /// Next free file name in the capture folder for the given prefix ("screenshot" / "video").
    pub fn next_file_name(&self, video: bool) -> PathBuf {
        let ext = if video { "mp4" } else { self.file_ext.as_str() };
        let _ = std::fs::create_dir_all(&self.folder);
        match self.filename_type {
            // CustomSettings::GetDefaultFilePath (0x060016FF): DateTime.Now formatted
            // "yyyy'-'MM'-'dd'_'HH'h'mm'_'ss" + extension, the same for pictures and videos;
            // when taken, "{0}_{1:00}" with a counter from 01.
            FilenameType::Date => {
                let stamp = chrono::Local::now().format("%Y-%m-%d_%Hh%M_%S").to_string();
                let mut p = self.folder.join(format!("{stamp}.{ext}"));
                let mut i = 1;
                while p.exists() {
                    p = self.folder.join(format!("{stamp}_{i:02}.{ext}"));
                    i += 1;
                }
                p
            }
            // CreateUserDefinedMediaFilename (0x060016C2): the pattern with a counter, the same
            // for pictures and videos.
            FilenameType::Number => {
                let pattern = self.filename_pattern.clone();
                let mut n = 1;
                loop {
                    let name = pattern.replace("{num}", &format!("{n:03}"));
                    let p = self.folder.join(format!("{name}.{ext}"));
                    if !p.exists() {
                        return p;
                    }
                    n += 1;
                }
            }
        }
    }
}
