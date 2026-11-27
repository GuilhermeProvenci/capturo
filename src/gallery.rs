//! The capture folder: listing, thumbnails (150 px, loaded in the background) and file actions.

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

pub const THUMB: u32 = 150; // workspaceThumbnailSize = 150 x 150

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ItemKind {
    Image,
    Video,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub path: PathBuf,
    pub kind: ItemKind,
    pub modified: SystemTime,
    pub bytes: u64,
    pub dims: Option<(u32, u32)>,
}

impl Item {
    pub fn name(&self) -> String {
        self.path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
    }
}

pub struct Gallery {
    pub items: Vec<Item>,
    pub thumbs: HashMap<PathBuf, TextureHandle>,
    dims: HashMap<PathBuf, (u32, u32)>,
    pending: HashSet<PathBuf>,
    _tx: Sender<ThumbResult>,
    rx: Receiver<(PathBuf, Option<(ColorImage, (u32, u32))>)>,
    last_scan: Option<Instant>,
    stamps: HashMap<PathBuf, SystemTime>,
    pub selected: Option<PathBuf>,
    pub demo: bool,
    jobs: Sender<(PathBuf, ItemKind, Context)>,
    /// FFmpeg, to make a thumbnail for videos that have none (e.g. imported ones).
    pub ffmpeg: Arc<Mutex<Option<PathBuf>>>,
}

type ThumbResult = (PathBuf, Option<(ColorImage, (u32, u32))>);

fn load_thumb(path: &Path, kind: ItemKind, ffmpeg: &Mutex<Option<PathBuf>>) -> Option<(ColorImage, (u32, u32))> {
    let src = if kind == ItemKind::Video {
        let t = thumb_path_for_video(path);
        if !t.exists() {
            let ff = ffmpeg.lock().unwrap().clone();
            if let Some(ff) = ff {
                crate::video::make_thumbnail(&ff, path, &t);
            }
        }
        t
    } else {
        path.to_path_buf()
    };
    let img = image::open(&src).ok()?;
    let dims = (img.width(), img.height());
    let t = img.thumbnail(THUMB * 2, THUMB * 2).to_rgba8();
    let ci = ColorImage::from_rgba_unmultiplied([t.width() as usize, t.height() as usize], t.as_raw());
    Some((ci, dims))
}

pub fn kind_of(p: &Path) -> Option<ItemKind> {
    let ext = p.extension()?.to_string_lossy().to_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "bmp" | "gif" => Some(ItemKind::Image),
        "mp4" | "webm" | "mkv" | "avi" => Some(ItemKind::Video),
        _ => None,
    }
}

pub fn thumb_path_for_video(video: &Path) -> PathBuf {
    let dir = video.parent().unwrap_or(Path::new(".")).join(".thumbs");
    dir.join(format!("{}.png", video.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()))
}

impl Gallery {
    pub fn new() -> Self {
        let (tx, rx) = channel::<ThumbResult>();
        // three workers load thumbnails, so a big folder doesn't start hundreds of threads
        let (jobs, job_rx) = channel::<(PathBuf, ItemKind, Context)>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let ffmpeg: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
        for _ in 0..3 {
            let job_rx = job_rx.clone();
            let tx = tx.clone();
            let ffmpeg = ffmpeg.clone();
            std::thread::spawn(move || loop {
                let job = job_rx.lock().unwrap().recv();
                let Ok((path, kind, ctx)) = job else { break };
                let res = load_thumb(&path, kind, &ffmpeg);
                if tx.send((path, res)).is_err() {
                    break;
                }
                ctx.request_repaint();
            });
        }
        Gallery {
            jobs,
            ffmpeg,
            items: Vec::new(),
            thumbs: HashMap::new(),
            dims: HashMap::new(),
            pending: HashSet::new(),
            _tx: tx,
            rx,
            last_scan: None,
            stamps: HashMap::new(),
            selected: None,
            demo: false,
        }
    }

    pub fn invalidate(&mut self) {
        self.last_scan = None;
    }

    /// Rescans the folder at most every 3 s (stands in for the original's folder watcher).
    pub fn refresh(&mut self, folder: &Path) {
        if self.demo {
            return;
        }
        if let Some(t) = self.last_scan {
            if t.elapsed().as_secs_f32() < 3.0 {
                return;
            }
        }
        self.last_scan = Some(Instant::now());
        let mut items = Vec::new();
        if let Ok(rd) = std::fs::read_dir(folder) {
            for e in rd.flatten() {
                let p = e.path();
                let Some(kind) = kind_of(&p) else { continue };
                let Ok(meta) = e.metadata() else { continue };
                if !meta.is_file() {
                    continue;
                }
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                if self.stamps.get(&p) != Some(&modified) {
                    // changed on disk: reload its thumbnail
                    self.thumbs.remove(&p);
                    self.stamps.insert(p.clone(), modified);
                }
                let dims = self.dims.get(&p).copied();
                items.push(Item { path: p, kind, modified, bytes: meta.len(), dims });
            }
        }
        items.sort_by(|a, b| b.modified.cmp(&a.modified));
        self.items = items;
        if let Some(sel) = &self.selected {
            if !self.items.iter().any(|i| &i.path == sel) {
                self.selected = None;
            }
        }
    }

    pub fn poll(&mut self, ctx: &Context) {
        while let Ok((path, res)) = self.rx.try_recv() {
            self.pending.remove(&path);
            if let Some((img, dims)) = res {
                let tex = ctx.load_texture(path.to_string_lossy(), img, TextureOptions::LINEAR);
                self.thumbs.insert(path.clone(), tex);
                self.dims.insert(path.clone(), dims);
                if let Some(it) = self.items.iter_mut().find(|i| i.path == path) {
                    it.dims = Some(dims);
                }
            }
        }
    }

    pub fn request_thumb(&mut self, ctx: &Context, item: &Item) {
        if self.demo || self.thumbs.contains_key(&item.path) || self.pending.contains(&item.path) {
            return;
        }
        self.pending.insert(item.path.clone());
        let _ = self.jobs.send((item.path.clone(), item.kind, ctx.clone()));
    }

    /// Demo content for `--screenshot`: synthetic pictures, nothing read from or written to disk.
    pub fn load_demo(&mut self, ctx: &Context) {
        self.demo = true;
        let palettes: [([u8; 3], [u8; 3]); 8] = [
            ([66, 133, 244], [155, 200, 255]),
            ([52, 168, 83], [190, 235, 200]),
            ([251, 188, 5], [255, 236, 170]),
            ([234, 67, 53], [255, 196, 190]),
            ([103, 58, 183], [210, 190, 250]),
            ([0, 150, 136], [170, 230, 220]),
            ([96, 125, 139], [210, 220, 228]),
            ([255, 112, 67], [255, 214, 196]),
        ];
        let now = SystemTime::now();
        for (i, (c1, c2)) in palettes.iter().enumerate() {
            let (w, h) = (300usize, 200usize);
            let mut px = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                for x in 0..w {
                    let t = (x as f32 / w as f32 * 0.6 + y as f32 / h as f32 * 0.4).clamp(0.0, 1.0);
                    let mut c = [0u8; 3];
                    for k in 0..3 {
                        c[k] = (c1[k] as f32 * (1.0 - t) + c2[k] as f32 * t) as u8;
                    }
                    // a mock "window": title bar and a few content lines
                    let in_win = x > 30 && x < 270 && y > 30 && y < 175;
                    if in_win {
                        c = if y < 48 { [245, 246, 248] } else { [255, 255, 255] };
                        let line = (y > 62 && y < 70 && x > 46 && x < 200)
                            || (y > 82 && y < 90 && x > 46 && x < 240)
                            || (y > 102 && y < 110 && x > 46 && x < 170);
                        if line {
                            c = [205, 210, 218];
                        }
                        if y > 125 && y < 160 && x > 46 && x < 130 {
                            c = *c1;
                        }
                    }
                    px.extend_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
            let path = PathBuf::from(format!("demo/2026-11-27_1{}h{:02}_00.png", 4 - (i / 4), 50 - i * 5));
            let ci = ColorImage::from_rgba_unmultiplied([w, h], &px);
            let tex = ctx.load_texture(format!("demo{i}"), ci, TextureOptions::LINEAR);
            self.thumbs.insert(path.clone(), tex);
            self.items.push(Item {
                path,
                kind: if i == 2 { ItemKind::Video } else { ItemKind::Image },
                modified: now - std::time::Duration::from_secs(i as u64 * 600),
                bytes: 180_000 + i as u64 * 23_000,
                dims: Some((1920, 1080)),
            });
        }
        self.selected = self.items.first().map(|i| i.path.clone());
    }
}

pub fn human_bytes(b: u64) -> String {
    if b >= 1 << 20 {
        format!("{:.1} MB", b as f64 / (1u64 << 20) as f64)
    } else {
        format!("{} KB", (b + 512) / 1024)
    }
}

pub fn human_age(t: SystemTime) -> String {
    let secs = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    match secs {
        0..=59 => "agora".into(),
        60..=3599 => format!("há {} min", secs / 60),
        3600..=86399 => format!("há {} h", secs / 3600),
        _ => {
            let dt: chrono::DateTime<chrono::Local> = t.into();
            dt.format("%d/%m/%Y").to_string()
        }
    }
}

pub fn reveal_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
}

pub fn open_with_system(path: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
}
