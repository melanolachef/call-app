//! `cpx-voice`: native Rust voice processing engine for CPX Call.
//!
//! Provides an adaptive per-peer jitter buffer ([`JitterBuffer`]), multi-peer
//! mixer with speaking VAD and soundpad ([`AudioMixer`], [`SoundpadMixer`]),
//! voice preprocessing ([`VoiceProcessor`]), and cross-platform 48 kHz audio
//! I/O ([`open_default_input`], [`open_default_output`]).

pub mod io;
pub mod jitter;
pub mod mixer;
pub mod noise;

pub use io::{open_default_input, open_default_output, AudioInput, AudioOutput, NullAudio};
pub use jitter::{JitterBuffer, PlayoutAction, FRAME_RTP_TICKS, FRAME_SAMPLES, SAMPLE_RATE};
pub use mixer::{frame_rms, AudioMixer, SoundpadMixer, Vad};
pub use noise::{NoiseMode, VoiceProcessor};
