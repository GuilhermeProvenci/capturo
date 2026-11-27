//! Capturo's look outside the window: the logo (window, tray and .exe icon) and the pictures the
//! installer shows. `capturo --write-assets <folder>` regenerates app/assets.

use ab_glyph::FontArc;
use egui::Color32;
use tiny_skia::{Color, FillRule, GradientStop, LineCap, LinearGradient, Paint, PathBuilder, Pixmap, Point, Rect, SpreadMode, Stroke, Transform};

pub const BLUE: (u8, u8, u8) = (59, 130, 246);
pub const VIOLET: (u8, u8, u8) = (109, 74, 255);

fn rgb(c: (u8, u8, u8), a: f32) -> Color {
    Color::from_rgba8(c.0, c.1, c.2, (a * 255.0).round() as u8)
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let k = 0.5523 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn gradient(x0: f32, y0: f32, x1: f32, y1: f32, a: Color, b: Color) -> Paint<'static> {
    let shader = LinearGradient::new(Point::from_xy(x0, y0), Point::from_xy(x1, y1), vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)], SpreadMode::Pad, Transform::identity())
        .expect("gradient");
    Paint { shader, anti_alias: true, ..Default::default() }
}

/// The logo: a blue-to-violet rounded square with a white viewfinder and a dot.
pub fn draw_logo(pm: &mut Pixmap, x: f32, y: f32, s: f32, with_tile: bool) {
    if with_tile {
        if let Some(p) = rounded_rect(x, y, s, s, s * 0.235) {
            pm.fill_path(&p, &gradient(x, y, x + s, y + s, rgb(BLUE, 1.0), rgb(VIOLET, 1.0)), FillRule::Winding, Transform::identity(), None);
            // soft highlight on the upper half
            let hl = gradient(x, y, x, y + s * 0.6, Color::from_rgba8(255, 255, 255, 46), Color::from_rgba8(255, 255, 255, 0));
            pm.fill_path(&p, &hl, FillRule::Winding, Transform::identity(), None);
        }
    }
    let mut white = Paint::default();
    white.anti_alias = true;
    white.set_color_rgba8(255, 255, 255, 255);
    let inset = s * 0.25;
    let arm = s * 0.16;
    let w = (s * 0.075).max(1.2);
    let st = Stroke { width: w, line_cap: LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() };
    let (l, t, r, b) = (x + inset, y + inset, x + s - inset, y + s - inset);
    for (cx, cy, dx, dy) in [(l, t, 1.0, 1.0), (r, t, -1.0, 1.0), (r, b, -1.0, -1.0), (l, b, 1.0, -1.0)] {
        let mut pb = PathBuilder::new();
        pb.move_to(cx, cy + dy * arm);
        pb.line_to(cx, cy);
        pb.line_to(cx + dx * arm, cy);
        if let Some(p) = pb.finish() {
            pm.stroke_path(&p, &white, &st, Transform::identity(), None);
        }
    }
    if let Some(c) = PathBuilder::from_circle(x + s / 2.0, y + s / 2.0, s * 0.085) {
        pm.fill_path(&c, &white, FillRule::Winding, Transform::identity(), None);
    }
}

pub fn logo_rgba(size: u32) -> Vec<u8> {
    let mut pm = Pixmap::new(size, size).expect("pixmap");
    let pad = (size as f32 * 0.03).max(0.0);
    draw_logo(&mut pm, pad, pad, size as f32 - 2.0 * pad, true);
    crate::render::rgba_from_pixmap(&pm).into_raw()
}

pub fn app_icon() -> egui::IconData {
    egui::IconData { rgba: logo_rgba(64), width: 64, height: 64 }
}

fn png_bytes(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_raw(w, h, rgba.to_vec()).expect("image");
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).expect("png");
    out.into_inner()
}

/// A Windows .ico holding PNG images at the usual sizes.
pub fn ico_bytes() -> Vec<u8> {
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 96, 128, 256];
    let pngs: Vec<Vec<u8>> = sizes.iter().map(|&s| png_bytes(&logo_rgba(s), s, s)).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (s, png) in sizes.iter().zip(&pngs) {
        let d = if *s >= 256 { 0 } else { *s as u8 };
        out.extend_from_slice(&[d, d, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for png in pngs {
        out.extend_from_slice(&png);
    }
    out
}

fn load_font(files: &[&str]) -> Option<FontArc> {
    for f in files {
        if let Ok(b) = std::fs::read(std::path::Path::new(r"C:\Windows\Fonts").join(f)) {
            if let Ok(font) = FontArc::try_from_vec(b) {
                return Some(font);
            }
        }
    }
    None
}

/// Soft background for the installer pages: a few large, faint brand-coloured circles.
fn background(w: u32, h: u32, dark: bool) -> Pixmap {
    let mut pm = Pixmap::new(w, h).expect("pixmap");
    let (a, b) = if dark { ((22, 24, 30), (28, 31, 42)) } else { ((248, 250, 255), (236, 241, 253)) };
    let full = Rect::from_xywh(0.0, 0.0, w as f32, h as f32).unwrap();
    pm.fill_rect(full, &gradient(0.0, 0.0, w as f32, h as f32, rgb(a, 1.0), rgb(b, 1.0)), Transform::identity(), None);
    let (wf, hf) = (w as f32, h as f32);
    let alpha = if dark { 0.16 } else { 0.10 };
    for (cx, cy, r, c) in [(wf * 1.02, hf * 1.05, hf * 0.62, VIOLET), (wf * 0.88, hf * 0.98, hf * 0.38, BLUE), (wf * -0.05, hf * -0.12, hf * 0.34, BLUE)] {
        if let Some(p) = PathBuilder::from_circle(cx, cy, r) {
            let paint = gradient(cx - r, cy - r, cx + r, cy + r, rgb(c, alpha), rgb(c, alpha * 0.2));
            pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }
    pm
}

/// The tall picture on the installer's first and last pages: brand gradient, logo and name.
fn side_image(w: u32, h: u32, title: &FontArc, body: &FontArc) -> Pixmap {
    let mut pm = Pixmap::new(w, h).expect("pixmap");
    let (wf, hf) = (w as f32, h as f32);
    let full = Rect::from_xywh(0.0, 0.0, wf, hf).unwrap();
    pm.fill_rect(full, &gradient(0.0, 0.0, wf * 0.4, hf, rgb(BLUE, 1.0), rgb(VIOLET, 1.0)), Transform::identity(), None);
    for (cx, cy, r, a) in [(wf * 1.1, hf * 0.08, wf * 0.7, 0.10), (wf * -0.2, hf * 0.95, wf * 0.8, 0.08), (wf * 0.9, hf * 0.78, wf * 0.25, 0.07)] {
        if let Some(p) = PathBuilder::from_circle(cx, cy, r) {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color(Color::from_rgba(1.0, 1.0, 1.0, a).unwrap());
            pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }
    // logo: a frosted tile with the white mark
    let ls = wf * 0.46;
    let (lx, ly) = ((wf - ls) / 2.0, hf * 0.30);
    if let Some(p) = rounded_rect(lx, ly, ls, ls, ls * 0.235) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(Color::from_rgba(1.0, 1.0, 1.0, 0.16).unwrap());
        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        paint.set_color(Color::from_rgba(1.0, 1.0, 1.0, 0.35).unwrap());
        pm.stroke_path(&p, &paint, &Stroke { width: (wf / 160.0).max(1.0), ..Default::default() }, Transform::identity(), None);
    }
    draw_logo(&mut pm, lx, ly, ls, false);
    let tpx = wf * 0.15;
    let (tw, _) = crate::render::measure_text(title, "Capturo", tpx);
    crate::render::draw_text(&mut pm, title, "Capturo", (wf - tw) / 2.0, ly + ls + hf * 0.05, tpx, Color32::WHITE);
    let spx = wf * 0.062;
    for (i, line) in ["Capturas de tela,", "anotações e vídeos"].iter().enumerate() {
        let (sw, _) = crate::render::measure_text(body, line, spx);
        crate::render::draw_text(&mut pm, body, line, (wf - sw) / 2.0, ly + ls + hf * 0.05 + tpx * 1.45 + i as f32 * spx * 1.35, spx, Color32::from_rgba_unmultiplied(255, 255, 255, 215));
    }
    pm
}

fn save(pm: &Pixmap, path: &std::path::Path) -> Result<(), String> {
    crate::render::rgba_from_pixmap(pm).save(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Writes icon.ico, the logo PNG and the installer pictures (several DPI sizes each).
pub fn write_assets(dir: &std::path::Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut written = Vec::new();
    std::fs::write(dir.join("icon.ico"), ico_bytes()).map_err(|e| e.to_string())?;
    written.push("icon.ico".to_string());
    let logo = logo_rgba(512);
    image::RgbaImage::from_raw(512, 512, logo).unwrap().save(dir.join("logo.png")).map_err(|e| e.to_string())?;
    written.push("logo.png".into());
    let title = load_font(&["segoeuib.ttf", "seguisb.ttf", "arialbd.ttf"]).ok_or("no bold font")?;
    let body = load_font(&["segoeui.ttf", "arial.ttf"]).ok_or("no font")?;
    // Inno Setup picks the closest size for the DPI: 100 %, 125 %, 150 %, 200 %
    for (i, scale) in [1.0f32, 1.25, 1.5, 2.0].iter().enumerate() {
        let (w, h) = ((164.0 * scale) as u32, (314.0 * scale) as u32);
        let name = format!("wizard-side-{}.png", (scale * 100.0) as u32);
        save(&side_image(w, h, &title, &body), &dir.join(&name))?;
        written.push(name);
        let s = (55.0 * scale) as u32;
        let mut small = Pixmap::new(s, s).unwrap();
        draw_logo(&mut small, 0.0, 0.0, s as f32, true);
        let name = format!("wizard-small-{}.png", (scale * 100.0) as u32);
        save(&small, &dir.join(&name))?;
        written.push(name);
        let (bw, bh) = ((620.0 * scale) as u32, (480.0 * scale) as u32);
        for dark in [false, true] {
            let name = format!("wizard-back-{}-{}.png", if dark { "dark" } else { "light" }, (scale * 100.0) as u32);
            save(&background(bw, bh, dark), &dir.join(&name))?;
            written.push(name);
        }
        let _ = i;
    }
    Ok(written)
}
