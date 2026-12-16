//! Native custom Soundpad storage, pure-Rust WAV decoder/resampler, and OS file picker.
//!
//! Matches `static/room/soundpad.js`: users can import custom `.wav` clips (up to 15 s,
//! max 30 sounds), adjust name, volume and global shortcut, and play them straight into
//! the voice stream (even while a game has focus on Windows).

use std::path::{Path, PathBuf};

use cpx_core::{default_config_path, SavedSound};

pub const SOUND_MAX_SECONDS: usize = 15;
pub const SOUND_MAX_COUNT: usize = 30;
pub const SOUND_RATE: u32 = 48_000;
const MAX_SAMPLES: usize = SOUND_MAX_SECONDS * (SOUND_RATE as usize);
const MAX_WAV_BYTES: usize = 32 * 1024 * 1024;

/// Directory where imported `.wav` soundpad clips live alongside `config.json`.
pub fn soundpad_dir() -> PathBuf {
    default_config_path().with_file_name("soundpad")
}

/// Decodes a RIFF/WAVE file (PCM 8/16/24/32-bit or IEEE float 32-bit, mono or
/// multi-channel) into mono 48 kHz `f32` samples capped at 15 seconds.
pub fn decode_wav_to_48k_mono(bytes: &[u8]) -> Result<Vec<f32>, String> {
    if bytes.len() < 44 || bytes.len() > MAX_WAV_BYTES {
        return Err("arquivo WAV inválido ou grande demais (máx. 32 MB)".to_owned());
    }
    if &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(
            "somente arquivos .wav (PCM/Float) são suportados no cliente nativo".to_owned(),
        );
    }

    let mut pos = 12usize;
    let mut audio_format: u16 = 0;
    let mut channels: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        pos += 8;
        let end = pos.saturating_add(size).min(bytes.len());
        let chunk = &bytes[pos..end];
        if id == b"fmt " && chunk.len() >= 16 {
            audio_format = u16::from_le_bytes([chunk[0], chunk[1]]);
            channels = u16::from_le_bytes([chunk[2], chunk[3]]);
            sample_rate = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            bits_per_sample = u16::from_le_bytes([chunk[14], chunk[15]]);
        } else if id == b"data" {
            data_slice = Some(chunk);
        }
        // Chunks are word-aligned (padded to even byte boundary)
        pos = end + (size & 1);
    }

    let data = data_slice.ok_or_else(|| "arquivo WAV sem bloco de áudio".to_owned())?;
    if channels == 0 || !(4_000..=192_000).contains(&sample_rate) {
        return Err("formato WAV não suportado".to_owned());
    }
    let ch = channels as usize;
    let bytes_per_sample = (bits_per_sample as usize) / 8;
    if bytes_per_sample == 0 {
        return Err("profundidade de bits WAV inválida".to_owned());
    }
    let frame_bytes = ch * bytes_per_sample;
    if frame_bytes == 0 {
        return Err("formato WAV inválido".to_owned());
    }
    let total_frames = data.len() / frame_bytes;
    let max_in_frames = ((sample_rate as usize) * SOUND_MAX_SECONDS).min(total_frames);
    if max_in_frames == 0 {
        return Err("arquivo de áudio vazio".to_owned());
    }

    let mut mono = Vec::with_capacity(max_in_frames);
    for frame_idx in 0..max_in_frames {
        let base = frame_idx * frame_bytes;
        let mut sum = 0.0f32;
        for c in 0..ch {
            let off = base + c * bytes_per_sample;
            let sample = match (audio_format, bits_per_sample) {
                (1, 8) => (data[off] as f32 - 128.0) / 128.0,
                (1, 16) => i16::from_le_bytes([data[off], data[off + 1]]) as f32 / 32768.0,
                (1, 24) => {
                    let raw = (data[off] as i32)
                        | ((data[off + 1] as i32) << 8)
                        | ((data[off + 2] as i8 as i32) << 16);
                    raw as f32 / 8_388_608.0
                }
                (1, 32) => {
                    i32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
                        as f32
                        / 2_147_483_648.0
                }
                (3, 32) => {
                    f32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
                        .clamp(-1.0, 1.0)
                }
                _ => {
                    return Err(format!(
                        "codec WAV não suportado (fmt={audio_format}, bits={bits_per_sample})"
                    ));
                }
            };
            sum += sample;
        }
        mono.push((sum / ch as f32).clamp(-1.0, 1.0));
    }

    if sample_rate == SOUND_RATE {
        mono.truncate(MAX_SAMPLES);
        return Ok(mono);
    }

    // Linear resampling to 48 kHz mono
    let ratio = sample_rate as f64 / SOUND_RATE as f64;
    let out_len = (((mono.len() as f64) / ratio).round() as usize).min(MAX_SAMPLES);
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = (src_pos.floor() as usize).min(mono.len() - 1);
        let frac = (src_pos - idx as f64) as f32;
        let a = mono[idx];
        let b = mono[(idx + 1).min(mono.len() - 1)];
        out.push(a + (b - a) * frac);
    }
    Ok(out)
}

/// Encodes mono 48 kHz `f32` samples into a clean 16-bit PCM `.wav` buffer.
pub fn encode_wav_48k_mono(samples: &[f32]) -> Vec<u8> {
    let n = samples.len().min(MAX_SAMPLES);
    let data_bytes = (n * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&SOUND_RATE.to_le_bytes());
    out.extend_from_slice(&(SOUND_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in &samples[..n] {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Imports a `.wav` file from `src_path`, decodes and normalizes it to 48 kHz mono,
/// saves a compact `.wav` copy into `soundpad_dir()`, and returns the `SavedSound` metadata.
pub fn import_wav_file(src_path: &Path) -> Result<SavedSound, String> {
    let raw = std::fs::read(src_path).map_err(|e| format!("não deu para abrir o arquivo: {e}"))?;
    let samples = decode_wav_to_48k_mono(&raw)?;
    let wav = encode_wav_48k_mono(&samples);

    let stem = src_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Som")
        .replace(['_', '-'], " ");
    let name: String = stem.trim().chars().take(24).collect();
    let name = if name.is_empty() {
        "Som".to_owned()
    } else {
        name
    };
    let id = format!(
        "snd-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    let file_name = format!("{id}.wav");
    let dir = soundpad_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("erro criando pasta soundpad: {e}"))?;
    std::fs::write(dir.join(&file_name), wav)
        .map_err(|e| format!("erro salvando arquivo do soundpad: {e}"))?;

    Ok(SavedSound {
        id,
        name,
        file_name,
        volume_pct: 100,
        shortcut: String::new(),
    })
}

/// Loads a saved soundpad clip's 48 kHz mono PCM samples from disk.
pub fn load_saved_sound_samples(sound: &SavedSound) -> Result<Vec<f32>, String> {
    let path = soundpad_dir().join(&sound.file_name);
    let bytes = std::fs::read(&path).map_err(|e| format!("som não encontrado: {e}"))?;
    decode_wav_to_48k_mono(&bytes)
}

/// Deletes the on-disk `.wav` file for a removed custom sound.
pub fn remove_saved_sound_file(sound: &SavedSound) {
    let _ = std::fs::remove_file(soundpad_dir().join(&sound.file_name));
}

/// Opens a native OS file picker dialog filtering for `.wav` audio files.
pub fn pick_wav_file_dialog() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        win_dialog::pick_file(
            "Arquivos de áudio WAV (*.wav)\0*.wav\0Todos os arquivos (*.*)\0*.*\0\0",
            "Escolher som para o Soundpad",
        )
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(out) = std::process::Command::new("zenity")
            .args([
                "--file-selection",
                "--title=Escolher som para o Soundpad",
                "--file-filter=Áudio WAV (*.wav) | *.wav *.WAV",
            ])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
            return None;
        }
        if let Ok(out) = std::process::Command::new("kdialog")
            .args(["--getopenfilename", ".", "*.wav|Áudio WAV"])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
        }
        None
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

/// Opens a native OS file picker dialog filtering for PNG/JPEG/WebP images
/// (used for profile avatars, group icons, and chat uploads).
#[allow(dead_code)]
pub fn pick_image_file_dialog(title: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        win_dialog::pick_file(
            "Imagens (*.png;*.jpg;*.jpeg;*.webp;*.gif)\0*.png;*.jpg;*.jpeg;*.webp;*.gif\0Todos os arquivos (*.*)\0*.*\0\0",
            title,
        )
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(out) = std::process::Command::new("zenity")
            .args([
                "--file-selection",
                &format!("--title={title}"),
                "--file-filter=Imagens | *.png *.jpg *.jpeg *.webp *.gif",
            ])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
            return None;
        }
        if let Ok(out) = std::process::Command::new("kdialog")
            .args([
                "--getopenfilename",
                ".",
                "*.png *.jpg *.jpeg *.webp *.gif|Imagens",
            ])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
        }
        None
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = title;
        None
    }
}

#[cfg(windows)]
mod win_dialog {
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};

    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: *mut c_void,
        h_instance: *mut c_void,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: *mut c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
    }

    pub fn pick_file(filter_with_nulls: &str, title: &str) -> Option<PathBuf> {
        let filter_w: Vec<u16> = filter_with_nulls.encode_utf16().collect();
        let title_w: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        let mut buf = vec![0u16; 1024];
        let mut ofn = OpenFileNameW {
            l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
            hwnd_owner: null_mut(),
            h_instance: null_mut(),
            lpstr_filter: filter_w.as_ptr(),
            lpstr_custom_filter: null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: 1,
            lpstr_file: buf.as_mut_ptr(),
            n_max_file: buf.len() as u32,
            lpstr_file_title: null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: null(),
            lpstr_title: title_w.as_ptr(),
            flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: null(),
            l_cust_data: 0,
            lpfn_hook: null_mut(),
            lp_template_name: null(),
            pv_reserved: null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };
        let ok = unsafe { GetOpenFileNameW(&mut ofn) };
        if ok == 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let path = String::from_utf16_lossy(&buf[..end]);
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_resamples_wav_to_48k_mono() {
        let src: Vec<f32> = (0..480).map(|i| (i as f32 * 0.08).sin() * 0.6).collect();
        let wav = encode_wav_48k_mono(&src);
        let decoded = decode_wav_to_48k_mono(&wav).expect("decode 48k wav");
        assert_eq!(decoded.len(), src.len());
        assert!((decoded[10] - src[10]).abs() < 0.002);

        // Build a 24 kHz stereo WAV and verify resampling doubles length to 48 kHz mono
        let frames_24k = 240usize;
        let data_bytes = (frames_24k * 4) as u32;
        let mut stereo24 = Vec::new();
        stereo24.extend_from_slice(b"RIFF");
        stereo24.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        stereo24.extend_from_slice(b"WAVEfmt ");
        stereo24.extend_from_slice(&16u32.to_le_bytes());
        stereo24.extend_from_slice(&1u16.to_le_bytes());
        stereo24.extend_from_slice(&2u16.to_le_bytes());
        stereo24.extend_from_slice(&24000u32.to_le_bytes());
        stereo24.extend_from_slice(&(24000u32 * 4).to_le_bytes());
        stereo24.extend_from_slice(&4u16.to_le_bytes());
        stereo24.extend_from_slice(&16u16.to_le_bytes());
        stereo24.extend_from_slice(b"data");
        stereo24.extend_from_slice(&data_bytes.to_le_bytes());
        for _ in 0..frames_24k {
            stereo24.extend_from_slice(&16384i16.to_le_bytes());
            stereo24.extend_from_slice(&16384i16.to_le_bytes());
        }
        let resampled = decode_wav_to_48k_mono(&stereo24).expect("decode 24k stereo");
        assert_eq!(resampled.len(), 480);
        assert!((resampled[100] - 0.5).abs() < 0.01);
    }
}
