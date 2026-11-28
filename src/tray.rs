//! The notification-area (system tray) icon, like the original: Capturo keeps running there
//! after its window is closed, so the Print Screen hotkeys keep working.
//!
//! The main window is hidden and shown with Win32 directly: while hidden, eframe stops
//! running frames, so whatever wakes the app (the tray icon or a hotkey) shows the window
//! first — off screen when it is only needed to run a capture.

use crate::app::CaptureMode;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Open,
    Capture(CaptureMode),
    Settings,
    Quit,
}

struct Shared {
    tx: Mutex<Sender<TrayEvent>>,
    ctx: egui::Context,
    main: AtomicIsize,
    tray_hwnd: AtomicIsize,
    hidden: AtomicBool,
    recording: AtomicBool,
    /// Where the window was (physical px) when it went to the tray.
    home: Mutex<Option<(i32, i32)>>,
}

static SHARED: OnceLock<Shared> = OnceLock::new();

pub const OFFSCREEN: i32 = -30000;

static WOKE_OFFSCREEN: AtomicBool = AtomicBool::new(false);

/// The shortcut shown next to each menu item (action id -> "Ctrl + Print Screen").
static MENU_KEYS: Mutex<Vec<(&'static str, String)>> = Mutex::new(Vec::new());

/// Called with the user's shortcuts at start and whenever they change.
pub fn set_menu_keys(keys: Vec<(&'static str, String)>) {
    *MENU_KEYS.lock().unwrap() = keys;
}

fn menu_key(id: &str) -> Option<String> {
    MENU_KEYS.lock().unwrap().iter().find(|(i, _)| *i == id).map(|(_, k)| k.clone())
}

/// "Capturar área" and its shortcut, as a menu item text.
fn menu_text(label: &str, id: &str) -> String {
    match menu_key(id) {
        Some(k) => format!("{label}\t{k}"),
        None => label.to_string(),
    }
}

/// True once after the window was brought out of the tray, off screen, to run a capture.
pub fn take_woke_offscreen() -> bool {
    WOKE_OFFSCREEN.swap(false, Ordering::SeqCst)
}

/// The window was created invisible (started with --tray).
pub fn mark_hidden() {
    if let Some(s) = SHARED.get() {
        s.hidden.store(true, Ordering::SeqCst);
    }
}

pub fn is_hidden() -> bool {
    SHARED.get().map(|s| s.hidden.load(Ordering::SeqCst)).unwrap_or(false)
}

pub fn set_recording(on: bool) {
    if let Some(s) = SHARED.get() {
        s.recording.store(on, Ordering::SeqCst);
    }
}

/// Window position (physical px) saved when it was sent to the tray.
pub fn home() -> Option<(i32, i32)> {
    SHARED.get().and_then(|s| *s.home.lock().unwrap())
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, RedrawWindow, RDW_INTERNALPAINT};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const WM_TRAY: u32 = WM_APP + 1;
    const ID_OPEN: usize = 1;
    const ID_REGION: usize = 2;
    const ID_SCREEN: usize = 3;
    const ID_WINDOW: usize = 4;
    const ID_LAST: usize = 5;
    const ID_DELAY: usize = 6;
    const ID_COLOR: usize = 7;
    const ID_VIDEO: usize = 8;
    const ID_VIDEO_REGION: usize = 9;
    const ID_SETTINGS: usize = 10;
    const ID_QUIT: usize = 11;

    static TASKBAR_CREATED: AtomicIsize = AtomicIsize::new(0);
    static ICON: AtomicIsize = AtomicIsize::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn copy_into(dst: &mut [u16], s: &str) {
        let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
        dst[..w.len()].copy_from_slice(&w);
        dst[w.len()] = 0;
    }

    fn base_data(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = hwnd;
        d.uID = 1;
        d
    }

    fn add_icon(hwnd: HWND) {
        let mut d = base_data(hwnd);
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = ICON.load(Ordering::SeqCst) as _;
        let tip = match super::menu_key("capture_region") {
            Some(k) => format!("Capturo — {k} para capturar"),
            None => "Capturo".to_string(),
        };
        copy_into(&mut d.szTip, &tip);
        unsafe { Shell_NotifyIconW(NIM_ADD, &d) };
    }

    fn make_icon() -> isize {
        // the app icon, 64 px, downscaled to 32 px; Windows picks it for the tray
        let src = crate::brand::app_icon();
        let n = 32usize;
        let mut bgra = vec![0u8; n * n * 4];
        for y in 0..n {
            for x in 0..n {
                let mut acc = [0u32; 4];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let i = ((y * 2 + dy) * 64 + x * 2 + dx) * 4;
                    for c in 0..4 {
                        acc[c] += src.rgba[i + c] as u32;
                    }
                }
                let o = (y * n + x) * 4;
                bgra[o] = (acc[2] / 4) as u8;
                bgra[o + 1] = (acc[1] / 4) as u8;
                bgra[o + 2] = (acc[0] / 4) as u8;
                bgra[o + 3] = (acc[3] / 4) as u8;
            }
        }
        unsafe {
            let color = CreateBitmap(n as i32, n as i32, 1, 32, bgra.as_ptr() as _);
            let mask_bits = vec![0u8; n * n / 8];
            let mask = CreateBitmap(n as i32, n as i32, 1, 1, mask_bits.as_ptr() as _);
            let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
            let icon = CreateIconIndirect(&info);
            DeleteObject(color);
            DeleteObject(mask);
            icon as isize
        }
    }

    fn show_menu(hwnd: HWND) {
        let recording = SHARED.get().map(|s| s.recording.load(Ordering::SeqCst)).unwrap_or(false);
        unsafe {
            let m = CreatePopupMenu();
            let item = |id: usize, text: &str| {
                let w = wide(text);
                AppendMenuW(m, MF_STRING, id, w.as_ptr());
            };
            item(ID_OPEN, "Abrir o Capturo");
            AppendMenuW(m, MF_SEPARATOR, 0, null_mut());
            item(ID_REGION, &super::menu_text("Capturar área", "capture_region"));
            item(ID_SCREEN, &super::menu_text("Capturar tela inteira", "capture_full"));
            item(ID_WINDOW, &super::menu_text("Capturar janela", "capture_window"));
            item(ID_LAST, &super::menu_text("Capturar a última área", "capture_last"));
            item(ID_DELAY, &super::menu_text("Capturar com atraso", "capture_delayed"));
            item(ID_COLOR, &super::menu_text("Conta-gotas", "color_picker"));
            AppendMenuW(m, MF_SEPARATOR, 0, null_mut());
            if recording {
                item(ID_VIDEO, &super::menu_text("Parar a gravação", "record_video"));
            } else {
                item(ID_VIDEO, &super::menu_text("Gravar vídeo da tela", "record_video"));
                item(ID_VIDEO_REGION, &super::menu_text("Gravar vídeo de uma área", "record_video_region"));
            }
            AppendMenuW(m, MF_SEPARATOR, 0, null_mut());
            item(ID_SETTINGS, "Configurações…");
            item(ID_QUIT, "Sair");
            SetMenuDefaultItem(m, ID_OPEN as u32, 0);
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, null_mut());
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(m);
            let ev = match cmd as usize {
                ID_OPEN => Some(TrayEvent::Open),
                ID_REGION => Some(TrayEvent::Capture(CaptureMode::Region)),
                ID_SCREEN => Some(TrayEvent::Capture(CaptureMode::FullScreen)),
                ID_WINDOW => Some(TrayEvent::Capture(CaptureMode::ActiveWindow)),
                ID_LAST => Some(TrayEvent::Capture(CaptureMode::LastRegion)),
                ID_DELAY => Some(TrayEvent::Capture(CaptureMode::Delayed)),
                ID_COLOR => Some(TrayEvent::Capture(CaptureMode::Color)),
                ID_VIDEO => Some(TrayEvent::Capture(CaptureMode::Video)),
                ID_VIDEO_REGION => Some(TrayEvent::Capture(CaptureMode::VideoRegion)),
                ID_SETTINGS => Some(TrayEvent::Settings),
                ID_QUIT => Some(TrayEvent::Quit),
                _ => None,
            };
            if let Some(ev) = ev {
                super::dispatch(ev);
            }
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_TRAY {
            match lp as u32 {
                WM_LBUTTONUP => super::dispatch(TrayEvent::Open),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            return 0;
        }
        let tc = TASKBAR_CREATED.load(Ordering::SeqCst);
        if tc != 0 && msg == tc as u32 {
            // Explorer restarted: put the icon back
            add_icon(hwnd);
            return 0;
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    pub fn create() -> isize {
        unsafe {
            let class = wide(&format!("CapturoTrayWindow{}", crate::settings::instance_suffix()));
            let hinst = GetModuleHandleW(null_mut());
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null_mut(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&wc);
            let title = wide("CapturoTray");
            let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, null_mut(), null_mut(), hinst, null_mut());
            if hwnd.is_null() {
                return 0;
            }
            let tc = wide("TaskbarCreated");
            TASKBAR_CREATED.store(RegisterWindowMessageW(tc.as_ptr()) as isize, Ordering::SeqCst);
            ICON.store(make_icon(), Ordering::SeqCst);
            add_icon(hwnd);
            hwnd as isize
        }
    }

    pub fn remove(tray: isize) {
        if tray != 0 {
            let d = base_data(tray as HWND);
            unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
        }
    }

    pub fn balloon(tray: isize, title: &str, text: &str) {
        if tray == 0 {
            return;
        }
        let mut d = base_data(tray as HWND);
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_INFO;
        copy_into(&mut d.szInfoTitle, title);
        copy_into(&mut d.szInfo, text);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    pub fn hide(main: isize) -> Option<(i32, i32)> {
        let hwnd = main as HWND;
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let pos = unsafe {
            GetWindowRect(hwnd, &mut r);
            ShowWindow(hwnd, SW_HIDE);
            (r.left, r.top)
        };
        (pos.0 > OFFSCREEN / 2).then_some(pos)
    }

    /// With WS_EX_TOOLWINDOW the window has no taskbar button. Windows reads the style when
    /// the window is shown, so a visible window is hidden and shown again.
    pub fn set_taskbar(hwnd: HWND, on: bool) {
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let tool = WS_EX_TOOLWINDOW as isize;
            let new = if on { ex & !tool } else { ex | tool };
            if new == ex {
                return;
            }
            let visible = IsWindowVisible(hwnd) != 0;
            if visible {
                ShowWindow(hwnd, SW_HIDE);
            }
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new);
            if visible {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    pub fn show(main: isize, offscreen: bool, home: Option<(i32, i32)>) {
        let hwnd = main as HWND;
        // a capture started from the tray runs with no taskbar button (as Screenpresso)
        set_taskbar(hwnd, !offscreen);
        unsafe {
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            if offscreen {
                SetWindowPos(hwnd, null_mut(), OFFSCREEN, OFFSCREEN, 0, 0, flags);
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            } else {
                if let Some((x, y)) = home {
                    SetWindowPos(hwnd, null_mut(), x, y, 0, 0, flags);
                }
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                } else {
                    ShowWindow(hwnd, SW_SHOW);
                }
                SetForegroundWindow(hwnd);
            }
            // A repaint the app asked for while the window was hidden never arrived (Windows
            // sends no WM_PAINT to hidden windows) and egui still waits for it, ignoring new
            // requests: without this the window stays frozen until it gets some input.
            RedrawWindow(hwnd, std::ptr::null(), null_mut(), RDW_INTERNALPAINT);
        }
    }

    pub fn foreground(main: isize) {
        set_taskbar(main as HWND, true);
        unsafe {
            let hwnd = main as HWND;
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }
}

/// Creates the tray icon. `main` is the main window's handle.
pub fn init(ctx: &egui::Context, main: isize) -> Receiver<TrayEvent> {
    let (tx, rx) = channel();
    let shared = Shared {
        tx: Mutex::new(tx),
        ctx: ctx.clone(),
        main: AtomicIsize::new(main),
        tray_hwnd: AtomicIsize::new(0),
        hidden: AtomicBool::new(false),
        recording: AtomicBool::new(false),
        home: Mutex::new(None),
    };
    if SHARED.set(shared).is_ok() {
        #[cfg(windows)]
        {
            let h = win::create();
            SHARED.get().unwrap().tray_hwnd.store(h, Ordering::SeqCst);
        }
    }
    rx
}

/// Wakes the window if needed (off screen for captures) and passes the event to the app.
pub fn dispatch(ev: TrayEvent) {
    let Some(s) = SHARED.get() else { return };
    wake(!matches!(ev, TrayEvent::Open | TrayEvent::Settings));
    let _ = s.tx.lock().unwrap().send(ev);
    s.ctx.request_repaint();
}

/// Makes the app run frames again. `for_capture` keeps the window off screen.
pub fn wake(for_capture: bool) {
    let Some(s) = SHARED.get() else { return };
    crate::trace!("tray wake for_capture={for_capture} hidden={}", s.hidden.load(Ordering::SeqCst));
    let main = s.main.load(Ordering::SeqCst);
    #[cfg(windows)]
    {
        if s.hidden.swap(false, Ordering::SeqCst) {
            if for_capture {
                WOKE_OFFSCREEN.store(true, Ordering::SeqCst);
            }
            win::show(main, for_capture, *s.home.lock().unwrap());
        } else if !for_capture {
            win::foreground(main);
        }
    }
    let _ = main;
    s.ctx.request_repaint();
}

/// Gives the main window its taskbar button back (after a capture from the tray that ends
/// with the window on screen).
pub fn show_in_taskbar() {
    #[cfg(windows)]
    if let Some(s) = SHARED.get() {
        win::set_taskbar(s.main.load(Ordering::SeqCst) as _, true);
    }
}

/// Hides the main window; the app keeps running in the tray.
pub fn hide_main() {
    let Some(s) = SHARED.get() else { return };
    crate::trace!("tray hide_main");
    #[cfg(windows)]
    {
        if let Some(pos) = win::hide(s.main.load(Ordering::SeqCst)) {
            *s.home.lock().unwrap() = Some(pos);
        }
        s.hidden.store(true, Ordering::SeqCst);
    }
}

pub fn balloon(title: &str, text: &str) {
    #[cfg(windows)]
    if let Some(s) = SHARED.get() {
        win::balloon(s.tray_hwnd.load(Ordering::SeqCst), title, text);
    }
    let _ = (title, text);
}

pub fn remove() {
    #[cfg(windows)]
    if let Some(s) = SHARED.get() {
        win::remove(s.tray_hwnd.swap(0, Ordering::SeqCst));
    }
}

/// Start with Windows: a Run entry under the current user, starting in the tray.
pub fn set_autostart(on: bool) {
    #[cfg(windows)]
    if crate::settings::profile().is_none() {
        use std::os::windows::process::CommandExt;
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let mut cmd = std::process::Command::new("reg");
        if on {
            let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
            cmd.args(["add", key, "/v", "Capturo", "/t", "REG_SZ", "/f", "/d", &format!("\"{exe}\" --tray")]);
        } else {
            cmd.args(["delete", key, "/v", "Capturo", "/f"]);
        }
        let _ = cmd.creation_flags(0x0800_0000).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    }
    let _ = on;
}
