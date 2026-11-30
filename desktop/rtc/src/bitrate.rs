//! Mesh bitrate controller and keyframe request coalescer (docs/nativo/02-webrtc.md).
//!
//! One GPU encoder feeds all viewers, so we fold every viewer's TWCC bandwidth
//! estimate into a single target bitrate for the encoder:
//! - `desired = clamp(min(e_i) * 0.85, floor, cap)`
//! - drops happen immediately (avoiding queue buildup and stutter)
//! - increases are capped at +10% per second (smooth ramp-up)
//!
//! Keyframe requests (PLI/FIR) from any viewer are coalesced so the encoder
//! emits at most one IDR every `KEYFRAME_MIN_GAP` (500 ms).

use std::time::{Duration, Instant};

/// Minimum gap between IDR keyframes triggered by viewers (PLI/FIR).
pub const KEYFRAME_MIN_GAP: Duration = Duration::from_millis(500);

/// How often the bitrate controller evaluates ramp-up steps.
const RAMP_INTERVAL: Duration = Duration::from_secs(1);

/// Safety headroom below the minimum viewer estimate (docs/nativo/02-webrtc.md).
const HEADROOM_NUM: u64 = 85;
const HEADROOM_DEN: u64 = 100;

/// Maximum upward step per `RAMP_INTERVAL` (+10%).
const RAMP_UP_NUM: u64 = 110;
const RAMP_UP_DEN: u64 = 100;

/// Minimum change (5%) before emitting a new target to the encoder.
const CHANGE_THRESHOLD_PCT: u64 = 5;

#[derive(Debug)]
pub struct BitrateController {
    min_bitrate: u32,
    max_bitrate: u32,
    current: u32,
    last_ramp: Option<Instant>,
}

impl BitrateController {
    pub fn new(initial: u32, min_bitrate: u32, max_bitrate: u32) -> Self {
        let min_bitrate = min_bitrate.max(100_000);
        let max_bitrate = max_bitrate.max(min_bitrate);
        Self {
            min_bitrate,
            max_bitrate,
            current: initial.clamp(min_bitrate, max_bitrate),
            last_ramp: None,
        }
    }

    pub fn current(&self) -> u32 {
        self.current
    }

    /// Updates the quality box floor/ceiling live. Returns the new target if
    /// the current bitrate had to be clamped immediately.
    pub fn set_bounds(&mut self, min_bitrate: u32, max_bitrate: u32) -> Option<u32> {
        self.min_bitrate = min_bitrate.max(100_000);
        self.max_bitrate = max_bitrate.max(self.min_bitrate);
        let clamped = self.current.clamp(self.min_bitrate, self.max_bitrate);
        if clamped != self.current {
            self.current = clamped;
            Some(clamped)
        } else {
            None
        }
    }

    /// Evaluates the viewers' latest TWCC estimates (in bits/s). Returns
    /// `Some(new_target)` when the encoder should change bitrate.
    pub fn update(
        &mut self,
        estimates_bps: impl IntoIterator<Item = u64>,
        now: Instant,
    ) -> Option<u32> {
        let min_est = estimates_bps.into_iter().min()?;
        let raw = (min_est.saturating_mul(HEADROOM_NUM) / HEADROOM_DEN)
            .clamp(self.min_bitrate as u64, self.max_bitrate as u64) as u32;

        if raw < self.current {
            // Drop immediately when bandwidth shrinks.
            let diff_pct = ((self.current - raw) as u64 * 100) / (self.current as u64).max(1);
            if diff_pct >= CHANGE_THRESHOLD_PCT || raw == self.min_bitrate {
                self.current = raw;
                self.last_ramp = Some(now);
                return Some(raw);
            }
            return None;
        }

        if raw > self.current {
            // Ramp up gently: at most +10% per second.
            if let Some(last) = self.last_ramp {
                if now.saturating_duration_since(last) < RAMP_INTERVAL {
                    return None;
                }
            }
            let stepped = ((self.current as u64 * RAMP_UP_NUM) / RAMP_UP_DEN)
                .min(raw as u64)
                .clamp(self.min_bitrate as u64, self.max_bitrate as u64)
                as u32;
            self.last_ramp = Some(now);
            let diff_pct = ((stepped - self.current) as u64 * 100) / (self.current as u64).max(1);
            if diff_pct >= CHANGE_THRESHOLD_PCT || stepped == self.max_bitrate {
                self.current = stepped;
                return Some(stepped);
            }
        }
        None
    }
}

/// Coalesces PLI/FIR keyframe requests from all viewers into at most one
/// request per `KEYFRAME_MIN_GAP`.
#[derive(Debug, Default)]
pub struct KeyframeCoalescer {
    pending: bool,
    last_sent: Option<Instant>,
}

impl KeyframeCoalescer {
    pub fn request(&mut self) {
        self.pending = true;
    }

    /// Returns `true` if a keyframe should be requested from the encoder now.
    pub fn take_due(&mut self, now: Instant) -> bool {
        if !self.pending {
            return false;
        }
        if let Some(last) = self.last_sent {
            if now.saturating_duration_since(last) < KEYFRAME_MIN_GAP {
                return false;
            }
        }
        self.pending = false;
        self.last_sent = Some(now);
        true
    }

    /// Next instant when a pending request will become due, if throttled.
    pub fn next_due(&self) -> Option<Instant> {
        if !self.pending {
            return None;
        }
        self.last_sent.map(|last| last + KEYFRAME_MIN_GAP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_immediately_on_congestion() {
        let t0 = Instant::now();
        let mut ctrl = BitrateController::new(2_500_000, 400_000, 6_000_000);
        // Two viewers: 5 Mbps and 1 Mbps -> min * 0.85 = 850 kbps.
        let next = ctrl.update([5_000_000, 1_000_000], t0);
        assert_eq!(next, Some(850_000));
        assert_eq!(ctrl.current(), 850_000);
    }

    #[test]
    fn ramps_up_at_most_ten_percent_per_second() {
        let t0 = Instant::now();
        let mut ctrl = BitrateController::new(1_000_000, 400_000, 6_000_000);
        // First ramp-up allowed immediately -> +10% = 1.1 Mbps.
        assert_eq!(ctrl.update([5_000_000], t0), Some(1_100_000));
        // 500 ms later: still throttled.
        assert_eq!(
            ctrl.update([5_000_000], t0 + Duration::from_millis(500)),
            None
        );
        // 1 s later: +10% again -> 1.21 Mbps.
        assert_eq!(
            ctrl.update([5_000_000], t0 + Duration::from_secs(1)),
            Some(1_210_000)
        );
    }

    #[test]
    fn clamps_to_floor_and_ceiling() {
        let t0 = Instant::now();
        let mut ctrl = BitrateController::new(2_000_000, 500_000, 3_000_000);
        assert_eq!(ctrl.update([100_000], t0), Some(500_000));
        assert_eq!(ctrl.set_bounds(500_000, 1_500_000), None);
        assert_eq!(ctrl.set_bounds(800_000, 1_500_000), Some(800_000));
    }

    #[test]
    fn coalesces_keyframe_requests_to_half_second() {
        let t0 = Instant::now();
        let mut kc = KeyframeCoalescer::default();
        assert!(!kc.take_due(t0));

        kc.request();
        kc.request();
        assert!(kc.take_due(t0));
        assert!(!kc.take_due(t0));

        kc.request();
        assert!(!kc.take_due(t0 + Duration::from_millis(200)));
        assert_eq!(kc.next_due(), Some(t0 + KEYFRAME_MIN_GAP));
        assert!(kc.take_due(t0 + KEYFRAME_MIN_GAP));
    }
}
