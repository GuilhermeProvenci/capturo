//! System-wide hotkeys. Defaults follow the original (PrintScreen family, see MECHANICS.md);
//! the keys themselves come from the settings (shortcuts.rs).

use crate::app::CaptureMode;
use crate::shortcuts::{self, Group};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HotAction {
    Capture(CaptureMode),
    ShowGallery,
}

pub fn hot_action(id: &str) -> Option<HotAction> {
    Some(match id {
        "capture_region" => HotAction::Capture(CaptureMode::Region),
        "capture_window" => HotAction::Capture(CaptureMode::ActiveWindow),
        "capture_last" => HotAction::Capture(CaptureMode::LastRegion),
        "capture_full" => HotAction::Capture(CaptureMode::FullScreen),
        "capture_delayed" => HotAction::Capture(CaptureMode::Delayed),
        "color_picker" => HotAction::Capture(CaptureMode::Color),
        "record_video" => HotAction::Capture(CaptureMode::Video),
        "record_video_region" => HotAction::Capture(CaptureMode::VideoRegion),
        "show_gallery" => HotAction::ShowGallery,
        _ => return None,
    })
}

pub struct Binding {
    pub id: &'static str,
    pub action: HotAction,
    pub hotkey: HotKey,
    pub ok: bool,
}

pub struct Hotkeys {
    _manager: GlobalHotKeyManager,
    pub bindings: Vec<Binding>,
    rx: Receiver<GlobalHotKeyEvent>,
}

impl Hotkeys {
    pub fn register(ctx: &egui::Context, overrides: &BTreeMap<String, String>) -> Result<Hotkeys, String> {
        let manager = GlobalHotKeyManager::new().map_err(|e| e.to_string())?;
        let mut bindings = Vec::new();
        for a in shortcuts::ACTIONS.iter().filter(|a| a.group == Group::Global) {
            let (Some(action), Some(hotkey)) = (hot_action(a.id), shortcuts::combo(overrides, a.id).hotkey()) else { continue };
            // the same keys twice: only the first one is registered
            if bindings.iter().any(|b: &Binding| b.hotkey.id() == hotkey.id()) {
                continue;
            }
            let ok = manager.register(hotkey).is_ok();
            bindings.push(Binding { id: a.id, action, hotkey, ok });
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        let actions: Vec<(u32, HotAction)> = bindings.iter().map(|b| (b.hotkey.id(), b.action)).collect();
        GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
            crate::trace!("hotkey {} {:?}", ev.id(), ev.state());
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

    /// Registered, but taken by another program.
    pub fn failed(&self, id: &str) -> bool {
        self.bindings.iter().any(|b| b.id == id && !b.ok)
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
