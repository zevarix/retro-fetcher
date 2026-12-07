//! Temporary, opt-in #187 lifecycle diagnostics. Never records user content.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{FetcherWindow, Work};

const MAX_RECORDS: u64 = 2_048;
static TRACE: OnceLock<Option<Trace>> = OnceLock::new();

struct Trace {
    started: Instant,
    records: AtomicU64,
    tasks: AtomicU64,
    observer_second: AtomicU64,
    render_second: AtomicU64,
    renders: AtomicU64,
    stop_animations: bool,
    animation_stop_applied: AtomicBool,
    render_state: Mutex<Option<RenderState>>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct RenderState {
    operation: Option<u64>,
    work: Option<std::mem::Discriminant<Work>>,
    started: bool,
    downloading: bool,
}

fn trace() -> Option<&'static Trace> {
    TRACE
        .get_or_init(|| {
            (std::env::var_os("RETRO_FETCHER_TRACE_ACTIVITY").as_deref()
                == Some(std::ffi::OsStr::new("1")))
            .then(|| Trace {
                started: Instant::now(),
                records: AtomicU64::new(0),
                tasks: AtomicU64::new(0),
                observer_second: AtomicU64::new(0),
                render_second: AtomicU64::new(0),
                renders: AtomicU64::new(0),
                stop_animations: std::env::var_os("RETRO_FETCHER_TRACE_STOP_ANIMATIONS").as_deref()
                    == Some(std::ffi::OsStr::new("1")),
                animation_stop_applied: AtomicBool::new(false),
                render_state: Mutex::new(None),
            })
        })
        .as_ref()
}

pub(super) fn record(event: &'static str, fields: fmt::Arguments<'_>) {
    let Some(trace) = trace() else {
        return;
    };
    let sequence = trace.records.fetch_add(1, Ordering::Relaxed);
    if sequence < MAX_RECORDS {
        eprintln!(
            "RF187 seq={sequence} t_ms={} event={event} {fields}",
            trace.started.elapsed().as_millis()
        );
    } else if sequence == MAX_RECORDS {
        eprintln!("RF187 event=trace-limit records={MAX_RECORDS}");
    }
}

pub(super) fn next_task() -> u64 {
    trace().map_or(0, |trace| trace.tasks.fetch_add(1, Ordering::Relaxed) + 1)
}

pub(super) enum Sample {
    Observer,
    Render,
}

/// One record group per second; no timer, wakeup, notification or I/O is added.
pub(super) fn sample(kind: Sample) -> bool {
    let Some(trace) = trace() else {
        return false;
    };
    let second = trace.started.elapsed().as_secs() + 1;
    let previous = match kind {
        Sample::Observer => &trace.observer_second,
        Sample::Render => &trace.render_second,
    };
    previous.swap(second, Ordering::Relaxed) != second
}

pub(super) struct TaskLifetime {
    id: u64,
    role: &'static str,
}

impl TaskLifetime {
    pub(super) fn new(id: u64, role: &'static str) -> Self {
        record("task-poll", format_args!("task={id} role={role}"));
        Self { id, role }
    }
}

impl Drop for TaskLifetime {
    fn drop(&mut self) {
        record(
            "task-drop",
            format_args!("task={} role={}", self.id, self.role),
        );
    }
}

impl FetcherWindow {
    /// Always capture lifecycle transitions, even when the terminal render
    /// shares a second with the last progress render.
    pub(super) fn trace_render(&self, cx: &mut gpui_kit::Context<Self>) {
        let Some(trace) = trace() else {
            return;
        };
        trace.renders.fetch_add(1, Ordering::Relaxed);
        if trace.stop_animations
            && matches!(self.work, Some(Work::Download { .. }))
            && self.batch_flow.is_downloading()
            && let Some(started) = self.started
            && started.elapsed() >= Duration::from_secs(12)
            && !trace.animation_stop_applied.swap(true, Ordering::Relaxed)
        {
            record(
                "diagnostic-animation-stop",
                format_args!(
                    "op={:?} busy_ms={} previous_reduced={}",
                    self.batch_flow.trace_operation(),
                    started.elapsed().as_millis(),
                    cx.reduce_motion(),
                ),
            );
            // This is an explicit diagnostic intervention in the existing
            // render callback. It changes only this process's motion state.
            // No timer, task, native input, or main-queue wakeup is added.
            cx.set_reduce_motion(true);
        }
        let state = RenderState {
            operation: self.batch_flow.trace_operation(),
            work: self.work.as_ref().map(std::mem::discriminant),
            started: self.started.is_some(),
            downloading: self.batch_flow.is_downloading(),
        };
        let changed = match trace.render_state.lock() {
            Ok(mut previous) => {
                let changed = previous.as_ref() != Some(&state);
                *previous = Some(state);
                changed
            }
            Err(_) => false,
        };
        if changed || sample(Sample::Render) {
            self.trace_lifecycle("root-render");
        }
    }

    pub(super) fn trace_lifecycle(&self, event: &'static str) {
        let Some(trace) = trace() else {
            return;
        };
        record(
            event,
            format_args!(
                "op={:?} work={:?} started={} elapsed={} live_elapsed={:?} batch_download={} batch_rev={} single_rev={} writer={} task_handle={} observer_handle={} renders={} runloop={}",
                self.batch_flow.trace_operation(),
                self.work.as_ref().map(|work| work.label(false)),
                self.started.is_some(),
                self.elapsed,
                self.started.map(|started| started.elapsed().as_secs()),
                self.batch_flow.is_downloading(),
                self.batch_flow.activity_revision,
                self.activity_revision,
                self.active_activity_writer.is_some(),
                self._task.is_some(),
                self._activity_task.is_some(),
                trace.renders.load(Ordering::Relaxed),
                run_loop_mode(),
            ),
        );
    }
}

#[cfg(target_os = "macos")]
fn run_loop_mode() -> &'static str {
    let Some(mode) = objc2_foundation::NSRunLoop::currentRunLoop().currentMode() else {
        return "none";
    };
    match mode.to_string().as_str() {
        "kCFRunLoopDefaultMode" | "NSDefaultRunLoopMode" => "default",
        "NSEventTrackingRunLoopMode" => "tracking",
        "NSModalPanelRunLoopMode" => "modal",
        _ => "other",
    }
}

#[cfg(not(target_os = "macos"))]
fn run_loop_mode() -> &'static str {
    "not-macos"
}
