#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(unknown_lints, float_literal_f32_fallback)]

mod app;
mod brand;
mod capture;
mod editor;
mod gallery;
mod hotkeys;
mod import;
mod overlay;
mod trace;
mod tray;
mod render;
mod settings;
mod shortcuts;
mod ui_kit;
mod video;
mod updater;
mod audio;
mod winutil;
mod ffmpeg_get;

use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    trace::init();
    let args: Vec<String> = std::env::args().collect();
    // Developer self-test: grab the desktop and record 2 s of video into a folder, then exit.
    if let Some(dir) = args.iter().position(|a| a == "--selftest").and_then(|i| args.get(i + 1)) {
        selftest(PathBuf::from(dir));
        return Ok(());
    }
    // Developer check of the in-app FFmpeg download (use with CAPTURO_PROFILE).
    if args_has("--get-ffmpeg") {
        println!("{:?}", ffmpeg_get::download_blocking());
        return Ok(());
    }
    // Regenerates app/assets (icon and installer pictures).
    if let Some(dir) = args.iter().position(|a| a == "--write-assets").and_then(|i| args.get(i + 1)) {
        match brand::write_assets(std::path::Path::new(dir)) {
            Ok(files) => println!("wrote {}", files.join(", ")),
            Err(e) => eprintln!("assets: {e}"),
        }
        return Ok(());
    }
    // Used by the installer: `--set-theme light|dark|system`, `--set-autostart on|off`.
    let set_theme = args.iter().position(|a| a == "--set-theme").and_then(|i| args.get(i + 1)).cloned();
    let set_autostart = args.iter().position(|a| a == "--set-autostart").and_then(|i| args.get(i + 1)).cloned();
    if set_theme.is_some() || set_autostart.is_some() {
        let mut s = settings::Settings::load();
        if let Some(t) = set_theme {
            s.theme = match t.as_str() {
                "dark" => settings::Theme::Dark,
                "light" => settings::Theme::Light,
                _ => settings::Theme::System,
            };
            s.dark_mode = s.theme.is_dark();
        }
        if let Some(a) = set_autostart {
            s.start_with_windows = a == "on";
            tray::set_autostart(s.start_with_windows);
        }
        s.save();
        return Ok(());
    }
    let screenshot = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1)).map(PathBuf::from);

    // One Capturo at a time: a second start opens the running one instead (the installer
    // also uses this name to ask for Capturo to be closed).
    if screenshot.is_none() && !single_instance() {
        return Ok(());
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(app::TITLE)
        .with_app_id("capturo")
        .with_inner_size([1200.0, 760.0])
        .with_min_inner_size([820.0, 520.0])
        .with_icon(ui_kit::app_icon())
        .with_drag_and_drop(true);
    if screenshot.is_some() {
        // Checks must never steal focus or cover what the person is doing.
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    // `--tray` (used when starting with Windows): start in the notification area
    let start_hidden = screenshot.is_none() && args.iter().any(|a| a == "--tray");
    if start_hidden {
        viewport = viewport.with_visible(false).with_active(false);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let res = run(options, screenshot, start_hidden);
    tray::remove();
    res
}

/// Holds the "CapturoAppMutex" for the life of the process. If another Capturo has it, asks
/// that one to show its window (as a click on its tray icon) and returns false.
fn single_instance() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SendMessageW, WM_APP, WM_LBUTTONUP};
        let name: Vec<u16> = format!("CapturoAppMutex{}\0", settings::instance_suffix()).encode_utf16().collect();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if !handle.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            let class: Vec<u16> = format!("CapturoTrayWindow{}\0", settings::instance_suffix()).encode_utf16().collect();
            let tray = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
            if !tray.is_null() {
                unsafe { SendMessageW(tray, WM_APP + 1, 1, WM_LBUTTONUP as isize) };
            }
            return false;
        }
        // the handle stays open (never closed) until the process ends
    }
    true
}

fn args_has(flag: &str) -> bool {
    std::env::args().any(|a| a == flag)
}

fn run(options: eframe::NativeOptions, screenshot: Option<PathBuf>, start_hidden: bool) -> eframe::Result<()> {
    eframe::run_native(app::TITLE, options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, screenshot, start_hidden)))))
}

fn selftest(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    match import::detect() {
        Some(f) => println!(
            "screenpresso: folder {} images {} videos {} bytes {} settings {:?} last_region {:?} free {:?}",
            f.folder.display(),
            f.images,
            f.videos,
            f.bytes,
            f.settings_file,
            f.last_region,
            import::free_space(&f.folder)
        ),
        None => println!("screenpresso: not found"),
    }
    if args_has("--import-only") {
        return;
    }
    match capture::grab_desktop(app::TITLE) {
        Ok(d) => {
            println!("desktop {}x{} origin {:?}, monitors {}, windows {}", d.image.width(), d.image.height(), d.origin, d.monitors.len(), d.windows.len());
            for w in d.windows.iter().take(5) {
                println!("  window '{}' {:?}", w.title, w.rect);
            }
            let r = capture::IRect { x: 100, y: 100, w: 400, h: 300 };
            if let Some(c) = d.crop(r) {
                println!("crop save: {:?}", editor::save_image(&c, &dir.join("crop.png"), 90));
            }
            // annotate and flatten, as the editor would
            let font = editor::load_font();
            let mut ed = editor::Editor::new(d.crop(r).unwrap_or(d.image.clone()), None, font);
            ed.add_demo_shapes();
            println!("annotated save: {:?}", editor::save_image(&ed.flatten(), &dir.join("annotated.png"), 90));
            println!("framed save: {:?}", editor::save_image(&render::apply_frame(&ed.flatten()), &dir.join("framed.png"), 90));
        }
        Err(e) => println!("grab failed: {e}"),
    }
    match video::find_ffmpeg("") {
        Some(ff) => {
            println!("ffmpeg: {}", ff.display());
            let out = dir.join("video.mp4");
            let sound = video::Sound { system: args_has("--with-sound"), mic: false };
            match video::Recorder::start(&ff, capture::IRect { x: 0, y: 0, w: 641, h: 481 }, 24, true, sound, out.clone()) {
                Ok(mut rec) => {
                    if let Some(w) = &rec.warning {
                        println!("sound: {w}");
                    }
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    // `--with-pause`: 1 s paused, then 2 s more (the video should be ~4 s)
                    if args_has("--with-pause") {
                        rec.pause();
                        std::thread::sleep(std::time::Duration::from_secs(1));
                        println!("resume: {:?}", rec.resume());
                        std::thread::sleep(std::time::Duration::from_secs(2));
                    }
                    println!("elapsed: {:.1}s", rec.elapsed().as_secs_f32());
                    let res = rec.stop();
                    println!("video: {:?} {} bytes, {:?} s", res, std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0), video::duration_secs(&ff, &out));
                    video::make_thumbnail(&ff, &out, &dir.join("thumb.png"));
                    println!("thumb exists: {}", dir.join("thumb.png").exists());
                }
                Err(e) => println!("recorder failed: {e}"),
            }
        }
        None => println!("ffmpeg not found"),
    }
}
