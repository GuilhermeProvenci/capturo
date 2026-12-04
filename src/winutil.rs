//! Small Win32 helpers for Capturo's own windows: finding a window egui created, hiding it at
//! once, keeping it out of screen recordings, and the thin frame drawn around the area being
//! recorded.

/// A window of this thread (the egui viewports all live on the main thread) with this title.
/// Looking only at this thread keeps a second Capturo (tests run next to the one in use) out.
pub fn thread_window(title: &str) -> Option<isize> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GetWindowTextW};
        struct Search {
            title: Vec<u16>,
            found: isize,
        }
        unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
            let s = &mut *(lp as *mut Search);
            let mut buf = [0u16; 256];
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
            if buf[..n] == s.title[..] {
                s.found = hwnd as isize;
                return 0;
            }
            1
        }
        let mut s = Search { title: title.encode_utf16().collect(), found: 0 };
        unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), &mut s as *mut Search as LPARAM) };
        (s.found != 0).then_some(s.found)
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        None
    }
}

/// Hides the window right now, without waiting for egui to close it in a later frame (a closing
/// window can show its empty, black background for a moment).
pub fn hide_now(title: &str) {
    #[cfg(windows)]
    if let Some(h) = thread_window(title) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
        unsafe { ShowWindow(h as _, SW_HIDE) };
    }
    let _ = title;
}

/// Keeps the window out of screenshots and recordings (Windows 10 2004 and later): it stays on
/// the monitor but FFmpeg's screen grab does not see it. False when Windows refused.
/// `CAPTURO_MOSTRAR_EM_CAPTURAS=1` leaves them visible, for pictures of the recording controls.
pub fn exclude_from_capture(hwnd: isize) -> bool {
    if std::env::var_os("CAPTURO_MOSTRAR_EM_CAPTURAS").is_some() {
        return false;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE};
        unsafe { SetWindowDisplayAffinity(hwnd as _, WDA_EXCLUDEFROMCAPTURE) != 0 }
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// Bottom of the work area (above the taskbar) of the monitor with this point, screen px.
pub fn monitor_bottom(x: i32, y: i32) -> i32 {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(m, &mut info) != 0 {
            return info.rcWork.bottom;
        }
    }
    let _ = x;
    y + 10_000
}

/// The thin coloured frame around the area being recorded: a plain Win32 window shaped as a
/// ring (no OpenGL, so it never shows a black frame), always on top, letting clicks through
/// and left out of the recording itself.
pub struct RecFrame {
    #[cfg(windows)]
    hwnd: isize,
}

pub const FRAME_RECORDING: (u8, u8, u8) = (229, 72, 77);
pub const FRAME_PAUSED: (u8, u8, u8) = (245, 166, 35);

#[cfg(windows)]
mod frame_win {
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, PAINTSTRUCT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{DefWindowProcW, GetClientRect, WM_ERASEBKGND, WM_NCHITTEST, WM_PAINT, HTTRANSPARENT};

    /// 0x00BBGGRR, as GDI wants it.
    pub static COLOR: AtomicU32 = AtomicU32::new(0);

    pub unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_NCHITTEST => HTTRANSPARENT as LRESULT,
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetClientRect(hwnd, &mut r);
                let brush = CreateSolidBrush(COLOR.load(Ordering::SeqCst));
                FillRect(dc, &r, brush);
                DeleteObject(brush as _);
                EndPaint(hwnd, &ps);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

impl RecFrame {
    /// `rect` is the recorded area in screen pixels; the frame is drawn just outside it (inside
    /// where the area touches the edge of the desktop).
    pub fn show(rect: crate::capture::IRect) -> Option<RecFrame> {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, RGN_DIFF};
            use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows_sys::Win32::UI::WindowsAndMessaging::*;
            const T: i32 = 3; // thickness
            let class: Vec<u16> = "CapturoRecFrame\0".encode_utf16().collect();
            let inst = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW { lpfnWndProc: Some(frame_win::wndproc), hInstance: inst, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
            RegisterClassW(&wc); // fails harmlessly when already registered
            let (vx, vy) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
            let (vw, vh) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
            // outside the area, but never off the desktop
            let l = (rect.x - T).max(vx);
            let t = (rect.y - T).max(vy);
            let r = (rect.x + rect.w + T).min(vx + vw);
            let b = (rect.y + rect.h + T).min(vy + vh);
            let (w, h) = (r - l, b - t);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                l,
                t,
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                inst,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return None;
            }
            // a ring T px wide: the whole window minus its inside
            let outer = CreateRectRgn(0, 0, w, h);
            let inner = CreateRectRgn(T, T, w - T, h - T);
            CombineRgn(outer, outer, inner, RGN_DIFF);
            DeleteObject(inner as _);
            SetWindowRgn(hwnd, outer, 0); // the window owns the region now
            SetLayeredWindowAttributes(hwnd, 0, 210, LWA_ALPHA);
            exclude_from_capture(hwnd as isize);
            let f = RecFrame { hwnd: hwnd as isize };
            f.set_color(FRAME_RECORDING);
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Some(f)
        }
        #[cfg(not(windows))]
        {
            let _ = rect;
            None
        }
    }

    pub fn set_color(&self, (r, g, b): (u8, u8, u8)) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
            frame_win::COLOR.store(r as u32 | (g as u32) << 8 | (b as u32) << 16, std::sync::atomic::Ordering::SeqCst);
            InvalidateRect(self.hwnd as _, std::ptr::null(), 1);
        }
        let _ = (r, g, b);
    }
}

impl Drop for RecFrame {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(self.hwnd as _);
        }
    }
}

/// Puts back in screenshots and recordings a window left out by `exclude_from_capture`.
pub fn include_in_capture(hwnd: isize) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_NONE};
        SetWindowDisplayAffinity(hwnd as _, WDA_NONE);
    }
    let _ = hwnd;
}

/// The window's rectangle in screen pixels: left, top, right, bottom.
pub fn window_rect(hwnd: isize) -> Option<[i32; 4]> {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if GetWindowRect(hwnd as _, &mut r) != 0 {
            return Some([r.left, r.top, r.right, r.bottom]);
        }
    }
    let _ = hwnd;
    None
}

/// This is a Remote Desktop session (a window left out of captures does not reach it either).
pub fn remote_session() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
        GetSystemMetrics(SM_REMOTESESSION) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The file's thumbnail from Windows' own cache (nothing decoded here), fitted in `w`×`h`, as a
/// premultiplied pixmap.
pub fn shell_thumbnail(path: &std::path::Path, w: u32, h: u32) -> Option<tiny_skia::Pixmap> {
    #[cfg(windows)]
    unsafe {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::{Interface, PCWSTR};
        use windows::Win32::Foundation::SIZE;
        use windows::Win32::Graphics::Gdi::{DeleteObject, GetObjectW, DIBSECTION, HGDIOBJ};
        use windows::Win32::UI::Shell::{IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_RESIZETOFIT};
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let hbm = item.cast::<IShellItemImageFactory>().ok()?.GetImage(SIZE { cx: w as i32, cy: h as i32 }, SIIGBF_RESIZETOFIT).ok()?;
        let mut ds = DIBSECTION::default();
        let ok = GetObjectW(HGDIOBJ(hbm.0), std::mem::size_of::<DIBSECTION>() as i32, Some(&mut ds as *mut _ as *mut _)) > 0;
        let bm = ds.dsBm;
        let pm = if ok && bm.bmBitsPixel == 32 && !bm.bmBits.is_null() && bm.bmWidth > 0 && bm.bmHeight > 0 {
            let (bw, bh) = (bm.bmWidth as usize, bm.bmHeight as usize);
            let src = std::slice::from_raw_parts(bm.bmBits as *const u8, bw * bh * 4);
            // all-zero alpha: a picture without alpha, opaque
            let opaque = src.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
            let mut data = vec![0u8; bw * bh * 4];
            for y in 0..bh {
                // a positive height is a bottom-up bitmap
                let sy = if ds.dsBmih.biHeight > 0 { bh - 1 - y } else { y };
                for x in 0..bw {
                    let (si, di) = ((sy * bw + x) * 4, (y * bw + x) * 4);
                    let a = if opaque { 255 } else { src[si + 3] };
                    // BGRA → RGBA; premultiplied, so no colour can exceed alpha
                    data[di] = src[si + 2].min(a);
                    data[di + 1] = src[si + 1].min(a);
                    data[di + 2] = src[si].min(a);
                    data[di + 3] = a;
                }
            }
            tiny_skia::IntSize::from_wh(bw as u32, bh as u32).and_then(|sz| tiny_skia::Pixmap::from_vec(data, sz))
        } else {
            None
        };
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        pm
    }
    #[cfg(not(windows))]
    {
        let _ = (path, w, h);
        None
    }
}

/// Makes `card` (premultiplied) the picture under the cursor for this drag, the cursor at
/// `hot` (pixels from its top left).
#[cfg(windows)]
unsafe fn set_drag_image(card: &tiny_skia::Pixmap, hot: (i32, i32), data: &windows::Win32::System::Com::IDataObject) {
    use windows::Win32::Foundation::{COLORREF, POINT, SIZE};
    use windows::Win32::Graphics::Gdi::{CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{CLSID_DragDropHelper, IDragSourceHelper, SHDRAGIMAGE};
    unsafe {
        let (w, h) = (card.width() as i32, card.height() as i32);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(hbm) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else { return };
        if bits.is_null() {
            let _ = DeleteObject(HGDIOBJ(hbm.0));
            return;
        }
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(card.data().as_chunks::<4>().0) {
            *d = [s[2], s[1], s[0], s[3]]; // RGBA → BGRA, both premultiplied
        }
        let Ok(helper) = CoCreateInstance::<_, IDragSourceHelper>(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) else {
            let _ = DeleteObject(HGDIOBJ(hbm.0));
            return;
        };
        let img = SHDRAGIMAGE {
            sizeDragImage: SIZE { cx: w, cy: h },
            ptOffset: POINT { x: hot.0, y: hot.1 },
            hbmpDragImage: hbm,
            crColorKey: COLORREF(0xFFFF_FFFF), // CLR_NONE: per-pixel alpha
        };
        // on success the helper owns the bitmap
        if helper.InitializeFromBitmap(&img, data).is_err() {
            let _ = DeleteObject(HGDIOBJ(hbm.0));
        }
    }
}

/// Drags a file out of the window, as Explorer does: to a folder, the desktop, a chat, an e-mail…
/// Uses the shell's own data object for the file (the same one Explorer offers), so every drop
/// target that takes files from Explorer takes it. Only copies: the capture stays in the gallery.
/// Blocks (the system runs its drag loop) until the file is dropped or the drag is cancelled.
/// Returns true when it was dropped somewhere.
pub fn drag_file_out(hwnd: isize, path: &std::path::Path, card: Option<(&tiny_skia::Pixmap, (i32, i32))>) -> bool {
    #[cfg(windows)]
    unsafe {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Com::IDataObject;
        use windows::Win32::System::Ole::{IDropSource, OleInitialize, DROPEFFECT_COPY, DROPEFFECT_NONE};
        use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName, SHDoDragDrop, BHID_DataObject};
        use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, PostMessageW, WM_LBUTTONUP};

        // winit already set OLE up on this thread (for files dropped in); this is a no-op then
        let _ = OleInitialize(None);
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None) else { return false };
        let Ok(data) = item.BindToHandler::<_, IDataObject>(None, &BHID_DataObject) else { return false };
        // our card under the cursor; without one, the shell makes its own
        if let Some((pm, hot)) = card {
            set_drag_image(pm, hot, &data);
        }
        // no drop source of ours: the shell's default one (Esc cancels, button up drops)
        let effect = SHDoDragDrop(Some(HWND(hwnd as _)), &data, None::<&IDropSource>, DROPEFFECT_COPY).unwrap_or(DROPEFFECT_NONE);
        // the drag loop swallowed the button release: hand it to the window, or egui would go on
        // thinking the button is still down (and the card still being dragged)
        let mut pt = std::mem::zeroed();
        GetCursorPos(&mut pt);
        ScreenToClient(hwnd as _, &mut pt);
        let lp = ((pt.y as u16 as u32) << 16 | pt.x as u16 as u32) as isize;
        PostMessageW(hwnd as _, WM_LBUTTONUP, 0, lp);
        effect != DROPEFFECT_NONE
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, path, card);
        false
    }
}
