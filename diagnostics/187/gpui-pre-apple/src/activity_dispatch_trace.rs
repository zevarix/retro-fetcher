//! Temporary issue187 evidence. No wakeups, timers, priorities, or queue changes.
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const MAX_RECORDS: u64 = 16_384;
static TRACE: OnceLock<Option<Trace>> = OnceLock::new();

struct Trace {
    started: Instant,
    records: AtomicU64,
    queued: AtomicU64,
    entered: AtomicU64,
    finished: AtomicU64,
}

struct Pending {
    context: *mut c_void,
    id: u64,
    enqueued: Instant,
}

fn trace() -> Option<&'static Trace> {
    TRACE
        .get_or_init(|| {
            (std::env::var_os("RETRO_FETCHER_TRACE_ACTIVITY").as_deref()
                == Some(std::ffi::OsStr::new("1")))
            .then(|| {
                let started = Instant::now();
                let unix_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |elapsed| elapsed.as_millis());
                eprintln!("RF187D event=trace-start unix_ms={unix_ms}");
                Trace {
                    started,
                    records: AtomicU64::new(0),
                    queued: AtomicU64::new(0),
                    entered: AtomicU64::new(0),
                    finished: AtomicU64::new(0),
                }
            })
        })
        .as_ref()
}

fn record(trace: &Trace, event: &'static str, id: u64, duration_us: u128) {
    let sequence = trace.records.fetch_add(1, Ordering::Relaxed);
    if sequence < MAX_RECORDS {
        eprintln!(
            "RF187D seq={sequence} t_ms={} event={event} id={id} duration_us={duration_us} queued={} entered={} finished={}",
            trace.started.elapsed().as_millis(),
            trace.queued.load(Ordering::Relaxed),
            trace.entered.load(Ordering::Relaxed),
            trace.finished.load(Ordering::Relaxed),
        );
    } else if sequence == MAX_RECORDS {
        eprintln!("RF187D event=trace-limit records={MAX_RECORDS}");
    }
}

/// Owns only the diagnostic envelope; the original runnable remains opaque.
pub(super) fn wrap(context: *mut c_void) -> Option<*mut c_void> {
    let trace = trace()?;
    let id = trace.queued.fetch_add(1, Ordering::Relaxed) + 1;
    let pending = Box::new(Pending {
        context,
        id,
        enqueued: Instant::now(),
    });
    record(trace, "main-enqueue", id, 0);
    Some(Box::into_raw(pending).cast())
}

pub(super) extern "C" fn run(context: *mut c_void) {
    // SAFETY: dispatch_on_main_thread submits this function only with an
    // envelope returned by wrap. GCD calls it once on the same main queue as
    // the original trampoline, so this uniquely takes back the allocation.
    let pending = unsafe { Box::from_raw(context.cast::<Pending>()) };
    let trace = trace().expect("diagnostic envelopes require enabled tracing");
    let started = Instant::now();
    trace.entered.fetch_add(1, Ordering::Relaxed);
    record(
        trace,
        "main-enter",
        pending.id,
        pending.enqueued.elapsed().as_micros(),
    );
    super::trampoline(pending.context);
    trace.finished.fetch_add(1, Ordering::Relaxed);
    record(
        trace,
        "main-exit",
        pending.id,
        started.elapsed().as_micros(),
    );
}
