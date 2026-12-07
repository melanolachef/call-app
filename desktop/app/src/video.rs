//! H.264 decoding and portable encoding for the native Slint app.
//!
//! - **Windows decoding:** tries the Media Foundation H.264 Decoder MFT with
//!   D3D11VA hardware acceleration (`IMFDXGIDeviceManager` + low-latency mode)
//!   first, falling back transparently to `openh264` if unavailable.
//! - **Linux / fallback decoding:** decodes Annex B H.264 access units with
//!   `openh264` into RGB24 buffers ready for `slint::SharedPixelBuffer<Rgb8Pixel>`.

use openh264::decoder::Decoder;
use openh264::encoder::{Encoder, EncoderConfig};
use openh264::formats::{RgbSliceU8, YUVBuffer, YUVSource};
use openh264::nal_units;

/// Decoded RGB24 frame ready to display in Slint.
pub struct RgbFrame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

enum DecoderBackend {
    #[cfg(windows)]
    WindowsMf(win_mf_decoder::MfH264Decoder),
    OpenH264(Decoder),
}

/// Stateful H.264 decoder for one watched remote screen.
pub struct VideoDecoder {
    backend: DecoderBackend,
    rgb_buf: Vec<u8>,
}

impl VideoDecoder {
    pub fn new() -> Result<Self, String> {
        #[cfg(windows)]
        if let Ok(mf) = win_mf_decoder::MfH264Decoder::new() {
            return Ok(Self {
                backend: DecoderBackend::WindowsMf(mf),
                rgb_buf: Vec::new(),
            });
        }
        let inner = Decoder::new().map_err(|e| format!("openh264 decoder: {e}"))?;
        Ok(Self {
            backend: DecoderBackend::OpenH264(inner),
            rgb_buf: Vec::new(),
        })
    }

    pub fn backend_name(&self) -> &'static str {
        match &self.backend {
            #[cfg(windows)]
            DecoderBackend::WindowsMf(mf) => mf.backend_name(),
            DecoderBackend::OpenH264(_) => "H.264",
        }
    }

    /// Feeds one Annex B H.264 access unit and returns the decoded RGB24 frame
    /// when a complete picture is produced.
    pub fn decode(&mut self, annex_b: &[u8]) -> Option<RgbFrame> {
        match &mut self.backend {
            #[cfg(windows)]
            DecoderBackend::WindowsMf(mf) => mf.decode(annex_b, &mut self.rgb_buf),
            DecoderBackend::OpenH264(inner) => {
                let mut last_dims: Option<(u32, u32)> = None;
                for nal in nal_units(annex_b) {
                    if let Ok(Some(yuv)) = inner.decode(nal) {
                        let (w, h) = yuv.dimensions();
                        let needed = yuv.rgb8_len();
                        self.rgb_buf.resize(needed, 0);
                        yuv.write_rgb8(&mut self.rgb_buf);
                        last_dims = Some((w as u32, h as u32));
                    }
                }
                last_dims.map(|(width, height)| RgbFrame {
                    width,
                    height,
                    rgb: self.rgb_buf.clone(),
                })
            }
        }
    }
}

/// Converts an NV12 image (`Y` plane followed by interleaved `UV` plane at half
/// vertical/horizontal resolution) into tightly packed RGB24 using BT.709
/// studio-range integer math.
#[allow(dead_code)]
pub fn nv12_to_rgb24(
    y_plane: &[u8],
    y_stride: usize,
    uv_plane: &[u8],
    uv_stride: usize,
    width: usize,
    height: usize,
    out: &mut Vec<u8>,
) {
    let needed = width.saturating_mul(height).saturating_mul(3);
    out.resize(needed, 0);
    if width == 0 || height == 0 || y_stride < width || uv_stride < (width & !1).max(2) {
        return;
    }
    let min_y_len = (height - 1) * y_stride + width;
    let uv_rows = height.div_ceil(2);
    let min_uv_len = (uv_rows - 1) * uv_stride + (width & !1).max(2);
    if y_plane.len() < min_y_len || uv_plane.len() < min_uv_len {
        return;
    }

    for row in 0..height {
        let y_row = &y_plane[row * y_stride..row * y_stride + width];
        let uv_row = &uv_plane[(row / 2) * uv_stride..(row / 2) * uv_stride + (width & !1).max(2)];
        let dst_row = &mut out[row * width * 3..(row + 1) * width * 3];
        for (col, &y_byte) in y_row.iter().enumerate() {
            let y = (i32::from(y_byte) - 16).max(0);
            let uv_idx = (col & !1).min(uv_row.len().saturating_sub(2));
            let u = i32::from(uv_row[uv_idx]) - 128;
            let v = i32::from(uv_row[uv_idx + 1]) - 128;

            // BT.709 limited range -> full-range RGB (fixed-point * 256)
            let c = 298 * y;
            let r = ((c + 459 * v + 128) >> 8).clamp(0, 255) as u8;
            let g = ((c - 55 * u - 136 * v + 128) >> 8).clamp(0, 255) as u8;
            let b = ((c + 541 * u + 128) >> 8).clamp(0, 255) as u8;

            let di = col * 3;
            dst_row[di] = r;
            dst_row[di + 1] = g;
            dst_row[di + 2] = b;
        }
    }
}

#[cfg(windows)]
mod win_mf_decoder {
    use std::mem::ManuallyDrop;

    use windows::core::{Interface, GUID};
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{
        D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Multithread, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    };
    use windows::Win32::Media::MediaFoundation::{
        CODECAPI_AVLowLatencyMode, ICodecAPI, IMF2DBuffer, IMFDXGIDeviceManager, IMFMediaBuffer,
        IMFMediaType, IMFSample, IMFTransform, MFCreateDXGIDeviceManager, MFCreateMediaType,
        MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video, MFShutdown, MFStartup,
        MFVideoArea, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
        MFSTARTUP_FULL, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
        MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_DATA_BUFFER_FORMAT_CHANGE,
        MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
        MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
        MF_LOW_LATENCY, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
        MF_MT_MAJOR_TYPE, MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE, MF_SA_D3D11_AWARE,
        MF_VERSION,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Variant::VARIANT;

    use super::{nv12_to_rgb24, RgbFrame};

    /// Built-in Microsoft H.264 Video Decoder MFT (`CLSID_CMSH264DecoderMFT`).
    const CLSID_CMSH264_DECODER_MFT: GUID = GUID::from_u128(0x62ce7e72_4c71_4d20_b15d_452831a87d9d);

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

    pub struct MfH264Decoder {
        transform: IMFTransform,
        _d3d_manager: Option<IMFDXGIDeviceManager>,
        hw_accelerated: bool,
        coded_w: u32,
        coded_h: u32,
        display_w: u32,
        display_h: u32,
        stride: usize,
        mft_provides_samples: bool,
        pts_100ns: i64,
        // Kept LAST so COM objects above are released BEFORE MFShutdown/CoUninitialize.
        _guard: MfGuard,
    }

    // SAFETY: `MfH264Decoder` is owned exclusively by the single engine thread.
    unsafe impl Send for MfH264Decoder {}

    impl MfH264Decoder {
        pub fn new() -> Result<Self, String> {
            let com_init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            if let Err(e) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
                if com_init {
                    unsafe { CoUninitialize() };
                }
                return Err(format!("MFStartup: {}", e.message()));
            }
            let guard = MfGuard {
                com_init,
                mf_init: true,
            };

            let transform: IMFTransform =
                unsafe { CoCreateInstance(&CLSID_CMSH264_DECODER_MFT, None, CLSCTX_INPROC_SERVER) }
                    .map_err(|e| format!("H.264 MFT indisponível: {}", e.message()))?;

            let mut d3d_manager = None;
            let mut hw_accelerated = false;
            if let Ok(attrs) = unsafe { transform.GetAttributes() } {
                let _ = unsafe { attrs.SetUINT32(&MF_LOW_LATENCY, 1) };
                let d3d11_aware = unsafe { attrs.GetUINT32(&MF_SA_D3D11_AWARE) }.unwrap_or(0) != 0;
                if d3d11_aware {
                    if let Some(mgr) = try_create_d3d11_manager() {
                        if unsafe {
                            transform
                                .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize)
                        }
                        .is_ok()
                        {
                            d3d_manager = Some(mgr);
                            hw_accelerated = true;
                        }
                    }
                }
            }

            if let Ok(codec_api) = transform.cast::<ICodecAPI>() {
                let low_lat = VARIANT::from(true);
                let _ = unsafe { codec_api.SetValue(&CODECAPI_AVLowLatencyMode, &low_lat) };
            }

            let mut dec = Self {
                transform,
                _d3d_manager: d3d_manager,
                hw_accelerated,
                coded_w: 0,
                coded_h: 0,
                display_w: 0,
                display_h: 0,
                stride: 0,
                mft_provides_samples: false,
                pts_100ns: 0,
                _guard: guard,
            };

            dec.configure_types()?;

            let _ = unsafe {
                dec.transform
                    .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
            };
            let _ = unsafe {
                dec.transform
                    .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
            };

            Ok(dec)
        }

        pub fn backend_name(&self) -> &'static str {
            if self.hw_accelerated {
                "H.264 · GPU D3D11VA"
            } else {
                "H.264 · MF"
            }
        }

        fn configure_types(&mut self) -> Result<(), String> {
            unsafe {
                let in_type: IMFMediaType = MFCreateMediaType()
                    .map_err(|e| format!("MFCreateMediaType: {}", e.message()))?;
                in_type
                    .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                    .map_err(|e| e.message())?;
                in_type
                    .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                    .map_err(|e| e.message())?;
                in_type
                    .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                    .map_err(|e| e.message())?;
                self.transform
                    .SetInputType(0, &in_type, 0)
                    .map_err(|e| format!("SetInputType(H264): {}", e.message()))?;
            }
            self.select_nv12_output()
        }

        fn select_nv12_output(&mut self) -> Result<(), String> {
            unsafe {
                for idx in 0..32u32 {
                    let Ok(candidate) = self.transform.GetOutputAvailableType(0, idx) else {
                        break;
                    };
                    if let Ok(sub) = candidate.GetGUID(&MF_MT_SUBTYPE) {
                        if sub == MFVideoFormat_NV12 {
                            self.transform
                                .SetOutputType(0, &candidate, 0)
                                .map_err(|e| format!("SetOutputType(NV12): {}", e.message()))?;
                            let active =
                                self.transform.GetOutputCurrentType(0).unwrap_or(candidate);
                            self.read_output_format(&active);
                            return Ok(());
                        }
                    }
                }
            }
            Err("MF H.264 decoder não ofereceu saída NV12".to_owned())
        }

        fn read_output_format(&mut self, mt: &IMFMediaType) {
            if let Ok(packed) = unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) } {
                self.coded_w = (packed >> 32) as u32;
                self.coded_h = (packed & 0xFFFF_FFFF) as u32;
            }
            self.display_w = self.coded_w;
            self.display_h = self.coded_h;
            let mut area_bytes = [0u8; std::mem::size_of::<MFVideoArea>()];
            if unsafe { mt.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area_bytes, None) }.is_ok()
            {
                let area: MFVideoArea =
                    unsafe { std::ptr::read_unaligned(area_bytes.as_ptr().cast()) };
                let aw = area.Area.cx.max(0) as u32;
                let ah = area.Area.cy.max(0) as u32;
                if aw >= 2 && ah >= 2 && aw <= self.coded_w && ah <= self.coded_h {
                    self.display_w = aw;
                    self.display_h = ah;
                }
            }
            let raw_stride = unsafe { mt.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.unwrap_or(self.coded_w);
            self.stride = (raw_stride as i32).unsigned_abs().max(self.coded_w) as usize;
            if let Ok(info) = unsafe { self.transform.GetOutputStreamInfo(0) } {
                let prov = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                    | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32;
                self.mft_provides_samples = (info.dwFlags & prov) != 0;
            }
        }

        pub fn decode(&mut self, annex_b: &[u8], rgb_buf: &mut Vec<u8>) -> Option<RgbFrame> {
            if annex_b.is_empty() {
                return None;
            }
            let pts = self.pts_100ns;
            self.pts_100ns = self.pts_100ns.saturating_add(333_333);
            let sample = make_input_sample(annex_b, pts).ok()?;
            let mut accepted = false;
            for _ in 0..2 {
                match unsafe { self.transform.ProcessInput(0, &sample, 0) } {
                    Ok(()) => {
                        accepted = true;
                        break;
                    }
                    Err(e) if e.code() == MF_E_NOTACCEPTING => {
                        let _ = self.drain_output(rgb_buf);
                    }
                    Err(_) => return None,
                }
            }
            if !accepted {
                return None;
            }
            self.drain_output(rgb_buf)
        }

        fn drain_output(&mut self, rgb_buf: &mut Vec<u8>) -> Option<RgbFrame> {
            let mut latest: Option<RgbFrame> = None;
            let fmt_change_flag = MFT_OUTPUT_DATA_BUFFER_FORMAT_CHANGE.0 as u32;
            for _ in 0..8 {
                let sample_opt = if self.mft_provides_samples {
                    None
                } else {
                    let info = unsafe { self.transform.GetOutputStreamInfo(0) }.ok()?;
                    let size = info
                        .cbSize
                        .max(self.stride as u32 * self.coded_h.max(2) * 3 / 2);
                    let buf = unsafe { MFCreateMemoryBuffer(size.max(4096)) }.ok()?;
                    let s = unsafe { MFCreateSample() }.ok()?;
                    unsafe { s.AddBuffer(&buf) }.ok()?;
                    Some(s)
                };

                let mut out_bufs = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: ManuallyDrop::new(sample_opt),
                    dwStatus: 0,
                    pEvents: ManuallyDrop::new(None),
                }];
                let mut status = 0u32;
                let res = unsafe { self.transform.ProcessOutput(0, &mut out_bufs, &mut status) };

                let out_status = out_bufs[0].dwStatus;
                let produced_sample = unsafe { ManuallyDrop::take(&mut out_bufs[0].pSample) };
                let _events = unsafe { ManuallyDrop::take(&mut out_bufs[0].pEvents) };

                match res {
                    Ok(()) => {
                        if (out_status & fmt_change_flag) != 0 {
                            let _ = self.select_nv12_output();
                        }
                        if let Some(sample) = produced_sample {
                            if let Some(frame) = self.sample_to_rgb(&sample, rgb_buf) {
                                latest = Some(frame);
                            }
                        }
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                        if self.select_nv12_output().is_err() {
                            break;
                        }
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                    Err(_) => break,
                }
            }
            latest
        }

        fn sample_to_rgb(&self, sample: &IMFSample, rgb_buf: &mut Vec<u8>) -> Option<RgbFrame> {
            let cw = self.coded_w as usize;
            let ch = self.coded_h as usize;
            let dw = self.display_w as usize;
            let dh = self.display_h as usize;
            if cw < 2 || ch < 2 || dw < 2 || dh < 2 {
                return None;
            }
            let buf: IMFMediaBuffer = unsafe {
                sample
                    .GetBufferByIndex(0)
                    .or_else(|_| sample.ConvertToContiguousBuffer())
            }
            .ok()?;

            if let Ok(buf2d) = buf.cast::<IMF2DBuffer>() {
                let mut ptr: *mut u8 = std::ptr::null_mut();
                let mut pitch: i32 = 0;
                if unsafe { buf2d.Lock2D(&mut ptr, &mut pitch) }.is_ok() {
                    let stride = pitch.unsigned_abs().max(cw as u32) as usize;
                    let total_rows = ch + ch.div_ceil(2);
                    let total_bytes = stride.saturating_mul(total_rows);
                    let frame = if !ptr.is_null() && pitch > 0 && total_bytes > 0 {
                        let bytes = unsafe { std::slice::from_raw_parts(ptr, total_bytes) };
                        let y_len = stride * ch;
                        nv12_to_rgb24(
                            &bytes[..y_len],
                            stride,
                            &bytes[y_len..],
                            stride,
                            dw,
                            dh,
                            rgb_buf,
                        );
                        Some(RgbFrame {
                            width: self.display_w,
                            height: self.display_h,
                            rgb: rgb_buf.clone(),
                        })
                    } else {
                        None
                    };
                    let _ = unsafe { buf2d.Unlock2D() };
                    return frame;
                }
            }

            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut cur_len: u32 = 0;
            unsafe { buf.Lock(&mut ptr, None, Some(&mut cur_len)) }.ok()?;
            let stride = self.stride.max(cw);
            let y_len = stride * ch;
            let frame = if !ptr.is_null() && (cur_len as usize) >= y_len + stride * ch.div_ceil(2) {
                let bytes = unsafe { std::slice::from_raw_parts(ptr, cur_len as usize) };
                nv12_to_rgb24(
                    &bytes[..y_len],
                    stride,
                    &bytes[y_len..],
                    stride,
                    dw,
                    dh,
                    rgb_buf,
                );
                Some(RgbFrame {
                    width: self.display_w,
                    height: self.display_h,
                    rgb: rgb_buf.clone(),
                })
            } else {
                None
            };
            let _ = unsafe { buf.Unlock() };
            frame
        }
    }

    fn try_create_d3d11_manager() -> Option<IMFDXGIDeviceManager> {
        let mut device = None;
        let mut context = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .ok()?;
        }
        let device = device?;
        if let Some(ctx) = context {
            if let Ok(mt) = ctx.cast::<ID3D11Multithread>() {
                unsafe {
                    let _ = mt.SetMultithreadProtected(true);
                }
            }
        }
        let mut reset_token = 0u32;
        let mut manager = None;
        unsafe { MFCreateDXGIDeviceManager(&mut reset_token, &mut manager) }.ok()?;
        let manager = manager?;
        unsafe { manager.ResetDevice(&device, reset_token) }.ok()?;
        Some(manager)
    }

    fn make_input_sample(annex_b: &[u8], pts_100ns: i64) -> windows::core::Result<IMFSample> {
        unsafe {
            let buf = MFCreateMemoryBuffer(annex_b.len() as u32)?;
            let mut dst: *mut u8 = std::ptr::null_mut();
            buf.Lock(&mut dst, None, None)?;
            std::ptr::copy_nonoverlapping(annex_b.as_ptr(), dst, annex_b.len());
            buf.Unlock()?;
            buf.SetCurrentLength(annex_b.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            let _ = sample.SetSampleTime(pts_100ns);
            let _ = sample.SetSampleDuration(333_333);
            Ok(sample)
        }
    }
}

/// Portable software H.264 encoder for cross-platform sharing / testing when
/// hardware capture isn't active.
pub struct PortableH264Encoder {
    inner: Encoder,
    width: usize,
    height: usize,
}

impl PortableH264Encoder {
    pub fn new(width: usize, height: usize, bitrate_bps: u32, fps: f32) -> Result<Self, String> {
        let cfg = EncoderConfig::new()
            .bitrate(openh264::encoder::BitRate::from_bps(bitrate_bps))
            .max_frame_rate(openh264::encoder::FrameRate::from_hz(fps));
        let inner = Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg)
            .map_err(|e| format!("openh264 encoder: {e}"))?;
        Ok(Self {
            inner,
            width,
            height,
        })
    }

    pub fn force_intra(&mut self) {
        self.inner.force_intra_frame();
    }

    /// Encodes one RGB24 frame into an Annex B H.264 access unit.
    pub fn encode_rgb(&mut self, rgb: &[u8]) -> Result<(Vec<u8>, bool), String> {
        let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(rgb, (self.width, self.height)));
        let bs = self
            .inner
            .encode(&yuv)
            .map_err(|e| format!("openh264 encode: {e}"))?;
        let keyframe = matches!(
            bs.frame_type(),
            openh264::encoder::FrameType::IDR | openh264::encoder::FrameType::I
        );
        Ok((bs.to_vec(), keyframe))
    }
}

/// Generates a lightweight animated 720p RGB test card frame for native
/// cross-platform self-testing when no OS screen capture backend is attached.
pub fn render_status_frame(width: usize, height: usize, tick: u64) -> Vec<u8> {
    let mut rgb = vec![0u8; width * height * 3];
    let bar_x = ((tick * 10) as usize) % width.max(1);
    for y in 0..height {
        let row = y * width * 3;
        let gy = ((y * 120) / height.max(1)) as u8;
        for x in 0..width {
            let idx = row + x * 3;
            let gx = ((x * 160) / width.max(1)) as u8;
            let on_bar = x.abs_diff(bar_x) < 16;
            if on_bar {
                rgb[idx] = 255;
                rgb[idx + 1] = 214;
                rgb[idx + 2] = 10;
            } else {
                rgb[idx] = 14 + (gx / 4);
                rgb[idx + 1] = 24 + gy;
                rgb[idx + 2] = 44 + gx;
            }
        }
    }
    rgb
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_h264_frame_to_rgb() {
        let (w, h) = (320, 180);
        let mut enc = PortableH264Encoder::new(w, h, 800_000, 30.0).expect("encoder");
        let mut dec = VideoDecoder::new().expect("decoder");

        let src = render_status_frame(w, h, 5);
        enc.force_intra();
        let (annex_b, is_kf) = enc.encode_rgb(&src).expect("encode");
        assert!(is_kf);
        assert!(!annex_b.is_empty());

        let mut decoded = dec.decode(&annex_b);
        for tick in 6..24 {
            if decoded.is_some() {
                break;
            }
            let next_src = render_status_frame(w, h, tick);
            let (pkt, _) = enc.encode_rgb(&next_src).expect("encode next");
            decoded = dec.decode(&pkt);
        }
        let backend = dec.backend_name();
        let frame = decoded.unwrap_or_else(|| panic!("decoded rgb frame ({backend})"));
        assert_eq!(frame.width, w as u32);
        assert_eq!(frame.height, h as u32);
        assert_eq!(frame.rgb.len(), w * h * 3);
    }

    #[test]
    fn nv12_to_rgb24_converts_white_and_black_pixels() {
        let mut out = Vec::new();
        // 2x2 white (Y=235, U=128, V=128)
        nv12_to_rgb24(&[235, 235, 235, 235], 2, &[128, 128], 2, 2, 2, &mut out);
        assert_eq!(out.len(), 12);
        assert!(out.iter().all(|&c| c >= 250), "expected white: {out:?}");

        // 2x2 black (Y=16, U=128, V=128)
        nv12_to_rgb24(&[16, 16, 16, 16], 2, &[128, 128], 2, 2, 2, &mut out);
        assert!(out.iter().all(|&c| c <= 5), "expected black: {out:?}");
    }
}
