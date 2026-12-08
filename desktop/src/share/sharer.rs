//! The sharing thread: Windows Graphics Capture of the primary monitor feeds
//! the converter; the asynchronous encoder asks for frames (NeedInput) and
//! hands them out (HaveOutput). Commands (keyframe, bitrate, stop) arrive on
//! a channel and are applied between frames.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{Interface, Ref};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, HMONITOR, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

use super::gpu::{create_device, Converter, Encoder};
use super::{h264, rtp_time, AccessUnit, CaptureTarget, Config, Stats, KEYFRAME_MIN_GAP};

// `IDirect3DDevice` wraps a multithread-protected D3D11 device; only accessed
// from the frame-pool callback under the converter mutex.
struct SendWinrtDevice(IDirect3DDevice);
unsafe impl Send for SendWinrtDevice {}
unsafe impl Sync for SendWinrtDevice {}

enum Command {
    Keyframe,
    Bitrate(u32),
    Stop,
}

/// Cloneable handle to send live encoder commands (keyframe, bitrate) from the
/// WebRTC thread while [`Sharer`] stays owned by the session manager.
#[derive(Clone)]
pub struct SharerControl {
    commands: Sender<Command>,
}

impl SharerControl {
    /// Asks for an IDR soon (at most one per KEYFRAME_MIN_GAP).
    pub fn request_keyframe(&self) {
        let _ = self.commands.send(Command::Keyframe);
    }

    pub fn set_bitrate(&self, bps: u32) {
        let _ = self.commands.send(Command::Bitrate(bps));
    }
}

/// Info returned once the capture and GPU encoder finish starting.
struct ReadyInfo {
    encoder: String,
    width: u32,
    height: u32,
}

/// A running share. Dropping it stops the capture too.
pub struct Sharer {
    commands: Sender<Command>,
    encoder_name: String,
    dimensions: (u32, u32),
    thread: Option<JoinHandle<Result<Stats, String>>>,
}

impl Sharer {
    /// Starts capturing the primary monitor; `on_unit` gets every encoded
    /// frame, on the sharing thread. Fails right away if the GPU, the capture
    /// or the hardware encoder can't start.
    pub fn start(
        config: Config,
        on_unit: impl FnMut(AccessUnit) + Send + 'static,
    ) -> Result<Sharer, String> {
        let (commands, inbox) = channel();
        let (ready_tx, ready_rx) = channel();
        let thread = std::thread::Builder::new()
            .name("cpx-compartilhar".to_owned())
            .spawn(move || run(config, inbox, ready_tx, on_unit))
            .map_err(|e| e.to_string())?;
        match ready_rx.recv() {
            Ok(Ok(info)) => Ok(Sharer {
                commands,
                encoder_name: info.encoder,
                dimensions: (info.width, info.height),
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => Err(thread
                .join()
                .map_err(|_| "a captura parou".to_owned())
                .and_then(|r| r.map(|_| ()))
                .err()
                .unwrap_or_else(|| "a captura parou".to_owned())),
        }
    }

    /// Cloneable handle for sending keyframe/bitrate commands from another thread.
    pub fn control(&self) -> SharerControl {
        SharerControl {
            commands: self.commands.clone(),
        }
    }

    /// Friendly name of the selected hardware encoder (e.g. "AMD H.264").
    pub fn encoder_name(&self) -> &str {
        &self.encoder_name
    }

    /// Actual encoded `(width, height)` after fitting to the monitor.
    pub fn dimensions(&self) -> (u32, u32) {
        self.dimensions
    }

    /// Asks for an IDR soon (at most one per KEYFRAME_MIN_GAP).
    pub fn request_keyframe(&self) {
        let _ = self.commands.send(Command::Keyframe);
    }

    pub fn set_bitrate(&self, bps: u32) {
        let _ = self.commands.send(Command::Bitrate(bps));
    }

    pub fn stop(mut self) -> Result<Stats, String> {
        self.finish()
    }

    fn finish(&mut self) -> Result<Stats, String> {
        let _ = self.commands.send(Command::Stop);
        match self.thread.take() {
            Some(thread) => thread
                .join()
                .map_err(|_| "a captura parou de repente".to_owned())?,
            None => Ok(Stats::default()),
        }
    }
}

impl Drop for Sharer {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

fn create_capture_item(target: CaptureTarget) -> windows::core::Result<GraphicsCaptureItem> {
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    unsafe {
        match target {
            CaptureTarget::Window(raw) => interop.CreateForWindow(HWND(raw as *mut c_void)),
            CaptureTarget::Monitor(raw) => interop
                .CreateForMonitor(HMONITOR(raw as *mut c_void))
                .or_else(|_| {
                    let primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
                    interop.CreateForMonitor(primary)
                }),
            CaptureTarget::PrimaryMonitor => {
                let primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
                interop.CreateForMonitor(primary)
            }
        }
    }
}

fn run(
    mut config: Config,
    inbox: Receiver<Command>,
    ready: Sender<Result<ReadyInfo, String>>,
    mut on_unit: impl FnMut(AccessUnit),
) -> Result<Stats, String> {
    let setup = (|| -> windows::core::Result<_> {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED); // already on: fine
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        }
        let gpu = create_device()?;
        let item = create_capture_item(config.target)?;
        let size = item.Size()?;
        let src_w = size.Width.max(2) as u32;
        let src_h = size.Height.max(2) as u32;
        if config.width == 0 {
            let (w, h) = super::fit_dimensions(src_w, src_h, config.height);
            config.width = w;
            config.height = h;
        }
        let winrt_device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&gpu.device.cast::<IDXGIDevice>()?)? }
                .cast()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsBorderRequired(false); // newer Windows builds; best effort
        let _ = session.SetIsCursorCaptureEnabled(true);
        let encoder = Encoder::new(&gpu, &config)?;
        let converter = Converter::new(&gpu, src_w, src_h, &config)?;
        Ok((
            gpu,
            item,
            size,
            winrt_device,
            pool,
            session,
            encoder,
            converter,
        ))
    })();
    let (_gpu, item, initial_size, winrt_device, pool, session, encoder, converter) = match setup {
        Ok(parts) => parts,
        Err(err) => {
            let message = format!("não deu para começar a captura: {}", err.message());
            let _ = ready.send(Err(message.clone()));
            return Err(message);
        }
    };

    let item_closed = Arc::new(AtomicBool::new(false));
    {
        let item_closed = item_closed.clone();
        let closed_handler = TypedEventHandler::new(move |_: Ref<GraphicsCaptureItem>, _| {
            item_closed.store(true, Ordering::Relaxed);
            Ok(())
        });
        let _ = item.Closed(&closed_handler);
    }

    let stats = Arc::new(Mutex::new(Stats {
        encoder: encoder.name.clone(),
        rate_control: encoder.rate_control.clone(),
        ..Stats::default()
    }));
    let ring: Vec<ID3D11Texture2D> = converter.ring.iter().map(|(t, _)| t.clone()).collect();
    let converter = Arc::new(Mutex::new(converter));
    // Capture → encoder: the newest converted frame (ring index).
    let (frames_tx, frames) = sync_channel::<usize>(1);
    let interval = Duration::from_micros(1_000_000 / config.fps.max(1) as u64);
    let last_capture = Arc::new(Mutex::new(Instant::now() - interval));
    let last_size = Arc::new(Mutex::new(initial_size));
    let winrt_device = Arc::new(SendWinrtDevice(winrt_device));
    {
        let (stats, converter, last_capture, last_size, winrt_device) = (
            stats.clone(),
            converter.clone(),
            last_capture.clone(),
            last_size.clone(),
            winrt_device.clone(),
        );
        let handler = TypedEventHandler::new(move |pool: Ref<Direct3D11CaptureFramePool>, _| {
            let pool = pool.ok()?;
            let frame = pool.TryGetNextFrame()?;
            if let Ok(content_size) = frame.ContentSize() {
                if content_size.Width > 1 && content_size.Height > 1 {
                    let mut prev = last_size.lock().unwrap();
                    if content_size.Width != prev.Width || content_size.Height != prev.Height {
                        *prev = content_size;
                        let mut conv = converter.lock().unwrap();
                        if pool
                            .Recreate(
                                &winrt_device.0,
                                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                                2,
                                content_size,
                            )
                            .is_ok()
                        {
                            let _ = conv.resize_input(
                                content_size.Width as u32,
                                content_size.Height as u32,
                            );
                        }
                        return Ok(());
                    }
                }
            }
            let now = Instant::now();
            {
                let mut last = last_capture.lock().unwrap();
                if now.duration_since(*last) < interval.mul_f32(0.9) {
                    return Ok(()); // the screen updates faster than we encode
                }
                *last = now;
            }
            let texture: ID3D11Texture2D = unsafe {
                frame
                    .Surface()?
                    .cast::<IDirect3DDxgiInterfaceAccess>()?
                    .GetInterface()?
            };
            let index = converter.lock().unwrap().convert(&texture)?;
            let mut s = stats.lock().unwrap();
            s.captured += 1;
            if frames_tx.try_send(index).is_err() {
                s.dropped += 1; // the encoder is still busy with the previous one
            }
            Ok(())
        });
        if let Err(err) = pool
            .FrameArrived(&handler)
            .and_then(|_| session.StartCapture())
        {
            let message = format!("não deu para começar a captura: {}", err.message());
            let _ = ready.send(Err(message.clone()));
            return Err(message);
        }
    }
    let _ = ready.send(Ok(ReadyInfo {
        encoder: encoder.name.clone(),
        width: config.width,
        height: config.height,
    }));

    let start = Instant::now();
    let mut pending: HashMap<i64, Instant> = HashMap::new();
    let mut needs = 0u32;
    let mut last: Option<usize> = None;
    let mut next_due = Instant::now();
    let mut last_keyframe_request: Option<Instant> = None;
    let mut keyframe_wanted = false;
    let result = (|| -> windows::core::Result<()> {
        loop {
            if item_closed.load(Ordering::Relaxed) {
                return Ok(());
            }
            // Commands between frames.
            loop {
                match inbox.try_recv() {
                    Ok(Command::Stop) | Err(TryRecvError::Disconnected) => return Ok(()),
                    Ok(Command::Keyframe) => keyframe_wanted = true,
                    Ok(Command::Bitrate(bps)) => {
                        encoder.set_bitrate(bps);
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
            // Encoder events: NeedInput is counted (it won't ask again),
            // HaveOutput carries a finished frame.
            let mut events = Vec::new();
            if needs == 0 {
                // Waits, but wakes for commands at least every frame.
                match unsafe {
                    encoder
                        .events
                        .GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(1))
                } {
                    Ok(event) => events.push(event),
                    Err(_) => std::thread::sleep(Duration::from_millis(1)),
                }
            }
            while let Ok(event) = unsafe {
                encoder
                    .events
                    .GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(1))
            } {
                events.push(event); // MF_EVENT_FLAG_NO_WAIT
            }
            for event in events {
                match MF_EVENT_TYPE(unsafe { event.GetType()? } as i32) {
                    t if t == METransformNeedInput => needs += 1,
                    t if t == METransformHaveOutput => {
                        if let Some(unit) = take_output(&encoder, &mut pending, &stats)? {
                            on_unit(unit);
                        }
                    }
                    _ => {}
                }
            }
            if needs == 0 {
                continue;
            }
            let wait = next_due
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(2));
            let index = match frames.recv_timeout(wait) {
                Ok(index) => Some(index),
                // A still screen sends no frames: repeat the last one at the
                // frame rate, so a viewer who just joined still gets pictures.
                Err(_) if Instant::now() >= next_due && last.is_some() => {
                    stats.lock().unwrap().repeated += 1;
                    last
                }
                Err(_) => None,
            };
            let Some(index) = index else { continue };
            if keyframe_wanted
                && last_keyframe_request.is_none_or(|at| at.elapsed() >= KEYFRAME_MIN_GAP)
            {
                encoder.force_keyframe();
                last_keyframe_request = Some(Instant::now());
                keyframe_wanted = false;
            }
            let fed_at = Instant::now();
            unsafe {
                let buffer =
                    MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &ring[index], 0, false)?;
                if let Ok(two_d) = buffer.cast::<IMF2DBuffer>() {
                    buffer.SetCurrentLength(two_d.GetContiguousLength()?)?;
                }
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buffer)?;
                let time = (fed_at.duration_since(start).as_nanos() / 100) as i64;
                sample.SetSampleTime(time)?;
                sample.SetSampleDuration(10_000_000 / config.fps.max(1) as i64)?;
                pending.insert(time, fed_at);
                encoder.transform.ProcessInput(0, &sample, 0)?;
            }
            needs -= 1;
            last = Some(index);
            next_due = fed_at + interval;
        }
    })();
    let _ = session.Close();
    let _ = pool.Close();
    let final_stats = stats.lock().unwrap().clone();
    result
        .map(|_| final_stats)
        .map_err(|err| format!("a captura parou: {}", err.message()))
}

/// One finished frame out of the encoder, cleaned for RTP.
fn take_output(
    encoder: &Encoder,
    pending: &mut HashMap<i64, Instant>,
    stats: &Mutex<Stats>,
) -> windows::core::Result<Option<AccessUnit>> {
    unsafe {
        let mut out = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            ..Default::default()
        }];
        let mut status = 0;
        encoder.transform.ProcessOutput(0, &mut out, &mut status)?;
        let [mut out] = out;
        let unit = match out.pSample.take() {
            Some(sample) => {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let mut ptr = std::ptr::null_mut();
                let mut len = 0;
                buffer.Lock(&mut ptr, None, Some(&mut len))?;
                let raw = if ptr.is_null() || len == 0 {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(ptr, len as usize).to_vec()
                };
                buffer.Unlock()?;
                if raw.is_empty() {
                    ManuallyDrop::drop(&mut out.pEvents);
                    return Ok(None);
                }
                let data = h264::clean_access_unit(&raw);
                let keyframe = h264::is_keyframe(&data);
                let time = sample.GetSampleTime().unwrap_or(0);
                let latency = pending
                    .remove(&time)
                    .map(|at| at.elapsed())
                    .unwrap_or_default();
                let mut s = stats.lock().unwrap();
                s.encoded += 1;
                s.bytes += data.len() as u64;
                s.filler_bytes += (raw.len() - data.len().min(raw.len())) as u64;
                if keyframe {
                    s.keyframes += 1;
                }
                Some(AccessUnit {
                    data,
                    keyframe,
                    rtp_time: rtp_time(time),
                    encode_latency: latency,
                })
            }
            None => None,
        };
        ManuallyDrop::drop(&mut out.pEvents);
        Ok(unit)
    }
}
