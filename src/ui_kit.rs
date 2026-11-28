//! Look and feel: a calm light (or dark) theme, vector icons and a few shared widgets.

use crate::render::Tool;
use egui::{pos2, vec2, Color32, CornerRadius, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};

pub const ACCENT: Color32 = Color32::from_rgb(47, 111, 235);
pub const DANGER: Color32 = Color32::from_rgb(214, 58, 58);

pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub canvas: Color32,
    pub hover: Color32,
}

pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            bg: Color32::from_rgb(24, 26, 30),
            panel: Color32::from_rgb(32, 35, 40),
            card: Color32::from_rgb(40, 43, 50),
            border: Color32::from_rgb(56, 60, 68),
            text: Color32::from_rgb(232, 234, 238),
            muted: Color32::from_rgb(150, 156, 168),
            canvas: Color32::from_rgb(18, 19, 22),
            hover: Color32::from_rgb(50, 54, 62),
        }
    } else {
        Palette {
            bg: Color32::from_rgb(244, 245, 248),
            panel: Color32::from_rgb(255, 255, 255),
            card: Color32::from_rgb(255, 255, 255),
            border: Color32::from_rgb(225, 228, 234),
            text: Color32::from_rgb(28, 31, 38),
            muted: Color32::from_rgb(110, 117, 130),
            canvas: Color32::from_rgb(232, 234, 239),
            hover: Color32::from_rgb(238, 241, 247),
        }
    }
}

pub fn apply_theme(ctx: &egui::Context, dark: bool) {
    let p = palette(dark);
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.panel;
    v.extreme_bg_color = if dark { Color32::from_rgb(22, 24, 28) } else { Color32::from_rgb(248, 249, 251) };
    v.faint_bg_color = p.hover;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.selection.bg_fill = ACCENT.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.hyperlink_color = ACCENT;
    v.override_text_color = Some(p.text);
    let r = CornerRadius::same(8);
    v.widgets.noninteractive.corner_radius = r;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.inactive.corner_radius = r;
    // bg_fill is also the slider rail, so it must stand out from the panel
    v.widgets.inactive.bg_fill = if dark { Color32::from_rgb(62, 66, 76) } else { Color32::from_rgb(222, 226, 233) };
    v.widgets.inactive.weak_bg_fill = p.card;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.hovered.corner_radius = r;
    v.widgets.hovered.bg_fill = p.hover;
    v.widgets.hovered.weak_bg_fill = p.hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT.gamma_multiply(0.6));
    v.widgets.active.corner_radius = r;
    v.widgets.active.bg_fill = ACCENT.gamma_multiply(0.25);
    v.widgets.active.weak_bg_fill = ACCENT.gamma_multiply(0.25);
    v.widgets.open.corner_radius = r;
    v.popup_shadow = egui::epaint::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(40) };
    v.window_shadow = egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(50) };
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.slider_width = 150.0;
        use egui::{FontId, TextStyle};
        s.text_styles.insert(TextStyle::Body, FontId::proportional(14.5));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(14.5));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(20.0));
    });
}

// ---------------------------------------------------------------- icons

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Tool(Tool),
    Region,
    Screen,
    Window,
    LastRegion,
    Timer,
    Picker,
    Video,
    Stop,
    Undo,
    Redo,
    Copy,
    Save,
    Trash,
    Folder,
    Edit,
    Gear,
    Back,
    Play,
    Fit,
    Plus,
    Minus,
    Frame,
    Resize,
    Record,
    Pause,
    Speaker,
    Mic,
    Close,
    Grip,
}

pub fn draw_icon(p: &Painter, r: Rect, icon: Icon, c: Color32) {
    let s = Stroke::new(1.7, c);
    let m = r.shrink(r.width() * 0.18);
    let at = |x: f32, y: f32| pos2(m.min.x + m.width() * x, m.min.y + m.height() * y);
    let poly = |pts: Vec<Pos2>| Shape::line(pts, s);
    match icon {
        Icon::Tool(Tool::Select) => {
            let pts = vec![at(0.2, 0.05), at(0.2, 0.85), at(0.42, 0.65), at(0.58, 0.98), at(0.7, 0.92), at(0.55, 0.6), at(0.85, 0.6)];
            p.add(Shape::closed_line(pts, s));
        }
        Icon::Tool(Tool::Arrow) => {
            p.line_segment([at(0.1, 0.9), at(0.85, 0.15)], s);
            p.add(Shape::convex_polygon(vec![at(0.95, 0.05), at(0.5, 0.18), at(0.82, 0.5)], c, Stroke::NONE));
        }
        Icon::Tool(Tool::Line) => {
            p.line_segment([at(0.1, 0.9), at(0.9, 0.1)], Stroke::new(2.0, c));
        }
        Icon::Tool(Tool::Rect) => {
            p.rect_stroke(Rect::from_min_max(at(0.05, 0.2), at(0.95, 0.8)), CornerRadius::same(2), s, StrokeKind::Middle);
        }
        Icon::Tool(Tool::Ellipse) => {
            let rc = Rect::from_min_max(at(0.05, 0.15), at(0.95, 0.85));
            p.add(egui::epaint::EllipseShape::stroke(rc.center(), rc.size() / 2.0, s));
        }
        Icon::Tool(Tool::Text) => {
            p.line_segment([at(0.12, 0.12), at(0.88, 0.12)], Stroke::new(2.2, c));
            p.line_segment([at(0.5, 0.12), at(0.5, 0.92)], Stroke::new(2.2, c));
        }
        Icon::Tool(Tool::Number) => {
            p.circle_filled(m.center(), m.width() * 0.48, c);
            // the digit must contrast with the disc, which is light in the dark theme
            let light = (c.r() as u32 + c.g() as u32 + c.b() as u32) > 450;
            let digit = if light { Color32::from_rgb(24, 26, 30) } else { Color32::WHITE };
            p.text(m.center(), egui::Align2::CENTER_CENTER, "1", egui::FontId::proportional(m.height() * 0.75), digit);
        }
        Icon::Tool(Tool::Highlight) => {
            p.rect_filled(Rect::from_min_max(at(0.0, 0.55), at(1.0, 0.95)), 2.0, Color32::from_rgb(255, 214, 0).gamma_multiply(0.85));
            p.add(poly(vec![at(0.3, 0.6), at(0.55, 0.05), at(0.85, 0.2), at(0.6, 0.72)]));
        }
        Icon::Tool(Tool::Blur) => {
            for (i, a) in [0.9, 0.6, 0.35].iter().enumerate() {
                for j in 0..3 {
                    let cell = Rect::from_min_size(at(j as f32 * 0.34, i as f32 * 0.34), vec2(m.width() * 0.3, m.height() * 0.3));
                    p.rect_filled(cell, 1.0, c.gamma_multiply(if (i + j) % 2 == 0 { *a } else { a * 0.5 }));
                }
            }
        }
        Icon::Tool(Tool::Pen) => {
            let pts: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let t = i as f32 / 20.0;
                    at(0.05 + 0.9 * t, 0.5 + 0.3 * (t * 9.0).sin() * (1.0 - t * 0.5))
                })
                .collect();
            p.add(poly(pts));
        }
        Icon::Tool(Tool::Magnifier) => {
            p.circle_stroke(at(0.42, 0.42), m.width() * 0.33, s);
            p.line_segment([at(0.66, 0.66), at(0.95, 0.95)], Stroke::new(2.4, c));
        }
        Icon::Tool(Tool::Crop) => {
            p.add(poly(vec![at(0.25, 0.0), at(0.25, 0.75), at(1.0, 0.75)]));
            p.add(poly(vec![at(0.0, 0.25), at(0.75, 0.25), at(0.75, 1.0)]));
        }
        Icon::Region => {
            let rc = Rect::from_min_max(at(0.05, 0.12), at(0.95, 0.88));
            p.add(Shape::dashed_line(&[rc.left_top(), rc.right_top(), rc.right_bottom(), rc.left_bottom(), rc.left_top()], s, 3.0, 2.5));
            p.line_segment([at(0.5, 0.35), at(0.5, 0.65)], s);
            p.line_segment([at(0.35, 0.5), at(0.65, 0.5)], s);
        }
        Icon::Screen => {
            p.rect_stroke(Rect::from_min_max(at(0.0, 0.08), at(1.0, 0.72)), CornerRadius::same(2), s, StrokeKind::Middle);
            p.line_segment([at(0.5, 0.72), at(0.5, 0.9)], s);
            p.line_segment([at(0.28, 0.92), at(0.72, 0.92)], s);
        }
        Icon::Window => {
            let rc = Rect::from_min_max(at(0.0, 0.1), at(1.0, 0.9));
            p.rect_stroke(rc, CornerRadius::same(2), s, StrokeKind::Middle);
            p.line_segment([at(0.0, 0.3), at(1.0, 0.3)], s);
            p.circle_filled(at(0.12, 0.2), 1.3, c);
            p.circle_filled(at(0.24, 0.2), 1.3, c);
        }
        Icon::LastRegion => {
            p.rect_stroke(Rect::from_min_max(at(0.2, 0.2), at(1.0, 0.9)), CornerRadius::same(2), s, StrokeKind::Middle);
            p.add(poly(vec![at(0.0, 0.62), at(0.0, 0.0), at(0.62, 0.0)]));
        }
        Icon::Timer => {
            p.circle_stroke(at(0.5, 0.55), m.width() * 0.42, s);
            p.line_segment([at(0.5, 0.55), at(0.5, 0.3)], s);
            p.line_segment([at(0.5, 0.55), at(0.68, 0.62)], s);
            p.line_segment([at(0.38, 0.0), at(0.62, 0.0)], s);
        }
        Icon::Picker => {
            p.add(poly(vec![at(0.1, 0.9), at(0.15, 0.65), at(0.6, 0.2), at(0.8, 0.4), at(0.35, 0.85), at(0.1, 0.9)]));
            p.circle_filled(at(0.82, 0.18), m.width() * 0.16, c);
        }
        Icon::Video => {
            p.rect_stroke(Rect::from_min_max(at(0.0, 0.2), at(0.68, 0.8)), CornerRadius::same(2), s, StrokeKind::Middle);
            p.add(Shape::convex_polygon(vec![at(0.72, 0.5), at(1.0, 0.25), at(1.0, 0.75)], c, Stroke::NONE));
        }
        Icon::Stop => {
            p.rect_filled(Rect::from_min_max(at(0.15, 0.15), at(0.85, 0.85)), 2.0, c);
        }
        Icon::Play => {
            p.add(Shape::convex_polygon(vec![at(0.2, 0.08), at(0.92, 0.5), at(0.2, 0.92)], c, Stroke::NONE));
        }
        Icon::Undo | Icon::Redo => {
            // a half circle over the top, ending in a downward chevron on the left (undo) or right (redo)
            let flip = icon == Icon::Redo;
            let fx = |x: f32| if flip { 1.0 - x } else { x };
            let pts: Vec<Pos2> = (0..=14)
                .map(|i| {
                    let a = std::f32::consts::PI * i as f32 / 14.0;
                    at(fx(0.5 + 0.36 * a.cos()), 0.68 - 0.4 * a.sin())
                })
                .collect();
            p.add(poly(pts));
            p.add(poly(vec![at(fx(0.0), 0.46), at(fx(0.14), 0.7), at(fx(0.34), 0.5)]));
        }
        Icon::Copy => {
            p.rect_stroke(Rect::from_min_max(at(0.3, 0.3), at(1.0, 1.0)), CornerRadius::same(2), s, StrokeKind::Middle);
            p.add(poly(vec![at(0.7, 0.18), at(0.7, 0.0), at(0.0, 0.0), at(0.0, 0.7), at(0.18, 0.7)]));
        }
        Icon::Save => {
            p.add(poly(vec![at(0.5, 0.0), at(0.5, 0.62)]));
            p.add(poly(vec![at(0.25, 0.38), at(0.5, 0.62), at(0.75, 0.38)]));
            p.add(poly(vec![at(0.05, 0.7), at(0.05, 0.95), at(0.95, 0.95), at(0.95, 0.7)]));
        }
        Icon::Trash => {
            p.line_segment([at(0.05, 0.18), at(0.95, 0.18)], s);
            p.add(poly(vec![at(0.35, 0.18), at(0.38, 0.02), at(0.62, 0.02), at(0.65, 0.18)]));
            p.add(poly(vec![at(0.15, 0.18), at(0.22, 0.98), at(0.78, 0.98), at(0.85, 0.18)]));
        }
        Icon::Folder => {
            p.add(Shape::closed_line(vec![at(0.0, 0.15), at(0.38, 0.15), at(0.48, 0.28), at(1.0, 0.28), at(1.0, 0.88), at(0.0, 0.88)], s));
        }
        Icon::Edit => {
            p.add(Shape::closed_line(vec![at(0.1, 0.9), at(0.15, 0.68), at(0.7, 0.13), at(0.88, 0.31), at(0.33, 0.86)], s));
        }
        Icon::Gear => {
            let c0 = m.center();
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let d = vec2(a.cos(), a.sin());
                p.line_segment([c0 + d * m.width() * 0.3, c0 + d * m.width() * 0.5], Stroke::new(2.6, c));
            }
            p.circle_stroke(c0, m.width() * 0.3, s);
            p.circle_stroke(c0, m.width() * 0.1, s);
        }
        Icon::Back => {
            p.add(poly(vec![at(0.6, 0.1), at(0.2, 0.5), at(0.6, 0.9)]));
        }
        Icon::Fit => {
            for (a, b, d) in [(at(0.0, 0.3), at(0.0, 0.0), at(0.3, 0.0)), (at(0.7, 0.0), at(1.0, 0.0), at(1.0, 0.3)), (at(1.0, 0.7), at(1.0, 1.0), at(0.7, 1.0)), (at(0.3, 1.0), at(0.0, 1.0), at(0.0, 0.7))] {
                p.add(poly(vec![a, b, d]));
            }
        }
        Icon::Plus => {
            p.line_segment([at(0.5, 0.1), at(0.5, 0.9)], s);
            p.line_segment([at(0.1, 0.5), at(0.9, 0.5)], s);
        }
        Icon::Minus => {
            p.line_segment([at(0.1, 0.5), at(0.9, 0.5)], s);
        }
        Icon::Frame => {
            p.rect_stroke(Rect::from_min_max(at(0.0, 0.0), at(0.9, 0.9)), CornerRadius::same(4), Stroke::new(2.4, c), StrokeKind::Middle);
            p.line_segment([at(0.95, 0.15), at(0.95, 1.0)], Stroke::new(1.5, c.gamma_multiply(0.5)));
            p.line_segment([at(0.15, 0.97), at(0.95, 0.97)], Stroke::new(1.5, c.gamma_multiply(0.5)));
        }
        Icon::Resize => {
            p.rect_stroke(Rect::from_min_max(at(0.0, 0.4), at(0.6, 1.0)), CornerRadius::same(1), s, StrokeKind::Middle);
            p.add(poly(vec![at(0.45, 0.0), at(1.0, 0.0), at(1.0, 0.55)]));
            p.line_segment([at(1.0, 0.0), at(0.55, 0.45)], s);
        }
        Icon::Record => {
            p.circle_filled(m.center(), m.width() * 0.4, c);
        }
        Icon::Pause => {
            p.rect_filled(Rect::from_min_max(at(0.18, 0.1), at(0.4, 0.9)), 1.5, c);
            p.rect_filled(Rect::from_min_max(at(0.6, 0.1), at(0.82, 0.9)), 1.5, c);
        }
        Icon::Speaker => {
            p.add(Shape::convex_polygon(vec![at(0.0, 0.35), at(0.22, 0.35), at(0.5, 0.08), at(0.5, 0.92), at(0.22, 0.65), at(0.0, 0.65)], c, Stroke::NONE));
            let arc = |r: f32| -> Vec<Pos2> {
                (0..=10)
                    .map(|i| {
                        let a = -0.9 + 1.8 * i as f32 / 10.0;
                        at(0.5 + r * a.cos(), 0.5 + r * a.sin())
                    })
                    .collect()
            };
            p.add(poly(arc(0.22)));
            p.add(poly(arc(0.42)));
        }
        Icon::Mic => {
            p.rect_filled(Rect::from_min_max(at(0.34, 0.0), at(0.66, 0.6)), CornerRadius::same(5), c);
            let pts: Vec<Pos2> = (0..=12)
                .map(|i| {
                    let a = std::f32::consts::PI * i as f32 / 12.0;
                    at(0.5 + 0.3 * a.cos(), 0.42 + 0.3 * a.sin())
                })
                .collect();
            p.add(poly(pts));
            p.line_segment([at(0.5, 0.72), at(0.5, 0.95)], s);
            p.line_segment([at(0.32, 0.97), at(0.68, 0.97)], s);
        }
        Icon::Close => {
            p.line_segment([at(0.15, 0.15), at(0.85, 0.85)], s);
            p.line_segment([at(0.85, 0.15), at(0.15, 0.85)], s);
        }
        Icon::Grip => {
            for i in 0..3 {
                for j in 0..2 {
                    p.circle_filled(at(0.32 + j as f32 * 0.36, 0.15 + i as f32 * 0.35), 1.6, c);
                }
            }
        }
    }
}

/// Square icon button with tooltip.
pub fn icon_button(ui: &mut Ui, icon: Icon, tip: &str, selected: bool, size: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let dark = ui.visuals().dark_mode;
    let pal = palette(dark);
    let fill = if selected {
        ACCENT
    } else if resp.hovered() {
        pal.hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    let col = if selected { Color32::WHITE } else { pal.text };
    let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(size * 0.62));
    draw_icon(ui.painter(), icon_rect, icon, col);
    resp.on_hover_text(tip)
}

/// Icon + label button, optionally filled with the accent colour.
pub fn action_button(ui: &mut Ui, icon: Icon, label: &str, primary: bool) -> Response {
    let pal = palette(ui.visuals().dark_mode);
    let font = egui::FontId::proportional(14.0);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, Color32::WHITE);
    let w = 18.0 + 8.0 + galley.size().x + 26.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 34.0), Sense::click());
    let (fill, fg, stroke) = if primary {
        (if resp.hovered() { ACCENT.gamma_multiply(0.9) } else { ACCENT }, Color32::WHITE, Stroke::NONE)
    } else {
        (if resp.hovered() { pal.hover } else { pal.card }, pal.text, Stroke::new(1.0, pal.border))
    };
    ui.painter().rect(rect, CornerRadius::same(9), fill, stroke, StrokeKind::Inside);
    let ir = Rect::from_min_size(pos2(rect.min.x + 12.0, rect.center().y - 9.0), Vec2::splat(18.0));
    draw_icon(ui.painter(), ir, icon, fg);
    ui.painter().text(pos2(ir.max.x + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(14.0), fg);
    resp
}

/// A large capture tile used on the home screen.
pub fn capture_tile(ui: &mut Ui, icon: Icon, title: &str, hint: &str, width: f32) -> Response {
    let pal = palette(ui.visuals().dark_mode);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 64.0), Sense::click());
    let hovered = resp.hovered();
    ui.painter().rect(
        rect,
        CornerRadius::same(12),
        if hovered { pal.hover } else { pal.card },
        Stroke::new(1.0, if hovered { ACCENT.gamma_multiply(0.7) } else { pal.border }),
        StrokeKind::Inside,
    );
    let badge = Rect::from_min_size(pos2(rect.min.x + 12.0, rect.center().y - 18.0), Vec2::splat(36.0));
    ui.painter().rect_filled(badge, CornerRadius::same(10), ACCENT.gamma_multiply(if hovered { 0.22 } else { 0.12 }));
    draw_icon(ui.painter(), badge.shrink(8.0), icon, ACCENT);
    ui.painter().text(pos2(badge.max.x + 12.0, rect.center().y - 9.0), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(15.0), pal.text);
    ui.painter().text(pos2(badge.max.x + 12.0, rect.center().y + 11.0), egui::Align2::LEFT_CENTER, hint, egui::FontId::proportional(12.0), pal.muted);
    resp
}

pub fn app_icon() -> egui::IconData {
    crate::brand::app_icon()
}
