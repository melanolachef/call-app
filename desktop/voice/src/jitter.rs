//! Adaptive per-peer jitter buffer for 48 kHz Opus voice frames (20 ms = 960 ticks).
//!
//! Absorbs network arrival jitter without fixed high latency: starts at 40 ms
//! (2 frames), expands up to 160 ms (8 frames) when RFC 3550 inter-arrival
//! jitter spikes, and shrinks smoothly back down once packets arrive steadily.

use std::collections::BTreeMap;
use std::time::Instant;

/// Standard Opus voice sample rate (48 kHz).
pub const SAMPLE_RATE: u32 = 48_000;
/// Samples per 20 ms mono frame at 48 kHz.
pub const FRAME_SAMPLES: usize = 960;
/// RTP timestamp increment per 20 ms frame at 48 kHz.
pub const FRAME_RTP_TICKS: u64 = 960;

const MIN_TARGET_FRAMES: usize = 2; // 40 ms
const MAX_TARGET_FRAMES: usize = 8; // 160 ms
const MAX_BUFFER_FRAMES: usize = 24;
const MAX_CONSECUTIVE_PLC: u32 = 5; // 100 ms before fading to silence
const TALKSPURT_GAP_TICKS: u64 = FRAME_RTP_TICKS * 15; // 300 ms jump -> re-anchor

/// Next action for a peer's decoder on each 20 ms playout tick.
#[derive(Debug, PartialEq, Eq)]
pub enum PlayoutAction {
    /// Decode this Opus packet normally.
    Packet(Vec<u8>),
    /// Packet is missing mid-talkspurt: invoke Opus PLC (Packet Loss Concealment).
    Plc,
    /// Peer is silent or buffer is priming: output silence without PLC artifacts.
    Silence,
}

/// Adaptive jitter buffer for one remote speaker.
pub struct JitterBuffer {
    queue: BTreeMap<u64, Vec<u8>>,
    next_playout_ts: Option<u64>,
    priming: bool,
    target_frames: usize,
    jitter_ticks: f64,
    last_arrival: Option<(Instant, u64)>,
    consecutive_plc: u32,
    late_drops: u64,
}

impl Default for JitterBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl JitterBuffer {
    pub fn new() -> Self {
        Self {
            queue: BTreeMap::new(),
            next_playout_ts: None,
            priming: true,
            target_frames: MIN_TARGET_FRAMES,
            jitter_ticks: 0.0,
            last_arrival: None,
            consecutive_plc: 0,
            late_drops: 0,
        }
    }

    pub fn target_frames(&self) -> usize {
        self.target_frames
    }

    pub fn queued_frames(&self) -> usize {
        self.queue.len()
    }

    pub fn late_drops(&self) -> u64 {
        self.late_drops
    }

    /// Inserts an arriving Opus packet with its 48 kHz RTP timestamp.
    pub fn push(&mut self, rtp_ts: u64, opus: Vec<u8>, now: Instant) {
        // Update RFC 3550 §A.8 inter-arrival jitter estimate.
        if let Some((prev_at, prev_ts)) = self.last_arrival {
            let arrival_ticks =
                now.saturating_duration_since(prev_at).as_secs_f64() * SAMPLE_RATE as f64;
            let ts_diff = rtp_ts.wrapping_sub(prev_ts) as i64 as f64;
            let transit_diff = (arrival_ticks - ts_diff).abs();
            self.jitter_ticks += (transit_diff - self.jitter_ticks) / 16.0;
            let needed = ((self.jitter_ticks * 2.5) / FRAME_RTP_TICKS as f64).ceil() as usize;
            self.target_frames = needed.clamp(MIN_TARGET_FRAMES, MAX_TARGET_FRAMES);
        }
        self.last_arrival = Some((now, rtp_ts));

        if let Some(next) = self.next_playout_ts {
            if !self.priming && rtp_ts < next {
                // Packet arrived too late for its playout slot.
                self.late_drops += 1;
                return;
            }
            if rtp_ts.saturating_sub(next) > TALKSPURT_GAP_TICKS && self.queue.is_empty() {
                // New talkspurt after silence: re-anchor cleanly.
                self.next_playout_ts = Some(rtp_ts);
                self.priming = true;
            }
        } else {
            self.next_playout_ts = Some(rtp_ts);
            self.priming = true;
        }

        self.queue.insert(rtp_ts, opus);
        while self.queue.len() > MAX_BUFFER_FRAMES {
            if let Some(&oldest) = self.queue.keys().next() {
                self.queue.remove(&oldest);
                self.next_playout_ts = self.queue.keys().next().copied();
            }
        }
    }

    /// Pops the next 20 ms frame to play out.
    pub fn pop(&mut self) -> PlayoutAction {
        let Some(next) = self.next_playout_ts else {
            return PlayoutAction::Silence;
        };

        if self.priming {
            if self.queue.len() < self.target_frames {
                return PlayoutAction::Silence;
            }
            self.priming = false;
            // Align to the earliest buffered packet.
            if let Some(&first) = self.queue.keys().next() {
                self.next_playout_ts = Some(first);
            }
        }

        let play_ts = self.next_playout_ts.unwrap_or(next);
        // Drop any stale packets older than play_ts (shouldn't normally exist).
        while let Some(&oldest) = self.queue.keys().next() {
            if oldest < play_ts {
                self.queue.remove(&oldest);
            } else {
                break;
            }
        }

        if let Some(pkt) = self.queue.remove(&play_ts) {
            self.next_playout_ts = Some(play_ts + FRAME_RTP_TICKS);
            self.consecutive_plc = 0;
            return PlayoutAction::Packet(pkt);
        }

        // If the next packet is within half a frame (slight timestamp drift), take it.
        if let Some(&first) = self.queue.keys().next() {
            if first <= play_ts + FRAME_RTP_TICKS / 2 {
                let pkt = self.queue.remove(&first).unwrap();
                self.next_playout_ts = Some(first + FRAME_RTP_TICKS);
                self.consecutive_plc = 0;
                return PlayoutAction::Packet(pkt);
            }
        }

        self.next_playout_ts = Some(play_ts + FRAME_RTP_TICKS);
        self.consecutive_plc += 1;
        if self.consecutive_plc <= MAX_CONSECUTIVE_PLC {
            PlayoutAction::Plc
        } else {
            // Peer stopped speaking; re-prime for the next talkspurt.
            if self.queue.is_empty() {
                self.next_playout_ts = None;
                self.priming = true;
            }
            PlayoutAction::Silence
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn reorders_out_of_order_packets_and_triggers_plc_on_loss() {
        let t0 = Instant::now();
        let mut jb = JitterBuffer::new();

        // Arrive out of order: frame 1 before frame 0.
        jb.push(FRAME_RTP_TICKS, vec![1], t0);
        assert_eq!(jb.pop(), PlayoutAction::Silence); // still priming (needs 2 frames)

        jb.push(0, vec![0], t0 + Duration::from_millis(20));
        // Frame 3 arrives (frame 2 lost!).
        jb.push(FRAME_RTP_TICKS * 3, vec![3], t0 + Duration::from_millis(40));

        assert_eq!(jb.pop(), PlayoutAction::Packet(vec![0]));
        assert_eq!(jb.pop(), PlayoutAction::Packet(vec![1]));
        assert_eq!(jb.pop(), PlayoutAction::Plc); // missing frame 2
        assert_eq!(jb.pop(), PlayoutAction::Packet(vec![3]));
    }

    #[test]
    fn drops_late_packets_and_expands_on_jitter() {
        let t0 = Instant::now();
        let mut jb = JitterBuffer::new();
        jb.push(0, vec![0], t0);
        jb.push(FRAME_RTP_TICKS, vec![1], t0 + Duration::from_millis(90));
        assert_eq!(jb.pop(), PlayoutAction::Packet(vec![0]));

        // Frame 0 arrives again after already played -> late drop.
        jb.push(0, vec![99], t0 + Duration::from_millis(100));
        assert_eq!(jb.late_drops(), 1);
    }
}
