//! Threaded session driver for [`ScreenSender`] (`Str0mSender` by default).
//!
//! Runs a single dedicated thread that owns the `ScreenSender`, polls its UDP
//! sockets and timers, applies viewer signaling commands immediately, accepts
//! encoded H.264 frames via [`FramePusher`] without ever blocking the capture
//! thread, and delivers outbound [`SignalEvent`]s through a callback.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{AudioPacket, Frame, ScreenSender, ShareConfig, SignalEvent, Str0mSender};

/// Maximum non-keyframe frames allowed in flight between the GPU capture
/// thread and the WebRTC sender thread before newer P-frames are dropped.
const MAX_QUEUED_FRAMES: usize = 2;

/// Maximum encoded audio packets queued before older ones are skipped.
const MAX_QUEUED_AUDIO: usize = 8;

/// Poll cap while at least one viewer is active, so non-blocking UDP sockets
/// read STUN, ICE, TWCC and NACK packets promptly.
const ACTIVE_POLL_CAP: Duration = Duration::from_millis(5);

/// Idle poll cap when nobody is watching (the thread still wakes immediately
/// when any command arrives).
const IDLE_POLL_CAP: Duration = Duration::from_millis(50);

enum SessionInput {
    AddViewer(u64),
    RemoveViewer(u64),
    AcceptAnswer { peer_id: u64, sdp: String },
    AddCandidate { peer_id: u64, candidate: String },
    SetBitrateBounds { min_bitrate: u32, max_bitrate: u32 },
    Frame(Frame),
    Audio(AudioPacket),
    Stop,
}

/// Non-blocking handle handed to the audio encoder thread to feed Opus frames
/// into a running [`ShareSession`].
#[derive(Clone)]
pub struct AudioPusher {
    tx: Sender<SessionInput>,
    queued_audio: Arc<AtomicUsize>,
    active_viewers: Arc<AtomicUsize>,
}

impl AudioPusher {
    /// Enqueues an Opus audio packet without blocking the capture thread.
    pub fn push(&self, packet: AudioPacket) -> bool {
        if self.active_viewers.load(Ordering::Relaxed) == 0 {
            return false;
        }
        if self.queued_audio.load(Ordering::Relaxed) >= MAX_QUEUED_AUDIO {
            return false;
        }
        self.queued_audio.fetch_add(1, Ordering::Relaxed);
        if self.tx.send(SessionInput::Audio(packet)).is_err() {
            self.queued_audio.fetch_sub(1, Ordering::Relaxed);
            return false;
        }
        true
    }
}

/// Non-blocking handle handed to the capture/encoder thread to feed H.264
/// frames into a running [`ShareSession`].
#[derive(Clone)]
pub struct FramePusher {
    tx: Sender<SessionInput>,
    queued_frames: Arc<AtomicUsize>,
    active_viewers: Arc<AtomicUsize>,
}

impl FramePusher {
    /// Enqueues `frame` for the session thread. Returns `false` if skipped
    /// (nobody is watching, the queue is full for a non-keyframe, or the
    /// session has already stopped). Never blocks the capture thread.
    pub fn push(&self, frame: Frame) -> bool {
        if self.active_viewers.load(Ordering::Relaxed) == 0 {
            return false;
        }
        if !frame.keyframe && self.queued_frames.load(Ordering::Relaxed) >= MAX_QUEUED_FRAMES {
            return false;
        }
        self.queued_frames.fetch_add(1, Ordering::Relaxed);
        if self.tx.send(SessionInput::Frame(frame)).is_err() {
            self.queued_frames.fetch_sub(1, Ordering::Relaxed);
            return false;
        }
        true
    }
}

/// A running native WebRTC sharing session. Dropping it stops the worker
/// thread and closes all viewer UDP sockets cleanly.
pub struct ShareSession {
    tx: Sender<SessionInput>,
    queued_frames: Arc<AtomicUsize>,
    queued_audio: Arc<AtomicUsize>,
    active_viewers: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

impl ShareSession {
    /// Starts a new session backed by [`Str0mSender`].
    pub fn start(
        config: ShareConfig,
        on_event: impl FnMut(SignalEvent) + Send + 'static,
    ) -> Result<Self, String> {
        let sender = Str0mSender::new(config);
        Self::start_with(sender, on_event)
    }

    /// Starts a new session backed by any [`ScreenSender`] implementation.
    pub fn start_with<S: ScreenSender + Send + 'static>(
        sender: S,
        on_event: impl FnMut(SignalEvent) + Send + 'static,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let queued_frames = Arc::new(AtomicUsize::new(0));
        let queued_audio = Arc::new(AtomicUsize::new(0));
        let active_viewers = Arc::new(AtomicUsize::new(sender.viewer_count()));
        let thread = {
            let queued = queued_frames.clone();
            let audio_q = queued_audio.clone();
            let viewers = active_viewers.clone();
            std::thread::Builder::new()
                .name("cpx-rtc-session".to_owned())
                .spawn(move || run_loop(sender, rx, queued, audio_q, viewers, on_event))
                .map_err(|e| format!("não deu para iniciar o envio WebRTC: {e}"))?
        };
        Ok(Self {
            tx,
            queued_frames,
            queued_audio,
            active_viewers,
            thread: Some(thread),
        })
    }

    /// Returns a cloneable, non-blocking handle for pushing encoded frames.
    pub fn frame_pusher(&self) -> FramePusher {
        FramePusher {
            tx: self.tx.clone(),
            queued_frames: self.queued_frames.clone(),
            active_viewers: self.active_viewers.clone(),
        }
    }

    /// Returns a cloneable, non-blocking handle for pushing encoded Opus audio.
    pub fn audio_pusher(&self) -> AudioPusher {
        AudioPusher {
            tx: self.tx.clone(),
            queued_audio: self.queued_audio.clone(),
            active_viewers: self.active_viewers.clone(),
        }
    }

    pub fn add_viewer(&self, peer_id: u64) {
        let _ = self.tx.send(SessionInput::AddViewer(peer_id));
    }

    pub fn remove_viewer(&self, peer_id: u64) {
        let _ = self.tx.send(SessionInput::RemoveViewer(peer_id));
    }

    pub fn accept_answer(&self, peer_id: u64, sdp: String) {
        let _ = self.tx.send(SessionInput::AcceptAnswer { peer_id, sdp });
    }

    pub fn add_remote_candidate(&self, peer_id: u64, candidate: String) {
        let _ = self
            .tx
            .send(SessionInput::AddCandidate { peer_id, candidate });
    }

    pub fn set_bitrate_bounds(&self, min_bitrate: u32, max_bitrate: u32) {
        let _ = self.tx.send(SessionInput::SetBitrateBounds {
            min_bitrate,
            max_bitrate,
        });
    }

    pub fn stop(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        let _ = self.tx.send(SessionInput::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for ShareSession {
    fn drop(&mut self) {
        self.finish();
    }
}

fn run_loop<S: ScreenSender>(
    mut sender: S,
    inbox: mpsc::Receiver<SessionInput>,
    queued_frames: Arc<AtomicUsize>,
    queued_audio: Arc<AtomicUsize>,
    active_viewers: Arc<AtomicUsize>,
    mut on_event: impl FnMut(SignalEvent),
) {
    loop {
        let mut stop = false;
        while let Ok(input) = inbox.try_recv() {
            if handle_input(
                &mut sender,
                input,
                &queued_frames,
                &queued_audio,
                &active_viewers,
                &mut on_event,
            ) {
                stop = true;
                break;
            }
        }
        if stop {
            break;
        }

        let (events, next_wake) = sender.poll(Instant::now());
        active_viewers.store(sender.viewer_count(), Ordering::Relaxed);
        for ev in events {
            on_event(ev);
        }

        let cap = if sender.viewer_count() > 0 {
            ACTIVE_POLL_CAP
        } else {
            IDLE_POLL_CAP
        };
        let wait = next_wake.saturating_duration_since(Instant::now()).min(cap);

        match inbox.recv_timeout(wait) {
            Ok(input) => {
                if handle_input(
                    &mut sender,
                    input,
                    &queued_frames,
                    &queued_audio,
                    &active_viewers,
                    &mut on_event,
                ) {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Applies one input to `sender`; returns `true` when the session should stop.
fn handle_input<S: ScreenSender>(
    sender: &mut S,
    input: SessionInput,
    queued_frames: &AtomicUsize,
    queued_audio: &AtomicUsize,
    active_viewers: &AtomicUsize,
    on_event: &mut impl FnMut(SignalEvent),
) -> bool {
    match input {
        SessionInput::AddViewer(peer_id) => {
            if let Err(err) = sender.add_viewer(peer_id, Instant::now()) {
                eprintln!("cpx-rtc: não deu para adicionar viewer {peer_id}: {err}");
                on_event(SignalEvent::Disconnected { peer_id });
            }
            active_viewers.store(sender.viewer_count(), Ordering::Relaxed);
            false
        }
        SessionInput::RemoveViewer(peer_id) => {
            sender.remove_viewer(peer_id);
            active_viewers.store(sender.viewer_count(), Ordering::Relaxed);
            false
        }
        SessionInput::AcceptAnswer { peer_id, sdp } => {
            if let Err(err) = sender.accept_answer(peer_id, &sdp) {
                eprintln!("cpx-rtc: resposta inválida de {peer_id}: {err}");
                sender.remove_viewer(peer_id);
                on_event(SignalEvent::Disconnected { peer_id });
            }
            active_viewers.store(sender.viewer_count(), Ordering::Relaxed);
            false
        }
        SessionInput::AddCandidate { peer_id, candidate } => {
            sender.add_remote_candidate(peer_id, &candidate);
            false
        }
        SessionInput::SetBitrateBounds {
            min_bitrate,
            max_bitrate,
        } => {
            sender.set_bitrate_bounds(min_bitrate, max_bitrate);
            false
        }
        SessionInput::Frame(frame) => {
            queued_frames.fetch_sub(1, Ordering::Relaxed);
            sender.push_frame(&frame);
            false
        }
        SessionInput::Audio(packet) => {
            queued_audio.fetch_sub(1, Ordering::Relaxed);
            sender.push_audio(&packet);
            false
        }
        SessionInput::Stop => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
    use std::sync::mpsc::channel;
    use str0m::change::SdpOffer;
    use str0m::crypto;
    use str0m::media::MediaKind;
    use str0m::net::{Protocol, Receive};
    use str0m::{Candidate, Event, Input, Output, Rtc};

    #[test]
    fn delivers_frames_and_events_over_session_thread() {
        let (ev_tx, ev_rx) = channel();
        let session = ShareSession::start(
            ShareConfig {
                stun_servers: Vec::new(),
                host_ip: Some(Ipv4Addr::LOCALHOST),
                ..ShareConfig::default()
            },
            move |ev| {
                let _ = ev_tx.send(ev);
            },
        )
        .expect("start session");
        let pusher = session.frame_pusher();

        // Nobody is watching yet: frames are dropped without queueing.
        assert!(!pusher.push(sample_frame(false, 0)));

        session.add_viewer(42);
        let offer_sdp = wait_for(&ev_rx, Duration::from_secs(2), |ev| match ev {
            SignalEvent::Offer { peer_id: 42, sdp } => Some(sdp),
            _ => None,
        })
        .expect("offer emitted");

        // Receiver str0m peer simulating a browser viewer.
        let now = Instant::now();
        let crypto = Arc::new(crypto::from_feature_flags());
        let recv_sock =
            UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
        recv_sock.set_nonblocking(true).unwrap();
        let recv_addr = recv_sock.local_addr().unwrap();
        let mut recv_rtc = Rtc::builder().set_crypto_provider(crypto).build(now);
        recv_rtc.add_local_candidate(Candidate::host(recv_addr, Protocol::Udp).unwrap());
        drain_recv(&mut recv_rtc, &recv_sock, &mut false, &mut Vec::new());

        let offer = SdpOffer::from_sdp_string(&offer_sdp).unwrap();
        let answer = recv_rtc.sdp_api().accept_offer(offer).unwrap();
        drain_recv(&mut recv_rtc, &recv_sock, &mut false, &mut Vec::new());
        session.accept_answer(42, answer.to_sdp_string());

        let mut sender_connected = false;
        let mut saw_keyframe_req = false;
        let mut recv_connected = false;
        let mut received = Vec::new();
        let mut buf = [0u8; 2048];
        let mut pushed = false;
        let deadline = Instant::now() + Duration::from_secs(5);

        while Instant::now() < deadline && received.is_empty() {
            while let Ok(ev) = ev_rx.try_recv() {
                match ev {
                    SignalEvent::Connected { peer_id: 42 } => sender_connected = true,
                    SignalEvent::RequestKeyframe => saw_keyframe_req = true,
                    _ => {}
                }
            }
            let t = Instant::now();
            while let Ok((n, src)) = recv_sock.recv_from(&mut buf) {
                if let Ok(r) = Receive::new(Protocol::Udp, src, recv_addr, &buf[..n]) {
                    let _ = recv_rtc.handle_input(Input::Receive(t, r));
                    drain_recv(
                        &mut recv_rtc,
                        &recv_sock,
                        &mut recv_connected,
                        &mut received,
                    );
                }
            }
            let _ = recv_rtc.handle_input(Input::Timeout(t));
            drain_recv(
                &mut recv_rtc,
                &recv_sock,
                &mut recv_connected,
                &mut received,
            );

            if sender_connected && recv_connected && !pushed {
                assert!(pusher.push(sample_frame(true, 3000)));
                pushed = true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        assert!(sender_connected, "session should emit Connected");
        assert!(saw_keyframe_req, "session should request initial keyframe");
        assert!(!received.is_empty(), "receiver should get the H.264 IDR");
        assert!(received[0].1.contains(&0x65));

        session.remove_viewer(42);
        session.stop();
    }

    #[test]
    fn updates_bitrate_bounds_and_emits_new_target() {
        let (ev_tx, ev_rx) = channel();
        let session = ShareSession::start(
            ShareConfig {
                initial_bitrate: 2_500_000,
                min_bitrate: 400_000,
                max_bitrate: 4_000_000,
                stun_servers: Vec::new(),
                host_ip: Some(Ipv4Addr::LOCALHOST),
                ..ShareConfig::default()
            },
            move |ev| {
                let _ = ev_tx.send(ev);
            },
        )
        .expect("start session");

        // Clamping max below current initial bitrate triggers TargetBitrate immediately.
        session.set_bitrate_bounds(400_000, 1_500_000);
        let target = wait_for(&ev_rx, Duration::from_secs(2), |ev| match ev {
            SignalEvent::TargetBitrate(bps) => Some(bps),
            _ => None,
        });
        assert_eq!(target, Some(1_500_000));
        session.stop();
    }

    #[test]
    fn frame_pusher_drops_excess_p_frames_but_always_keeps_keyframes() {
        let (tx, _rx) = channel();
        let pusher = FramePusher {
            tx,
            queued_frames: Arc::new(AtomicUsize::new(0)),
            active_viewers: Arc::new(AtomicUsize::new(1)),
        };

        assert!(pusher.push(sample_frame(false, 0)));
        assert!(pusher.push(sample_frame(false, 3000)));
        // Queue reached MAX_QUEUED_FRAMES: another P-frame is dropped.
        assert!(!pusher.push(sample_frame(false, 6000)));
        // Keyframes still bypass the P-frame cap.
        assert!(pusher.push(sample_frame(true, 9000)));
    }

    fn sample_frame(keyframe: bool, rtp_time_90khz: u64) -> Frame {
        let data: Arc<[u8]> = if keyframe {
            Arc::from(
                [
                    0, 0, 0, 1, 0x67, 0x42, 0xE0, 0x1F, 0xDA, 0x05, 0x07, 0xE4, // SPS
                    0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80, // PPS
                    0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00, 0x11, 0x22, 0x33, 0x44, // IDR
                ]
                .as_slice(),
            )
        } else {
            Arc::from([0, 0, 0, 1, 0x41, 0x9A, 0x02].as_slice())
        };
        Frame {
            data,
            keyframe,
            captured: Instant::now(),
            rtp_time_90khz,
        }
    }

    fn wait_for<T>(
        rx: &mpsc::Receiver<SignalEvent>,
        timeout: Duration,
        mut pick: impl FnMut(SignalEvent) -> Option<T>,
    ) -> Option<T> {
        let deadline = Instant::now() + timeout;
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(rem) {
                Ok(ev) => {
                    if let Some(found) = pick(ev) {
                        return Some(found);
                    }
                }
                Err(_) => return None,
            }
        }
        None
    }

    fn drain_recv(
        rtc: &mut Rtc,
        sock: &UdpSocket,
        connected: &mut bool,
        media: &mut Vec<(MediaKind, Vec<u8>)>,
    ) {
        loop {
            match rtc.poll_output() {
                Ok(Output::Transmit(t)) => {
                    let _ = sock.send_to(&t.contents, t.destination);
                }
                Ok(Output::Timeout(_)) => return,
                Ok(Output::Event(Event::Connected)) => *connected = true,
                Ok(Output::Event(Event::MediaData(d))) => {
                    media.push((MediaKind::Video, d.data.to_vec()));
                }
                Ok(Output::Event(_)) => {}
                Err(_) => return,
            }
        }
    }
}
