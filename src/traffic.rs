use std::collections::VecDeque;

const MAX_SAMPLES: usize = 120;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TrafficRates {
    pub up_bytes_per_sec: Option<f32>,
    pub down_bytes_per_sec: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrafficPoint {
    pub up: Option<f32>,
    pub down: Option<f32>,
}

#[derive(Debug, Default)]
pub struct TrafficTracker {
    previous: Option<(u64, u64, u64)>,
    up: VecDeque<Option<f32>>,
    down: VecDeque<Option<f32>>,
}

impl TrafficTracker {
    /// `seconds` must be finite and at least 0.1. A baseline or invalid interval
    /// returns unknown without appending a sample; the counters still establish
    /// the next baseline.
    pub fn record_elapsed(&mut self, up_total: u64, down_total: u64, seconds: f32) -> TrafficRates {
        let rates = match self.previous {
            None => TrafficRates::default(),
            Some((last_up, last_down, _)) if up_total >= last_up && down_total >= last_down => {
                if seconds.is_finite() && seconds >= 0.1 {
                    TrafficRates {
                        up_bytes_per_sec: Some(up_total.saturating_sub(last_up) as f32 / seconds),
                        down_bytes_per_sec: Some(
                            down_total.saturating_sub(last_down) as f32 / seconds,
                        ),
                    }
                } else {
                    TrafficRates::default()
                }
            }
            // A restart or counter reset starts a fresh baseline instead of inventing a spike.
            Some(_) => TrafficRates::default(),
        };
        self.previous = Some((up_total, down_total, 0));
        self.push_rates(rates);
        rates
    }

    pub fn record(&mut self, up_total: u64, down_total: u64, elapsed_secs: u64) -> TrafficRates {
        let rates = match self.previous {
            None => TrafficRates::default(),
            Some((last_up, last_down, last_elapsed))
                if up_total >= last_up && down_total >= last_down =>
            {
                let seconds = elapsed_secs.saturating_sub(last_elapsed).max(1) as f32;
                TrafficRates {
                    up_bytes_per_sec: Some(up_total.saturating_sub(last_up) as f32 / seconds),
                    down_bytes_per_sec: Some(down_total.saturating_sub(last_down) as f32 / seconds),
                }
            }
            // A restart or counter reset starts a fresh baseline instead of inventing a spike.
            Some(_) => TrafficRates::default(),
        };
        self.previous = Some((up_total, down_total, elapsed_secs));
        self.push_rates(rates);
        rates
    }

    /// Append a known sample to the bounded history.
    pub fn push(&mut self, up: f32, down: f32) {
        self.push_point(TrafficPoint {
            up: Some(up),
            down: Some(down),
        });
    }

    /// Append one history slot, including an explicit unknown/gap sample.
    pub fn push_point(&mut self, point: TrafficPoint) {
        self.up
            .push_back(point.up.filter(|value| value.is_finite()));
        self.down
            .push_back(point.down.filter(|value| value.is_finite()));
        while self.up.len() > MAX_SAMPLES {
            self.up.pop_front();
        }
        while self.down.len() > MAX_SAMPLES {
            self.down.pop_front();
        }
    }

    pub fn points(&self) -> impl Iterator<Item = TrafficPoint> + '_ {
        self.up
            .iter()
            .copied()
            .zip(self.down.iter().copied())
            .map(|(up, down)| TrafficPoint { up, down })
    }

    pub fn is_empty(&self) -> bool {
        self.up.is_empty()
    }

    pub fn peak(&self) -> f32 {
        self.up
            .iter()
            .chain(self.down.iter())
            .flatten()
            .copied()
            .fold(1.0, f32::max)
    }

    fn push_rates(&mut self, rates: TrafficRates) {
        if rates.up_bytes_per_sec.is_some() || rates.down_bytes_per_sec.is_some() {
            self.push_point(TrafficPoint {
                up: rates.up_bytes_per_sec,
                down: rates.down_bytes_per_sec,
            });
        }
    }
}

pub fn format_bytes_per_second(bytes: f32) -> String {
    const UNITS: [&str; 4] = ["B/s", "KB/s", "MB/s", "GB/s"];
    let mut value = bytes.max(0.0) as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else if value >= 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

/// Format an optional rate without presenting unavailable data as a real zero.
pub fn format_optional_bytes_per_second(bytes: Option<f32>) -> String {
    bytes.map_or_else(|| "未知".to_owned(), format_bytes_per_second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_sample_establishes_baseline() {
        let mut tracker = TrafficTracker::default();
        let rates = tracker.record(100, 200, 1);
        assert_eq!(rates, TrafficRates::default());
        assert!(rates.up_bytes_per_sec.is_none());
        assert!(rates.down_bytes_per_sec.is_none());
        assert!(tracker.is_empty());
        assert_eq!(tracker.points().count(), 0);
    }

    #[test]
    fn first_elapsed_sample_establishes_baseline() {
        let mut tracker = TrafficTracker::default();
        let rates = tracker.record_elapsed(100, 200, 1.5);
        assert_eq!(rates, TrafficRates::default());
        assert!(tracker.is_empty());
        assert_eq!(tracker.points().count(), 0);
    }

    #[test]
    fn calculates_rates_from_cumulative_counters() {
        let mut tracker = TrafficTracker::default();
        tracker.record(1_000, 2_000, 1);
        let rates = tracker.record(3_000, 10_000, 3);
        assert_eq!(rates.up_bytes_per_sec, Some(1_000.0));
        assert_eq!(rates.down_bytes_per_sec, Some(4_000.0));
        let points = tracker.points().collect::<Vec<_>>();
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].up, Some(1_000.0));
        assert_eq!(points[0].down, Some(4_000.0));
    }

    #[test]
    fn elapsed_rates_use_the_previous_counter_baseline() {
        let mut tracker = TrafficTracker::default();
        tracker.record_elapsed(1_000, 2_000, 1.5);
        let rates = tracker.record_elapsed(3_500, 10_000, 2.0);
        assert_eq!(rates.up_bytes_per_sec, Some(1_250.0));
        assert_eq!(rates.down_bytes_per_sec, Some(4_000.0));
        assert_eq!(tracker.points().count(), 1);
    }

    #[test]
    fn counter_reset_does_not_create_a_spike_or_history_point() {
        let mut tracker = TrafficTracker::default();
        tracker.record(9_000, 9_000, 1);
        let rates = tracker.record(10, 20, 2);
        assert_eq!(rates, TrafficRates::default());
        assert!(tracker.is_empty());

        let rates = tracker.record(30, 60, 4);
        assert_eq!(rates.up_bytes_per_sec, Some(10.0));
        assert_eq!(rates.down_bytes_per_sec, Some(20.0));
        let points = tracker.points().collect::<Vec<_>>();
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].up, Some(10.0));
        assert_eq!(points[0].down, Some(20.0));
    }

    #[test]
    fn elapsed_counter_reset_does_not_create_a_spike_or_history_point() {
        let mut tracker = TrafficTracker::default();
        tracker.record_elapsed(9_000, 9_000, 1.0);
        let rates = tracker.record_elapsed(10, 20, 2.0);
        assert_eq!(rates, TrafficRates::default());
        assert!(tracker.is_empty());

        let rates = tracker.record_elapsed(30, 60, 4.0);
        assert_eq!(rates.up_bytes_per_sec, Some(5.0));
        assert_eq!(rates.down_bytes_per_sec, Some(10.0));
        assert_eq!(tracker.points().count(), 1);
    }

    #[test]
    fn invalid_elapsed_intervals_stay_unknown_without_a_history_point() {
        for seconds in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, 0.05] {
            let mut tracker = TrafficTracker::default();
            tracker.record_elapsed(1_000, 2_000, 1.0);
            tracker.record_elapsed(1_100, 2_100, 1.0);
            let rates = tracker.record_elapsed(1_200, 2_200, seconds);
            assert_eq!(rates, TrafficRates::default(), "seconds={seconds}");
            assert_eq!(tracker.points().count(), 1);

            let rates = tracker.record_elapsed(1_300, 2_300, 0.1);
            assert_eq!(rates.up_bytes_per_sec, Some(1_000.0));
            assert_eq!(rates.down_bytes_per_sec, Some(1_000.0));
            assert_eq!(tracker.points().count(), 2);
        }
    }

    #[test]
    fn explicit_unknown_sample_keeps_a_gap_in_history() {
        let mut tracker = TrafficTracker::default();
        tracker.record(1_000, 2_000, 1);
        tracker.record(3_000, 4_000, 2);
        tracker.push_point(TrafficPoint {
            up: None,
            down: None,
        });
        tracker.record(5_000, 8_000, 3);

        let points = tracker.points().collect::<Vec<_>>();
        assert_eq!(points.len(), 3);
        assert_eq!(points[0].up, Some(2_000.0));
        assert_eq!(points[0].down, Some(2_000.0));
        assert_eq!(
            points[1],
            TrafficPoint {
                up: None,
                down: None
            }
        );
        assert_eq!(points[2].up, Some(2_000.0));
        assert_eq!(points[2].down, Some(4_000.0));
        assert_eq!(tracker.peak(), 4_000.0);
    }

    #[test]
    fn history_is_bounded() {
        let mut tracker = TrafficTracker::default();
        for index in 0..(MAX_SAMPLES + 10) as u64 {
            tracker.record(index, index, index);
        }
        assert_eq!(tracker.points().count(), MAX_SAMPLES);
    }

    #[test]
    fn formats_rates_in_binary_units() {
        assert_eq!(format_bytes_per_second(512.0), "512 B/s");
        assert_eq!(format_bytes_per_second(1_536.0), "1.50 KB/s");
        assert_eq!(format_bytes_per_second(1_048_576.0), "1.00 MB/s");
    }

    #[test]
    fn formats_unknown_rates_as_unknown() {
        assert_eq!(format_optional_bytes_per_second(None), "未知");
        assert_eq!(format_optional_bytes_per_second(Some(0.0)), "0.00 B/s");
        assert_eq!(format_optional_bytes_per_second(Some(1_536.0)), "1.50 KB/s");
    }
}
