//! Cross-platform real screen capture for the native `cpx-app` client.
//!
//! - **Linux (Wayland):** negotiates `org.freedesktop.portal.ScreenCast` via
//!   `libdbus-1.so.3` and reads PipeWire frames through `gst-launch-1.0`.
//! - **Linux (X11):** dynamically loads `libX11.so.6`, `libXext.so.6` and
//!   `libXrandr.so.2` at runtime (zero `-dev` headers required) to enumerate
//!   individual monitors and open windows (`_NET_CLIENT_LIST`) and capture via
//!   MIT-SHM (`XShmGetImage`) or `XGetImage`.
//! - **Windows:** uses Win32 GDI (`BitBlt` + `GetDIBits` top-down 32-bit BGRX)
//!   via `user32`/`gdi32` with zero external crate dependencies.
//! - **Headless / unavailable:** returns `Err` from [`ScreenCapture::open`] so
//!   the caller can fall back gracefully (e.g. in CI).

/// Kind of screen/window target that can be captured and shared.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum CaptureSourceKind {
    /// Captures the full virtual desktop (or primary display on Windows).
    Desktop,
    /// Captures one physical monitor rectangle on the virtual desktop.
    Monitor {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
    /// Captures a single top-level X11 window by its XID.
    Window { xid: u64 },
    /// Interactive Wayland ScreenCast portal (`org.freedesktop.portal.ScreenCast`).
    WaylandPortal,
}

/// User-selectable capture source shown in the share picker modal.
#[derive(Clone, Debug)]
pub struct CaptureSource {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub kind: CaptureSourceKind,
}

impl CaptureSource {
    pub fn is_window(&self) -> bool {
        matches!(self.kind, CaptureSourceKind::Window { .. })
    }
}

/// Captures a single downscaled RGB24 preview thumbnail for a monitor or window
/// source (for the Discord-style share picker). Returns `None` for interactive
/// portals, unavailable backends, or all-black protected frames.
pub fn capture_source_thumbnail(
    source: &CaptureSource,
    max_w: u32,
    max_h: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    if matches!(source.kind, CaptureSourceKind::WaylandPortal) {
        return None;
    }
    let mut cap = ScreenCapture::open_source(source, max_h).ok()?;
    let (src_w, src_h) = cap.source_dimensions();
    if src_w < 2 || src_h < 2 {
        return None;
    }
    let (mut dst_w, mut dst_h) = fit_dimensions(src_w, src_h, max_h);
    if dst_w > max_w {
        dst_w = (max_w & !1).max(2);
        dst_h = (((src_h as u64 * dst_w as u64) / src_w as u64) as u32 & !1).max(2);
    }
    let mut rgb = Vec::with_capacity((dst_w * dst_h * 3) as usize);
    cap.capture_rgb(dst_w, dst_h, &mut rgb).ok()?;
    if rgb.len() != (dst_w * dst_h * 3) as usize {
        return None;
    }
    // Reject completely black frames (e.g. minimized or DRM-protected windows) so
    // the picker falls back to a clean vector icon placeholder.
    let stride = ((rgb.len() / 192).max(3) / 3).max(1) * 3;
    let mut has_content = false;
    let mut idx = 0;
    while idx + 2 < rgb.len() {
        if rgb[idx] > 6 || rgb[idx + 1] > 6 || rgb[idx + 2] > 6 {
            has_content = true;
            break;
        }
        idx += stride;
    }
    if !has_content {
        return None;
    }
    Some((dst_w, dst_h, rgb))
}

/// Lists available screens/monitors/windows on the current machine.
pub fn list_capture_sources() -> Vec<CaptureSource> {
    #[cfg(target_os = "linux")]
    {
        let mut sources = Vec::new();
        if crate::wayland_portal::is_wayland_session() {
            sources.push(CaptureSource {
                id: "wayland-portal".to_owned(),
                label: "Portal Wayland (monitor ou janela)".to_owned(),
                detail: "PipeWire · escolha pelo sistema".to_owned(),
                kind: CaptureSourceKind::WaylandPortal,
            });
        }
        sources.extend(linux_x11::list_sources());
        if sources.is_empty() {
            sources.push(CaptureSource {
                id: "desktop".to_owned(),
                label: "Tela principal".to_owned(),
                detail: "Padrão".to_owned(),
                kind: CaptureSourceKind::Desktop,
            });
        }
        sources
    }
    #[cfg(windows)]
    {
        windows_gdi::list_sources()
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        Vec::new()
    }
}

/// Resolves the owning OS process ID for a window capture source (used on
/// Windows for WASAPI Process Loopback per-app audio isolation).
pub fn window_pid_for_source(source: &CaptureSource) -> Option<u32> {
    #[cfg(windows)]
    {
        if let CaptureSourceKind::Window { xid } = source.kind {
            return windows_gdi::window_pid(xid);
        }
        None
    }
    #[cfg(not(windows))]
    {
        let _ = source;
        None
    }
}

/// Computes an aspect-ratio-preserving target size capped at `max_height` (and
/// at most `max(1920, max_height * 16 / 9)` px width so dual-monitor virtual
/// desktops stay fast to encode while 1440p single monitors preserve full 2560×1440),
/// never upscaling and always returning even dimensions (required by H.264).
pub fn fit_dimensions(src_w: u32, src_h: u32, max_height: u32) -> (u32, u32) {
    let src_w = src_w.max(2);
    let src_h = src_h.max(2);
    let clamped_max_h = max_height.clamp(240, 2160);
    let max_w = ((clamped_max_h as u64 * 16) / 9).max(1920) as u32;
    let mut target_h = src_h.min(clamped_max_h);
    let mut target_w = ((src_w as u64 * target_h as u64) / src_h as u64).max(2) as u32;
    if target_w > max_w {
        target_w = max_w;
        target_h = ((src_h as u64 * target_w as u64) / src_w as u64).max(2) as u32;
    }
    ((target_w & !1).max(2), (target_h & !1).max(2))
}

/// Converts a 32-bit BGRX/BGRA framebuffer (`stride` bytes per source row) into
/// a tightly packed RGB24 buffer of size `dst_w * dst_h * 3`, using fast
/// nearest-neighbor scaling when dimensions differ.
pub fn bgra_to_rgb_scaled(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    stride: usize,
    dst_w: usize,
    dst_h: usize,
    out: &mut Vec<u8>,
) {
    let needed = dst_w * dst_h * 3;
    out.resize(needed, 0);
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 || stride < src_w * 4 {
        return;
    }
    if src.len() < (src_h - 1) * stride + src_w * 4 {
        return;
    }

    if src_w == dst_w && src_h == dst_h {
        for y in 0..dst_h {
            let srow = &src[y * stride..y * stride + src_w * 4];
            let drow = &mut out[y * dst_w * 3..(y + 1) * dst_w * 3];
            for x in 0..dst_w {
                let si = x * 4;
                let di = x * 3;
                drow[di] = srow[si + 2];
                drow[di + 1] = srow[si + 1];
                drow[di + 2] = srow[si];
            }
        }
        return;
    }

    for y in 0..dst_h {
        let sy = (y * src_h) / dst_h;
        let srow = &src[sy * stride..sy * stride + src_w * 4];
        let drow = &mut out[y * dst_w * 3..(y + 1) * dst_w * 3];
        for x in 0..dst_w {
            let sx = (x * src_w) / dst_w;
            let si = sx * 4;
            let di = x * 3;
            drow[di] = srow[si + 2];
            drow[di + 1] = srow[si + 1];
            drow[di + 2] = srow[si];
        }
    }
}

/// Active OS screen capturer yielding RGB24 frames scaled to `(dst_w, dst_h)`.
pub struct ScreenCapture {
    backend: Backend,
    src_w: u32,
    src_h: u32,
}

enum Backend {
    #[cfg(target_os = "linux")]
    LinuxX11(linux_x11::X11Capturer),
    #[cfg(target_os = "linux")]
    LinuxWayland(crate::wayland_portal::WaylandCapturer),
    #[cfg(windows)]
    WindowsGdi(windows_gdi::GdiCapturer),
    #[cfg(not(any(target_os = "linux", windows)))]
    Unsupported,
}

impl ScreenCapture {
    /// Tries to open the primary desktop screen for capture. Returns `Err` when
    /// no display server is reachable (e.g. headless CI).
    pub fn open() -> Result<Self, String> {
        let default_src = CaptureSource {
            id: "desktop".to_owned(),
            label: "Tela principal".to_owned(),
            detail: String::new(),
            kind: CaptureSourceKind::Desktop,
        };
        Self::open_source(&default_src, 1080)
    }

    /// Opens a specific monitor, window, desktop, or Wayland portal source.
    pub fn open_source(source: &CaptureSource, max_height: u32) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        {
            match &source.kind {
                CaptureSourceKind::WaylandPortal => {
                    let cap = crate::wayland_portal::WaylandCapturer::open(max_height)?;
                    let (src_w, src_h) = cap.dimensions();
                    Ok(Self {
                        backend: Backend::LinuxWayland(cap),
                        src_w,
                        src_h,
                    })
                }
                CaptureSourceKind::Desktop => {
                    let cap = linux_x11::X11Capturer::open()?;
                    let (src_w, src_h) = cap.dimensions();
                    Ok(Self {
                        backend: Backend::LinuxX11(cap),
                        src_w,
                        src_h,
                    })
                }
                CaptureSourceKind::Monitor {
                    x,
                    y,
                    width,
                    height,
                } => {
                    let cap = linux_x11::X11Capturer::open_region(*x, *y, *width, *height)?;
                    let (src_w, src_h) = cap.dimensions();
                    Ok(Self {
                        backend: Backend::LinuxX11(cap),
                        src_w,
                        src_h,
                    })
                }
                CaptureSourceKind::Window { xid } => {
                    let cap = linux_x11::X11Capturer::open_window(*xid)?;
                    let (src_w, src_h) = cap.dimensions();
                    Ok(Self {
                        backend: Backend::LinuxX11(cap),
                        src_w,
                        src_h,
                    })
                }
            }
        }
        #[cfg(windows)]
        {
            let _ = max_height;
            let cap = match &source.kind {
                CaptureSourceKind::Monitor {
                    x,
                    y,
                    width,
                    height,
                } => windows_gdi::GdiCapturer::open_region(*x, *y, *width, *height)?,
                CaptureSourceKind::Window { xid } => windows_gdi::GdiCapturer::open_window(*xid)?,
                CaptureSourceKind::Desktop | CaptureSourceKind::WaylandPortal => {
                    windows_gdi::GdiCapturer::open()?
                }
            };
            let (src_w, src_h) = cap.dimensions();
            Ok(Self {
                backend: Backend::WindowsGdi(cap),
                src_w,
                src_h,
            })
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (source, max_height, Backend::Unsupported);
            Err("captura de tela nativa não suportada neste sistema".to_owned())
        }
    }

    pub fn source_dimensions(&self) -> (u32, u32) {
        (self.src_w, self.src_h)
    }

    pub fn backend_name(&self) -> &'static str {
        match &self.backend {
            #[cfg(target_os = "linux")]
            Backend::LinuxX11(c) => c.backend_name(),
            #[cfg(target_os = "linux")]
            Backend::LinuxWayland(_) => "Wayland Portal · PipeWire",
            #[cfg(windows)]
            Backend::WindowsGdi(c) => c.backend_name(),
            #[cfg(not(any(target_os = "linux", windows)))]
            Backend::Unsupported => "indisponível",
        }
    }

    /// Captures one screen frame and writes RGB24 pixels scaled to `(dst_w, dst_h)`
    /// into `rgb_out` (reusing its allocation).
    pub fn capture_rgb(
        &mut self,
        dst_w: u32,
        dst_h: u32,
        rgb_out: &mut Vec<u8>,
    ) -> Result<(), String> {
        match &mut self.backend {
            #[cfg(target_os = "linux")]
            Backend::LinuxX11(c) => c.capture_rgb(dst_w as usize, dst_h as usize, rgb_out),
            #[cfg(target_os = "linux")]
            Backend::LinuxWayland(c) => c.capture_rgb(dst_w as usize, dst_h as usize, rgb_out),
            #[cfg(windows)]
            Backend::WindowsGdi(c) => c.capture_rgb(dst_w as usize, dst_h as usize, rgb_out),
            #[cfg(not(any(target_os = "linux", windows)))]
            Backend::Unsupported => Err("captura indisponível".to_owned()),
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_x11 {
    use std::ffi::{c_char, c_int, c_long, c_uchar, c_uint, c_ulong, c_void, CStr};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::{bgra_to_rgb_scaled, CaptureSource, CaptureSourceKind};

    const RTLD_NOW: c_int = 2;
    const ZPIXMAP: c_int = 2;
    const ALL_PLANES: c_ulong = !0;
    const IPC_PRIVATE: c_int = 0;
    const IPC_CREAT: c_int = 0o1000;
    const IPC_RMID: c_int = 0;
    const IS_VIEWABLE: c_int = 2;
    const ANY_PROPERTY_TYPE: c_ulong = 0;

    static X11_HAD_ERROR: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn silent_x11_error_handler(_dpy: *mut c_void, _err: *mut c_void) -> c_int {
        X11_HAD_ERROR.store(true, Ordering::Relaxed);
        0
    }

    #[repr(C)]
    struct XRRMonitorInfo {
        name: c_ulong,
        primary: c_int,
        automatic: c_int,
        noutput: c_int,
        x: c_int,
        y: c_int,
        width: c_int,
        height: c_int,
        mwidth: c_int,
        mheight: c_int,
        outputs: *mut c_ulong,
    }

    #[repr(C)]
    struct XWindowAttributes {
        x: c_int,
        y: c_int,
        width: c_int,
        height: c_int,
        border_width: c_int,
        depth: c_int,
        visual: *mut c_void,
        root: c_ulong,
        class: c_int,
        bit_gravity: c_int,
        win_gravity: c_int,
        backing_store: c_int,
        backing_planes: c_ulong,
        backing_pixel: c_ulong,
        save_under: c_int,
        colormap: c_ulong,
        map_installed: c_int,
        map_state: c_int,
        all_event_masks: c_long,
        your_event_mask: c_long,
        do_not_propagate_mask: c_long,
        override_redirect: c_int,
        screen: *mut c_void,
    }

    #[repr(C)]
    struct XImage {
        width: c_int,
        height: c_int,
        xoffset: c_int,
        format: c_int,
        data: *mut c_char,
        byte_order: c_int,
        bitmap_unit: c_int,
        bitmap_bit_order: c_int,
        bitmap_pad: c_int,
        depth: c_int,
        bytes_per_line: c_int,
        bits_per_pixel: c_int,
        red_mask: c_ulong,
        green_mask: c_ulong,
        blue_mask: c_ulong,
        obdata: *mut c_void,
    }

    #[repr(C)]
    struct XShmSegmentInfo {
        shmseg: c_ulong,
        shmid: c_int,
        shmaddr: *mut c_char,
        read_only: c_int,
    }

    extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
        fn shmget(key: c_int, size: usize, shmflg: c_int) -> c_int;
        fn shmat(shmid: c_int, shmaddr: *const c_void, shmflg: c_int) -> *mut c_void;
        fn shmdt(shmaddr: *const c_void) -> c_int;
        fn shmctl(shmid: c_int, cmd: c_int, buf: *mut c_void) -> c_int;
    }

    type FnXOpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type FnXCloseDisplay = unsafe extern "C" fn(*mut c_void) -> c_int;
    type FnXDefaultScreen = unsafe extern "C" fn(*mut c_void) -> c_int;
    type FnXDefaultRootWindow = unsafe extern "C" fn(*mut c_void) -> c_ulong;
    type FnXDisplayWidth = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
    type FnXDisplayHeight = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
    type FnXDefaultVisual = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void;
    type FnXDefaultDepth = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
    type FnXSync = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
    type FnXGetImage = unsafe extern "C" fn(
        *mut c_void,
        c_ulong,
        c_int,
        c_int,
        c_uint,
        c_uint,
        c_ulong,
        c_int,
    ) -> *mut XImage;
    type FnXDestroyImage = unsafe extern "C" fn(*mut XImage) -> c_int;
    type FnXFree = unsafe extern "C" fn(*mut c_void) -> c_int;
    type FnXInternAtom = unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> c_ulong;
    type FnXGetAtomName = unsafe extern "C" fn(*mut c_void, c_ulong) -> *mut c_char;
    type FnXGetWindowProperty = unsafe extern "C" fn(
        *mut c_void,
        c_ulong,
        c_ulong,
        c_long,
        c_long,
        c_int,
        c_ulong,
        *mut c_ulong,
        *mut c_int,
        *mut c_ulong,
        *mut c_ulong,
        *mut *mut c_uchar,
    ) -> c_int;
    type FnXGetWindowAttributes =
        unsafe extern "C" fn(*mut c_void, c_ulong, *mut XWindowAttributes) -> c_int;
    type FnXSetErrorHandler = unsafe extern "C" fn(
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int>,
    ) -> *mut c_void;

    type FnXRRGetMonitors =
        unsafe extern "C" fn(*mut c_void, c_ulong, c_int, *mut c_int) -> *mut XRRMonitorInfo;
    type FnXRRFreeMonitors = unsafe extern "C" fn(*mut XRRMonitorInfo);

    type FnXShmQueryExtension = unsafe extern "C" fn(*mut c_void) -> c_int;
    type FnXShmCreateImage = unsafe extern "C" fn(
        *mut c_void,
        *mut c_void,
        c_uint,
        c_int,
        *mut c_char,
        *mut XShmSegmentInfo,
        c_uint,
        c_uint,
    ) -> *mut XImage;
    type FnXShmAttach = unsafe extern "C" fn(*mut c_void, *mut XShmSegmentInfo) -> c_int;
    type FnXShmDetach = unsafe extern "C" fn(*mut c_void, *mut XShmSegmentInfo) -> c_int;
    type FnXShmGetImage =
        unsafe extern "C" fn(*mut c_void, c_ulong, *mut XImage, c_int, c_int, c_ulong) -> c_int;

    struct ShmState {
        xext: *mut c_void,
        image: *mut XImage,
        info: Box<XShmSegmentInfo>,
        shm_len: usize,
        shm_get_image: FnXShmGetImage,
        shm_detach: FnXShmDetach,
    }

    pub struct X11Capturer {
        x11: *mut c_void,
        display: *mut c_void,
        drawable: c_ulong,
        src_x: i32,
        src_y: i32,
        width: u32,
        height: u32,
        is_window: bool,
        shm: Option<ShmState>,
        x_close_display: FnXCloseDisplay,
        x_sync: FnXSync,
        x_get_image: FnXGetImage,
        x_destroy_image: FnXDestroyImage,
        x_get_win_attrs: Option<FnXGetWindowAttributes>,
    }

    /// Enumerates physical XRandR monitors, the full desktop, and open X11
    /// windows (`_NET_CLIENT_LIST`). Returns empty when no X11 display is reachable.
    pub fn list_sources() -> Vec<CaptureSource> {
        // SAFETY: dynamic loading of standard X11 / XRandR shared libraries.
        unsafe {
            let x11 = dlopen(c"libX11.so.6".as_ptr(), RTLD_NOW);
            if x11.is_null() {
                return Vec::new();
            }
            let Ok(x_open) = sym::<FnXOpenDisplay>(x11, b"XOpenDisplay\0") else {
                dlclose(x11);
                return Vec::new();
            };
            let Ok(x_close) = sym::<FnXCloseDisplay>(x11, b"XCloseDisplay\0") else {
                dlclose(x11);
                return Vec::new();
            };
            let Ok(x_default_screen) = sym::<FnXDefaultScreen>(x11, b"XDefaultScreen\0") else {
                dlclose(x11);
                return Vec::new();
            };
            let Ok(x_default_root) = sym::<FnXDefaultRootWindow>(x11, b"XDefaultRootWindow\0")
            else {
                dlclose(x11);
                return Vec::new();
            };
            let Ok(x_display_w) = sym::<FnXDisplayWidth>(x11, b"XDisplayWidth\0") else {
                dlclose(x11);
                return Vec::new();
            };
            let Ok(x_display_h) = sym::<FnXDisplayHeight>(x11, b"XDisplayHeight\0") else {
                dlclose(x11);
                return Vec::new();
            };
            let display = x_open(null());
            if display.is_null() {
                dlclose(x11);
                return Vec::new();
            }
            if let Ok(set_err) = sym::<FnXSetErrorHandler>(x11, b"XSetErrorHandler\0") {
                set_err(Some(silent_x11_error_handler));
            }

            let screen = x_default_screen(display);
            let root = x_default_root(display);
            let root_w = x_display_w(display, screen).max(0) as u32;
            let root_h = x_display_h(display, screen).max(0) as u32;

            let mut out = Vec::new();
            let mut monitor_count = 0usize;

            // 1. XRandR physical monitors (libXrandr.so.2)
            let xrandr = dlopen(c"libXrandr.so.2".as_ptr(), RTLD_NOW);
            if !xrandr.is_null() {
                if let (Ok(get_mon), Ok(free_mon), Ok(get_atom_name), Ok(x_free)) = (
                    sym::<FnXRRGetMonitors>(xrandr, b"XRRGetMonitors\0"),
                    sym::<FnXRRFreeMonitors>(xrandr, b"XRRFreeMonitors\0"),
                    sym::<FnXGetAtomName>(x11, b"XGetAtomName\0"),
                    sym::<FnXFree>(x11, b"XFree\0"),
                ) {
                    let mut n: c_int = 0;
                    let ptr = get_mon(display, root, 1, &mut n);
                    if !ptr.is_null() && n > 0 {
                        let slice = std::slice::from_raw_parts(ptr, n as usize);
                        for (idx, m) in slice.iter().enumerate() {
                            if m.width <= 0 || m.height <= 0 {
                                continue;
                            }
                            let name_ptr = get_atom_name(display, m.name);
                            let name = if name_ptr.is_null() {
                                format!("Monitor {}", idx + 1)
                            } else {
                                let s = CStr::from_ptr(name_ptr).to_string_lossy().into_owned();
                                x_free(name_ptr.cast());
                                s
                            };
                            let primary_tag = if m.primary != 0 { " · Principal" } else { "" };
                            out.push(CaptureSource {
                                id: format!("mon:{idx}"),
                                label: format!("Monitor {} ({name}){primary_tag}", idx + 1),
                                detail: format!("{}×{} · X11 SHM", m.width, m.height),
                                kind: CaptureSourceKind::Monitor {
                                    x: m.x,
                                    y: m.y,
                                    width: m.width as u32,
                                    height: m.height as u32,
                                },
                            });
                            monitor_count += 1;
                        }
                        free_mon(ptr);
                    }
                }
                // Note: close display before dlclose(xrandr) just like libXext.
            }

            if root_w > 0 && root_h > 0 && monitor_count != 1 {
                out.push(CaptureSource {
                    id: "desktop".to_owned(),
                    label: if monitor_count > 1 {
                        "Todas as telas (área inteira)".to_owned()
                    } else {
                        "Tela inteira".to_owned()
                    },
                    detail: format!("{root_w}×{root_h} · X11 SHM"),
                    kind: CaptureSourceKind::Desktop,
                });
            }

            // 2. Open viewable top-level windows (_NET_CLIENT_LIST)
            if let (Ok(intern), Ok(get_prop), Ok(get_attrs), Ok(x_free)) = (
                sym::<FnXInternAtom>(x11, b"XInternAtom\0"),
                sym::<FnXGetWindowProperty>(x11, b"XGetWindowProperty\0"),
                sym::<FnXGetWindowAttributes>(x11, b"XGetWindowAttributes\0"),
                sym::<FnXFree>(x11, b"XFree\0"),
            ) {
                let atom_clients = intern(display, c"_NET_CLIENT_LIST".as_ptr(), 1);
                let atom_wm_name = intern(display, c"_NET_WM_NAME".as_ptr(), 1);
                let atom_legacy_name = intern(display, c"WM_NAME".as_ptr(), 1);
                if atom_clients != 0 {
                    let mut actual_type: c_ulong = 0;
                    let mut actual_fmt: c_int = 0;
                    let mut nitems: c_ulong = 0;
                    let mut bytes_after: c_ulong = 0;
                    let mut prop: *mut c_uchar = null_mut();
                    let ok = get_prop(
                        display,
                        root,
                        atom_clients,
                        0,
                        256,
                        0,
                        ANY_PROPERTY_TYPE,
                        &mut actual_type,
                        &mut actual_fmt,
                        &mut nitems,
                        &mut bytes_after,
                        &mut prop,
                    );
                    if ok == 0 && !prop.is_null() && actual_fmt == 32 && nitems > 0 {
                        let wins = std::slice::from_raw_parts(
                            prop.cast::<c_ulong>(),
                            (nitems as usize).min(64),
                        );
                        let mut added = 0usize;
                        for &win in wins {
                            if added >= 24 {
                                break;
                            }
                            let mut attrs: XWindowAttributes = std::mem::zeroed();
                            X11_HAD_ERROR.store(false, Ordering::Relaxed);
                            if get_attrs(display, win, &mut attrs) == 0
                                || X11_HAD_ERROR.load(Ordering::Relaxed)
                            {
                                continue;
                            }
                            if attrs.map_state != IS_VIEWABLE
                                || attrs.width < 120
                                || attrs.height < 80
                            {
                                continue;
                            }
                            let title = read_window_title(
                                display,
                                win,
                                atom_wm_name,
                                atom_legacy_name,
                                get_prop,
                                x_free,
                            );
                            let Some(title) = title else {
                                continue;
                            };
                            if title.is_empty() || title.starts_with("CPX Call") {
                                continue;
                            }
                            let short: String = title.chars().take(42).collect();
                            out.push(CaptureSource {
                                id: format!("win:{win}"),
                                label: short,
                                detail: format!("Janela · {}×{}", attrs.width, attrs.height),
                                kind: CaptureSourceKind::Window { xid: win },
                            });
                            added += 1;
                        }
                        x_free(prop.cast());
                    }
                }
            }

            x_close(display);
            if !xrandr.is_null() {
                dlclose(xrandr);
            }
            dlclose(x11);
            out
        }
    }

    unsafe fn read_window_title(
        display: *mut c_void,
        win: c_ulong,
        atom_net_wm_name: c_ulong,
        atom_wm_name: c_ulong,
        get_prop: FnXGetWindowProperty,
        x_free: FnXFree,
    ) -> Option<String> {
        for atom in [atom_net_wm_name, atom_wm_name] {
            if atom == 0 {
                continue;
            }
            let mut actual_type: c_ulong = 0;
            let mut actual_fmt: c_int = 0;
            let mut nitems: c_ulong = 0;
            let mut bytes_after: c_ulong = 0;
            let mut prop: *mut c_uchar = null_mut();
            let rc = get_prop(
                display,
                win,
                atom,
                0,
                128,
                0,
                ANY_PROPERTY_TYPE,
                &mut actual_type,
                &mut actual_fmt,
                &mut nitems,
                &mut bytes_after,
                &mut prop,
            );
            if rc == 0 && !prop.is_null() && actual_fmt == 8 && nitems > 0 {
                let bytes = std::slice::from_raw_parts(prop, nitems as usize);
                let text = String::from_utf8_lossy(bytes)
                    .trim_matches('\0')
                    .trim()
                    .to_owned();
                x_free(prop.cast());
                if !text.is_empty() {
                    return Some(text);
                }
            } else if !prop.is_null() {
                x_free(prop.cast());
            }
        }
        None
    }

    // SAFETY: `X11Capturer` owns its private X11 `Display` connection and is
    // moved to the single capture thread before capturing frames.
    unsafe impl Send for X11Capturer {}

    unsafe fn sym<T: Copy>(lib: *mut c_void, name: &[u8]) -> Result<T, String> {
        let ptr = dlsym(lib, name.as_ptr().cast());
        if ptr.is_null() {
            let label = std::str::from_utf8(&name[..name.len().saturating_sub(1)]).unwrap_or("?");
            return Err(format!("símbolo X11 ausente: {label}"));
        }
        Ok(std::mem::transmute_copy(&ptr))
    }

    impl X11Capturer {
        pub fn open() -> Result<Self, String> {
            Self::open_internal(None, None)
        }

        pub fn open_region(x: i32, y: i32, width: u32, height: u32) -> Result<Self, String> {
            Self::open_internal(Some((x, y, width, height)), None)
        }

        pub fn open_window(xid: u64) -> Result<Self, String> {
            Self::open_internal(None, Some(xid as c_ulong))
        }

        fn open_internal(
            region: Option<(i32, i32, u32, u32)>,
            window: Option<c_ulong>,
        ) -> Result<Self, String> {
            // SAFETY: dynamic loading of standard system X11 libraries.
            unsafe {
                let x11 = dlopen(c"libX11.so.6".as_ptr(), RTLD_NOW);
                if x11.is_null() {
                    return Err("libX11.so.6 não encontrada".to_owned());
                }

                let x_open: FnXOpenDisplay = match sym(x11, b"XOpenDisplay\0") {
                    Ok(f) => f,
                    Err(e) => {
                        dlclose(x11);
                        return Err(e);
                    }
                };
                let x_close_display: FnXCloseDisplay = match sym(x11, b"XCloseDisplay\0") {
                    Ok(f) => f,
                    Err(e) => {
                        dlclose(x11);
                        return Err(e);
                    }
                };
                let x_default_screen: FnXDefaultScreen = match sym(x11, b"XDefaultScreen\0") {
                    Ok(f) => f,
                    Err(e) => {
                        dlclose(x11);
                        return Err(e);
                    }
                };
                let x_default_root: FnXDefaultRootWindow = match sym(x11, b"XDefaultRootWindow\0") {
                    Ok(f) => f,
                    Err(e) => {
                        dlclose(x11);
                        return Err(e);
                    }
                };
                let x_display_width: FnXDisplayWidth = match sym(x11, b"XDisplayWidth\0") {
                    Ok(f) => f,
                    Err(e) => {
                        dlclose(x11);
                        return Err(e);
                    }
                };
                let x_display_height: FnXDisplayHeight = match sym(x11, b"XDisplayHeight\0") {
                    Ok(f) => f,
                    Err(e) => {
                        dlclose(x11);
                        return Err(e);
                    }
                };
                let x_default_visual: FnXDefaultVisual = match sym(x11, b"XDefaultVisual\0") {
                    Ok(f) => f,
                    Err(e) => {
                        dlclose(x11);
                        return Err(e);
                    }
                };
                let x_default_depth: FnXDefaultDepth = match sym(x11, b"XDefaultDepth\0") {
                    Ok(f) => f,
                    Err(e) => {
                        dlclose(x11);
                        return Err(e);
                    }
                };
                let x_sync: FnXSync = match sym(x11, b"XSync\0") {
                    Ok(f) => f,
                    Err(e) => {
                        dlclose(x11);
                        return Err(e);
                    }
                };
                let x_get_image: FnXGetImage = match sym(x11, b"XGetImage\0") {
                    Ok(f) => f,
                    Err(e) => {
                        dlclose(x11);
                        return Err(e);
                    }
                };
                let x_destroy_image: FnXDestroyImage = match sym(x11, b"XDestroyImage\0") {
                    Ok(f) => f,
                    Err(e) => {
                        dlclose(x11);
                        return Err(e);
                    }
                };
                let x_get_win_attrs =
                    sym::<FnXGetWindowAttributes>(x11, b"XGetWindowAttributes\0").ok();

                let display = x_open(null());
                if display.is_null() {
                    dlclose(x11);
                    return Err("DISPLAY X11 indisponível".to_owned());
                }
                if let Ok(set_err) = sym::<FnXSetErrorHandler>(x11, b"XSetErrorHandler\0") {
                    set_err(Some(silent_x11_error_handler));
                }

                let screen = x_default_screen(display);
                let root = x_default_root(display);
                let root_w = x_display_width(display, screen);
                let root_h = x_display_height(display, screen);
                if root_w <= 0 || root_h <= 0 {
                    x_close_display(display);
                    dlclose(x11);
                    return Err("resolução X11 inválida".to_owned());
                }

                let (drawable, src_x, src_y, width, height, is_window) = if let Some(win) = window {
                    let Some(get_attrs) = x_get_win_attrs else {
                        x_close_display(display);
                        dlclose(x11);
                        return Err("XGetWindowAttributes indisponível".to_owned());
                    };
                    let mut attrs: XWindowAttributes = std::mem::zeroed();
                    X11_HAD_ERROR.store(false, Ordering::Relaxed);
                    if get_attrs(display, win, &mut attrs) == 0
                        || X11_HAD_ERROR.load(Ordering::Relaxed)
                        || attrs.width <= 0
                        || attrs.height <= 0
                    {
                        x_close_display(display);
                        dlclose(x11);
                        return Err("janela selecionada não está mais acessível".to_owned());
                    }
                    (win, 0, 0, attrs.width as u32, attrs.height as u32, true)
                } else if let Some((rx, ry, rw, rh)) = region {
                    let clamped_x = rx.clamp(0, root_w.saturating_sub(2));
                    let clamped_y = ry.clamp(0, root_h.saturating_sub(2));
                    let max_w = (root_w - clamped_x).max(2) as u32;
                    let max_h = (root_h - clamped_y).max(2) as u32;
                    (
                        root,
                        clamped_x,
                        clamped_y,
                        rw.clamp(2, max_w),
                        rh.clamp(2, max_h),
                        false,
                    )
                } else {
                    (root, 0, 0, root_w as u32, root_h as u32, false)
                };

                let visual = x_default_visual(display, screen);
                let depth = x_default_depth(display, screen);
                let shm = if is_window {
                    None // Windows can resize dynamically; XGetImage handles resizes safely.
                } else {
                    try_open_shm(
                        display,
                        visual,
                        depth as c_uint,
                        width as c_uint,
                        height as c_uint,
                        x_sync,
                        x_destroy_image,
                    )
                };

                Ok(Self {
                    x11,
                    display,
                    drawable,
                    src_x,
                    src_y,
                    width,
                    height,
                    is_window,
                    shm,
                    x_close_display,
                    x_sync,
                    x_get_image,
                    x_destroy_image,
                    x_get_win_attrs,
                })
            }
        }

        pub fn dimensions(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        pub fn backend_name(&self) -> &'static str {
            if self.is_window {
                "X11 Janela"
            } else if self.shm.is_some() {
                "X11 SHM"
            } else {
                "X11"
            }
        }

        pub fn capture_rgb(
            &mut self,
            dst_w: usize,
            dst_h: usize,
            rgb_out: &mut Vec<u8>,
        ) -> Result<(), String> {
            // SAFETY: X11 display and SHM/XImage pointers are owned by `self`.
            unsafe {
                if self.is_window {
                    if let Some(get_attrs) = self.x_get_win_attrs {
                        let mut attrs: XWindowAttributes = std::mem::zeroed();
                        X11_HAD_ERROR.store(false, Ordering::Relaxed);
                        if get_attrs(self.display, self.drawable, &mut attrs) == 0
                            || X11_HAD_ERROR.load(Ordering::Relaxed)
                            || attrs.map_state != IS_VIEWABLE
                            || attrs.width <= 0
                            || attrs.height <= 0
                        {
                            return Err("janela minimizada ou fechada".to_owned());
                        }
                        self.width = attrs.width as u32;
                        self.height = attrs.height as u32;
                    }
                }

                if let Some(shm) = self.shm.as_mut() {
                    X11_HAD_ERROR.store(false, Ordering::Relaxed);
                    let ok = (shm.shm_get_image)(
                        self.display,
                        self.drawable,
                        shm.image,
                        self.src_x,
                        self.src_y,
                        ALL_PLANES,
                    );
                    if ok != 0 && !X11_HAD_ERROR.load(Ordering::Relaxed) {
                        let img = &*shm.image;
                        if img.bits_per_pixel == 32 && img.bytes_per_line > 0 {
                            let stride = img.bytes_per_line as usize;
                            let bytes = std::slice::from_raw_parts(
                                shm.info.shmaddr.cast::<u8>(),
                                shm.shm_len,
                            );
                            bgra_to_rgb_scaled(
                                bytes,
                                self.width as usize,
                                self.height as usize,
                                stride,
                                dst_w,
                                dst_h,
                                rgb_out,
                            );
                            return Ok(());
                        }
                    }
                }

                X11_HAD_ERROR.store(false, Ordering::Relaxed);
                let img_ptr = (self.x_get_image)(
                    self.display,
                    self.drawable,
                    self.src_x,
                    self.src_y,
                    self.width as c_uint,
                    self.height as c_uint,
                    ALL_PLANES,
                    ZPIXMAP,
                );
                if img_ptr.is_null() || X11_HAD_ERROR.load(Ordering::Relaxed) {
                    if !img_ptr.is_null() {
                        (self.x_destroy_image)(img_ptr);
                    }
                    return Err("XGetImage falhou".to_owned());
                }
                let img = &*img_ptr;
                let res =
                    if img.bits_per_pixel == 32 && img.bytes_per_line > 0 && !img.data.is_null() {
                        let stride = img.bytes_per_line as usize;
                        let len = stride * self.height as usize;
                        let bytes = std::slice::from_raw_parts(img.data.cast::<u8>(), len);
                        bgra_to_rgb_scaled(
                            bytes,
                            self.width as usize,
                            self.height as usize,
                            stride,
                            dst_w,
                            dst_h,
                            rgb_out,
                        );
                        Ok(())
                    } else {
                        Err(format!(
                            "formato de pixel X11 não suportado ({} bpp)",
                            img.bits_per_pixel
                        ))
                    };
                (self.x_destroy_image)(img_ptr);
                res
            }
        }
    }

    impl Drop for X11Capturer {
        fn drop(&mut self) {
            // SAFETY: detach SHM, destroy the XImage, and close the X11 Display
            // BEFORE calling `dlclose(xext)` — `XShmQueryExtension` registers a
            // close-display hook inside `libXext.so.6` that runs during `XCloseDisplay`.
            unsafe {
                let xext = if let Some(mut shm) = self.shm.take() {
                    (shm.shm_detach)(self.display, shm.info.as_mut());
                    (self.x_sync)(self.display, 0);
                    (*shm.image).data = null_mut();
                    (self.x_destroy_image)(shm.image);
                    shmdt(shm.info.shmaddr.cast());
                    Some(shm.xext)
                } else {
                    None
                };
                (self.x_close_display)(self.display);
                if let Some(xext) = xext {
                    dlclose(xext);
                }
                dlclose(self.x11);
            }
        }
    }

    unsafe fn try_open_shm(
        display: *mut c_void,
        visual: *mut c_void,
        depth: c_uint,
        width: c_uint,
        height: c_uint,
        x_sync: FnXSync,
        x_destroy_image: FnXDestroyImage,
    ) -> Option<ShmState> {
        let xext = dlopen(c"libXext.so.6".as_ptr(), RTLD_NOW);
        if xext.is_null() {
            return None;
        }
        let query: FnXShmQueryExtension = sym(xext, b"XShmQueryExtension\0").ok()?;
        let create: FnXShmCreateImage = sym(xext, b"XShmCreateImage\0").ok()?;
        let attach: FnXShmAttach = sym(xext, b"XShmAttach\0").ok()?;
        let shm_detach: FnXShmDetach = sym(xext, b"XShmDetach\0").ok()?;
        let shm_get_image: FnXShmGetImage = sym(xext, b"XShmGetImage\0").ok()?;

        if query(display) == 0 {
            dlclose(xext);
            return None;
        }
        // Once `XShmQueryExtension` succeeds, libXext has registered a
        // close-display hook on `display`, so never `dlclose(xext)` before
        // `XCloseDisplay` runs.

        let mut info = Box::new(XShmSegmentInfo {
            shmseg: 0,
            shmid: -1,
            shmaddr: null_mut(),
            read_only: 0,
        });
        let image = create(
            display,
            visual,
            depth,
            ZPIXMAP,
            null_mut(),
            info.as_mut(),
            width,
            height,
        );
        if image.is_null() {
            return None;
        }
        let img = &mut *image;
        if img.bits_per_pixel != 32 || img.bytes_per_line <= 0 || img.height <= 0 {
            x_destroy_image(image);
            return None;
        }
        let shm_len = (img.bytes_per_line as usize).checked_mul(img.height as usize)?;
        let shmid = shmget(IPC_PRIVATE, shm_len, IPC_CREAT | 0o600);
        if shmid < 0 {
            x_destroy_image(image);
            return None;
        }
        let addr = shmat(shmid, null(), 0);
        if addr == (-1isize as *mut c_void) {
            shmctl(shmid, IPC_RMID, null_mut());
            x_destroy_image(image);
            return None;
        }
        info.shmid = shmid;
        info.shmaddr = addr.cast();
        img.data = info.shmaddr;

        if attach(display, info.as_mut()) == 0 {
            shmctl(shmid, IPC_RMID, null_mut());
            img.data = null_mut();
            x_destroy_image(image);
            shmdt(addr);
            return None;
        }
        x_sync(display, 0);
        // Mark segment for automatic kernel cleanup as soon as both sides detach.
        shmctl(shmid, IPC_RMID, null_mut());

        Some(ShmState {
            xext,
            image,
            info,
            shm_len,
            shm_get_image,
            shm_detach,
        })
    }
}

#[cfg(windows)]
mod windows_gdi {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    use super::{bgra_to_rgb_scaled, CaptureSource, CaptureSourceKind};

    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const SRCCOPY: u32 = 0x00CC_0020;
    const CAPTUREBLT: u32 = 0x4000_0000;
    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;
    const MONITORINFOF_PRIMARY: u32 = 1;
    const PW_RENDERFULLCONTENT: u32 = 2;
    const DWMWA_CLOAKED: u32 = 14;
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_TOOLWINDOW: i32 = 0x0000_0080;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct MonitorInfo {
        cb_size: u32,
        rc_monitor: Rect,
        rc_work: Rect,
        dw_flags: u32,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [u32; 1],
    }

    type MonitorEnumProc =
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut Rect, isize) -> i32;
    type WndEnumProc = unsafe extern "system" fn(*mut c_void, isize) -> i32;

    #[link(name = "user32")]
    extern "system" {
        fn GetSystemMetrics(index: i32) -> i32;
        fn GetDC(hwnd: *mut c_void) -> *mut c_void;
        fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
        fn EnumDisplayMonitors(
            hdc: *mut c_void,
            lprc_clip: *const Rect,
            lpfn_enum: MonitorEnumProc,
            dw_data: isize,
        ) -> i32;
        fn GetMonitorInfoW(hmonitor: *mut c_void, lpmi: *mut MonitorInfo) -> i32;
        fn EnumWindows(lp_enum_func: WndEnumProc, lparam: isize) -> i32;
        fn IsWindow(hwnd: *mut c_void) -> i32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn IsIconic(hwnd: *mut c_void) -> i32;
        fn GetWindowTextLengthW(hwnd: *mut c_void) -> i32;
        fn GetWindowTextW(hwnd: *mut c_void, lp_string: *mut u16, max_count: i32) -> i32;
        fn GetWindowLongW(hwnd: *mut c_void, index: i32) -> i32;
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn PrintWindow(hwnd: *mut c_void, hdc_blt: *mut c_void, flags: u32) -> i32;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmGetWindowAttribute(
            hwnd: *mut c_void,
            dw_attribute: u32,
            pv_attribute: *mut c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
        fn CreateCompatibleBitmap(hdc: *mut c_void, w: i32, h: i32) -> *mut c_void;
        fn SelectObject(hdc: *mut c_void, obj: *mut c_void) -> *mut c_void;
        fn BitBlt(
            hdc: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            hdc_src: *mut c_void,
            x1: i32,
            y1: i32,
            rop: u32,
        ) -> i32;
        fn GetDIBits(
            hdc: *mut c_void,
            hbm: *mut c_void,
            start: u32,
            lines: u32,
            bits: *mut c_void,
            bmi: *mut BitmapInfo,
            usage: u32,
        ) -> i32;
        fn DeleteObject(obj: *mut c_void) -> i32;
        fn DeleteDC(hdc: *mut c_void) -> i32;
    }

    struct RawMonitor {
        hmonitor: usize,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        primary: bool,
    }

    unsafe extern "system" fn enum_monitor_cb(
        hmon: *mut c_void,
        _hdc: *mut c_void,
        _rect: *mut Rect,
        data: isize,
    ) -> i32 {
        let out = &mut *(data as *mut Vec<RawMonitor>);
        let mut info = MonitorInfo {
            cb_size: std::mem::size_of::<MonitorInfo>() as u32,
            rc_monitor: Rect::default(),
            rc_work: Rect::default(),
            dw_flags: 0,
        };
        if GetMonitorInfoW(hmon, &mut info) != 0 {
            let w = (info.rc_monitor.right - info.rc_monitor.left).max(0) as u32;
            let h = (info.rc_monitor.bottom - info.rc_monitor.top).max(0) as u32;
            if w >= 64 && h >= 64 {
                out.push(RawMonitor {
                    hmonitor: hmon as usize,
                    x: info.rc_monitor.left,
                    y: info.rc_monitor.top,
                    w,
                    h,
                    primary: (info.dw_flags & MONITORINFOF_PRIMARY) != 0,
                });
            }
        }
        1
    }

    struct WindowEnumState {
        own_pid: u32,
        out: Vec<CaptureSource>,
    }

    unsafe extern "system" fn enum_window_cb(hwnd: *mut c_void, data: isize) -> i32 {
        let state = &mut *(data as *mut WindowEnumState);
        if state.out.len() >= 32 {
            return 0;
        }
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return 1;
        }
        if (GetWindowLongW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW) != 0 {
            return 1;
        }
        let mut cloaked: u32 = 0;
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        if hr == 0 && cloaked != 0 {
            return 1;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || pid == state.own_pid {
            return 1;
        }
        let title_len = GetWindowTextLengthW(hwnd);
        if title_len <= 0 {
            return 1;
        }
        let mut buf = vec![0u16; (title_len as usize) + 1];
        let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if copied <= 0 {
            return 1;
        }
        let title = String::from_utf16_lossy(&buf[..copied as usize])
            .trim()
            .to_owned();
        if title.is_empty() || title == "Program Manager" {
            return 1;
        }
        let mut rect = Rect::default();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return 1;
        }
        let w = (rect.right - rect.left).max(0) as u32;
        let h = (rect.bottom - rect.top).max(0) as u32;
        if w < 120 || h < 80 {
            return 1;
        }
        let xid = hwnd as usize as u64;
        state.out.push(CaptureSource {
            id: format!("window:{xid}"),
            label: title,
            detail: format!("Janela · {w}×{h} · som isolado"),
            kind: CaptureSourceKind::Window { xid },
        });
        1
    }

    pub fn window_pid(xid: u64) -> Option<u32> {
        let hwnd = xid as usize as *mut c_void;
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        unsafe {
            if IsWindow(hwnd) == 0 {
                return None;
            }
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        (pid != 0).then_some(pid)
    }

    pub fn list_sources() -> Vec<CaptureSource> {
        let mut monitors: Vec<RawMonitor> = Vec::new();
        unsafe {
            EnumDisplayMonitors(
                null_mut(),
                std::ptr::null(),
                enum_monitor_cb,
                (&mut monitors as *mut Vec<RawMonitor>) as isize,
            );
        }
        monitors.sort_by_key(|m| !m.primary);

        let mut sources = Vec::new();
        for (idx, m) in monitors.iter().enumerate() {
            let num = idx + 1;
            let label = if m.primary {
                format!("Monitor {num} (principal)")
            } else {
                format!("Monitor {num}")
            };
            sources.push(CaptureSource {
                id: format!("monitor:{}", m.hmonitor),
                label,
                detail: format!("Tela · {}×{} · sem eco da call", m.w, m.h),
                kind: CaptureSourceKind::Monitor {
                    x: m.x,
                    y: m.y,
                    width: m.w,
                    height: m.h,
                },
            });
        }

        let mut wstate = WindowEnumState {
            own_pid: std::process::id(),
            out: Vec::new(),
        };
        unsafe {
            EnumWindows(
                enum_window_cb,
                (&mut wstate as *mut WindowEnumState) as isize,
            );
        }
        sources.extend(wstate.out);

        if sources.is_empty() {
            sources.push(CaptureSource {
                id: "desktop".to_owned(),
                label: "Tela principal".to_owned(),
                detail: "Windows GDI".to_owned(),
                kind: CaptureSourceKind::Desktop,
            });
        }
        sources
    }

    enum GdiTarget {
        Region { x: i32, y: i32 },
        Window(*mut c_void),
    }

    pub struct GdiCapturer {
        target: GdiTarget,
        screen_dc: *mut c_void,
        mem_dc: *mut c_void,
        bitmap: *mut c_void,
        prev_obj: *mut c_void,
        width: u32,
        height: u32,
        bgra: Vec<u8>,
    }

    // SAFETY: GDI handles are owned exclusively by this struct and used on one thread.
    unsafe impl Send for GdiCapturer {}

    impl GdiCapturer {
        pub fn open() -> Result<Self, String> {
            let w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
            let h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
            if w <= 0 || h <= 0 {
                return Err("tela principal indisponível".to_owned());
            }
            Self::open_region(0, 0, w as u32, h as u32)
        }

        pub fn open_region(x: i32, y: i32, width: u32, height: u32) -> Result<Self, String> {
            Self::open_internal(GdiTarget::Region { x, y }, width.max(2), height.max(2))
        }

        pub fn open_window(xid: u64) -> Result<Self, String> {
            let hwnd = xid as usize as *mut c_void;
            if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 {
                return Err("janela não encontrada ou fechada".to_owned());
            }
            let mut rect = Rect::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
                return Err("não deu para ler o tamanho da janela".to_owned());
            }
            let w = (rect.right - rect.left).max(2) as u32;
            let h = (rect.bottom - rect.top).max(2) as u32;
            Self::open_internal(GdiTarget::Window(hwnd), w, h)
        }

        fn open_internal(target: GdiTarget, w: u32, h: u32) -> Result<Self, String> {
            unsafe {
                let screen_dc = GetDC(null_mut());
                if screen_dc.is_null() {
                    return Err("GetDC falhou".to_owned());
                }
                let mem_dc = CreateCompatibleDC(screen_dc);
                if mem_dc.is_null() {
                    ReleaseDC(null_mut(), screen_dc);
                    return Err("CreateCompatibleDC falhou".to_owned());
                }
                let bitmap = CreateCompatibleBitmap(screen_dc, w as i32, h as i32);
                if bitmap.is_null() {
                    DeleteDC(mem_dc);
                    ReleaseDC(null_mut(), screen_dc);
                    return Err("CreateCompatibleBitmap falhou".to_owned());
                }
                let prev_obj = SelectObject(mem_dc, bitmap);
                Ok(Self {
                    target,
                    screen_dc,
                    mem_dc,
                    bitmap,
                    prev_obj,
                    width: w,
                    height: h,
                    bgra: vec![0u8; (w as usize) * (h as usize) * 4],
                })
            }
        }

        fn resize_bitmap(&mut self, w: u32, h: u32) -> Result<(), String> {
            let w = w.max(2);
            let h = h.max(2);
            if w == self.width && h == self.height {
                return Ok(());
            }
            unsafe {
                let new_bmp = CreateCompatibleBitmap(self.screen_dc, w as i32, h as i32);
                if new_bmp.is_null() {
                    return Err("CreateCompatibleBitmap (resize) falhou".to_owned());
                }
                SelectObject(self.mem_dc, new_bmp);
                DeleteObject(self.bitmap);
                self.bitmap = new_bmp;
                self.width = w;
                self.height = h;
                self.bgra.resize((w as usize) * (h as usize) * 4, 0);
            }
            Ok(())
        }

        pub fn dimensions(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        pub fn backend_name(&self) -> &'static str {
            match self.target {
                GdiTarget::Region { .. } => "Windows GDI · Monitor",
                GdiTarget::Window(_) => "Windows DWM · Janela",
            }
        }

        pub fn capture_rgb(
            &mut self,
            dst_w: usize,
            dst_h: usize,
            rgb_out: &mut Vec<u8>,
        ) -> Result<(), String> {
            unsafe {
                match self.target {
                    GdiTarget::Region { x, y } => {
                        if BitBlt(
                            self.mem_dc,
                            0,
                            0,
                            self.width as i32,
                            self.height as i32,
                            self.screen_dc,
                            x,
                            y,
                            SRCCOPY | CAPTUREBLT,
                        ) == 0
                        {
                            return Err("BitBlt falhou".to_owned());
                        }
                    }
                    GdiTarget::Window(hwnd) => {
                        if IsWindow(hwnd) == 0 {
                            return Err("a janela compartilhada foi fechada".to_owned());
                        }
                        if IsIconic(hwnd) != 0 {
                            return Err("janela minimizada".to_owned());
                        }
                        let mut rect = Rect::default();
                        if GetWindowRect(hwnd, &mut rect) == 0 {
                            return Err("GetWindowRect falhou".to_owned());
                        }
                        let w = (rect.right - rect.left).max(2) as u32;
                        let h = (rect.bottom - rect.top).max(2) as u32;
                        self.resize_bitmap(w, h)?;
                        if PrintWindow(hwnd, self.mem_dc, PW_RENDERFULLCONTENT) == 0
                            && BitBlt(
                                self.mem_dc,
                                0,
                                0,
                                self.width as i32,
                                self.height as i32,
                                self.screen_dc,
                                rect.left,
                                rect.top,
                                SRCCOPY | CAPTUREBLT,
                            ) == 0
                        {
                            return Err("PrintWindow/BitBlt falhou".to_owned());
                        }
                    }
                }
                let mut info = BitmapInfo {
                    bmi_header: BitmapInfoHeader {
                        bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                        bi_width: self.width as i32,
                        bi_height: -(self.height as i32), // top-down
                        bi_planes: 1,
                        bi_bit_count: 32,
                        bi_compression: BI_RGB,
                        bi_size_image: 0,
                        bi_x_pels_per_meter: 0,
                        bi_y_pels_per_meter: 0,
                        bi_clr_used: 0,
                        bi_clr_important: 0,
                    },
                    bmi_colors: [0],
                };
                let rows = GetDIBits(
                    self.mem_dc,
                    self.bitmap,
                    0,
                    self.height,
                    self.bgra.as_mut_ptr().cast(),
                    &mut info,
                    DIB_RGB_COLORS,
                );
                if rows == 0 {
                    return Err("GetDIBits falhou".to_owned());
                }
                bgra_to_rgb_scaled(
                    &self.bgra,
                    self.width as usize,
                    self.height as usize,
                    self.width as usize * 4,
                    dst_w,
                    dst_h,
                    rgb_out,
                );
                Ok(())
            }
        }
    }

    impl Drop for GdiCapturer {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.mem_dc, self.prev_obj);
                DeleteObject(self.bitmap);
                DeleteDC(self.mem_dc);
                ReleaseDC(null_mut(), self.screen_dc);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_dimensions_preserves_aspect_and_even_bounds() {
        assert_eq!(fit_dimensions(1920, 1080, 720), (1280, 720));
        assert_eq!(fit_dimensions(2560, 1080, 720), (1706, 720));
        assert_eq!(fit_dimensions(3840, 1080, 720), (1920, 540)); // dual-monitor capped at 1920w
        assert_eq!(fit_dimensions(2560, 1440, 1440), (2560, 1440)); // 1440p preserves full width
        assert_eq!(fit_dimensions(1366, 768, 1080), (1366, 768)); // never upscales
        assert_eq!(fit_dimensions(1365, 767, 1080), (1364, 766)); // always even
    }

    #[test]
    fn bgra_to_rgb_scales_and_swaps_channels() {
        // 2x2 BGRA image: top-left red, top-right green, bottom-left blue, bottom-right white
        let src = vec![
            0, 0, 255, 255, 0, 255, 0, 255, // row 0
            255, 0, 0, 255, 255, 255, 255, 255, // row 1
        ];
        let mut out = Vec::new();
        bgra_to_rgb_scaled(&src, 2, 2, 8, 2, 2, &mut out);
        assert_eq!(
            out,
            vec![
                255, 0, 0, 0, 255, 0, // row 0: R, G
                0, 0, 255, 255, 255, 255, // row 1: B, W
            ]
        );

        // Downscale 2x2 -> 1x1 picks (0,0) = red
        bgra_to_rgb_scaled(&src, 2, 2, 8, 1, 1, &mut out);
        assert_eq!(out, vec![255, 0, 0]);
    }

    #[test]
    fn list_capture_sources_returns_at_least_default_source() {
        let sources = list_capture_sources();
        assert!(!sources.is_empty());
        assert!(sources
            .iter()
            .all(|s| !s.id.is_empty() && !s.label.is_empty()));
    }

    #[test]
    fn captures_real_frame_when_display_is_available() {
        let Ok(mut cap) = ScreenCapture::open() else {
            return; // headless CI environment: skip live display capture
        };
        let (sw, sh) = cap.source_dimensions();
        let (dw, dh) = fit_dimensions(sw, sh, 720);
        let mut rgb = Vec::new();
        let t0 = std::time::Instant::now();
        cap.capture_rgb(dw, dh, &mut rgb).expect("capture_rgb");
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(rgb.len(), (dw * dh * 3) as usize);
        let non_zero = rgb.iter().any(|&b| b != 0);
        eprintln!(
            "live capture ({}) {sw}x{sh} -> {dw}x{dh} in {ms:.2} ms (non_zero={non_zero})",
            cap.backend_name()
        );
    }
}
