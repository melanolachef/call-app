//! Enumerates capturable Windows desktop sources (open windows and monitors)
//! and builds lightweight BMP data-URI thumbnails for the Discord-style picker
//! inside the room page.
//!
//! BMP encoding and Base64 live here in pure Rust so we don't add any extra
//! crates to `desktop/Cargo.lock`, and their unit tests run on every OS.

#[cfg(windows)]
const THUMB_W: u32 = 192;
#[cfg(windows)]
const THUMB_H: u32 = 108;

/// One window or monitor the user can share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureSource {
    pub id: String,
    pub kind: &'static str,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
    pub thumbnail: Option<String>,
}

impl CaptureSource {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "kind": self.kind,
            "name": self.name,
            "width": self.width,
            "height": self.height,
            "primary": self.primary,
            "thumbnail": self.thumbnail,
        })
    }
}

/// Lists of open windows and connected monitors returned to the room page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourcesList {
    pub windows: Vec<CaptureSource>,
    pub monitors: Vec<CaptureSource>,
}

impl SourcesList {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "windows": self.windows.iter().map(CaptureSource::to_json).collect::<Vec<_>>(),
            "monitors": self.monitors.iter().map(CaptureSource::to_json).collect::<Vec<_>>(),
        })
    }
}

/// Computes an aspect-preserving destination rectangle `(x, y, w, h)` centered
/// inside `dst_w × dst_h` so tall or ultrawide windows aren't stretched.
pub fn fit_rect(src_w: i32, src_h: i32, dst_w: i32, dst_h: i32) -> (i32, i32, i32, i32) {
    if src_w <= 0 || src_h <= 0 || dst_w <= 0 || dst_h <= 0 {
        return (0, 0, dst_w.max(1), dst_h.max(1));
    }
    let lhs = i64::from(src_w) * i64::from(dst_h);
    let rhs = i64::from(dst_w) * i64::from(src_h);
    if lhs >= rhs {
        // Wider than target: fit width, letterbox top/bottom.
        let h = ((i64::from(dst_w) * i64::from(src_h)) / i64::from(src_w))
            .clamp(1, i64::from(dst_h)) as i32;
        (0, (dst_h - h) / 2, dst_w, h)
    } else {
        // Taller than target: fit height, pillarbox left/right.
        let w = ((i64::from(dst_h) * i64::from(src_w)) / i64::from(src_h))
            .clamp(1, i64::from(dst_w)) as i32;
        ((dst_w - w) / 2, 0, w, dst_h)
    }
}

/// Returns true when the entire BGR24 buffer is effectively blank/black (e.g.
/// DRM-protected or un-rendered GPU surface where `PrintWindow` drew nothing).
pub fn is_blank_bgr(bgr: &[u8]) -> bool {
    bgr.iter().all(|&b| b <= 4)
}

/// Encodes a 24-bit BGR bottom-up DIB pixel buffer (rows padded to 4-byte
/// boundaries, matching Windows `GetDIBits` with positive `biHeight`) into a
/// `data:image/bmp;base64,...` URI.
pub fn encode_bmp_data_uri(width: u32, height: u32, bgr24_padded: &[u8]) -> Option<String> {
    if width == 0 || height == 0 {
        return None;
    }
    let row_stride = (width as usize * 3 + 3) & !3;
    let expected = row_stride.checked_mul(height as usize)?;
    if bgr24_padded.len() < expected {
        return None;
    }
    let pixels = &bgr24_padded[..expected];
    let file_size = 54u32.checked_add(u32::try_from(pixels.len()).ok()?)?;
    let mut bmp = Vec::with_capacity(file_size as usize);

    // BITMAPFILEHEADER (14 bytes)
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes()); // reserved
    bmp.extend_from_slice(&54u32.to_le_bytes()); // pixel offset

    // BITMAPINFOHEADER (40 bytes)
    bmp.extend_from_slice(&40u32.to_le_bytes()); // header size
    bmp.extend_from_slice(&(width as i32).to_le_bytes());
    bmp.extend_from_slice(&(height as i32).to_le_bytes()); // positive = bottom-up
    bmp.extend_from_slice(&1u16.to_le_bytes()); // planes
    bmp.extend_from_slice(&24u16.to_le_bytes()); // bits per pixel
    bmp.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    bmp.extend_from_slice(&(pixels.len() as u32).to_le_bytes());
    bmp.extend_from_slice(&2835i32.to_le_bytes()); // ~72 DPI
    bmp.extend_from_slice(&2835i32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(pixels);

    let mut out = String::with_capacity(22 + bmp.len().div_ceil(3) * 4);
    out.push_str("data:image/bmp;base64,");
    base64_encode_into(&bmp, &mut out);
    Some(out)
}

fn base64_encode_into(bytes: &[u8], out: &mut String) {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut chunks = bytes.chunks_exact(3);
    for chunk in &mut chunks {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
    }
    match chunks.remainder() {
        [a] => {
            let n = u32::from(*a) << 16;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
}

/// Lists capturable windows and monitors with live thumbnails.
#[cfg(windows)]
pub fn list_sources() -> SourcesList {
    SourcesList {
        windows: enumerate_windows(),
        monitors: enumerate_monitors(),
    }
}

#[cfg(not(windows))]
pub fn list_sources() -> SourcesList {
    SourcesList::default()
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::mem::size_of;

    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, EnumDisplayMonitors,
        GetDC, GetDIBits, GetMonitorInfoW, ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HALFTONE, HDC, HMONITOR, MONITORINFO,
        SRCCOPY,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetDesktopWindow, GetShellWindow, GetWindowLongW, GetWindowRect,
        GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        GWL_EXSTYLE, MONITORINFOF_PRIMARY, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    use super::{encode_bmp_data_uri, fit_rect, is_blank_bgr, CaptureSource, THUMB_H, THUMB_W};

    const MAX_WINDOWS: usize = 24;
    // PW_RENDERFULLCONTENT (0x2): asks DWM for the composed hardware-rendered
    // window contents (Chrome, Electron, games in borderless window, etc.).
    const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

    struct MonitorRaw {
        handle: HMONITOR,
        rect: RECT,
        primary: bool,
    }

    unsafe extern "system" fn monitor_cb(
        monitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let list = unsafe { &mut *(data.0 as *mut Vec<MonitorRaw>) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
            list.push(MonitorRaw {
                handle: monitor,
                rect: info.rcMonitor,
                primary: (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
            });
        }
        BOOL::from(true)
    }

    pub fn enumerate_monitors() -> Vec<CaptureSource> {
        let mut raw: Vec<MonitorRaw> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(monitor_cb),
                LPARAM((&mut raw as *mut Vec<MonitorRaw>) as isize),
            );
        }
        // Primary monitor always comes first.
        raw.sort_by_key(|m| !m.primary);
        raw.into_iter()
            .enumerate()
            .map(|(i, m)| {
                let width = (m.rect.right - m.rect.left).max(0) as u32;
                let height = (m.rect.bottom - m.rect.top).max(0) as u32;
                let thumbnail = capture_screen_rect_thumb(m.rect);
                CaptureSource {
                    id: format!("monitor:{}", m.handle.0 as usize),
                    kind: "monitor",
                    name: format!("Tela {}", i + 1),
                    width,
                    height,
                    primary: m.primary,
                    thumbnail,
                }
            })
            .collect()
    }

    struct WindowEnumState {
        own_pid: u32,
        shell: HWND,
        desktop: HWND,
        items: Vec<(HWND, String, u32, u32)>,
    }

    unsafe extern "system" fn window_cb(hwnd: HWND, data: LPARAM) -> BOOL {
        let state = unsafe { &mut *(data.0 as *mut WindowEnumState) };
        if state.items.len() >= MAX_WINDOWS {
            return BOOL::from(false);
        }
        if hwnd == state.shell || hwnd == state.desktop {
            return BOOL::from(true);
        }
        if !unsafe { IsWindowVisible(hwnd).as_bool() } || unsafe { IsIconic(hwnd).as_bool() } {
            return BOOL::from(true);
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == state.own_pid {
            return BOOL::from(true);
        }
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0)) != 0 {
            return BOOL::from(true);
        }
        // Skip cloaked UWP/background shell windows.
        let mut cloaked = 0u32;
        let cloaked_ok = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast::<c_void>(),
                size_of::<u32>() as u32,
            )
            .is_ok()
        };
        if cloaked_ok && cloaked != 0 {
            return BOOL::from(true);
        }
        let title_len = unsafe { GetWindowTextLengthW(hwnd) };
        if title_len <= 0 {
            return BOOL::from(true);
        }
        let mut buf = vec![0u16; title_len as usize + 1];
        let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if copied <= 0 {
            return BOOL::from(true);
        }
        let title = String::from_utf16_lossy(&buf[..copied as usize])
            .trim()
            .to_owned();
        if title.is_empty()
            || title == "Program Manager"
            || title == "Windows Input Experience"
            || title == "Microsoft Text Input Application"
        {
            return BOOL::from(true);
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect).is_err() } {
            return BOOL::from(true);
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if width < 120 || height < 80 {
            return BOOL::from(true);
        }
        state.items.push((hwnd, title, width as u32, height as u32));
        BOOL::from(true)
    }

    pub fn enumerate_windows() -> Vec<CaptureSource> {
        let mut state = WindowEnumState {
            own_pid: std::process::id(),
            shell: unsafe { GetShellWindow() },
            desktop: unsafe { GetDesktopWindow() },
            items: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(
                Some(window_cb),
                LPARAM((&mut state as *mut WindowEnumState) as isize),
            );
        }
        state
            .items
            .into_iter()
            .map(|(hwnd, name, width, height)| {
                let thumbnail = capture_window_thumb(hwnd, width as i32, height as i32);
                CaptureSource {
                    id: format!("window:{}", hwnd.0 as usize),
                    kind: "window",
                    name,
                    width,
                    height,
                    primary: false,
                    thumbnail,
                }
            })
            .collect()
    }

    fn capture_screen_rect_thumb(rect: RECT) -> Option<String> {
        let src_w = rect.right - rect.left;
        let src_h = rect.bottom - rect.top;
        if src_w <= 0 || src_h <= 0 {
            return None;
        }
        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return None;
            }
            let result = scale_dc_to_bmp(screen_dc, rect.left, rect.top, src_w, src_h);
            let _ = ReleaseDC(None, screen_dc);
            result
        }
    }

    fn capture_window_thumb(hwnd: HWND, src_w: i32, src_h: i32) -> Option<String> {
        if src_w <= 0 || src_h <= 0 {
            return None;
        }
        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return None;
            }
            let src_dc = CreateCompatibleDC(Some(screen_dc));
            if src_dc.is_invalid() {
                let _ = ReleaseDC(None, screen_dc);
                return None;
            }
            let src_bmp = CreateCompatibleBitmap(screen_dc, src_w, src_h);
            if src_bmp.is_invalid() {
                let _ = DeleteDC(src_dc);
                let _ = ReleaseDC(None, screen_dc);
                return None;
            }
            let old = SelectObject(src_dc, src_bmp.into());
            let printed = PrintWindow(hwnd, src_dc, PW_RENDERFULLCONTENT).as_bool()
                || PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(0)).as_bool();
            let result = if printed {
                scale_dc_to_bmp(src_dc, 0, 0, src_w, src_h)
            } else {
                None
            };
            let _ = SelectObject(src_dc, old);
            let _ = DeleteObject(src_bmp.into());
            let _ = DeleteDC(src_dc);
            let _ = ReleaseDC(None, screen_dc);
            result
        }
    }

    unsafe fn scale_dc_to_bmp(
        src_dc: HDC,
        src_x: i32,
        src_y: i32,
        src_w: i32,
        src_h: i32,
    ) -> Option<String> {
        let dst_dc = CreateCompatibleDC(Some(src_dc));
        if dst_dc.is_invalid() {
            return None;
        }
        let dst_bmp = CreateCompatibleBitmap(src_dc, THUMB_W as i32, THUMB_H as i32);
        if dst_bmp.is_invalid() {
            let _ = DeleteDC(dst_dc);
            return None;
        }
        let old = SelectObject(dst_dc, dst_bmp.into());
        let _ = SetStretchBltMode(dst_dc, HALFTONE);
        let (dx, dy, dw, dh) = fit_rect(src_w, src_h, THUMB_W as i32, THUMB_H as i32);
        let blitted = StretchBlt(
            dst_dc,
            dx,
            dy,
            dw,
            dh,
            Some(src_dc),
            src_x,
            src_y,
            src_w,
            src_h,
            SRCCOPY,
        )
        .as_bool();

        let data_uri = if blitted {
            let row_stride = (THUMB_W as usize * 3 + 3) & !3;
            let mut pixels = vec![0u8; row_stride * THUMB_H as usize];
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: THUMB_W as i32,
                    biHeight: THUMB_H as i32, // positive = bottom-up DIB
                    biPlanes: 1,
                    biBitCount: 24,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let lines = GetDIBits(
                dst_dc,
                dst_bmp,
                0,
                THUMB_H,
                Some(pixels.as_mut_ptr().cast::<c_void>()),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if lines > 0 && !is_blank_bgr(&pixels) {
                encode_bmp_data_uri(THUMB_W, THUMB_H, &pixels)
            } else {
                None
            }
        } else {
            None
        };

        let _ = SelectObject(dst_dc, old);
        let _ = DeleteObject(dst_bmp.into());
        let _ = DeleteDC(dst_dc);
        data_uri
    }
}

#[cfg(windows)]
use win::{enumerate_monitors, enumerate_windows};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_valid_bmp_data_uri() {
        // 2×2 BGR24 bottom-up, row stride = (2*3 + 3) & !3 = 8 bytes -> 16 bytes total
        let mut pixels = vec![0u8; 16];
        pixels[0..6].copy_from_slice(&[0x10, 0x20, 0x30, 0x40, 0x50, 0x60]);
        pixels[8..14].copy_from_slice(&[0x70, 0x80, 0x90, 0xa0, 0xb0, 0xc0]);
        let uri = encode_bmp_data_uri(2, 2, &pixels).expect("valid bmp");
        assert!(uri.starts_with("data:image/bmp;base64,Qk1GAAAA"));
        // 54 header + 16 pixels = 70 bytes -> ceil(70/3)*4 = 96 base64 chars
        assert_eq!(uri.len() - "data:image/bmp;base64,".len(), 96);
    }

    #[test]
    fn rejects_empty_or_short_bmp_buffers() {
        assert!(encode_bmp_data_uri(0, 10, &[]).is_none());
        assert!(encode_bmp_data_uri(4, 4, &[1, 2, 3]).is_none());
    }

    #[test]
    fn preserves_aspect_ratio_inside_thumbnail() {
        // 16:9 fits edge to edge
        assert_eq!(fit_rect(1920, 1080, 192, 108), (0, 0, 192, 108));
        // Ultrawide letterboxes top & bottom
        assert_eq!(fit_rect(2560, 1080, 192, 108), (0, 13, 192, 81));
        // Tall window pillarboxes left & right
        assert_eq!(fit_rect(540, 1080, 192, 108), (69, 0, 54, 108));
    }

    #[test]
    fn detects_blank_black_thumbnails() {
        assert!(is_blank_bgr(&[0, 0, 0, 1, 2, 4]));
        assert!(!is_blank_bgr(&[0, 0, 0, 12, 0, 0]));
    }
}
