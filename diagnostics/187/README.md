# Issue187 isolated dispatch diagnostic

This branch is temporary diagnostic evidence, not a production dependency update.
It retains the original opt-in RETRO_FETCHER_TRACE_ACTIVITY=1 switch.

UPSTREAM-SOURCE.json records the pristine crates.io archive and every original
file. The archive SHA256 was verified against the existing application Cargo.lock,
and each unpacked registry file was compared byte-for-byte with that archive
before copying. The registry was not modified. The preceding pristine-copy Git
commit makes the actual instrumentation delta separately reviewable.

Only src/dispatcher.rs and the new src/activity_dispatch_trace.rs differ from
the copied backend. With tracing disabled, the original main-queue trampoline
path is used. With tracing enabled, a small owned envelope records enqueue,
callback entry, and callback exit, then invokes that same original trampoline.
The queue, priority, runnable, scheduler, timers, wakeups, and app task lifecycle
are unchanged. Envelopes contain an opaque runnable pointer plus sequence/time;
no pointer values, collection data, paths, errors, credentials, or payloads are
logged. Callback records are capped at16384; application records remain capped
at2048. The trace-start wall time aligns the two monotonic clocks.

The existing sampled application records now include total root render calls
and a classified current runloop mode. Their deltas distinguish continuous
rendering from an apparently live spinner updated once per second.

Inspect both streams without sampling/attaching to the process until the
measurement interval has ended: sampling previously coincided with recovery.
Preserve native screenshots and input timestamps separately. A successful
diagnostic control is not a production fix.

The original4096 callback-record budget was exhausted during normal native
picker setup before Retry. The16384 cap preserves that setup plus the critical
run while retaining a finite diagnostic log; queue behavior is unchanged.
