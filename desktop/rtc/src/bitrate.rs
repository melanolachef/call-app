//! Mesh bitrate controller and keyframe request coalescer (docs/nativo/02-webrtc.md).
//!
//! One GPU encoder feeds all viewers, so we fold every mature viewer's TWCC
//! bandwidth estimate into a single target bitrate for the encoder:
//! - str0m's GoogCC already applies AIMD headroom, so we NEVER multiply a
//!   steady-state estimate by 0.85x (doing so creates a feedback death spiral
//!   where `estimate ≈ current` repeatedly drops to `0.85 * current` down to
//!   the floor).
//! - With multiple viewers, a single struggling viewer cannot pull the whole
//!   stream below half of the healthiest viewer's estimate.
//! - Drops require a genuine dip (`estimate < current * 0.88`) and are paced
//!   at most once per `DROP_MIN_INTERVAL` (750 ms).
//! - Recovery ramps up smoothly at up to +15% per second up to `max_bitrate`.
//!
//! Keyframe requests (PLI/FIR) from any viewer are coalesced so the encoder
//! emits at most one IDR every `KEYFRAME_MIN_GAP` (500 ms).

use std::time::{Duration, Instant};

/// Minimum gap between IDR keyframes triggered by viewers (PLI/FIR).
pub const KEYFRAME_MIN_GAP: Duration = Duration::from_millis(500);

/// How often the bitrate controller evaluates ramp-up steps.
const RAMP_INTERVAL: Duration = Duration::from_secs(1);

/// Minimum gap between consecutive downward bitrate cuts so a single packet
/// burst doesn't cascade multiple drops before the encoder reacts.
const DROP_MIN_INTERVAL: Duration = Duration::from_millis(750);

/// Drop only when the effective TWCC estimate falls below 88% of `current`
/// (prevents jitter or steady-state `estimate ≈ current` from eroding quality).
const DROP_TRIGGER_PCT: u64 = 88;

/// Small 5% safety cushion applied ONLY when stepping down under congestion.
const DROP_CUSHION_NUM: u64 = 95;
const DROP_CUSHION_DEN: u64 = 100;

/// Maximum upward step per `RAMP_INTERVAL` (+15%).
const RAMP_UP_NUM: u64 = 115;
const RAMP_UP_DEN: u64 = 100;

/// Minimum change (5%) before emitting a new target to the encoder.
const CHANGE_THRESHOLD_PCT: u64 = 5;

#[derive(Debug)]
pub struct BitrateController {
    min_bitrate: u32,
    max_bitrate: u32,
    current: u32,
    last_ramp: Option<Instant>,
    last_drop: Option<Instant>,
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
            last_drop: None,
        }
    }

    pub fn current(&self) -> u32 {
        self.current
    }

    /// Resets the target bitrate (e.g. when the last viewer leaves) so the
    /// next viewer starts fresh at full quality instead of inheriting a
    /// previous dip.
    pub fn reset(&mut self, initial: u32) -> Option<u32> {
        let next = initial.clamp(self.min_bitrate, self.max_bitrate);
        self.last_ramp = None;
        self.last_drop = None;
        if next != self.current {
            self.current = next;
            Some(next)
        } else {
            None
        }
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

    /// Evaluates the mature viewers' latest TWCC estimates (in bits/s). Returns
    /// `Some(new_target)` when the encoder should change bitrate.
    pub fn update(
        &mut self,
        estimates_bps: impl IntoIterator<Item = u64>,
        now: Instant,
    ) -> Option<u32> {
        let mut min_est = u64::MAX;
        let mut max_est = 0u64;
        let mut count = 0usize;
        for est in estimates_bps {
            min_est = min_est.min(est);
            max_est = max_est.max(est);
            count += 1;
        }
        if count == 0 {
            return None;
        }

        // With multiple viewers, never let one bad mobile/Wi-Fi link drag a
        // healthy viewer below half of the healthiest viewer's capacity.
        let effective = if count >= 2 {
            min_est.max(max_est / 2)
        } else {
            min_est
        };

        let current_u64 = self.current as u64;

        // Genuine congestion drop: effective estimate fell meaningfully below
        // what we are currently encoding.
        if effective.saturating_mul(100) < current_u64.saturating_mul(DROP_TRIGGER_PCT) {
            if let Some(last) = self.last_drop {
                if now.saturating_duration_since(last) < DROP_MIN_INTERVAL {
                    return None;
                }
            }
            let target = (effective.saturating_mul(DROP_CUSHION_NUM) / DROP_CUSHION_DEN)
                .clamp(self.min_bitrate as u64, self.max_bitrate as u64)
                as u32;
            if target < self.current {
                self.current = target;
                self.last_drop = Some(now);
                self.last_ramp = Some(now);
                return Some(target);
            }
            return None;
        }

        // Bandwidth available above our current target: ramp up smoothly.
        let ceiling_target =
            effective.clamp(self.min_bitrate as u64, self.max_bitrate as u64) as u32;
        if ceiling_target > self.current {
            if let Some(last) = self.last_ramp {
                if now.saturating_duration_since(last) < RAMP_INTERVAL {
                    return None;
                }
            }
            let stepped = ((current_u64 * RAMP_UP_NUM) / RAMP_UP_DEN)
                .min(ceiling_target as u64)
                .clamp(self.min_bitrate as u64, self.max_bitrate as u64)
                as u32;
            self.last_ramp = Some(now);
            let diff_pct = ((stepped - self.current) as u64 * 100) / current_u64.max(1);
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
    fn steady_state_estimate_matching_current_does_not_spiral_down() {
        let t0 = Instant::now();
        let mut ctrl = BitrateController::new(4_000_000, 400_000, 8_500_000);
        // Simulate 30 seconds where TWCC tracks our sent rate (4 Mbps):
        // bitrate must stay rock-solid at 4 Mbps instead of eroding to 400 kbps.
        for sec in 0..30 {
            let now = t0 + Duration::from_secs(sec);
            assert_eq!(ctrl.update([4_000_000], now), None);
        }
        assert_eq!(ctrl.current(), 4_000_000);
    }

    #[test]
    fn drops_on_real_congestion_and_protects_healthy_viewer_from_outlier() {
        let t0 = Instant::now();
        let mut ctrl = BitrateController::new(4_000_000, 400_000, 6_000_000);
        // Single viewer drops to 1 Mbps -> drops to 950 kbps.
        assert_eq!(ctrl.update([1_000_000], t0), Some(950_000));
        assert_eq!(ctrl.current(), 950_000);

        // With two viewers (6 Mbps healthy + 600 kbps struggling), effective
        // target is protected at max_est/2 = 3 Mbps instead of crashing to 400 kbps.
        let mut multi = BitrateController::new(5_000_000, 400_000, 6_000_000);
        assert_eq!(multi.update([6_000_000, 600_000], t0), Some(2_850_000));
    }

    #[test]
    fn ramps_up_smoothly_up_to_fifteen_percent_per_second() {
        let t0 = Instant::now();
        let mut ctrl = BitrateController::new(1_000_000, 400_000, 6_000_000);
        // First ramp-up allowed immediately -> +15% = 1.15 Mbps.
        assert_eq!(ctrl.update([5_000_000], t0), Some(1_150_000));
        // 500 ms later: still throttled.
        assert_eq!(
            ctrl.update([5_000_000], t0 + Duration::from_millis(500)),
            None
        );
        // 1 s later: +15% again -> 1.3225 Mbps.
        assert_eq!(
            ctrl.update([5_000_000], t0 + Duration::from_secs(1)),
            Some(1_322_500)
        );
    }

    #[test]
    fn clamps_to_floor_and_ceiling_and_resets() {
        let t0 = Instant::now();
        let mut ctrl = BitrateController::new(2_000_000, 500_000, 3_000_000);
        assert_eq!(ctrl.update([100_000], t0), Some(500_000));
        assert_eq!(ctrl.set_bounds(500_000, 1_500_000), None);
        assert_eq!(ctrl.set_bounds(800_000, 1_500_000), Some(800_000));
        assert_eq!(ctrl.reset(2_000_000), Some(1_500_000));
        assert_eq!(ctrl.reset(2_000_000), None);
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
