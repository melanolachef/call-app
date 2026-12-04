//! Drives native sharing step 1 (src/share) with no network: captures the
//! primary monitor for 12 s, encodes H.264 on the GPU and writes an Annex B
//! file. Halfway it lowers the bitrate and asks for a keyframe, to check the
//! live controls. Prints FPS, bitrate per half, keyframes, encoder latency,
//! the rate control the encoder accepted and the process CPU.
//!
//! Run: `cargo run --release --example captura -- [saida.h264]`
//! (play it with `ffplay saida.h264`).

#[cfg(windows)]
#[allow(dead_code)]
#[path = "../src/share/mod.rs"]
mod share;

#[cfg(windows)]
fn main() {
    use std::fs::File;
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use share::{h264, CaptureTarget, Config, Sharer};

    const SECONDS: u64 = 12;
    let config = Config {
        width: 1280,
        height: 720,
        fps: 30,
        bitrate: 4_000_000,
        target: CaptureTarget::PrimaryMonitor,
    };
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "captura.h264".to_owned());
    let file = Arc::new(Mutex::new(File::create(&path).expect("arquivo de saída")));

    #[derive(Default)]
    struct Seen {
        halves: [(u64, u64); 2], // (bytes, frames) before / after the bitrate change
        by_type: [u64; 32],
        latency_us: Vec<u64>,
        keyframes_at: Vec<Duration>,
    }
    let seen = Arc::new(Mutex::new(Seen::default()));
    let start = Instant::now();
    let switch_at = Duration::from_secs(SECONDS / 2);
    let sharer = {
        let (file, seen) = (file.clone(), seen.clone());
        Sharer::start(config, move |unit| {
            file.lock().unwrap().write_all(&unit.data).unwrap();
            let mut s = seen.lock().unwrap();
            let half = usize::from(start.elapsed() >= switch_at);
            s.halves[half].0 += unit.data.len() as u64;
            s.halves[half].1 += 1;
            h264::bytes_by_type(&unit.data, &mut s.by_type);
            s.latency_us.push(unit.encode_latency.as_micros() as u64);
            if unit.keyframe {
                s.keyframes_at.push(start.elapsed());
            }
        })
        .unwrap_or_else(|err| panic!("{err}"))
    };
    let cpu_start = cpu_time();
    std::thread::sleep(switch_at);
    let asked_at = start.elapsed();
    sharer.set_bitrate(config.bitrate / 4);
    sharer.request_keyframe();
    std::thread::sleep(Duration::from_secs(SECONDS) - switch_at);
    let wall = start.elapsed().as_secs_f64();
    let cpu = cpu_time() - cpu_start;
    let stats = sharer.stop().unwrap_or_else(|err| panic!("{err}"));

    let mut s = seen.lock().unwrap();
    s.latency_us.sort_unstable();
    let p = |q: f64| {
        s.latency_us
            .get(((s.latency_us.len() as f64 - 1.0) * q) as usize)
            .copied()
            .unwrap_or(0) as f64
            / 1000.0
    };
    let kbps = |(bytes, frames): (u64, u64)| {
        bytes as f64 * 8.0 / (frames.max(1) as f64 / config.fps as f64) / 1000.0
    };
    println!(
        "encoder: {} | controle de taxa: {}",
        stats.encoder, stats.rate_control
    );
    println!(
        "capturados {} | descartados {} | repetidos (tela parada) {} | codificados {} ({:.1} FPS) | quadros-chave {}",
        stats.captured, stats.dropped, stats.repeated, stats.encoded, stats.encoded as f64 / wall, stats.keyframes
    );
    println!(
        "taxa: {:.0} kb/s pedindo {} kb/s, depois {:.0} kb/s pedindo {} kb/s",
        kbps(s.halves[0]),
        config.bitrate / 1000,
        kbps(s.halves[1]),
        config.bitrate / 4000
    );
    let idr_after = s
        .keyframes_at
        .iter()
        .find(|t| **t >= asked_at)
        .map(|t| (*t - asked_at).as_millis());
    println!(
        "quadro-chave pedido em {:.1} s: {}",
        asked_at.as_secs_f64(),
        idr_after.map_or("não veio".to_owned(), |ms| format!("veio {ms} ms depois"))
    );
    println!(
        "latência do encoder: p50 {:.1} ms, p95 {:.1} ms",
        p(0.5),
        p(0.95)
    );
    println!(
        "preenchimento (NAL 12) jogado fora: {} bytes | por tipo de NAL: SPS {} PPS {} IDR {} P {} SEI {}",
        stats.filler_bytes,
        s.by_type[h264::NAL_SPS as usize],
        s.by_type[h264::NAL_PPS as usize],
        s.by_type[h264::NAL_IDR as usize],
        s.by_type[h264::NAL_SLICE as usize],
        s.by_type[h264::NAL_SEI as usize]
    );
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    println!(
        "CPU do processo: {:.1}% de um núcleo ({:.2}% da máquina com {cores} núcleos) | arquivo: {path}",
        cpu.as_secs_f64() / wall * 100.0,
        cpu.as_secs_f64() / wall / cores * 100.0
    );
}

#[cfg(windows)]
fn cpu_time() -> std::time::Duration {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut c, mut e, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u).unwrap() };
    let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) * 100;
    std::time::Duration::from_nanos(t(k) + t(u))
}

#[cfg(not(windows))]
fn main() {
    eprintln!("a captura nativa só existe no Windows");
}
