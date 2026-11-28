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
    VK_F9, VK_MENU, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowLongW, GWL_EXSTYLE, WS_EX_TOOLWINDOW, GetSystemMetrics, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetCursorPos, SM_CXSCREEN,
    SM_CYSCREEN,
};

const MAIN_TITLE: &str = "Capturo";
const SELECTION_TITLE: &str = "Capturo — seleção";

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
