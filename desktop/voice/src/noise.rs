//! Pure-Rust voice preprocessing: 80 Hz high-pass filter, neural noise
//! suppression via `nnnoiseless` (RNNoise in pure Rust, 48 kHz), adaptive
//! gate for Strong mode, and gentle automatic gain control.

use nnnoiseless::DenoiseState;

use crate::jitter::SAMPLE_RATE;

/// Noise suppression mode matching the room settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoiseMode {
    Off,
    Light,
    Strong,
}

/// Stateful voice preprocessor running in-place on 48 kHz mono float32 frames.
pub struct VoiceProcessor {
    mode: NoiseMode,
    rnnoise: Box<DenoiseState<'static>>,
    // 1st-order high-pass filter (~80 Hz) removes desk rumble and DC offset.
    hp_alpha: f32,
    hp_prev_in: f32,
    hp_prev_out: f32,
    // Smooth gate envelope + adaptive noise floor tracker (Strong mode).
    noise_floor: f32,
    gate_gain: f32,
    // Gentle AGC gain.
    agc_gain: f32,
}

impl Default for VoiceProcessor {
    fn default() -> Self {
        Self::new(NoiseMode::Light)
    }
}

impl VoiceProcessor {
    pub fn new(mode: NoiseMode) -> Self {
        let rc = 1.0 / (2.0 * std::f32::consts::PI * 80.0);
        let dt = 1.0 / SAMPLE_RATE as f32;
        Self {
            mode,
            rnnoise: DenoiseState::new(),
            hp_alpha: rc / (rc + dt),
            hp_prev_in: 0.0,
            hp_prev_out: 0.0,
            noise_floor: 0.002,
            gate_gain: 1.0,
            agc_gain: 1.0,
        }
    }

    pub fn set_mode(&mut self, mode: NoiseMode) {
        self.mode = mode;
    }

    /// Processes a 20 ms mono frame (960 samples = 2 × 480 RNNoise frames) in-place.
    pub fn process(&mut self, samples: &mut [f32]) {
        // 1. Always strip DC offset and sub-80 Hz rumble.
        for s in samples.iter_mut() {
            let y = self.hp_alpha * (self.hp_prev_out + *s - self.hp_prev_in);
            self.hp_prev_in = *s;
            self.hp_prev_out = y;
            *s = y;
        }

        if self.mode == NoiseMode::Off {
            return;
        }

        // 2. Run pure-Rust RNNoise in 480-sample (10 ms) chunks.
        //    RNNoise operates on 16-bit PCM scale [-32768, 32767].
        let mut chunk_in = [0.0f32; DenoiseState::FRAME_SIZE];
        let mut chunk_out = [0.0f32; DenoiseState::FRAME_SIZE];
        for chunk in samples.as_chunks_mut::<{ DenoiseState::FRAME_SIZE }>().0 {
            for (dst, &src) in chunk_in.iter_mut().zip(chunk.iter()) {
                *dst = src * 32767.0;
            }
            let _vad_prob = self.rnnoise.process_frame(&mut chunk_out, &chunk_in);
            for (dst, &src) in chunk.iter_mut().zip(chunk_out.iter()) {
                *dst = (src / 32767.0).clamp(-0.98, 0.98);
            }
        }

        if self.mode == NoiseMode::Light {
            return;
        }

        // 3. Strong mode adds an adaptive gate + gentle AGC on top of RNNoise.
        let rms = crate::mixer::frame_rms(samples);
        let ratio = 3.5;
        let floor_atten = 0.02;

        if rms < self.noise_floor {
            self.noise_floor = self.noise_floor * 0.9 + rms * 0.1;
        } else if rms < self.noise_floor * ratio {
            self.noise_floor = self.noise_floor * 0.995 + rms * 0.005;
        }
        self.noise_floor = self.noise_floor.clamp(0.0005, 0.04);

        let target_gate = if rms > self.noise_floor * ratio {
            1.0
        } else {
            floor_atten
        };

        if target_gate > 0.5 && rms > 0.01 {
            let desired = (0.125 / rms).clamp(0.5, 2.5);
            self.agc_gain = self.agc_gain * 0.92 + desired * 0.08;
        }

        let attack = 0.08f32;
        let release = 0.004f32;
        for s in samples.iter_mut() {
            let coeff = if target_gate > self.gate_gain {
                attack
            } else {
                release
            };
            self.gate_gain += (target_gate - self.gate_gain) * coeff;
            *s = (*s * self.gate_gain * self.agc_gain).clamp(-0.98, 0.98);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jitter::FRAME_SAMPLES;

    #[test]
    fn attenuates_constant_hum_and_passes_speech() {
        let mut proc = VoiceProcessor::new(NoiseMode::Strong);
        // Feed quiet background noise so the gate closes.
        for _ in 0..20 {
            let mut hum = vec![0.001f32; FRAME_SAMPLES];
            proc.process(&mut hum);
        }
        let mut hum = vec![0.001f32; FRAME_SAMPLES];
        proc.process(&mut hum);
        assert!(crate::mixer::frame_rms(&hum) < 0.0005);

        // Loud 440 Hz tone opens the gate cleanly.
        let mut tone: Vec<f32> = (0..FRAME_SAMPLES)
            .map(|i| {
                (2.0 * std::f32::consts::PI * 440.0 * i as f32 / SAMPLE_RATE as f32).sin() * 0.2
            })
            .collect();
        proc.process(&mut tone);
        assert!(crate::mixer::frame_rms(&tone) > 0.05);
    }
}
