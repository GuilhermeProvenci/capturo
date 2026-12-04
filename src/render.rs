//! Annotation model and the rasterizer that bakes annotations into the picture.
//! The editor shows exactly what `render` produces, so screen and saved file match.

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use egui::{Color32, Pos2, Rect};
use image::RgbaImage;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Tool {
    Select,
    Arrow,
    Line,
    Rect,
    Ellipse,
    Text,
    Number,
    Highlight,
    Blur,
    Pen,
    Magnifier,
    Crop,
}

impl Tool {
    pub const ALL: [Tool; 12] = [
        Tool::Select,
        Tool::Arrow,
        Tool::Line,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Text,
        Tool::Number,
        Tool::Highlight,
        Tool::Blur,
        Tool::Pen,
        Tool::Magnifier,
        Tool::Crop,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Selecionar",
            Tool::Arrow => "Seta",
            Tool::Line => "Linha",
            Tool::Rect => "Retângulo",
            Tool::Ellipse => "Elipse",
            Tool::Text => "Texto",
            Tool::Number => "Numeração",
            Tool::Highlight => "Marca-texto",
            Tool::Blur => "Desfocar",
            Tool::Pen => "Caneta",
            Tool::Magnifier => "Lupa",
            Tool::Crop => "Recortar",
        }
    }
    /// Its keyboard shortcut's id (shortcuts.rs).
    pub fn shortcut(self) -> &'static str {
        match self {
            Tool::Select => "tool_select",
            Tool::Arrow => "tool_arrow",
            Tool::Line => "tool_line",
            Tool::Rect => "tool_rect",
            Tool::Ellipse => "tool_ellipse",
            Tool::Text => "tool_text",
            Tool::Number => "tool_number",
            Tool::Highlight => "tool_highlight",
            Tool::Blur => "tool_blur",
            Tool::Pen => "tool_pen",
            Tool::Magnifier => "tool_magnifier",
            Tool::Crop => "tool_crop",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NumberStyle {
    Number,
    Letter,
    Roman,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShapeKind {
    Arrow,
    Line,
    Rect,
    Ellipse,
    Text,
    Number,
    Highlight,
    Blur,
    Pen,
    Magnifier,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub color: Color32,
    pub thickness: f32,
    pub shadow: bool,
    pub fill: bool,
    pub radius: f32,
    pub text_pt: f32,
    pub outline: bool,
    pub blur_radius: u32,
    pub pixelate: bool,
    pub number_style: NumberStyle,
    pub zoom: f32,
}

impl Style {
    /// Defaults per tool, from the original's settings constructors (see MECHANICS.md).
    pub fn for_tool(tool: Tool) -> Style {
        let base = Style {
            color: Color32::from_rgb(255, 0, 0), // DrawableSettings ForeColor = Red
            thickness: 2.0,                      // DrawableSettings Thickness = 2
            shadow: true,                        // ShadowLevel = 0.5
            fill: false,
            radius: 5.0,     // RectangleSettings Radius = 5
            text_pt: 14.0,   // Arial 14
            outline: false,  // GlowWidth 0
            blur_radius: 17, // BlurSettings Radius = 17
            pixelate: false,
            number_style: NumberStyle::Number,
            zoom: 2.0, // MagnifyingGlass zoomFactor = 2
        };
        match tool {
            Tool::Arrow | Tool::Line => Style { thickness: 4.0, ..base },
            Tool::Pen => Style { shadow: false, ..base },
            Tool::Highlight => Style { color: Color32::from_rgb(255, 255, 0), shadow: false, ..base },
            Tool::Number => Style { thickness: 3.0, ..base },
            Tool::Magnifier => Style {
                color: Color32::from_rgb(43, 69, 113),
                thickness: 3.0,
                shadow: true,
                ..base
            },
            Tool::Blur => Style { shadow: false, ..base },
            _ => base,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub kind: ShapeKind,
    pub a: Pos2,
    pub b: Pos2,
    pub points: Vec<Pos2>,
    pub text: String,
    pub n: u32,
    pub style: Style,
}

impl Shape {
    pub fn new(kind: ShapeKind, at: Pos2, style: Style) -> Shape {
        Shape { kind, a: at, b: at, points: vec![at], text: String::new(), n: 1, style }
    }

    pub fn rect(&self) -> Rect {
        Rect::from_two_pos(self.a, self.b)
    }

    pub fn is_two_point(&self) -> bool {
        matches!(self.kind, ShapeKind::Arrow | ShapeKind::Line)
    }

    pub fn is_boxed(&self) -> bool {
        matches!(
            self.kind,
            ShapeKind::Rect | ShapeKind::Ellipse | ShapeKind::Highlight | ShapeKind::Blur | ShapeKind::Magnifier
        )
    }

    pub fn translate(&mut self, d: egui::Vec2) {
        self.a += d;
        self.b += d;
        for p in &mut self.points {
            *p += d;
        }
    }

    pub fn scale(&mut self, s: f32) {
        self.a = (self.a.to_vec2() * s).to_pos2();
        self.b = (self.b.to_vec2() * s).to_pos2();
        for p in &mut self.points {
            *p = (p.to_vec2() * s).to_pos2();
        }
    }

    pub fn number_label(&self) -> String {
        number_label(self.n, self.style.number_style)
    }

    /// NumContainer.CreateFont: bold font of (2 + 3·thickness) pt.
    pub fn number_font_px(&self) -> f32 {
        pt_to_px(2.0 + 3.0 * self.style.thickness)
    }

    /// NumContainer.get_Height: diameter = width of a two-digit label + 5. Two Arial digits are
    /// about 1.11 em and GDI's MeasureString adds about 1/3 em of padding.
    pub fn number_radius(&self) -> f32 {
        (1.445 * self.number_font_px() + 5.0) / 2.0
    }

    /// Bounds in image coordinates (used for hit testing and selection frames).
    pub fn bounds(&self, font: &FontArc) -> Rect {
        let pad = self.style.thickness * 0.5 + 2.0;
        match self.kind {
            ShapeKind::Text => {
                let (w, h) = measure_text(font, &self.text, pt_to_px(self.style.text_pt));
                Rect::from_min_size(self.a, egui::vec2(w.max(10.0), h)).expand(2.0)
            }
            ShapeKind::Number => Rect::from_center_size(self.a, egui::Vec2::splat(self.number_radius() * 2.0)),
            ShapeKind::Pen => {
                let mut r = Rect::NOTHING;
                for p in &self.points {
                    r.extend_with(*p);
                }
                r.expand(pad)
            }
            ShapeKind::Arrow | ShapeKind::Line => self.rect().expand(pad + arrow_head_width(self.style.thickness) * 0.5),
            _ => self.rect().expand(pad),
        }
    }

    /// Distance-aware hit test, in image pixels.
    pub fn hit(&self, p: Pos2, font: &FontArc, tol: f32) -> bool {
        match self.kind {
            ShapeKind::Arrow | ShapeKind::Line => seg_dist(p, self.a, self.b) <= tol + self.style.thickness,
            ShapeKind::Pen => self
                .points
                .windows(2)
                .any(|w| seg_dist(p, w[0], w[1]) <= tol + self.style.thickness),
            ShapeKind::Rect | ShapeKind::Ellipse if !self.style.fill => {
                let r = self.rect();
                r.expand(tol).contains(p) && !r.shrink(tol + self.style.thickness).contains(p)
            }
            _ => self.bounds(font).expand(tol * 0.5).contains(p),
        }
    }
}

pub fn pt_to_px(pt: f32) -> f32 {
    pt * 96.0 / 72.0
}

pub fn number_label(n: u32, style: NumberStyle) -> String {
    match style {
        NumberStyle::Number => n.to_string(),
        NumberStyle::Letter => {
            let mut n = n.max(1);
            let mut s = Vec::new();
            while n > 0 {
                n -= 1;
                s.push((b'A' + (n % 26) as u8) as char);
                n /= 26;
            }
            s.iter().rev().collect()
        }
        NumberStyle::Roman => to_roman(n.max(1)),
    }
}

fn to_roman(mut n: u32) -> String {
    const T: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut s = String::new();
    for (v, r) in T {
        while n >= v {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

fn seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 < 1e-6 {
        return (p - a).length();
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// StyledArrow2 (LineContainer::Draw3, 0x0600083A): head is 6·t wide (±3t).
pub fn arrow_head_width(thickness: f32) -> f32 {
    6.0 * thickness
}


// ---------------------------------------------------------------- text

pub fn measure_text(font: &FontArc, text: &str, px: f32) -> (f32, f32) {
    let sf = font.as_scaled(PxScale::from(px));
    let line_h = sf.height() + sf.line_gap();
    let mut w: f32 = 0.0;
    let mut lines = 0;
    for line in text.split('\n') {
        lines += 1;
        let mut x = 0.0;
        let mut prev = None;
        for c in line.chars() {
            let g = sf.glyph_id(c);
            if let Some(pg) = prev {
                x += sf.kern(pg, g);
            }
            x += sf.h_advance(g);
            prev = Some(g);
        }
        w = w.max(x);
    }
    (w, line_h * lines.max(1) as f32)
}

/// Draws text with its top-left at (x, y). Colour is straight (not premultiplied) RGBA.
pub fn draw_text(pm: &mut Pixmap, font: &FontArc, text: &str, x: f32, y: f32, px: f32, color: Color32) {
    let sf = font.as_scaled(PxScale::from(px));
    let line_h = sf.height() + sf.line_gap();
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    for (li, line) in text.split('\n').enumerate() {
        let baseline = y + sf.ascent() + li as f32 * line_h;
        let mut cx = x;
        let mut prev = None;
        for c in line.chars() {
            let gid = sf.glyph_id(c);
            if let Some(pg) = prev {
                cx += sf.kern(pg, gid);
            }
            let glyph = gid.with_scale_and_position(PxScale::from(px), ab_glyph::point(cx, baseline));
            cx += sf.h_advance(gid);
            prev = Some(gid);
            if let Some(og) = font.outline_glyph(glyph) {
                let bb = og.px_bounds();
                let data = pm.data_mut();
                og.draw(|gx, gy, cov| {
                    let px_x = bb.min.x as i32 + gx as i32;
                    let px_y = bb.min.y as i32 + gy as i32;
                    if px_x < 0 || px_y < 0 || px_x >= w || px_y >= h {
                        return;
                    }
                    let i = ((px_y * w + px_x) * 4) as usize;
                    blend_px(&mut data[i..i + 4], color, cov.clamp(0.0, 1.0));
                });
            }
        }
    }
}

fn blend_px(dst: &mut [u8], c: Color32, cov: f32) {
    let a = c.a() as f32 / 255.0 * cov;
    if a <= 0.0 {
        return;
    }
    let inv = 1.0 - a;
    dst[0] = (c.r() as f32 * a + dst[0] as f32 * inv).round().min(255.0) as u8;
    dst[1] = (c.g() as f32 * a + dst[1] as f32 * inv).round().min(255.0) as u8;
    dst[2] = (c.b() as f32 * a + dst[2] as f32 * inv).round().min(255.0) as u8;
    dst[3] = (255.0 * a + dst[3] as f32 * inv).round().min(255.0) as u8;
}

// ---------------------------------------------------------------- pixmap helpers

pub fn pixmap_from_rgba(img: &RgbaImage) -> Pixmap {
    let mut pm = Pixmap::new(img.width().max(1), img.height().max(1)).expect("pixmap");
    for (dst, src) in pm.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(img.as_raw().as_chunks::<4>().0) {
        let a = src[3] as u32;
        dst[0] = ((src[0] as u32 * a + 127) / 255) as u8;
        dst[1] = ((src[1] as u32 * a + 127) / 255) as u8;
        dst[2] = ((src[2] as u32 * a + 127) / 255) as u8;
        dst[3] = src[3];
    }
    pm
}

pub fn rgba_from_pixmap(pm: &Pixmap) -> RgbaImage {
    let mut out = Vec::with_capacity(pm.data().len());
    for px in pm.data().as_chunks::<4>().0 {
        // premultiplied colour never exceeds alpha, so a transparent pixel is all zeros and
        // dividing by max(alpha, 1) needs no branch
        let a = px[3] as u32;
        let d = a.max(1);
        let un = |v: u8| ((v as u32 * 255 + a / 2) / d).min(255) as u8;
        out.extend_from_slice(&[un(px[0]), un(px[1]), un(px[2]), px[3]]);
    }
    RgbaImage::from_raw(pm.width(), pm.height(), out).expect("image")
}

fn paint(c: Color32, alpha_mul: f32) -> Paint<'static> {
    let mut p = Paint { anti_alias: true, ..Default::default() };
    p.set_color_rgba8(c.r(), c.g(), c.b(), (c.a() as f32 * alpha_mul).round().clamp(0.0, 255.0) as u8);
    p
}

fn stroke(w: f32) -> Stroke {
    Stroke { width: w.max(0.5), line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }
}

fn rounded_rect_path(r: Rect, radius: f32) -> Option<tiny_skia::Path> {
    let rad = radius.min(r.width() / 2.0).min(r.height() / 2.0).max(0.0);
    let (x0, y0, x1, y1) = (r.min.x, r.min.y, r.max.x, r.max.y);
    let mut pb = PathBuilder::new();
    if rad < 0.5 {
        pb.push_rect(tiny_skia::Rect::from_ltrb(x0, y0, x1, y1)?);
        return pb.finish();
    }
    let k = 0.5523 * rad;
    pb.move_to(x0 + rad, y0);
    pb.line_to(x1 - rad, y0);
    pb.cubic_to(x1 - rad + k, y0, x1, y0 + rad - k, x1, y0 + rad);
    pb.line_to(x1, y1 - rad);
    pb.cubic_to(x1, y1 - rad + k, x1 - rad + k, y1, x1 - rad, y1);
    pb.line_to(x0 + rad, y1);
    pb.cubic_to(x0 + rad - k, y1, x0, y1 - rad + k, x0, y1 - rad);
    pb.line_to(x0, y0 + rad);
    pb.cubic_to(x0, y0 + rad - k, x0 + rad - k, y0, x0 + rad, y0);
    pb.close();
    pb.finish()
}

fn oval_path(r: Rect) -> Option<tiny_skia::Path> {
    PathBuilder::from_oval(tiny_skia::Rect::from_ltrb(r.min.x, r.min.y, r.max.x, r.max.y)?)
}

/// Integer pixel rect clipped to the pixmap.
fn clip_rect(r: Rect, w: u32, h: u32) -> Option<(usize, usize, usize, usize)> {
    let x0 = r.min.x.floor().max(0.0) as usize;
    let y0 = r.min.y.floor().max(0.0) as usize;
    let x1 = (r.max.x.ceil().max(0.0) as usize).min(w as usize);
    let y1 = (r.max.y.ceil().max(0.0) as usize).min(h as usize);
    (x1 > x0 + 1 && y1 > y0 + 1).then_some((x0, y0, x1, y1))
}

/// Pixelate: mean colour of radius × radius blocks (as the original's PixelateImage).
fn pixelate(pm: &mut Pixmap, r: Rect, block: u32) {
    let (w, h) = (pm.width(), pm.height());
    let Some((x0, y0, x1, y1)) = clip_rect(r, w, h) else { return };
    let b = block.max(2) as usize;
    let data = pm.data_mut();
    let stride = w as usize * 4;
    let mut by = y0;
    while by < y1 {
        let bh = b.min(y1 - by);
        let mut bx = x0;
        while bx < x1 {
            let bw = b.min(x1 - bx);
            let mut sum = [0u64; 4];
            for y in by..by + bh {
                for x in bx..bx + bw {
                    let i = y * stride + x * 4;
                    for c in 0..4 {
                        sum[c] += data[i + c] as u64;
                    }
                }
            }
            let n = (bw * bh) as u64;
            let avg = [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, (sum[3] / n) as u8];
            for y in by..by + bh {
                for x in bx..bx + bw {
                    let i = y * stride + x * 4;
                    data[i..i + 4].copy_from_slice(&avg);
                }
            }
            bx += b;
        }
        by += b;
    }
}

/// Tent blur of the given radius: two box passes of radius r/2 per axis, which give the same
/// triangle kernel (weights r+1-|i|) the original's BlurImage uses.
fn blur(pm: &mut Pixmap, r: Rect, radius: u32) {
    let (w, h) = (pm.width(), pm.height());
    let Some((x0, y0, x1, y1)) = clip_rect(r, w, h) else { return };
    let (rw, rh) = (x1 - x0, y1 - y0);
    let stride = w as usize * 4;
    let mut buf: Vec<[f32; 4]> = Vec::with_capacity(rw * rh);
    {
        let data = pm.data();
        for y in y0..y1 {
            for x in x0..x1 {
                let i = y * stride + x * 4;
                buf.push([data[i] as f32, data[i + 1] as f32, data[i + 2] as f32, data[i + 3] as f32]);
            }
        }
    }
    let half = (radius / 2).max(1) as i64;
    let mut tmp = vec![[0f32; 4]; rw.max(rh)];
    // one column buffer for the vertical passes, not one allocation per column
    let mut col = vec![[0f32; 4]; rh];
    for _ in 0..2 {
        // horizontal
        for y in 0..rh {
            box_line(&mut buf[y * rw..(y + 1) * rw], 1, rw, half, &mut tmp);
        }
        // vertical
        for x in 0..rw {
            for y in 0..rh {
                col[y] = buf[y * rw + x];
            }
            box_line(&mut col, 1, rh, half, &mut tmp);
            for y in 0..rh {
                buf[y * rw + x] = col[y];
            }
        }
    }
    let data = pm.data_mut();
    for y in 0..rh {
        for x in 0..rw {
            let i = (y0 + y) * stride + (x0 + x) * 4;
            let v = buf[y * rw + x];
            let a = v[3].round().clamp(0.0, 255.0);
            data[i + 3] = a as u8;
            for c in 0..3 {
                data[i + c] = v[c].round().clamp(0.0, a) as u8;
            }
        }
    }
}

/// The same tent blur as `blur`, on one channel (a shadow's alpha).
fn blur_alpha(buf: &mut [f32], w: usize, h: usize, radius: u32) {
    if w == 0 || h == 0 {
        return;
    }
    let r = (radius / 2).max(1) as i64;
    let mut line = vec![0f32; w.max(h)];
    let mut out = vec![0f32; w.max(h)];
    let pass = |line: &mut [f32], out: &mut [f32], n: usize| {
        let get = |i: i64| line[i.clamp(0, n as i64 - 1) as usize];
        let win = (2 * r + 1) as f32;
        let mut acc: f32 = (-r..=r).map(get).sum();
        for i in 0..n as i64 {
            out[i as usize] = acc / win;
            acc += get(i + r + 1) - get(i - r);
        }
        line[..n].copy_from_slice(&out[..n]);
    };
    for _ in 0..2 {
        for y in 0..h {
            pass(&mut buf[y * w..(y + 1) * w], &mut out, w);
        }
        for x in 0..w {
            for y in 0..h {
                line[y] = buf[y * w + x];
            }
            pass(&mut line, &mut out, h);
            for y in 0..h {
                buf[y * w + x] = line[y];
            }
        }
    }
}

fn box_line(line: &mut [[f32; 4]], _step: usize, n: usize, r: i64, tmp: &mut [[f32; 4]]) {
    if n == 0 {
        return;
    }
    let get = |i: i64| line[i.clamp(0, n as i64 - 1) as usize];
    let win = (2 * r + 1) as f32;
    let mut acc = [0f32; 4];
    for i in -r..=r {
        let v = get(i);
        for c in 0..4 {
            acc[c] += v[c];
        }
    }
    for i in 0..n as i64 {
        for c in 0..4 {
            tmp[i as usize][c] = acc[c] / win;
        }
        let add = get(i + r + 1);
        let sub = get(i - r);
        for c in 0..4 {
            acc[c] += add[c] - sub[c];
        }
    }
    line[..n].copy_from_slice(&tmp[..n]);
}

/// Highlighter: multiply the area with the colour (ImageEffects.Multiply in the original).
fn highlight(pm: &mut Pixmap, r: Rect, c: Color32) {
    let (w, h) = (pm.width(), pm.height());
    let Some((x0, y0, x1, y1)) = clip_rect(r, w, h) else { return };
    let stride = w as usize * 4;
    let data = pm.data_mut();
    let (cr, cg, cb) = (c.r() as u32, c.g() as u32, c.b() as u32);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = y * stride + x * 4;
            data[i] = ((data[i] as u32 * cr) / 255) as u8;
            data[i + 1] = ((data[i + 1] as u32 * cg) / 255) as u8;
            data[i + 2] = ((data[i + 2] as u32 * cb) / 255) as u8;
        }
    }
}

/// Magnifying glass: the ellipse shows the area around its centre zoomed (bilinear, "smooth").
fn magnify(pm: &mut Pixmap, r: Rect, zoom: f32) {
    let (w, h) = (pm.width(), pm.height());
    let Some((x0, y0, x1, y1)) = clip_rect(r, w, h) else { return };
    let src = pm.clone();
    let sd = src.data();
    let stride = w as usize * 4;
    let c = r.center();
    let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
    let zoom = zoom.max(1.0);
    let data = pm.data_mut();
    let sample = |fx: f32, fy: f32, ch: usize| -> f32 {
        let fx = fx.clamp(0.0, w as f32 - 1.0);
        let fy = fy.clamp(0.0, h as f32 - 1.0);
        let (ix, iy) = (fx.floor() as usize, fy.floor() as usize);
        let (jx, jy) = ((ix + 1).min(w as usize - 1), (iy + 1).min(h as usize - 1));
        let (tx, ty) = (fx - ix as f32, fy - iy as f32);
        let p = |x: usize, y: usize| sd[y * stride + x * 4 + ch] as f32;
        let top = p(ix, iy) * (1.0 - tx) + p(jx, iy) * tx;
        let bot = p(ix, jy) * (1.0 - tx) + p(jx, jy) * tx;
        top * (1.0 - ty) + bot * ty
    };
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let dx = (px - c.x) / rx.max(1.0);
            let dy = (py - c.y) / ry.max(1.0);
            let d = dx * dx + dy * dy;
            if d > 1.0 {
                continue;
            }
            // soft edge over the last pixel
            let edge = ((1.0 - d.sqrt()) * rx.min(ry)).clamp(0.0, 1.0);
            let sx = c.x + (px - c.x) / zoom - 0.5;
            let sy = c.y + (py - c.y) / zoom - 0.5;
            let i = y * stride + x * 4;
            for ch in 0..4 {
                let v = sample(sx, sy, ch);
                data[i + ch] = (v * edge + data[i + ch] as f32 * (1.0 - edge)).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

// ---------------------------------------------------------------- shapes

// Shadow, as DrawableContainer::Draw (0x06000942) calls ImageEffects::FastDropShadow
// (0x060009AE): the shape's silhouette in black with alpha 255·ShadowLevel (0.5), softened by
// shrinking it to 1/6 and stretching it back (radius 6), drawn 3 px right and 3 px down.
const SHADOW_OFFSET: f32 = 3.0;
const SHADOW_LEVEL: f32 = 0.5;
const SHADOW_RADIUS: u32 = 6;
/// The silhouette layer is drawn opaque; the level is applied when compositing.
const SHADOW_ALPHA: f32 = 1.0;

/// Draws `s`'s silhouette (via `draw`) into a small layer around it, softens it and lays it
/// under the picture's current content at the shadow offset.
fn drop_shadow(pm: &mut Pixmap, s: &Shape, font: &FontArc, draw: impl Fn(&mut Pixmap, &Shape, egui::Vec2)) {
    let margin = (SHADOW_RADIUS * 2) as f32;
    let b = s.bounds(font).expand(margin);
    let (x0, y0) = (b.min.x.floor(), b.min.y.floor());
    let (w, h) = ((b.max.x.ceil() - x0) as u32, (b.max.y.ceil() - y0) as u32);
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return;
    }
    let Some(mut layer) = Pixmap::new(w, h) else { return };
    draw(&mut layer, s, egui::vec2(-x0, -y0));
    // shrink-and-stretch ≈ a tent blur of the same radius; the silhouette is black, so only
    // its alpha is blurred (a quarter of the work of blurring the four channels)
    let mut alpha: Vec<f32> = layer.data().as_chunks::<4>().0.iter().map(|p| p[3] as f32).collect();
    blur_alpha(&mut alpha, w as usize, h as usize, SHADOW_RADIUS);
    let (pw, ph) = (pm.width() as i64, pm.height() as i64);
    let (ox, oy) = (x0 as i64 + SHADOW_OFFSET as i64, y0 as i64 + SHADOW_OFFSET as i64);
    let dst = pm.data_mut();
    for ly in 0..h as i64 {
        let py = oy + ly;
        if py < 0 || py >= ph {
            continue;
        }
        for lx in 0..w as i64 {
            let px = ox + lx;
            if px < 0 || px >= pw {
                continue;
            }
            let a = alpha[(ly * w as i64 + lx) as usize].clamp(0.0, 255.0) / 255.0 * SHADOW_LEVEL;
            if a <= 0.0 {
                continue;
            }
            let i = ((py * pw + px) * 4) as usize;
            // premultiplied black over destination
            for c in 0..3 {
                dst[i + c] = (dst[i + c] as f32 * (1.0 - a)).round() as u8;
            }
            dst[i + 3] = (a * 255.0 + dst[i + 3] as f32 * (1.0 - a)).round().min(255.0) as u8;
        }
    }
}

/// The original's default arrow, StyledArrow2 (LineContainer::Draw3, token 0x0600083A): one
/// filled polygon, no outline. In arrow coordinates (x from tail to tip, L = length,
/// t = thickness): (0,0) (1,1) (L−6t, 1.5t) (L−6.75t, 3t) (L,0) (L−6.75t, −3t) (L−6t, −1.5t)
/// (1,−1), rotated onto the line. So the body tapers from a point at the tail to 3t at the head.
fn styled_arrow(a: Pos2, b: Pos2, t: f32) -> Option<tiny_skia::Path> {
    let v = b - a;
    let len = v.length();
    if len < 1.0 {
        return None;
    }
    let dir = v / len;
    let perp = egui::vec2(-dir.y, dir.x);
    let at = |x: f32, y: f32| a + dir * x + perp * y;
    let pts = [
        at(0.0, 0.0),
        at(1.0, 1.0),
        at(len - 6.0 * t, 1.5 * t),
        at(len - 6.75 * t, 3.0 * t),
        at(len, 0.0),
        at(len - 6.75 * t, -3.0 * t),
        at(len - 6.0 * t, -1.5 * t),
        at(1.0, -1.0),
    ];
    let mut pb = PathBuilder::new();
    pb.move_to(pts[0].x, pts[0].y);
    for p in &pts[1..] {
        pb.line_to(p.x, p.y);
    }
    pb.close();
    pb.finish()
}

fn line_path(a: Pos2, b: Pos2) -> Option<tiny_skia::Path> {
    if (b - a).length() < 1.0 {
        return None;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(a.x, a.y);
    pb.line_to(b.x, b.y);
    pb.finish()
}

fn draw_vector(pm: &mut Pixmap, s: &Shape, font: &FontArc, offset: egui::Vec2, shadow: bool) {
    let st = &s.style;
    let color = if shadow { Color32::BLACK } else { st.color };
    let alpha = if shadow { SHADOW_ALPHA } else { 1.0 };
    let tf = Transform::from_translate(offset.x, offset.y);
    match s.kind {
        ShapeKind::Arrow => {
            if let Some(p) = styled_arrow(s.a, s.b, st.thickness) {
                pm.fill_path(&p, &paint(color, alpha), FillRule::Winding, tf, None);
            }
        }
        ShapeKind::Line => {
            if let Some(p) = line_path(s.a, s.b) {
                pm.stroke_path(&p, &paint(color, alpha), &stroke(st.thickness), tf, None);
            }
        }
        ShapeKind::Rect | ShapeKind::Ellipse => {
            let r = s.rect();
            let path = if s.kind == ShapeKind::Rect { rounded_rect_path(r, st.radius) } else { oval_path(r) };
            if let Some(p) = path {
                if st.fill {
                    pm.fill_path(&p, &paint(color, alpha * 0.5), FillRule::Winding, tf, None);
                }
                pm.stroke_path(&p, &paint(color, alpha), &stroke(st.thickness), tf, None);
            }
        }
        ShapeKind::Pen => {
            if s.points.len() < 2 {
                if let Some(p) = s.points.first() {
                    if let Some(c) = PathBuilder::from_circle(p.x, p.y, st.thickness / 2.0) {
                        pm.fill_path(&c, &paint(color, alpha), FillRule::Winding, tf, None);
                    }
                }
                return;
            }
            let mut pb = PathBuilder::new();
            pb.move_to(s.points[0].x, s.points[0].y);
            for p in &s.points[1..] {
                pb.line_to(p.x, p.y);
            }
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint(color, alpha), &stroke(st.thickness), tf, None);
            }
        }
        ShapeKind::Number => {
            let rad = s.number_radius();
            if let Some(c) = PathBuilder::from_circle(s.a.x, s.a.y, rad) {
                // NumSettings Transparency = 0.82
                pm.fill_path(&c, &paint(color, if shadow { alpha } else { 0.82 }), FillRule::Winding, tf, None);
                if !shadow {
                    pm.stroke_path(&c, &paint(Color32::WHITE, 0.9), &stroke(1.5), tf, None);
                }
            }
            if !shadow {
                let label = s.number_label();
                let px = s.number_font_px() * if label.chars().count() > 2 { 0.75 } else { 1.0 };
                let (tw, th) = measure_text(font, &label, px);
                // bold: the label drawn twice, half a pixel apart
                for dx in [0.0, 0.6] {
                    draw_text(pm, font, &label, s.a.x - tw / 2.0 + dx - 0.3, s.a.y - th / 2.0, px, Color32::WHITE);
                }
            }
        }
        ShapeKind::Text => {
            let px = pt_to_px(st.text_pt);
            if shadow {
                return;
            }
            if st.outline {
                for (dx, dy) in [(-2.0, 0.0), (2.0, 0.0), (0.0, -2.0), (0.0, 2.0), (-1.5, -1.5), (1.5, 1.5), (-1.5, 1.5), (1.5, -1.5)] {
                    draw_text(pm, font, &s.text, s.a.x + dx, s.a.y + dy, px, Color32::WHITE);
                }
            }
            draw_text(pm, font, &s.text, s.a.x, s.a.y, px, color);
        }
        ShapeKind::Magnifier => {
            if let Some(p) = oval_path(s.rect()) {
                pm.stroke_path(&p, &paint(color, alpha * 0.98), &stroke(st.thickness), tf, None);
            }
        }
        ShapeKind::Highlight | ShapeKind::Blur => {}
    }
}

/// Bakes every shape (except `skip`) onto the base picture.
pub fn render(base: &RgbaImage, shapes: &[Shape], font: &FontArc, skip: Option<usize>) -> Pixmap {
    let mut pm = pixmap_from_rgba(base);
    for (i, s) in shapes.iter().enumerate() {
        if Some(i) != skip {
            draw_shape(&mut pm, s, font);
        }
    }
    pm
}

/// Bakes one shape onto the picture (in order: blur, highlighter and magnifier read what is
/// already there).
pub fn draw_shape(pm: &mut Pixmap, s: &Shape, font: &FontArc) {
    match s.kind {
        ShapeKind::Blur => {
            if s.style.pixelate {
                pixelate(pm, s.rect(), s.style.blur_radius);
            } else {
                blur(pm, s.rect(), s.style.blur_radius);
            }
        }
        ShapeKind::Highlight => highlight(pm, s.rect(), s.style.color),
        ShapeKind::Magnifier => {
            if s.style.shadow {
                drop_shadow(pm, s, font, |layer, s, off| {
                    if let Some(p) = oval_path(s.rect()) {
                        layer.fill_path(&p, &paint(Color32::BLACK, 1.0), FillRule::Winding, Transform::from_translate(off.x, off.y), None);
                    }
                });
            }
            if let Some(p) = oval_path(s.rect()) {
                pm.fill_path(&p, &paint(Color32::WHITE, 1.0), FillRule::Winding, Transform::identity(), None);
            }
            magnify(pm, s.rect(), s.style.zoom);
            draw_vector(pm, s, font, egui::Vec2::ZERO, false);
        }
        _ => {
            if s.style.shadow && s.kind != ShapeKind::Text {
                drop_shadow(pm, s, font, |layer, s, off| draw_vector(layer, s, font, off, true));
            }
            draw_vector(pm, s, font, egui::Vec2::ZERO, false);
        }
    }
}

/// Frame effect: light-grey border (3 px), rounded corners (20 px) and a soft drop shadow
/// (EffectsSettings defaults). Returns a new picture with transparent margins.
pub fn apply_frame(img: &RgbaImage) -> RgbaImage {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let margin = 18.0;
    let (bw, radius) = (3.0, 20.0);
    let total_w = (w + bw * 2.0 + margin * 2.0).ceil() as u32;
    let total_h = (h + bw * 2.0 + margin * 2.0).ceil() as u32;
    let mut pm = Pixmap::new(total_w, total_h).expect("pixmap");
    let outer = Rect::from_min_size(egui::pos2(margin, margin), egui::vec2(w + bw * 2.0, h + bw * 2.0));
    // shadow: a few layered, growing translucent rounded rects
    for i in 0..8 {
        let grow = i as f32 * 1.5;
        if let Some(p) = rounded_rect_path(outer.translate(egui::vec2(3.0, 4.0)).expand(grow), radius + grow) {
            pm.fill_path(&p, &paint(Color32::BLACK, 0.5 * 0.06), FillRule::Winding, Transform::identity(), None);
        }
    }
    if let Some(p) = rounded_rect_path(outer, radius) {
        pm.fill_path(&p, &paint(Color32::from_rgb(211, 211, 211), 1.0), FillRule::Winding, Transform::identity(), None);
    }
    // picture with rounded corners, as a pattern fill
    let src = pixmap_from_rgba(img);
    let inner = Rect::from_min_size(egui::pos2(margin + bw, margin + bw), egui::vec2(w, h));
    if let Some(p) = rounded_rect_path(inner, (radius - bw).max(0.0)) {
        let shader = tiny_skia::Pattern::new(
            src.as_ref(),
            tiny_skia::SpreadMode::Pad,
            tiny_skia::FilterQuality::Nearest,
            1.0,
            Transform::from_translate(margin + bw, margin + bw),
        );
        let paint = Paint { shader, anti_alias: true, ..Default::default() };
        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
    rgba_from_pixmap(&pm)
}

/// The card that follows the cursor while a capture is dragged out of the gallery: the
/// thumbnail with rounded corners on a panel with an accent border, the file name under it and
/// a soft shadow. `thumb` is premultiplied, already fitted by the shell; `scale` = pixels per
/// point. Made once per drag (a few hundred pixels square).
pub fn drag_card(thumb: &Pixmap, name: &str, font: &FontArc, dark: bool, scale: f32) -> Option<Pixmap> {
    let s = scale.clamp(1.0, 4.0);
    let (pad, shadow, text_px, text_h) = (8.0 * s, 12.0 * s, 12.5 * s, 26.0 * s);
    let (tw, th) = (thumb.width() as f32, thumb.height() as f32);
    let card = Rect::from_min_size(Pos2::new(shadow, shadow), egui::vec2((tw + 2.0 * pad).max(120.0 * s), th + 2.0 * pad + text_h));
    let mut pm = Pixmap::new((card.max.x + shadow).ceil() as u32, (card.max.y + shadow).ceil() as u32)?;

    // shadow: the card's shape in black, a little lower, softened
    if let Some(p) = rounded_rect_path(card.translate(egui::vec2(0.0, 3.0 * s)), 12.0 * s) {
        pm.fill_path(&p, &paint(Color32::BLACK, 0.45), FillRule::Winding, Transform::identity(), None);
    }
    let whole = Rect::from_min_size(Pos2::ZERO, egui::vec2(pm.width() as f32, pm.height() as f32));
    blur(&mut pm, whole, (10.0 * s) as u32);

    let (bg, fg) = if dark { (Color32::from_rgb(32, 35, 42), Color32::from_rgb(236, 238, 242)) } else { (Color32::WHITE, Color32::from_rgb(30, 33, 40)) };
    if let Some(p) = rounded_rect_path(card, 12.0 * s) {
        pm.fill_path(&p, &paint(bg, 1.0), FillRule::Winding, Transform::identity(), None);
        pm.stroke_path(&p, &paint(crate::ui_kit::ACCENT, 1.0), &stroke(1.5 * s), Transform::identity(), None);
    }
    // the thumbnail, centred, clipped to rounded corners
    let tx = card.center().x - tw / 2.0;
    let ty = card.min.y + pad;
    if let Some(p) = rounded_rect_path(Rect::from_min_size(Pos2::new(tx, ty), egui::vec2(tw, th)), 7.0 * s) {
        let pattern = tiny_skia::Pattern::new(thumb.as_ref(), tiny_skia::SpreadMode::Pad, tiny_skia::FilterQuality::Nearest, 1.0, Transform::from_translate(tx, ty));
        let paint = Paint { shader: pattern, anti_alias: true, ..Paint::default() };
        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
    // the name, cut with … to fit
    let max_w = card.width() - 2.0 * pad;
    let mut label = name.to_string();
    if measure_text(font, &label, text_px).0 > max_w {
        let chars: Vec<char> = name.chars().collect();
        let mut n = chars.len();
        while n > 1 {
            n -= 1;
            label = chars[..n].iter().collect::<String>() + "…";
            if measure_text(font, &label, text_px).0 <= max_w {
                break;
            }
        }
    }
    let (lw, lh) = measure_text(font, &label, text_px);
    draw_text(&mut pm, font, &label, card.center().x - lw / 2.0, card.max.y - text_h / 2.0 - lh / 2.0 - 2.0 * s, text_px, fg);
    Some(pm)
}
