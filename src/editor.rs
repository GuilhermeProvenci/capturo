//! Image editor: tools on the left, properties on the right, the picture in the middle.

use crate::render::{self, NumberStyle, Shape, ShapeKind, Style, Tool};
use crate::settings::Settings;
use crate::shortcuts;
use crate::ui_kit::{self, icon_button, Icon, ACCENT, DANGER};
use ab_glyph::FontArc;
use egui::{pos2, vec2, Align2, Color32, Context, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2};
use image::RgbaImage;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone)]
struct Snapshot {
    base: Arc<RgbaImage>,
    shapes: Vec<Shape>,
}

enum Drag {
    None,
    Create,
    Move { last: Pos2, pushed: bool },
    Handle { idx: usize, handle: usize, pushed: bool },
    Crop { start: Pos2 },
}

pub enum EditorEvent {
    Close,
    Saved(PathBuf),
    Toast(String),
}

pub struct Editor {
    pub path: Option<PathBuf>,
    base: Arc<RgbaImage>,
    shapes: Vec<Shape>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    pub tool: Tool,
    styles: HashMap<Tool, Style>,
    selected: Option<usize>,
    drag: Drag,
    editing: Option<usize>,
    focus_text: bool,
    crop: Option<Rect>,
    zoom: Option<f32>,
    last_scale: f32,
    tex: Option<TextureHandle>,
    dirty: bool,
    /// The picture with the shapes that did not change lately already drawn on it.
    baked: Option<Baked>,
    pub modified: bool,
    font: FontArc,
    next_number: u32,
    prop_armed: bool,
    resize_open: bool,
    resize_pct: u32,
    confirm_close: bool,
    /// The user's shortcuts (a copy of settings.shortcuts), for the help texts.
    keys: BTreeMap<String, String>,
}

/// Shapes drawn once and kept: while one shape is drawn or moved, only it (and those above
/// it) are drawn again each frame, not every arrow and its blurred shadow.
struct Baked {
    base: Arc<RgbaImage>,
    shapes: Vec<Shape>,
    pm: tiny_skia::Pixmap,
}

impl Editor {
    /// The picture with every shape but `skip` (the text being typed), drawn from the cache.
    fn render_cached(&mut self) -> tiny_skia::Pixmap {
        let stop = self.editing.unwrap_or(usize::MAX).min(self.shapes.len());
        // how many leading shapes are unchanged since the last frame: those go in the cache
        let keep = match &self.baked {
            Some(b) if Arc::ptr_eq(&b.base, &self.base) => b.shapes.iter().zip(&self.shapes[..stop]).take_while(|(x, y)| x == y).count(),
            _ => 0,
        };
        // the shape being drawn, moved or restyled is the selected one (a new one is the last):
        // everything below it goes in the cache, it and those above are drawn each frame
        let hot = self.selected.unwrap_or(usize::MAX).min(stop.saturating_sub(1));
        let want = hot.max(keep);
        let reuse = matches!(&self.baked, Some(b) if Arc::ptr_eq(&b.base, &self.base) && b.shapes.len() == keep);
        if !reuse {
            // start over from the cache's prefix that is still right, or from the bare picture
            self.baked = Some(Baked { base: self.base.clone(), shapes: Vec::new(), pm: render::pixmap_from_rgba(&self.base) });
            if keep > 0 {
                let b = self.baked.as_mut().unwrap();
                for s in &self.shapes[..keep] {
                    render::draw_shape(&mut b.pm, s, &self.font);
                }
                b.shapes.extend_from_slice(&self.shapes[..keep]);
            }
        }
        let b = self.baked.as_mut().unwrap();
        for s in &self.shapes[b.shapes.len()..want] {
            render::draw_shape(&mut b.pm, s, &self.font);
        }
        b.shapes.extend_from_slice(&self.shapes[b.shapes.len()..want]);
        let mut pm = b.pm.clone();
        for (i, s) in self.shapes.iter().enumerate().skip(want) {
            if Some(i) != self.editing {
                render::draw_shape(&mut pm, s, &self.font);
            }
        }
        pm
    }
}

const PALETTE: [Color32; 10] = [
    Color32::from_rgb(255, 0, 0),
    Color32::from_rgb(255, 140, 0),
    Color32::from_rgb(255, 255, 0),
    Color32::from_rgb(34, 177, 76),
    Color32::from_rgb(0, 162, 232),
    Color32::from_rgb(47, 111, 235),
    Color32::from_rgb(140, 60, 200),
    Color32::from_rgb(255, 255, 255),
    Color32::from_rgb(128, 128, 128),
    Color32::from_rgb(0, 0, 0),
];

fn kind_for(tool: Tool) -> Option<ShapeKind> {
    Some(match tool {
        Tool::Arrow => ShapeKind::Arrow,
        Tool::Line => ShapeKind::Line,
        Tool::Rect => ShapeKind::Rect,
        Tool::Ellipse => ShapeKind::Ellipse,
        Tool::Text => ShapeKind::Text,
        Tool::Number => ShapeKind::Number,
        Tool::Highlight => ShapeKind::Highlight,
        Tool::Blur => ShapeKind::Blur,
        Tool::Pen => ShapeKind::Pen,
        Tool::Magnifier => ShapeKind::Magnifier,
        Tool::Select | Tool::Crop => return None,
    })
}

fn tool_for(kind: ShapeKind) -> Tool {
    match kind {
        ShapeKind::Arrow => Tool::Arrow,
        ShapeKind::Line => Tool::Line,
        ShapeKind::Rect => Tool::Rect,
        ShapeKind::Ellipse => Tool::Ellipse,
        ShapeKind::Text => Tool::Text,
        ShapeKind::Number => Tool::Number,
        ShapeKind::Highlight => Tool::Highlight,
        ShapeKind::Blur => Tool::Blur,
        ShapeKind::Pen => Tool::Pen,
        ShapeKind::Magnifier => Tool::Magnifier,
    }
}

pub fn load_font() -> FontArc {
    // TextDrawableSettings: Arial 14, fallback Microsoft Sans Serif
    for f in ["arial.ttf", "micross.ttf", "segoeui.ttf"] {
        let p = PathBuf::from(r"C:\Windows\Fonts").join(f);
        if let Ok(bytes) = std::fs::read(&p) {
            if let Ok(font) = FontArc::try_from_vec(bytes) {
                return font;
            }
        }
    }
    let defs = egui::FontDefinitions::default();
    let data = defs.font_data.get("Ubuntu-Light").or_else(|| defs.font_data.values().next()).expect("font");
    FontArc::try_from_vec(data.font.to_vec()).expect("font")
}

impl Editor {
    pub fn new(base: RgbaImage, path: Option<PathBuf>, font: FontArc) -> Editor {
        let styles = Tool::ALL.iter().map(|t| (*t, Style::for_tool(*t))).collect();
        Editor {
            path,
            base: Arc::new(base),
            shapes: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            tool: Tool::Arrow,
            styles,
            selected: None,
            drag: Drag::None,
            editing: None,
            focus_text: false,
            crop: None,
            zoom: None,
            last_scale: 1.0,
            tex: None,
            dirty: true,
            baked: None,
            modified: false,
            font,
            next_number: 1,
            prop_armed: false,
            resize_open: false,
            resize_pct: 100, // ResizeSettings percentage = 100
            confirm_close: false,
            keys: BTreeMap::new(),
        }
    }

    pub fn open(path: &Path, font: FontArc) -> Result<Editor, String> {
        let img = image::open(path).map_err(|e| e.to_string())?.to_rgba8();
        Ok(Editor::new(img, Some(path.to_path_buf()), font))
    }

    /// Adds a few sample annotations (used for the demo screenshot).
    pub fn add_demo_shapes(&mut self) {
        let (w, h) = (self.base.width() as f32, self.base.height() as f32);
        let mut s = Shape::new(ShapeKind::Rect, pos2(w * 0.12, h * 0.18), Style::for_tool(Tool::Rect));
        s.b = pos2(w * 0.5, h * 0.5);
        self.shapes.push(s);
        let mut a = Shape::new(ShapeKind::Arrow, pos2(w * 0.78, h * 0.78), Style::for_tool(Tool::Arrow));
        a.b = pos2(w * 0.52, h * 0.52);
        self.shapes.push(a);
        let n = Shape::new(ShapeKind::Number, pos2(w * 0.12, h * 0.18), Style::for_tool(Tool::Number));
        self.shapes.push(n);
        let mut t = Shape::new(ShapeKind::Text, pos2(w * 0.55, h * 0.8), Style::for_tool(Tool::Text));
        t.text = "Clique aqui".into();
        self.shapes.push(t);
        let mut b = Shape::new(ShapeKind::Blur, pos2(w * 0.6, h * 0.12), Style::for_tool(Tool::Blur));
        b.b = pos2(w * 0.9, h * 0.3);
        self.shapes.push(b);
        self.next_number = 2;
        self.dirty = true;
    }

    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Nova captura".into())
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot { base: self.base.clone(), shapes: self.shapes.clone() }
    }

    fn push_undo(&mut self) {
        self.undo.push(self.snapshot());
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.modified = true;
    }

    fn undo(&mut self) {
        self.commit_text();
        if let Some(s) = self.undo.pop() {
            self.redo.push(self.snapshot());
            self.base = s.base;
            self.shapes = s.shapes;
            self.selected = None;
            self.dirty = true;
            self.modified = true;
        }
    }

    fn redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            self.undo.push(self.snapshot());
            self.base = s.base;
            self.shapes = s.shapes;
            self.selected = None;
            self.dirty = true;
            self.modified = true;
        }
    }

    fn commit_text(&mut self) {
        if let Some(i) = self.editing.take() {
            if i < self.shapes.len() && self.shapes[i].text.trim().is_empty() {
                self.shapes.remove(i);
                self.selected = None;
            }
            self.dirty = true;
        }
    }

    fn delete_selected(&mut self) {
        if let Some(i) = self.selected.take() {
            if i < self.shapes.len() {
                self.push_undo();
                self.shapes.remove(i);
                self.editing = None;
                self.dirty = true;
            }
        }
    }

    pub fn flatten(&self) -> RgbaImage {
        render::rgba_from_pixmap(&render::render(&self.base, &self.shapes, &self.font, None))
    }

    pub fn save_to(&mut self, path: &Path, settings: &Settings) -> Result<(), String> {
        self.commit_text();
        let img = self.flatten();
        // keep the untouched capture once, so an edit can always be undone from disk
        if path.exists() && self.path.as_deref() == Some(path) {
            if let Some(dir) = path.parent() {
                let orig_dir = dir.join(".originals");
                let orig = orig_dir.join(path.file_name().unwrap_or_default());
                if !orig.exists() {
                    let _ = std::fs::create_dir_all(&orig_dir);
                    let _ = std::fs::copy(path, &orig);
                    #[cfg(windows)]
                    {
                        let _ = std::process::Command::new("attrib").arg("+h").arg(&orig_dir).status();
                    }
                }
            }
        }
        save_image(&img, path, settings.jpeg_quality)?;
        self.path = Some(path.to_path_buf());
        self.modified = false;
        Ok(())
    }

    fn copy_to_clipboard(&mut self) -> Result<(), String> {
        self.commit_text();
        copy_image(&self.flatten())
    }

    fn apply_crop(&mut self) {
        let Some(r) = self.crop.take() else { return };
        let (w, h) = (self.base.width() as f32, self.base.height() as f32);
        let r = r.intersect(Rect::from_min_size(Pos2::ZERO, vec2(w, h)));
        if r.width() < 2.0 || r.height() < 2.0 {
            return;
        }
        self.push_undo();
        let (x, y) = (r.min.x.round() as u32, r.min.y.round() as u32);
        let (cw, ch) = (r.width().round() as u32, r.height().round() as u32);
        let cropped = image::imageops::crop_imm(self.base.as_ref(), x, y, cw.min(self.base.width() - x), ch.min(self.base.height() - y)).to_image();
        self.base = Arc::new(cropped);
        let d = vec2(-(x as f32), -(y as f32));
        for s in &mut self.shapes {
            s.translate(d);
        }
        self.dirty = true;
        self.tool = Tool::Select;
    }

    fn apply_resize(&mut self, pct: u32) {
        if pct == 100 {
            return;
        }
        self.push_undo();
        let s = pct as f32 / 100.0;
        let nw = ((self.base.width() as f32 * s).round() as u32).max(1);
        let nh = ((self.base.height() as f32 * s).round() as u32).max(1);
        let resized = image::imageops::resize(self.base.as_ref(), nw, nh, image::imageops::FilterType::Lanczos3);
        self.base = Arc::new(resized);
        for sh in &mut self.shapes {
            sh.scale(s);
        }
        self.dirty = true;
    }

    fn apply_frame(&mut self) {
        self.commit_text();
        self.push_undo();
        let flat = self.flatten();
        self.base = Arc::new(render::apply_frame(&flat));
        self.shapes.clear();
        self.selected = None;
        self.dirty = true;
    }

    // ------------------------------------------------------------------ UI

    pub fn ui(&mut self, ctx: &Context, settings: &Settings) -> Vec<EditorEvent> {
        let mut events = Vec::new();
        let pal = ui_kit::palette(settings.dark_mode);
        if self.keys != settings.shortcuts {
            self.keys = settings.shortcuts.clone();
        }
        self.shortcuts(ctx, settings, &mut events);

        if self.dirty {
            let pm = self.render_cached();
            let ci = egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data());
            match &mut self.tex {
                Some(t) => t.set(ci, TextureOptions::LINEAR),
                None => self.tex = Some(ctx.load_texture("editor", ci, TextureOptions::LINEAR)),
            }
            self.dirty = false;
        }

        // top bar
        egui::TopBottomPanel::top("editor-top")
            .frame(egui::Frame::new().fill(pal.panel).inner_margin(egui::Margin::symmetric(12, 8)).stroke(Stroke::new(1.0, pal.border)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if icon_button(ui, Icon::Back, &format!("Voltar para a galeria ({})", shortcuts::label(&settings.shortcuts, "cancel")), false, 34.0).clicked() {
                        self.request_close(&mut events);
                    }
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let star = if self.modified { " •" } else { "" };
                        ui.label(egui::RichText::new(format!("{}{star}", self.title())).size(15.0).strong());
                        ui.label(egui::RichText::new(format!("{} × {} px", self.base.width(), self.base.height())).size(12.0).color(pal.muted));
                    });
                    ui.add_space(16.0);
                    separator(ui, &pal);
                    if icon_button(ui, Icon::Undo, &format!("Desfazer ({})", shortcuts::label(&settings.shortcuts, "undo")), false, 34.0).clicked() {
                        self.undo();
                    }
                    if icon_button(ui, Icon::Redo, &format!("Refazer ({})", shortcuts::label(&settings.shortcuts, "redo")), false, 34.0).clicked() {
                        self.redo();
                    }
                    separator(ui, &pal);
                    if icon_button(ui, Icon::Minus, "Diminuir zoom", false, 34.0).clicked() {
                        self.zoom = Some((self.last_scale / 1.25).max(0.1));
                    }
                    let pct = format!("{:.0}%", self.last_scale * 100.0);
                    if ui.add(egui::Button::new(egui::RichText::new(pct).size(13.0)).frame(false).min_size(vec2(52.0, 30.0))).on_hover_text(format!("Tamanho real ({})", shortcuts::label(&settings.shortcuts, "zoom_reset"))).clicked() {
                        self.zoom = Some(1.0);
                    }
                    if icon_button(ui, Icon::Plus, "Aumentar zoom", false, 34.0).clicked() {
                        self.zoom = Some((self.last_scale * 1.25).min(8.0));
                    }
                    if icon_button(ui, Icon::Fit, "Ajustar à janela", self.zoom.is_none(), 34.0).clicked() {
                        self.zoom = None;
                    }
                    separator(ui, &pal);
                    if icon_button(ui, Icon::Resize, "Redimensionar…", self.resize_open, 34.0).clicked() {
                        self.resize_open = !self.resize_open;
                    }
                    if icon_button(ui, Icon::Frame, "Moldura com cantos arredondados e sombra", false, 34.0).clicked() {
                        self.apply_frame();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui_kit::action_button(ui, Icon::Save, "Salvar", true).on_hover_text(shortcuts::label(&settings.shortcuts, "save")).clicked() {
                            self.save(settings, &mut events);
                        }
                        if ui_kit::action_button(ui, Icon::Folder, "Salvar como…", false).clicked() {
                            self.save_as(settings, &mut events);
                        }
                        if ui_kit::action_button(ui, Icon::Copy, "Copiar", false).on_hover_text(format!("Copiar imagem ({})", shortcuts::label(&settings.shortcuts, "copy"))).clicked() {
                            match self.copy_to_clipboard() {
                                Ok(()) => events.push(EditorEvent::Toast("Imagem copiada".into())),
                                Err(e) => events.push(EditorEvent::Toast(format!("Não foi possível copiar: {e}"))),
                            }
                        }
                    });
                });
            });

        // tools
        egui::SidePanel::left("editor-tools")
            .resizable(false)
            .exact_width(60.0)
            .frame(egui::Frame::new().fill(pal.panel).inner_margin(egui::Margin::symmetric(9, 10)).stroke(Stroke::new(1.0, pal.border)))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for (i, t) in Tool::ALL.iter().enumerate() {
                    if i == 1 || i == 10 {
                        ui.add_space(4.0);
                        let (r, _) = ui.allocate_exact_size(vec2(42.0, 1.0), Sense::hover());
                        ui.painter().rect_filled(r, 0.0, pal.border);
                        ui.add_space(4.0);
                    }
                    let tip = format!("{} ({})", t.label(), shortcuts::label(&settings.shortcuts, t.shortcut()));
                    if icon_button(ui, Icon::Tool(*t), &tip, self.tool == *t, 42.0).clicked() {
                        self.set_tool(*t);
                    }
                }
            });

        // properties
        egui::SidePanel::right("editor-props")
            .resizable(false)
            .exact_width(236.0)
            .frame(egui::Frame::new().fill(pal.panel).inner_margin(egui::Margin::same(16)).stroke(Stroke::new(1.0, pal.border)))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.properties(ui, &pal));
            });

        // canvas
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal.canvas)).show(ctx, |ui| self.canvas(ui, &pal));

        if self.resize_open {
            let mut open = true;
            let mut apply = None;
            egui::Window::new("Redimensionar")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_TOP, vec2(0.0, 70.0))
                .show(ctx, |ui| {
                    ui.add(egui::Slider::new(&mut self.resize_pct, 10..=200).suffix(" %"));
                    let s = self.resize_pct as f32 / 100.0;
                    ui.label(egui::RichText::new(format!("{} × {} px", (self.base.width() as f32 * s).round(), (self.base.height() as f32 * s).round())).color(pal.muted));
                    ui.horizontal(|ui| {
                        for p in [25, 50, 75, 150] {
                            if ui.small_button(format!("{p}%")).clicked() {
                                self.resize_pct = p;
                            }
                        }
                    });
                    if ui.button("Aplicar").clicked() {
                        apply = Some(self.resize_pct);
                    }
                });
            if let Some(p) = apply {
                self.apply_resize(p);
                self.resize_pct = 100;
                open = false;
            }
            self.resize_open = open;
        }

        if self.confirm_close {
            egui::Window::new("Salvar alterações?")
                .collapsible(false)
                .resizable(false)
                .order(egui::Order::Foreground)
                .pivot(Align2::CENTER_CENTER)
                .default_pos(ctx.screen_rect().center())
                .constrain(true)
                .show(ctx, |ui| {
                    ui.label("Esta imagem tem alterações que ainda não foram salvas.");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui_kit::action_button(ui, Icon::Save, "Salvar", true).clicked() {
                            self.confirm_close = false;
                            self.save(settings, &mut events);
                            if !self.modified {
                                events.push(EditorEvent::Close);
                            }
                        }
                        if ui.button("Descartar").clicked() {
                            self.confirm_close = false;
                            events.push(EditorEvent::Close);
                        }
                        if ui.button("Cancelar").clicked() {
                            self.confirm_close = false;
                        }
                    });
                });
        }
        events
    }

    fn request_close(&mut self, events: &mut Vec<EditorEvent>) {
        self.commit_text();
        if self.modified {
            self.confirm_close = true;
        } else {
            events.push(EditorEvent::Close);
        }
    }

    fn save(&mut self, settings: &Settings, events: &mut Vec<EditorEvent>) {
        let path = match &self.path {
            Some(p) => p.clone(),
            None => settings.next_file_name(false),
        };
        match self.save_to(&path, settings) {
            Ok(()) => {
                events.push(EditorEvent::Saved(path));
                events.push(EditorEvent::Toast("Imagem salva".into()));
            }
            Err(e) => events.push(EditorEvent::Toast(format!("Erro ao salvar: {e}"))),
        }
    }

    fn save_as(&mut self, settings: &Settings, events: &mut Vec<EditorEvent>) {
        let name = self.title();
        let stem = Path::new(&name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or("captura".into());
        let dlg = rfd::FileDialog::new()
            .set_file_name(format!("{stem}.png"))
            .add_filter("PNG", &["png"])
            .add_filter("JPEG", &["jpg", "jpeg"])
            .add_filter("BMP", &["bmp"])
            .set_directory(dirs::desktop_dir().unwrap_or_else(|| settings.folder.clone()));
        if let Some(p) = dlg.save_file() {
            self.commit_text();
            let img = self.flatten();
            match save_image(&img, &p, settings.jpeg_quality) {
                Ok(()) => {
                    events.push(EditorEvent::Saved(p));
                    events.push(EditorEvent::Toast("Imagem salva".into()));
                }
                Err(e) => events.push(EditorEvent::Toast(format!("Erro ao salvar: {e}"))),
            }
        }
    }

    fn set_tool(&mut self, t: Tool) {
        self.commit_text();
        if t != Tool::Crop {
            self.crop = None;
        }
        self.tool = t;
        if t != Tool::Select {
            self.selected = None;
        }
    }

    fn shortcuts(&mut self, ctx: &Context, settings: &Settings, events: &mut Vec<EditorEvent>) {
        let typing = ctx.wants_keyboard_input() || self.editing.is_some();
        let pressed = |id: &str| shortcuts::combo(&settings.shortcuts, id).pressed(ctx);
        if pressed("save") {
            self.save(settings, events);
        }
        if typing {
            if pressed("cancel") {
                self.commit_text();
            }
            return;
        }
        if pressed("undo") {
            self.undo();
        }
        if pressed("redo") || pressed("redo_alt") {
            self.redo();
        }
        if pressed("zoom_reset") {
            self.zoom = Some(1.0);
        }
        if pressed("copy") && self.copy_to_clipboard().is_ok() {
            events.push(EditorEvent::Toast("Imagem copiada".into()));
        }
        if pressed("delete") || pressed("delete_alt") {
            self.delete_selected();
        }
        if pressed("apply_crop") && self.crop.is_some() {
            self.apply_crop();
        }
        if pressed("cancel") {
            if self.crop.is_some() {
                self.crop = None;
            } else if self.selected.is_some() {
                self.selected = None;
            } else if !self.confirm_close && !self.resize_open {
                self.request_close(events);
            }
        }
        for t in Tool::ALL {
            if pressed(t.shortcut()) {
                self.set_tool(t);
            }
        }
    }

    fn properties(&mut self, ui: &mut egui::Ui, pal: &ui_kit::Palette) {
        let (title, tool) = match self.selected.and_then(|i| self.shapes.get(i)) {
            Some(s) => (format!("{} selecionado", tool_for(s.kind).label()), tool_for(s.kind)),
            None => (self.tool.label().to_string(), self.tool),
        };
        ui.label(egui::RichText::new(title).size(16.0).strong());
        ui.add_space(6.0);

        if tool == Tool::Select && self.selected.is_none() {
            ui.label(egui::RichText::new("Clique numa anotação para movê-la, mudar a cor ou o tamanho. Arraste as alças para redimensionar.").color(pal.muted));
            self.shortcut_help(ui, pal);
            return;
        }
        if tool == Tool::Crop {
            ui.label(egui::RichText::new("Arraste sobre a imagem para escolher a parte que fica.").color(pal.muted));
            ui.add_space(8.0);
            if let Some(r) = self.crop {
                ui.label(format!("{} × {} px", r.width().round(), r.height().round()));
                ui.horizontal(|ui| {
                    if ui_kit::action_button(ui, Icon::Tool(Tool::Crop), "Recortar", true).on_hover_text(shortcuts::label(&self.keys, "apply_crop")).clicked() {
                        self.apply_crop();
                    }
                    if ui.button("Cancelar").clicked() {
                        self.crop = None;
                    }
                });
            }
            self.shortcut_help(ui, pal);
            return;
        }

        let before = match self.selected.and_then(|i| self.shapes.get(i)) {
            Some(s) => s.style.clone(),
            None => self.styles.get(&tool).cloned().unwrap_or_else(|| Style::for_tool(tool)),
        };
        let mut st = before.clone();
        ui.spacing_mut().slider_width = 118.0;

        let has_color = !matches!(tool, Tool::Blur);
        let has_thickness = matches!(tool, Tool::Arrow | Tool::Line | Tool::Rect | Tool::Ellipse | Tool::Pen | Tool::Magnifier);
        let has_shadow = matches!(tool, Tool::Arrow | Tool::Line | Tool::Rect | Tool::Ellipse | Tool::Pen | Tool::Number | Tool::Magnifier);

        if has_color {
            section(ui, pal, "Cor");
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for c in PALETTE {
                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
                    let sel = st.color.to_opaque() == c;
                    ui.painter().circle_filled(r.center(), 12.0, c);
                    ui.painter().circle_stroke(r.center(), 12.0, Stroke::new(1.0, pal.border));
                    if sel {
                        ui.painter().circle_stroke(r.center(), 14.5, Stroke::new(2.0, ACCENT));
                    }
                    if resp.clicked() {
                        st.color = c;
                    }
                }
                ui.color_edit_button_srgba(&mut st.color).on_hover_text("Outra cor");
            });
        }
        if has_thickness {
            section(ui, pal, "Espessura");
            ui.add(egui::Slider::new(&mut st.thickness, 1.0..=24.0).step_by(1.0).suffix(" px"));
        }
        match tool {
            Tool::Rect => {
                section(ui, pal, "Cantos arredondados");
                ui.add(egui::Slider::new(&mut st.radius, 0.0..=40.0).step_by(1.0).suffix(" px"));
                ui.checkbox(&mut st.fill, "Preenchimento translúcido");
            }
            Tool::Ellipse => {
                ui.checkbox(&mut st.fill, "Preenchimento translúcido");
            }
            Tool::Text => {
                section(ui, pal, "Tamanho do texto");
                ui.add(egui::Slider::new(&mut st.text_pt, 8.0..=72.0).step_by(1.0).suffix(" pt"));
                ui.checkbox(&mut st.outline, "Contorno branco");
            }
            Tool::Number => {
                section(ui, pal, "Tamanho");
                ui.add(egui::Slider::new(&mut st.thickness, 1.0..=12.0).step_by(1.0));
                section(ui, pal, "Estilo");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut st.number_style, NumberStyle::Number, "1 2 3");
                    ui.selectable_value(&mut st.number_style, NumberStyle::Letter, "A B C");
                    ui.selectable_value(&mut st.number_style, NumberStyle::Roman, "I II III");
                });
                if self.selected.is_none() {
                    ui.horizontal(|ui| {
                        ui.label("Próximo:");
                        ui.add(egui::DragValue::new(&mut self.next_number).range(1..=999));
                        if ui.small_button("Recomeçar").clicked() {
                            self.next_number = 1;
                        }
                    });
                }
            }
            Tool::Blur => {
                section(ui, pal, "Intensidade");
                ui.add(egui::Slider::new(&mut st.blur_radius, 4..=48).suffix(" px"));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut st.pixelate, false, "Desfocar");
                    ui.selectable_value(&mut st.pixelate, true, "Pixelar");
                });
            }
            Tool::Magnifier => {
                section(ui, pal, "Aumento");
                ui.add(egui::Slider::new(&mut st.zoom, 1.5..=4.0).step_by(0.5).suffix("×"));
            }
            Tool::Highlight => {
                ui.label(egui::RichText::new("Arraste sobre o texto para destacá-lo.").color(pal.muted));
            }
            _ => {}
        }
        if has_shadow {
            ui.add_space(4.0);
            ui.checkbox(&mut st.shadow, "Sombra");
        }

        if st != before {
            match self.selected {
                Some(i) if i < self.shapes.len() => {
                    if !self.prop_armed {
                        self.push_undo();
                        self.prop_armed = true;
                    }
                    self.shapes[i].style = st.clone();
                    self.dirty = true;
                    self.modified = true;
                }
                _ => {}
            }
            // the tool remembers the latest choice for new annotations
            self.styles.insert(tool, st);
        } else if !ui.ctx().input(|i| i.pointer.any_down()) {
            self.prop_armed = false;
        }

        if let Some(i) = self.selected {
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if ui.button("Trazer para a frente").clicked() && i < self.shapes.len() {
                    self.push_undo();
                    let s = self.shapes.remove(i);
                    self.shapes.push(s);
                    self.selected = Some(self.shapes.len() - 1);
                    self.dirty = true;
                }
            });
            if ui.add(egui::Button::new(egui::RichText::new("Excluir anotação").color(DANGER))).clicked() {
                self.delete_selected();
            }
        }
        self.shortcut_help(ui, pal);
    }

    fn shortcut_help(&self, ui: &mut egui::Ui, pal: &ui_kit::Palette) {
        ui.add_space(18.0);
        section(ui, pal, "Atalhos");
        let k = |id: &str| shortcuts::label(&self.keys, id);
        let rows = [
            (format!("{} / {}", k("undo"), k("redo")), "desfazer / refazer"),
            (k("delete"), "apagar a seleção"),
            ("Shift".to_string(), "linha reta / quadrado"),
            (k("copy"), "copiar a imagem"),
            (k("save"), "salvar"),
        ];
        for (k, v) in rows {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(k).size(12.0).monospace());
                ui.label(egui::RichText::new(v).size(12.0).color(pal.muted));
            });
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui, pal: &ui_kit::Palette) {
        let (w, h) = (self.base.width() as f32, self.base.height() as f32);
        let avail = ui.available_size();
        let fit = ((avail.x - 48.0) / w).min((avail.y - 48.0) / h).clamp(0.05, 1.0);
        let scale = self.zoom.unwrap_or(fit);
        self.last_scale = scale;
        let img_size = vec2(w * scale, h * scale);
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            let total = vec2(img_size.x + 48.0, img_size.y + 48.0).max(avail);
            let (resp, painter) = ui.allocate_painter(total, Sense::click_and_drag());
            let img_rect = Rect::from_center_size(resp.rect.center(), img_size);
            let to_img = |p: Pos2| ((p - img_rect.min) / scale).to_pos2();
            let to_scr = |p: Pos2| img_rect.min + p.to_vec2() * scale;

            // checkerboard for transparent pictures, then a soft shadow and the picture
            painter.rect_filled(img_rect.translate(vec2(0.0, 3.0)).expand(2.0), CornerRadius::same(4), Color32::from_black_alpha(25));
            checkerboard(&painter, img_rect);
            if let Some(t) = &self.tex {
                painter.image(t.id(), img_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }

            self.interact(ui, &resp, &to_img, scale);

            // selection frame and handles
            if let Some(i) = self.selected {
                if let Some(s) = self.shapes.get(i) {
                    let b = s.bounds(&self.font);
                    let br = Rect::from_min_max(to_scr(b.min), to_scr(b.max)).expand(3.0);
                    painter.add(egui::Shape::dashed_line(&[br.left_top(), br.right_top(), br.right_bottom(), br.left_bottom(), br.left_top()], Stroke::new(1.0, ACCENT), 4.0, 3.0));
                    for hp in handles(s) {
                        let c = to_scr(hp);
                        painter.circle_filled(c, 5.5, Color32::WHITE);
                        painter.circle_stroke(c, 5.5, Stroke::new(1.5, ACCENT));
                    }
                }
            }
            // hover outline in select mode
            if self.tool == Tool::Select && matches!(self.drag, Drag::None) {
                if let Some(hp) = resp.hover_pos() {
                    let p = to_img(hp);
                    if let Some(i) = self.hit(p, scale) {
                        if Some(i) != self.selected {
                            let b = self.shapes[i].bounds(&self.font);
                            painter.rect_stroke(Rect::from_min_max(to_scr(b.min), to_scr(b.max)).expand(3.0), 3.0, Stroke::new(1.0, ACCENT.gamma_multiply(0.6)), StrokeKind::Outside);
                        }
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                    }
                }
            } else if self.tool != Tool::Select && resp.hovered() {
                ui.ctx().set_cursor_icon(if self.tool == Tool::Text { egui::CursorIcon::Text } else { egui::CursorIcon::Crosshair });
            }
            // crop
            if let Some(cr) = self.crop {
                let r = Rect::from_min_max(to_scr(cr.min), to_scr(cr.max));
                let dim = Color32::from_black_alpha(120);
                painter.rect_filled(Rect::from_min_max(img_rect.min, pos2(img_rect.max.x, r.min.y)), 0.0, dim);
                painter.rect_filled(Rect::from_min_max(pos2(img_rect.min.x, r.max.y), img_rect.max), 0.0, dim);
                painter.rect_filled(Rect::from_min_max(pos2(img_rect.min.x, r.min.y), pos2(r.min.x, r.max.y)), 0.0, dim);
                painter.rect_filled(Rect::from_min_max(pos2(r.max.x, r.min.y), pos2(img_rect.max.x, r.max.y)), 0.0, dim);
                painter.rect_stroke(r, 0.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Outside);
                painter.text(r.left_top() + vec2(0.0, -6.0), Align2::LEFT_BOTTOM, format!("{} × {}", cr.width().round(), cr.height().round()), egui::FontId::proportional(12.0), pal.text);
            }

            // inline text editing
            if let Some(i) = self.editing {
                if i < self.shapes.len() {
                    let px = render::pt_to_px(self.shapes[i].style.text_pt) * scale;
                    let pos = to_scr(self.shapes[i].a);
                    let color = self.shapes[i].style.color;
                    let mut lost = false;
                    egui::Area::new(egui::Id::new(("text-edit", i)))
                        .fixed_pos(pos - vec2(4.0, 4.0))
                        .order(egui::Order::Foreground)
                        .show(ui.ctx(), |ui| {
                            egui::Frame::new()
                                .fill(Color32::from_white_alpha(200))
                                .stroke(Stroke::new(1.0, ACCENT))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(egui::Margin::same(3))
                                .show(ui, |ui| {
                                    let te = egui::TextEdit::multiline(&mut self.shapes[i].text)
                                        .font(egui::FontId::proportional(px.max(8.0)))
                                        .text_color(color)
                                        .frame(false)
                                        .desired_rows(1)
                                        .desired_width((img_rect.max.x - pos.x).clamp(120.0, 800.0))
                                        .hint_text("Digite o texto");
                                    let r = ui.add(te);
                                    if self.focus_text {
                                        r.request_focus();
                                        self.focus_text = false;
                                    }
                                    if r.changed() {
                                        self.modified = true;
                                    }
                                    if r.lost_focus() {
                                        lost = true;
                                    }
                                });
                        });
                    if lost {
                        self.commit_text();
                    }
                }
            }
        });
    }

    fn hit(&self, p: Pos2, scale: f32) -> Option<usize> {
        let tol = 6.0 / scale;
        (0..self.shapes.len()).rev().find(|&i| self.shapes[i].hit(p, &self.font, tol))
    }

    fn interact(&mut self, ui: &egui::Ui, resp: &egui::Response, to_img: &dyn Fn(Pos2) -> Pos2, scale: f32) {
        let (pressed, down, released, ptr, shift) = ui.ctx().input(|i| {
            (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released(), i.pointer.interact_pos(), i.modifiers.shift)
        });
        // a press whose release we never saw (e.g. released outside the window) ends the drag
        let released = released || (!down && !matches!(self.drag, Drag::None));
        let Some(ptr) = ptr else {
            if released {
                self.finish_drag();
            }
            return;
        };
        let p = to_img(ptr);
        let (w, h) = (self.base.width() as f32, self.base.height() as f32);
        let clamp = |q: Pos2| pos2(q.x.clamp(0.0, w), q.y.clamp(0.0, h));

        if pressed && resp.hovered() {
            if self.editing.is_some() {
                self.commit_text();
                if self.tool == Tool::Text {
                    return;
                }
            }
            // grab a handle of the selected annotation
            if let Some(i) = self.selected {
                if let Some(s) = self.shapes.get(i) {
                    let tol = 9.0 / scale;
                    if let Some(hi) = handles(s).iter().position(|hp| (*hp - p).length() <= tol) {
                        self.drag = Drag::Handle { idx: i, handle: hi, pushed: false };
                        return;
                    }
                }
            }
            match self.tool {
                Tool::Select => {
                    self.selected = self.hit(p, scale);
                    self.drag = if self.selected.is_some() { Drag::Move { last: p, pushed: false } } else { Drag::None };
                }
                Tool::Crop => {
                    let c = clamp(p);
                    self.crop = Some(Rect::from_two_pos(c, c));
                    self.drag = Drag::Crop { start: c };
                }
                Tool::Text => {
                    // clicking existing text edits it
                    if let Some(i) = self.hit(p, scale).filter(|&i| self.shapes[i].kind == ShapeKind::Text) {
                        self.push_undo();
                        self.selected = Some(i);
                        self.editing = Some(i);
                        self.focus_text = true;
                        self.dirty = true;
                        return;
                    }
                    self.push_undo();
                    let st = self.styles[&Tool::Text].clone();
                    let px = render::pt_to_px(st.text_pt);
                    let s = Shape::new(ShapeKind::Text, p - vec2(0.0, px * 0.6), st);
                    self.shapes.push(s);
                    let i = self.shapes.len() - 1;
                    self.selected = Some(i);
                    self.editing = Some(i);
                    self.focus_text = true;
                    self.dirty = true;
                }
                Tool::Number => {
                    self.push_undo();
                    let mut s = Shape::new(ShapeKind::Number, p, self.styles[&Tool::Number].clone());
                    s.n = self.next_number;
                    self.next_number += 1;
                    self.shapes.push(s);
                    self.selected = Some(self.shapes.len() - 1);
                    self.drag = Drag::Move { last: p, pushed: true };
                    self.dirty = true;
                }
                t => {
                    if let Some(kind) = kind_for(t) {
                        self.push_undo();
                        let s = Shape::new(kind, p, self.styles[&t].clone());
                        self.shapes.push(s);
                        self.selected = Some(self.shapes.len() - 1);
                        self.drag = Drag::Create;
                        self.dirty = true;
                    }
                }
            }
            return;
        }

        if down {
            let mut drag = std::mem::replace(&mut self.drag, Drag::None);
            match &mut drag {
                Drag::None => {}
                Drag::Create => {
                    if let Some(s) = self.selected.and_then(|i| self.shapes.get_mut(i)) {
                        if s.kind == ShapeKind::Pen {
                            if s.points.last().map(|l| (*l - p).length() > 1.0 / scale).unwrap_or(true) {
                                s.points.push(p);
                            }
                        } else {
                            s.b = if shift { constrain(s, p) } else { p };
                        }
                        self.dirty = true;
                    }
                }
                Drag::Move { last, pushed } => {
                    let d = p - *last;
                    if d.length() > 0.0 {
                        let need_push = !*pushed;
                        *pushed = true;
                        *last = p;
                        if need_push {
                            self.push_undo();
                        }
                        if let Some(s) = self.selected.and_then(|i| self.shapes.get_mut(i)) {
                            s.translate(d);
                        }
                        self.dirty = true;
                        self.modified = true;
                    }
                }
                Drag::Handle { idx, handle, pushed } => {
                    let (idx, handle) = (*idx, *handle);
                    let need_push = !*pushed;
                    *pushed = true;
                    if need_push {
                        self.push_undo();
                    }
                    if let Some(s) = self.shapes.get_mut(idx) {
                        move_handle(s, handle, p);
                        self.dirty = true;
                    }
                }
                Drag::Crop { start } => {
                    self.crop = Some(Rect::from_two_pos(*start, clamp(p)));
                }
            }
            self.drag = drag;
        }

        if released {
            self.finish_drag();
        }
    }

    fn finish_drag(&mut self) {
        {
            if let Drag::Create = self.drag {
                if let Some(i) = self.selected {
                    let tiny = match self.shapes.get(i) {
                        Some(s) if s.kind == ShapeKind::Pen => s.points.len() < 2,
                        Some(s) if s.is_two_point() => (s.b - s.a).length() < 3.0,
                        Some(s) => s.rect().width() < 3.0 || s.rect().height() < 3.0,
                        None => false,
                    };
                    if tiny {
                        self.shapes.remove(i);
                        self.selected = None;
                        if let Some(prev) = self.undo.pop() {
                            self.base = prev.base;
                        }
                        self.dirty = true;
                    }
                }
            }
            if let Drag::Crop { .. } = self.drag {
                if self.crop.map(|r| r.width() < 3.0 || r.height() < 3.0).unwrap_or(false) {
                    self.crop = None;
                }
            }
            self.drag = Drag::None;
        }
    }
}

fn constrain(s: &Shape, p: Pos2) -> Pos2 {
    let d = p - s.a;
    if s.is_two_point() {
        let ang = d.y.atan2(d.x);
        let step = std::f32::consts::FRAC_PI_4;
        let a = (ang / step).round() * step;
        s.a + vec2(a.cos(), a.sin()) * d.length()
    } else {
        let m = d.x.abs().max(d.y.abs());
        s.a + vec2(m * d.x.signum(), m * d.y.signum())
    }
}

fn handles(s: &Shape) -> Vec<Pos2> {
    if s.is_two_point() {
        vec![s.a, s.b]
    } else if s.is_boxed() {
        let r = s.rect();
        vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()]
    } else {
        Vec::new()
    }
}

fn move_handle(s: &mut Shape, handle: usize, p: Pos2) {
    if s.is_two_point() {
        if handle == 0 {
            s.a = p
        } else {
            s.b = p
        }
        return;
    }
    let r = s.rect();
    let (mut x0, mut y0, mut x1, mut y1) = (r.min.x, r.min.y, r.max.x, r.max.y);
    match handle {
        0 => {
            x0 = p.x;
            y0 = p.y
        }
        1 => {
            x1 = p.x;
            y0 = p.y
        }
        2 => {
            x1 = p.x;
            y1 = p.y
        }
        _ => {
            x0 = p.x;
            y1 = p.y
        }
    }
    s.a = pos2(x0, y0);
    s.b = pos2(x1, y1);
}

fn separator(ui: &mut egui::Ui, pal: &ui_kit::Palette) {
    let (r, _) = ui.allocate_exact_size(vec2(9.0, 26.0), Sense::hover());
    ui.painter().line_segment([r.center_top(), r.center_bottom()], Stroke::new(1.0, pal.border));
}

fn section(ui: &mut egui::Ui, pal: &ui_kit::Palette, title: &str) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(title.to_uppercase()).size(11.0).color(pal.muted).strong());
}

fn checkerboard(p: &egui::Painter, r: Rect) {
    p.rect_filled(r, 0.0, Color32::from_gray(250));
    let cell = 10.0;
    let mut y = r.min.y;
    let mut row = 0;
    while y < r.max.y {
        let mut x = r.min.x + if row % 2 == 0 { 0.0 } else { cell };
        while x < r.max.x {
            let c = Rect::from_min_size(pos2(x, y), Vec2::splat(cell)).intersect(r);
            p.rect_filled(c, 0.0, Color32::from_gray(232));
            x += cell * 2.0;
        }
        y += cell;
        row += 1;
    }
}

pub fn save_image(img: &RgbaImage, path: &Path, jpeg_quality: u8) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => {
            let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
            let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
            let mut w = std::io::BufWriter::new(f);
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, jpeg_quality);
            rgb.write_with_encoder(enc).map_err(|e| e.to_string())
        }
        "bmp" => image::DynamicImage::ImageRgba8(img.clone()).to_rgb8().save(path).map_err(|e| e.to_string()),
        _ => img.save(path).map_err(|e| e.to_string()),
    }
}

pub fn copy_image(img: &RgbaImage) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_image(arboard::ImageData {
        width: img.width() as usize,
        height: img.height() as usize,
        bytes: std::borrow::Cow::Borrowed(img.as_raw()),
    })
    .map_err(|e| e.to_string())
}
