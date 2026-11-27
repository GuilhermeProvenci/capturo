//! System-wide hotkeys, with the original's defaults (PrintScreen family, see MECHANICS.md).

use crate::app::CaptureMode;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::mpsc::{channel, Receiver};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HotAction {
    Capture(CaptureMode),
    ShowGallery,
}

pub struct Binding {
    pub label: &'static str,
    pub keys: &'static str,
    pub action: HotAction,
    pub hotkey: HotKey,
    pub ok: bool,
}

pub struct Hotkeys {
    _manager: GlobalHotKeyManager,
    pub bindings: Vec<Binding>,
    rx: Receiver<GlobalHotKeyEvent>,
}

pub fn default_bindings() -> Vec<(&'static str, &'static str, HotAction, Option<Modifiers>)> {
    let ps = None;
    vec![
        ("Área da tela", "Print Screen", HotAction::Capture(CaptureMode::Region), ps),
        ("Janela ativa", "Alt + Print Screen", HotAction::Capture(CaptureMode::ActiveWindow), Some(Modifiers::ALT)),
        ("Última região", "Shift + Print Screen", HotAction::Capture(CaptureMode::LastRegion), Some(Modifiers::SHIFT)),
        ("Tela inteira", "Ctrl + Shift + Alt + Print Screen", HotAction::Capture(CaptureMode::FullScreen), Some(Modifiers::CONTROL | Modifiers::SHIFT | Modifiers::ALT)),
        ("Gravar vídeo da tela", "Ctrl + Print Screen", HotAction::Capture(CaptureMode::Video), Some(Modifiers::CONTROL)),
        ("Gravar vídeo de uma área", "Ctrl + Shift + Print Screen", HotAction::Capture(CaptureMode::VideoRegion), Some(Modifiers::CONTROL | Modifiers::SHIFT)),
        ("Abrir a galeria", "Win + Print Screen", HotAction::ShowGallery, Some(Modifiers::META)),
    ]
}

impl Hotkeys {
    pub fn register(ctx: &egui::Context) -> Result<Hotkeys, String> {
        let manager = GlobalHotKeyManager::new().map_err(|e| e.to_string())?;
        let mut bindings = Vec::new();
        for (label, keys, action, mods) in default_bindings() {
            let hotkey = HotKey::new(mods, Code::PrintScreen);
            let ok = manager.register(hotkey).is_ok();
            bindings.push(Binding { label, keys, action, hotkey, ok });
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        let actions: Vec<(u32, HotAction)> = bindings.iter().map(|b| (b.hotkey.id(), b.action)).collect();
        GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
            if ev.state() == HotKeyState::Pressed {
                // the window may be hidden in the tray, where it runs no frames: wake it first
                let capture = actions.iter().find(|(id, _)| *id == ev.id()).map(|(_, a)| matches!(a, HotAction::Capture(_)));
                if let Some(capture) = capture {
                    crate::tray::wake(capture);
                }
            }
            let _ = tx.send(ev);
            ctx.request_repaint();
        }));
        Ok(Hotkeys { _manager: manager, bindings, rx })
    }

    pub fn poll(&self) -> Vec<HotAction> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            if ev.state() != HotKeyState::Pressed {
                continue;
            }
            if let Some(b) = self.bindings.iter().find(|b| b.hotkey.id() == ev.id()) {
                out.push(b.action);
            }
        }
        out
    }
}
