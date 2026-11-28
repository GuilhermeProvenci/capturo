//! Testes de ponta a ponta no desktop do Windows: abrem o capturo.exe de verdade (num perfil
//! separado, ao lado do Capturo que estiver em uso), apertam teclas e mexem o mouse como uma
//! pessoa, e conferem as janelas pelo próprio Windows.
//!
//! Usam o teclado, o mouse e a tela, então não rodam no `cargo test` comum:
//!
//! ```text
//! cargo test --release --test desktop -- --ignored --test-threads=1
//! ```
//!
//! Não mexa no mouse nem no teclado enquanto rodam (uns 30 s).
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT, VK_CONTROL, VK_ESCAPE,
    VK_F10, VK_F9, VK_MENU, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowLongW, GWL_EXSTYLE, WS_EX_TOOLWINDOW, GetSystemMetrics, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetCursorPos, SM_CXSCREEN,
    SM_CYSCREEN,
};

const MAIN_TITLE: &str = "Capturo";
const SELECTION_TITLE: &str = "Capturo — seleção";
const RECBAR_TITLE: &str = "Capturo — gravando";

// ------------------------------------------------------------------ the program under test

struct Capturo {
    child: Child,
    profile: PathBuf,
}

impl Capturo {
    /// Starts capturo.exe in a fresh profile. Region capture is Ctrl+Alt+F9 there (the
    /// Print Screen keys may belong to the Capturo or Screenpresso in use); the other global
    /// shortcuts are off.
    fn start(name: &str, in_tray: bool) -> Capturo {
        Capturo::start_with(name, in_tray, |_| {})
    }

    /// `tweak` changes the test profile's settings before the program starts.
    fn start_with(name: &str, in_tray: bool, tweak: impl FnOnce(&mut serde_json::Value)) -> Capturo {
        dpi_aware();
        let profile = std::env::temp_dir().join(format!("capturo-teste-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&profile);
        std::fs::create_dir_all(profile.join("capturas")).unwrap();
        let mut shortcuts = serde_json::Map::new();
        for id in ["capture_window", "capture_last", "capture_full", "capture_delayed", "color_picker", "record_video", "record_video_region", "show_gallery"] {
            shortcuts.insert(id.into(), "".into());
        }
        shortcuts.insert("capture_region".into(), "Ctrl+Alt+F9".into());
        let mut settings = serde_json::json!({
            "folder": profile.join("capturas"),
            "after_capture": "Nothing",
            "copy_to_clipboard": false,
            "magnifier": false,
            "hotkeys_enabled": true,
            "close_to_tray": true,
            "start_with_windows": false,
            "tray_hint_shown": true,
            "theme": "light",
            "shortcuts": shortcuts,
        });
        tweak(&mut settings);
        std::fs::write(profile.join("settings.json"), serde_json::to_string_pretty(&settings).unwrap()).unwrap();

        let child = launch(&profile, in_tray).spawn().expect("capturo.exe");
        let app = Capturo { child, profile };
        let main = wait("a janela principal ser criada", Duration::from_secs(15), || app.window(MAIN_TITLE));
        if in_tray {
            wait("o Capturo ir para a bandeja", Duration::from_secs(10), || (!app.on_screen(main)).then_some(()));
        } else {
            wait("a janela principal aparecer", Duration::from_secs(10), || app.on_screen(main).then_some(()));
        }
        // the hotkeys are registered on the first frame
        std::thread::sleep(Duration::from_millis(800));
        app
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn windows(&self) -> Vec<Win> {
        top_windows().into_iter().filter(|w| w.pid == self.pid()).collect()
    }

    fn window(&self, title: &str) -> Option<HWND> {
        self.windows().into_iter().find(|w| w.title == title).map(|w| w.hwnd)
    }

    /// Visible, not minimized and at least partly on the screen.
    fn on_screen(&self, hwnd: HWND) -> bool {
        self.windows().iter().any(|w| w.hwnd == hwnd && w.visible && !w.minimized && w.intersects_screen())
    }

    /// Windows of the program a person can see (winit's own message window is "visible" but
    /// transparent and 16 px: not counted).
    fn visible_windows(&self) -> Vec<Win> {
        self.windows().into_iter().filter(|w| w.visible && !w.minimized && w.intersects_screen() && w.class != "Winit Thread Event Target").collect()
    }

    /// Ctrl+Alt+F9, the region capture in the test profile.
    fn press_capture(&self) {
        keys(&[VK_CONTROL, VK_MENU, VK_F9]);
    }

    /// The selection screen is up, in front, and receives the keyboard.
    fn wait_selection(&self, what: &str) -> HWND {
        let start = Instant::now();
        loop {
            let sel = self.window(SELECTION_TITLE);
            let fg = unsafe { GetForegroundWindow() };
            if let Some(sel) = sel {
                if self.on_screen(sel) && fg == sel {
                    return sel;
                }
            }
            if start.elapsed() > Duration::from_secs(4) {
                let fg_title = top_windows().into_iter().find(|w| w.hwnd == fg).map(|w| format!("{:?} (pid {})", w.title, w.pid)).unwrap_or_default();
                let state = match sel {
                    None => "a janela da seleção não existe".to_string(),
                    Some(s) if !self.on_screen(s) => "a janela da seleção existe mas não está na tela".to_string(),
                    Some(_) => format!("a seleção está na tela mas sem o teclado; em primeiro plano: {fg_title}"),
                };
                panic!("passou de 4s esperando {what}: {state}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The selection screen is gone and nothing of it stays on the screen.
    fn wait_selection_closed(&self, what: &str) {
        let start = Instant::now();
        loop {
            let left: Vec<Win> = self.visible_windows().into_iter().filter(|w| w.title != MAIN_TITLE).collect();
            if left.is_empty() {
                return;
            }
            if start.elapsed() > Duration::from_secs(4) {
                let list: Vec<String> = left.iter().map(|w| format!("{:?} (classe {:?}, exstyle {:#x}) em {:?}", w.title, w.class, w.ex_style, w.rect)).collect();
                panic!("passou de 4s esperando {what}; continuam na tela: {}", list.join(", "));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The first capture saved, once its file is complete: its size.
    fn wait_capture(&self) -> (u32, u32) {
        wait("a captura ser salva", Duration::from_secs(5), || self.captures().first().and_then(|p| png_size(p)))
    }

    /// The main window has a button on the taskbar (visible and not a tool window).
    fn in_taskbar(&self) -> bool {
        self.windows().iter().any(|w| w.title == MAIN_TITLE && w.visible && w.ex_style & WS_EX_TOOLWINDOW == 0)
    }

    fn captures(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(self.profile.join("capturas")).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        v.sort();
        v
    }
}

impl Drop for Capturo {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // what the program did, for the failure report (frames collapsed)
            let log = std::fs::read_to_string(self.profile.join("capturo.log")).unwrap_or_default();
            let mut last = String::new();
            let mut repeats = 0;
            eprintln!("--- capturo.log ---");
            for l in log.lines() {
                let what = l.get(8..).unwrap_or(l).to_string();
                if what == last {
                    repeats += 1;
                    continue;
                }
                if repeats > 0 {
                    eprintln!("        (+{repeats} iguais)");
                }
                repeats = 0;
                eprintln!("{l}");
                last = what;
            }
            if repeats > 0 {
                eprintln!("        (+{repeats} iguais)");
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

fn launch(profile: &Path, in_tray: bool) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_capturo"));
    cmd.env("CAPTURO_PROFILE", profile);
    if in_tray {
        cmd.arg("--tray");
    }
    cmd
}

// ------------------------------------------------------------------ Windows helpers

#[derive(Debug, Clone)]
struct Win {
    hwnd: HWND,
    pid: u32,
    title: String,
    class: String,
    ex_style: u32,
    visible: bool,
    minimized: bool,
    rect: (i32, i32, i32, i32),
}

impl Win {
    fn intersects_screen(&self) -> bool {
        let (sw, sh) = screen_size();
        let (l, t, r, b) = self.rect;
        r > 0 && b > 0 && l < sw && t < sh && r > l && b > t
    }
}

fn top_windows() -> Vec<Win> {
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = &mut *(lparam as *mut Vec<Win>);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(hwnd, &mut r);
        let mut cls = [0u16; 256];
        let cn = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        out.push(Win {
            hwnd,
            pid,
            title: String::from_utf16_lossy(&buf[..n.max(0) as usize]),
            class: String::from_utf16_lossy(&cls[..cn.max(0) as usize]),
            ex_style: GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
            visible: IsWindowVisible(hwnd) != 0,
            minimized: IsIconic(hwnd) != 0,
            rect: (r.left, r.top, r.right, r.bottom),
        });
        1
    }
    let mut v: Vec<Win> = Vec::new();
    unsafe { EnumWindows(Some(each), &mut v as *mut Vec<Win> as LPARAM) };
    v
}

fn screen_size() -> (i32, i32) {
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

/// Same pixels as capturo.exe (which is DPI aware), for the mouse and window positions.
fn dpi_aware() {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

fn send(inputs: &[INPUT]) {
    let n = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
    assert_eq!(n as usize, inputs.len(), "SendInput");
}

fn key_input(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 } },
    }
}

/// Presses the keys in order and lets go in reverse (a key combination).
fn keys(vks: &[u16]) {
    let mut v: Vec<INPUT> = vks.iter().map(|k| key_input(*k, false)).collect();
    v.extend(vks.iter().rev().map(|k| key_input(*k, true)));
    send(&v);
    std::thread::sleep(Duration::from_millis(60));
}

fn mouse_button(flags: u32) -> INPUT {
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

fn drag(from: (i32, i32), to: (i32, i32)) {
    unsafe { SetCursorPos(from.0, from.1) };
    std::thread::sleep(Duration::from_millis(150));
    send(&[mouse_button(MOUSEEVENTF_LEFTDOWN)]);
    for i in 1..=10 {
        let x = from.0 + (to.0 - from.0) * i / 10;
        let y = from.1 + (to.1 - from.1) * i / 10;
        unsafe { SetCursorPos(x, y) };
        std::thread::sleep(Duration::from_millis(30));
    }
    std::thread::sleep(Duration::from_millis(100));
    send(&[mouse_button(MOUSEEVENTF_LEFTUP)]);
}

/// Waits for `f` to give a value; fails the test with `what` after `limit`.
fn wait<T>(what: &str, limit: Duration, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        if start.elapsed() > limit {
            panic!("passou de {limit:?} esperando {what}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Width and height of a finished PNG (None while it is still being written).
fn png_size(path: &Path) -> Option<(u32, u32)> {
    let b = std::fs::read(path).ok()?;
    // a complete PNG ends with the IEND chunk
    if b.len() < 32 || &b[1..4] != b"PNG" || &b[b.len() - 8..b.len() - 4] != b"IEND" {
        return None;
    }
    Some((u32::from_be_bytes(b[16..20].try_into().unwrap()), u32::from_be_bytes(b[20..24].try_into().unwrap())))
}

/// A plain white window over the whole primary screen (not topmost: Capturo's windows go over
/// it), so a black frame stands out. Closed when dropped.
struct WhiteScreen {
    hwnd: std::sync::Arc<std::sync::atomic::AtomicIsize>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl WhiteScreen {
    fn show() -> WhiteScreen {
        use windows_sys::Win32::Graphics::Gdi::{GetStockObject, WHITE_BRUSH};
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, MSG, WNDCLASSW, WS_POPUP, WS_VISIBLE};
        let cell = std::sync::Arc::new(std::sync::atomic::AtomicIsize::new(0));
        let out = cell.clone();
        let thread = std::thread::spawn(move || unsafe {
            dpi_aware();
            let class: Vec<u16> = "CapturoTesteFundoBranco\0".encode_utf16().collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                hInstance: GetModuleHandleW(std::ptr::null()),
                hbrBackground: GetStockObject(WHITE_BRUSH) as _,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            let (sw, sh) = screen_size();
            let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_POPUP | WS_VISIBLE, 0, 0, sw, sh, std::ptr::null_mut(), std::ptr::null_mut(), wc.hInstance, std::ptr::null());
            out.store(hwnd as isize, std::sync::atomic::Ordering::SeqCst);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                DispatchMessageW(&msg);
            }
        });
        wait("o fundo branco aparecer", Duration::from_secs(3), || (cell.load(std::sync::atomic::Ordering::SeqCst) != 0).then_some(()));
        WhiteScreen { hwnd: cell, thread: Some(thread) }
    }
}

impl Drop for WhiteScreen {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE, WM_QUIT};
        let h = self.hwnd.load(std::sync::atomic::Ordering::SeqCst) as HWND;
        unsafe {
            PostMessageW(h, WM_CLOSE, 0, 0);
            PostMessageW(h, WM_QUIT, 0, 0);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Samples the whole screen (shrunk to 32x18) as fast as it can, counting the samples where
/// most of the screen is black.
struct FlashWatch {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: std::thread::JoinHandle<(u32, u32, Vec<Instant>)>,
}

impl FlashWatch {
    fn start() -> FlashWatch {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || unsafe {
            use windows_sys::Win32::Graphics::Gdi::*;
            dpi_aware();
            let (sw, sh) = screen_size();
            let (w, h) = (32i32, 18i32);
            let screen = GetDC(std::ptr::null_mut());
            let mem = CreateCompatibleDC(screen);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = w;
            info.bmiHeader.biHeight = -h;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(mem, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let old = SelectObject(mem, bmp as _);
            SetStretchBltMode(mem, COLORONCOLOR);
            let (mut dark, mut samples) = (0u32, 0u32);
            let mut when = Vec::new();
            while !flag.load(std::sync::atomic::Ordering::SeqCst) {
                StretchBlt(mem, 0, 0, w, h, screen, 0, 0, sw, sh, SRCCOPY | CAPTUREBLT);
                let px = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
                let black = px.chunks(4).filter(|p| (p[0] as u32 + p[1] as u32 + p[2] as u32) < 3 * 40).count();
                samples += 1;
                if black * 10 >= (w * h) as usize * 6 {
                    dark += 1;
                    when.push(Instant::now());
                }
            }
            SelectObject(mem, old);
            DeleteObject(bmp as _);
            DeleteDC(mem);
            ReleaseDC(std::ptr::null_mut(), screen);
            (dark, samples, when)
        });
        FlashWatch { stop, thread }
    }

    /// (dark samples, all samples, when the dark ones were taken)
    fn stop(self) -> (u32, u32, Vec<Instant>) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        self.thread.join().unwrap()
    }
}

// ------------------------------------------------------------------ tests

#[test]
#[ignore = "usa o teclado, o mouse e a tela do Windows"]
fn atalho_com_o_capturo_na_bandeja_abre_a_selecao_direto() {
    let app = Capturo::start("bandeja", true);
    // várias vezes seguidas: o problema às vezes só aparece da segunda em diante
    for round in 1..=3 {
        app.press_capture();
        app.wait_selection(&format!("a seleção abrir na frente, com o teclado ({round}ª vez)"));
        assert!(!app.in_taskbar(), "capturando da bandeja, o Capturo não deveria aparecer na barra de tarefas ({round}ª vez)");
        keys(&[VK_ESCAPE]);
        app.wait_selection_closed(&format!("o Esc fechar a seleção sem deixar tela preta ({round}ª vez)"));
        let main = app.window(MAIN_TITLE).unwrap();
        assert!(!app.on_screen(main), "a janela principal deveria continuar na bandeja ({round}ª vez)");
    }
    assert!(app.captures().is_empty(), "o Esc não deveria salvar nada");
}

#[test]
#[ignore = "usa o teclado, o mouse e a tela do Windows"]
fn abrir_e_fechar_a_selecao_nao_pisca_a_tela_de_preto() {
    // um fundo branco na tela toda: a seleção mostra esse branco escurecido (cinza claro); um
    // quadro preto é a janela aparecendo antes de ter sido desenhada
    let _white = WhiteScreen::show();
    std::thread::sleep(Duration::from_millis(400));
    let app = Capturo::start("piscar", true);
    let mut flashes = Vec::new();
    for round in 1..=3 {
        let watch = FlashWatch::start();
        let t_press = Instant::now();
        app.press_capture();
        app.wait_selection(&format!("a seleção abrir ({round}ª vez)"));
        std::thread::sleep(Duration::from_millis(300));
        let t_esc = Instant::now();
        keys(&[VK_ESCAPE]);
        app.wait_selection_closed(&format!("o Esc fechar a seleção ({round}ª vez)"));
        std::thread::sleep(Duration::from_millis(300));
        let (dark, samples, when) = watch.stop();
        let at: Vec<String> = when
            .iter()
            .map(|t| if *t < t_esc { format!("abrir+{}ms", (*t - t_press).as_millis()) } else { format!("esc+{}ms", (*t - t_esc).as_millis()) })
            .collect();
        eprintln!("{round}ª vez: {dark} quadros pretos em {samples} amostras: {}", at.join(" "));
        if dark > 0 {
            flashes.push(format!("{round}ª vez: {dark} de {samples} amostras pretas"));
        }
    }
    // terminar a captura arrastando (o clique) também fecha a seleção
    let watch = FlashWatch::start();
    app.press_capture();
    app.wait_selection("a seleção abrir (para arrastar)");
    drag((200, 200), (400, 330));
    app.wait_capture();
    app.wait_selection_closed("a seleção fechar depois de capturar");
    std::thread::sleep(Duration::from_millis(300));
    let (dark, samples, _) = watch.stop();
    eprintln!("arrastando: {dark} quadros pretos em {samples} amostras");
    if dark > 0 {
        flashes.push(format!("arrastando: {dark} de {samples} amostras pretas"));
    }
    assert!(flashes.is_empty(), "a tela piscou de preto: {}", flashes.join("; "));
}

/// Not a check: pictures of the video selection and of the recording bar, for a person to look
/// at. `CAPTURO_FOTOS=<pasta>` says where they go.
#[test]
#[ignore = "só gera fotos da gravação de vídeo para conferir o visual"]
fn fotos_da_gravacao_de_video() {
    let Some(dir) = std::env::var_os("CAPTURO_FOTOS").map(PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).unwrap();
    // the bar and the frame are normally left out of screenshots
    std::env::set_var("CAPTURO_MOSTRAR_EM_CAPTURAS", "1");
    let app = Capturo::start_with("fotos", true, |s| {
        s["shortcuts"]["record_video_region"] = "Ctrl+Alt+F10".into();
        s["video_system_audio"] = true.into();
        s["video_mic"] = false.into();
    });
    keys(&[VK_CONTROL, VK_MENU, VK_F10]);
    app.wait_selection("a seleção do vídeo abrir");
    drag((400, 250), (1100, 650));
    unsafe { SetCursorPos(1100, 650) };
    std::thread::sleep(Duration::from_millis(600));
    screenshot(&dir.join("1-selecao-video.png"));
    keys(&[VK_RETURN]);
    wait("a barra de gravação aparecer", Duration::from_secs(5), || app.window(RECBAR_TITLE).filter(|h| app.on_screen(*h)));
    std::thread::sleep(Duration::from_millis(1200));
    screenshot(&dir.join("2-gravando.png"));
    keys(&[VK_CONTROL, VK_MENU, VK_F10]);
    wait("o vídeo ser salvo", Duration::from_secs(10), || app.captures().into_iter().find(|p| p.extension().map(|e| e == "mp4").unwrap_or(false)));
}

/// The primary screen as a PNG.
fn screenshot(path: &Path) {
    use windows_sys::Win32::Graphics::Gdi::*;
    let (w, h) = screen_size();
    let mut px = vec![0u8; (w * h * 4) as usize];
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp as _);
        BitBlt(mem, 0, 0, w, h, screen, 0, 0, SRCCOPY | CAPTUREBLT);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        GetDIBits(mem, bmp, 0, h as u32, px.as_mut_ptr() as _, &mut info, DIB_RGB_COLORS);
        SelectObject(mem, old);
        DeleteObject(bmp as _);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
    }
    for p in px.chunks_mut(4) {
        p.swap(0, 2);
        p[3] = 255;
    }
    image::RgbaImage::from_raw(w as u32, h as u32, px).unwrap().save(path).unwrap();
}

/// A 12 s 1280x720 test video with sound (moving picture with a clock), made by FFmpeg, in a
/// fresh folder. None when FFmpeg is not installed.
fn test_video(name: &str) -> Option<(PathBuf, PathBuf)> {
    let ff = std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join(r"Microsoft\WinGet\Links\ffmpeg.exe")).filter(|p| p.is_file())?;
    let dir = std::env::temp_dir().join(format!("capturo-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let video = dir.join("teste.mp4");
    let ok = Command::new(&ff)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=24", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "12"])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-g", "48", "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&video)
        .status()
        .unwrap()
        .success();
    assert!(ok, "gerar o vídeo de teste");
    Some((dir, video))
}

/// #11: dragging the playhead shows the picture following the mouse, not a few frames a second.
#[test]
#[ignore = "usa o mouse e a tela do Windows (e o FFmpeg)"]
fn arrastar_na_linha_do_tempo_e_fluido() {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, SetForegroundWindow};
    let Some((dir, video)) = test_video("arraste") else {
        eprintln!("FFmpeg não encontrado: teste pulado");
        return;
    };
    dpi_aware();
    let profile = dir.join("perfil");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(profile.join("settings.json"), r#"{"hotkeys_enabled": false, "tray_hint_shown": true, "theme": "dark"}"#).unwrap();
    let mut child = launch(&profile, false).arg("--edit-video").arg(&video).spawn().unwrap();
    let pid = child.id();
    let main = wait("a janela do editor", Duration::from_secs(15), || top_windows().into_iter().find(|w| w.pid == pid && w.title == MAIN_TITLE && w.visible).map(|w| w.hwnd));
    // time to read the details and to fill the scrubbing frames (12 s decode in ~1.5 s)
    std::thread::sleep(Duration::from_secs(4));
    // in front for sure (Windows lets a program bring another forward right after a key press)
    wait("o editor ficar na frente", Duration::from_secs(5), || {
        keys(&[VK_MENU]);
        unsafe { SetForegroundWindow(main) };
        std::thread::sleep(Duration::from_millis(100));
        (unsafe { GetForegroundWindow() } == main).then_some(())
    });
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut origin = POINT { x: 0, y: 0 };
    let k = unsafe {
        GetClientRect(main, &mut rc);
        ClientToScreen(main, &mut origin);
        GetDpiForWindow(main) as f32 / 96.0
    };
    let s = |v: f32| (v * k).round() as i32;
    // the timeline is 82 points above the bottom; the picture is between the top bar and the controls
    let y_tl = origin.y + rc.bottom - s(82.0);
    let (x0, x1) = (origin.x + s(60.0), origin.x + rc.right - s(60.0));
    let pic = (origin.x + s(40.0), origin.y + s(80.0), rc.right - s(80.0), rc.bottom - s(280.0));
    let watch = FrameCounter::start(pic);
    unsafe { SetCursorPos(x0, y_tl) };
    std::thread::sleep(Duration::from_millis(200));
    send(&[mouse_button(MOUSEEVENTF_LEFTDOWN)]);
    for i in 1..=80 {
        unsafe { SetCursorPos(x0 + (x1 - x0) * i / 80, y_tl) };
        std::thread::sleep(Duration::from_millis(25));
    }
    send(&[mouse_button(MOUSEEVENTF_LEFTUP)]);
    std::thread::sleep(Duration::from_millis(300));
    let changes = watch.stop();
    let _ = child.kill();
    let _ = child.wait();
    // what the editor showed while dragging (its log in the test profile)
    let log = std::fs::read_to_string(profile.join("capturo.log")).unwrap_or_default();
    let cached = log.lines().filter(|l| l.contains("scrub cached")).count();
    let exact = log.lines().filter(|l| l.contains("scrub exact")).count();
    let _ = std::fs::remove_dir_all(&dir);
    eprintln!("arrastando 2 s: {cached} quadros do cache + {exact} exatos; a tela mudou {changes} vezes");
    assert!(cached + exact >= 40, "arraste pouco fluido: só {} quadros em 2 s", cached + exact);
}

/// Counts how many times a screen area changes (sampled small, as fast as it goes).
struct FrameCounter {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: std::thread::JoinHandle<u32>,
}

impl FrameCounter {
    fn start(area: (i32, i32, i32, i32)) -> FrameCounter {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || unsafe {
            use windows_sys::Win32::Graphics::Gdi::*;
            dpi_aware();
            let (x, y, aw, ah) = area;
            let (w, h) = (48i32, 27i32);
            let screen = GetDC(std::ptr::null_mut());
            let mem = CreateCompatibleDC(screen);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = w;
            info.bmiHeader.biHeight = -h;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(mem, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let old = SelectObject(mem, bmp as _);
            SetStretchBltMode(mem, COLORONCOLOR);
            let mut last: Vec<u8> = Vec::new();
            let mut changes = 0u32;
            while !flag.load(std::sync::atomic::Ordering::SeqCst) {
                StretchBlt(mem, 0, 0, w, h, screen, x, y, aw, ah, SRCCOPY);
                let px = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
                if !last.is_empty() && px != last {
                    changes += 1;
                }
                last = px;
                std::thread::sleep(Duration::from_millis(5));
            }
            SelectObject(mem, old);
            DeleteObject(bmp as _);
            DeleteDC(mem);
            ReleaseDC(std::ptr::null_mut(), screen);
            changes
        });
        FrameCounter { stop, thread }
    }

    fn stop(self) -> u32 {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        self.thread.join().unwrap()
    }
}

/// The video editor's engine on a generated video: cuts, crop, scale, sound and GIF.
#[test]
#[ignore = "precisa do FFmpeg instalado"]
fn editor_de_video_corta_recorta_e_exporta() {
    let Some((dir, video)) = test_video("editor") else {
        eprintln!("FFmpeg não encontrado: teste pulado");
        return;
    };
    let out = Command::new(env!("CARGO_BIN_EXE_capturo")).arg("--media-check").arg(&video).arg(dir.join("out")).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    eprintln!("{text}");
    assert!(text.contains("duration: 12.0, width: 1280, height: 720, fps: 24.0, has_audio: true"), "detalhes do vídeo");
    assert!(text.contains("thumbnails") && text.contains("16 of Some([96, 54])"), "miniaturas");
    assert!(text.contains("stream: 288 frames"), "todos os quadros na reprodução");
    // 12 s, sem 1 s em cada ponta e sem 2 s no meio; recortado 640x360 e reduzido a 240 de altura
    assert!(text.contains("result Some((8.0, 426, 240, true))"), "MP4 cortado, recortado, com som");
    assert!(text.contains("result Some((4.0, 480, 270, false))"), "GIF de 4 s, 480 px, sem som");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "usa o teclado, o mouse e a tela do Windows (e o FFmpeg)"]
fn video_mostra_a_area_para_ajustar_e_so_grava_depois_de_confirmar() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowDisplayAffinity, WDA_NONE};
    let app = Capturo::start_with("video", true, |s| {
        s["shortcuts"]["record_video_region"] = "Ctrl+Alt+F10".into();
        s["video_system_audio"] = false.into();
        s["video_mic"] = false.into();
    });
    let record_keys = || keys(&[VK_CONTROL, VK_MENU, VK_F10]);
    record_keys();
    app.wait_selection("a seleção do vídeo abrir");
    drag((300, 300), (700, 600));
    std::thread::sleep(Duration::from_millis(800));
    let sel = app.window(SELECTION_TITLE).expect("seleção");
    assert!(app.on_screen(sel), "depois de escolher a área, a seleção deveria continuar na tela para ajustar");
    assert!(app.window(RECBAR_TITLE).is_none(), "não deveria começar a gravar antes de confirmar");
    // a borda direita mais para a direita
    drag((701, 450), (801, 450));
    std::thread::sleep(Duration::from_millis(300));
    keys(&[VK_RETURN]);
    let bar = wait("a barra de gravação aparecer", Duration::from_secs(5), || app.window(RECBAR_TITLE).filter(|h| app.on_screen(*h)));
    wait("a moldura da área gravada aparecer", Duration::from_secs(3), || app.windows().into_iter().find(|w| w.class == "CapturoRecFrame" && w.visible));
    let frame = app.windows().into_iter().find(|w| w.class == "CapturoRecFrame").unwrap();
    let (l, t, r, b) = frame.rect;
    assert!((l - 297).abs() <= 3 && (t - 297).abs() <= 3 && (r - 804).abs() <= 4 && (b - 604).abs() <= 4, "moldura em {:?}, esperado ~(297, 297, 804, 604)", frame.rect);
    std::thread::sleep(Duration::from_millis(300));
    let mut affinity = 0u32;
    unsafe { GetWindowDisplayAffinity(bar, &mut affinity) };
    // embaixo da área ela já fica fora do vídeo; excluída das capturas, sumiria também do
    // acesso remoto (AnyDesk, RustDesk...), e de lá não daria para parar a gravação
    assert_eq!(affinity, WDA_NONE, "a barra embaixo da área deveria aparecer para o acesso remoto");
    std::thread::sleep(Duration::from_millis(1500));
    record_keys(); // o mesmo atalho para
    let video = wait("o vídeo ser salvo", Duration::from_secs(10), || app.captures().into_iter().find(|p| p.extension().map(|e| e == "mp4").unwrap_or(false)));
    assert!(std::fs::metadata(&video).map(|m| m.len()).unwrap_or(0) > 1000, "vídeo vazio");
    wait("a barra e a moldura sumirem", Duration::from_secs(4), || {
        (app.window(RECBAR_TITLE).map(|h| !app.on_screen(h)).unwrap_or(true) && !app.windows().iter().any(|w| w.class == "CapturoRecFrame" && w.visible)).then_some(())
    });
}

#[test]
#[ignore = "usa o teclado, o mouse e a tela do Windows"]
fn atalho_com_a_janela_aberta_e_esc_devolvem_a_janela() {
    let app = Capturo::start("janela", false);
    let main = app.window(MAIN_TITLE).unwrap();
    for round in 1..=2 {
        app.press_capture();
        app.wait_selection(&format!("a seleção abrir na frente, com o teclado ({round}ª vez)"));
        keys(&[VK_ESCAPE]);
        wait(&format!("a janela principal voltar depois do Esc ({round}ª vez)"), Duration::from_secs(4), || {
            (app.on_screen(main) && app.window(SELECTION_TITLE).map(|s| !app.on_screen(s)).unwrap_or(true)).then_some(())
        });
    }
}

#[test]
#[ignore = "usa o teclado, o mouse e a tela do Windows"]
fn arrastar_na_selecao_salva_a_area() {
    let app = Capturo::start("arrastar", true);
    app.press_capture();
    app.wait_selection("a seleção abrir");
    drag((200, 200), (400, 330));
    let (w, h) = app.wait_capture();
    assert!((199..=203).contains(&w) && (129..=133).contains(&h), "tamanho {w}x{h}, esperado ~201x131");
    app.wait_selection_closed("a seleção fechar depois de capturar");
}

#[test]
#[ignore = "usa o teclado, o mouse e a tela do Windows"]
fn enter_na_selecao_captura_a_tela_inteira() {
    let app = Capturo::start("enter", true);
    app.press_capture();
    app.wait_selection("a seleção abrir");
    unsafe { SetCursorPos(50, 50) };
    keys(&[VK_RETURN]);
    let (w, h) = app.wait_capture();
    let (sw, sh) = screen_size();
    assert_eq!((w as i32, h as i32), (sw, sh), "a tela inteira (monitor principal)");
    app.wait_selection_closed("a seleção fechar depois de capturar");
}

#[test]
#[ignore = "usa o teclado, o mouse e a tela do Windows"]
fn capturar_da_bandeja_com_galeria_mostra_a_janela() {
    let app = Capturo::start_with("galeria", true, |s| s["after_capture"] = "Gallery".into());
    let main = app.window(MAIN_TITLE).unwrap();
    app.press_capture();
    app.wait_selection("a seleção abrir");
    drag((200, 200), (300, 300));
    app.wait_capture();
    wait("a janela principal aparecer na frente com a captura", Duration::from_secs(4), || {
        (app.on_screen(main) && unsafe { GetForegroundWindow() } == main).then_some(())
    });
    assert!(app.in_taskbar(), "com a galeria na tela, o Capturo deveria estar na barra de tarefas");
    app.wait_selection_closed("a seleção fechar");
}

#[test]
#[ignore = "usa o teclado, o mouse e a tela do Windows"]
fn abrir_de_novo_com_o_capturo_na_bandeja_mostra_a_janela() {
    let app = Capturo::start("segunda", true);
    let main = app.window(MAIN_TITLE).unwrap();
    let mut second = launch(&app.profile, false).spawn().expect("segundo capturo.exe");
    let status = wait("o segundo Capturo encerrar", Duration::from_secs(5), || second.try_wait().unwrap());
    assert!(status.success(), "o segundo Capturo deveria só avisar o primeiro e sair");
    wait("a janela do primeiro Capturo aparecer", Duration::from_secs(4), || app.on_screen(main).then_some(()));
    assert!(app.in_taskbar(), "aberta pelo exe, a janela deveria estar na barra de tarefas");
}
