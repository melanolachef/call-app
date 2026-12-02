//! Threaded full-duplex voice engine tying capture, RNNoise, Opus encoding,
//! per-peer jitter buffers, Opus decoding with PLC, mixing and playback.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::codec::{OpusVoiceDecoder, OpusVoiceEncoder};
use crate::io::{open_default_input, open_default_output};
use crate::jitter::{JitterBuffer, PlayoutAction, FRAME_RTP_TICKS, FRAME_SAMPLES};
use crate::mixer::{AudioMixer, SoundpadMixer, Vad};
use crate::noise::{NoiseMode, VoiceProcessor};

/// Events emitted by [`VoiceEngine`] to the WebRTC mesh and UI.
#[derive(Clone, Debug)]
pub enum VoiceEvent {
    /// Encoded 20 ms Opus microphone packet ready to send to peers in voice.
    OutboundOpus {
        opus: Arc<[u8]>,
        rtp_time_48khz: u64,
    },
    /// Local speaking status changed (for green ring / overlay).
    LocalSpeaking(bool),
    /// Remote peer speaking status changed.
    PeerSpeaking { peer_id: u64, speaking: bool },
}

enum PlaybackCmd {
    InboundOpus {
        peer_id: u64,
        rtp_ts: u64,
        opus: Vec<u8>,
        arrived: Instant,
    },
    RemovePeer(u64),
    SetPeerGain {
        peer_id: u64,
        gain: f32,
    },
    SetMasterVolume(f32),
    SetDeafened(bool),
    PlaySound(Vec<f32>, f32),
    Stop,
}

enum CaptureCmd {
    SetMuted(bool),
    SetNoiseMode(NoiseMode),
    PlaySound(Vec<f32>, f32),
    Stop,
}

struct PeerDecoder {
    jitter: JitterBuffer,
    decoder: OpusVoiceDecoder,
    pcm: [f32; FRAME_SAMPLES],
    last_speaking: bool,
}

/// Running full-duplex native voice session. Dropping it stops capture and playback.
pub struct VoiceEngine {
    cap_tx: Sender<CaptureCmd>,
    play_tx: Sender<PlaybackCmd>,
    running: Arc<AtomicBool>,
    cap_thread: Option<JoinHandle<()>>,
    play_thread: Option<JoinHandle<()>>,
}

impl VoiceEngine {
    pub fn start(
        noise_mode: NoiseMode,
        master_volume: f32,
        on_event: impl Fn(VoiceEvent) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let on_event = Arc::new(on_event);
        let running = Arc::new(AtomicBool::new(true));
        let (cap_tx, cap_rx) = mpsc::channel();
        let (play_tx, play_rx) = mpsc::channel();

        let cap_thread = {
            let cb = on_event.clone();
            let flag = running.clone();
            std::thread::Builder::new()
                .name("cpx-voice-in".to_owned())
                .spawn(move || run_capture(noise_mode, cap_rx, flag, cb))
                .map_err(|e| format!("thread de captura de voz: {e}"))?
        };
        let play_thread = {
            let cb = on_event;
            let flag = running.clone();
            std::thread::Builder::new()
                .name("cpx-voice-out".to_owned())
                .spawn(move || run_playback(master_volume, play_rx, flag, cb))
                .map_err(|e| format!("thread de saída de voz: {e}"))?
        };

        Ok(Self {
            cap_tx,
            play_tx,
            running,
            cap_thread: Some(cap_thread),
            play_thread: Some(play_thread),
        })
    }

    pub fn push_remote_opus(&self, peer_id: u64, rtp_ts: u64, opus: Vec<u8>) {
        let _ = self.play_tx.send(PlaybackCmd::InboundOpus {
            peer_id,
            rtp_ts,
            opus,
            arrived: Instant::now(),
        });
    }

    pub fn remove_peer(&self, peer_id: u64) {
        let _ = self.play_tx.send(PlaybackCmd::RemovePeer(peer_id));
    }

    pub fn set_muted(&self, muted: bool) {
        let _ = self.cap_tx.send(CaptureCmd::SetMuted(muted));
    }

    pub fn set_deafened(&self, deafened: bool) {
        let _ = self.play_tx.send(PlaybackCmd::SetDeafened(deafened));
    }

    pub fn set_noise_mode(&self, mode: NoiseMode) {
        let _ = self.cap_tx.send(CaptureCmd::SetNoiseMode(mode));
    }

    pub fn set_master_volume(&self, vol: f32) {
        let _ = self.play_tx.send(PlaybackCmd::SetMasterVolume(vol));
    }

    pub fn set_peer_gain(&self, peer_id: u64, gain: f32) {
        let _ = self
            .play_tx
            .send(PlaybackCmd::SetPeerGain { peer_id, gain });
    }

    pub fn play_soundpad(&self, samples: Vec<f32>, gain: f32) {
        let _ = self
            .cap_tx
            .send(CaptureCmd::PlaySound(samples.clone(), gain));
        let _ = self.play_tx.send(PlaybackCmd::PlaySound(samples, gain));
    }

    pub fn stop(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        let _ = self.cap_tx.send(CaptureCmd::Stop);
        let _ = self.play_tx.send(PlaybackCmd::Stop);
        if let Some(t) = self.cap_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.play_thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for VoiceEngine {
    fn drop(&mut self) {
        self.finish();
    }
}

fn run_capture(
    noise_mode: NoiseMode,
    rx: Receiver<CaptureCmd>,
    running: Arc<AtomicBool>,
    on_event: Arc<dyn Fn(VoiceEvent) + Send + Sync>,
) {
    let Ok(mut input) = open_default_input() else {
        return;
    };
    let Ok(mut encoder) = OpusVoiceEncoder::new() else {
        return;
    };
    let mut processor = VoiceProcessor::new(noise_mode);
    let mut soundpad = SoundpadMixer::default();
    let mut vad = Vad::default();
    let mut muted = false;
    let mut last_speaking = false;
    let mut rtp_ts = 0u64;
    let mut pcm = [0.0f32; FRAME_SAMPLES];
    let mut sp_buf = [0.0f32; FRAME_SAMPLES];

    while running.load(Ordering::Relaxed) {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                CaptureCmd::SetMuted(m) => muted = m,
                CaptureCmd::SetNoiseMode(mode) => processor.set_mode(mode),
                CaptureCmd::PlaySound(s, g) => soundpad.play(s, g),
                CaptureCmd::Stop => return,
            }
        }
        if !input.read_frame(&mut pcm) {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }

        if muted {
            pcm.fill(0.0);
        } else {
            processor.process(&mut pcm);
        }

        // Inject soundpad post-noise-suppression so music/SFX aren't filtered out.
        if soundpad.is_playing() {
            soundpad.next_frame(&mut sp_buf);
            for (dst, &src) in pcm.iter_mut().zip(sp_buf.iter()) {
                *dst = (*dst + src).clamp(-0.98, 0.98);
            }
        }

        let speaking = !muted && vad.update(&pcm);
        if speaking != last_speaking {
            last_speaking = speaking;
            on_event(VoiceEvent::LocalSpeaking(speaking));
        }

        if !muted || soundpad.is_playing() {
            if let Ok(opus) = encoder.encode(&pcm) {
                on_event(VoiceEvent::OutboundOpus {
                    opus: Arc::from(opus),
                    rtp_time_48khz: rtp_ts,
                });
            }
        }
        rtp_ts = rtp_ts.wrapping_add(FRAME_RTP_TICKS);
    }
}

fn run_playback(
    master_volume: f32,
    rx: Receiver<PlaybackCmd>,
    running: Arc<AtomicBool>,
    on_event: Arc<dyn Fn(VoiceEvent) + Send + Sync>,
) {
    let Ok(mut output) = open_default_output() else {
        return;
    };
    let mut mixer = AudioMixer::new();
    mixer.set_master_volume(master_volume);
    let mut soundpad = SoundpadMixer::default();
    let mut peers: BTreeMap<u64, PeerDecoder> = BTreeMap::new();
    let mut stereo_out = [0.0f32; FRAME_SAMPLES * 2];
    let mut sp_buf = [0.0f32; FRAME_SAMPLES];
    let mut next_tick = Instant::now();

    while running.load(Ordering::Relaxed) {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                PlaybackCmd::InboundOpus {
                    peer_id,
                    rtp_ts,
                    opus,
                    arrived,
                } => {
                    let entry = peers.entry(peer_id).or_insert_with(|| PeerDecoder {
                        jitter: JitterBuffer::new(),
                        decoder: OpusVoiceDecoder::new().expect("opus decoder"),
                        pcm: [0.0; FRAME_SAMPLES],
                        last_speaking: false,
                    });
                    entry.jitter.push(rtp_ts, opus, arrived);
                }
                PlaybackCmd::RemovePeer(id) => {
                    peers.remove(&id);
                    mixer.remove_peer(id);
                }
                PlaybackCmd::SetPeerGain { peer_id, gain } => mixer.set_peer_gain(peer_id, gain),
                PlaybackCmd::SetMasterVolume(v) => mixer.set_master_volume(v),
                PlaybackCmd::SetDeafened(d) => mixer.set_deafened(d),
                PlaybackCmd::PlaySound(s, g) => soundpad.play(s, g),
                PlaybackCmd::Stop => return,
            }
        }

        let mut active_ids = Vec::with_capacity(peers.len());
        for (&id, pd) in &mut peers {
            match pd.jitter.pop() {
                PlayoutAction::Packet(pkt) => {
                    if pd.decoder.decode(&pkt, &mut pd.pcm).is_err() {
                        pd.pcm.fill(0.0);
                    }
                    active_ids.push(id);
                }
                PlayoutAction::Plc => {
                    if pd.decoder.decode_plc(&mut pd.pcm).is_err() {
                        pd.pcm.fill(0.0);
                    }
                    active_ids.push(id);
                }
                PlayoutAction::Silence => {
                    pd.pcm.fill(0.0);
                }
            }
        }

        let slices: Vec<(u64, &[f32])> = active_ids
            .iter()
            .filter_map(|id| peers.get(id).map(|pd| (*id, pd.pcm.as_slice())))
            .collect();
        let sp = if soundpad.is_playing() {
            soundpad.next_frame(&mut sp_buf);
            Some(sp_buf.as_slice())
        } else {
            None
        };
        mixer.mix(&slices, None, sp, &mut stereo_out);

        for (&id, pd) in &mut peers {
            let speaking = active_ids.contains(&id) && mixer.is_peer_speaking(id);
            if speaking != pd.last_speaking {
                pd.last_speaking = speaking;
                on_event(VoiceEvent::PeerSpeaking {
                    peer_id: id,
                    speaking,
                });
            }
        }

        let _ = output.write_frame(&stereo_out);

        next_tick += Duration::from_millis(20);
        let now = Instant::now();
        if next_tick > now {
            std::thread::sleep(next_tick - now);
        } else if now.duration_since(next_tick) > Duration::from_millis(100) {
            next_tick = now;
        }
    }
}
