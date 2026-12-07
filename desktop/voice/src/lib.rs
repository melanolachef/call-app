//! `cpx-voice`: native Rust voice processing engine for CPX Call.
//!
//! Full-duplex voice pipeline: PulseAudio/PipeWire (Linux) or WASAPI (Windows)
//! audio I/O, pure-Rust RNNoise (`nnnoiseless`), pure-Rust Opus (`mousiki`),
//! adaptive jitter buffer, multi-peer mixer with VAD and soundpad.

pub mod codec;
pub mod engine;
pub mod io;
pub mod jitter;
pub mod mixer;
pub mod noise;

pub use codec::{OpusStereoDecoder, OpusStereoEncoder, OpusVoiceDecoder, OpusVoiceEncoder};
pub use engine::{synth_tone, VoiceEngine, VoiceEvent};
pub use io::{
    list_input_devices, list_output_devices, open_default_input, open_default_output,
    open_input_device, open_output_device, open_system_audio_monitor,
    open_system_audio_monitor_for_pid, AudioDeviceInfo, AudioInput, AudioOutput, NullAudio,
    StereoAudioInput,
};
pub use jitter::{JitterBuffer, PlayoutAction, FRAME_RTP_TICKS, FRAME_SAMPLES, SAMPLE_RATE};
pub use mixer::{frame_rms, AudioMixer, SoundpadMixer, Vad};
pub use noise::{NoiseMode, VoiceProcessor};
