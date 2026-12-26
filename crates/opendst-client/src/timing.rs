// SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial
// OpenDST v4.0 — 240Hz Frame Pacing & Authoritative Presentation Clock

pub const WORLD_SIM_HZ: f64 = 30.0;
const SIM_STEP_SECONDS: f64 = 1.0 / WORLD_SIM_HZ;

#[derive(Debug, Clone)]
pub struct PresentationClock {
    tick: u64,
    accumulator_seconds: f64,
}

impl Default for PresentationClock {
    fn default() -> Self {
        Self { tick: 0, accumulator_seconds: 0.0 }
    }
}

impl PresentationClock {
    pub fn advance_wall_time(&mut self, seconds: f64) -> u64 {
        if !seconds.is_finite() || seconds <= 0.0 {
            return 0;
        }
        self.accumulator_seconds += seconds;
        let ticks = (self.accumulator_seconds / SIM_STEP_SECONDS).floor() as u64;
        self.tick = self.tick.saturating_add(ticks);
        self.accumulator_seconds -= ticks as f64 * SIM_STEP_SECONDS;
        if self.accumulator_seconds < 0.0 {
            self.accumulator_seconds = 0.0;
        } else if self.accumulator_seconds >= SIM_STEP_SECONDS {
            self.accumulator_seconds %= SIM_STEP_SECONDS;
        }
        ticks
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn interpolation_alpha(&self) -> f64 {
        (self.accumulator_seconds / SIM_STEP_SECONDS).clamp(0.0, 1.0 - f64::EPSILON)
    }

    pub fn presentation_time_seconds(&self) -> f64 {
        (self.tick as f64 + self.interpolation_alpha()) * SIM_STEP_SECONDS
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Percentiles {
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

pub fn percentile_summary(samples: &[f64]) -> Percentiles {
    if samples.is_empty() {
        return Percentiles::default();
    }
    let mut sorted: Vec<f64> =
        samples.iter().copied().filter(|v| v.is_finite()).map(|v| v.max(0.0)).collect();
    if sorted.is_empty() {
        return Percentiles::default();
    }
    sorted.sort_by(f64::total_cmp);
    let at = |percent: usize| sorted[((sorted.len() - 1) * percent) / 100];
    Percentiles {
        p50: at(50),
        p95: at(95),
        p99: at(99),
        max: *sorted.last().unwrap_or(&0.0),
    }
}

/// Fixed-capacity ring buffer tracking per-frame durations in milliseconds with zero steady-state allocations.
#[derive(Debug, Clone)]
pub struct FrameTimeTracker {
    samples_ms: Vec<f64>,
    head: usize,
    filled: usize,
    capacity: usize,
}

impl FrameTimeTracker {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self { samples_ms: vec![0.0; cap], head: 0, filled: 0, capacity: cap }
    }

    pub fn record_ms(&mut self, frame_ms: f64) {
        if !frame_ms.is_finite() {
            return;
        }
        self.samples_ms[self.head] = frame_ms.max(0.0);
        self.head = (self.head + 1) % self.capacity;
        if self.filled < self.capacity {
            self.filled += 1;
        }
    }

    pub fn len(&self) -> usize {
        self.filled
    }

    pub fn is_empty(&self) -> bool {
        self.filled == 0
    }

    pub fn clear(&mut self) {
        self.head = 0;
        self.filled = 0;
    }

    pub fn percentiles(&self) -> Percentiles {
        if self.filled == 0 {
            return Percentiles::default();
        }
        percentile_summary(&self.samples_ms[..self.filled])
    }

    pub fn effective_fps(&self) -> f64 {
        if self.filled == 0 {
            return 0.0;
        }
        let sum_ms: f64 = self.samples_ms[..self.filled].iter().sum();
        if sum_ms <= 0.0 {
            return 0.0;
        }
        1000.0 * (self.filled as f64) / sum_ms
    }

    pub fn miss_count_for_hz(&self, target_hz: f64) -> usize {
        if self.filled == 0 || !target_hz.is_finite() || target_hz <= 0.0 {
            return 0;
        }
        let budget_ms = 1000.0 / target_hz;
        self.samples_ms[..self.filled].iter().filter(|&&ms| ms > budget_ms).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_sampling_does_not_change_authoritative_ticks() {
        let mut thirty_presentations = PresentationClock::default();
        let mut three_hundred_presentations = PresentationClock::default();
        for _ in 0..30 {
            thirty_presentations.advance_wall_time(1.0 / 30.0);
        }
        for _ in 0..300 {
            three_hundred_presentations.advance_wall_time(1.0 / 300.0);
        }
        assert_eq!(thirty_presentations.tick(), 30);
        assert_eq!(three_hundred_presentations.tick(), 30);
        assert!((0.0..1.0).contains(&thirty_presentations.interpolation_alpha()));
        assert!((0.0..1.0).contains(&three_hundred_presentations.interpolation_alpha()));
        assert!((thirty_presentations.presentation_time_seconds() - 1.0).abs() < 1e-12);
        assert!((three_hundred_presentations.presentation_time_seconds() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn percentile_summary_is_monotonic() {
        let values = percentile_summary(&[9.0, 1.0, 7.0, 3.0, 5.0]);
        assert!(0.0 <= values.p50);
        assert!(values.p50 <= values.p95);
        assert!(values.p95 <= values.p99);
        assert!(values.p99 <= values.max);
    }

    #[test]
    fn frame_time_tracker_ring_buffer_stats_and_240hz_misses() {
        let mut tracker = FrameTimeTracker::new(5);
        assert!(tracker.is_empty());
        assert_eq!(tracker.effective_fps(), 0.0);
        assert_eq!(tracker.miss_count_for_hz(240.0), 0);

        for ms in [10.0, 2.0, 3.0, 4.0, 4.1, 5.0] {
            tracker.record_ms(ms);
        }
        // Oldest 10.0 was overwritten by 5.0 -> active set is {2.0, 3.0, 4.0, 4.1, 5.0}
        assert_eq!(tracker.len(), 5);
        let pct = tracker.percentiles();
        assert!((pct.p50 - 4.0).abs() < 1e-9);
        assert!((pct.max - 5.0).abs() < 1e-9);
        assert!(pct.p50 <= pct.p95 && pct.p95 <= pct.p99 && pct.p99 <= pct.max);
        // 1000 * 5 / 18.1 ~= 276.24 FPS
        let fps = tracker.effective_fps();
        assert!((fps - (5000.0 / 18.1)).abs() < 1e-6);
        // Budget at 240Hz is 4.1666...ms -> only 5.0 exceeds it
        assert_eq!(tracker.miss_count_for_hz(240.0), 1);

        tracker.record_ms(f64::NAN);
        tracker.record_ms(f64::INFINITY);
        assert_eq!(tracker.len(), 5);
        tracker.clear();
        assert!(tracker.is_empty());
    }
}
