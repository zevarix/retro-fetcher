//! Thread-local counters for owned sharing work measurements; absent from shipping builds.

use std::cell::Cell;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct SharingWork {
    pub(crate) plan_opens: usize,
    pub(crate) fingerprint_reads: usize,
    pub(crate) receipt_scans: usize,
    pub(crate) backpressured_registrations: usize,
    pub(crate) admission_wait: Duration,
}

thread_local! {
    static SHARING: Cell<SharingWork> = const { Cell::new(SharingWork {
        plan_opens: 0, fingerprint_reads: 0, receipt_scans: 0,
        backpressured_registrations: 0, admission_wait: Duration::ZERO,
    }) };
}

pub(crate) fn record(update: impl FnOnce(&mut SharingWork)) {
    SHARING.with(|state| {
        let mut work = state.get();
        update(&mut work);
        state.set(work);
    });
}

pub(crate) fn take() -> SharingWork {
    SHARING.with(|state| state.replace(SharingWork::default()))
}
