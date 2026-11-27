//! Grabbing pixels from the screen: the whole desktop (all monitors composited), one window,
//! and the list of windows used for snapping while selecting a region.

use image::RgbaImage;
use xcap::{Monitor, Window};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl IRect {
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
    pub fn intersect(&self, o: &IRect) -> Option<IRect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.w).min(o.x + o.w);
        let y1 = (self.y + self.h).min(o.y + o.h);
        (x1 > x0 && y1 > y0).then_some(IRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
    }
}

#[derive(Clone, Debug)]
pub struct WinInfo {
    pub id: u32,
    pub title: String,
    pub app: String,
    /// Virtual-desktop coordinates.
    pub rect: IRect,
    pub focused: bool,
}

/// A frozen picture of the whole desktop.
pub struct Desktop {
    pub image: RgbaImage,
    /// Top-left of the virtual desktop in screen coordinates.
    pub origin: (i32, i32),
    pub monitors: Vec<(IRect, bool)>,
    /// Windows, topmost first, in image coordinates (relative to `origin`).
    pub windows: Vec<WinInfo>,
}

impl Desktop {
    pub fn crop(&self, r: IRect) -> Option<RgbaImage> {
        let bounds = IRect { x: 0, y: 0, w: self.image.width() as i32, h: self.image.height() as i32 };
        let r = r.intersect(&bounds)?;
        Some(image::imageops::crop_imm(&self.image, r.x as u32, r.y as u32, r.w as u32, r.h as u32).to_image())
    }

    /// The monitor (image coordinates) containing a point, else the primary one.
    pub fn monitor_at(&self, px: i32, py: i32) -> IRect {
        self.monitors
            .iter()
            .find(|(r, _)| r.contains(px, py))
            .or_else(|| self.monitors.iter().find(|(_, p)| *p))
            .map(|(r, _)| *r)
            .unwrap_or(IRect { x: 0, y: 0, w: self.image.width() as i32, h: self.image.height() as i32 })
    }
}

pub fn grab_desktop(own_title: &str) -> Result<Desktop, String> {
    let monitors = Monitor::all().map_err(|e| e.to_string())?;
    if monitors.is_empty() {
        return Err("Nenhuma tela encontrada".into());
    }
    let mut rects = Vec::new();
    let mut shots = Vec::new();
    for m in &monitors {
        let x = m.x().unwrap_or(0);
        let y = m.y().unwrap_or(0);
        let img = m.capture_image().map_err(|e| e.to_string())?;
        let primary = m.is_primary().unwrap_or(false);
        rects.push((IRect { x, y, w: img.width() as i32, h: img.height() as i32 }, primary));
        shots.push(img);
    }
    let min_x = rects.iter().map(|(r, _)| r.x).min().unwrap_or(0);
    let min_y = rects.iter().map(|(r, _)| r.y).min().unwrap_or(0);
    let max_x = rects.iter().map(|(r, _)| r.x + r.w).max().unwrap_or(1);
    let max_y = rects.iter().map(|(r, _)| r.y + r.h).max().unwrap_or(1);
    let mut canvas = RgbaImage::from_pixel((max_x - min_x) as u32, (max_y - min_y) as u32, image::Rgba([0, 0, 0, 255]));
    for ((r, _), img) in rects.iter().zip(shots.iter()) {
        image::imageops::replace(&mut canvas, img, (r.x - min_x) as i64, (r.y - min_y) as i64);
    }
    let monitors = rects
        .iter()
        .map(|(r, p)| (IRect { x: r.x - min_x, y: r.y - min_y, w: r.w, h: r.h }, *p))
        .collect();
    let windows = list_windows(own_title)
        .into_iter()
        .map(|mut w| {
            w.rect.x -= min_x;
            w.rect.y -= min_y;
            w
        })
        .collect();
    Ok(Desktop { image: canvas, origin: (min_x, min_y), monitors, windows })
}

/// Visible, titled top-level windows, topmost first (screen coordinates).
pub fn list_windows(own_title: &str) -> Vec<WinInfo> {
    let Ok(all) = Window::all() else { return Vec::new() };
    all.iter()
        .filter_map(|w| {
            if w.is_minimized().unwrap_or(true) {
                return None;
            }
            let title = w.title().unwrap_or_default();
            if title.trim().is_empty() || title.starts_with(own_title) {
                return None;
            }
            let (wd, ht) = (w.width().ok()? as i32, w.height().ok()? as i32);
            if wd < 40 || ht < 30 {
                return None;
            }
            Some(WinInfo {
                id: w.id().ok()?,
                title,
                app: w.app_name().unwrap_or_default(),
                rect: IRect { x: w.x().ok()?, y: w.y().ok()?, w: wd, h: ht },
                focused: w.is_focused().unwrap_or(false),
            })
        })
        .collect()
}

pub fn grab_window(id: u32) -> Result<RgbaImage, String> {
    let all = Window::all().map_err(|e| e.to_string())?;
    let w = all
        .into_iter()
        .find(|w| w.id().ok() == Some(id))
        .ok_or_else(|| "A janela não existe mais".to_string())?;
    w.capture_image().map_err(|e| e.to_string())
}

pub fn grab_focused_window(own_title: &str) -> Option<(u32, RgbaImage)> {
    let w = list_windows(own_title).into_iter().find(|w| w.focused)?;
    grab_window(w.id).ok().map(|img| (w.id, img))
}
