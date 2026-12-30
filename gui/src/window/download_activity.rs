use std::path::Path;
use std::time::Instant;

use gpui_base::StyledExt;
use gpui_kit::component::chart::LineChart;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{RowOutcome, TorrentBatchState, TorrentDownloadStatus};

use crate::activity::{DownloadActivity, DownloadPhase, DownloadRow, QueuePhase};
use crate::review::display_text;

pub(super) fn render(activity: &DownloadActivity, folder: Option<&Path>, cx: &App) -> Div {
    let theme = cx.theme();
    let status = match activity.phase {
        DownloadPhase::Preparing | DownloadPhase::Transferring => activity
            .current
            .as_ref()
            .map_or("Preparing download", |row| {
                transfer_status(row, activity.phase)
            }),
        DownloadPhase::Verifying => activity
            .storage_progress
            .as_ref()
            .map_or("Verifying file", |progress| progress.phase.label()),
        DownloadPhase::Finalizing => activity
            .storage_progress
            .as_ref()
            .map_or("Checking workspace", |progress| progress.phase.label()),
        DownloadPhase::Finished if activity.review > 0 => "Needs review",
        DownloadPhase::Finished => "Download finished",
        DownloadPhase::Stopped => "Download stopped",
        DownloadPhase::Failed if activity.processed() == activity.rows => "Finished with failures",
        DownloadPhase::Failed => "Download stopped on error",
    };
    let done = activity.storage_progress.is_some()
        || matches!(
            activity.phase,
            DownloadPhase::Finalizing
                | DownloadPhase::Finished
                | DownloadPhase::Stopped
                | DownloadPhase::Failed
        );
    let processed = activity.processed();
    let remaining = activity.rows.saturating_sub(processed);
    let color = if activity.failed > 0 {
        theme.danger
    } else if activity.phase == DownloadPhase::Finished && activity.review == 0 {
        theme.success
    } else {
        theme.primary
    };

    v_flex()
        .min_w_0()
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius)
        .p_4()
        .gap_3()
        .child(
            h_flex()
                .justify_between()
                .gap_3()
                .child(div().text_lg().font_bold().child(Text::new("download-queue-title".into(), "Download queue".into())))
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded(theme.radius)
                        .bg(theme.muted)
                        .font_semibold()
                        .child(Text::new("download-phase".into(), status.into())),
                ),
        )
        .when(activity.rows > 0, |panel| {
            panel.child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(div().font_semibold().child("Run progress"))
                            .child(
                                div().text_color(theme.muted_foreground).child(Text::new(
                                    "download-run-summary".into(),
                                    format!("{processed} of {} files processed", activity.rows).into(),
                                )),
                            ),
                    )
                    .child(
                        Progress::new("download-run-rows")
                            .with_size(px(8.))
                            .accessibility_label("Download run progress")
                            .color(color)
                            .value(pct(processed as u64, activity.rows as u64)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(metric("Verified", activity.verified, cx))
                            .child(metric("Needs review", activity.review, cx))
                            .child(metric("Failed", activity.failed, cx))
                            .child(metric("Skipped", activity.skipped, cx))
                            .child(metric("Remaining", remaining, cx)),
                    ),
            )
        })
        .when_some(
            activity.storage_progress.as_ref().filter(|_| {
                matches!(activity.phase, DownloadPhase::Verifying | DownloadPhase::Finalizing)
            }),
            |panel, progress| panel.child(super::storage::render_storage_progress(progress, cx)),
        )
        .child(render_history(activity, done, cx))
        .when_some(activity.current.as_ref(), |panel, row| {
            let fetching = !done
                && row.outcome.is_none()
                && activity.phase != DownloadPhase::Verifying;
            let verified = matches!(
                row.outcome,
                Some(RowOutcome::Verified | RowOutcome::AlreadyVerified)
            );
            let bytes = row.bytes.filter(|(_, total)| *total > 0);
            panel.child(
                v_flex()
                    .min_w_0()
                    .p_3()
                    .gap_2()
                    .bg(theme.muted)
                    .rounded(theme.radius)
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_3()
                            .child(div().min_w_0().truncate().font_bold().child(display_text(&row.name)))
                            .child(div().flex_shrink_0().text_color(theme.muted_foreground).child(format!("Plan row {}", row.index)))
                            .when_some(row.outcome, |line, outcome| {
                                line.child(
                                    div()
                                        .flex_shrink_0()
                                        .font_semibold()
                                        .text_color(if verified { theme.success } else { theme.muted_foreground })
                                        .child(download_outcome_label(outcome)),
                                )
                            }),
                    )
                    .when(!done, |panel| {
                        panel.when_some(row.source.as_ref(), |panel, source| {
                            panel.child(div().truncate().text_color(theme.muted_foreground).child(display_text(source)))
                        })
                    })
                    .when(fetching, |panel| {
                        panel
                            .when_some(bytes, |panel, (received, total)| {
                                panel
                                    .child(
                                        Progress::new("current-download-bytes")
                                            .with_size(px(5.))
                                            .accessibility_label("Current file progress")
                                            .value(pct(received, total)),
                                    )
                                    .child(div().text_sm().child(format!(
                                        "{} / {}",
                                        format_bytes(received),
                                        format_bytes(total)
                                    )))
                            })
                            .when_some(row.torrent_status, |panel, status| {
                                if let TorrentDownloadStatus::Receiving { connected, seeders, connecting, .. } = status {
                                    panel.child(
                                        div().text_sm().child(Text::new(
                                            "torrent-peer-status".into(),
                                            format!("{connected} connected · {seeders} seeders · {connecting} connecting").into(),
                                        )),
                                    )
                                } else {
                                    panel
                                }
                            })
                    })
                    .when(verified, |panel| {
                        panel.when_some(row.expected_digest.as_ref(), |panel, (algorithm, digest)| {
                            panel.child(div().text_xs().text_color(theme.muted_foreground).whitespace_normal().child(Text::new(
                                "verified-file-digest".into(),
                                format!("Verified {algorithm} · {digest}").into(),
                            )))
                        })
                    }),
            )
        })
        .when_some(folder, |panel, folder| {
            panel.child(
                div().truncate().text_xs().text_color(theme.muted_foreground)
                    .child(format!("Workspace  {}", folder.display())),
            )
        })
}

pub(super) fn transfer_status(row: &DownloadRow, phase: DownloadPhase) -> &'static str {
    match row.torrent_status {
        Some(status) => QueuePhase::from_torrent(status).label(),
        None if phase == DownloadPhase::Transferring => "Downloading",
        None => "Preparing download",
    }
}

fn render_history(activity: &DownloadActivity, done: bool, cx: &App) -> Div {
    let history = &activity.history;
    let peak = history
        .samples
        .iter()
        .map(|sample| sample.bytes_per_second)
        .max();
    let current_rate = history.current_rate(Instant::now());
    let rate = if done {
        history.peak_bytes_per_second.map_or_else(
            || "No rate samples".into(),
            |rate| format!("Peak observed speed {}/s", format_bytes(rate)),
        )
    } else {
        current_rate.map_or_else(
            || "Current speed unavailable".into(),
            |rate| format!("{}/s", format_bytes(rate)),
        )
    };
    let eta = activity
        .current
        .as_ref()
        .filter(|row| row.outcome.is_none() && !done)
        .and_then(|row| {
            let (received, total) = row.bytes?;
            row.rate
                .filter(|rate| rate.is_current(Instant::now()))?
                .eta(received, (total > 0).then_some(total))
        });
    let scale = peak.unwrap_or(0);
    let (unit, divisor) = if scale >= 1024 * 1024 {
        ("MiB/s", 1024. * 1024.)
    } else if scale >= 1024 {
        ("KiB/s", 1024.)
    } else {
        ("B/s", 1.)
    };
    v_flex()
        .gap_2()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
        .p_3()
        .child(
            h_flex()
                .gap_3()
                .flex_wrap()
                .child(div().font_bold().child(Text::new(
                    "download-speed-history".into(),
                    "Download speed".into(),
                )))
                .child(
                    div()
                        .font_semibold()
                        .child(Text::new("current-transfer-speed".into(), rate.into())),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(Text::new(
                            "download-run-bytes".into(),
                            format!("{} received", format_bytes(history.bytes_received)).into(),
                        )),
                )
                .when_some(eta, |line, eta| {
                    line.child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(Text::new(
                                "current-transfer-eta".into(),
                                format!("File ETA {}", clock(eta.as_secs())).into(),
                            )),
                    )
                }),
        )
        .when_else(
            history.samples.len() >= 2 && (done || current_rate.is_some()),
            |panel| {
                let samples: Vec<_> = history.samples.iter().copied().collect();
                let first = samples[0].elapsed.as_secs();
                let last = samples
                    .last()
                    .map_or(first, |point| point.elapsed.as_secs());
                panel
                    .child(
                        div().h(px(84.)).child(
                            LineChart::new(samples)
                                .x(|sample| format!("{} ms", sample.elapsed.as_millis()))
                                .y(move |sample| sample.bytes_per_second as f64 / divisor)
                                .y_domain(0., (scale as f64 / divisor).max(1.))
                                .x_axis(false)
                                .stroke(cx.theme().primary)
                                .appear(false)
                                .interactive(false),
                        ),
                    )
                    .child(
                        h_flex()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .justify_between()
                            .child(format!("{} elapsed", clock(first)))
                            .child(Text::new(
                                "download-chart-scale".into(),
                                format!("{unit} · {} elapsed", clock(last)).into(),
                            )),
                    )
            },
            |panel| {
                panel.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if done {
                            "No transfer trend was measured."
                        } else if current_rate.is_some() {
                            "Collecting speed samples…"
                        } else {
                            "Recent speed unavailable"
                        }),
                )
            },
        )
}

pub(super) fn download_outcome_label(outcome: RowOutcome) -> &'static str {
    match outcome {
        RowOutcome::Unresolved => "No source selected",
        _ => outcome.label(),
    }
}

fn metric(label: &'static str, value: usize, cx: &App) -> Stateful<Div> {
    v_flex()
        .id(SharedString::from(format!("download-count-{label}")))
        .role(Role::Group)
        .aria_label(format!("{label} {value}"))
        .flex_1()
        .min_w_0()
        .rounded(cx.theme().radius)
        .bg(cx.theme().muted)
        .px_3()
        .py_2()
        .gap_1()
        .child(div().text_lg().font_bold().child(value.to_string()))
        .child(div().text_color(cx.theme().muted_foreground).child(label))
}

pub(super) fn clock(seconds: u64) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn pct(value: u64, total: u64) -> f32 {
    (value.min(total) as f64 / total as f64 * 100.) as f32
}

pub(super) fn format_bytes(bytes: u64) -> String {
    const UNITS: [(u64, &str); 4] = [
        (1 << 40, "TiB"),
        (1 << 30, "GiB"),
        (1 << 20, "MiB"),
        (1 << 10, "KiB"),
    ];
    if let Some((unit, label)) = UNITS.into_iter().find(|(unit, _)| bytes >= *unit) {
        format!("{:.1} {label}", bytes as f64 / unit as f64)
    } else {
        format!("{bytes} B")
    }
}

/// Show physical torrent progress separately from logical catalog outcomes.
/// At most three parent jobs are active; preparing phases have no invented percent.
pub(super) fn render_batch_progress(activity: &DownloadActivity, cx: &App) -> Div {
    let now = Instant::now();
    let active = activity.torrents.active_groups.iter().filter_map(|&index| {
        let group = activity.torrents.groups.get(index)?;
        Some((index, group, group.stats?))
    });
    v_flex()
        .min_w_0()
        .gap_2()
        .children(active.take(3).map(|(index, group, stats)| {
            let preparing = matches!(
                stats.state,
                TorrentBatchState::FindingMetadata | TorrentBatchState::CheckingFiles
            );
            let waiting =
                stats.state == TorrentBatchState::WaitingForPieces && group.has_current_stats(now);
            let color = if waiting {
                cx.theme().warning
            } else {
                cx.theme().primary
            };
            let label = super::torrent_activity::state_label(group, false, now);
            v_flex()
                .min_w_0()
                .gap_1()
                .text_xs()
                .child(
                    h_flex()
                        .min_w_0()
                        .gap_2()
                        .child(div().font_semibold().text_color(color).child(label))
                        .child(div().flex_1().min_w_0().truncate().child(
                            group.name.as_ref().map_or_else(
                                || format!("Torrent group {}", index + 1).into(),
                                |name| display_text(name),
                            ),
                        )),
                )
                .child(crate::busy::progress(
                    ("activity-parent-progress", index),
                    format!("Torrent group {}: {label}", index + 1),
                    (!preparing && stats.total > 0).then(|| pct(stats.received, stats.total)),
                    px(7.),
                    Some(color),
                    cx,
                ))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_normal()
                        .child(match stats.state {
                            TorrentBatchState::CheckingFiles => {
                                "Checking files on disk for reusable data.".to_owned()
                            }
                            TorrentBatchState::FindingMetadata => {
                                "Finding torrent metadata before checking local files.".to_owned()
                            }
                            _ => format!(
                                "{} · {}",
                                super::torrent_activity::checked_source_bytes(
                                    stats.received,
                                    stats.total
                                ),
                                super::torrent_activity::network_status(group, now)
                            ),
                        }),
                )
        }))
}

/// Compact telemetry for the bounded unified queue. Samples are the existing
/// physical-transfer history, not a sum of logical component rows.
pub(super) fn render_compact(activity: &DownloadActivity, local_progress: bool, cx: &App) -> Div {
    let history = &activity.history;
    let done = local_progress
        || matches!(
            activity.phase,
            DownloadPhase::Finalizing
                | DownloadPhase::Finished
                | DownloadPhase::Stopped
                | DownloadPhase::Failed
        );
    let peak = history
        .samples
        .iter()
        .map(|sample| sample.bytes_per_second)
        .max();
    let current_rate = history.current_rate(Instant::now());
    let rate = if done {
        history.peak_bytes_per_second.map_or_else(
            || "No speed samples".to_owned(),
            |rate| format!("Peak speed {}/s", format_bytes(rate)),
        )
    } else {
        current_rate.map_or_else(
            || "Combined speed unavailable".to_owned(),
            |rate| match rate {
                0 => "Combined speed 0 B/s (measured)".to_owned(),
                _ => format!("Combined speed {}/s", format_bytes(rate)),
            },
        )
    };
    let eta = activity
        .current
        .as_ref()
        .filter(|row| row.outcome.is_none() && !done)
        .and_then(|row| {
            let (received, total) = row.bytes?;
            row.rate
                .filter(|rate| rate.is_current(Instant::now()))?
                .eta(received, (total > 0).then_some(total))
        });
    let scale = peak.unwrap_or(0);
    let divisor = if scale >= 1024 * 1024 {
        1024. * 1024.
    } else if scale >= 1024 {
        1024.
    } else {
        1.
    };
    h_flex()
        .min_w_0()
        .gap_3()
        .text_xs()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div().font_semibold().whitespace_normal().child(Text::new(
                        "activity-transfer-summary".into(),
                        format!(
                            "This run · {rate} · {} received",
                            format_bytes(history.bytes_received)
                        )
                        .into(),
                    )),
                )
                .when(!local_progress, |column| {
                    column.child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .whitespace_normal()
                            .child(if done {
                                "Recorded outcomes. Handoff checks the files currently present."
                                    .to_owned()
                            } else if activity.phase == DownloadPhase::Verifying
                                && activity.torrents.active_groups.is_empty()
                            {
                                "Checking output on disk.".to_owned()
                            } else if let Some(eta) = eta {
                                format!("File ETA {}", clock(eta.as_secs()))
                            } else if !activity.torrents.groups.is_empty() {
                                "Each torrent counts once, including extra piece bytes.".to_owned()
                            } else {
                                "File ETA unknown".to_owned()
                            }),
                    )
                }),
        )
        .when_else(
            history.samples.len() >= 2 && (done || current_rate.is_some()),
            |line| {
                let samples: Vec<_> = history.samples.iter().copied().collect();
                // Samples may be irregular or restart after a stale interval.
                // Show the actual elapsed range instead of assuming a fixed window.
                let start = clock(samples[0].elapsed.as_secs());
                let end = clock(samples[samples.len() - 1].elapsed.as_secs());
                line.child(
                    v_flex()
                        .w(px(192.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("Recent speed · {start}–{end}")),
                        )
                        .child(
                            div().h(px(28.)).child(
                                LineChart::new(samples)
                                    .x(|sample| format!("{} ms", sample.elapsed.as_millis()))
                                    .y(move |sample| sample.bytes_per_second as f64 / divisor)
                                    .y_domain(0., (scale as f64 / divisor).max(1.))
                                    .x_axis(false)
                                    .stroke(cx.theme().primary)
                                    .appear(false)
                                    .interactive(false),
                            ),
                        ),
                )
            },
            |line| {
                line.child(
                    div()
                        .w(px(192.))
                        .min_w_0()
                        .text_color(cx.theme().muted_foreground)
                        .child(if done {
                            "No transfer trend was measured."
                        } else if current_rate.is_some() {
                            "Collecting speed samples…"
                        } else {
                            "Recent speed unavailable"
                        }),
                )
            },
        )
}
