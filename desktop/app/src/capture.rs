//! Cross-platform real screen capture for the native `cpx-app` client.
//!
//! - **Linux:** dynamically loads `libX11.so.6` + `libXext.so.6` at runtime
//!   (zero `-dev` headers required) and uses MIT-SHM (`XShmGetImage`) for fast
//!   zero-socket-copy root-window capture, falling back to `XGetImage`.
//! - **Windows:** uses Win32 GDI (`BitBlt` + `GetDIBits` top-down 32-bit BGRX)
//!   via `user32`/`gdi32` with zero external crate dependencies.
//! - **Headless / unavailable:** returns `None` from [`ScreenCapture::open`] so
//!   the caller can fall back gracefully (e.g. in CI or Wayland without X11).

/// Computes an aspect-ratio-preserving target size capped at `max_height` (and
/// 1920 px width so dual-monitor virtual desktops stay fast to encode), never
/// upscaling and always returning even dimensions (required by H.264).
pub fn fit_dimensions(src_w: u32, src_h: u32, max_height: u32) -> (u32, u32) {
    let src_w = src_w.max(2);
    let src_h = src_h.max(2);
    let mut target_h = src_h.min(max_height.clamp(240, 2160));
    let mut target_w = ((src_w as u64 * target_h as u64) / src_h as u64).max(2) as u32;
    if target_w > 1920 {
        target_w = 1920;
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
    #[cfg(windows)]
    WindowsGdi(windows_gdi::GdiCapturer),
    #[cfg(not(any(target_os = "linux", windows)))]
    Unsupported,
}

impl ScreenCapture {
    /// Tries to open the primary desktop screen for capture. Returns `Err` when
    /// no display server is reachable (e.g. headless CI).
    pub fn open() -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        {
            let cap = linux_x11::X11Capturer::open()?;
            let (src_w, src_h) = cap.dimensions();
            Ok(Self {
                backend: Backend::LinuxX11(cap),
                src_w,
                src_h,
            })
        }
        #[cfg(windows)]
        {
            let cap = windows_gdi::GdiCapturer::open()?;
            let (src_w, src_h) = cap.dimensions();
            Ok(Self {
                backend: Backend::WindowsGdi(cap),
                src_w,
                src_h,
            })
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = Backend::Unsupported;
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
            #[cfg(windows)]
            Backend::WindowsGdi(_) => "Windows GDI",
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
            #[cfg(windows)]
            Backend::WindowsGdi(c) => c.capture_rgb(dst_w as usize, dst_h as usize, rgb_out),
            #[cfg(not(any(target_os = "linux", windows)))]
            Backend::Unsupported => Err("captura indisponível".to_owned()),
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_x11 {
    use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
    use std::ptr::{null, null_mut};

    use super::bgra_to_rgb_scaled;

    const RTLD_NOW: c_int = 2;
    const ZPIXMAP: c_int = 2;
    const ALL_PLANES: c_ulong = !0;
    const IPC_PRIVATE: c_int = 0;
    const IPC_CREAT: c_int = 0o1000;
    const IPC_RMID: c_int = 0;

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
        root: c_ulong,
        width: u32,
        height: u32,
        shm: Option<ShmState>,
        x_close_display: FnXCloseDisplay,
        x_sync: FnXSync,
        x_get_image: FnXGetImage,
        x_destroy_image: FnXDestroyImage,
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

                let display = x_open(null());
                if display.is_null() {
                    dlclose(x11);
                    return Err("DISPLAY X11 indisponível".to_owned());
                }

                let screen = x_default_screen(display);
                let root = x_default_root(display);
                let width = x_display_width(display, screen);
                let height = x_display_height(display, screen);
                if width <= 0 || height <= 0 {
                    x_close_display(display);
                    dlclose(x11);
                    return Err("resolução X11 inválida".to_owned());
                }

                let visual = x_default_visual(display, screen);
                let depth = x_default_depth(display, screen);
                let shm = try_open_shm(
                    display,
                    visual,
                    depth as c_uint,
                    width as c_uint,
                    height as c_uint,
                    x_sync,
                    x_destroy_image,
                );

                Ok(Self {
                    x11,
                    display,
                    root,
                    width: width as u32,
                    height: height as u32,
                    shm,
                    x_close_display,
                    x_sync,
                    x_get_image,
                    x_destroy_image,
                })
            }
        }

        pub fn dimensions(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        pub fn backend_name(&self) -> &'static str {
            if self.shm.is_some() {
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
                if let Some(shm) = self.shm.as_mut() {
                    let ok =
                        (shm.shm_get_image)(self.display, self.root, shm.image, 0, 0, ALL_PLANES);
                    if ok != 0 {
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

                let img_ptr = (self.x_get_image)(
                    self.display,
                    self.root,
                    0,
                    0,
                    self.width as c_uint,
                    self.height as c_uint,
                    ALL_PLANES,
                    ZPIXMAP,
                );
                if img_ptr.is_null() {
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

    use super::bgra_to_rgb_scaled;

    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const SRCCOPY: u32 = 0x00CC_0020;
    const CAPTUREBLT: u32 = 0x4000_0000;
    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;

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

    #[link(name = "user32")]
    extern "system" {
        fn GetSystemMetrics(index: i32) -> i32;
        fn GetDC(hwnd: *mut c_void) -> *mut c_void;
        fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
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

    pub struct GdiCapturer {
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
            unsafe {
                let w = GetSystemMetrics(SM_CXSCREEN);
                let h = GetSystemMetrics(SM_CYSCREEN);
                if w <= 0 || h <= 0 {
                    return Err("tela principal indisponível".to_owned());
                }
                let screen_dc = GetDC(null_mut());
                if screen_dc.is_null() {
                    return Err("GetDC falhou".to_owned());
                }
                let mem_dc = CreateCompatibleDC(screen_dc);
                if mem_dc.is_null() {
                    ReleaseDC(null_mut(), screen_dc);
                    return Err("CreateCompatibleDC falhou".to_owned());
                }
                let bitmap = CreateCompatibleBitmap(screen_dc, w, h);
                if bitmap.is_null() {
                    DeleteDC(mem_dc);
                    ReleaseDC(null_mut(), screen_dc);
                    return Err("CreateCompatibleBitmap falhou".to_owned());
                }
                let prev_obj = SelectObject(mem_dc, bitmap);
                Ok(Self {
                    screen_dc,
                    mem_dc,
                    bitmap,
                    prev_obj,
                    width: w as u32,
                    height: h as u32,
                    bgra: vec![0u8; (w as usize) * (h as usize) * 4],
                })
            }
        }

        pub fn dimensions(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        pub fn capture_rgb(
            &mut self,
            dst_w: usize,
            dst_h: usize,
            rgb_out: &mut Vec<u8>,
        ) -> Result<(), String> {
            unsafe {
                if BitBlt(
                    self.mem_dc,
                    0,
                    0,
                    self.width as i32,
                    self.height as i32,
                    self.screen_dc,
                    0,
                    0,
                    SRCCOPY | CAPTUREBLT,
                ) == 0
                {
                    return Err("BitBlt falhou".to_owned());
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
        assert!(non_zero, "captured desktop frame should not be all zeros");
    }
}
