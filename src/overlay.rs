//! Full-desktop selection overlay over a frozen screenshot: drag a region, click a window
//! (snapping), or pick a colour. Shows crosshair lines (grey), a pixel magnifier with grid,
//! the selection size and a short help line.

use crate::capture::{Desktop, IRect};
use crate::shortcuts::Combo;
use crate::ui_kit::ACCENT;
use egui::{pos2, vec2, Align2, Color32, Context, CornerRadius, FontId, Pos2, Rect, Stroke, StrokeKind, TextureHandle, TextureOptions, ViewportBuilder, ViewportId};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OverlayMode {
    Region,
    Color,
    VideoRegion,
}

pub enum OverlayResult {
    Pending,
    Cancel,
    /// Image-space rect of the frozen desktop.
    Region(IRect),
    Color(Color32),
}

pub struct Overlay {
    pub mode: OverlayMode,
    pub desktop: Desktop,
    tex: Option<TextureHandle>,
    drag_start: Option<Pos2>,
    magnifier: bool,
    grid: bool,
    ppp: f32,
    cancel: Combo,
    full: Combo,
    /// Frames spent asking Windows for the keyboard (see `frame`).
    focus_frames: u32,
}

const LINES: Color32 = Color32::from_rgb(128, 128, 128); // screenshotLinesColor = Gray

impl Overlay {
    /// `cancel` / `full`: the keys that cancel and that take the whole screen.
    pub fn new(mode: OverlayMode, desktop: Desktop, magnifier: bool, grid: bool, ppp: f32, cancel: Combo, full: Combo) -> Overlay {
        Overlay { mode, desktop, tex: None, drag_start: None, magnifier, grid, ppp: ppp.max(0.5), cancel, full, focus_frames: 0 }
    }

    pub fn show(&mut self, ctx: &Context) -> OverlayResult {
        if self.tex.is_none() {
            let img = &self.desktop.image;
            let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
            self.tex = Some(ctx.load_texture("overlay-desktop", ci, TextureOptions::NEAREST));
        }
        let (ox, oy) = self.desktop.origin;
        let (w, h) = (self.desktop.image.width() as f32, self.desktop.image.height() as f32);
        let builder = ViewportBuilder::default()
            .with_title("Capturo — seleção")
            .with_decorations(false)
            .with_position(pos2(ox as f32 / self.ppp, oy as f32 / self.ppp))
            .with_inner_size(vec2(w / self.ppp, h / self.ppp))
            .with_always_on_top()
            .with_resizable(false)
            .with_taskbar(false);
        let mut result = OverlayResult::Pending;
        ctx.show_viewport_immediate(ViewportId::from_hash_of("capturo-overlay"), builder, |ctx, _class| {
            result = self.frame(ctx);
        });
        result
    }

    fn frame(&mut self, ctx: &Context) -> OverlayResult {
        let screen = ctx.screen_rect();
        let img_w = self.desktop.image.width() as f32;
        let img_h = self.desktop.image.height() as f32;
        let scale = img_w / screen.width().max(1.0); // image px per point
        let to_img = |p: Pos2| pos2(((p.x - screen.min.x) * scale).clamp(0.0, img_w - 1.0), ((p.y - screen.min.y) * scale).clamp(0.0, img_h - 1.0));
        let to_scr = |p: Pos2| pos2(screen.min.x + p.x / scale, screen.min.y + p.y / scale);

        // Opened by a hotkey while another program is in front, the selection shows up
        // without the keyboard (Windows keeps it for the program in front), so Esc and Enter
        // would go there. Ask for it during the first frames, until Windows gives it.
        if self.focus_frames < 60 && ctx.input(|i| i.viewport().focused) != Some(true) {
            self.focus_frames += 1;
            crate::trace!("overlay asks for focus ({})", self.focus_frames);
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        let (esc, enter) = (self.cancel.pressed(ctx), self.full.pressed(ctx));
        let (hover, origin, pressed, down, released, right, close) = ctx.input(|i| {
            (
                i.pointer.hover_pos(),
                i.pointer.press_origin(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
                i.pointer.secondary_clicked(),
                i.viewport().close_requested(),
            )
        });
        if esc || right || close {
            return OverlayResult::Cancel;
        }

        let cursor = hover.map(to_img);
        let mut result = OverlayResult::Pending;

        // the window (or monitor) under the cursor, for click-to-capture
        let snap: Option<IRect> = cursor.and_then(|c| {
            let full = IRect { x: 0, y: 0, w: img_w as i32, h: img_h as i32 };
            self.desktop
                .windows
                .iter()
                .find(|win| win.rect.contains(c.x as i32, c.y as i32))
                .and_then(|win| win.rect.intersect(&full))
                .or_else(|| Some(self.desktop.monitor_at(c.x as i32, c.y as i32)))
        });

        if enter && self.mode != OverlayMode::Color {
            let c = cursor.unwrap_or(Pos2::ZERO);
            return OverlayResult::Region(self.desktop.monitor_at(c.x as i32, c.y as i32));
        }

        if pressed {
            // where the button went down, not where the mouse is now: a quick drag has moved
            // on by the time this frame runs
            if let Some(c) = origin.map(to_img).or(cursor) {
                if self.mode == OverlayMode::Color {
                    let px = self.desktop.image.get_pixel(c.x as u32, c.y as u32);
                    return OverlayResult::Color(Color32::from_rgb(px[0], px[1], px[2]));
                }
                self.drag_start = Some(c);
            }
        }

        let sel: Option<Rect> = match (self.drag_start, cursor) {
            (Some(s), Some(c)) if down || released => Some(Rect::from_two_pos(s, c)),
            _ => None,
        };
        if released {
            if let Some(r) = sel {
                if r.width() >= 4.0 && r.height() >= 4.0 {
                    let x0 = r.min.x.floor() as i32;
                    let y0 = r.min.y.floor() as i32;
                    result = OverlayResult::Region(IRect { x: x0, y: y0, w: (r.max.x.ceil() as i32 - x0 + 1).max(1), h: (r.max.y.ceil() as i32 - y0 + 1).max(1) });
                } else if let Some(s) = snap {
                    result = OverlayResult::Region(s);
                }
            }
            self.drag_start = None;
        }

        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
            let p = ui.painter();
            if let Some(t) = &self.tex {
                p.image(t.id(), screen, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            let dim = Color32::from_black_alpha(if self.mode == OverlayMode::Color { 40 } else { 110 });
            let hole = sel.map(|r| Rect::from_min_max(to_scr(r.min), to_scr(r.max))).or_else(|| {
                if self.mode == OverlayMode::Color {
                    None
                } else {
                    snap.map(|s| Rect::from_min_max(to_scr(pos2(s.x as f32, s.y as f32)), to_scr(pos2((s.x + s.w) as f32, (s.y + s.h) as f32))))
                }
            });
            match hole {
                Some(hr) => {
                    p.rect_filled(Rect::from_min_max(screen.min, pos2(screen.max.x, hr.min.y)), 0.0, dim);
                    p.rect_filled(Rect::from_min_max(pos2(screen.min.x, hr.max.y), screen.max), 0.0, dim);
                    p.rect_filled(Rect::from_min_max(pos2(screen.min.x, hr.min.y), pos2(hr.min.x, hr.max.y)), 0.0, dim);
                    p.rect_filled(Rect::from_min_max(pos2(hr.max.x, hr.min.y), pos2(screen.max.x, hr.max.y)), 0.0, dim);
                    let stroke = if sel.is_some() { Stroke::new(2.0, ACCENT) } else { Stroke::new(2.0, ACCENT.gamma_multiply(0.7)) };
                    p.rect_stroke(hr, 0.0, stroke, StrokeKind::Outside);
                    // size label
                    let (sw, sh) = match sel {
                        Some(r) => ((r.width() + 1.0) as i32, (r.height() + 1.0) as i32),
                        None => snap.map(|s| (s.w, s.h)).unwrap_or((0, 0)),
                    };
                    let label = format!("{sw} × {sh}");
                    let pos = if hr.min.y > 30.0 { pos2(hr.min.x, hr.min.y - 8.0) } else { pos2(hr.min.x + 6.0, hr.min.y + 26.0) };
                    pill(p, pos, Align2::LEFT_BOTTOM, &label);
                }
                None => {
                    p.rect_filled(screen, 0.0, dim);
                }
            }

            if let (Some(hp), Some(c)) = (hover, cursor) {
                if sel.is_none() {
                    p.line_segment([pos2(screen.min.x, hp.y), pos2(screen.max.x, hp.y)], Stroke::new(1.0, LINES));
                    p.line_segment([pos2(hp.x, screen.min.y), pos2(hp.x, screen.max.y)], Stroke::new(1.0, LINES));
                }
                if self.magnifier || self.mode == OverlayMode::Color {
                    self.draw_magnifier(p, screen, hp, c);
                }
            }

            let key = |c: &Combo| if c.is_set() { c.label() } else { "—".into() };
            let (esc, enter) = (key(&self.cancel), key(&self.full));
            let help = match self.mode {
                OverlayMode::Color => format!("Clique para copiar a cor   ·   {esc} para cancelar"),
                OverlayMode::VideoRegion => format!("Arraste para escolher a área do vídeo   ·   Clique numa janela   ·   {enter}: tela inteira   ·   {esc}: cancelar"),
                OverlayMode::Region => format!("Arraste para selecionar   ·   Clique numa janela para capturá-la   ·   {enter}: tela inteira   ·   {esc}: cancelar"),
            };
            let top = self.desktop.monitor_at((img_w / 2.0) as i32, 1);
            let _ = top;
            pill(p, pos2(screen.center().x, screen.min.y + 28.0), Align2::CENTER_TOP, &help);
        });
        ctx.request_repaint();
        result
    }

    fn draw_magnifier(&self, p: &egui::Painter, screen: Rect, hp: Pos2, c: Pos2) {
        let img = &self.desktop.image;
        let cells = 15.0; // pixels shown across
        let size = 128.0;
        let mut origin = hp + vec2(22.0, 22.0);
        if origin.x + size > screen.max.x {
            origin.x = hp.x - 22.0 - size;
        }
        if origin.y + size + 40.0 > screen.max.y {
            origin.y = hp.y - 22.0 - size - 40.0;
        }
        let box_rect = Rect::from_min_size(origin, vec2(size, size));
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let cx = c.x.floor();
        let cy = c.y.floor();
        let half = (cells - 1.0) / 2.0;
        let uv = Rect::from_min_max(pos2((cx - half) / iw, (cy - half) / ih), pos2((cx + half + 1.0) / iw, (cy + half + 1.0) / ih));
        p.rect_filled(box_rect.expand(3.0), CornerRadius::same(6), Color32::WHITE);
        if let Some(t) = &self.tex {
            p.image(t.id(), box_rect, uv, Color32::WHITE);
        }
        let cell = size / cells;
        if self.grid {
            for i in 1..cells as i32 {
                let x = box_rect.min.x + i as f32 * cell;
                let y = box_rect.min.y + i as f32 * cell;
                p.line_segment([pos2(x, box_rect.min.y), pos2(x, box_rect.max.y)], Stroke::new(0.5, Color32::from_black_alpha(40)));
                p.line_segment([pos2(box_rect.min.x, y), pos2(box_rect.max.x, y)], Stroke::new(0.5, Color32::from_black_alpha(40)));
            }
        }
        let center = Rect::from_min_size(box_rect.min + vec2(half * cell, half * cell), vec2(cell, cell));
        p.rect_stroke(center, 0.0, Stroke::new(1.5, ACCENT), StrokeKind::Outside);
        p.rect_stroke(box_rect.expand(3.0), CornerRadius::same(6), Stroke::new(1.0, Color32::from_black_alpha(80)), StrokeKind::Inside);
        let px = img.get_pixel(c.x as u32, c.y as u32);
        let info = format!("{}, {}   #{:02X}{:02X}{:02X}", c.x as i32, c.y as i32, px[0], px[1], px[2]);
        let info_pos = pos2(box_rect.min.x - 3.0, box_rect.max.y + 8.0);
        let swatch = Rect::from_min_size(info_pos + vec2(0.0, 2.0), vec2(16.0, 16.0));
        let galley_w = p.layout_no_wrap(info.clone(), FontId::proportional(12.5), Color32::WHITE).size().x;
        let bg = Rect::from_min_size(info_pos, vec2(galley_w + 32.0, 20.0));
        p.rect_filled(bg, CornerRadius::same(5), Color32::from_black_alpha(190));
        p.rect_filled(swatch.translate(vec2(3.0, 0.0)), CornerRadius::same(3), Color32::from_rgb(px[0], px[1], px[2]));
        p.text(pos2(bg.min.x + 26.0, bg.center().y), Align2::LEFT_CENTER, info, FontId::proportional(12.5), Color32::WHITE);
    }
}

fn pill(p: &egui::Painter, pos: Pos2, align: Align2, text: &str) {
    let galley = p.layout_no_wrap(text.to_string(), FontId::proportional(13.0), Color32::WHITE);
    let size = galley.size() + vec2(20.0, 10.0);
    let rect = align.anchor_size(pos, size);
    p.rect_filled(rect, CornerRadius::same(8), Color32::from_black_alpha(185));
    p.galley(rect.min + vec2(10.0, 5.0), galley, Color32::WHITE);
}
