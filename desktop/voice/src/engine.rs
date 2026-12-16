//! Threaded full-duplex voice engine tying capture, RNNoise, Opus encoding,
//! per-peer jitter buffers, Opus decoding with PLC, mixing and playback.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::codec::{OpusStereoDecoder, OpusVoiceDecoder, OpusVoiceEncoder};
use crate::io::{open_input_device, open_output_device};
use crate::jitter::{JitterBuffer, PlayoutAction, FRAME_RTP_TICKS, FRAME_SAMPLES};
use crate::mixer::{frame_rms, AudioMixer, SoundpadMixer, Vad};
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
    InboundScreenOpus {
        rtp_ts: u64,
        opus: Vec<u8>,
        arrived: Instant,
    },
    ClearScreenAudio,
    RemovePeer(u64),
    SetPeerGain {
        peer_id: u64,
        gain: f32,
    },
    SetMasterVolume(f32),
    SetScreenVolume(f32),
    SetDeafened(bool),
    PlaySound(Vec<f32>, f32),
    StopSound,
    Stop,
}

enum CaptureCmd {
    SetMuted(bool),
    SetPttEnabled(bool),
    SetPttPressed(bool),
    SetNoiseMode(NoiseMode),
    PlaySound(Vec<f32>, f32),
    StopSound,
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
    input_level_pct: Arc<AtomicU8>,
    cap_thread: Option<JoinHandle<()>>,
    play_thread: Option<JoinHandle<()>>,
}

impl VoiceEngine {
    pub fn start(
        noise_mode: NoiseMode,
        master_volume: f32,
        on_event: impl Fn(VoiceEvent) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        Self::start_with_devices(noise_mode, master_volume, None, None, on_event)
    }

    pub fn start_with_devices(
        noise_mode: NoiseMode,
        master_volume: f32,
        input_device: Option<&str>,
        output_device: Option<&str>,
        on_event: impl Fn(VoiceEvent) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let on_event = Arc::new(on_event);
        let running = Arc::new(AtomicBool::new(true));
        let input_level_pct = Arc::new(AtomicU8::new(0));
        let (cap_tx, cap_rx) = mpsc::channel();
        let (play_tx, play_rx) = mpsc::channel();
        let in_dev = input_device.map(str::to_owned);
        let out_dev = output_device.map(str::to_owned);

        let cap_thread = {
            let cb = on_event.clone();
            let flag = running.clone();
            let lvl = input_level_pct.clone();
            std::thread::Builder::new()
                .name("cpx-voice-in".to_owned())
                .spawn(move || run_capture(noise_mode, in_dev, cap_rx, flag, lvl, cb))
                .map_err(|e| format!("thread de captura de voz: {e}"))?
        };
        let play_thread = {
            let cb = on_event;
            let flag = running.clone();
            std::thread::Builder::new()
                .name("cpx-voice-out".to_owned())
                .spawn(move || run_playback(master_volume, out_dev, play_rx, flag, cb))
                .map_err(|e| format!("thread de saída de voz: {e}"))?
        };

        Ok(Self {
            cap_tx,
            play_tx,
            running,
            input_level_pct,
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

    pub fn push_screen_audio_opus(&self, rtp_ts: u64, opus: Vec<u8>) {
        let _ = self.play_tx.send(PlaybackCmd::InboundScreenOpus {
            rtp_ts,
            opus,
            arrived: Instant::now(),
        });
    }

    pub fn clear_screen_audio(&self) {
        let _ = self.play_tx.send(PlaybackCmd::ClearScreenAudio);
    }

    pub fn set_screen_volume(&self, vol: f32) {
        let _ = self.play_tx.send(PlaybackCmd::SetScreenVolume(vol));
    }

    /// Plays a short local UI feedback cue (e.g. join/mute/wake) without
    /// injecting it into the outgoing microphone stream.
    pub fn play_local_cue(&self, samples: Vec<f32>, gain: f32) {
        let _ = self.play_tx.send(PlaybackCmd::PlaySound(samples, gain));
    }

    pub fn remove_peer(&self, peer_id: u64) {
        let _ = self.play_tx.send(PlaybackCmd::RemovePeer(peer_id));
    }

    pub fn set_muted(&self, muted: bool) {
        let _ = self.cap_tx.send(CaptureCmd::SetMuted(muted));
    }

    pub fn set_ptt_enabled(&self, enabled: bool) {
        let _ = self.cap_tx.send(CaptureCmd::SetPttEnabled(enabled));
    }

    pub fn set_ptt_pressed(&self, pressed: bool) {
        let _ = self.cap_tx.send(CaptureCmd::SetPttPressed(pressed));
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

    /// Stops any soundpad clip currently playing in voice and local monitor.
    pub fn stop_soundpad(&self) {
        let _ = self.cap_tx.send(CaptureCmd::StopSound);
        let _ = self.play_tx.send(PlaybackCmd::StopSound);
    }

    /// Live microphone RMS level (0..=100) for the Settings VU meter.
    pub fn input_level_pct(&self) -> u8 {
        self.input_level_pct.load(Ordering::Relaxed)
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
    input_device: Option<String>,
    rx: Receiver<CaptureCmd>,
    running: Arc<AtomicBool>,
    input_level_pct: Arc<AtomicU8>,
    on_event: Arc<dyn Fn(VoiceEvent) + Send + Sync>,
) {
    let Ok(mut input) = open_input_device(input_device.as_deref()) else {
        return;
    };
    let Ok(mut encoder) = OpusVoiceEncoder::new() else {
        return;
    };
    let mut processor = VoiceProcessor::new(noise_mode);
    let mut soundpad = SoundpadMixer::default();
    let mut vad = Vad::default();
    let mut muted = false;
    let mut ptt_enabled = false;
    let mut ptt_pressed = false;
    let mut gate_gain = 1.0f32;
    let mut last_speaking = false;
    let mut rtp_ts = 0u64;
    let mut pcm = [0.0f32; FRAME_SAMPLES];
    let mut sp_buf = [0.0f32; FRAME_SAMPLES];

    while running.load(Ordering::Relaxed) {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                CaptureCmd::SetMuted(m) => muted = m,
                CaptureCmd::SetPttEnabled(e) => ptt_enabled = e,
                CaptureCmd::SetPttPressed(p) => ptt_pressed = p,
                CaptureCmd::SetNoiseMode(mode) => processor.set_mode(mode),
                CaptureCmd::PlaySound(s, g) => soundpad.play(s, g),
                CaptureCmd::StopSound => soundpad.stop_all(),
                CaptureCmd::Stop => return,
            }
        }
        if !input.read_frame(&mut pcm) {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }

        let open = !muted && (!ptt_enabled || ptt_pressed);
        let was_open = gate_gain > 0.001;
        if open || was_open {
            processor.process(&mut pcm);
            gate_gain = apply_gate_ramp(&mut pcm, gate_gain, open);
        } else {
            pcm.fill(0.0);
        }

        // Report perceptual mic level (0..=100) before injecting soundpad.
        let rms = if open { frame_rms(&pcm) } else { 0.0 };
        let pct = ((rms * 6.5).sqrt().clamp(0.0, 1.0) * 100.0).round() as u8;
        let prev = input_level_pct.load(Ordering::Relaxed);
        let smoothed = if pct >= prev {
            pct
        } else {
            prev.saturating_sub(6).max(pct)
        };
        input_level_pct.store(smoothed, Ordering::Relaxed);

        // Inject soundpad post-noise-suppression so music/SFX aren't filtered out.
        let sp_active = soundpad.is_playing();
        if sp_active {
            soundpad.next_frame(&mut sp_buf);
            for (dst, &src) in pcm.iter_mut().zip(sp_buf.iter()) {
                *dst = (*dst + src).clamp(-0.98, 0.98);
            }
        }

        let speaking = open && vad.update(&pcm);
        if speaking != last_speaking {
            last_speaking = speaking;
            on_event(VoiceEvent::LocalSpeaking(speaking));
        }

        if open || was_open || sp_active {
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

/// Applies a smooth 5 ms (240-sample at 48 kHz) linear gain ramp when opening
/// or closing the mute/PTT gate so transitions never click.
fn apply_gate_ramp(pcm: &mut [f32], current_gain: f32, open: bool) -> f32 {
    const RAMP_SAMPLES: f32 = 240.0; // 5 ms at 48 kHz
    let target = if open { 1.0 } else { 0.0 };
    let mut g = current_gain;
    let step = 1.0 / RAMP_SAMPLES;
    for sample in pcm.iter_mut() {
        if g < target {
            g = (g + step).min(target);
        } else if g > target {
            g = (g - step).max(target);
        }
        *sample *= g;
    }
    g
}

fn run_playback(
    master_volume: f32,
    output_device: Option<String>,
    rx: Receiver<PlaybackCmd>,
    running: Arc<AtomicBool>,
    on_event: Arc<dyn Fn(VoiceEvent) + Send + Sync>,
) {
    let Ok(mut output) = open_output_device(output_device.as_deref()) else {
        return;
    };
    let mut mixer = AudioMixer::new();
    mixer.set_master_volume(master_volume);
    let mut soundpad = SoundpadMixer::default();
    let mut peers: BTreeMap<u64, PeerDecoder> = BTreeMap::new();
    let mut screen_jitter = JitterBuffer::new();
    let mut screen_decoder = OpusStereoDecoder::new().ok();
    let mut screen_pcm = [0.0f32; FRAME_SAMPLES * 2];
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
                PlaybackCmd::InboundScreenOpus {
                    rtp_ts,
                    opus,
                    arrived,
                } => {
                    screen_jitter.push(rtp_ts, opus, arrived);
                }
                PlaybackCmd::ClearScreenAudio => {
                    screen_jitter = JitterBuffer::new();
                }
                PlaybackCmd::RemovePeer(id) => {
                    peers.remove(&id);
                    mixer.remove_peer(id);
                }
                PlaybackCmd::SetPeerGain { peer_id, gain } => mixer.set_peer_gain(peer_id, gain),
                PlaybackCmd::SetMasterVolume(v) => mixer.set_master_volume(v),
                PlaybackCmd::SetScreenVolume(v) => mixer.set_screen_volume(v),
                PlaybackCmd::SetDeafened(d) => mixer.set_deafened(d),
                PlaybackCmd::PlaySound(s, g) => soundpad.play(s, g),
                PlaybackCmd::StopSound => soundpad.stop_all(),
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

        let screen_slice = match (screen_decoder.as_mut(), screen_jitter.pop()) {
            (Some(dec), PlayoutAction::Packet(pkt)) => {
                if dec.decode(&pkt, &mut screen_pcm).is_ok() {
                    Some(screen_pcm.as_slice())
                } else {
                    None
                }
            }
            _ => None,
        };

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
        mixer.mix(&slices, screen_slice, sp, &mut stereo_out);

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

/// Generates a short, smooth-envelope 48 kHz mono sine tone for local UI cues
/// (join voice, mute/unmute, wake alert) with zero external audio assets.
pub fn synth_tone(freq_hz: f32, duration_ms: u32, amp: f32) -> Vec<f32> {
    let total = ((crate::jitter::SAMPLE_RATE as u64 * duration_ms as u64) / 1000) as usize;
    if total == 0 {
        return Vec::new();
    }
    let sr = crate::jitter::SAMPLE_RATE as f32;
    (0..total)
        .map(|i| {
            let phase = 2.0 * std::f32::consts::PI * freq_hz * (i as f32) / sr;
            let env = (std::f32::consts::PI * (i as f32) / (total as f32)).sin();
            phase.sin() * env * amp.clamp(0.0, 0.5)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_ramp_fades_smoothly_without_hard_steps() {
        let mut frame = [1.0f32; FRAME_SAMPLES];
        let g = apply_gate_ramp(&mut frame, 0.0, true);
        assert!((g - 1.0).abs() < 1e-5);
        assert!(frame[0] < 0.01);
        assert!((frame[240] - 1.0).abs() < 1e-4);

        let mut closing = [1.0f32; FRAME_SAMPLES];
        let g2 = apply_gate_ramp(&mut closing, 1.0, false);
        assert!(g2.abs() < 1e-5);
        assert!(closing[0] > 0.99);
        assert!(closing[240].abs() < 1e-4);
    }
}
