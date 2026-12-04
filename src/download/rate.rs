use std::time::{Duration, Instant};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
const STALE_AFTER: Duration = Duration::from_secs(3);

/// An estimate based on newly transferred bytes during a recent sampling interval.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransferRate {
    bytes_per_second: u64,
    sampled_at: Instant,
}

impl TransferRate {
    pub fn bytes_per_second(self) -> u64 {
        self.bytes_per_second
    }

    pub fn is_current(self, now: Instant) -> bool {
        now.saturating_duration_since(self.sampled_at) < STALE_AFTER
    }

    pub fn eta(self, received: u64, total: Option<u64>) -> Option<Duration> {
        let remaining = total?.checked_sub(received)?;
        (remaining > 0).then(|| Duration::from_secs(remaining.div_ceil(self.bytes_per_second)))
    }
}

#[derive(Clone, Copy)]
struct Observation {
    received: u64,
    at: Instant,
}

#[derive(Default)]
pub(super) struct RateMeter {
    last_advance: Option<Observation>,
    baseline: Option<Observation>,
    latest: Option<TransferRate>,
}

impl RateMeter {
    pub(super) fn observe(&mut self, received: u64, now: Instant) -> Option<TransferRate> {
        let observation = Observation { received, at: now };
        let Some(last) = self.last_advance else {
            // The first report can include a saved offset or a completed cache entry.
            self.reset(observation);
            return None;
        };
        if received == last.received {
            self.latest = self.latest.filter(|sample| sample.is_current(now));
            return self.latest;
        }
        if received < last.received || now.saturating_duration_since(last.at) >= STALE_AFTER {
            self.reset(observation);
            return None;
        }
        self.last_advance = Some(observation);
        let baseline = self.baseline.get_or_insert(last);
        let elapsed = now.saturating_duration_since(baseline.at);
        if elapsed >= SAMPLE_INTERVAL {
            let bytes = u128::from(received - baseline.received);
            let rate = bytes * 1_000_000_000 / elapsed.as_nanos();
            self.latest =
                u64::try_from(rate)
                    .ok()
                    .filter(|rate| *rate != 0)
                    .map(|bytes_per_second| TransferRate {
                        bytes_per_second,
                        sampled_at: now,
                    });
            *baseline = observation;
        }
        self.latest
    }

    fn reset(&mut self, observation: Observation) {
        self.last_advance = Some(observation);
        self.baseline = Some(observation);
        self.latest = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_tracks_new_bytes_and_needs_a_total_for_eta() {
        let t = Instant::now();
        let mut meter = RateMeter::default();
        assert_eq!(meter.observe(8_000, t), None);
        assert_eq!(meter.observe(8_200, t + Duration::from_millis(500)), None);
        let slow = meter.observe(8_600, t + Duration::from_secs(1)).unwrap();
        assert_eq!(slow.bytes_per_second(), 600);
        assert_eq!(slow.eta(8_600, Some(9_801)), Some(Duration::from_secs(3)));
        assert_eq!(slow.eta(8_600, None), None);
        assert_eq!(slow.eta(8_600, Some(8_600)), None);
        assert_eq!(slow.eta(8_600, Some(8_599)), None);
        let fast = meter.observe(10_000, t + Duration::from_secs(2)).unwrap();
        assert_eq!(fast.bytes_per_second(), 1_400);
    }

    #[test]
    fn rollback_and_idle_gap_require_fresh_samples() {
        let t = Instant::now();
        let mut meter = RateMeter::default();
        meter.observe(3_000, t);
        let first = meter.observe(4_000, t + Duration::from_secs(1)).unwrap();
        assert!(first.is_current(t + Duration::from_secs(3)));
        assert!(!first.is_current(t + Duration::from_secs(4)));
        assert_eq!(meter.observe(4_100, t + Duration::from_secs(5)), None);
        let restarted = meter.observe(4_600, t + Duration::from_secs(6)).unwrap();
        assert_eq!(restarted.bytes_per_second(), 500);
        assert_eq!(meter.observe(0, t + Duration::from_secs(7)), None);
        let restarted = meter.observe(800, t + Duration::from_secs(8)).unwrap();
        assert_eq!(restarted.bytes_per_second(), 800);
    }

    #[test]
    fn a_complete_cache_and_stationary_callbacks_never_invent_a_rate() {
        let t = Instant::now();
        let mut meter = RateMeter::default();
        assert_eq!(meter.observe(8_000, t), None);
        assert_eq!(meter.observe(8_000, t + Duration::from_secs(1)), None);
        assert_eq!(meter.observe(8_000, t + Duration::from_secs(4)), None);
    }
}
