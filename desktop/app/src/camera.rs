//! Native webcam capture for `cpx-app`.
//!
//! On Windows uses Media Foundation (`MFEnumDeviceSources` + `IMFSourceReader`
//! with `MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING` producing `MFVideoFormat_RGB32`)
//! at a lightweight 640×360 @ 15 fps profile matching `static/room/camera.js`.
//! On platforms without a native camera backend yet, returns a clear Portuguese
//! error while remote camera viewing still works everywhere.

pub const CAM_WIDTH: u32 = 640;
pub const CAM_HEIGHT: u32 = 360;
pub const CAM_FPS: u32 = 15;
pub const CAM_BITRATE: u32 = 400_000;

/// Scales a BGRA32 (top-down) webcam buffer into `dst_w × dst_h` RGB24,
/// optionally mirroring horizontally (for local self-preview).
#[cfg_attr(not(windows), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub fn scale_bgra_to_rgb24(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    stride: usize,
    dst_w: usize,
    dst_h: usize,
    mirror: bool,
    dst: &mut [u8],
) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 || stride < src_w * 4 {
        return;
    }
    if dst.len() < dst_w * dst_h * 3 {
        return;
    }
    for dy in 0..dst_h {
        let sy = (dy * src_h) / dst_h;
        let row_off = sy * stride;
        if row_off + src_w * 4 > src.len() {
            continue;
        }
        for dx in 0..dst_w {
            let sx_raw = (dx * src_w) / dst_w;
            let sx = if mirror { src_w - 1 - sx_raw } else { sx_raw };
            let sp = row_off + sx * 4;
            let dp = (dy * dst_w + dx) * 3;
            dst[dp] = src[sp + 2];
            dst[dp + 1] = src[sp + 1];
            dst[dp + 2] = src[sp];
        }
    }
}

/// Active native camera capture stream.
pub struct CameraCapture {
    #[cfg(windows)]
    inner: win_mf::MfCamera,
}

impl CameraCapture {
    pub fn open() -> Result<Self, String> {
        #[cfg(windows)]
        {
            Ok(Self {
                inner: win_mf::MfCamera::open()?,
            })
        }
        #[cfg(not(windows))]
        {
            Err("Captura nativa de câmera neste sistema ainda em desenvolvimento (você ainda vê a câmera dos amigos).".to_owned())
        }
    }

    /// Reads the next camera frame into `rgb` (`CAM_WIDTH * CAM_HEIGHT * 3` bytes).
    /// Returns `Ok(true)` when a fresh frame was written, `Ok(false)` on empty tick.
    pub fn read_rgb_frame(&mut self, rgb: &mut [u8]) -> Result<bool, String> {
        #[cfg(windows)]
        {
            self.inner.read_rgb_frame(rgb)
        }
        #[cfg(not(windows))]
        {
            let _ = rgb;
            Ok(false)
        }
    }
}

#[cfg(windows)]
mod win_mf {
    use windows::Win32::Media::MediaFoundation::{
        IMFActivate, IMFAttributes, IMFMediaSource, IMFMediaType, IMFSourceReader,
        MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromMediaSource,
        MFEnumDeviceSources, MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_RGB32,
        MFSTARTUP_FULL, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
        MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
        MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
        MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
    };
    use windows::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
    };

    use super::{scale_bgra_to_rgb24, CAM_HEIGHT, CAM_WIDTH};

    struct MfGuard {
        com_init: bool,
        mf_init: bool,
    }

    impl Drop for MfGuard {
        fn drop(&mut self) {
            if self.mf_init {
                unsafe {
                    let _ = MFShutdown();
                }
            }
            if self.com_init {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub struct MfCamera {
        reader: IMFSourceReader,
        src_w: usize,
        src_h: usize,
        _guard: MfGuard,
    }

    // SAFETY: owned strictly by the dedicated camera capture thread.
    unsafe impl Send for MfCamera {}

    impl MfCamera {
        pub fn open() -> Result<Self, String> {
            let com_init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            if let Err(e) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
                if com_init {
                    unsafe { CoUninitialize() };
                }
                return Err(format!("MFStartup câmera: {}", e.message()));
            }
            let guard = MfGuard {
                com_init,
                mf_init: true,
            };

            let mut enum_attrs: Option<IMFAttributes> = None;
            unsafe { MFCreateAttributes(&mut enum_attrs, 1) }
                .map_err(|e| format!("MFCreateAttributes: {}", e.message()))?;
            let enum_attrs = enum_attrs.ok_or_else(|| "atributos MF ausentes".to_owned())?;
            unsafe {
                enum_attrs.SetGUID(
                    &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
                    &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
                )
            }
            .map_err(|e| format!("SetGUID vidcap: {}", e.message()))?;

            let mut devices_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count: u32 = 0;
            unsafe { MFEnumDeviceSources(&enum_attrs, &mut devices_ptr, &mut count) }
                .map_err(|e| format!("MFEnumDeviceSources: {}", e.message()))?;
            if count == 0 || devices_ptr.is_null() {
                if !devices_ptr.is_null() {
                    unsafe { CoTaskMemFree(Some(devices_ptr.cast())) };
                }
                return Err("Nenhuma webcam encontrada neste PC.".to_owned());
            }

            let devices = unsafe { std::slice::from_raw_parts_mut(devices_ptr, count as usize) };
            let mut source: Option<IMFMediaSource> = None;
            for dev in devices.iter_mut() {
                if source.is_none() {
                    if let Some(act) = dev.as_ref() {
                        if let Ok(ms) = unsafe { act.ActivateObject::<IMFMediaSource>() } {
                            source = Some(ms);
                        }
                    }
                }
                let _ = dev.take();
            }
            unsafe { CoTaskMemFree(Some(devices_ptr.cast())) };

            let source = source.ok_or_else(|| {
                "Não deu para abrir a webcam (pode estar em uso por outro app).".to_owned()
            })?;

            let mut reader_attrs: Option<IMFAttributes> = None;
            if unsafe { MFCreateAttributes(&mut reader_attrs, 1) }.is_ok() {
                if let Some(ra) = reader_attrs.as_ref() {
                    let _ = unsafe { ra.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1) };
                }
            }

            let reader =
                unsafe { MFCreateSourceReaderFromMediaSource(&source, reader_attrs.as_ref()) }
                    .map_err(|e| format!("IMFSourceReader: {}", e.message()))?;

            // Ask Media Foundation video processor to deliver RGB32 (BGRA) frames.
            let out_type: IMFMediaType = unsafe { MFCreateMediaType() }
                .map_err(|e| format!("MFCreateMediaType: {}", e.message()))?;
            unsafe {
                let _ = out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
                let _ = out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32);
                reader.SetCurrentMediaType(
                    MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                    None,
                    &out_type,
                )
            }
            .map_err(|e| format!("SetCurrentMediaType RGB32: {}", e.message()))?;

            let actual =
                unsafe { reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32) }
                    .map_err(|e| format!("GetCurrentMediaType: {}", e.message()))?;
            let packed = unsafe { actual.GetUINT64(&MF_MT_FRAME_SIZE) }.unwrap_or(0);
            let src_w = ((packed >> 32) as usize).max(160);
            let src_h = ((packed & 0xFFFF_FFFF) as usize).max(120);

            Ok(Self {
                reader,
                src_w,
                src_h,
                _guard: guard,
            })
        }

        pub fn read_rgb_frame(&mut self, rgb: &mut [u8]) -> Result<bool, String> {
            let mut flags = 0u32;
            let mut sample = None;
            unsafe {
                self.reader.ReadSample(
                    MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                    0,
                    None,
                    Some(&mut flags),
                    None,
                    Some(&mut sample),
                )
            }
            .map_err(|e| format!("ReadSample câmera: {}", e.message()))?;

            let Some(sample) = sample else {
                return Ok(false);
            };
            let buf = unsafe { sample.ConvertToContiguousBuffer() }
                .map_err(|e| format!("ConvertToContiguousBuffer: {}", e.message()))?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut cur_len = 0u32;
            unsafe { buf.Lock(&mut ptr, None, Some(&mut cur_len)) }
                .map_err(|e| format!("Buffer Lock: {}", e.message()))?;
            if !ptr.is_null() && cur_len > 0 {
                let raw = unsafe { std::slice::from_raw_parts(ptr, cur_len as usize) };
                let stride = self.src_w * 4;
                scale_bgra_to_rgb24(
                    raw,
                    self.src_w,
                    self.src_h,
                    stride,
                    CAM_WIDTH as usize,
                    CAM_HEIGHT as usize,
                    false,
                    rgb,
                );
            }
            unsafe {
                let _ = buf.Unlock();
            }
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_and_mirrors_bgra_to_rgb24() {
        // 2x1 BGRA: left pixel red (B=0,G=0,R=255), right pixel blue (B=255,G=0,R=0)
        let src = [0u8, 0, 255, 255, 255, 0, 0, 255];
        let mut normal = [0u8; 6];
        scale_bgra_to_rgb24(&src, 2, 1, 8, 2, 1, false, &mut normal);
        assert_eq!(normal, [255, 0, 0, 0, 0, 255]);

        let mut mirrored = [0u8; 6];
        scale_bgra_to_rgb24(&src, 2, 1, 8, 2, 1, true, &mut mirrored);
        assert_eq!(mirrored, [0, 0, 255, 255, 0, 0]);
    }
}
