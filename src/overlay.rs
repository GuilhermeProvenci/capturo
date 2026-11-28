//! Full-desktop selection overlay over a frozen screenshot: drag a region, click a window
//! (snapping), or pick a colour. Shows crosshair lines (grey), a pixel magnifier with grid,
//! the selection size and a short help line.
//!
//! For a video the chosen area stays on screen to be adjusted (drag the edges or the corners,
//! drag inside to move it) with a toolbar to pick the sound and start recording: nothing is
//! recorded until "Gravar" (or Enter).

use crate::capture::{Desktop, IRect};
use crate::shortcuts::Combo;
use crate::ui_kit::{self, Icon, ACCENT, DANGER};
use egui::{pos2, vec2, Align2, Color32, Context, CornerRadius, CursorIcon, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, ViewportBuilder, ViewportId};

pub const TITLE: &str = "Capturo — seleção";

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
    /// Start recording this image-space rect.
    Record { rect: IRect, system_audio: bool, mic: bool },
}

impl OverlayResult {
    fn is_pending(&self) -> bool {
        matches!(self, OverlayResult::Pending)
    }
}

/// What a drag on the adjustable video area does.
#[derive(Clone, Copy)]
pub(crate) enum Grab {
    Move,
    /// Edges being dragged: 1 left, 2 right, 4 top, 8 bottom.
    Edges(u8),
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
    /// Video: the chosen area (image px), adjustable until recording starts.
    area: Option<Rect>,
    /// Video: the handle or move in progress, with the area and pointer (image px) at its start.
    grab: Option<(Grab, Rect, Pos2)>,
    pub system_audio: bool,
    pub mic: bool,
    /// Where the video toolbar was drawn last frame (points): presses there are not drags.
    toolbar: Rect,
}

const LINES: Color32 = Color32::from_rgb(128, 128, 128); // screenshotLinesColor = Gray
const MIN_VIDEO: f32 = 32.0;

impl Overlay {
    /// `cancel` / `full`: the keys that cancel and that take the whole screen.
    pub fn new(mode: OverlayMode, desktop: Desktop, magnifier: bool, grid: bool, ppp: f32, cancel: Combo, full: Combo) -> Overlay {
        Overlay {
            mode,
            desktop,
            tex: None,
            drag_start: None,
            magnifier,
            grid,
            ppp: ppp.max(0.5),
            cancel,
            full,
            focus_frames: 0,
            area: None,
            grab: None,
            system_audio: false,
            mic: false,
            toolbar: Rect::NOTHING,
        }
    }

    /// Video: the sound choices, and an area already chosen (image px) to start from.
    pub fn with_video(mut self, system_audio: bool, mic: bool, area: Option<IRect>) -> Overlay {
        self.system_audio = system_audio;
        self.mic = mic;
        self.area = area.map(|a| Rect::from_min_size(pos2(a.x as f32, a.y as f32), vec2(a.w as f32, a.h as f32)));
        self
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
            .with_title(TITLE)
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
        if !result.is_pending() {
            // This frame was drawn in full (the frozen screen); take the window off the screen
            // now. egui only closes it in a later frame, and a closing window shows its empty,
            // black background in between: the flash after Esc or a capture.
            crate::winutil::hide_now(TITLE);
        }
        result
    }

    fn frame(&mut self, ctx: &Context) -> OverlayResult {
        let screen = ctx.screen_rect();
        let img_w = self.desktop.image.width() as f32;
        let img_h = self.desktop.image.height() as f32;
        let scale = img_w / screen.width().max(1.0); // image px per point
        let to_img = |p: Pos2| pos2(((p.x - screen.min.x) * scale).clamp(0.0, img_w - 1.0), ((p.y - screen.min.y) * scale).clamp(0.0, img_h - 1.0));
        let to_scr = |p: Pos2| pos2(screen.min.x + p.x / scale, screen.min.y + p.y / scale);
        let rect_scr = |r: Rect| Rect::from_min_max(to_scr(r.min), to_scr(r.max));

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
        // The result is decided first, but the frame is always drawn in full: a frame left
        // empty shows as black until the window goes away.
        let mut result = OverlayResult::Pending;
        if esc || right || close {
            result = OverlayResult::Cancel;
        }

        let cursor = hover.map(to_img);
        let video = self.mode == OverlayMode::VideoRegion;
        let full_img = IRect { x: 0, y: 0, w: img_w as i32, h: img_h as i32 };

        // the window (or monitor) under the cursor, for click-to-capture
        let snap: Option<IRect> = cursor.and_then(|c| {
            self.desktop
                .windows
                .iter()
                .find(|win| win.rect.contains(c.x as i32, c.y as i32))
                .and_then(|win| win.rect.intersect(&full_img))
                .or_else(|| Some(self.desktop.monitor_at(c.x as i32, c.y as i32)))
        });

        if result.is_pending() && enter && self.mode != OverlayMode::Color {
            match (video, self.area) {
                (true, Some(a)) => result = self.record_result(a),
                (true, None) => {
                    // the monitor under the cursor, to adjust before recording
                    let c = cursor.unwrap_or(Pos2::ZERO);
                    let m = self.desktop.monitor_at(c.x as i32, c.y as i32);
                    self.area = Some(irect_to_rect(m));
                }
                _ => {
                    let c = cursor.unwrap_or(Pos2::ZERO);
                    result = OverlayResult::Region(self.desktop.monitor_at(c.x as i32, c.y as i32));
                }
            }
        }

        // ---- the video area being adjusted: handles, move, toolbar
        let press_at = origin.or(hover);
        let on_toolbar = press_at.map(|p| self.toolbar.contains(p)).unwrap_or(false);
        if result.is_pending() && video && self.area.is_some() {
            let area = self.area.unwrap();
            if pressed && !on_toolbar {
                if let Some(p) = press_at {
                    let hit = hit_test(rect_scr(area), p);
                    let start = to_img(p);
                    match hit {
                        Some(g) => self.grab = Some((g, area, start)),
                        None => {
                            // outside: a new area
                            self.area = None;
                            self.drag_start = Some(start);
                        }
                    }
                }
            }
            if let (Some((g, start_area, start)), Some(c)) = (self.grab, cursor) {
                if down || released {
                    self.area = Some(adjust(g, start_area, c - start, img_w, img_h));
                }
                if released {
                    self.grab = None;
                }
            }
        } else if result.is_pending() && pressed && !on_toolbar {
            // where the button went down, not where the mouse is now: a quick drag has moved
            // on by the time this frame runs
            if let Some(c) = origin.map(to_img).or(cursor) {
                if self.mode == OverlayMode::Color {
                    let px = self.desktop.image.get_pixel(c.x as u32, c.y as u32);
                    result = OverlayResult::Color(Color32::from_rgb(px[0], px[1], px[2]));
                } else {
                    self.drag_start = Some(c);
                }
            }
        }

        let sel: Option<Rect> = match (self.drag_start, cursor) {
            (Some(s), Some(c)) if down || released => Some(Rect::from_two_pos(s, c)),
            _ => None,
        };
        if released && self.drag_start.is_some() {
            if result.is_pending() {
                let chosen = match sel {
                    Some(r) if r.width() >= 4.0 && r.height() >= 4.0 => {
                        let x0 = r.min.x.floor() as i32;
                        let y0 = r.min.y.floor() as i32;
                        Some(IRect { x: x0, y: y0, w: (r.max.x.ceil() as i32 - x0 + 1).max(1), h: (r.max.y.ceil() as i32 - y0 + 1).max(1) })
                    }
                    _ => snap,
                };
                if let Some(c) = chosen {
                    if video {
                        // a video area is adjusted before recording
                        let mut r = irect_to_rect(c);
                        r = grow_to(r, MIN_VIDEO, img_w, img_h);
                        self.area = Some(r);
                    } else {
                        result = OverlayResult::Region(c);
                    }
                }
            }
            self.drag_start = None;
        }

        let adjusting = video && self.area.is_some() && self.drag_start.is_none();
        if adjusting && result.is_pending() {
            // the cursor tells what a drag would do
            if let Some(h) = hover {
                let icon = match self.grab.map(|g| g.0).or_else(|| if self.toolbar.contains(h) { None } else { hit_test(rect_scr(self.area.unwrap()), h) }) {
                    Some(Grab::Move) => CursorIcon::Move,
                    Some(Grab::Edges(e)) => match e {
                        1 | 2 => CursorIcon::ResizeHorizontal,
                        4 | 8 => CursorIcon::ResizeVertical,
                        5 | 10 => CursorIcon::ResizeNwSe,
                        _ => CursorIcon::ResizeNeSw,
                    },
                    None if self.toolbar.contains(h) => CursorIcon::Default,
                    None => CursorIcon::Crosshair,
                };
                ctx.set_cursor_icon(icon);
            }
        }

        let mut toolbar_action: Option<bool> = None; // Some(true) record, Some(false) cancel
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
            let p = ui.painter();
            if let Some(t) = &self.tex {
                p.image(t.id(), screen, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            let dim = Color32::from_black_alpha(if self.mode == OverlayMode::Color { 40 } else { 110 });
            let hole = sel.map(rect_scr).or_else(|| if adjusting { self.area.map(rect_scr) } else { None }).or_else(|| {
                if self.mode == OverlayMode::Color {
                    None
                } else {
                    snap.map(|s| rect_scr(irect_to_rect(s)))
                }
            });
            match hole {
                Some(hr) => {
                    p.rect_filled(Rect::from_min_max(screen.min, pos2(screen.max.x, hr.min.y)), 0.0, dim);
                    p.rect_filled(Rect::from_min_max(pos2(screen.min.x, hr.max.y), screen.max), 0.0, dim);
                    p.rect_filled(Rect::from_min_max(pos2(screen.min.x, hr.min.y), pos2(hr.min.x, hr.max.y)), 0.0, dim);
                    p.rect_filled(Rect::from_min_max(pos2(hr.max.x, hr.min.y), pos2(screen.max.x, hr.max.y)), 0.0, dim);
                    let firm = sel.is_some() || adjusting;
                    let color = if video && adjusting { DANGER } else { ACCENT };
                    let stroke = if firm { Stroke::new(2.0, color) } else { Stroke::new(2.0, color.gamma_multiply(0.7)) };
                    p.rect_stroke(hr, 0.0, stroke, StrokeKind::Outside);
                    if adjusting {
                        for c in handle_points(hr) {
                            let r = Rect::from_center_size(c, vec2(9.0, 9.0));
                            p.rect_filled(r, 2.0, Color32::WHITE);
                            p.rect_stroke(r, 2.0, Stroke::new(1.5, DANGER), StrokeKind::Inside);
                        }
                    }
                    // size label
                    let (sw, sh) = match (sel, adjusting) {
                        (Some(r), _) => ((r.width() + 1.0) as i32, (r.height() + 1.0) as i32),
                        (None, true) => {
                            let a = self.area.unwrap();
                            (a.width().round() as i32, a.height().round() as i32)
                        }
                        _ => snap.map(|s| (s.w, s.h)).unwrap_or((0, 0)),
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
                if sel.is_none() && !adjusting {
                    p.line_segment([pos2(screen.min.x, hp.y), pos2(screen.max.x, hp.y)], Stroke::new(1.0, LINES));
                    p.line_segment([pos2(hp.x, screen.min.y), pos2(hp.x, screen.max.y)], Stroke::new(1.0, LINES));
                }
                if (self.magnifier || self.mode == OverlayMode::Color) && !adjusting {
                    self.draw_magnifier(p, screen, hp, c);
                }
            }

            let key = |c: &Combo| if c.is_set() { c.label() } else { "—".into() };
            let (esc, enter) = (key(&self.cancel), key(&self.full));
            let help = match self.mode {
                OverlayMode::Color => format!("Clique para copiar a cor   ·   {esc} para cancelar"),
                OverlayMode::VideoRegion if adjusting => format!("Arraste as bordas para ajustar e o meio para mover   ·   {enter}: gravar   ·   {esc}: cancelar"),
                OverlayMode::VideoRegion => format!("Arraste para escolher a área do vídeo   ·   Clique numa janela   ·   {enter}: tela inteira   ·   {esc}: cancelar"),
                OverlayMode::Region => format!("Arraste para selecionar   ·   Clique numa janela para capturá-la   ·   {enter}: tela inteira   ·   {esc}: cancelar"),
            };
            pill(p, pos2(screen.center().x, screen.min.y + 28.0), Align2::CENTER_TOP, &help);
        });

        if adjusting {
            toolbar_action = self.video_toolbar(ctx, rect_scr(self.area.unwrap()), screen);
        } else {
            self.toolbar = Rect::NOTHING;
        }
        if result.is_pending() {
            match toolbar_action {
                Some(true) => result = self.record_result(self.area.unwrap()),
                Some(false) => result = OverlayResult::Cancel,
                None => {}
            }
        }
        ctx.request_repaint();
        result
    }

    fn record_result(&self, area: Rect) -> OverlayResult {
        let x0 = area.min.x.round() as i32;
        let y0 = area.min.y.round() as i32;
        let rect = IRect { x: x0, y: y0, w: (area.max.x.round() as i32 - x0).max(2), h: (area.max.y.round() as i32 - y0).max(2) };
        OverlayResult::Record { rect, system_audio: self.system_audio, mic: self.mic }
    }

    /// "Gravar", the two sound switches and "Cancelar", under the area (above it, or inside,
    /// when there is no room). Some(true) to record, Some(false) to cancel.
    fn video_toolbar(&mut self, ctx: &Context, area: Rect, screen: Rect) -> Option<bool> {
        let size = vec2(430.0, 46.0);
        let x = (area.center().x - size.x / 2.0).clamp(screen.min.x + 8.0, screen.max.x - size.x - 8.0);
        let y = if area.max.y + 10.0 + size.y < screen.max.y - 4.0 {
            area.max.y + 10.0
        } else if area.min.y - 10.0 - size.y > screen.min.y + 64.0 {
            area.min.y - 10.0 - size.y
        } else {
            area.max.y - size.y - 14.0
        };
        let mut action = None;
        let resp = egui::Area::new(egui::Id::new("video-toolbar")).order(egui::Order::Foreground).fixed_pos(pos2(x, y)).show(ctx, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgb(28, 30, 36))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(8, 6))
                .stroke(Stroke::new(1.0, Color32::from_white_alpha(30)))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if bar_button(ui, Icon::Record, "Gravar", Some(DANGER), true).clicked() {
                            action = Some(true);
                        }
                        ui.add_space(4.0);
                        if bar_button(ui, Icon::Speaker, "Som do sistema", None, self.system_audio).on_hover_text("Gravar o som que sai do computador").clicked() {
                            self.system_audio = !self.system_audio;
                        }
                        if bar_button(ui, Icon::Mic, "Microfone", None, self.mic).on_hover_text("Gravar a sua voz pelo microfone").clicked() {
                            self.mic = !self.mic;
                        }
                        ui.add_space(4.0);
                        if bar_button(ui, Icon::Close, "Cancelar", None, false).clicked() {
                            action = Some(false);
                        }
                    });
                });
        });
        self.toolbar = resp.response.rect;
        action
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

fn irect_to_rect(r: IRect) -> Rect {
    Rect::from_min_size(pos2(r.x as f32, r.y as f32), vec2(r.w as f32, r.h as f32))
}

/// At least `min` wide and tall, inside the image.
fn grow_to(r: Rect, min: f32, img_w: f32, img_h: f32) -> Rect {
    let w = r.width().max(min).min(img_w);
    let h = r.height().max(min).min(img_h);
    let x = r.min.x.min(img_w - w).max(0.0);
    let y = r.min.y.min(img_h - h).max(0.0);
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

/// Corners and edge middles of the area (points), where the handles are drawn.
pub(crate) fn handle_points(r: Rect) -> [Pos2; 8] {
    let (l, t, rt, b) = (r.min.x, r.min.y, r.max.x, r.max.y);
    let (cx, cy) = (r.center().x, r.center().y);
    [pos2(l, t), pos2(cx, t), pos2(rt, t), pos2(rt, cy), pos2(rt, b), pos2(cx, b), pos2(l, b), pos2(l, cy)]
}

/// What a press at `p` (points) grabs: an edge or corner within a few points of the border,
/// the area itself (to move it), or nothing (outside).
pub(crate) fn hit_test(r: Rect, p: Pos2) -> Option<Grab> {
    const NEAR: f32 = 8.0;
    if !r.expand(NEAR).contains(p) {
        return None;
    }
    let mut e = 0u8;
    if (p.x - r.min.x).abs() <= NEAR {
        e |= 1;
    } else if (p.x - r.max.x).abs() <= NEAR {
        e |= 2;
    }
    if (p.y - r.min.y).abs() <= NEAR {
        e |= 4;
    } else if (p.y - r.max.y).abs() <= NEAR {
        e |= 8;
    }
    if e != 0 {
        Some(Grab::Edges(e))
    } else if r.contains(p) {
        Some(Grab::Move)
    } else {
        None
    }
}

/// The area after dragging by `d` (image px), kept inside the image and not too small.
pub(crate) fn adjust(g: Grab, a: Rect, d: egui::Vec2, img_w: f32, img_h: f32) -> Rect {
    match g {
        Grab::Move => {
            let x = (a.min.x + d.x).clamp(0.0, (img_w - a.width()).max(0.0));
            let y = (a.min.y + d.y).clamp(0.0, (img_h - a.height()).max(0.0));
            Rect::from_min_size(pos2(x, y), a.size())
        }
        Grab::Edges(e) => {
            let mut r = a;
            if e & 1 != 0 {
                r.min.x = (a.min.x + d.x).clamp(0.0, a.max.x - MIN_VIDEO);
            }
            if e & 2 != 0 {
                r.max.x = (a.max.x + d.x).clamp(a.min.x + MIN_VIDEO, img_w);
            }
            if e & 4 != 0 {
                r.min.y = (a.min.y + d.y).clamp(0.0, a.max.y - MIN_VIDEO);
            }
            if e & 8 != 0 {
                r.max.y = (a.max.y + d.y).clamp(a.min.y + MIN_VIDEO, img_h);
            }
            r
        }
    }
}

/// A toolbar button on a dark background: icon and label, filled when `on` (with `fill`, or a
/// light tint for switches).
pub fn bar_button(ui: &mut egui::Ui, icon: Icon, label: &str, fill: Option<Color32>, on: bool) -> egui::Response {
    let font = FontId::proportional(13.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, Color32::WHITE);
    let size = vec2(galley.size().x + 40.0, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let bg = match (fill, on) {
        (Some(f), _) => if resp.hovered() { f.gamma_multiply(1.15) } else { f },
        (None, true) => Color32::from_white_alpha(if resp.hovered() { 60 } else { 42 }),
        (None, false) => {
            if resp.hovered() {
                Color32::from_white_alpha(22)
            } else {
                Color32::TRANSPARENT
            }
        }
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(8), bg);
    let fg = if fill.is_none() && !on && icon != Icon::Close { Color32::from_white_alpha(140) } else { Color32::WHITE };
    let ir = Rect::from_center_size(pos2(rect.min.x + 19.0, rect.center().y), vec2(18.0, 18.0));
    ui_kit::draw_icon(p, ir, icon, fg);
    if fill.is_none() && !on && matches!(icon, Icon::Speaker | Icon::Mic) {
        // switched off: struck through
        p.line_segment([ir.left_bottom() + vec2(2.0, -2.0), ir.right_top() + vec2(-2.0, 2.0)], Stroke::new(1.8, fg));
    }
    p.galley(pos2(rect.min.x + 32.0, rect.center().y - galley.size().y / 2.0), galley, fg);
    resp
}

fn pill(p: &egui::Painter, pos: Pos2, align: Align2, text: &str) {
    let galley = p.layout_no_wrap(text.to_string(), FontId::proportional(13.0), Color32::WHITE);
    let size = galley.size() + vec2(20.0, 10.0);
    let rect = align.anchor_size(pos, size);
    p.rect_filled(rect, CornerRadius::same(8), Color32::from_black_alpha(185));
    p.galley(rect.min + vec2(10.0, 5.0), galley, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_and_moves() {
        let r = Rect::from_min_max(pos2(100.0, 100.0), pos2(300.0, 200.0));
        assert!(matches!(hit_test(r, pos2(100.0, 100.0)), Some(Grab::Edges(5))));
        assert!(matches!(hit_test(r, pos2(302.0, 150.0)), Some(Grab::Edges(2))));
        assert!(matches!(hit_test(r, pos2(200.0, 150.0)), Some(Grab::Move)));
        assert!(hit_test(r, pos2(10.0, 10.0)).is_none());
        // moving stays inside the image
        let m = adjust(Grab::Move, r, vec2(-500.0, 0.0), 1000.0, 800.0);
        assert_eq!(m.min.x, 0.0);
        assert_eq!(m.width(), 200.0);
        // the left edge cannot cross the right one
        let e = adjust(Grab::Edges(1), r, vec2(400.0, 0.0), 1000.0, 800.0);
        assert_eq!(e.width(), MIN_VIDEO);
    }
}
