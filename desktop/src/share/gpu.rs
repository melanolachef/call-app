//! The GPU half of native sharing (from the spike in docs/nativo): Windows
//! Graphics Capture → D3D11 video processor (BGRA → NV12, scaled) → hardware
//! H.264 encoder (Media Foundation), with no frame ever copied to the CPU.

use std::collections::HashMap;
use std::mem::ManuallyDrop;

use windows::core::{Interface, Result, GUID};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;

use super::Config;

/// Converted frames in flight between the capture and the encoder.
pub const RING: usize = 4;

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
}

pub fn create_device() -> Result<Gpu> {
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
        )?;
    }
    let (device, context) = (device.unwrap(), context.unwrap());
    // Capture, video processor and encoder share this device from different threads.
    let _ = unsafe {
        context
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true)
    };
    Ok(Gpu { device, context })
}

/// BGRA (captured) → NV12 (encoder input), scaled, on the GPU.
pub struct Converter {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    out_w: u32,
    out_h: u32,
    fps: u32,
    pub ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    inputs: HashMap<usize, ID3D11VideoProcessorInputView>, // per capture texture
    next: usize,
}

// The COM objects are only used under the capture's mutex.
unsafe impl Send for Converter {}

impl Converter {
    pub fn new(gpu: &Gpu, in_w: u32, in_h: u32, config: &Config) -> Result<Self> {
        let video_device: ID3D11VideoDevice = gpu.device.cast()?;
        let video_context: ID3D11VideoContext = gpu.context.cast()?;
        let rate = DXGI_RATIONAL {
            Numerator: config.fps,
            Denominator: 1,
        };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: in_w,
            InputHeight: in_h,
            OutputFrameRate: rate,
            OutputWidth: config.width,
            OutputHeight: config.height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&desc)? };
        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0)? };
        let mut ring = Vec::new();
        for _ in 0..RING {
            let tex_desc = D3D11_TEXTURE2D_DESC {
                Width: config.width,
                Height: config.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex = None;
            unsafe {
                gpu.device
                    .CreateTexture2D(&tex_desc, None, Some(&mut tex))?
            };
            let tex = tex.unwrap();
            let view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let mut view = None;
            unsafe {
                video_device.CreateVideoProcessorOutputView(
                    &tex,
                    &enumerator,
                    &view_desc,
                    Some(&mut view),
                )?
            };
            ring.push((tex, view.unwrap()));
        }
        Ok(Self {
            video_device,
            video_context,
            enumerator,
            processor,
            out_w: config.width,
            out_h: config.height,
            fps: config.fps,
            ring,
            inputs: HashMap::new(),
            next: 0,
        })
    }

    /// Rebuilds the video processor when a captured window is resized, keeping
    /// the same NV12 output ring textures so the H.264 encoder keeps running.
    pub fn resize_input(&mut self, in_w: u32, in_h: u32) -> Result<()> {
        let rate = DXGI_RATIONAL {
            Numerator: self.fps,
            Denominator: 1,
        };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: in_w.max(2),
            InputHeight: in_h.max(2),
            OutputFrameRate: rate,
            OutputWidth: self.out_w,
            OutputHeight: self.out_h,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let enumerator = unsafe { self.video_device.CreateVideoProcessorEnumerator(&desc)? };
        let processor = unsafe { self.video_device.CreateVideoProcessor(&enumerator, 0)? };
        let view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        for (tex, slot_view) in &mut self.ring {
            let mut view = None;
            unsafe {
                self.video_device.CreateVideoProcessorOutputView(
                    &*tex,
                    &enumerator,
                    &view_desc,
                    Some(&mut view),
                )?;
            }
            *slot_view = view.unwrap();
        }
        self.enumerator = enumerator;
        self.processor = processor;
        self.inputs.clear();
        Ok(())
    }

    /// Converts `input` into the next ring texture and returns its index.
    pub fn convert(&mut self, input: &ID3D11Texture2D) -> Result<usize> {
        let key = input.as_raw() as usize;
        if !self.inputs.contains_key(&key) {
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: 0,
                    },
                },
            };
            let mut view = None;
            unsafe {
                self.video_device.CreateVideoProcessorInputView(
                    input,
                    &self.enumerator,
                    &desc,
                    Some(&mut view),
                )?
            };
            self.inputs.insert(key, view.unwrap());
        }
        let index = self.next;
        self.next = (self.next + 1) % RING;
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(self.inputs[&key].clone())),
            ..Default::default()
        };
        let streams = [stream];
        let result = unsafe {
            self.video_context
                .VideoProcessorBlt(&self.processor, &self.ring[index].1, 0, &streams)
        };
        let [mut stream] = streams;
        unsafe { ManuallyDrop::drop(&mut stream.pInputSurface) };
        result?;
        Ok(index)
    }
}

/// eAVEncCommonRateControlMode values (codecapi.h), tried in this order:
/// low-delay VBR (no filler, follows the content), peak-constrained VBR, CBR.
const RATE_MODES: [(u32, &str); 3] = [(4, "VBR de baixo atraso"), (1, "VBR com teto"), (0, "CBR")];

/// Hardware H.264 encoder (Media Foundation transform, asynchronous).
pub struct Encoder {
    pub transform: IMFTransform,
    pub events: IMFMediaEventGenerator,
    codec: Option<ICodecAPI>,
    _manager: IMFDXGIDeviceManager,
    pub name: String,
    /// The rate control the encoder actually accepted (read back).
    pub rate_control: String,
}

fn set_type(attrs: &IMFMediaType, subtype: &GUID, config: &Config) -> Result<()> {
    unsafe {
        attrs.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        attrs.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        attrs.SetUINT64(
            &MF_MT_FRAME_SIZE,
            ((config.width as u64) << 32) | config.height as u64,
        )?;
        attrs.SetUINT64(&MF_MT_FRAME_RATE, ((config.fps as u64) << 32) | 1)?;
        attrs.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        attrs.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    }
    Ok(())
}

fn read_u32(codec: &ICodecAPI, api: &GUID) -> Option<u32> {
    let value = unsafe { codec.GetValue(api).ok()? };
    u32::try_from(&value).ok()
}

impl Encoder {
    pub fn new(gpu: &Gpu, config: &Config) -> Result<Self> {
        let mut token = 0;
        let mut manager = None;
        unsafe { MFCreateDXGIDeviceManager(&mut token, &mut manager)? };
        let manager = manager.unwrap();
        unsafe { manager.ResetDevice(&gpu.device, token)? };

        let input = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_NV12,
        };
        let output = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_H264,
        };
        let mut activates: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0;
        unsafe {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                Some(&input),
                Some(&output),
                &mut activates,
                &mut count,
            )?;
        }
        if count == 0 {
            return Err(windows::core::Error::new(
                MF_E_TOPO_CODEC_NOT_FOUND,
                "nenhum encoder H.264 de hardware nesta placa de vídeo",
            ));
        }
        let list = unsafe { std::slice::from_raw_parts_mut(activates, count as usize) };
        let activate = list[0].clone().unwrap();
        let name = unsafe {
            let mut ptr = windows::core::PWSTR::null();
            let mut len = 0;
            activate
                .GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut ptr, &mut len)
                .ok();
            let s = ptr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(ptr.0 as _));
            s
        };
        let transform: IMFTransform = unsafe { activate.ActivateObject()? };
        for item in list.iter_mut() {
            drop(item.take());
        }
        unsafe { CoTaskMemFree(Some(activates as _)) };

        let codec = transform.cast::<ICodecAPI>().ok();
        let mut rate_control = "desconhecido".to_owned();
        unsafe {
            let attrs = transform.GetAttributes()?;
            attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            // Rate control and latency before the media types: some encoders
            // only take them then.
            if let Some(codec) = &codec {
                let _ = codec.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
                for (mode, label) in RATE_MODES {
                    if codec
                        .SetValue(&CODECAPI_AVEncCommonRateControlMode, &VARIANT::from(mode))
                        .is_ok()
                        && read_u32(codec, &CODECAPI_AVEncCommonRateControlMode) == Some(mode)
                    {
                        rate_control = label.to_owned();
                        break;
                    }
                }
                let _ = codec.SetValue(
                    &CODECAPI_AVEncCommonMeanBitRate,
                    &VARIANT::from(config.bitrate),
                );
                let _ = codec.SetValue(
                    &CODECAPI_AVEncCommonMaxBitRate,
                    &VARIANT::from(config.bitrate / 2 * 3),
                );
                let _ =
                    codec.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32));
                // Rare keyframes: viewers ask for one when they need it (PLI).
                let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(config.fps * 10));
            }

            let out_type = MFCreateMediaType()?;
            set_type(&out_type, &MFVideoFormat_H264, config)?;
            out_type.SetUINT32(&MF_MT_AVG_BITRATE, config.bitrate)?;
            out_type.SetUINT32(
                &MF_MT_MPEG2_PROFILE,
                eAVEncH264VProfile_ConstrainedBase.0 as u32,
            )?;
            transform.SetOutputType(0, &out_type, 0)?;
            let in_type = MFCreateMediaType()?;
            set_type(&in_type, &MFVideoFormat_NV12, config)?;
            transform.SetInputType(0, &in_type, 0)?;

            // Read back after the types too: an encoder may reset it there.
            if let Some(codec) = &codec {
                if let Some(mode) = read_u32(codec, &CODECAPI_AVEncCommonRateControlMode) {
                    rate_control = RATE_MODES
                        .iter()
                        .find(|(m, _)| *m == mode)
                        .map_or(format!("modo {mode}"), |(_, l)| (*l).to_owned());
                }
            }
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        }
        let events = transform.cast()?;
        Ok(Self {
            transform,
            events,
            codec,
            _manager: manager,
            name,
            rate_control,
        })
    }

    /// The next frame comes out as an IDR (a viewer asked: PLI/FIR).
    pub fn force_keyframe(&self) -> bool {
        self.codec.as_ref().is_some_and(|codec| unsafe {
            codec
                .SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32))
                .is_ok()
        })
    }

    /// Changes the target bitrate live (from the viewers' bandwidth estimates).
    pub fn set_bitrate(&self, bps: u32) -> bool {
        self.codec.as_ref().is_some_and(|codec| unsafe {
            let mean = codec
                .SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bps))
                .is_ok();
            let _ = codec.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &VARIANT::from(bps / 2 * 3));
            mean
        })
    }
}
