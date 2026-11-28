//! The video editor (issues #3–#6): a player with a timeline of thumbnails, cutting the start,
//! the end and stretches in the middle, cropping the area, and saving as MP4 (quality, size,
//! frame rate) or GIF.
//!
//! Nothing heavy runs on the UI thread: playing decodes ahead on a thread (media::FrameStream)
//! with the sound on the speakers (audio::Playback); scrubbing asks a second thread for one
//! frame at a time and only the newest request is decoded; saving is one FFmpeg run on a thread
//! with its progress. The UI thread swaps textures (`TextureHandle::set`) and draws.

use crate::media::{self, Edit, Frame, FrameStream, Info, Output, Quality};
use crate::overlay::{adjust, handle_points, hit_test, Grab};
use crate::settings::ExportPrefs;
use crate::ui_kit::{self, Icon, ACCENT, DANGER};
use egui::{pos2, vec2, Align2, Color32, ColorImage, Context, CornerRadius, CursorIcon, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub enum VideoEvent {
    Close,
    /// A file was saved (new, next to the original).
    Saved(PathBuf),
}

/// Decodes single frames for scrubbing on its own thread; only the newest request matters.
type Request = (f64, [usize; 2]);

struct Seeker {
    want: Arc<(Mutex<Option<Request>>, Condvar)>,
    rx: Receiver<(f64, ColorImage)>,
    alive: Arc<std::sync::atomic::AtomicBool>,
}

impl Seeker {
    fn new(ff: PathBuf, file: PathBuf, ctx: Context) -> Seeker {
        let want: Arc<(Mutex<Option<Request>>, Condvar)> = Arc::default();
        let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (tx, rx) = channel();
        let (w, a) = (want.clone(), alive.clone());
        std::thread::spawn(move || loop {
            let (t, size) = {
                let (lock, cv) = &*w;
                let mut slot = lock.lock().unwrap();
                while slot.is_none() && a.load(Ordering::SeqCst) {
                    slot = cv.wait(slot).unwrap();
                }
                if !a.load(Ordering::SeqCst) {
                    return;
                }
                slot.take().unwrap()
            };
            if let Some(img) = media::frame_at(&ff, &file, t, size) {
                if tx.send((t, img)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Seeker { want, rx, alive }
    }

    /// The frame at `t`, `size` pixels; replaces a request not started yet.
    fn request(&self, t: f64, size: [usize; 2]) {
        let (lock, cv) = &*self.want;
        *lock.lock().unwrap() = Some((t, size));
        cv.notify_one();
    }
}

impl Drop for Seeker {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
        self.want.1.notify_one();
    }
}

struct Playing {
    frames: FrameStream,
    _sound: Option<crate::audio::Playback>,
    from: f64,
    started: Instant,
    /// Decoded but not due yet.
    next: Option<Frame>,
}

impl Playing {
    fn position(&self) -> f64 {
        self.from + self.started.elapsed().as_secs_f64()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Mp4,
    Gif,
}

struct Saving {
    job: media::JobHandle,
    done: Receiver<Result<PathBuf, String>>,
}

struct ExportUi {
    kind: Kind,
    prefs: ExportPrefs,
    saving: Option<Saving>,
    error: Option<String>,
}

pub struct VideoEditor {
    pub path: PathBuf,
    ff: PathBuf,
    info: Info,
    file_bytes: u64,
    size: [usize; 2],
    fps: f64,
    tex: Option<TextureHandle>,
    /// Playhead (seconds).
    pos: f64,
    playing: Option<Playing>,
    seeker: Seeker,
    scrub: ScrubCache,
    thumbs_rx: Option<Receiver<Vec<ColorImage>>>,
    thumbs: Vec<TextureHandle>,
    t_in: f64,
    t_out: f64,
    removed: Vec<(f64, f64)>,
    /// "Remover trecho" pressed once: where the stretch starts.
    marking: Option<f64>,
    crop_on: bool,
    /// Area kept, in the video's pixels.
    crop: Rect,
    crop_grab: Option<(Grab, Rect, Pos2)>,
    /// Which timeline handle is being dragged: 0 start, 1 end.
    handle_drag: Option<u8>,
    export: Option<ExportUi>,
    prefs: ExportPrefs,
}

const PREVIEW_MAX: [u32; 2] = [1280, 720];
const THUMBS: usize = 16;
/// Memory for the scrubbing frames (#11), and how dense they get at most: a hand never tells
/// more than ~12 pictures a second apart while dragging.
const SCRUB_BUDGET: usize = 128 * 1024 * 1024;
const SCRUB_MAX_RATE: f64 = 12.0;

/// Small frames of the whole video, decoded once in the background (one FFmpeg pass), shown at
/// once while scrubbing; the exact frame follows from the Seeker. As dense as fits in
/// SCRUB_BUDGET: 12 a second of a clip under a minute (~33 MB for 12 s), about one a second of
/// a ten-minute video.
struct ScrubCache {
    frames: Arc<Mutex<Vec<Arc<ColorImage>>>>,
    /// Frames per second of video kept.
    rate: f64,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl ScrubCache {
    fn start(ff: &Path, file: &Path, info: &Info, ctx: &Context) -> ScrubCache {
        let size = media::preview_size(info, [320, 180]);
        let max_frames = (SCRUB_BUDGET / (size[0] * size[1] * 4)).max(1);
        let rate = (max_frames as f64 / info.duration.max(0.1)).clamp(0.2, SCRUB_MAX_RATE.min(media::player_fps(info)));
        let frames: Arc<Mutex<Vec<Arc<ColorImage>>>> = Arc::default();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (ff, file, ctx, out, flag) = (ff.to_path_buf(), file.to_path_buf(), ctx.clone(), frames.clone(), stop.clone());
        std::thread::spawn(move || {
            let Ok(stream) = FrameStream::start(&ff, &file, 0.0, size, rate, &ctx) else { return };
            while let Ok(f) = stream.rx.recv() {
                if flag.load(Ordering::SeqCst) {
                    break; // dropping the stream stops FFmpeg
                }
                out.lock().unwrap().push(Arc::new(f.image));
            }
        });
        ScrubCache { frames, rate, stop }
    }

    /// The cached frame nearest to `t`, once decoded that far.
    fn at(&self, t: f64) -> Option<Arc<ColorImage>> {
        let i = (t * self.rate).round().max(0.0) as usize;
        self.frames.lock().unwrap().get(i).cloned()
    }
}

impl Drop for ScrubCache {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl VideoEditor {
    /// `info` comes from media::probe, read on another thread so opening never freezes the
    /// window (#12).
    pub fn open(ff: &Path, path: &Path, info: Info, prefs: ExportPrefs, ctx: &Context) -> VideoEditor {
        // a first guess; picture() then follows the size the video really takes on screen
        let size = media::preview_size(&info, [960, 540]);
        let seeker = Seeker::new(ff.to_path_buf(), path.to_path_buf(), ctx.clone());
        seeker.request(0.0, size);
        // the timeline pictures, on their own thread
        let (tx, rx) = channel();
        {
            let (ff, path, ctx) = (ff.to_path_buf(), path.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(media::thumbnails(&ff, &path, &info, THUMBS, 54));
                ctx.request_repaint();
            });
        }
        let crop = Rect::from_min_size(pos2(0.0, 0.0), vec2(info.width as f32, info.height as f32)).shrink2(vec2(info.width as f32 * 0.1, info.height as f32 * 0.1));
        VideoEditor {
            path: path.to_path_buf(),
            ff: ff.to_path_buf(),
            file_bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
            size,
            fps: media::player_fps(&info),
            tex: None,
            pos: 0.0,
            playing: None,
            seeker,
            scrub: ScrubCache::start(ff, path, &info, ctx),
            thumbs_rx: Some(rx),
            thumbs: Vec::new(),
            t_in: 0.0,
            t_out: info.duration,
            removed: Vec::new(),
            marking: None,
            crop_on: false,
            crop,
            crop_grab: None,
            handle_drag: None,
            export: None,
            prefs,
            info,
        }
    }

    /// Sample cuts and crop, for pictures of the editor.
    pub fn demo_edits(&mut self) {
        let d = self.info.duration;
        self.t_in = d * 0.08;
        self.t_out = d * 0.9;
        self.removed.push((d * 0.4, d * 0.55));
        self.crop_on = true;
        self.pos = d * 0.3;
        self.seeker.request(self.pos, self.size);
        if std::env::args().any(|a| a == "--demo-video-save") {
            self.export = Some(ExportUi { kind: Kind::Mp4, prefs: self.prefs.clone(), saving: None, error: None });
        }
    }

    /// The export choices, to remember in the settings.
    pub fn prefs(&self) -> &ExportPrefs {
        &self.prefs
    }

    pub fn busy(&self) -> bool {
        self.export.as_ref().map(|e| e.saving.is_some()).unwrap_or(false)
    }

    fn keep(&self) -> Vec<(f64, f64)> {
        media::keep_ranges(self.t_in, self.t_out, &self.removed)
    }

    fn edit(&self) -> Edit {
        let crop = self.crop_on.then(|| {
            let c = self.crop;
            [c.min.x.round() as u32, c.min.y.round() as u32, c.width().round() as u32, c.height().round() as u32]
        });
        Edit { keep: self.keep(), crop }
    }

    /// `img`: a decoded frame, or a cached one shared without copying (ImageData::Color(Arc)).
    fn show_image(&mut self, ctx: &Context, img: impl Into<egui::ImageData>) {
        match &mut self.tex {
            // the same texture, new pixels: no new GPU allocation per frame
            Some(t) => t.set(img, TextureOptions::LINEAR),
            None => self.tex = Some(ctx.load_texture("video-editor-frame", img, TextureOptions::LINEAR)),
        }
    }

    // ------------------------------------------------------------ playback

    fn play(&mut self, ctx: &Context) {
        // a preview of the result: from the start mark, skipping what is removed
        if self.pos < self.t_in || self.pos >= self.t_out - 0.05 {
            self.pos = self.t_in;
        }
        if let Some(&(_, b)) = self.removed.iter().find(|(a, b)| self.pos >= a.min(*b) && self.pos < a.max(*b)) {
            self.pos = b;
        }
        match FrameStream::start(&self.ff, &self.path, self.pos, self.size, self.fps, ctx) {
            Ok(frames) => {
                let sound = if self.info.has_audio { media::sound_from(&self.ff, &self.path, self.pos).ok().and_then(|c| crate::audio::Playback::start(c).ok()) } else { None };
                self.playing = Some(Playing { frames, _sound: sound, from: self.pos, started: Instant::now(), next: None });
            }
            Err(_) => self.playing = None,
        }
    }

    fn pause(&mut self) {
        if let Some(p) = self.playing.take() {
            self.pos = p.position().min(self.info.duration);
        }
    }

    fn seek(&mut self, ctx: &Context, t: f64) {
        let t = t.clamp(0.0, self.info.duration);
        // a drag repeats the same point every frame while the mouse rests: nothing to do
        if self.playing.is_none() && t == self.pos {
            return;
        }
        self.pause();
        self.pos = t;
        // at once: the nearest small frame (#11); the exact one follows
        if let Some(img) = self.scrub.at(self.pos) {
            crate::trace!("scrub cached {:.2}", self.pos);
            self.show_image(ctx, egui::ImageData::Color(img));
        }
        self.seeker.request(self.pos, self.size);
    }

    fn advance(&mut self, ctx: &Context) {
        // the exact frame, unless playback started, or the playhead moved on (a newer request is
        // coming) and the scrubbing frames already show where it is; where they do not reach
        // yet (a long video still being read), a late exact frame is better than none
        if let Ok((t, img)) = self.seeker.rx.try_recv() {
            let current = (t - self.pos).abs() < 0.5 / self.fps;
            if self.playing.is_none() && (current || self.scrub.at(self.pos).is_none()) {
                crate::trace!("scrub exact {t:.2}");
                self.show_image(ctx, img);
            }
        }
        let Some(p) = &mut self.playing else { return };
        let now = p.position();
        let half = 0.5 / self.fps;
        let mut shown: Option<ColorImage> = None;
        let mut ended = false;
        loop {
            let f = match p.next.take() {
                Some(f) => f,
                None => match p.frames.rx.try_recv() {
                    Ok(f) => f,
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        ended = true;
                        break;
                    }
                },
            };
            if f.t <= now + half {
                // due (frames behind the clock are skipped: only the newest is uploaded)
                shown = Some(f.image);
            } else {
                p.next = Some(f);
                break;
            }
        }
        let wait = p.next.as_ref().map(|f| (f.t - now).max(0.0)).unwrap_or(1.0 / self.fps);
        self.pos = now;
        if let Some(img) = shown {
            self.show_image(ctx, img);
        }
        // the end mark, or a removed stretch: stop or jump over it
        let jump = self.removed.iter().map(|&(a, b)| (a.min(b), a.max(b))).find(|(a, b)| now >= *a && now < *b).map(|(_, b)| b);
        if now >= self.t_out || (ended && now >= self.info.duration - half) {
            self.pause();
            self.pos = self.pos.min(self.t_out);
        } else if let Some(b) = jump {
            self.playing = None;
            self.pos = b;
            self.play(ctx);
        } else {
            ctx.request_repaint_after(Duration::from_secs_f64(wait.min(0.05)));
        }
    }

    // ------------------------------------------------------------ UI

    pub fn ui(&mut self, ctx: &Context, dark: bool) -> Vec<VideoEvent> {
        let mut events = Vec::new();
        let pal = ui_kit::palette(dark);
        if let Some(rx) = &self.thumbs_rx {
            if let Ok(list) = rx.try_recv() {
                self.thumbs = list.into_iter().enumerate().map(|(i, img)| ctx.load_texture(format!("video-thumb-{i}"), img, TextureOptions::LINEAR)).collect();
                self.thumbs_rx = None;
            }
        }
        self.advance(ctx);
        self.keys(ctx);

        egui::TopBottomPanel::top("video-top").frame(egui::Frame::new().fill(pal.panel).inner_margin(egui::Margin::symmetric(14, 10)).stroke(Stroke::new(1.0, pal.border))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui_kit::icon_button(ui, Icon::Back, "Voltar para a galeria", false, 34.0).clicked() && !self.busy() {
                    events.push(VideoEvent::Close);
                }
                ui.label(egui::RichText::new(self.path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()).strong());
                ui.label(egui::RichText::new(format!("{} × {}  ·  {}", self.info.width, self.info.height, fmt_time(self.info.duration))).size(12.0).color(pal.muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ok = !self.keep().is_empty();
                    if ui.add_enabled(ok, egui::Button::new(egui::RichText::new("Salvar…").color(Color32::WHITE)).fill(ACCENT).corner_radius(CornerRadius::same(8)).min_size(vec2(96.0, 32.0))).clicked() {
                        self.pause();
                        self.export = Some(ExportUi { kind: if self.prefs.gif { Kind::Gif } else { Kind::Mp4 }, prefs: self.prefs.clone(), saving: None, error: None });
                    }
                    if ui.button("Abrir no player do Windows").clicked() {
                        crate::gallery::open_with_system(&self.path);
                    }
                });
            });
        });

        egui::TopBottomPanel::bottom("video-timeline").frame(egui::Frame::new().fill(pal.panel).inner_margin(egui::Margin::symmetric(16, 10)).stroke(Stroke::new(1.0, pal.border))).show(ctx, |ui| {
            self.controls(ui, ctx, &pal);
            ui.add_space(6.0);
            self.timeline(ui, ctx, &pal);
            self.removed_list(ui, &pal);
        });

        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal.bg).inner_margin(egui::Margin::same(16))).show(ctx, |ui| {
            self.picture(ui);
        });

        if let Some(ev) = self.export_window(ctx, &pal) {
            events.push(ev);
        }
        events
    }

    fn keys(&mut self, ctx: &Context) {
        if ctx.wants_keyboard_input() || self.export.is_some() {
            return;
        }
        let (space, left, right) = ctx.input(|i| (i.key_pressed(Key::Space), i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight)));
        if space {
            if self.playing.is_some() {
                self.pause();
            } else {
                self.play(ctx);
            }
        }
        if left {
            self.seek(ctx, self.pos - 1.0 / self.fps);
        }
        if right {
            self.seek(ctx, self.pos + 1.0 / self.fps);
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui, ctx: &Context, pal: &ui_kit::Palette) {
        ui.horizontal(|ui| {
            let playing = self.playing.is_some();
            let (icon, tip) = if playing { (Icon::Pause, "Pausar (Espaço)") } else { (Icon::Play, "Reproduzir o resultado (Espaço)") };
            if ui_kit::icon_button(ui, icon, tip, true, 36.0).clicked() {
                if playing {
                    self.pause();
                } else {
                    self.play(ctx);
                }
            }
            if ui.add(egui::Button::new("|◀").min_size(vec2(30.0, 30.0))).on_hover_text("Quadro anterior (←)").clicked() {
                self.seek(ctx, self.pos - 1.0 / self.fps);
            }
            if ui.add(egui::Button::new("▶|").min_size(vec2(30.0, 30.0))).on_hover_text("Próximo quadro (→)").clicked() {
                self.seek(ctx, self.pos + 1.0 / self.fps);
            }
            ui.label(egui::RichText::new(format!("{} / {}", fmt_time(self.pos), fmt_time(self.info.duration))).monospace());
            ui.add_space(12.0);
            if ui.button("Começar aqui").on_hover_text("O vídeo salvo começa neste ponto").clicked() {
                self.t_in = self.pos.min(self.t_out - 0.1).max(0.0);
            }
            if ui.button("Terminar aqui").on_hover_text("O vídeo salvo termina neste ponto").clicked() {
                self.t_out = self.pos.max(self.t_in + 0.1).min(self.info.duration);
            }
            let mark = match self.marking {
                None => "✂ Remover trecho…".to_string(),
                Some(a) => format!("✂ Remover de {} até aqui", fmt_time(a)),
            };
            let resp = ui.add(egui::Button::new(mark).fill(if self.marking.is_some() { Color32::from_rgb(245, 166, 35).gamma_multiply(0.35) } else { Color32::TRANSPARENT }));
            let resp = resp.on_hover_text("Clique no começo do trecho, leve o cursor de tempo até o fim e clique de novo");
            if resp.clicked() {
                match self.marking.take() {
                    None => self.marking = Some(self.pos),
                    Some(a) if (self.pos - a).abs() >= 0.05 => self.removed.push((a.min(self.pos), a.max(self.pos))),
                    Some(_) => {}
                }
            }
            if ui.selectable_label(self.crop_on, "Recortar área").on_hover_text("Arraste as bordas do retângulo sobre o vídeo").clicked() {
                self.crop_on = !self.crop_on;
            }
            let kept = media::kept_duration(&self.keep());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let changed = self.t_in > 0.0 || self.t_out < self.info.duration || !self.removed.is_empty() || self.crop_on;
                if changed && ui.button("Desfazer cortes").clicked() {
                    self.t_in = 0.0;
                    self.t_out = self.info.duration;
                    self.removed.clear();
                    self.marking = None;
                    self.crop_on = false;
                }
                ui.label(egui::RichText::new(format!("Resultado: {}", fmt_time(kept))).size(12.5).color(pal.muted));
            });
        });
    }

    fn timeline(&mut self, ui: &mut egui::Ui, ctx: &Context, pal: &ui_kit::Palette) {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::click_and_drag());
        let tl = rect.shrink2(vec2(8.0, 6.0));
        let dur = self.info.duration.max(0.01);
        let x_of = |t: f64| tl.min.x + (t / dur) as f32 * tl.width();
        let t_of = |x: f32| (((x - tl.min.x) / tl.width()) as f64 * dur).clamp(0.0, dur);
        let p = ui.painter_at(rect);
        p.rect_filled(tl, CornerRadius::same(6), pal.hover);
        // thumbnails side by side
        if !self.thumbs.is_empty() {
            let w = tl.width() / self.thumbs.len() as f32;
            for (i, t) in self.thumbs.iter().enumerate() {
                let r = Rect::from_min_size(pos2(tl.min.x + i as f32 * w, tl.min.y), vec2(w, tl.height()));
                p.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
        }
        // left out: before the start, after the end, and the removed stretches
        let shade = Color32::from_black_alpha(170);
        p.rect_filled(Rect::from_min_max(tl.min, pos2(x_of(self.t_in), tl.max.y)), 0.0, shade);
        p.rect_filled(Rect::from_min_max(pos2(x_of(self.t_out), tl.min.y), tl.max), 0.0, shade);
        for &(a, b) in &self.removed {
            // darkened like the ends, with red stripes and edges: clear over any picture
            let r = Rect::from_min_max(pos2(x_of(a.min(b)), tl.min.y), pos2(x_of(a.max(b)), tl.max.y));
            p.rect_filled(r, 0.0, shade);
            let clip = p.with_clip_rect(r);
            let mut x = r.min.x - r.height();
            while x < r.max.x {
                clip.line_segment([pos2(x, r.max.y), pos2(x + r.height(), r.min.y)], Stroke::new(2.0, DANGER.gamma_multiply(0.8)));
                x += 9.0;
            }
            p.rect_stroke(r, 0.0, Stroke::new(2.0, DANGER), StrokeKind::Inside);
        }
        if let Some(a) = self.marking {
            let r = Rect::from_min_max(pos2(x_of(a.min(self.pos)), tl.min.y), pos2(x_of(a.max(self.pos)), tl.max.y));
            p.rect_filled(r, 0.0, Color32::from_rgb(245, 166, 35).gamma_multiply(0.45));
        }
        // the start/end handles
        let handle = |t: f64| Rect::from_center_size(pos2(x_of(t), tl.center().y), vec2(12.0, tl.height() + 8.0));
        for (i, t) in [(0u8, self.t_in), (1u8, self.t_out)] {
            let r = handle(t);
            p.rect_filled(r, CornerRadius::same(4), Color32::from_rgb(255, 196, 0));
            p.line_segment([pos2(r.center().x - 2.0, r.center().y - 8.0), pos2(r.center().x - 2.0, r.center().y + 8.0)], Stroke::new(1.2, Color32::from_black_alpha(160)));
            p.line_segment([pos2(r.center().x + 2.0, r.center().y - 8.0), pos2(r.center().x + 2.0, r.center().y + 8.0)], Stroke::new(1.2, Color32::from_black_alpha(160)));
            let hr = ui.interact(r, ui.id().with(("video-handle", i)), Sense::drag()).on_hover_cursor(CursorIcon::ResizeHorizontal);
            if hr.drag_started() {
                self.handle_drag = Some(i);
            }
        }
        // the playhead
        let x = x_of(self.pos);
        p.line_segment([pos2(x, rect.min.y), pos2(x, rect.max.y)], Stroke::new(2.0, Color32::WHITE));
        p.circle_filled(pos2(x, rect.min.y + 3.0), 4.0, Color32::WHITE);

        let pointer = ctx.input(|i| i.pointer.interact_pos());
        if let (Some(h), Some(pt)) = (self.handle_drag, pointer) {
            if ctx.input(|i| i.pointer.primary_down()) {
                let t = t_of(pt.x);
                if h == 0 {
                    self.t_in = t.min(self.t_out - 0.1).max(0.0);
                    self.seek(ctx, self.t_in);
                } else {
                    self.t_out = t.max(self.t_in + 0.1).min(self.info.duration);
                    self.seek(ctx, self.t_out);
                }
            } else {
                self.handle_drag = None;
            }
        } else if resp.dragged() || resp.clicked() {
            if let Some(pt) = pointer {
                self.seek(ctx, t_of(pt.x));
            }
        }
        if resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
    }

    fn removed_list(&mut self, ui: &mut egui::Ui, pal: &ui_kit::Palette) {
        if self.removed.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Trechos removidos:").size(12.0).color(pal.muted));
            let mut restore = None;
            for (i, &(a, b)) in self.removed.iter().enumerate() {
                if ui.small_button(format!("{} – {}  ×", fmt_time(a.min(b)), fmt_time(a.max(b)))).on_hover_text("Devolver este trecho").clicked() {
                    restore = Some(i);
                }
            }
            if let Some(i) = restore {
                self.removed.remove(i);
            }
        });
    }

    fn picture(&mut self, ui: &mut egui::Ui) {
        let avail = ui.available_rect_before_wrap();
        let (vw, vh) = (self.info.width as f32, self.info.height as f32);
        let k = (avail.width() / vw).min(avail.height() / vh);
        let shown = Rect::from_center_size(avail.center(), vec2(vw * k, vh * k));
        // decode at the size the picture takes on screen (physical pixels, at most 1280×720):
        // fewer bytes through FFmpeg's pipe, the copy and the upload to the GPU
        let ppp = ui.ctx().pixels_per_point();
        let fit = media::preview_size(&self.info, [((shown.width() * ppp) as u32).clamp(64, PREVIEW_MAX[0]), ((shown.height() * ppp) as u32).clamp(64, PREVIEW_MAX[1])]);
        if fit[0].abs_diff(self.size[0]) > 16 {
            self.size = fit;
            // a sharper (or lighter) frame now; a running playback picks it up on its next start
            if self.playing.is_none() {
                self.seeker.request(self.pos, self.size);
            }
        }
        let resp = ui.allocate_rect(avail, Sense::click_and_drag());
        let p = ui.painter_at(avail);
        match &self.tex {
            Some(t) => {
                p.image(t.id(), shown, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            None => {
                p.rect_filled(shown, 0.0, Color32::BLACK);
                p.text(shown.center(), Align2::CENTER_CENTER, "Carregando…", FontId::proportional(14.0), Color32::GRAY);
            }
        }
        if !self.crop_on {
            if resp.clicked() {
                if self.playing.is_some() {
                    self.pause();
                } else {
                    self.play(ui.ctx());
                }
            }
            return;
        }
        // the crop rectangle, in the video's pixels, drawn over the picture
        let to_scr = |q: Pos2| pos2(shown.min.x + q.x * k, shown.min.y + q.y * k);
        let cr = Rect::from_min_max(to_scr(self.crop.min), to_scr(self.crop.max));
        let dim = Color32::from_black_alpha(140);
        p.rect_filled(Rect::from_min_max(shown.min, pos2(shown.max.x, cr.min.y)), 0.0, dim);
        p.rect_filled(Rect::from_min_max(pos2(shown.min.x, cr.max.y), shown.max), 0.0, dim);
        p.rect_filled(Rect::from_min_max(pos2(shown.min.x, cr.min.y), pos2(cr.min.x, cr.max.y)), 0.0, dim);
        p.rect_filled(Rect::from_min_max(pos2(cr.max.x, cr.min.y), pos2(shown.max.x, cr.max.y)), 0.0, dim);
        p.rect_stroke(cr, 0.0, Stroke::new(2.0, ACCENT), StrokeKind::Outside);
        for c in handle_points(cr) {
            let r = Rect::from_center_size(c, vec2(9.0, 9.0));
            p.rect_filled(r, 2.0, Color32::WHITE);
            p.rect_stroke(r, 2.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
        }
        let label = format!("{} × {}", self.crop.width().round(), self.crop.height().round());
        p.text(cr.left_top() + vec2(0.0, -6.0), Align2::LEFT_BOTTOM, label, FontId::proportional(12.5), Color32::WHITE);
        let (pressed, down, pointer, origin) = ui.ctx().input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.interact_pos(), i.pointer.press_origin()));
        let to_vid = |q: Pos2| pos2((q.x - shown.min.x) / k, (q.y - shown.min.y) / k);
        if pressed {
            if let Some(o) = origin.filter(|o| avail.contains(*o)) {
                if let Some(g) = hit_test(cr, o) {
                    self.crop_grab = Some((g, self.crop, to_vid(o)));
                }
            }
        }
        if let (Some((g, start, from)), Some(pt)) = (self.crop_grab, pointer) {
            if down {
                self.crop = adjust(g, start, to_vid(pt) - from, vw, vh);
            } else {
                self.crop_grab = None;
            }
        }
        if let Some(h) = pointer.filter(|h| avail.contains(*h)) {
            match self.crop_grab.map(|g| g.0).or_else(|| hit_test(cr, h)) {
                Some(Grab::Move) => ui.ctx().set_cursor_icon(CursorIcon::Move),
                Some(Grab::Edges(1 | 2)) => ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal),
                Some(Grab::Edges(4 | 8)) => ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical),
                Some(Grab::Edges(5 | 10)) => ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe),
                Some(Grab::Edges(_)) => ui.ctx().set_cursor_icon(CursorIcon::ResizeNeSw),
                None => {}
            }
        }
    }

    // ------------------------------------------------------------ saving

    fn export_window(&mut self, ctx: &Context, pal: &ui_kit::Palette) -> Option<VideoEvent> {
        let mut event = None;
        let edit = self.edit();
        let (info, bytes) = (self.info, self.file_bytes);
        // the picture being saved (after the crop): sizes at or above it mean "original"
        let (src_w, src_h) = edit.crop.map(|c| (c[2], c[3])).unwrap_or((info.width, info.height));
        let Some(ex) = &mut self.export else { return None };
        let mut open = true;
        let mut start: Option<(Output, PathBuf)> = None;
        egui::Window::new("Salvar o vídeo")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                if let Some(s) = &ex.saving {
                    let k = s.job.progress.load(Ordering::Relaxed) as f32 / 1000.0;
                    ui.add(egui::ProgressBar::new(k).show_percentage().text(format!("Salvando… {:.0}%", k * 100.0)));
                    if ui.button("Cancelar").clicked() {
                        s.job.cancel.store(true, Ordering::SeqCst);
                    }
                    ctx.request_repaint_after(Duration::from_millis(200));
                    return;
                }
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut ex.kind, Kind::Mp4, "Vídeo (MP4)");
                    ui.selectable_value(&mut ex.kind, Kind::Gif, "GIF animado");
                });
                ui.add_space(6.0);
                let p = &mut ex.prefs;
                let out = match ex.kind {
                    Kind::Mp4 => {
                        egui::Grid::new("mp4-opts").num_columns(2).spacing(vec2(12.0, 8.0)).show(ui, |ui| {
                            ui.label("Qualidade:");
                            ui.horizontal(|ui| {
                                for q in Quality::ALL {
                                    ui.selectable_value(&mut p.quality, q, q.label());
                                }
                            });
                            ui.end_row();
                            ui.label("Resolução:");
                            ui.horizontal(|ui| {
                                ui.selectable_value(&mut p.height, None, "Original");
                                for h in [1080u32, 720, 480] {
                                    if h < src_h {
                                        ui.selectable_value(&mut p.height, Some(h), format!("{h}p"));
                                    }
                                }
                            });
                            ui.end_row();
                            ui.label("Quadros/s:");
                            ui.horizontal(|ui| {
                                ui.selectable_value(&mut p.fps, None, "Manter");
                                for f in [30u32, 24, 15] {
                                    if (f as f64) < info.fps - 0.5 {
                                        ui.selectable_value(&mut p.fps, Some(f), f.to_string());
                                    }
                                }
                            });
                            ui.end_row();
                            if info.has_audio {
                                ui.label("Som:");
                                ui.checkbox(&mut p.audio, "Manter o som");
                                ui.end_row();
                            }
                        });
                        Output::Mp4 { quality: p.quality, height: p.height.filter(|h| *h < src_h), fps: p.fps.filter(|f| (*f as f64) < info.fps - 0.5), audio: p.audio }
                    }
                    Kind::Gif => {
                        egui::Grid::new("gif-opts").num_columns(2).spacing(vec2(12.0, 8.0)).show(ui, |ui| {
                            ui.label("Largura:");
                            ui.horizontal(|ui| {
                                ui.selectable_value(&mut p.gif_width, None, "Original");
                                for w in [800u32, 640, 480, 320] {
                                    if w < src_w {
                                        ui.selectable_value(&mut p.gif_width, Some(w), format!("{w} px"));
                                    }
                                }
                            });
                            ui.end_row();
                            ui.label("Quadros/s:");
                            ui.horizontal(|ui| {
                                for f in [20u32, 15, 10] {
                                    ui.selectable_value(&mut p.gif_fps, f, f.to_string());
                                }
                            });
                            ui.end_row();
                            ui.label("Repetir:");
                            ui.checkbox(&mut p.gif_loop, "Em loop");
                            ui.end_row();
                        });
                        Output::Gif { width: p.gif_width.filter(|w| *w < src_w), fps: p.gif_fps, looped: p.gif_loop }
                    }
                };
                let est = media::estimate_bytes(&edit, &out, &info, bytes);
                ui.add_space(6.0);
                ui.label(egui::RichText::new(format!("Duração {}  ·  tamanho estimado ≈ {}", fmt_time(media::kept_duration(&edit.keep)), crate::gallery::human_bytes(est))).color(pal.muted));
                if matches!(out, Output::Gif { .. }) && est > 15 * 1024 * 1024 {
                    ui.label(egui::RichText::new("GIF grande: diminua a largura ou os quadros por segundo, ou corte o trecho.").size(12.0).color(DANGER));
                }
                if let Some(e) = &ex.error {
                    ui.label(egui::RichText::new(format!("Não deu para salvar: {e}")).size(12.0).color(DANGER));
                }
                ui.add_space(8.0);
                if ui_kit::action_button(ui, Icon::Save, "Salvar como novo arquivo", true).clicked() {
                    let ext = if ex.kind == Kind::Gif { "gif" } else { "mp4" };
                    start = Some((out, next_to(&self.path, ext)));
                }
                ui.label(egui::RichText::new("O vídeo original continua na galeria.").size(11.5).color(pal.muted));
            });
        if let Some((out, dest)) = start {
            ex.prefs.gif = ex.kind == Kind::Gif;
            self.prefs = ex.prefs.clone();
            let args = media::export_args(&edit, &out, &info, &self.path, &dest);
            let total = media::kept_duration(&edit.keep);
            let job: media::JobHandle = Arc::default();
            let (tx, rx): (Sender<Result<PathBuf, String>>, _) = channel();
            let (ff, j, c) = (self.ff.clone(), job.clone(), ctx.clone());
            std::thread::spawn(move || {
                let r = media::run_export(&ff, &args, &dest, total, &j.progress, &j.cancel).map(|_| dest);
                let _ = tx.send(r);
                c.request_repaint();
            });
            ex.error = None;
            ex.saving = Some(Saving { job, done: rx });
        }
        if let Some(s) = &ex.saving {
            if let Ok(r) = s.done.try_recv() {
                ex.saving = None;
                match r {
                    Ok(p) => {
                        event = Some(VideoEvent::Saved(p));
                        self.export = None;
                        return event;
                    }
                    Err(e) if e == "cancelado" => {}
                    Err(e) => ex.error = Some(e),
                }
            }
        }
        if !open && ex.saving.is_none() {
            self.export = None;
        }
        event
    }
}

/// "gravacao_editado.mp4" next to the original, never over an existing file.
fn next_to(original: &Path, ext: &str) -> PathBuf {
    let dir = original.parent().unwrap_or(Path::new("."));
    let stem = original.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "video".into());
    let mut p = dir.join(format!("{stem}_editado.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem}_editado_{n}.{ext}"));
        n += 1;
    }
    p
}

/// "01:05.3".
pub fn fmt_time(t: f64) -> String {
    let t = t.max(0.0);
    let m = (t / 60.0).floor() as u64;
    format!("{m:02}:{:04.1}", t - m as f64 * 60.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_names() {
        assert_eq!(fmt_time(65.34), "01:05.3");
        assert_eq!(fmt_time(0.0), "00:00.0");
        let dir = std::env::temp_dir().join(format!("capturo-nomes-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let orig = dir.join("2026-11-28_15h00_00.mp4");
        assert_eq!(next_to(&orig, "gif").file_name().unwrap(), "2026-11-28_15h00_00_editado.gif");
        std::fs::write(dir.join("2026-11-28_15h00_00_editado.mp4"), b"x").unwrap();
        assert_eq!(next_to(&orig, "mp4").file_name().unwrap(), "2026-11-28_15h00_00_editado_2.mp4");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
