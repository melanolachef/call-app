//! Lightweight pure-Rust voice preprocessing (80 Hz high-pass filter,
//! adaptive noise gate, and automatic gain limiter) for low-CPU gaming calls.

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
    // 1st-order high-pass filter (~80 Hz) removes desk rumble and DC offset.
    hp_alpha: f32,
    hp_prev_in: f32,
    hp_prev_out: f32,
    // Smooth gate envelope + adaptive noise floor tracker.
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

    /// Processes a 20 ms mono frame in-place.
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

        let rms = crate::mixer::frame_rms(samples);
        let (ratio, floor_atten) = match self.mode {
            NoiseMode::Light => (2.4, 0.08),
            NoiseMode::Strong => (3.8, 0.02),
            NoiseMode::Off => (1.0, 1.0),
        };

        // Track stationary background noise (fans, hum) slowly upwards, fast downwards.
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

        // Gentle AGC toward ~ -18 dBFS (~0.125 RMS) only when speaking.
        if target_gate > 0.5 && rms > 0.01 {
            let desired = (0.125 / rms).clamp(0.5, 3.0);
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
