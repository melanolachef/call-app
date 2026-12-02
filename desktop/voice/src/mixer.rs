//! Multi-peer voice mixer, speaking detection (VAD) and soundpad injection.
//!
//! Operates on 20 ms (`FRAME_SAMPLES = 960`) float32 48 kHz frames. Applies
//! per-peer volume (`0.0..=2.0`), master volume, deafen mute, and soft-clipping
//! so overlapping loud speakers never harshly distort.

use std::collections::{BTreeMap, VecDeque};

use crate::jitter::FRAME_SAMPLES;

/// RMS threshold (~ -42 dBFS) above which a frame counts as active speech.
const SPEAKING_RMS_THRESHOLD: f32 = 0.008;
/// Hangover in 20 ms frames (~240 ms) so the green ring stays steady between syllables.
const SPEAKING_HANGOVER_FRAMES: u8 = 12;

/// Per-speaker voice activity detector with hangover.
#[derive(Clone, Debug, Default)]
pub struct Vad {
    hangover: u8,
    speaking: bool,
}

impl Vad {
    pub fn update(&mut self, samples: &[f32]) -> bool {
        let rms = frame_rms(samples);
        if rms >= SPEAKING_RMS_THRESHOLD {
            self.hangover = SPEAKING_HANGOVER_FRAMES;
            self.speaking = true;
        } else if self.hangover > 0 {
            self.hangover -= 1;
            self.speaking = true;
        } else {
            self.speaking = false;
        }
        self.speaking
    }

    pub fn is_speaking(&self) -> bool {
        self.speaking
    }
}

pub fn frame_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|&s| s * s).sum();
    (sum_sq / samples.len() as f32).sqrt()
}

/// Active soundpad playback cursor (mono 48 kHz float32 samples).
#[derive(Clone, Debug)]
struct PlayingSound {
    samples: Vec<f32>,
    offset: usize,
    gain: f32,
}

/// Mixes soundpad clips into both outgoing mic audio (post-NS) and local output.
#[derive(Default)]
pub struct SoundpadMixer {
    playing: VecDeque<PlayingSound>,
}

impl SoundpadMixer {
    /// Queues a decoded 48 kHz mono clip to play (up to 4 simultaneous clips).
    pub fn play(&mut self, samples: Vec<f32>, gain: f32) {
        if samples.is_empty() {
            return;
        }
        if self.playing.len() >= 4 {
            self.playing.pop_front();
        }
        self.playing.push_back(PlayingSound {
            samples,
            offset: 0,
            gain: gain.clamp(0.0, 2.0),
        });
    }

    pub fn stop_all(&mut self) {
        self.playing.clear();
    }

    pub fn is_playing(&self) -> bool {
        !self.playing.is_empty()
    }

    /// Fills `out` (960 mono samples) with the mixed soundpad audio for this tick.
    pub fn next_frame(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        self.playing.retain_mut(|clip| {
            let remaining = clip.samples.len().saturating_sub(clip.offset);
            let n = remaining.min(out.len());
            for (dst, &src) in out[..n]
                .iter_mut()
                .zip(&clip.samples[clip.offset..clip.offset + n])
            {
                *dst += src * clip.gain;
            }
            clip.offset += n;
            clip.offset < clip.samples.len()
        });
    }
}

/// Combines remote peer voices, optional screen audio and local soundpad
/// monitoring into a single stereo interleaved 48 kHz output frame.
pub struct AudioMixer {
    peer_gains: BTreeMap<u64, f32>,
    peer_vads: BTreeMap<u64, Vad>,
    master_volume: f32,
    screen_volume: f32,
    deafened: bool,
}

impl Default for AudioMixer {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioMixer {
    pub fn new() -> Self {
        Self {
            peer_gains: BTreeMap::new(),
            peer_vads: BTreeMap::new(),
            master_volume: 1.0,
            screen_volume: 1.0,
            deafened: false,
        }
    }

    pub fn set_peer_gain(&mut self, peer_id: u64, gain: f32) {
        self.peer_gains.insert(peer_id, gain.clamp(0.0, 2.0));
    }

    pub fn remove_peer(&mut self, peer_id: u64) {
        self.peer_gains.remove(&peer_id);
        self.peer_vads.remove(&peer_id);
    }

    pub fn set_master_volume(&mut self, volume: f32) {
        self.master_volume = volume.clamp(0.0, 2.0);
    }

    pub fn set_screen_volume(&mut self, volume: f32) {
        self.screen_volume = volume.clamp(0.0, 2.0);
    }

    pub fn set_deafened(&mut self, deafened: bool) {
        self.deafened = deafened;
    }

    pub fn is_peer_speaking(&self, peer_id: u64) -> bool {
        self.peer_vads.get(&peer_id).is_some_and(Vad::is_speaking)
    }

    /// Mixes mono peer frames, optional stereo screen audio, and mono soundpad
    /// monitor into `out_stereo` (`FRAME_SAMPLES * 2` interleaved L/R samples).
    pub fn mix(
        &mut self,
        peer_frames: &[(u64, &[f32])],
        screen_stereo: Option<&[f32]>,
        soundpad_mono: Option<&[f32]>,
        out_stereo: &mut [f32],
    ) {
        let frames = (out_stereo.len() / 2).min(FRAME_SAMPLES);
        out_stereo[..frames * 2].fill(0.0);

        for &(peer_id, samples) in peer_frames {
            let vad = self.peer_vads.entry(peer_id).or_default();
            vad.update(samples);
            if self.deafened {
                continue;
            }
            let gain = self.peer_gains.get(&peer_id).copied().unwrap_or(1.0) * self.master_volume;
            if gain <= 0.0001 {
                continue;
            }
            let n = samples.len().min(frames);
            for (i, &s) in samples[..n].iter().enumerate() {
                let v = s * gain;
                out_stereo[i * 2] += v;
                out_stereo[i * 2 + 1] += v;
            }
        }

        if !self.deafened {
            if let Some(screen) = screen_stereo {
                let n = screen.len().min(frames * 2);
                for (dst, &src) in out_stereo[..n].iter_mut().zip(&screen[..n]) {
                    *dst += src * self.screen_volume;
                }
            }
            if let Some(sp) = soundpad_mono {
                let n = sp.len().min(frames);
                for (i, &s) in sp[..n].iter().enumerate() {
                    let v = s * self.master_volume;
                    out_stereo[i * 2] += v;
                    out_stereo[i * 2 + 1] += v;
                }
            }
        }

        // Smooth soft-clipper above 0.85 prevents harsh digital clipping.
        for sample in &mut out_stereo[..frames * 2] {
            *sample = soft_clip(*sample);
        }
    }
}

fn soft_clip(x: f32) -> f32 {
    if x.abs() <= 0.85 {
        x
    } else {
        x.signum() * (0.85 + 0.15 * ((x.abs() - 0.85) / 0.15).tanh())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_multiple_peers_with_gain_and_soft_clip() {
        let mut mixer = AudioMixer::new();
        mixer.set_peer_gain(1, 1.5);
        mixer.set_peer_gain(2, 0.5);

        let p1 = vec![0.4f32; FRAME_SAMPLES];
        let p2 = vec![0.4f32; FRAME_SAMPLES];
        let mut out = vec![0.0f32; FRAME_SAMPLES * 2];
        mixer.mix(&[(1, &p1), (2, &p2)], None, None, &mut out);

        assert!(mixer.is_peer_speaking(1));
        assert!(mixer.is_peer_speaking(2));
        // 0.4*1.5 + 0.4*0.5 = 0.80 -> untouched by soft-clipper.
        assert!((out[0] - 0.80).abs() < 1e-5);
        assert!((out[1] - 0.80).abs() < 1e-5);

        // Deafened silences output while still tracking speaking VAD.
        mixer.set_deafened(true);
        mixer.mix(&[(1, &p1)], None, None, &mut out);
        assert_eq!(out[0], 0.0);
        assert!(mixer.is_peer_speaking(1));
    }

    #[test]
    fn soundpad_streams_clips_across_frames() {
        let mut sp = SoundpadMixer::default();
        sp.play(vec![0.5; FRAME_SAMPLES + 10], 1.0);
        assert!(sp.is_playing());
        let mut frame = vec![0.0; FRAME_SAMPLES];
        sp.next_frame(&mut frame);
        assert!((frame[0] - 0.5).abs() < 1e-5);
        assert!(sp.is_playing());
        sp.next_frame(&mut frame);
        assert!((frame[9] - 0.5).abs() < 1e-5);
        assert_eq!(frame[10], 0.0);
        assert!(!sp.is_playing());
    }
}
