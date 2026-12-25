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
    let mut sorted: Vec<f64> = samples.iter().copied().filter(|v| v.is_finite()).map(|v| v.max(0.0)).collect();
    if sorted.is_empty() {
        return Percentiles::default();
    }
    sorted.sort_by(f64::total_cmp);
    let at = |percent: usize| sorted[((sorted.len() - 1) * percent) / 100];
    Percentiles { p50: at(50), p95: at(95), p99: at(99), max: *sorted.last().unwrap_or(&0.0) }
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
}
