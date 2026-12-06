use std::collections::VecDeque;
use std::time::{Duration, Instant};

const HISTORY_LIMIT: usize = 60;

#[derive(Clone, Default)]
pub(crate) struct TransferHistory {
    pub(crate) bytes_received: u64,
    pub(crate) samples: VecDeque<RateSample>,
    pub(crate) peak_bytes_per_second: Option<u64>,
    interval: Option<(Instant, u64)>,
}

#[derive(Clone, Copy)]
pub(crate) struct RateSample {
    pub(crate) elapsed: Duration,
    pub(crate) bytes_per_second: u64,
}

impl TransferHistory {
    pub(crate) fn start(&mut self, now: Instant) {
        self.interval = Some((now, self.bytes_received));
    }

    pub(crate) fn observe(&mut self, previous: Option<u64>, received: u64) {
        // The first observation may be a saved offset or a completed cache hit.
        if let Some(previous) = previous {
            self.bytes_received = self
                .bytes_received
                .saturating_add(received.saturating_sub(previous));
        }
    }

    pub(crate) fn sample(&mut self, started: Instant, now: Instant, finished: bool) -> bool {
        let Some((baseline, previous)) = self.interval else {
            return false;
        };
        let interval = now.saturating_duration_since(baseline);
        let bytes = self.bytes_received.saturating_sub(previous);
        if interval < Duration::from_secs(1) && (!finished || bytes == 0 || interval.is_zero()) {
            return false;
        }
        let rate = u128::from(bytes) * 1_000_000_000 / interval.as_nanos();
        let rate = u64::try_from(rate).unwrap_or(u64::MAX);
        self.peak_bytes_per_second = Some(self.peak_bytes_per_second.unwrap_or(0).max(rate));
        if self.samples.len() == HISTORY_LIMIT {
            self.samples.pop_front();
        }
        self.samples.push_back(RateSample {
            elapsed: now.saturating_duration_since(started),
            bytes_per_second: rate,
        });
        self.interval = Some((now, self.bytes_received));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_files_and_waits_share_one_measured_history() {
        let start = Instant::now();
        let mut history = TransferHistory::default();
        history.start(start);
        history.observe(None, 1024);
        history.observe(Some(1024), 1536);
        history.observe(None, 0);
        history.observe(Some(0), 256);
        assert!(history.sample(start, start + Duration::from_secs(1), false));
        assert_eq!(history.samples[0].bytes_per_second, 768);
        assert_eq!(history.bytes_received, 768);
        history.observe(None, 4096);
        assert!(history.sample(start, start + Duration::from_secs(2), false));
        assert_eq!(history.samples[1].bytes_per_second, 0);
        assert_eq!(history.samples[1].elapsed.as_secs(), 2);
        history.observe(Some(4096), 4104);
        assert!(history.sample(start, start + Duration::from_millis(2500), true));
        assert_eq!(history.samples[2].bytes_per_second, 16);
    }

    #[test]
    fn history_retains_only_recent_samples() {
        let start = Instant::now();
        let mut history = TransferHistory::default();
        history.start(start);
        history.observe(Some(0), 4096);
        for second in 1..=70 {
            assert!(history.sample(start, start + Duration::from_secs(second), false));
        }
        assert_eq!(history.samples.len(), HISTORY_LIMIT);
        assert_eq!(history.samples.front().unwrap().elapsed.as_secs(), 11);
        assert_eq!(history.samples.back().unwrap().elapsed.as_secs(), 70);
        assert!(
            history
                .samples
                .iter()
                .all(|sample| sample.bytes_per_second == 0)
        );
        assert_eq!(history.peak_bytes_per_second, Some(4096));
    }
}
