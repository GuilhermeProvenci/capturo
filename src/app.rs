//! The main window: capture modes on the left, the gallery of captures in the middle, the editor
//! when a picture is opened, plus the capture flow (hide window → grab → select → save).

use crate::capture::{self, Desktop, IRect, WinInfo};
use crate::editor::{self, Editor, EditorEvent};
use crate::gallery::{self, Gallery, ItemKind};
use crate::hotkeys::{HotAction, Hotkeys};
use crate::overlay::{Overlay, OverlayMode, OverlayResult};
use crate::settings::{AfterCapture, AfterVideo, FilenameType, Settings, Theme};
use crate::video_editor::{VideoEditor, VideoEvent};
use crate::shortcuts::{self, Combo, Group};
use crate::ui_kit::{self, Icon, ACCENT, DANGER};
use crate::video::{self, Recorder};
use crate::import;
use crate::tray::{self, TrayEvent};
use crate::updater;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use ab_glyph::FontArc;
use egui::{pos2, vec2, Align2, Color32, Context, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, ViewportCommand};
use image::RgbaImage;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const TITLE: &str = "Capturo";
const RECBAR_TITLE: &str = "Capturo — gravando";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureMode {
    Region,
    FullScreen,
    AllScreens,
    Window(u32),
    ActiveWindow,
    LastRegion,
    Delayed,
    Color,
    Video,
    VideoRegion,
}

enum Flow {
    Idle,
    /// The main window was moved away; grab the desktop after a short pause.
    Hiding { mode: CaptureMode, at: Instant },
    /// Delayed capture: a small countdown is shown until `until`.
    Countdown { mode: CaptureMode, until: Instant },
}

struct ScreenshotState {
    path: PathBuf,
    frames: u32,
    requested: bool,
}

pub struct App {
    settings: Settings,
    gallery: Gallery,
    editor: Option<Editor>,
    flow: Flow,
    overlay: Option<Overlay>,
    recorder: Option<Recorder>,
    /// The frame around the area being recorded.
    rec_frame: Option<crate::winutil::RecFrame>,
    /// Whether the recording bar is left out of the video now (None until the bar exists).
    recbar_excluded: Option<bool>,
    /// The "precisa do FFmpeg" dialog (download or choose the file).
    ffmpeg_prompt: bool,
    video_editor: Option<VideoEditor>,
    /// A video to open in the editor in this frame's update.
    open_video: Option<PathBuf>,
    /// A video whose details are being read, before the editor opens.
    opening_video: Option<(PathBuf, std::sync::mpsc::Receiver<Result<crate::media::Info, String>>)>,
    hotkeys: Option<Hotkeys>,
    hotkey_error: Option<String>,
    font: FontArc,
    toasts: Vec<(String, Instant)>,
    show_settings: bool,
    window_picker: Option<Vec<WinInfo>>,
    confirm_delete: Option<PathBuf>,
    /// The main window, for dragging captures out of the gallery (0 in check/screenshot runs).
    main_hwnd: isize,
    /// Where the gallery was scrolled to, put back when coming back from an editor.
    gallery_scroll: f32,
    /// An editor filled the window last frame (so the gallery's scroll is to be put back).
    in_editor: bool,
    saved_pos: Option<Pos2>,
    shot: Option<ScreenshotState>,
    ffmpeg: Option<PathBuf>,
    applied_dark: Option<bool>,
    tray_rx: Option<Receiver<TrayEvent>>,
    /// The current capture was started while the window was in the tray.
    from_tray: bool,
    quitting: bool,
    import_ui: Option<ImportUi>,
    /// Started with --tray: frames left before hiding (eframe shows the window after its first frame).
    hide_after_frames: u32,
    /// Going back to the tray after a capture: frames left before hiding the window. The
    /// selection screen is a child of this window and closes only in a later frame; hidden
    /// windows run no frames, so hiding at once leaves it frozen on screen (a black screen).
    to_tray_after_frames: u32,
    theme_checked: Instant,
    /// Stopped recordings being put together (sound mixed in, MP4 written, thumbnail) on their
    /// own threads: for a long recording that takes a while, and the window keeps working.
    finishing: Vec<std::thread::JoinHandle<Result<PathBuf, String>>>,
    /// Set when FFmpeg has really stopped grabbing the screen after "stop": until then the
    /// window shown again must stay out of the video (FFmpeg can lag behind on a busy PC).
    grab_ended: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// The main window was left out of captures while the grab ends.
    main_excluded: bool,
    /// The main window waits for the grab to end before showing (where it cannot be left out).
    restore_after_grab: bool,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum ImportMode {
    UseFolder,
    Copy,
}

struct ImportUi {
    found: Option<import::Found>,
    mode: ImportMode,
    with_settings: bool,
    progress: Option<Arc<import::Progress>>,
    done: Option<String>,
}

impl ImportUi {
    fn new() -> ImportUi {
        let found = import::detect();
        ImportUi { found, mode: ImportMode::UseFolder, with_settings: true, progress: None, done: None }
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>, start_hidden: bool) -> App {
        let mut settings = if screenshot.is_some() { Settings::default() } else { Settings::load() };
        if screenshot.is_some() {
            settings.hotkeys_enabled = false;
            // `--theme dark|light` picks the look of a check picture
            let args: Vec<String> = std::env::args().collect();
            if let Some(t) = args.iter().position(|a| a == "--theme").and_then(|i| args.get(i + 1)) {
                settings.theme = if t == "dark" { Theme::Dark } else { Theme::Light };
            }
        }
        let ctx = &cc.egui_ctx;
        let mut gallery = Gallery::new();
        if screenshot.is_some() {
            gallery.load_demo(ctx);
        } else {
            let _ = std::fs::create_dir_all(&settings.folder);
        }
        let (hotkeys, hotkey_error) = if settings.hotkeys_enabled {
            match Hotkeys::register(ctx, &settings.shortcuts) {
                Ok(h) => (Some(h), None),
                Err(e) => (None, Some(e)),
            }
        } else {
            (None, None)
        };
        tray::set_menu_keys(menu_keys(&settings));
        // `--demo-ffmpeg` (with --screenshot): as if FFmpeg were not on the computer
        let demo_no_ffmpeg = screenshot.is_some() && std::env::args().any(|a| a == "--demo-ffmpeg");
        let ffmpeg = if demo_no_ffmpeg { None } else { video::find_ffmpeg(&settings.ffmpeg_path) };
        *gallery.ffmpeg.lock().unwrap() = ffmpeg.clone();
        // the notification-area icon (not in check/screenshot runs)
        let mut main_hwnd = 0;
        let tray_rx = if screenshot.is_none() {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let hwnd = match cc.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
                _ => 0,
            };
            main_hwnd = hwnd;
            if hwnd != 0 {
                let rx = tray::init(ctx, hwnd);
                if start_hidden {
                    tray::mark_hidden();
                }
                // started again by the installer after an automatic update
                if std::env::args().any(|a| a == "--updated") {
                    tray::balloon("Capturo atualizado", &format!("Agora na versão {}.", updater::CURRENT));
                }
                updater::start(settings.auto_update);
                Some(rx)
            } else {
                None
            }
        } else {
            None
        };
        let font = editor::load_font();
        // `--demo-editor` (with --screenshot) shows the editor with sample annotations.
        let editor = if screenshot.is_some() && std::env::args().any(|a| a == "--demo-editor") {
            let mut ed = Editor::new(demo_picture(), None, font.clone());
            ed.add_demo_shapes();
            Some(ed)
        } else {
            None
        };
        // `--demo-delete` (with --screenshot): the delete question, for the first demo picture
        let demo_delete = if screenshot.is_some() && std::env::args().any(|a| a == "--demo-delete") { gallery.items.first().map(|i| i.path.clone()) } else { None };
        App {
            settings,
            gallery,
            editor,
            flow: Flow::Idle,
            overlay: None,
            recorder: None,
            rec_frame: None,
            recbar_excluded: None,
            // `--demo-ffmpeg` (with --screenshot) shows the dialog
            ffmpeg_prompt: screenshot.is_some() && std::env::args().any(|a| a == "--demo-ffmpeg"),
            video_editor: None,
            opening_video: None,
            // `--edit-video <file>`: opens a video in the editor (developer checks)
            open_video: std::env::args().position(|a| a == "--edit-video").and_then(|i| std::env::args().nth(i + 1)).map(PathBuf::from),
            hotkeys,
            hotkey_error,
            font,
            toasts: Vec::new(),
            // `--demo-settings` (with --screenshot) opens the settings window
            show_settings: screenshot.is_some() && std::env::args().any(|a| a == "--demo-settings"),
            window_picker: None,
            confirm_delete: demo_delete,
            main_hwnd,
            gallery_scroll: 0.0,
            in_editor: false,
            saved_pos: None,
            shot: screenshot.map(|path| ScreenshotState { path, frames: 0, requested: false }),
            ffmpeg,
            applied_dark: None,
            tray_rx,
            from_tray: false,
            quitting: false,
            import_ui: None,
            hide_after_frames: if start_hidden { 3 } else { 0 },
            to_tray_after_frames: 0,
            theme_checked: Instant::now(),
            finishing: Vec::new(),
            grab_ended: None,
            main_excluded: false,
            restore_after_grab: false,
        }
    }

    fn toast(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        if tray::is_hidden() {
            // the window is in the tray: say it with a notification instead
            tray::balloon("Capturo", &msg);
        }
        self.toasts.push((msg, Instant::now()));
    }

    /// Back to how things were before the capture: in the tray, or the window in its place.
    fn back(&mut self, ctx: &Context) {
        crate::trace!("back from_tray={}", self.from_tray);
        if self.from_tray {
            self.from_tray = false;
            self.saved_pos = None;
            self.to_tray_after_frames = 2;
            ctx.request_repaint();
        } else {
            self.restore_main(ctx);
        }
    }

    /// Darkens the window behind a dialog and keeps clicks off it, so the dialog stands out;
    /// then keeps the dialog `win_id` above it (call after showing the dialog).
    fn modal_backdrop(ctx: &Context, name: &str) {
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new((name, "backdrop")))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
                ui.painter().rect_filled(r, CornerRadius::ZERO, Color32::from_black_alpha(140));
            });
    }

    /// After saving in an editor: the gallery stays on screen (not sent back to the tray).
    fn stay_on_gallery(&mut self, ctx: &Context) {
        self.from_tray = false;
        self.to_tray_after_frames = 0;
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn quit(&mut self, ctx: &Context) {
        self.quitting = true;
        if self.recorder.is_some() {
            self.stop_recording(ctx);
        }
        self.wait_finishing();
        // a downloaded update is installed on the way out (Capturo is not started again)
        if self.settings.auto_update {
            updater::install(false, false);
        }
        tray::remove();
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    // ------------------------------------------------------------------ capture flow

    fn start_capture(&mut self, ctx: &Context, mode: CaptureMode) {
        crate::trace!("start_capture {mode:?} flow_idle={} overlay={}", matches!(self.flow, Flow::Idle), self.overlay.is_some());
        if self.overlay.is_some() || !matches!(self.flow, Flow::Idle) {
            return;
        }
        if self.to_tray_after_frames > 0 {
            // still on its way back to the tray: this capture goes back there too
            self.to_tray_after_frames = 0;
            self.from_tray = true;
        }
        if tray::is_hidden() {
            // it went back to the tray earlier in this same frame (right after an Esc): a hidden
            // window runs no frames, so the capture would never get to the selection
            tray::wake(true);
            self.from_tray = true;
        }
        if self.recorder.is_some() {
            if matches!(mode, CaptureMode::Video | CaptureMode::VideoRegion) {
                self.stop_recording(ctx);
            } else {
                self.toast("Termine a gravação antes de capturar.");
            }
            return;
        }
        if matches!(mode, CaptureMode::Video | CaptureMode::VideoRegion) && self.ffmpeg.is_none() {
            self.set_ffmpeg(video::find_ffmpeg(&self.settings.ffmpeg_path));
            if self.ffmpeg.is_none() {
                // offer to download it (the window comes out of the tray to ask)
                self.ffmpeg_prompt = true;
                if tray::is_hidden() {
                    tray::wake(false);
                }
                self.restore_main(ctx);
                return;
            }
        }
        if mode == CaptureMode::ActiveWindow {
            // the window that had focus when the hotkey was pressed
            match capture::grab_focused_window(TITLE) {
                Some((_, img)) => {
                    self.finish_image(ctx, img);
                    return;
                }
                None => {
                    self.open_window_picker();
                    return;
                }
            }
        }
        if let Some(ed) = &self.editor {
            if ed.modified {
                self.toast("Salve ou feche a imagem aberta antes de capturar.");
                return;
            }
        }
        self.hide_main(ctx);
        self.flow = if mode == CaptureMode::Delayed {
            Flow::Countdown { mode: CaptureMode::Region, until: Instant::now() + Duration::from_secs(self.settings.delay_secs as u64) }
        } else {
            Flow::Hiding { mode, at: Instant::now() + Duration::from_millis(320) }
        };
        ctx.request_repaint();
    }

    /// Reads the video's details on another thread (#12: the window never freezes); the editor
    /// opens in `poll_opening_video` when they arrive.
    fn open_video_editor(&mut self, ctx: &Context, path: PathBuf) {
        let Some(ff) = self.ffmpeg.clone() else {
            self.ffmpeg_prompt = true;
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let (p, c) = (path.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(crate::media::probe(&ff, &p));
            c.request_repaint();
        });
        self.opening_video = Some((path, rx));
    }

    fn poll_opening_video(&mut self, ctx: &Context) {
        let Some((path, rx)) = &self.opening_video else { return };
        let Ok(result) = rx.try_recv() else { return };
        let path = path.clone();
        self.opening_video = None;
        let Some(ff) = self.ffmpeg.clone() else { return };
        match result {
            Ok(info) => {
                let mut ve = VideoEditor::open(&ff, &path, info, self.settings.video_export.clone(), ctx);
                // `--demo-video-edits` (with --screenshot): sample cuts and crop, for pictures
                if self.shot.is_some() && std::env::args().any(|a| a == "--demo-video-edits") {
                    ve.demo_edits();
                }
                self.editor = None;
                self.video_editor = Some(ve);
            }
            Err(e) => self.toast(format!("Não foi possível abrir o vídeo: {e}")),
        }
    }

    /// The video editor's frame; true while it is open (instead of the gallery).
    fn run_video_editor(&mut self, ctx: &Context) -> bool {
        let Some(ve) = &mut self.video_editor else { return false };
        let events = ve.ui(ctx, self.settings.dark_mode);
        // the export choices are remembered (#5)
        if ve.prefs() != &self.settings.video_export {
            self.settings.video_export = ve.prefs().clone();
            self.settings.save();
        }
        for e in events {
            match e {
                VideoEvent::Close => self.video_editor = None,
                VideoEvent::Saved(p) => {
                    if gallery::kind_of(&p) == Some(ItemKind::Video) {
                        if let Some(ff) = &self.ffmpeg {
                            video::make_thumbnail(ff, &p, &gallery::thumb_path_for_video(&p));
                        }
                    }
                    self.video_editor = None;
                    self.gallery.invalidate();
                    self.gallery.selected = Some(p.clone());
                    self.stay_on_gallery(ctx);
                    let what = if p.extension().map(|e| e == "gif").unwrap_or(false) { "GIF salvo" } else { "Vídeo salvo" };
                    self.toast(format!("{what}: {}", p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()));
                }
            }
        }
        if self.video_editor.is_none() {
            ctx.request_repaint();
        }
        true
    }

    /// FFmpeg found (or downloaded): the gallery uses it too, for the video thumbnails.
    fn set_ffmpeg(&mut self, ff: Option<PathBuf>) {
        *self.gallery.ffmpeg.lock().unwrap() = ff.clone();
        self.ffmpeg = ff;
    }

    /// "FFmpeg não encontrado" with the download (and its progress) and the file choice.
    /// True when the person chose an ffmpeg.exe or the download finished.
    fn ffmpeg_missing_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let pal = ui_kit::palette(self.settings.dark_mode);
        let mut found = false;
        match crate::ffmpeg_get::state() {
            crate::ffmpeg_get::State::Downloading(got, total) => {
                let frac = if total > 0 { got as f32 / total as f32 } else { 0.0 };
                ui.add(egui::ProgressBar::new(frac).desired_width(ui.available_width().min(380.0)).text(format!("Baixando o FFmpeg… {}", crate::ffmpeg_get::progress_text(got, total))));
                ui.ctx().request_repaint_after(Duration::from_millis(300));
            }
            crate::ffmpeg_get::State::Unpacking => {
                ui.add(egui::ProgressBar::new(1.0).desired_width(ui.available_width().min(380.0)).text("Conferindo e instalando…"));
                ui.ctx().request_repaint_after(Duration::from_millis(300));
            }
            state => {
                if let crate::ffmpeg_get::State::Failed(e) = &state {
                    ui.label(egui::RichText::new(format!("O download não deu certo: {e}")).size(12.0).color(DANGER));
                }
                ui.horizontal_wrapped(|ui| {
                    let label = format!("Baixar o FFmpeg ({})", crate::ffmpeg_get::SIZE_TEXT);
                    if ui_kit::action_button(ui, Icon::Save, &label, true).clicked() {
                        crate::ffmpeg_get::start(ui.ctx());
                    }
                    if ui.button("Já tenho: escolher o ffmpeg.exe…").clicked() {
                        if let Some(f) = rfd::FileDialog::new().add_filter("ffmpeg", &["exe"]).pick_file() {
                            self.settings.ffmpeg_path = f.display().to_string();
                            self.settings.save();
                            self.set_ffmpeg(video::find_ffmpeg(&self.settings.ffmpeg_path));
                            found = self.ffmpeg.is_some();
                        }
                    }
                });
                ui.label(egui::RichText::new("Vem do site oficial de builds do FFmpeg para Windows (gyan.dev) e fica só para o Capturo.").size(11.5).color(pal.muted));
            }
        }
        found
    }

    fn hide_main(&mut self, ctx: &Context) {
        if self.saved_pos.is_none() {
            self.saved_pos = ctx.input(|i| i.viewport().outer_rect.map(|r| r.min));
        }
        // Moving the window away (instead of hiding it) keeps it drawing.
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos2(-30000.0, -30000.0)));
    }

    fn restore_main(&mut self, ctx: &Context) {
        crate::trace!("restore_main");
        self.from_tray = false;
        if tray::is_hidden() {
            tray::wake(false);
        } else {
            tray::show_in_taskbar();
        }
        if let Some(p) = self.saved_pos.take() {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(p));
        }
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    fn run_flow(&mut self, ctx: &Context) {
        match self.flow {
            Flow::Idle => {}
            Flow::Countdown { mode, until } => {
                let left = until.saturating_duration_since(Instant::now());
                if left.as_millis() > 350 {
                    show_countdown(ctx, left.as_secs_f32().ceil() as u32);
                    ctx.request_repaint_after(Duration::from_millis(50));
                } else {
                    // let the countdown window disappear before grabbing
                    self.flow = Flow::Hiding { mode, at: until };
                    ctx.request_repaint_after(left);
                }
            }
            Flow::Hiding { mode, at } => {
                if Instant::now() < at {
                    ctx.request_repaint_after(at - Instant::now());
                    return;
                }
                self.flow = Flow::Idle;
                crate::trace!("grab {mode:?}");
                self.grab(ctx, mode);
            }
        }
    }

    fn grab(&mut self, ctx: &Context, mode: CaptureMode) {
        if let CaptureMode::Window(id) = mode {
            match capture::grab_window(id) {
                Ok(img) => self.finish_image(ctx, img),
                Err(e) => {
                    self.restore_main(ctx);
                    self.toast(format!("Não foi possível capturar a janela: {e}"));
                }
            }
            return;
        }
        let desktop = match capture::grab_desktop(TITLE) {
            Ok(d) => d,
            Err(e) => {
                self.restore_main(ctx);
                self.toast(format!("Não foi possível capturar a tela: {e}"));
                return;
            }
        };
        let ppp = ctx.native_pixels_per_point().unwrap_or(1.0);
        let saved_center = self.saved_pos.map(|p| ((p.x * ppp) as i32 - desktop.origin.0 + 200, (p.y * ppp) as i32 - desktop.origin.1 + 200)).unwrap_or((10, 10));
        match mode {
            CaptureMode::FullScreen => {
                let m = desktop.monitor_at(saved_center.0, saved_center.1);
                match desktop.crop(m) {
                    Some(img) => self.finish_image(ctx, img),
                    None => self.restore_main(ctx),
                }
            }
            CaptureMode::AllScreens => {
                let img = desktop.image.clone();
                self.finish_image(ctx, img);
            }
            CaptureMode::LastRegion => match self.settings.last_region {
                Some([x, y, w, h]) => {
                    let r = IRect { x: x - desktop.origin.0, y: y - desktop.origin.1, w, h };
                    match desktop.crop(r) {
                        Some(img) => self.finish_image(ctx, img),
                        None => self.open_overlay(ctx, OverlayMode::Region, desktop),
                    }
                }
                None => self.open_overlay(ctx, OverlayMode::Region, desktop),
            },
            // a video never starts on its own: the area (the whole monitor, or one to drag) is
            // shown to adjust, with the sound switches, until "Gravar"
            CaptureMode::Video => {
                let m = desktop.monitor_at(saved_center.0, saved_center.1);
                self.open_overlay(ctx, OverlayMode::VideoRegion, desktop);
                if let Some(ov) = self.overlay.take() {
                    self.overlay = Some(ov.with_video(self.settings.video_system_audio, self.settings.video_mic, Some(m)));
                }
            }
            CaptureMode::Color => self.open_overlay(ctx, OverlayMode::Color, desktop),
            CaptureMode::VideoRegion => {
                self.open_overlay(ctx, OverlayMode::VideoRegion, desktop);
                if let Some(ov) = self.overlay.take() {
                    self.overlay = Some(ov.with_video(self.settings.video_system_audio, self.settings.video_mic, None));
                }
            }
            _ => self.open_overlay(ctx, OverlayMode::Region, desktop),
        }
    }

    fn open_overlay(&mut self, ctx: &Context, mode: OverlayMode, desktop: Desktop) {
        crate::trace!("open_overlay");
        let ppp = ctx.native_pixels_per_point().unwrap_or(1.0);
        let k = |id: &str| crate::shortcuts::combo(&self.settings.shortcuts, id);
        self.overlay = Some(Overlay::new(mode, desktop, self.settings.magnifier, self.settings.magnifier_grid, ppp, k("selection_cancel"), k("selection_full")));
    }

    fn run_overlay(&mut self, ctx: &Context) {
        let Some(ov) = &mut self.overlay else { return };
        match ov.show(ctx) {
            OverlayResult::Pending => {}
            OverlayResult::Cancel => {
                crate::trace!("overlay cancel");
                self.overlay = None;
                self.back(ctx);
            }
            OverlayResult::Color(c) => {
                self.overlay = None;
                let hex = format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b());
                ctx.copy_text(hex.clone());
                self.back(ctx);
                self.toast(format!("Cor {hex} copiada  (RGB {}, {}, {})", c.r(), c.g(), c.b()));
            }
            OverlayResult::Region(r) => {
                let ov = self.overlay.take().expect("overlay");
                let screen_rect = IRect { x: r.x + ov.desktop.origin.0, y: r.y + ov.desktop.origin.1, w: r.w, h: r.h };
                self.settings.last_region = Some([screen_rect.x, screen_rect.y, screen_rect.w, screen_rect.h]);
                self.settings.save();
                match ov.desktop.crop(r) {
                    Some(img) => self.finish_image(ctx, img),
                    None => self.restore_main(ctx),
                }
            }
            OverlayResult::Record { rect, system_audio, mic } => {
                let ov = self.overlay.take().expect("overlay");
                let screen_rect = IRect { x: rect.x + ov.desktop.origin.0, y: rect.y + ov.desktop.origin.1, w: rect.w, h: rect.h };
                // the switches are remembered for the next recording
                if (self.settings.video_system_audio, self.settings.video_mic) != (system_audio, mic) {
                    self.settings.video_system_audio = system_audio;
                    self.settings.video_mic = mic;
                    self.settings.save();
                }
                self.start_recording(ctx, screen_rect, video::Sound { system: system_audio, mic });
            }
        }
    }

    fn finish_image(&mut self, ctx: &Context, img: RgbaImage) {
        let path = self.settings.next_file_name(false);
        match editor::save_image(&img, &path, self.settings.jpeg_quality) {
            Ok(()) => {
                if self.settings.copy_to_clipboard {
                    let _ = editor::copy_image(&img);
                }
                self.gallery.invalidate();
                self.gallery.selected = Some(path.clone());
                let msg = if self.settings.copy_to_clipboard { "Captura salva e copiada" } else { "Captura salva" };
                match self.settings.after_capture {
                    AfterCapture::Editor => {
                        self.editor = Some(Editor::new(img, Some(path), self.font.clone()));
                        self.restore_main(ctx);
                    }
                    AfterCapture::Gallery => {
                        self.editor = None;
                        self.restore_main(ctx);
                    }
                    AfterCapture::Nothing => {
                        if self.from_tray {
                            self.back(ctx);
                        } else if let Some(p) = self.saved_pos.take() {
                            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(p));
                        }
                    }
                }
                self.toast(msg);
            }
            Err(e) => {
                self.restore_main(ctx);
                self.toast(format!("Erro ao salvar a captura: {e}"));
            }
        }
    }

    fn open_window_picker(&mut self) {
        let mut list = capture::list_windows(TITLE);
        list.retain(|w| !w.title.starts_with(TITLE));
        self.window_picker = Some(list);
    }

    fn start_recording(&mut self, ctx: &Context, rect: IRect, sound: video::Sound) {
        let Some(ff) = self.ffmpeg.clone() else {
            self.restore_main(ctx);
            return;
        };
        let out = self.settings.next_file_name(true);
        match Recorder::start(&ff, rect, self.settings.video_fps, self.settings.video_mouse, sound, out) {
            Ok(r) => {
                // the thin frame showing what is being recorded (left out of the video)
                self.rec_frame = crate::winutil::RecFrame::show(r.rect);
                self.recbar_excluded = None;
                if let Some(w) = r.warning.clone() {
                    self.toast(format!("Gravando sem esse som: {w}"));
                }
                self.recorder = Some(r);
                tray::set_recording(true);
                // keep the main window out of the recording
            }
            Err(e) => {
                self.restore_main(ctx);
                self.toast(e);
            }
        }
    }

    fn stop_recording(&mut self, ctx: &Context) {
        let Some(rec) = self.recorder.take() else { return };
        self.rec_frame = None;
        crate::winutil::hide_now(RECBAR_TITLE);
        tray::set_recording(false);
        // Putting the recording together reads and writes the whole sound and video: seconds to
        // a minute for a long one. On the UI thread that froze the window, the tray icon and the
        // hotkeys meanwhile (and the editor came only after it); `poll_finishing` takes it on.
        let (ff, c) = (self.ffmpeg.clone(), ctx.clone());
        let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.grab_ended = Some(ended.clone());
        let c2 = c.clone();
        self.finishing.push(std::thread::spawn(move || {
            let result = rec.stop(|| {
                ended.store(true, Ordering::SeqCst);
                c2.request_repaint();
            });
            if let (Ok(path), Some(ff)) = (&result, &ff) {
                video::make_thumbnail(ff, path, &gallery::thumb_path_for_video(path));
            }
            c.request_repaint();
            result
        }));
        // FFmpeg reads "stop" only after the frames it is behind on, so the window comes back
        // left out of the grab (shown at once), or, where that is not possible (Remote Desktop),
        // once the grab has ended
        if self.main_hwnd != 0 && !crate::winutil::remote_session() && crate::winutil::exclude_from_capture(self.main_hwnd) {
            self.main_excluded = true;
            self.restore_main(ctx);
        } else if self.main_hwnd != 0 {
            self.restore_after_grab = true;
        } else {
            self.restore_main(ctx);
        }
    }

    /// The grab of a stopped recording has ended: the window back in captures, or shown.
    fn poll_grab_ended(&mut self, ctx: &Context) {
        let Some(flag) = &self.grab_ended else { return };
        if !flag.load(Ordering::SeqCst) {
            return;
        }
        self.grab_ended = None;
        if std::mem::take(&mut self.main_excluded) {
            crate::winutil::include_in_capture(self.main_hwnd);
        }
        if std::mem::take(&mut self.restore_after_grab) {
            self.restore_main(ctx);
        }
    }

    /// Recordings stopped earlier that are ready: in the gallery, and in the editor (#7).
    /// While one is still being put together, a "Finalizando o vídeo…" notice stays up.
    fn poll_finishing(&mut self, ctx: &Context) {
        const NOTICE: &str = "Finalizando o vídeo…";
        if self.finishing.is_empty() {
            return;
        }
        let (done, left): (Vec<_>, Vec<_>) = std::mem::take(&mut self.finishing).into_iter().partition(|t| t.is_finished());
        self.finishing = left;
        for t in done {
            match t.join() {
                Ok(Ok(path)) => {
                    self.gallery.invalidate();
                    self.gallery.selected = Some(path.clone());
                    self.toast("Vídeo salvo");
                    // #7: straight into the editor, to cut and choose the format
                    if self.settings.after_video == AfterVideo::Editor {
                        self.open_video = Some(path);
                    }
                }
                Ok(Err(e)) => self.toast(e),
                Err(_) => self.toast("A gravação parou com erro."),
            }
        }
        self.toasts.retain(|(m, _)| m != NOTICE);
        if !self.finishing.is_empty() {
            // kept fresh, so it does not fade while the work goes on
            self.toasts.push((NOTICE.to_string(), Instant::now()));
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    /// Waits for the recordings still being put together (leaving now would lose them).
    fn wait_finishing(&mut self) {
        for t in std::mem::take(&mut self.finishing) {
            let _ = t.join();
        }
    }

    fn recording_bar(&mut self, ctx: &Context) {
        let Some(rec) = &mut self.recorder else { return };
        if !rec.is_running() {
            self.stop_recording(ctx);
            return;
        }
        let ppp = ctx.native_pixels_per_point().unwrap_or(1.0);
        let r = rec.rect;
        let (bw, bh) = (318.0, 48.0);
        // Where the bar starts: centred under the recorded area when there is room on that
        // screen, otherwise inside it near the bottom. It is left out of the video, so it can
        // be dragged anywhere (egui keeps the window where it was dragged, as this position
        // does not change).
        let screen_bottom = crate::winutil::monitor_bottom(r.x + r.w / 2, r.y + r.h / 2);
        let below = (r.y + r.h) as f32 / ppp + 12.0;
        let x = (r.x as f32 + r.w as f32 / 2.0) / ppp - bw / 2.0;
        let y = if below + bh < screen_bottom as f32 / ppp - 8.0 { below } else { (r.y + r.h) as f32 / ppp - bh - 24.0 };
        let paused = rec.is_paused();
        let elapsed = rec.elapsed_text();
        let sound = rec.sound;
        let mut stop = false;
        let mut toggle_pause = false;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("capturo-recbar"),
            egui::ViewportBuilder::default()
                .with_title(RECBAR_TITLE)
                .with_decorations(false)
                .with_always_on_top()
                .with_taskbar(false)
                .with_resizable(false)
                .with_position(pos2(x, y))
                .with_inner_size(vec2(bw, bh)),
            |ctx, _| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(Color32::from_rgb(28, 30, 36)).inner_margin(egui::Margin::symmetric(6, 7)))
                    .show(ctx, |ui| {
                        // the whole bar drags the window, except its buttons
                        let bg = ui.interact(ui.max_rect(), egui::Id::new("recbar-drag"), Sense::click_and_drag());
                        if bg.drag_started() {
                            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                        }
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let (grip, grip_resp) = ui.allocate_exact_size(vec2(16.0, 30.0), Sense::drag());
                            ui_kit::draw_icon(ui.painter(), Rect::from_center_size(grip.center(), vec2(16.0, 18.0)), Icon::Grip, Color32::from_white_alpha(110));
                            if grip_resp.drag_started() {
                                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                            }
                            grip_resp.on_hover_cursor(egui::CursorIcon::Grab);
                            let blink = (ctx.input(|i| i.time) * 2.0) as i64 % 2 == 0;
                            let (dot, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                            let dot_color = if paused { Color32::from_rgb(245, 166, 35) } else if blink { DANGER } else { DANGER.gamma_multiply(0.4) };
                            ui.painter().circle_filled(dot.center(), 6.0, dot_color);
                            ui.label(egui::RichText::new(elapsed.clone()).color(Color32::WHITE).size(15.0).monospace());
                            // what sound is going in
                            for (on, icon, tip) in [(sound.system, Icon::Speaker, "Som do sistema"), (sound.mic, Icon::Mic, "Microfone")] {
                                let (ir, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                                let c = if on { Color32::from_white_alpha(200) } else { Color32::from_white_alpha(60) };
                                ui_kit::draw_icon(ui.painter(), ir, icon, c);
                                if !on {
                                    ui.painter().line_segment([ir.left_bottom() + vec2(2.0, -2.0), ir.right_top() + vec2(-2.0, 2.0)], Stroke::new(1.6, c));
                                }
                                resp.on_hover_text(format!("{tip}: {}", if on { "gravando" } else { "desligado" }));
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if crate::overlay::bar_button(ui, Icon::Stop, "Parar", Some(DANGER), true).clicked() {
                                    stop = true;
                                }
                                let (icon, label) = if paused { (Icon::Play, "Continuar") } else { (Icon::Pause, "Pausar") };
                                if crate::overlay::bar_button(ui, icon, label, None, true).clicked() {
                                    toggle_pause = true;
                                }
                            });
                        });
                    });
                ctx.request_repaint_after(Duration::from_millis(250));
            },
        );
        // The bar is left out of the video (Windows 10 2004 and later) only while it is over the
        // recorded area. A window left out of captures is also missing from what remote access
        // shows (Área de Trabalho Remota, AnyDesk, RustDesk... all capture the screen): from
        // there no one could see the bar to stop the recording. Under the area, where it starts
        // when there is room, it is never in the video anyway; in a Remote Desktop session it
        // always shows.
        if let Some(h) = crate::winutil::thread_window(RECBAR_TITLE) {
            let over = crate::winutil::window_rect(h).map(|b| bar_over_area(b, r)).unwrap_or(true);
            let exclude = over && !crate::winutil::remote_session();
            if self.recbar_excluded != Some(exclude) {
                crate::trace!("recbar excluded={exclude}");
                if exclude {
                    crate::winutil::exclude_from_capture(h);
                } else {
                    crate::winutil::include_in_capture(h);
                }
                self.recbar_excluded = Some(exclude);
            }
        }
        if toggle_pause {
            if let Some(rec) = &mut self.recorder {
                let res = if rec.is_paused() { rec.resume() } else {
                    rec.pause();
                    Ok(())
                };
                if let Some(f) = &self.rec_frame {
                    f.set_color(if rec.is_paused() { crate::winutil::FRAME_PAUSED } else { crate::winutil::FRAME_RECORDING });
                }
                if let Err(e) = res {
                    self.toast(e);
                    self.stop_recording(ctx);
                    return;
                }
            }
        }
        if stop {
            self.stop_recording(ctx);
        }
    }

    // ------------------------------------------------------------------ gallery actions

    fn open_item(&mut self, path: &std::path::Path) {
        match gallery::kind_of(path) {
            // opened in the video editor in this frame's update (it needs the egui context)
            Some(ItemKind::Video) => self.open_video = Some(path.to_path_buf()),
            _ => {
                if self.gallery.demo {
                    return;
                }
                match Editor::open(path, self.font.clone()) {
                    Ok(e) => self.editor = Some(e),
                    Err(e) => self.toast(format!("Não foi possível abrir: {e}")),
                }
            }
        }
    }

    fn copy_item(&mut self, path: &std::path::Path) {
        if gallery::kind_of(path) == Some(ItemKind::Video) {
            self.toast("Vídeos não podem ser copiados como imagem.");
            return;
        }
        match image::open(path) {
            Ok(img) => match editor::copy_image(&img.to_rgba8()) {
                Ok(()) => self.toast("Imagem copiada"),
                Err(e) => self.toast(format!("Não foi possível copiar: {e}")),
            },
            Err(e) => self.toast(format!("Não foi possível abrir: {e}")),
        }
    }

    fn delete_item(&mut self, path: &std::path::Path) {
        let res = if self.settings.use_recycle_bin { trash::delete(path).map_err(|e| e.to_string()) } else { std::fs::remove_file(path).map_err(|e| e.to_string()) };
        match res {
            Ok(()) => {
                let thumb = gallery::thumb_path_for_video(path);
                let _ = std::fs::remove_file(thumb);
                self.gallery.invalidate();
                self.gallery.selected = None;
                self.toast(if self.settings.use_recycle_bin { "Movido para a Lixeira" } else { "Arquivo excluído" });
            }
            Err(e) => self.toast(format!("Não foi possível excluir: {e}")),
        }
    }

    fn request_delete(&mut self, path: PathBuf) {
        if self.gallery.demo {
            return;
        }
        if self.settings.confirm_delete {
            self.confirm_delete = Some(path);
        } else {
            self.delete_item(&path);
        }
    }

    fn import_dropped(&mut self, ctx: &Context) {
        let files = ctx.input(|i| i.raw.dropped_files.clone());
        let mut n = 0;
        for f in files {
            let Some(p) = f.path else { continue };
            if gallery::kind_of(&p).is_none() {
                continue;
            }
            let dest = self.settings.folder.join(p.file_name().unwrap_or_default());
            if dest != p && std::fs::copy(&p, &dest).is_ok() {
                n += 1;
            }
        }
        if n > 0 {
            self.gallery.invalidate();
            self.toast(format!("{n} arquivo(s) adicionado(s) à galeria"));
        }
    }

    // ------------------------------------------------------------------ views

    fn home(&mut self, ctx: &Context) {
        let pal = ui_kit::palette(self.settings.dark_mode);
        let mut action: Option<CaptureMode> = None;

        egui::TopBottomPanel::top("home-top")
            .frame(egui::Frame::new().fill(pal.panel).inner_margin(egui::Margin::symmetric(20, 12)).stroke(Stroke::new(1.0, pal.border)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(8), ACCENT);
                    ui_kit::draw_icon(ui.painter(), r.shrink(6.0), Icon::Region, Color32::WHITE);
                    ui.add_space(2.0);
                    ui.label(egui::RichText::new(TITLE).size(19.0).strong());
                    ui.label(egui::RichText::new("capturas de tela e gravações").size(13.0).color(pal.muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui_kit::icon_button(ui, Icon::Gear, "Configurações", self.show_settings, 34.0).clicked() {
                            self.show_settings = !self.show_settings;
                        }
                        if ui_kit::icon_button(ui, Icon::Folder, "Abrir a pasta das capturas", false, 34.0).clicked() {
                            let _ = std::fs::create_dir_all(&self.settings.folder);
                            gallery::open_with_system(&self.settings.folder);
                        }
                        if self.recorder.is_some()
                            && ui_kit::action_button(ui, Icon::Stop, "Parar gravação", true).clicked() {
                                self.stop_recording(ctx);
                            }
                    });
                });
            });

        egui::SidePanel::left("home-modes")
            .resizable(false)
            .exact_width(280.0)
            .frame(egui::Frame::new().fill(pal.panel).inner_margin(egui::Margin::symmetric(16, 16)).stroke(Stroke::new(1.0, pal.border)))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let w = ui.available_width();
                    let sec = |ui: &mut egui::Ui, t: &str| {
                        ui.label(egui::RichText::new(t).size(11.0).strong().color(pal.muted));
                    };
                    sec(ui, "CAPTURAR IMAGEM");
                    // the tile's hint: its global shortcut (when there is one), else a description
                    let keys = global_keys(&self.settings);
                    let key = |id: &str| keys.iter().find(|(i, _)| *i == id).map(|(_, k)| k.replace(" + ", "+"));
                    let hint = |id: &str, text: &str| match key(id) {
                        Some(k) if text.is_empty() => k,
                        Some(k) => format!("{k} ({text})"),
                        None if text.is_empty() => "sem atalho".to_string(),
                        None => text.to_string(),
                    };
                    let delay = format!("Espera {} s e seleciona", self.settings.delay_secs);
                    let tiles: [(Icon, &str, String, CaptureMode); 6] = [
                        (Icon::Region, "Área da tela", hint("capture_region", ""), CaptureMode::Region),
                        (Icon::Screen, "Tela inteira", hint("capture_full", ""), CaptureMode::FullScreen),
                        (Icon::Window, "Janela", hint("capture_window", "janela ativa"), CaptureMode::ActiveWindow),
                        (Icon::LastRegion, "Última área", hint("capture_last", ""), CaptureMode::LastRegion),
                        (Icon::Timer, "Com atraso", key("capture_delayed").unwrap_or(delay), CaptureMode::Delayed),
                        (Icon::Picker, "Conta-gotas", key("color_picker").unwrap_or_else(|| "Copia a cor de um ponto".into()), CaptureMode::Color),
                    ];
                    let video = hint("record_video", "");
                    let video_region = hint("record_video_region", "");
                    for (icon, title, hint, mode) in tiles {
                        if ui_kit::capture_tile(ui, icon, title, &hint, w).clicked() {
                            action = Some(mode);
                        }
                    }
                    if ui.add(egui::Button::new(egui::RichText::new("Todas as telas juntas").size(13.0)).frame(false)).clicked() {
                        action = Some(CaptureMode::AllScreens);
                    }
                    ui.add_space(10.0);
                    sec(ui, "GRAVAR VÍDEO");
                    if self.recorder.is_some() {
                        if ui_kit::capture_tile(ui, Icon::Stop, "Parar gravação", &video, w).clicked() {
                            action = Some(CaptureMode::Video);
                        }
                    } else {
                        if ui_kit::capture_tile(ui, Icon::Video, "Vídeo da tela", &video, w).clicked() {
                            action = Some(CaptureMode::Video);
                        }
                        if ui_kit::capture_tile(ui, Icon::Region, "Vídeo de uma área", &video_region, w).clicked() {
                            action = Some(CaptureMode::VideoRegion);
                        }
                    }
                    if self.ffmpeg.is_none() && ui.link(egui::RichText::new("Precisa do FFmpeg: baixar agora").size(12.0)).clicked() {
                        self.ffmpeg_prompt = true;
                    }
                });
            });

        // details bar for the selected capture
        let selected = self.gallery.selected.clone().and_then(|p| self.gallery.items.iter().find(|i| i.path == p).cloned());
        if let Some(item) = &selected {
            egui::TopBottomPanel::bottom("home-details")
                .frame(egui::Frame::new().fill(pal.panel).inner_margin(egui::Margin::symmetric(20, 10)).stroke(Stroke::new(1.0, pal.border)))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(egui::RichText::new(item.name()).strong());
                            let dims = item.dims.map(|(w, h)| format!("{w} × {h} px  ·  ")).unwrap_or_default();
                            ui.label(egui::RichText::new(format!("{dims}{}  ·  {}", gallery::human_bytes(item.bytes), gallery::human_age(item.modified))).size(12.0).color(pal.muted));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui_kit::icon_button(ui, Icon::Trash, "Excluir", false, 34.0).clicked() {
                                self.request_delete(item.path.clone());
                            }
                            if ui_kit::action_button(ui, Icon::Folder, "Mostrar na pasta", false).clicked() && !self.gallery.demo {
                                gallery::reveal_in_explorer(&item.path);
                            }
                            if item.kind == ItemKind::Image {
                                if ui_kit::action_button(ui, Icon::Copy, "Copiar", false).clicked() && !self.gallery.demo {
                                    let p = item.path.clone();
                                    self.copy_item(&p);
                                }
                                if ui_kit::action_button(ui, Icon::Edit, "Editar", true).clicked() {
                                    let p = item.path.clone();
                                    self.open_item(&p);
                                }
                            } else {
                                if ui_kit::action_button(ui, Icon::Play, "Reproduzir", false).clicked() && !self.gallery.demo {
                                    gallery::open_with_system(&item.path);
                                }
                                if ui_kit::action_button(ui, Icon::Edit, "Editar", true).clicked() {
                                    let p = item.path.clone();
                                    self.open_item(&p);
                                }
                            }
                        });
                    });
                });
        }

        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal.bg).inner_margin(egui::Margin::symmetric(24, 18))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Capturas recentes").size(18.0).strong());
                ui.label(egui::RichText::new(format!("{}", self.gallery.items.len())).size(13.0).color(pal.muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let folder = if self.gallery.demo { "Imagens\\Capturo".to_string() } else { self.settings.folder.display().to_string() };
                    ui.label(egui::RichText::new(folder).size(12.0).color(pal.muted));
                });
            });
            ui.add_space(8.0);
            if self.gallery.items.is_empty() {
                empty_state(ui, &pal, &self.settings);
                return;
            }
            let items = self.gallery.items.clone();
            for it in items.iter().take(400) {
                self.gallery.request_thumb(ctx, it);
            }
            let card_w = 196.0;
            let card_h = 172.0;
            let gap = 14.0;
            let cols = (((ui.available_width() + gap) / (card_w + gap)).floor() as usize).max(1);
            let mut open: Option<PathBuf> = None;
            let mut menu_action: Option<(u8, PathBuf)> = None;
            let mut drag_out: Option<PathBuf> = None;
            let mut scroll = egui::ScrollArea::vertical().id_salt("gallery").auto_shrink([false, false]);
            // back from an editor: where it was, not the top
            if std::mem::take(&mut self.in_editor) {
                scroll = scroll.vertical_scroll_offset(self.gallery_scroll);
            }
            let out = scroll.show(ui, |ui| {
                for row in items.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for it in row {
                            let (rect, resp) = ui.allocate_exact_size(vec2(card_w, card_h), Sense::click_and_drag());
                            let sel = self.gallery.selected.as_ref() == Some(&it.path);
                            let hovered = resp.hovered();
                            let p = ui.painter();
                            p.rect(rect, CornerRadius::same(12), pal.card, Stroke::new(if sel { 2.0 } else { 1.0 }, if sel { ACCENT } else if hovered { ACCENT.gamma_multiply(0.5) } else { pal.border }), StrokeKind::Inside);
                            let thumb_area = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(card_w - 16.0, 122.0));
                            p.rect_filled(thumb_area, CornerRadius::same(8), pal.canvas);
                            if let Some(t) = self.gallery.thumbs.get(&it.path) {
                                let s = t.size_vec2();
                                let k = (thumb_area.width() / s.x).min(thumb_area.height() / s.y);
                                let r = Rect::from_center_size(thumb_area.center(), s * k);
                                p.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                            } else if it.kind == ItemKind::Video {
                                ui_kit::draw_icon(p, Rect::from_center_size(thumb_area.center(), vec2(34.0, 34.0)), Icon::Video, pal.muted);
                            }
                            if it.kind == ItemKind::Video {
                                let c = thumb_area.center();
                                p.circle_filled(c, 18.0, Color32::from_black_alpha(150));
                                ui_kit::draw_icon(p, Rect::from_center_size(c + vec2(2.0, 0.0), vec2(16.0, 16.0)), Icon::Play, Color32::WHITE);
                            }
                            let name = it.name();
                            let short = if name.chars().count() > 24 { format!("{}…", name.chars().take(23).collect::<String>()) } else { name };
                            p.text(pos2(rect.min.x + 12.0, thumb_area.max.y + 14.0), Align2::LEFT_CENTER, short, egui::FontId::proportional(13.0), pal.text);
                            let sub = if it.kind == ItemKind::Video { format!("Vídeo · {}", gallery::human_age(it.modified)) } else { gallery::human_age(it.modified) };
                            p.text(pos2(rect.min.x + 12.0, thumb_area.max.y + 31.0), Align2::LEFT_CENTER, sub, egui::FontId::proportional(11.5), pal.muted);
                            if resp.clicked() {
                                self.gallery.selected = Some(it.path.clone());
                            }
                            if resp.double_clicked() {
                                open = Some(it.path.clone());
                            }
                            // dragged past egui's threshold: hand the file to the system's drag
                            if resp.drag_started_by(egui::PointerButton::Primary) {
                                self.gallery.selected = Some(it.path.clone());
                                drag_out = Some(it.path.clone());
                            }
                            resp.context_menu(|ui| {
                                if it.kind == ItemKind::Image {
                                    if ui.button("Editar").clicked() {
                                        menu_action = Some((0, it.path.clone()));
                                        ui.close();
                                    }
                                    if ui.button("Copiar imagem").clicked() {
                                        menu_action = Some((1, it.path.clone()));
                                        ui.close();
                                    }
                                } else if ui.button("Reproduzir").clicked() {
                                    menu_action = Some((0, it.path.clone()));
                                    ui.close();
                                }
                                if ui.button("Mostrar na pasta").clicked() {
                                    menu_action = Some((2, it.path.clone()));
                                    ui.close();
                                }
                                if ui.button(egui::RichText::new("Excluir").color(DANGER)).clicked() {
                                    menu_action = Some((3, it.path.clone()));
                                    ui.close();
                                }
                            });
                        }
                    });
                    ui.add_space(gap - 8.0);
                }
            });
            self.gallery_scroll = out.state.offset.y;
            if let Some(p) = open {
                self.open_item(&p);
            }
            if let Some(p) = drag_out {
                // the card under the cursor: made once, from Windows' thumbnail cache
                let ppp = ctx.pixels_per_point();
                let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                let card = crate::winutil::shell_thumbnail(&p, (220.0 * ppp) as u32, (150.0 * ppp) as u32).and_then(|t| crate::render::drag_card(&t, &name, &self.font, self.settings.dark_mode, ppp));
                // the cursor on the middle of the picture
                let hot = card.as_ref().map(|c| (c.width() as i32 / 2, (c.height() as f32 * 0.42) as i32)).unwrap_or((0, 0));
                if !self.gallery.demo && self.main_hwnd != 0 && crate::winutil::drag_file_out(self.main_hwnd, &p, card.as_ref().map(|c| (c, hot))) {
                    // dropped in a folder of the same disk, Explorer may have made a copy here
                    self.gallery.invalidate();
                }
            }
            if let Some((a, p)) = menu_action {
                if self.gallery.demo {
                    return;
                }
                match a {
                    0 => self.open_item(&p),
                    1 => self.copy_item(&p),
                    2 => gallery::reveal_in_explorer(&p),
                    _ => self.request_delete(p),
                }
            }
        });

        if let Some(m) = action {
            self.start_capture(ctx, m);
        }
    }

    fn settings_window(&mut self, ctx: &Context) {
        if !self.show_settings {
            return;
        }
        let pal = ui_kit::palette(self.settings.dark_mode);
        let mut open = true;
        let mut changed = false;
        let mut retry_hotkeys = false;
        // a global shortcut (or the on/off switch) changed: register them again
        let mut keys_changed = false;
        let mut open_import = false;
        let mut autostart: Option<bool> = None;
        let mut check_update = false;
        let mut install_update = false;
        let mut open_ffmpeg = false;
        let mut ffmpeg_changed = false;
        Self::modal_backdrop(ctx, "settings");
        let win_id = egui::Id::new("settings_window");
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && self.confirm_delete.is_none() {
            open = false;
        }
        egui::Window::new(egui::RichText::new("Configurações").size(16.0).strong())
            .id(win_id)
            .order(egui::Order::Foreground)
            .frame(egui::Frame::window(&ctx.style()).stroke(Stroke::new(1.5, ACCENT)))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(460.0)
            // starts centered, and can be dragged by its title bar
            .pivot(Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .constrain(true)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                    let s = &mut self.settings;
                    heading(ui, &pal, "Arquivos");
                    ui.horizontal(|ui| {
                        ui.label("Pasta:");
                        ui.label(egui::RichText::new(s.folder.display().to_string()).color(pal.muted));
                    });
                    if ui.button("Escolher outra pasta…").clicked() {
                        if let Some(dir) = rfd::FileDialog::new().set_directory(&s.folder).pick_folder() {
                            s.folder = dir;
                            changed = true;
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.label("Formato:");
                        changed |= ui.selectable_value(&mut s.file_ext, "png".to_string(), "PNG").changed();
                        changed |= ui.selectable_value(&mut s.file_ext, "jpg".to_string(), "JPEG").changed();
                    });
                    if s.file_ext == "jpg" {
                        changed |= ui.add(egui::Slider::new(&mut s.jpeg_quality, 40..=100).text("qualidade JPEG")).changed();
                    }
                    ui.horizontal(|ui| {
                        ui.label("Nome do arquivo:");
                        changed |= ui.selectable_value(&mut s.filename_type, FilenameType::Date, "Data e hora").changed();
                        changed |= ui.selectable_value(&mut s.filename_type, FilenameType::Number, "Numerado").changed();
                    });
                    if s.filename_type == FilenameType::Number {
                        ui.horizontal(|ui| {
                            ui.label("Modelo:");
                            changed |= ui.text_edit_singleline(&mut s.filename_pattern).changed();
                        });
                        ui.label(egui::RichText::new("{num} vira 001, 002, …").size(12.0).color(pal.muted));
                    }

                    heading(ui, &pal, "Depois de capturar");
                    ui.horizontal(|ui| {
                        changed |= ui.selectable_value(&mut s.after_capture, AfterCapture::Gallery, "Mostrar na galeria").changed();
                        changed |= ui.selectable_value(&mut s.after_capture, AfterCapture::Editor, "Abrir no editor").changed();
                        changed |= ui.selectable_value(&mut s.after_capture, AfterCapture::Nothing, "Nada").changed();
                    });
                    changed |= ui.checkbox(&mut s.copy_to_clipboard, "Copiar a imagem para a área de transferência").changed();

                    heading(ui, &pal, "Seleção de área");
                    changed |= ui.checkbox(&mut s.magnifier, "Mostrar a lupa").changed();
                    changed |= ui.checkbox(&mut s.magnifier_grid, "Grade de pixels na lupa").changed();
                    changed |= ui.add(egui::Slider::new(&mut s.delay_secs, 1..=30).text("segundos de atraso")).changed();

                    heading(ui, &pal, "Vídeo");
                    ui.horizontal(|ui| {
                        ui.label("Depois de gravar:");
                        changed |= ui.selectable_value(&mut s.after_video, AfterVideo::Save, "Salvar direto").changed();
                        changed |= ui.selectable_value(&mut s.after_video, AfterVideo::Editor, "Abrir o editor de vídeo").changed();
                    });
                    changed |= ui.add(egui::Slider::new(&mut s.video_fps, 5..=60).text("quadros por segundo")).changed();
                    changed |= ui.checkbox(&mut s.video_mouse, "Gravar o cursor do mouse").changed();
                    match &self.ffmpeg {
                        Some(p) => {
                            ui.label(egui::RichText::new(format!("FFmpeg: {}", p.display())).size(12.0).color(pal.muted));
                        }
                        None => {
                            ui.label(egui::RichText::new("FFmpeg não encontrado — a gravação de vídeo precisa dele.").size(12.0).color(DANGER));
                            if ui_kit::action_button(ui, Icon::Save, "Baixar ou escolher o FFmpeg…", true).clicked() {
                                open_ffmpeg = true;
                            }
                        }
                    }
                    if self.ffmpeg.is_some() && ui.button("Escolher outro ffmpeg.exe…").clicked() {
                        if let Some(f) = rfd::FileDialog::new().add_filter("ffmpeg", &["exe"]).pick_file() {
                            s.ffmpeg_path = f.display().to_string();
                            changed = true;
                            ffmpeg_changed = true;
                        }
                    }

                    heading(ui, &pal, "Atalhos de teclado");
                    if let Some(err) = &self.hotkey_error {
                        ui.label(egui::RichText::new(format!("Atalhos indisponíveis: {err}")).color(DANGER).size(12.0));
                    }
                    ui.label(
                        egui::RichText::new("Ligue Ctrl, Shift, Alt ou Win e escolha a tecla. Os globais funcionam em qualquer programa, mesmo com o Capturo na bandeja.")
                            .size(12.0)
                            .color(pal.muted),
                    );
                    for group in Group::ALL {
                        let global = group == Group::Global;
                        egui::CollapsingHeader::new(group.title()).id_salt(("hk-group", group.title())).default_open(global).show(ui, |ui| {
                            egui::Grid::new(("hk", group.title())).num_columns(3).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                                for a in shortcuts::ACTIONS.iter().filter(|a| a.group == group) {
                                    ui.label(a.label);
                                    let before = shortcuts::combo(&s.shortcuts, a.id);
                                    let mut c = before;
                                    ui.horizontal(|ui| combo_editor(ui, &mut c, global, a.id));
                                    if c != before {
                                        shortcuts::set(&mut s.shortcuts, a.id, c);
                                        changed = true;
                                        keys_changed |= global;
                                    }
                                    let green = Color32::from_rgb(34, 150, 80);
                                    let (text, color) = if let Some(other) = shortcuts::conflict(&s.shortcuts, a.id) {
                                        (format!("igual a \u{201c}{}\u{201d}", other.label), DANGER)
                                    } else if !c.is_set() {
                                        ("sem atalho".to_string(), pal.muted)
                                    } else if !global {
                                        (String::new(), pal.muted)
                                    } else {
                                        match &self.hotkeys {
                                            Some(h) if h.failed(a.id) => ("em uso por outro programa".to_string(), DANGER),
                                            Some(_) => ("ativo".to_string(), green),
                                            None => ("desligado".to_string(), pal.muted),
                                        }
                                    };
                                    ui.label(egui::RichText::new(text).size(12.0).color(color));
                                    ui.end_row();
                                }
                            });
                        });
                    }
                    let any_failed = self.hotkeys.as_ref().map(|h| h.bindings.iter().any(|b| !b.ok)).unwrap_or(false);
                    if any_failed {
                        ui.label(egui::RichText::new("Se o Screenpresso estiver aberto, ele fica com as teclas Print Screen. Feche-o (inclusive na bandeja) e clique abaixo.").size(12.0).color(pal.muted));
                        if ui.button("Tentar ativar os atalhos de novo").clicked() {
                            retry_hotkeys = true;
                        }
                    }
                    if !s.shortcuts.is_empty() && ui.button("Voltar aos atalhos padrão").clicked() {
                        s.shortcuts.clear();
                        changed = true;
                        keys_changed = true;
                    }
                    if ui.checkbox(&mut s.hotkeys_enabled, "Usar atalhos globais").changed() {
                        changed = true;
                        keys_changed = true;
                    }

                    heading(ui, &pal, "Bandeja do Windows");
                    changed |= ui.checkbox(&mut s.close_to_tray, "Ao fechar a janela, continuar rodando na bandeja (perto do relógio)").changed();
                    if ui.checkbox(&mut s.start_with_windows, "Iniciar com o Windows (já na bandeja)").changed() {
                        changed = true;
                        autostart = Some(s.start_with_windows);
                    }

                    heading(ui, &pal, "Screenpresso");
                    ui.label(egui::RichText::new("Traga as capturas e vídeos do Screenpresso para o Capturo, para poder desinstalá-lo.").size(12.5).color(pal.muted));
                    if ui_kit::action_button(ui, Icon::Folder, "Importar do Screenpresso…", false).clicked() {
                        open_import = true;
                    }

                    heading(ui, &pal, "Geral");
                    changed |= ui.checkbox(&mut s.confirm_delete, "Confirmar antes de excluir").changed();
                    changed |= ui.checkbox(&mut s.use_recycle_bin, "Mandar para a Lixeira ao excluir").changed();
                    ui.horizontal(|ui| {
                        ui.label("Tema:");
                        changed |= ui.selectable_value(&mut s.theme, Theme::Light, "Claro").changed();
                        changed |= ui.selectable_value(&mut s.theme, Theme::Dark, "Escuro").changed();
                        changed |= ui.selectable_value(&mut s.theme, Theme::System, "Seguir o Windows").changed();
                    });
                    if changed {
                        s.dark_mode = s.theme.is_dark();
                    }

                    heading(ui, &pal, "Atualizações");
                    ui.label(egui::RichText::new(format!("Versão instalada: {}", updater::CURRENT)).size(12.5).color(pal.muted));
                    if ui.checkbox(&mut s.auto_update, "Atualizar automaticamente (novas versões do GitHub)").changed() {
                        changed = true;
                        updater::set_auto(s.auto_update);
                    }
                    let status = updater::status();
                    let (text, color) = match &status {
                        updater::Status::Idle => (String::new(), pal.muted),
                        updater::Status::NotInstalled => ("Este Capturo não foi instalado pelo instalador, então não se atualiza.".into(), pal.muted),
                        updater::Status::Checking => ("Procurando…".into(), pal.muted),
                        updater::Status::UpToDate => ("Você já tem a versão mais nova.".into(), Color32::from_rgb(34, 150, 80)),
                        updater::Status::Downloading(v) => (format!("Baixando a versão {v}…"), pal.muted),
                        updater::Status::Ready(v) => (format!("Versão {v} pronta para instalar."), ACCENT),
                        updater::Status::Failed(e) => (format!("Não deu para atualizar: {e}"), DANGER),
                    };
                    if !text.is_empty() {
                        ui.label(egui::RichText::new(text).size(12.0).color(color));
                    }
                    let working = matches!(status, updater::Status::Checking | updater::Status::Downloading(_));
                    ui.horizontal(|ui| {
                        if !matches!(status, updater::Status::NotInstalled)
                            && ui.add_enabled(!working, egui::Button::new("Procurar atualização agora")).clicked()
                        {
                            check_update = true;
                        }
                        if matches!(status, updater::Status::Ready(_)) && ui.button("Instalar e reiniciar o Capturo").clicked() {
                            install_update = true;
                        }
                    });
                    if working {
                        ui.ctx().request_repaint_after(Duration::from_millis(400));
                    }
                });
            });
        if open_ffmpeg {
            self.ffmpeg_prompt = true;
        }
        if ffmpeg_changed {
            self.set_ffmpeg(video::find_ffmpeg(&self.settings.ffmpeg_path));
        }
        if check_update {
            updater::check_now();
            ctx.request_repaint_after(Duration::from_millis(400));
        }
        if install_update {
            if self.recorder.is_some() {
                self.stop_recording(ctx);
            }
            // a recording still being put together would be lost by the exit below
            self.wait_finishing();
            if updater::install(true, false) {
                self.settings.save();
                tray::remove();
                std::process::exit(0);
            }
            self.toast("Não foi possível iniciar o instalador.");
        }
        if let Some(on) = autostart {
            tray::set_autostart(on);
        }
        if open_import {
            self.import_ui = Some(ImportUi::new());
        }
        if retry_hotkeys || keys_changed {
            self.hotkeys = None; // drop the old manager first
            self.hotkey_error = None;
            tray::set_menu_keys(menu_keys(&self.settings));
            if self.settings.hotkeys_enabled && self.shot.is_none() {
                match Hotkeys::register(ctx, &self.settings.shortcuts) {
                    Ok(h) => {
                        let ok = h.bindings.iter().filter(|b| b.ok).count();
                        let total = h.bindings.len();
                        self.hotkeys = Some(h);
                        if retry_hotkeys || ok < total {
                            self.toast(format!("{ok} de {total} atalhos ativos"));
                        }
                    }
                    Err(e) => self.hotkey_error = Some(e),
                }
            }
        }
        ctx.move_to_top(egui::LayerId::new(egui::Order::Foreground, win_id));
        if changed && self.shot.is_none() {
            self.settings.save();
            self.gallery.invalidate();
        }
        self.show_settings = open;
    }

    fn import_window(&mut self, ctx: &Context) {
        let Some(mut st) = self.import_ui.take() else { return };
        let pal = ui_kit::palette(self.settings.dark_mode);
        let mut open = true;
        let mut start = false;
        let mut pick = false;
        let capturo_folder = self.settings.folder.clone();
        egui::Window::new("Importar do Screenpresso")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(500.0)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_width(480.0);
                if let Some(p) = &st.progress {
                    let total = p.total.load(Ordering::SeqCst).max(1);
                    let done = p.done.load(Ordering::SeqCst);
                    if p.finished.load(Ordering::SeqCst) {
                        let errs = p.errors.lock().unwrap();
                        let mut msg = format!(
                            "Pronto: {} arquivo(s) copiado(s) ({}), {} já estavam lá.",
                            p.copied.load(Ordering::SeqCst),
                            gallery::human_bytes(p.bytes.load(Ordering::SeqCst)),
                            p.skipped.load(Ordering::SeqCst)
                        );
                        if !errs.is_empty() {
                            msg.push_str(&format!(" {} não puderam ser copiados (ex.: {}).", errs.len(), errs[0]));
                        }
                        st.done = Some(msg);
                    } else {
                        ui.label(format!("Copiando {done} de {total}…"));
                        ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage());
                        return;
                    }
                }
                if let Some(msg) = &st.done {
                    ui.label(egui::RichText::new(msg).strong());
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new("Agora você já pode desinstalar o Screenpresso. Feche-o antes (inclusive o ícone na bandeja) para que as teclas Print Screen fiquem com o Capturo.").color(pal.muted));
                    return;
                }
                let Some(found) = &st.found else {
                    ui.label("Não encontrei a pasta de capturas do Screenpresso neste computador.");
                    if ui.button("Escolher a pasta das capturas…").clicked() {
                        pick = true;
                    }
                    return;
                };
                ui.label(egui::RichText::new("Pasta de capturas do Screenpresso").size(12.0).color(pal.muted));
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(found.folder.display().to_string()).strong());
                    if ui.small_button("Outra…").clicked() {
                        pick = true;
                    }
                });
                ui.label(format!("{} imagens e {} vídeos  ·  {}", found.images, found.videos, gallery::human_bytes(found.bytes)));
                ui.add_space(8.0);
                ui.radio_value(&mut st.mode, ImportMode::UseFolder, "Usar essa mesma pasta no Capturo (nada é copiado, nada ocupa espaço a mais)");
                let free = import::free_space(&capturo_folder);
                let copy_label = format!(
                    "Copiar tudo para a pasta do Capturo ({}{})",
                    capturo_folder.display(),
                    free.map(|f| format!(", {} livres", gallery::human_bytes(f))).unwrap_or_default()
                );
                ui.radio_value(&mut st.mode, ImportMode::Copy, copy_label);
                let no_room = st.mode == ImportMode::Copy && free.map(|f| f < found.bytes + 200 * 1024 * 1024).unwrap_or(false);
                if no_room {
                    ui.label(egui::RichText::new("Não há espaço suficiente nesse disco. Use a mesma pasta, ou escolha outra pasta do Capturo nas Configurações.").color(DANGER).size(12.0));
                }
                ui.add_space(4.0);
                if found.settings_file.is_some() {
                    ui.checkbox(&mut st.with_settings, "Trazer também a última área capturada e a opção de gravar o cursor");
                }
                ui.label(egui::RichText::new("Os arquivos .presso (versões editáveis do Screenpresso) não são usados; as imagens em si vêm todas.").size(12.0).color(pal.muted));
                ui.add_space(8.0);
                ui.add_enabled_ui(!no_room && !found.files.is_empty(), |ui| {
                    if ui_kit::action_button(ui, Icon::Save, "Importar", true).clicked() {
                        start = true;
                    }
                });
            });
        if pick {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                st.found = Some(import::scan_picked(dir));
            }
        }
        if start {
            if let Some(found) = &st.found {
                if st.with_settings {
                    import::apply_settings(found, &mut self.settings);
                }
                match st.mode {
                    ImportMode::UseFolder => {
                        self.settings.folder = found.folder.clone();
                        st.done = Some(format!("Pronto: o Capturo agora usa a pasta {} ({} imagens e {} vídeos).", found.folder.display(), found.images, found.videos));
                    }
                    ImportMode::Copy => {
                        st.progress = Some(import::copy_all(found.files.clone(), self.settings.folder.clone(), ctx.clone()));
                    }
                }
                self.settings.save();
                self.gallery.invalidate();
            }
        }
        if st.progress.as_ref().map(|p| p.finished.load(Ordering::SeqCst)).unwrap_or(false) {
            self.gallery.invalidate();
        }
        // stays open while copying, even if closed with the X
        let copying = st.progress.as_ref().map(|p| !p.finished.load(Ordering::SeqCst)).unwrap_or(false);
        if open || copying {
            self.import_ui = Some(st);
        }
    }

    fn modals(&mut self, ctx: &Context) {
        if self.ffmpeg_prompt {
            let mut open = true;
            let mut found = false;
            egui::Window::new("Gravar vídeo precisa do FFmpeg")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(440.0)
                .anchor(Align2::CENTER_CENTER, Vec2Zero::zero())
                .show(ctx, |ui| {
                    ui.label("O FFmpeg é o programa que grava a tela em vídeo. Ele não foi encontrado neste computador.");
                    ui.add_space(8.0);
                    found = self.ffmpeg_missing_ui(ui);
                });
            if found || self.ffmpeg.is_some() || (!open && !crate::ffmpeg_get::busy()) {
                self.ffmpeg_prompt = false;
            }
        }
        if let Some(list) = self.window_picker.clone() {
            let pal = ui_kit::palette(self.settings.dark_mode);
            let mut open = true;
            let mut chosen = None;
            egui::Window::new("Capturar uma janela")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(440.0)
                .anchor(Align2::CENTER_CENTER, Vec2Zero::zero())
                .show(ctx, |ui| {
                    if list.is_empty() {
                        ui.label("Nenhuma janela aberta foi encontrada.");
                    }
                    egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                        for w in &list {
                            let text = format!("{}   ", w.title);
                            let resp = ui.add_sized(vec2(ui.available_width(), 40.0), egui::Button::new(egui::RichText::new(text)).wrap_mode(egui::TextWrapMode::Truncate));
                            if resp.clicked() {
                                chosen = Some(w.id);
                            }
                            ui.label(egui::RichText::new(format!("{}  ·  {} × {}", w.app, w.rect.w, w.rect.h)).size(11.5).color(pal.muted));
                        }
                    });
                });
            if let Some(id) = chosen {
                self.window_picker = None;
                self.start_capture(ctx, CaptureMode::Window(id));
            } else if !open {
                self.window_picker = None;
            }
        }
        if let Some(path) = self.confirm_delete.clone() {
            let pal = ui_kit::palette(self.settings.dark_mode);
            let screen = ctx.screen_rect();
            // the rest of the window goes dark and stops taking clicks, so the question stands out
            Self::modal_backdrop(ctx, "confirm_delete");
            let win_id = egui::Id::new("confirm_delete");
            let mut decision = ctx.input(|i| {
                if i.key_pressed(egui::Key::Enter) {
                    Some(true)
                } else if i.key_pressed(egui::Key::Escape) {
                    Some(false)
                } else {
                    None
                }
            });
            let mut open = true;
            egui::Window::new(egui::RichText::new("Excluir captura?").size(16.0).strong())
                .id(win_id)
                .order(egui::Order::Foreground)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                // starts centered; can be dragged by its title bar
                .pivot(Align2::CENTER_CENTER)
                .default_pos(screen.center())
                .constrain(true)
                .frame(egui::Frame::window(&ctx.style()).stroke(Stroke::new(1.5, DANGER)).inner_margin(egui::Margin::same(16)))
                .show(ctx, |ui| {
                    ui.set_width(340.0);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(96.0, 72.0), Sense::hover());
                        ui.painter().rect_filled(r, CornerRadius::same(8), pal.canvas);
                        if let Some(t) = self.gallery.thumbs.get(&path) {
                            let sz = t.size_vec2();
                            let k = (r.width() / sz.x).min(r.height() / sz.y);
                            ui.painter().image(t.id(), Rect::from_center_size(r.center(), sz * k), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        } else {
                            ui_kit::draw_icon(ui.painter(), Rect::from_center_size(r.center(), vec2(28.0, 28.0)), Icon::Trash, pal.muted);
                        }
                        ui.vertical(|ui| {
                            ui.add(egui::Label::new(egui::RichText::new(path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()).strong()).wrap());
                            ui.add_space(4.0);
                            let where_to = if self.settings.use_recycle_bin { "Vai para a Lixeira." } else { "Será apagada de vez (a Lixeira está desligada nas Configurações)." };
                            ui.add(egui::Label::new(egui::RichText::new(where_to).size(12.0).color(pal.muted)).wrap());
                        });
                    });
                    ui.add_space(12.0);
                    // a row as tall as the buttons, right-aligned (not the rest of the window)
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let del = ui.add(egui::Button::new(egui::RichText::new("  Excluir  ").color(Color32::WHITE).strong()).fill(DANGER).min_size(vec2(0.0, 30.0)));
                        if del.clicked() {
                            decision = Some(true);
                        }
                        if ui.add(egui::Button::new("  Cancelar  ").min_size(vec2(0.0, 30.0))).clicked() {
                            decision = Some(false);
                        }
                    });
                    ui.label(egui::RichText::new("Enter exclui · Esc cancela").size(11.0).color(pal.muted));
                });
            // above the dark backdrop even after a click on it
            ctx.move_to_top(egui::LayerId::new(egui::Order::Foreground, win_id));
            if !open {
                decision = Some(false);
            }
            match decision {
                Some(true) => {
                    self.confirm_delete = None;
                    self.delete_item(&path);
                }
                Some(false) => self.confirm_delete = None,
                None => {}
            }
        }
    }

    fn draw_toasts(&mut self, ctx: &Context) {
        self.toasts.retain(|(_, t)| t.elapsed().as_secs_f32() < 3.2);
        if self.toasts.is_empty() {
            return;
        }
        let screen = ctx.screen_rect();
        let mut y = screen.max.y - 74.0;
        for (i, (msg, _)) in self.toasts.iter().enumerate().rev() {
            egui::Area::new(egui::Id::new(("toast", i)))
                .fixed_pos(pos2(screen.center().x, y))
                .pivot(Align2::CENTER_BOTTOM)
                .order(egui::Order::Tooltip)
                .interactable(false)
                .show(ctx, |ui| {
                    egui::Frame::new().fill(Color32::from_rgb(32, 35, 42)).corner_radius(CornerRadius::same(10)).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
                        ui.label(egui::RichText::new(msg).color(Color32::WHITE));
                    });
                });
            y -= 48.0;
        }
        ctx.request_repaint_after(Duration::from_millis(200));
    }

    fn handle_screenshot(&mut self, ctx: &Context) {
        let Some(st) = &mut self.shot else { return };
        st.frames += 1;
        ctx.request_repaint();
        if st.frames >= 120 && !st.requested {
            st.requested = true;
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
        }
        let shot = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = shot {
            let [w, h] = img.size;
            let mut buf = Vec::with_capacity(w * h * 4);
            for p in &img.pixels {
                buf.extend_from_slice(&p.to_srgba_unmultiplied());
            }
            if let Some(out) = RgbaImage::from_raw(w as u32, h as u32, buf) {
                if let Some(dir) = st.path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Err(e) = out.save(&st.path) {
                    eprintln!("screenshot: {e}");
                }
            }
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if st.frames > 600 {
            eprintln!("screenshot: no image after 600 frames");
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

/// A made-up "window" picture for the demo editor.
fn demo_picture() -> RgbaImage {
    let (w, h) = (1100u32, 640u32);
    RgbaImage::from_fn(w, h, |x, y| {
        let t = x as f32 / w as f32;
        let mut c = [(235.0 - 30.0 * t) as u8, (240.0 - 10.0 * t) as u8, 250, 255];
        if y < 44 {
            c = [250, 250, 252, 255];
        }
        let card = |x0: u32, y0: u32, x1: u32, y1: u32| x >= x0 && x < x1 && y >= y0 && y < y1;
        if card(60, 90, 520, 560) || card(580, 90, 1040, 300) || card(580, 340, 1040, 560) {
            c = [255, 255, 255, 255];
        }
        for (i, len) in [380u32, 300, 340, 220, 360, 260].iter().enumerate() {
            let yy = 130 + i as u32 * 34;
            if card(90, yy, 90 + len, yy + 12) {
                c = [200, 206, 216, 255];
            }
        }
        if card(90, 470, 260, 520) {
            c = [47, 111, 235, 255];
        }
        if card(610, 130, 1000, 145) || card(610, 170, 900, 185) || card(610, 380, 980, 395) || card(610, 420, 860, 435) {
            c = [214, 219, 228, 255];
        }
        image::Rgba(c)
    })
}

struct Vec2Zero;
impl Vec2Zero {
    fn zero() -> egui::Vec2 {
        egui::Vec2::ZERO
    }
}

fn heading(ui: &mut egui::Ui, pal: &ui_kit::Palette, t: &str) {
    ui.add_space(10.0);
    ui.label(egui::RichText::new(t).size(15.0).strong());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, pal.border);
}

fn empty_state(ui: &mut egui::Ui, pal: &ui_kit::Palette, settings: &Settings) {
    ui.add_space(60.0);
    ui.vertical_centered(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::hover());
        ui.painter().rect_filled(r, CornerRadius::same(22), ACCENT.gamma_multiply(0.12));
        ui_kit::draw_icon(ui.painter(), r.shrink(22.0), Icon::Region, ACCENT);
        ui.add_space(12.0);
        ui.label(egui::RichText::new("Nenhuma captura ainda").size(18.0).strong());
        let text = match global_keys(settings).into_iter().find(|(id, _)| *id == "capture_region") {
            Some((_, k)) => format!("Pressione {k} em qualquer lugar, ou escolha um modo à esquerda."),
            None => "Escolha um modo de captura à esquerda.".to_string(),
        };
        ui.label(egui::RichText::new(text).color(pal.muted));
        ui.label(egui::RichText::new("Você também pode arrastar imagens para cá.").color(pal.muted));
    });
}

fn show_countdown(ctx: &Context, secs: u32) {
    let ppp = ctx.native_pixels_per_point().unwrap_or(1.0);
    let _ = ppp;
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("capturo-countdown"),
        egui::ViewportBuilder::default()
            .with_title("Capturo — contagem")
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false)
            .with_transparent(true)
            .with_position(pos2(40.0, 40.0))
            .with_inner_size(vec2(120.0, 120.0)),
        |ctx, _| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                let r = ui.max_rect();
                ui.painter().circle_filled(r.center(), 54.0, Color32::from_rgba_unmultiplied(28, 30, 36, 230));
                ui.painter().circle_stroke(r.center(), 54.0, Stroke::new(3.0, ACCENT));
                ui.painter().text(r.center(), Align2::CENTER_CENTER, secs.to_string(), egui::FontId::proportional(50.0), Color32::WHITE);
            });
        },
    );
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        crate::trace!("frame hidden={} overlay={}", tray::is_hidden(), self.overlay.is_some());
        // "Seguir o Windows" re-reads Windows' choice every couple of seconds
        if self.theme_checked.elapsed() > Duration::from_secs(2) || self.applied_dark.is_none() {
            self.theme_checked = Instant::now();
            self.settings.dark_mode = self.settings.theme.is_dark();
            if self.settings.theme == Theme::System {
                ctx.request_repaint_after(Duration::from_secs(2));
            }
        }
        if self.applied_dark != Some(self.settings.dark_mode) {
            ui_kit::apply_theme(ctx, self.settings.dark_mode);
            self.applied_dark = Some(self.settings.dark_mode);
        }
        self.handle_screenshot(ctx);

        if self.hide_after_frames > 0 {
            self.hide_after_frames -= 1;
            tray::hide_main();
            if self.hide_after_frames > 0 {
                ctx.request_repaint();
            }
        }
        if self.to_tray_after_frames > 0 {
            self.to_tray_after_frames -= 1;
            if self.to_tray_after_frames == 0 {
                tray::hide_main();
            } else {
                ctx.request_repaint();
            }
        }

        // brought out of the tray, off screen, by a hotkey or the tray menu: remember where
        // the window belongs so it comes back there (or goes back to the tray) afterwards
        if tray::take_woke_offscreen() {
            self.from_tray = true;
            let ppp = ctx.native_pixels_per_point().unwrap_or(1.0);
            self.saved_pos = Some(tray::home().map(|(x, y)| pos2(x as f32 / ppp, y as f32 / ppp)).unwrap_or(pos2(120.0, 80.0)));
        }

        // closing the window keeps Capturo in the tray, like the original
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            if self.tray_rx.is_some() && self.settings.close_to_tray {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                tray::hide_main();
                if !self.settings.tray_hint_shown {
                    self.settings.tray_hint_shown = true;
                    self.settings.save();
                    tray::balloon("O Capturo continua aberto", "Ele fica aqui na bandeja e os atalhos de teclado continuam funcionando. Para sair, clique com o botão direito no ícone > Sair.");
                }
            } else {
                if self.recorder.is_some() {
                    self.stop_recording(ctx);
                }
                self.wait_finishing();
                if self.settings.auto_update {
                    updater::install(false, false);
                }
                tray::remove();
            }
        }

        // an update is installed only while nothing the person is doing would be cut short
        let busy = self.editor.is_some()
            || self.video_editor.is_some()
            || self.recorder.is_some()
            || !self.finishing.is_empty()
            || self.overlay.is_some()
            || !matches!(self.flow, Flow::Idle)
            || self.import_ui.as_ref().map(|i| i.progress.is_some() && i.done.is_none()).unwrap_or(false);
        updater::set_busy(busy);
        // FFmpeg downloaded in the app: ready to record
        if let crate::ffmpeg_get::State::Done(p) = crate::ffmpeg_get::state() {
            if self.ffmpeg.as_ref() != Some(&p) {
                self.set_ffmpeg(Some(p));
                self.toast("FFmpeg instalado: já dá para gravar vídeo.");
            }
        }
        if let Some(v) = updater::take_announce() {
            if !tray::is_hidden() {
                self.toast(format!("Versão {v} baixada: ela é instalada quando o Capturo for para a bandeja."));
            }
        }

        if let Some(rx) = &self.tray_rx {
            let events: Vec<TrayEvent> = rx.try_iter().collect();
            for ev in events {
                match ev {
                    TrayEvent::Open => {
                        self.from_tray = false;
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                    }
                    TrayEvent::Capture(m) => self.start_capture(ctx, m),
                    TrayEvent::Settings => {
                        self.show_settings = true;
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                    }
                    TrayEvent::Quit => self.quit(ctx),
                }
            }
        }

        if let Some(h) = &self.hotkeys {
            for a in h.poll() {
                match a {
                    HotAction::Capture(m) => self.start_capture(ctx, m),
                    HotAction::ShowGallery => {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                    }
                }
            }
        }

        // a capture asked for from the tray that ended up needing the window (a message,
        // the window list...): show it instead of leaving it off screen
        if self.from_tray && matches!(self.flow, Flow::Idle) && self.overlay.is_none() && self.recorder.is_none() && !tray::is_hidden() {
            self.restore_main(ctx);
        }

        self.gallery.refresh(&self.settings.folder);
        self.gallery.poll(ctx);
        self.import_dropped(ctx);
        self.run_flow(ctx);
        self.run_overlay(ctx);
        self.recording_bar(ctx);
        self.poll_grab_ended(ctx);
        self.poll_finishing(ctx);

        if let Some(p) = self.open_video.take() {
            self.open_video_editor(ctx, p);
        }
        self.poll_opening_video(ctx);
        if self.run_video_editor(ctx) {
            // the video editor fills the window
            self.in_editor = true;
        } else if let Some(ed) = &mut self.editor {
            self.in_editor = true;
            let events = ed.ui(ctx, &self.settings);
            for e in events {
                match e {
                    EditorEvent::Close => {
                        self.editor = None;
                        self.gallery.invalidate();
                    }
                    EditorEvent::Saved(p) => {
                        // saved: back to the gallery, with the picture picked out
                        self.gallery.invalidate();
                        if p.starts_with(&self.settings.folder) {
                            self.gallery.selected = Some(p);
                        }
                        self.editor = None;
                        self.stay_on_gallery(ctx);
                    }
                    EditorEvent::Toast(t) => self.toast(t),
                }
            }
            if self.editor.is_none() {
                ctx.request_repaint();
            }
        } else {
            self.home(ctx);
        }
        self.settings_window(ctx);
        self.import_window(ctx);
        self.modals(ctx);
        self.draw_toasts(ctx);
        let _ = Rect::NOTHING;
    }
}

/// The recording bar (left, top, right, bottom, screen px) covers part of the recorded area.
fn bar_over_area(bar: [i32; 4], area: IRect) -> bool {
    bar[0] < area.x + area.w && bar[2] > area.x && bar[1] < area.y + area.h && bar[3] > area.y
}

/// The global shortcuts in use, for the hints in the tray menu.
fn menu_keys(settings: &Settings) -> Vec<(&'static str, String)> {
    if !settings.hotkeys_enabled {
        return Vec::new();
    }
    global_keys(settings)
}

/// The global shortcuts as configured (on or off), for the hints in the window.
fn global_keys(settings: &Settings) -> Vec<(&'static str, String)> {
    shortcuts::ACTIONS
        .iter()
        .filter(|a| a.group == Group::Global)
        .map(|a| (a.id, shortcuts::combo(&settings.shortcuts, a.id)))
        .filter(|(_, c)| c.is_set())
        .map(|(id, c)| (id, c.label()))
        .collect()
}

/// Ctrl / Shift / Alt / Win switches and the key list, for one shortcut in the settings.
fn combo_editor(ui: &mut egui::Ui, c: &mut Combo, global: bool, id: &str) {
    ui.spacing_mut().item_spacing.x = 3.0;
    ui.add_enabled_ui(c.is_set(), |ui| {
        ui.toggle_value(&mut c.ctrl, "Ctrl");
        ui.toggle_value(&mut c.shift, "Shift");
        ui.toggle_value(&mut c.alt, "Alt");
        if global {
            ui.toggle_value(&mut c.win, "Win");
        }
    });
    let keys = shortcuts::keys();
    let text = c.key.map(|i| keys[i].label.clone()).unwrap_or_else(|| "nenhuma".into());
    egui::ComboBox::from_id_salt(("hk-key", id)).selected_text(text).width(110.0).height(320.0).show_ui(ui, |ui| {
        ui.selectable_value(&mut c.key, None, "nenhuma");
        for (i, k) in keys.iter().enumerate() {
            // keys Windows hands to programs only as system-wide hotkeys
            if global || k.egui.is_some() {
                ui.selectable_value(&mut c.key, Some(i), k.label.as_str());
            }
        }
    });
    if !c.is_set() {
        *c = Combo::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_over_the_recorded_area() {
        let area = IRect { x: 300, y: 300, w: 500, h: 300 };
        // where it starts when there is room: 12 px under the area
        assert!(!bar_over_area([391, 612, 709, 660], area));
        // a full-screen recording: inside, near the bottom
        assert!(bar_over_area([391, 552, 709, 600], area));
        // dragged half onto the right edge
        assert!(bar_over_area([700, 400, 1018, 448], area));
        // touching the edge is not over it
        assert!(!bar_over_area([800, 400, 1118, 448], area));
    }
}
