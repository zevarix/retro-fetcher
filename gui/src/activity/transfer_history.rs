use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use retro_fetcher::application::{TorrentBatchState, TorrentBatchStats};

const HISTORY_LIMIT: usize = 60;
const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
pub(super) const FRESH_FOR: Duration = Duration::from_secs(3);

#[derive(Clone, Default)]
pub(crate) struct TransferHistory {
    pub(crate) bytes_received: u64,
    pub(crate) samples: VecDeque<RateSample>,
    pub(crate) peak_bytes_per_second: Option<u64>,
    started: Option<Instant>,
    sources: HashMap<Source, SourceRate>,
    aggregate: Option<AggregateRate>,
    last_boundary: Option<Instant>,
}

#[derive(Clone, Copy)]
pub(crate) struct RateSample {
    pub(crate) elapsed: Duration,
    pub(crate) bytes_per_second: u64,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Source {
    Direct,
    Torrent(usize),
}

#[derive(Clone, Copy, Default)]
struct SourceRate {
    active: bool,
    last: Option<(Instant, u64)>,
    baseline: Option<(Instant, u64)>,
    rate: Option<Measurement>,
}

#[derive(Clone, Copy)]
struct Measurement {
    start: Instant,
    end: Instant,
    bytes: u64,
}

#[derive(Clone, Copy)]
struct AggregateRate {
    oldest: Instant,
    bytes_per_second: u64,
}

impl SourceRate {
    fn reset(&mut self, received: u64, at: Instant) {
        self.last = Some((at, received));
        self.baseline = self.last;
        self.rate = None;
    }

    fn observe(&mut self, received: u64, at: Instant) {
        let Some((last_at, previous)) = self.last else {
            self.reset(received, at);
            return;
        };
        if at <= last_at {
            return;
        }
        // A long gap does not locate the traffic within that interval. Keep the
        // bytes, but require new observations before claiming a current rate.
        if received < previous || at.duration_since(last_at) >= FRESH_FOR {
            self.reset(received, at);
            return;
        }
        self.last = Some((at, received));
        let (baseline, bytes) = self.baseline.unwrap_or((last_at, previous));
        let interval = at.duration_since(baseline);
        if interval >= FRESH_FOR {
            self.reset(received, at);
        } else if interval >= SAMPLE_INTERVAL {
            self.rate = Some(Measurement {
                start: baseline,
                end: at,
                bytes: received.saturating_sub(bytes),
            });
            self.baseline = self.last;
        }
    }

    fn current(&self, now: Instant) -> Option<Measurement> {
        let rate = self.rate?;
        now.checked_duration_since(rate.end)
            .filter(|age| *age < FRESH_FOR)
            .map(|_| rate)
    }
}

impl TransferHistory {
    pub(crate) fn start(&mut self, now: Instant) {
        self.started = Some(now);
    }

    /// Direct progress callbacks are synchronous with the transfer producer.
    /// Their timestamp is captured before taking the Activity buffer lock.
    pub(crate) fn observe(&mut self, previous: Option<u64>, received: u64, observed_at: Instant) {
        let source = self.sources.entry(Source::Direct).or_default();
        source.active = true;
        if source.last.is_none() {
            source.reset(0, observed_at);
        }
        if let Some(previous) = previous {
            let bytes = received.saturating_sub(previous);
            self.bytes_received = self.bytes_received.saturating_add(bytes);
            // One direct-traffic clock spans short files, while each row's
            // first callback excludes its saved offset or complete cache hit.
            let total = source
                .last
                .map_or(0, |(_, bytes)| bytes)
                .saturating_add(bytes);
            source.observe(total, observed_at);
            if source.rate.is_none() {
                self.aggregate = None;
            }
            self.record(observed_at);
        }
    }

    pub(crate) fn finish_direct(&mut self) {
        if let Some(source) = self.sources.get_mut(&Source::Direct) {
            source.active = false;
        }
    }

    pub(crate) fn observe_torrent(
        &mut self,
        group: usize,
        previous: Option<TorrentBatchStats>,
        stats: TorrentBatchStats,
    ) {
        self.bytes_received = self.bytes_received.saturating_add(
            stats
                .downloaded_this_run
                .saturating_sub(previous.map_or(0, |sample| sample.downloaded_this_run)),
        );
        let key = Source::Torrent(group);
        if !self.sources.contains_key(&key) {
            self.aggregate = None;
        }
        let source = self.sources.entry(key).or_default();
        source.active = true;
        if let Some(at) = stats.observed_at {
            source.observe(stats.downloaded_this_run, at);
            if source.rate.is_none() {
                self.aggregate = None;
            }
            self.record(at);
        } else {
            source.rate = None;
            self.aggregate = None;
        }
        if matches!(
            stats.state,
            TorrentBatchState::Finished | TorrentBatchState::Retry | TorrentBatchState::Stopped
        ) {
            self.sources.remove(&key);
            self.aggregate = None;
        }
    }

    /// An aggregate is known only while every active transfer has a recent
    /// source observation. A missing observation is not a measured zero.
    pub(crate) fn current_rate(&self, now: Instant) -> Option<u64> {
        let aggregate = self.aggregate?;
        let mut active = self
            .sources
            .values()
            .filter(|source| source.active)
            .peekable();
        active.peek()?;
        if active.any(|source| source.current(now).is_none()) {
            return None;
        }
        now.checked_duration_since(aggregate.oldest)
            .filter(|age| *age < FRESH_FOR)
            .map(|_| aggregate.bytes_per_second)
    }

    fn record(&mut self, observed_at: Instant) {
        let Some(started) = self.started else {
            return;
        };
        let mut first = observed_at;
        let mut last = started;
        let mut oldest = observed_at;
        let mut bytes = 0_u128;
        let mut count = 0;
        for source in self.sources.values().filter(|source| source.active) {
            let Some(measurement) = source.current(observed_at) else {
                return;
            };
            if self
                .last_boundary
                .is_some_and(|last| measurement.end <= last)
            {
                return;
            }
            first = first.min(measurement.start);
            last = last.max(measurement.end);
            oldest = oldest.min(measurement.end);
            bytes += u128::from(measurement.bytes);
            count += 1;
        }
        if count == 0 {
            return;
        }
        let Some(interval) = last
            .checked_duration_since(first)
            .filter(|span| !span.is_zero())
        else {
            return;
        };
        // Concurrent workers deliver at different times. Wait until each source
        // advances, then average its measured bytes over the encompassing source
        // interval. Summing rates from mismatched intervals can fabricate a peak.
        let rate = u64::try_from(bytes * 1_000_000_000 / interval.as_nanos()).unwrap_or(u64::MAX);
        self.aggregate = Some(AggregateRate {
            oldest,
            bytes_per_second: rate,
        });
        self.last_boundary = Some(last);
        self.peak_bytes_per_second = Some(self.peak_bytes_per_second.unwrap_or(0).max(rate));
        let elapsed = last.saturating_duration_since(started);
        if let Some(previous) = self.samples.back() {
            let Some(interval) = elapsed.checked_sub(previous.elapsed) else {
                return;
            };
            if interval < SAMPLE_INTERVAL {
                return;
            }
            // Do not connect a line across an interval with unavailable data.
            if interval >= FRESH_FOR {
                self.samples.clear();
            }
        }
        if self.samples.len() == HISTORY_LIMIT {
            self.samples.pop_front();
        }
        self.samples.push_back(RateSample {
            elapsed,
            bytes_per_second: rate,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(at: Instant, bytes: u64) -> TorrentBatchStats {
        TorrentBatchStats {
            state: TorrentBatchState::Downloading,
            observed_at: Some(at),
            received: bytes,
            total: 1_000_000,
            downloaded_this_run: bytes,
            down_bytes_per_second: 1_000,
            up_bytes_per_second: 0,
            connected: 2,
            seeders: 1,
        }
    }

    #[test]
    fn delayed_delivery_preserves_source_time_without_a_peak_or_zero_from_the_gap() {
        let start = Instant::now();
        let mut history = TransferHistory::default();
        history.start(start);
        let initial = stats(start, 0);
        let first = stats(start + Duration::from_secs(1), 1_000);
        let delayed = stats(start + Duration::from_secs(2), 2_000);
        history.observe_torrent(0, None, initial);
        history.observe_torrent(0, Some(initial), first);
        // This observation arrives only after a completion consumer was held.
        // Its timestamp remains the engine's second, not the delivery time.
        history.observe_torrent(0, Some(first), delayed);
        let delivery = start + Duration::from_secs(62);
        assert_eq!(history.current_rate(delivery), None);
        assert_eq!(history.bytes_received, 2_000);
        assert_eq!(history.samples.back().unwrap().elapsed.as_secs(), 2);
        assert_eq!(history.peak_bytes_per_second, Some(1_000));
        assert_eq!(history.samples.len(), 2);

        let catchup = stats(delivery, 62_000);
        history.observe_torrent(0, Some(delayed), catchup);
        assert_eq!(history.bytes_received, 62_000);
        assert_eq!(history.current_rate(delivery), None);
        assert_eq!(history.peak_bytes_per_second, Some(1_000));
        let fresh = stats(delivery + Duration::from_secs(1), 63_000);
        history.observe_torrent(0, Some(catchup), fresh);
        assert_eq!(
            history.current_rate(delivery + Duration::from_secs(1)),
            Some(1_000)
        );
        assert_eq!(history.samples.len(), 1);
        assert_eq!(history.samples[0].elapsed.as_secs(), 63);

        let stationary = stats(delivery + Duration::from_secs(2), 63_000);
        history.observe_torrent(0, Some(fresh), stationary);
        assert_eq!(
            history.current_rate(delivery + Duration::from_secs(2)),
            Some(0)
        );
        assert_eq!(
            history.current_rate(delivery + Duration::from_secs(5)),
            None
        );
        assert_eq!(history.samples.back().unwrap().bytes_per_second, 0);
        assert_eq!(history.peak_bytes_per_second, Some(1_000));
    }

    #[test]
    fn shared_transfers_count_once_and_require_fresh_observations_for_the_total() {
        let start = Instant::now();
        let mut history = TransferHistory::default();
        history.start(start);
        let a0 = stats(start, 0);
        let b0 = stats(start, 0);
        history.observe_torrent(0, None, a0);
        history.observe_torrent(1, None, b0);
        let a1 = stats(start + Duration::from_secs(1), 1_000);
        let b1 = stats(start + Duration::from_secs(1), 2_000);
        history.observe_torrent(0, Some(a0), a1);
        assert_eq!(history.current_rate(start + Duration::from_secs(1)), None);
        history.observe_torrent(1, Some(b0), b1);
        history.observe_torrent(1, Some(b1), b1);
        assert_eq!(history.bytes_received, 3_000);
        assert_eq!(
            history.current_rate(start + Duration::from_secs(1)),
            Some(3_000)
        );
        assert_eq!(history.peak_bytes_per_second, Some(3_000));

        let a4 = stats(start + Duration::from_secs(4), 4_000);
        history.observe_torrent(0, Some(a1), a4);
        assert_eq!(history.current_rate(start + Duration::from_secs(4)), None);
        let finished = TorrentBatchStats {
            state: TorrentBatchState::Finished,
            observed_at: None,
            ..b1
        };
        history.observe_torrent(1, Some(b1), finished);
        assert_eq!(history.bytes_received, 6_000);
        assert_eq!(history.peak_bytes_per_second, Some(3_000));
    }

    #[test]
    fn short_direct_files_share_a_clock_without_counting_saved_offsets() {
        let start = Instant::now();
        let mut history = TransferHistory::default();
        history.start(start);
        for file in 0..8 {
            let at = start + Duration::from_millis(file * 200);
            history.observe(None, 8_000, at);
            history.observe(Some(8_000), 8_256, at + Duration::from_millis(100));
            history.finish_direct();
        }
        assert_eq!(history.bytes_received, 2_048);
        assert!(history.peak_bytes_per_second.is_some_and(|rate| rate > 0));
        assert_eq!(history.current_rate(start + Duration::from_secs(2)), None);
    }

    #[test]
    fn direct_cache_offsets_do_not_count_as_traffic_and_peak_outlives_recent_samples() {
        let start = Instant::now();
        let mut history = TransferHistory::default();
        history.start(start);
        history.observe(None, 8_000, start);
        history.observe(Some(8_000), 12_096, start + Duration::from_secs(1));
        assert_eq!(history.bytes_received, 4_096);
        assert_eq!(history.peak_bytes_per_second, Some(4_096));
        for second in 2..=70 {
            history.observe(Some(12_096), 12_096, start + Duration::from_secs(second));
        }
        assert_eq!(history.samples.len(), HISTORY_LIMIT);
        assert_eq!(history.samples.front().unwrap().elapsed.as_secs(), 11);
        assert_eq!(history.peak_bytes_per_second, Some(4_096));
        history.finish_direct();
        history.observe(None, 100_000, start + Duration::from_secs(71));
        history.finish_direct();
        assert_eq!(history.bytes_received, 4_096);
        assert_eq!(history.current_rate(start + Duration::from_secs(71)), None);
        assert_eq!(history.peak_bytes_per_second, Some(4_096));
    }

    #[test]
    fn concurrent_rates_use_the_same_observation_window_in_either_arrival_order() {
        for reverse in [false, true] {
            let start = Instant::now();
            let mut history = TransferHistory::default();
            history.start(start);
            let zero = stats(start, 0);
            let a1 = stats(start + Duration::from_secs(1), 100);
            let b1 = stats(start + Duration::from_secs(1), 0);
            history.observe_torrent(0, None, zero);
            history.observe_torrent(1, None, zero);
            history.observe_torrent(0, Some(zero), a1);
            history.observe_torrent(1, Some(zero), b1);
            let a2 = stats(start + Duration::from_secs(2), 100);
            let b2 = stats(start + Duration::from_secs(2), 100);
            let updates = if reverse {
                [(1, b1, b2), (0, a1, a2)]
            } else {
                [(0, a1, a2), (1, b1, b2)]
            };
            for (group, previous, next) in updates {
                history.observe_torrent(group, Some(previous), next);
            }
            assert_eq!(
                history.current_rate(start + Duration::from_secs(2)),
                Some(100),
                "reverse {reverse}"
            );
            assert_eq!(
                history.samples.back().unwrap().bytes_per_second,
                100,
                "reverse {reverse}"
            );
            assert_eq!(
                history.peak_bytes_per_second,
                Some(100),
                "reverse {reverse}"
            );
            assert_eq!(history.bytes_received, 200, "reverse {reverse}");
        }
    }

    #[test]
    fn offset_source_intervals_use_an_encompassing_average_not_a_sum_of_rates() {
        let start = Instant::now();
        let mut history = TransferHistory::default();
        history.start(start);
        let a0 = stats(start, 0);
        let b0 = stats(start + Duration::from_millis(500), 0);
        history.observe_torrent(0, None, a0);
        history.observe_torrent(1, None, b0);
        let a1 = stats(start + Duration::from_secs(1), 100);
        let b1 = stats(start + Duration::from_millis(1500), 100);
        history.observe_torrent(0, Some(a0), a1);
        history.observe_torrent(1, Some(b0), b1);
        // 200 observed bytes over the union [0, 1.5s], not 100/s + 100/s.
        assert_eq!(
            history.current_rate(start + Duration::from_millis(1500)),
            Some(133)
        );
        assert_eq!(history.peak_bytes_per_second, Some(133));
        assert_eq!(history.bytes_received, 200);
        assert_eq!(history.current_rate(start + Duration::from_secs(4)), None);
    }
}
