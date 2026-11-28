//! Sound for screen recordings, through Windows' own audio API (WASAPI): the computer's sound
//! (a loopback of the default speakers) and the default microphone. Each source is written to
//! a WAV file (32-bit float, 48 kHz, stereo — Windows converts whatever the device uses) that
//! video.rs mixes into the MP4 at the end.
//!
//! The loopback gets no data while nothing is playing; those gaps are filled with silence from
//! the clock, so the sound stays as long as the video.

use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;
/// Bytes per frame (one sample for each channel, f32).
pub const FRAME: usize = 4 * CHANNELS as usize;
pub const HEADER: u64 = 44;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// What comes out of the speakers.
    System,
    Microphone,
}

/// One source being written to a WAV file on its own thread.
pub struct Capture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<u64, String>>>,
    pub path: PathBuf,
}

impl Capture {
    /// Starts capturing; fails at once when the device cannot be opened.
    pub fn start(source: Source, path: PathBuf) -> Result<Capture, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let flag = stop.clone();
        let p = path.clone();
        let thread = std::thread::spawn(move || run(source, &p, &flag, tx));
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Capture { stop, thread: Some(thread), path }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                stop.store(true, Ordering::SeqCst);
                Err("o dispositivo de som não respondeu".into())
            }
        }
    }

    /// Stops and finishes the file: the number of frames written.
    pub fn stop(mut self) -> Result<u64, String> {
        self.stop.store(true, Ordering::SeqCst);
        match self.thread.take().map(|t| t.join()) {
            Some(Ok(r)) => r,
            _ => Err("a captura de som parou com erro".into()),
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A WAV file of f32 stereo at 48 kHz being written; the sizes in the header are filled in by
/// `finish`.
pub struct WavWriter {
    file: std::io::BufWriter<std::fs::File>,
    frames: u64,
}

impl WavWriter {
    pub fn create(path: &Path) -> std::io::Result<WavWriter> {
        let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
        file.write_all(&header(0))?;
        Ok(WavWriter { file, frames: 0 })
    }

    /// Interleaved f32 bytes, a whole number of frames.
    pub fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.frames += (bytes.len() / FRAME) as u64;
        self.file.write_all(bytes)
    }

    pub fn silence(&mut self, frames: u64) -> std::io::Result<()> {
        let zeros = [0u8; FRAME * 512];
        let mut left = frames;
        while left > 0 {
            let n = left.min(512);
            self.write(&zeros[..n as usize * FRAME])?;
            left -= n;
        }
        Ok(())
    }

    pub fn finish(mut self) -> std::io::Result<u64> {
        self.file.flush()?;
        let mut f = self.file.into_inner().map_err(|e| e.into_error())?;
        f.seek(SeekFrom::Start(0))?;
        f.write_all(&header(self.frames))?;
        Ok(self.frames)
    }
}

fn header(frames: u64) -> [u8; HEADER as usize] {
    let data = (frames * FRAME as u64).min(u32::MAX as u64 - 36) as u32;
    let mut h = [0u8; HEADER as usize];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&3u16.to_le_bytes()); // IEEE float
    h[22..24].copy_from_slice(&CHANNELS.to_le_bytes());
    h[24..28].copy_from_slice(&RATE.to_le_bytes());
    h[28..32].copy_from_slice(&(RATE * FRAME as u32).to_le_bytes());
    h[32..34].copy_from_slice(&(FRAME as u16).to_le_bytes());
    h[34..36].copy_from_slice(&32u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

/// Joins WAV files written by this module into one, dropping `skip[i]` frames from the start
/// of file i (the sound recorded before that piece of video began).
pub fn join(parts: &[(PathBuf, u64)], out: &Path) -> std::io::Result<u64> {
    use std::io::Read;
    let mut w = WavWriter::create(out)?;
    // in pieces of 1 MiB (a whole number of frames): 15 minutes of sound is ~330 MB, never read
    // into memory at once
    let mut buf = vec![0u8; FRAME * 131_072];
    for (path, skip) in parts {
        let mut f = std::fs::File::open(path)?;
        let len = f.metadata()?.len();
        let start = (HEADER + skip * FRAME as u64).min(len);
        let mut left = (len - start) / FRAME as u64 * FRAME as u64;
        f.seek(SeekFrom::Start(start))?;
        while left > 0 {
            let n = left.min(buf.len() as u64) as usize;
            f.read_exact(&mut buf[..n])?;
            w.write(&buf[..n])?;
            left -= n as u64;
        }
    }
    w.finish()
}

/// Frames in a WAV file written by this module.
#[cfg(test)]
pub fn frames_in(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len().saturating_sub(HEADER) / FRAME as u64).unwrap_or(0)
}

#[cfg(windows)]
fn run(source: Source, path: &Path, stop: &AtomicBool, ready: std::sync::mpsc::Sender<Result<(), String>>) -> Result<u64, String> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};

    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    let what = match source {
        Source::System => "o som do sistema",
        Source::Microphone => "o microfone",
    };
    let setup = || -> windows::core::Result<(IAudioClient, IAudioCaptureClient)> {
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let flow = if source == Source::System { eRender } else { eCapture };
            let device = devices.GetDefaultAudioEndpoint(flow, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            // ask for f32 stereo 48 kHz and let Windows convert from what the device uses
            let fmt = WAVEFORMATEX {
                wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
                nChannels: CHANNELS,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * FRAME as u32,
                nBlockAlign: FRAME as u16,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if source == Source::System {
                flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
            }
            // half a second of buffer: plenty for a thread that reads every 10 ms
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 5_000_000, 0, &fmt, None)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok((client, capture))
        }
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let _com = ComGuard;
    let (client, capture) = match setup() {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("não foi possível gravar {what}: {}", e.message());
            let _ = ready.send(Err(msg.clone()));
            return Err(msg);
        }
    };
    let mut wav = match WavWriter::create(path) {
        Ok(w) => w,
        Err(e) => {
            let msg = format!("não foi possível criar o arquivo de som: {e}");
            let _ = ready.send(Err(msg.clone()));
            return Err(msg);
        }
    };
    let _ = ready.send(Ok(()));
    let started = Instant::now();
    let silent = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
    let mut failed: Option<String> = None;
    while !stop.load(Ordering::SeqCst) && failed.is_none() {
        std::thread::sleep(Duration::from_millis(10));
        loop {
            let n = match unsafe { capture.GetNextPacketSize() } {
                Ok(n) => n,
                Err(e) => {
                    failed = Some(format!("{what} parou: {}", e.message()));
                    break;
                }
            };
            if n == 0 {
                break;
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            if let Err(e) = unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) } {
                failed = Some(format!("{what} parou: {}", e.message()));
                break;
            }
            let res = if flags & silent != 0 || data.is_null() {
                wav.silence(frames as u64)
            } else {
                wav.write(unsafe { std::slice::from_raw_parts(data, frames as usize * FRAME) })
            };
            unsafe {
                let _ = capture.ReleaseBuffer(frames);
            }
            if let Err(e) = res {
                failed = Some(format!("erro ao gravar o som: {e}"));
                break;
            }
        }
        // nothing playing: the loopback sends nothing, so keep up with the clock in silence
        // (a little behind, so late packets still fit)
        let due = (started.elapsed().as_secs_f64() * RATE as f64) as u64;
        let behind = due.saturating_sub(wav.frames);
        if behind > RATE as u64 / 10 {
            let _ = wav.silence(behind - RATE as u64 / 20);
        }
    }
    unsafe {
        let _ = client.Stop();
    }
    // up to the moment it was stopped
    let due = (started.elapsed().as_secs_f64() * RATE as f64) as u64;
    if due > wav.frames {
        let _ = wav.silence(due - wav.frames);
    }
    let frames = wav.finish().map_err(|e| format!("erro ao gravar o som: {e}"))?;
    match failed {
        Some(e) => Err(e),
        None => Ok(frames),
    }
}

/// Plays f32 stereo 48 kHz sound read from a process's stdout (FFmpeg, media::sound_from) on
/// the default speakers. Dropping it stops the sound and the process.
pub struct Playback {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    child: std::process::Child,
}

impl Playback {
    pub fn start(mut child: std::process::Child) -> Result<Playback, String> {
        let out = child.stdout.take().ok_or("sem saída de som")?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || play(out, &flag, tx));
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Playback { stop, thread: Some(thread), child }),
            Ok(Err(e)) => {
                let _ = child.kill();
                Err(e)
            }
            Err(_) => {
                stop.store(true, Ordering::SeqCst);
                let _ = child.kill();
                Err("o alto-falante não respondeu".into())
            }
        }
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.child.kill();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
fn play(mut input: impl std::io::Read, stop: &AtomicBool, ready: std::sync::mpsc::Sender<Result<(), String>>) {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};
    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let _com = ComGuard;
    let setup = || -> windows::core::Result<(IAudioClient, IAudioRenderClient, u32)> {
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let fmt = WAVEFORMATEX {
                wFormatTag: 3,
                nChannels: CHANNELS,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * FRAME as u32,
                nBlockAlign: FRAME as u16,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            // 60 ms of buffer: little delay behind the picture, room for a 10 ms refill
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 600_000, 0, &fmt, None)?;
            let render: IAudioRenderClient = client.GetService()?;
            let size = client.GetBufferSize()?;
            Ok((client, render, size))
        }
    };
    let (client, render, size) = match setup() {
        Ok(v) => v,
        Err(e) => {
            let _ = ready.send(Err(format!("não foi possível tocar o som: {}", e.message())));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    // one buffer for the whole playback, reused
    let mut buf = vec![0u8; size as usize * FRAME];
    let mut pending = 0usize; // bytes in buf not yet handed to Windows
    let mut started = false;
    let mut ended = false;
    while !stop.load(Ordering::SeqCst) {
        let padding = unsafe { client.GetCurrentPadding() }.unwrap_or(size);
        let room = (size - padding.min(size)) as usize * FRAME;
        if !ended && pending < room {
            match input.read(&mut buf[pending..room]) {
                Ok(0) | Err(_) => ended = true,
                Ok(n) => pending += n,
            }
        }
        let frames = (pending.min(room) / FRAME) as u32;
        if frames > 0 {
            if let Ok(dst) = unsafe { render.GetBuffer(frames) } {
                let bytes = frames as usize * FRAME;
                unsafe {
                    std::ptr::copy_nonoverlapping(buf.as_ptr(), dst, bytes);
                    let _ = render.ReleaseBuffer(frames, 0);
                }
                buf.copy_within(bytes..pending, 0);
                pending -= bytes;
            }
            if !started {
                started = unsafe { client.Start() }.is_ok();
            }
        }
        if ended && pending < FRAME && padding == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    unsafe {
        let _ = client.Stop();
    }
}

#[cfg(not(windows))]
fn play(_: impl std::io::Read, _: &AtomicBool, ready: std::sync::mpsc::Sender<Result<(), String>>) {
    let _ = ready.send(Err("som só no Windows".into()));
}

#[cfg(not(windows))]
fn run(_: Source, _: &Path, _: &AtomicBool, ready: std::sync::mpsc::Sender<Result<(), String>>) -> Result<u64, String> {
    let _ = ready.send(Err("som só no Windows".into()));
    Err("som só no Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_join_skips_the_start() {
        let dir = std::env::temp_dir().join(format!("capturo-wav-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let a = dir.join("a.wav");
        let b = dir.join("b.wav");
        let mut w = WavWriter::create(&a).unwrap();
        w.silence(100).unwrap();
        assert_eq!(w.finish().unwrap(), 100);
        let mut w = WavWriter::create(&b).unwrap();
        w.write(&[1u8; FRAME * 50]).unwrap();
        w.finish().unwrap();
        assert_eq!(frames_in(&a), 100);
        let out = dir.join("out.wav");
        assert_eq!(join(&[(a, 30), (b.clone(), 0)], &out).unwrap(), 120);
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize, 120 * FRAME);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
