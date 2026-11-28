//! A line-per-event log of the capture flow, written only for a test profile
//! (`CAPTURO_PROFILE`, see settings.rs) into `<profile>\capturo.log`. The desktop tests print
//! it when they fail.

use std::io::Write;
use std::sync::Mutex;
use std::time::Instant;

static LOG: Mutex<Option<(std::fs::File, Instant)>> = Mutex::new(None);

pub fn init() {
    if let Some(p) = crate::settings::profile() {
        let _ = std::fs::create_dir_all(&p);
        if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(p.join("capturo.log")) {
            *LOG.lock().unwrap() = Some((f, Instant::now()));
        }
    }
}

pub fn line(text: impl AsRef<str>) {
    if let Some((f, start)) = LOG.lock().unwrap().as_mut() {
        let _ = writeln!(f, "{:>7.3} {}", start.elapsed().as_secs_f32(), text.as_ref());
    }
}

pub fn on() -> bool {
    LOG.lock().unwrap().is_some()
}

/// `trace!("x = {}", x)`: formats only when the log is on.
#[macro_export]
macro_rules! trace {
    ($($arg:tt)*) => {
        if $crate::trace::on() {
            $crate::trace::line(format!($($arg)*))
        }
    };
}
