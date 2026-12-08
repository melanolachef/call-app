//! Cross-platform real-time audio I/O (48 kHz float32, 20 ms frames).
//!
//! On Linux, dynamically loads `libpulse-simple.so.0` at runtime (works with
//! both PipeWire-Pulse and PulseAudio with zero `-dev` headers at compile time).
//! Falls back gracefully to a silent [`NullAudio`] backend in headless tests.

use crate::jitter::FRAME_SAMPLES;

/// Audio capture device delivering 20 ms mono 48 kHz float32 frames.
pub trait AudioInput: Send {
    /// Reads `FRAME_SAMPLES` mono float32 samples into `out`. Returns `false`
    /// if the device closed.
    fn read_frame(&mut self, out: &mut [f32; FRAME_SAMPLES]) -> bool;
}

/// Audio playback device accepting 20 ms interleaved stereo 48 kHz float32 frames.
pub trait AudioOutput: Send {
    fn write_frame(&mut self, stereo: &[f32; FRAME_SAMPLES * 2]) -> bool;
}

/// Stereo capture device delivering 20 ms interleaved stereo 48 kHz float32 frames
/// (used for Linux PipeWire/PulseAudio desktop/game audio loopback).
pub trait StereoAudioInput: Send {
    fn read_stereo_frame(&mut self, out: &mut [f32; FRAME_SAMPLES * 2]) -> bool;
}

/// Silent no-op audio backend used in tests or when no audio daemon exists.
pub struct NullAudio;

impl AudioInput for NullAudio {
    fn read_frame(&mut self, out: &mut [f32; FRAME_SAMPLES]) -> bool {
        out.fill(0.0);
        std::thread::sleep(std::time::Duration::from_millis(20));
        true
    }
}

impl AudioOutput for NullAudio {
    fn write_frame(&mut self, _stereo: &[f32; FRAME_SAMPLES * 2]) -> bool {
        true
    }
}

/// One selectable audio input or output endpoint reported by the OS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    /// OS endpoint identifier (WASAPI device ID on Windows, PulseAudio name on Linux).
    pub id: String,
    /// Human-readable friendly name shown in Settings.
    pub name: String,
}

/// Lists active microphone / audio input devices available on this system.
pub fn list_input_devices() -> Vec<AudioDeviceInfo> {
    #[cfg(target_os = "linux")]
    {
        pulse::list_devices(true)
    }
    #[cfg(windows)]
    {
        wasapi::list_devices(true)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        Vec::new()
    }
}

/// Lists active speaker / headphone output devices available on this system.
pub fn list_output_devices() -> Vec<AudioDeviceInfo> {
    #[cfg(target_os = "linux")]
    {
        pulse::list_devices(false)
    }
    #[cfg(windows)]
    {
        wasapi::list_devices(false)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        Vec::new()
    }
}

/// Opens the best available OS audio capture device (PulseAudio/PipeWire on
/// Linux, WASAPI on Windows; falls back to `NullAudio` when unavailable).
pub fn open_default_input() -> Result<Box<dyn AudioInput>, String> {
    open_input_device(None)
}

/// Opens a specific microphone endpoint by `device_id` (falling back to the
/// system default if `None`, empty, or unplugged).
pub fn open_input_device(device_id: Option<&str>) -> Result<Box<dyn AudioInput>, String> {
    let dev = device_id.map(str::trim).filter(|s| !s.is_empty());
    #[cfg(target_os = "linux")]
    {
        if let Some(id) = dev {
            if let Ok(input) =
                pulse::PulseStream::open_record_device("CPX Call", "Microfone", Some(id))
            {
                return Ok(Box::new(input));
            }
        }
        if let Ok(input) = pulse::PulseStream::open_record_device("CPX Call", "Microfone", None) {
            return Ok(Box::new(input));
        }
    }
    #[cfg(windows)]
    {
        if let Ok(input) = wasapi::WasapiInput::open(dev) {
            return Ok(Box::new(input));
        }
    }
    let _ = dev;
    Ok(Box::new(NullAudio))
}

/// Opens the best available OS audio playback device (PulseAudio/PipeWire on
/// Linux, WASAPI on Windows; falls back to `NullAudio` when unavailable).
pub fn open_default_output() -> Result<Box<dyn AudioOutput>, String> {
    open_output_device(None)
}

/// Opens a specific speaker/headphone endpoint by `device_id` (falling back to
/// the system default if `None`, empty, or unplugged).
pub fn open_output_device(device_id: Option<&str>) -> Result<Box<dyn AudioOutput>, String> {
    let dev = device_id.map(str::trim).filter(|s| !s.is_empty());
    #[cfg(target_os = "linux")]
    {
        if let Some(id) = dev {
            if let Ok(output) =
                pulse::PulseStream::open_playback_device("CPX Call", "Voz e tela", Some(id))
            {
                return Ok(Box::new(output));
            }
        }
        if let Ok(output) = pulse::PulseStream::open_playback_device("CPX Call", "Voz e tela", None)
        {
            return Ok(Box::new(output));
        }
    }
    #[cfg(windows)]
    {
        if let Ok(output) = wasapi::WasapiOutput::open(dev) {
            return Ok(Box::new(output));
        }
    }
    let _ = dev;
    Ok(Box::new(NullAudio))
}

/// Opens the system desktop/game audio loopback monitor (stereo 48 kHz float32).
///
/// - On Linux: queries the default PipeWire/PulseAudio sink via `pactl` and
///   opens its `<sink>.monitor` source through `libpulse-simple.so.0`.
/// - On Windows: opens WASAPI Process Loopback excluding CPX Call's own PID
///   (zero call echo), or standard render loopback on older Windows 10 builds.
pub fn open_system_audio_monitor() -> Result<Box<dyn StereoAudioInput>, String> {
    open_system_audio_monitor_for_pid(None)
}

/// Opens stereo 48 kHz desktop/app audio loopback. On Windows, when `target_pid`
/// is `Some(pid)` (sharing a specific window), captures ONLY that app's process
/// tree via WASAPI Process Loopback; when `None` (sharing a monitor), captures
/// system audio excluding CPX Call's own PID so call voices never echo.
pub fn open_system_audio_monitor_for_pid(
    target_pid: Option<u32>,
) -> Result<Box<dyn StereoAudioInput>, String> {
    #[cfg(target_os = "linux")]
    {
        let _ = target_pid;
        let monitor = pulse::default_sink_monitor()?;
        let stream = pulse::PulseStream::open_record_stereo(
            "CPX Call",
            "Som da tela",
            Some(monitor.as_str()),
        )?;
        Ok(Box::new(stream))
    }
    #[cfg(windows)]
    {
        let stream = wasapi::WasapiLoopback::open(target_pid)?;
        Ok(Box::new(stream))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = target_pid;
        Err("captura de som da tela ainda não implementada neste sistema".to_owned())
    }
}

#[cfg(target_os = "linux")]
mod pulse {
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::ptr::null;

    use crate::jitter::{FRAME_SAMPLES, SAMPLE_RATE};

    use super::{AudioDeviceInfo, AudioInput, AudioOutput, StereoAudioInput};

    /// Lists PulseAudio / PipeWire input sources (excluding `.monitor` loopback
    /// sources) or output sinks via `pactl`.
    pub fn list_devices(capture: bool) -> Vec<AudioDeviceInfo> {
        let kind = if capture { "sources" } else { "sinks" };
        let Ok(out) = std::process::Command::new("pactl")
            .args(["list", kind])
            .output()
        else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let mut devices = Vec::new();
        let mut cur_name: Option<String> = None;
        let mut cur_desc: Option<String> = None;
        let flush = |name: &mut Option<String>,
                     desc: &mut Option<String>,
                     out: &mut Vec<AudioDeviceInfo>| {
            if let Some(id) = name.take() {
                let d = desc.take().unwrap_or_else(|| id.clone());
                if !capture || !id.ends_with(".monitor") {
                    out.push(AudioDeviceInfo { id, name: d });
                }
            } else {
                desc.take();
            }
        };
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("Source #") || trimmed.starts_with("Sink #") {
                flush(&mut cur_name, &mut cur_desc, &mut devices);
            } else if let Some(rest) = trimmed.strip_prefix("Name:") {
                cur_name = Some(rest.trim().to_owned());
            } else if let Some(rest) = trimmed.strip_prefix("Description:") {
                cur_desc = Some(rest.trim().to_owned());
            }
        }
        flush(&mut cur_name, &mut cur_desc, &mut devices);
        devices
    }

    /// Resolves the PulseAudio / PipeWire-Pulse monitor source name for the
    /// default output sink (e.g. `alsa_output.pci-0000_00_1f.3.analog-stereo.monitor`).
    pub fn default_sink_monitor() -> Result<String, String> {
        if let Ok(out) = std::process::Command::new("pactl")
            .arg("get-default-sink")
            .output()
        {
            if out.status.success() {
                let sink = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !sink.is_empty() && !sink.starts_with("@") {
                    return Ok(format!("{sink}.monitor"));
                }
            }
        }
        if let Ok(out) = std::process::Command::new("pactl").arg("info").output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    if let Some(rest) = line.strip_prefix("Default Sink:") {
                        let sink = rest.trim();
                        if !sink.is_empty() {
                            return Ok(format!("{sink}.monitor"));
                        }
                    }
                }
            }
        }
        Err("não foi possível descobrir o monitor de áudio do sistema (pactl)".to_owned())
    }

    const PA_STREAM_PLAYBACK: c_int = 1;
    const PA_STREAM_RECORD: c_int = 2;
    const PA_SAMPLE_FLOAT32LE: c_int = 5;

    #[repr(C)]
    struct PaSampleSpec {
        format: c_int,
        rate: u32,
        channels: u8,
    }

    #[repr(C)]
    struct PaBufferAttr {
        maxlength: u32,
        tlength: u32,
        prebuf: u32,
        minreq: u32,
        fragsize: u32,
    }

    type FnSimpleNew = unsafe extern "C" fn(
        *const c_char,
        *const c_char,
        c_int,
        *const c_char,
        *const c_char,
        *const PaSampleSpec,
        *const c_void,
        *const PaBufferAttr,
        *mut c_int,
    ) -> *mut c_void;
    type FnSimpleRead = unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *mut c_int) -> c_int;
    type FnSimpleWrite =
        unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;
    type FnSimpleFree = unsafe extern "C" fn(*mut c_void);

    struct PulseLib {
        handle: *mut c_void,
        new: FnSimpleNew,
        read: FnSimpleRead,
        write: FnSimpleWrite,
        free: FnSimpleFree,
    }

    unsafe impl Send for PulseLib {}

    impl PulseLib {
        fn load() -> Result<Self, String> {
            unsafe {
                let name = CString::new("libpulse-simple.so.0").unwrap();
                let handle = libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
                if handle.is_null() {
                    return Err("libpulse-simple.so.0 indisponível".to_owned());
                }
                let sym = |n: &str| -> Result<*mut c_void, String> {
                    let c = CString::new(n).unwrap();
                    let p = libc::dlsym(handle, c.as_ptr());
                    if p.is_null() {
                        Err(format!("símbolo {n} não encontrado"))
                    } else {
                        Ok(p)
                    }
                };
                let new: FnSimpleNew = std::mem::transmute(sym("pa_simple_new")?);
                let read: FnSimpleRead = std::mem::transmute(sym("pa_simple_read")?);
                let write: FnSimpleWrite = std::mem::transmute(sym("pa_simple_write")?);
                let free: FnSimpleFree = std::mem::transmute(sym("pa_simple_free")?);
                Ok(Self {
                    handle,
                    new,
                    read,
                    write,
                    free,
                })
            }
        }
    }

    impl Drop for PulseLib {
        fn drop(&mut self) {
            unsafe {
                libc::dlclose(self.handle);
            }
        }
    }

    pub struct PulseStream {
        lib: PulseLib,
        raw: *mut c_void,
    }

    unsafe impl Send for PulseStream {}

    impl PulseStream {
        pub fn open_record_device(
            app: &str,
            desc: &str,
            device: Option<&str>,
        ) -> Result<Self, String> {
            Self::open(app, desc, device, PA_STREAM_RECORD, 1)
        }

        pub fn open_record_stereo(
            app: &str,
            desc: &str,
            device: Option<&str>,
        ) -> Result<Self, String> {
            Self::open(app, desc, device, PA_STREAM_RECORD, 2)
        }

        pub fn open_playback_device(
            app: &str,
            desc: &str,
            device: Option<&str>,
        ) -> Result<Self, String> {
            Self::open(app, desc, device, PA_STREAM_PLAYBACK, 2)
        }

        fn open(
            app: &str,
            desc: &str,
            device: Option<&str>,
            dir: c_int,
            channels: u8,
        ) -> Result<Self, String> {
            let lib = PulseLib::load()?;
            let c_app = CString::new(app).unwrap();
            let c_desc = CString::new(desc).unwrap();
            let c_dev = device.and_then(|d| CString::new(d).ok());
            let spec = PaSampleSpec {
                format: PA_SAMPLE_FLOAT32LE,
                rate: SAMPLE_RATE,
                channels,
            };
            let frame_bytes = (FRAME_SAMPLES * channels as usize * 4) as u32;
            let attr = PaBufferAttr {
                maxlength: u32::MAX,
                tlength: frame_bytes * 2,
                prebuf: u32::MAX,
                minreq: u32::MAX,
                fragsize: frame_bytes,
            };
            let mut err: c_int = 0;
            let raw = unsafe {
                (lib.new)(
                    null(),
                    c_app.as_ptr(),
                    dir,
                    c_dev.as_ref().map_or(null(), |d| d.as_ptr()),
                    c_desc.as_ptr(),
                    &spec,
                    null(),
                    &attr,
                    &mut err,
                )
            };
            if raw.is_null() {
                return Err(format!("pa_simple_new falhou (código {err})"));
            }
            Ok(Self { lib, raw })
        }
    }

    impl Drop for PulseStream {
        fn drop(&mut self) {
            unsafe {
                (self.lib.free)(self.raw);
            }
        }
    }

    impl AudioInput for PulseStream {
        fn read_frame(&mut self, out: &mut [f32; FRAME_SAMPLES]) -> bool {
            let mut err: c_int = 0;
            let rc = unsafe {
                (self.lib.read)(
                    self.raw,
                    out.as_mut_ptr().cast(),
                    std::mem::size_of_val(out),
                    &mut err,
                )
            };
            rc == 0
        }
    }

    impl AudioOutput for PulseStream {
        fn write_frame(&mut self, stereo: &[f32; FRAME_SAMPLES * 2]) -> bool {
            let mut err: c_int = 0;
            let rc = unsafe {
                (self.lib.write)(
                    self.raw,
                    stereo.as_ptr().cast(),
                    std::mem::size_of_val(stereo),
                    &mut err,
                )
            };
            rc == 0
        }
    }

    impl StereoAudioInput for PulseStream {
        fn read_stereo_frame(&mut self, out: &mut [f32; FRAME_SAMPLES * 2]) -> bool {
            let mut err: c_int = 0;
            let rc = unsafe {
                (self.lib.read)(
                    self.raw,
                    out.as_mut_ptr().cast(),
                    std::mem::size_of_val(out),
                    &mut err,
                )
            };
            rc == 0
        }
    }
}

#[cfg(windows)]
mod wasapi {
    use std::mem::{size_of, ManuallyDrop};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use windows::core::{implement, IUnknown, Interface, Ref, GUID, HRESULT, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, E_NOINTERFACE, HANDLE, PROPERTYKEY};
    use windows::Win32::Media::Audio::{
        eCapture, eCommunications, eConsole, eRender, ActivateAudioInterfaceAsync, EDataFlow,
        IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
        IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
        IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
        AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, DEVICE_STATE_ACTIVE,
        PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
        PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        WAVEFORMATEX,
    };
    use windows::Win32::System::Com::StructuredStorage::{
        PropVariantClear, PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IAgileObject,
        IAgileObject_Impl, BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
    };
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::Win32::System::Variant::{VT_BLOB, VT_LPWSTR};

    use crate::jitter::{FRAME_SAMPLES, SAMPLE_RATE};

    use super::{AudioDeviceInfo, AudioInput, AudioOutput, StereoAudioInput};

    /// `PKEY_Device_FriendlyName` (`{a45c254e-df1c-4efd-8020-67d146a850e0}`, pid 14).
    const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };

    pub fn list_devices(capture: bool) -> Vec<AudioDeviceInfo> {
        let _com = ComGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
        let flow = if capture { eCapture } else { eRender };
        let Ok(enumerator) = (unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        }) else {
            return Vec::new();
        };
        let Ok(collection) = (unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) })
        else {
            return Vec::new();
        };
        let count = unsafe { collection.GetCount() }.unwrap_or(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(dev) = (unsafe { collection.Item(i) }) else {
                continue;
            };
            let id = match unsafe { dev.GetId() } {
                Ok(pwstr) => {
                    let s = unsafe { pwstr.to_string() }.unwrap_or_default();
                    unsafe { CoTaskMemFree(Some(pwstr.0.cast())) };
                    s
                }
                Err(_) => continue,
            };
            if id.is_empty() {
                continue;
            }
            let mut friendly = String::new();
            if let Ok(store) = unsafe { dev.OpenPropertyStore(STGM_READ) } {
                if let Ok(mut pv) = unsafe { store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME) } {
                    unsafe {
                        if pv.Anonymous.Anonymous.vt == VT_LPWSTR {
                            let pw = pv.Anonymous.Anonymous.Anonymous.pwszVal;
                            if !pw.is_null() {
                                friendly = pw.to_string().unwrap_or_default();
                            }
                        }
                        let _ = PropVariantClear(&mut pv);
                    }
                }
            }
            if friendly.is_empty() {
                friendly = format!("{} {}", if capture { "Microfone" } else { "Saída" }, i + 1);
            }
            out.push(AudioDeviceInfo { id, name: friendly });
        }
        out
    }

    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    const CAPTURE_BUFFER_100NS: i64 = 400_000; // 40 ms
    const RENDER_BUFFER_100NS: i64 = 600_000; // 60 ms
    const LOOPBACK_BUFFER_100NS: i64 = 200_000; // 20 ms

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct EventGuard(HANDLE);
    impl Drop for EventGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn make_float_wfx(channels: u16) -> WAVEFORMATEX {
        let bytes_per_frame = channels * size_of::<f32>() as u16;
        WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: channels,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * u32::from(bytes_per_frame),
            nBlockAlign: bytes_per_frame,
            wBitsPerSample: 32,
            cbSize: 0,
        }
    }

    fn open_client(flow: EDataFlow, device_id: Option<&str>) -> Result<IAudioClient, String> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|e| format!("MMDeviceEnumerator: {}", e.message()))?;
        let device = if let Some(id) = device_id.filter(|s| !s.is_empty()) {
            let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
            unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }.or_else(|_| unsafe {
                enumerator
                    .GetDefaultAudioEndpoint(flow, eCommunications)
                    .or_else(|_| enumerator.GetDefaultAudioEndpoint(flow, eConsole))
            })
        } else {
            unsafe {
                enumerator
                    .GetDefaultAudioEndpoint(flow, eCommunications)
                    .or_else(|_| enumerator.GetDefaultAudioEndpoint(flow, eConsole))
            }
        }
        .map_err(|e| format!("dispositivo de áudio indisponível: {}", e.message()))?;
        unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("IAudioClient::Activate: {}", e.message()))
    }

    #[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
    struct ActivationHandler {
        tx: Mutex<Option<Sender<windows::core::Result<IAudioClient>>>>,
    }

    impl IAgileObject_Impl for ActivationHandler_Impl {}

    impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
        fn ActivateCompleted(
            &self,
            activateoperation: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
        ) -> windows::core::Result<()> {
            let result = (|| -> windows::core::Result<IAudioClient> {
                let op = activateoperation.ok()?;
                let mut hr = HRESULT(0);
                let mut unk: Option<IUnknown> = None;
                unsafe { op.GetActivateResult(&mut hr, &mut unk)? };
                hr.ok()?;
                let unk = unk.ok_or_else(|| windows::core::Error::from(E_NOINTERFACE))?;
                unk.cast::<IAudioClient>()
            })();
            if let Some(tx) = self.tx.lock().ok().and_then(|mut g| g.take()) {
                let _ = tx.send(result);
            }
            Ok(())
        }
    }

    fn activate_process_loopback(target_pid: Option<u32>) -> Result<IAudioClient, String> {
        let own_pid = std::process::id();
        let (pid, mode) = match target_pid {
            Some(p) if p != 0 && p != own_pid => {
                (p, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE)
            }
            _ => (own_pid, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE),
        };
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: mode,
                },
            },
        };
        // Wrap `PROPVARIANT` in `ManuallyDrop` so `PROPVARIANT::drop` does NOT
        // invoke `PropVariantClear` -> `CoTaskMemFree` on our stack-allocated `params`
        // (which causes an immediate `STATUS_HEAP_CORRUPTION` crash on Windows).
        let prop = ManuallyDrop::new(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_BLOB,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 {
                        blob: BLOB {
                            cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                            pBlobData: (&mut params as *mut AUDIOCLIENT_ACTIVATION_PARAMS)
                                .cast::<u8>(),
                        },
                    },
                }),
            },
        });

        let (tx, rx) = mpsc::channel();
        let handler: IActivateAudioInterfaceCompletionHandler = ActivationHandler {
            tx: Mutex::new(Some(tx)),
        }
        .into();

        let op = unsafe {
            ActivateAudioInterfaceAsync(
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
                &IAudioClient::IID,
                Some(&*prop),
                &handler,
            )
            .map_err(|e| format!("WASAPI Process Loopback indisponível: {}", e.message()))?
        };
        let result = rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|_| "WASAPI Process Loopback não respondeu".to_owned())?
            .map_err(|e| format!("WASAPI Process Loopback: {}", e.message()));
        drop(op);
        result
    }

    /// Real-time 48 kHz mono float32 WASAPI microphone capture.
    pub struct WasapiInput {
        rx: Receiver<[f32; FRAME_SAMPLES]>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl WasapiInput {
        pub fn open(device_id: Option<&str>) -> Result<Self, String> {
            let stop = Arc::new(AtomicBool::new(false));
            let stop_t = stop.clone();
            let dev_owned = device_id.map(str::to_owned);
            let (frame_tx, frame_rx) = mpsc::sync_channel::<[f32; FRAME_SAMPLES]>(8);
            let (ready_tx, ready_rx) = mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("cpx-wasapi-mic".to_owned())
                .spawn(move || run_capture_mono(dev_owned, stop_t, frame_tx, ready_tx))
                .map_err(|e| format!("thread WASAPI mic: {e}"))?;
            match ready_rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(())) => Ok(Self {
                    rx: frame_rx,
                    stop,
                    thread: Some(thread),
                }),
                Ok(Err(e)) => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = thread.join();
                    Err(e)
                }
                Err(_) => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = thread.join();
                    Err("timeout ao abrir microfone WASAPI".to_owned())
                }
            }
        }
    }

    impl AudioInput for WasapiInput {
        fn read_frame(&mut self, out: &mut [f32; FRAME_SAMPLES]) -> bool {
            match self.rx.recv_timeout(Duration::from_millis(60)) {
                Ok(frame) => {
                    *out = frame;
                    true
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    out.fill(0.0);
                    !self.stop.load(Ordering::Relaxed)
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => false,
            }
        }
    }

    impl Drop for WasapiInput {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn run_capture_mono(
        device_id: Option<String>,
        stop: Arc<AtomicBool>,
        tx: SyncSender<[f32; FRAME_SAMPLES]>,
        ready: Sender<Result<(), String>>,
    ) {
        let _com = ComGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
        let client = match open_client(eCapture, device_id.as_deref()) {
            Ok(c) => c,
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
        let wfx = make_float_wfx(1);
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let setup = (|| -> windows::core::Result<(EventGuard, IAudioCaptureClient)> {
            unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags,
                    CAPTURE_BUFFER_100NS,
                    0,
                    &wfx,
                    None,
                )?;
                let ev = EventGuard(CreateEventW(None, false, false, PCWSTR::null())?);
                client.SetEventHandle(ev.0)?;
                let cap: IAudioCaptureClient = client.GetService()?;
                client.Start()?;
                Ok((ev, cap))
            }
        })();
        let (event, capture) = match setup {
            Ok(pair) => pair,
            Err(e) => {
                let _ = ready.send(Err(format!("WASAPI mic init: {}", e.message())));
                return;
            }
        };
        let _ = ready.send(Ok(()));

        let silent_flag = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
        let mut pending: Vec<f32> = Vec::with_capacity(FRAME_SAMPLES * 4);
        while !stop.load(Ordering::Relaxed) {
            unsafe {
                let _ = WaitForSingleObject(event.0, 20);
            }
            loop {
                let next = match unsafe { capture.GetNextPacketSize() } {
                    Ok(n) => n,
                    Err(_) => break,
                };
                if next == 0 {
                    break;
                }
                let mut ptr: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut bflags = 0u32;
                if unsafe {
                    capture
                        .GetBuffer(&mut ptr, &mut frames, &mut bflags, None, None)
                        .is_err()
                } {
                    break;
                }
                if frames > 0 {
                    if (bflags & silent_flag) != 0 || ptr.is_null() {
                        pending.resize(pending.len() + frames as usize, 0.0);
                    } else {
                        let slice = unsafe {
                            std::slice::from_raw_parts(ptr.cast::<f32>(), frames as usize)
                        };
                        pending.extend_from_slice(slice);
                    }
                }
                let _ = unsafe { capture.ReleaseBuffer(frames) };
            }
            let mut offset = 0;
            while pending.len().saturating_sub(offset) >= FRAME_SAMPLES {
                let mut frame = [0.0f32; FRAME_SAMPLES];
                frame.copy_from_slice(&pending[offset..offset + FRAME_SAMPLES]);
                offset += FRAME_SAMPLES;
                if tx.try_send(frame).is_err() && stop.load(Ordering::Relaxed) {
                    break;
                }
            }
            if offset > 0 {
                pending.drain(..offset);
            }
        }
        let _ = unsafe { client.Stop() };
    }

    /// Real-time 48 kHz stereo float32 WASAPI audio output.
    pub struct WasapiOutput {
        tx: Option<SyncSender<[f32; FRAME_SAMPLES * 2]>>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl WasapiOutput {
        pub fn open(device_id: Option<&str>) -> Result<Self, String> {
            let stop = Arc::new(AtomicBool::new(false));
            let stop_t = stop.clone();
            let dev_owned = device_id.map(str::to_owned);
            let (frame_tx, frame_rx) = mpsc::sync_channel::<[f32; FRAME_SAMPLES * 2]>(6);
            let (ready_tx, ready_rx) = mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("cpx-wasapi-out".to_owned())
                .spawn(move || run_render_stereo(dev_owned, stop_t, frame_rx, ready_tx))
                .map_err(|e| format!("thread WASAPI saída: {e}"))?;
            match ready_rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(())) => Ok(Self {
                    tx: Some(frame_tx),
                    stop,
                    thread: Some(thread),
                }),
                Ok(Err(e)) => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = thread.join();
                    Err(e)
                }
                Err(_) => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = thread.join();
                    Err("timeout ao abrir saída WASAPI".to_owned())
                }
            }
        }
    }

    impl AudioOutput for WasapiOutput {
        fn write_frame(&mut self, stereo: &[f32; FRAME_SAMPLES * 2]) -> bool {
            let Some(tx) = self.tx.as_ref() else {
                return false;
            };
            match tx.try_send(*stereo) {
                Ok(()) | Err(mpsc::TrySendError::Full(_)) => true,
                Err(mpsc::TrySendError::Disconnected(_)) => false,
            }
        }
    }

    impl Drop for WasapiOutput {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            self.tx.take();
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn run_render_stereo(
        device_id: Option<String>,
        stop: Arc<AtomicBool>,
        rx: Receiver<[f32; FRAME_SAMPLES * 2]>,
        ready: Sender<Result<(), String>>,
    ) {
        let _com = ComGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
        let client = match open_client(eRender, device_id.as_deref()) {
            Ok(c) => c,
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
        let wfx = make_float_wfx(2);
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let setup = (|| -> windows::core::Result<(EventGuard, IAudioRenderClient, u32)> {
            unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags,
                    RENDER_BUFFER_100NS,
                    0,
                    &wfx,
                    None,
                )?;
                let buf_frames = client.GetBufferSize()?;
                let ev = EventGuard(CreateEventW(None, false, false, PCWSTR::null())?);
                client.SetEventHandle(ev.0)?;
                let render: IAudioRenderClient = client.GetService()?;
                // Pre-fill silence so playback starts cleanly without underrun.
                if let Ok(ptr) = render.GetBuffer(buf_frames) {
                    let dst =
                        std::slice::from_raw_parts_mut(ptr.cast::<f32>(), buf_frames as usize * 2);
                    dst.fill(0.0);
                    let _ = render.ReleaseBuffer(buf_frames, 0);
                }
                client.Start()?;
                Ok((ev, render, buf_frames))
            }
        })();
        let (event, render, buffer_frames) = match setup {
            Ok(triple) => triple,
            Err(e) => {
                let _ = ready.send(Err(format!("WASAPI saída init: {}", e.message())));
                return;
            }
        };
        let _ = ready.send(Ok(()));

        let mut pending: Vec<f32> = Vec::with_capacity(FRAME_SAMPLES * 2 * 4);
        while !stop.load(Ordering::Relaxed) {
            unsafe {
                let _ = WaitForSingleObject(event.0, 20);
            }
            loop {
                match rx.try_recv() {
                    Ok(frame) => {
                        if pending.len() < FRAME_SAMPLES * 2 * 6 {
                            pending.extend_from_slice(&frame);
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        let _ = unsafe { client.Stop() };
                        return;
                    }
                }
            }
            let padding = match unsafe { client.GetCurrentPadding() } {
                Ok(p) => p,
                Err(_) => continue,
            };
            let avail_frames = buffer_frames.saturating_sub(padding) as usize;
            if avail_frames == 0 {
                continue;
            }
            let Ok(ptr) = (unsafe { render.GetBuffer(avail_frames as u32) }) else {
                continue;
            };
            let dst =
                unsafe { std::slice::from_raw_parts_mut(ptr.cast::<f32>(), avail_frames * 2) };
            let available_samples = pending.len().min(dst.len());
            if available_samples > 0 {
                dst[..available_samples].copy_from_slice(&pending[..available_samples]);
                pending.drain(..available_samples);
            }
            if available_samples < dst.len() {
                dst[available_samples..].fill(0.0);
            }
            let _ = unsafe { render.ReleaseBuffer(avail_frames as u32, 0) };
        }
        let _ = unsafe { client.Stop() };
    }

    /// Real-time 48 kHz stereo float32 WASAPI Process Loopback (per-PID or
    /// anti-echo system loopback).
    pub struct WasapiLoopback {
        rx: Receiver<[f32; FRAME_SAMPLES * 2]>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl WasapiLoopback {
        pub fn open(target_pid: Option<u32>) -> Result<Self, String> {
            let stop = Arc::new(AtomicBool::new(false));
            let stop_t = stop.clone();
            let (frame_tx, frame_rx) = mpsc::sync_channel::<[f32; FRAME_SAMPLES * 2]>(8);
            let (ready_tx, ready_rx) = mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("cpx-wasapi-loopback".to_owned())
                .spawn(move || run_capture_loopback(target_pid, stop_t, frame_tx, ready_tx))
                .map_err(|e| format!("thread WASAPI loopback: {e}"))?;
            match ready_rx.recv_timeout(Duration::from_secs(4)) {
                Ok(Ok(())) => Ok(Self {
                    rx: frame_rx,
                    stop,
                    thread: Some(thread),
                }),
                Ok(Err(e)) => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = thread.join();
                    Err(e)
                }
                Err(_) => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = thread.join();
                    Err("timeout ao ativar som da tela WASAPI".to_owned())
                }
            }
        }
    }

    impl StereoAudioInput for WasapiLoopback {
        fn read_stereo_frame(&mut self, out: &mut [f32; FRAME_SAMPLES * 2]) -> bool {
            match self.rx.recv_timeout(Duration::from_millis(40)) {
                Ok(frame) => {
                    *out = frame;
                    true
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    out.fill(0.0);
                    !self.stop.load(Ordering::Relaxed)
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => false,
            }
        }
    }

    impl Drop for WasapiLoopback {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn run_capture_loopback(
        target_pid: Option<u32>,
        stop: Arc<AtomicBool>,
        tx: SyncSender<[f32; FRAME_SAMPLES * 2]>,
        ready: Sender<Result<(), String>>,
    ) {
        let _com = ComGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
        // Prefer kernel-isolated Process Loopback (Windows 10 2004+ / Windows 11);
        // fall back to standard default render loopback on older Windows builds.
        let client =
            match activate_process_loopback(target_pid).or_else(|_| open_client(eRender, None)) {
                Ok(c) => c,
                Err(e) => {
                    let _ = ready.send(Err(e));
                    return;
                }
            };
        let wfx = make_float_wfx(2);
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let setup = (|| -> windows::core::Result<(EventGuard, IAudioCaptureClient)> {
            unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags,
                    LOOPBACK_BUFFER_100NS,
                    0,
                    &wfx,
                    None,
                )?;
                let ev = EventGuard(CreateEventW(None, false, false, PCWSTR::null())?);
                client.SetEventHandle(ev.0)?;
                let cap: IAudioCaptureClient = client.GetService()?;
                client.Start()?;
                Ok((ev, cap))
            }
        })();
        let (event, capture) = match setup {
            Ok(pair) => pair,
            Err(e) => {
                let _ = ready.send(Err(format!("WASAPI loopback init: {}", e.message())));
                return;
            }
        };
        let _ = ready.send(Ok(()));

        let silent_flag = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
        const STEREO_FRAME: usize = FRAME_SAMPLES * 2;
        let mut pending: Vec<f32> = Vec::with_capacity(STEREO_FRAME * 4);
        while !stop.load(Ordering::Relaxed) {
            unsafe {
                let _ = WaitForSingleObject(event.0, 20);
            }
            loop {
                let next = match unsafe { capture.GetNextPacketSize() } {
                    Ok(n) => n,
                    Err(_) => break,
                };
                if next == 0 {
                    break;
                }
                let mut ptr: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut bflags = 0u32;
                if unsafe {
                    capture
                        .GetBuffer(&mut ptr, &mut frames, &mut bflags, None, None)
                        .is_err()
                } {
                    break;
                }
                if frames > 0 {
                    let samples = frames as usize * 2;
                    if (bflags & silent_flag) != 0 || ptr.is_null() {
                        pending.resize(pending.len() + samples, 0.0);
                    } else {
                        let slice =
                            unsafe { std::slice::from_raw_parts(ptr.cast::<f32>(), samples) };
                        pending.extend_from_slice(slice);
                    }
                }
                let _ = unsafe { capture.ReleaseBuffer(frames) };
            }
            let mut offset = 0;
            while pending.len().saturating_sub(offset) >= STEREO_FRAME {
                let mut frame = [0.0f32; STEREO_FRAME];
                frame.copy_from_slice(&pending[offset..offset + STEREO_FRAME]);
                offset += STEREO_FRAME;
                if tx.try_send(frame).is_err() && stop.load(Ordering::Relaxed) {
                    break;
                }
            }
            if offset > 0 {
                pending.drain(..offset);
            }
        }
        let _ = unsafe { client.Stop() };
    }
}
