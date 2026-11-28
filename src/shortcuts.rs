//! Every keyboard shortcut of the program, with its default, and how a user-chosen one is
//! stored ("Ctrl+Shift+PrintScreen"), shown ("Ctrl + Shift + Print Screen") and matched
//! (a system-wide hotkey, or a key press inside the window).

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    /// Registered with Windows: work while any program has focus.
    Global,
    /// While choosing the area to capture.
    Selection,
    /// Inside the editor window.
    Editor,
}

impl Group {
    pub const ALL: [Group; 3] = [Group::Global, Group::Selection, Group::Editor];
    pub fn title(self) -> &'static str {
        match self {
            Group::Global => "Globais (em qualquer programa)",
            Group::Selection => "Na seleção de área",
            Group::Editor => "No editor",
        }
    }
}

pub struct Action {
    pub id: &'static str,
    pub group: Group,
    pub label: &'static str,
    /// Empty: no shortcut unless the user picks one.
    pub default: &'static str,
}

const fn act(id: &'static str, group: Group, label: &'static str, default: &'static str) -> Action {
    Action { id, group, label, default }
}

use Group::{Editor as E, Global as G, Selection as S};

pub const ACTIONS: &[Action] = &[
    act("capture_region", G, "Capturar uma área", "PrintScreen"),
    act("capture_window", G, "Capturar a janela ativa", "Alt+PrintScreen"),
    act("capture_last", G, "Capturar a última área", "Shift+PrintScreen"),
    act("capture_full", G, "Capturar a tela inteira", "Ctrl+Shift+Alt+PrintScreen"),
    act("capture_delayed", G, "Capturar com atraso", ""),
    act("color_picker", G, "Conta-gotas", ""),
    act("record_video", G, "Gravar / parar vídeo da tela", "Ctrl+PrintScreen"),
    act("record_video_region", G, "Gravar vídeo de uma área", "Ctrl+Shift+PrintScreen"),
    act("show_gallery", G, "Abrir a galeria", "Win+PrintScreen"),
    act("selection_cancel", S, "Cancelar", "Escape"),
    act("selection_full", S, "Capturar a tela inteira", "Enter"),
    act("undo", E, "Desfazer", "Ctrl+Z"),
    act("redo", E, "Refazer", "Ctrl+Y"),
    act("redo_alt", E, "Refazer (outra tecla)", "Ctrl+Shift+Z"),
    act("save", E, "Salvar", "Ctrl+S"),
    act("copy", E, "Copiar a imagem", "Ctrl+C"),
    act("zoom_reset", E, "Tamanho real", "Ctrl+0"),
    act("delete", E, "Apagar a anotação selecionada", "Delete"),
    act("delete_alt", E, "Apagar (outra tecla)", "Backspace"),
    act("apply_crop", E, "Aplicar o recorte", "Enter"),
    act("cancel", E, "Cancelar / voltar para a galeria", "Escape"),
    act("tool_select", E, "Ferramenta: Selecionar", "V"),
    act("tool_arrow", E, "Ferramenta: Seta", "A"),
    act("tool_line", E, "Ferramenta: Linha", "L"),
    act("tool_rect", E, "Ferramenta: Retângulo", "R"),
    act("tool_ellipse", E, "Ferramenta: Elipse", "E"),
    act("tool_text", E, "Ferramenta: Texto", "T"),
    act("tool_number", E, "Ferramenta: Numeração", "N"),
    act("tool_highlight", E, "Ferramenta: Marca-texto", "H"),
    act("tool_blur", E, "Ferramenta: Desfocar", "B"),
    act("tool_pen", E, "Ferramenta: Caneta", "P"),
    act("tool_magnifier", E, "Ferramenta: Lupa", "M"),
    act("tool_crop", E, "Ferramenta: Recortar", "C"),
];

pub fn action(id: &str) -> &'static Action {
    ACTIONS.iter().find(|a| a.id == id).unwrap_or_else(|| panic!("unknown shortcut {id}"))
}

pub struct KeyDef {
    /// Stored in the settings file.
    pub name: String,
    /// Shown to the user.
    pub label: String,
    pub code: Code,
    /// None: Windows gives this key to the program only as a system-wide hotkey.
    pub egui: Option<egui::Key>,
}

pub fn keys() -> &'static [KeyDef] {
    static KEYS: OnceLock<Vec<KeyDef>> = OnceLock::new();
    KEYS.get_or_init(|| {
        let mut v = Vec::new();
        let mut add = |name: &str, label: &str, code: &str, egui_name: &str| {
            let code = Code::from_str(code).expect("key code");
            v.push(KeyDef { name: name.into(), label: label.into(), code, egui: egui::Key::from_name(egui_name) });
        };
        add("PrintScreen", "Print Screen", "PrintScreen", "");
        add("Pause", "Pause", "Pause", "");
        add("ScrollLock", "Scroll Lock", "ScrollLock", "");
        for c in 'A'..='Z' {
            let s = c.to_string();
            add(&s, &s, &format!("Key{c}"), &s);
        }
        for d in 0..=9 {
            let s = d.to_string();
            add(&s, &s, &format!("Digit{d}"), &s);
        }
        for f in 1..=24 {
            let s = format!("F{f}");
            add(&s, &s, &s, &s);
        }
        for (name, label, code) in [
            ("Escape", "Esc", "Escape"),
            ("Enter", "Enter", "Enter"),
            ("Space", "Espaço", "Space"),
            ("Tab", "Tab", "Tab"),
            ("Backspace", "Backspace", "Backspace"),
            ("Delete", "Delete", "Delete"),
            ("Insert", "Insert", "Insert"),
            ("Home", "Home", "Home"),
            ("End", "End", "End"),
            ("PageUp", "Page Up", "PageUp"),
            ("PageDown", "Page Down", "PageDown"),
            ("ArrowLeft", "←", "ArrowLeft"),
            ("ArrowRight", "→", "ArrowRight"),
            ("ArrowUp", "↑", "ArrowUp"),
            ("ArrowDown", "↓", "ArrowDown"),
        ] {
            add(name, label, code, name);
        }
        v
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Combo {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
    /// Index into `keys()`; None means "no shortcut".
    pub key: Option<usize>,
}

impl Combo {
    pub fn parse(s: &str) -> Combo {
        let mut c = Combo::default();
        for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => c.ctrl = true,
                "shift" => c.shift = true,
                "alt" => c.alt = true,
                "win" | "super" | "meta" => c.win = true,
                _ => c.key = keys().iter().position(|k| k.name.eq_ignore_ascii_case(part)),
            }
        }
        if c.key.is_none() {
            return Combo::default();
        }
        c
    }

    fn parts(&self, key_text: impl Fn(&KeyDef) -> &str) -> Vec<String> {
        let Some(k) = self.key.and_then(|i| keys().get(i)) else { return Vec::new() };
        let mut p = Vec::new();
        for (on, name) in [(self.ctrl, "Ctrl"), (self.shift, "Shift"), (self.alt, "Alt"), (self.win, "Win")] {
            if on {
                p.push(name.to_string());
            }
        }
        p.push(key_text(k).to_string());
        p
    }

    /// The text kept in the settings file ("" for none).
    pub fn store(&self) -> String {
        self.parts(|k| &k.name).join("+")
    }

    /// The text shown to the user.
    pub fn label(&self) -> String {
        let p = self.parts(|k| &k.label);
        if p.is_empty() {
            "—".into()
        } else {
            p.join(" + ")
        }
    }

    pub fn is_set(&self) -> bool {
        self.key.is_some()
    }

    pub fn hotkey(&self) -> Option<HotKey> {
        let k = keys().get(self.key?)?;
        let mut m = Modifiers::empty();
        for (on, flag) in [(self.ctrl, Modifiers::CONTROL), (self.shift, Modifiers::SHIFT), (self.alt, Modifiers::ALT), (self.win, Modifiers::META)] {
            if on {
                m |= flag;
            }
        }
        Some(HotKey::new(if m.is_empty() { None } else { Some(m) }, k.code))
    }

    /// Pressed in this frame, inside the program's window (exact modifiers).
    pub fn pressed(&self, ctx: &egui::Context) -> bool {
        let Some(key) = self.key.and_then(|i| keys().get(i)).and_then(|k| k.egui) else { return false };
        if self.win {
            return false; // egui does not report the Windows key
        }
        ctx.input(|i| {
            // egui turns the clipboard keys into Copy/Cut events instead of key presses
            let (m, ins, del) = (i.modifiers, key == egui::Key::Insert, key == egui::Key::Delete);
            let copy = (key == egui::Key::C || ins) && self.ctrl && !self.shift && !self.alt;
            let cut = (key == egui::Key::X && self.ctrl && !self.shift && !self.alt) || (del && self.shift && !self.ctrl && !self.alt);
            if copy {
                return i.events.iter().any(|e| matches!(e, egui::Event::Copy));
            }
            if cut {
                return i.events.iter().any(|e| matches!(e, egui::Event::Cut));
            }
            m.ctrl == self.ctrl && m.shift == self.shift && m.alt == self.alt && i.key_pressed(key)
        })
    }
}

/// The user's choices on top of the defaults.
pub fn combo(overrides: &BTreeMap<String, String>, id: &str) -> Combo {
    match overrides.get(id) {
        Some(s) => Combo::parse(s),
        None => Combo::parse(action(id).default),
    }
}

/// Text for a tooltip or a help line: the key, or "sem atalho".
pub fn label(overrides: &BTreeMap<String, String>, id: &str) -> String {
    let c = combo(overrides, id);
    if c.is_set() {
        c.label()
    } else {
        "sem atalho".into()
    }
}

/// Stores a choice; one equal to the default is not stored, so later default changes apply.
pub fn set(overrides: &mut BTreeMap<String, String>, id: &str, c: Combo) {
    if c == Combo::parse(action(id).default) {
        overrides.remove(id);
    } else {
        overrides.insert(id.to_string(), c.store());
    }
}

/// Other action of the same group (the editor and the selection share none with the global
/// ones) that uses the same keys.
pub fn conflict(overrides: &BTreeMap<String, String>, id: &str) -> Option<&'static Action> {
    let me = action(id);
    let c = combo(overrides, id);
    if !c.is_set() {
        return None;
    }
    ACTIONS.iter().find(|a| a.id != id && a.group == me.group && combo(overrides, a.id) == c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_parse() {
        for a in ACTIONS {
            let c = Combo::parse(a.default);
            assert_eq!(c.is_set(), !a.default.is_empty(), "{}", a.id);
            assert_eq!(c.store(), a.default, "{}", a.id);
            if a.group != Group::Global && c.is_set() {
                assert!(keys()[c.key.unwrap()].egui.is_some(), "{}", a.id);
            }
        }
    }

    #[test]
    fn defaults_have_no_conflicts() {
        let none = BTreeMap::new();
        for a in ACTIONS {
            assert!(conflict(&none, a.id).is_none(), "{}", a.id);
        }
    }

    #[test]
    fn round_trip() {
        let c = Combo::parse("ctrl + alt + f9");
        assert_eq!(c.store(), "Ctrl+Alt+F9");
        assert_eq!(c.label(), "Ctrl + Alt + F9");
        assert_eq!(Combo::parse("Ctrl+Nothing"), Combo::default());
    }
}
