use std::path::Path;
use std::time::Instant;

use gpui_base::StyledExt;
use gpui_kit::component::chart::LineChart;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::RowOutcome;

use crate::activity::{DownloadActivity, DownloadPhase, DownloadRow};
use crate::review::display_text;

pub(super) fn render(activity: &DownloadActivity, folder: Option<&Path>, cx: &App) -> Div {
    let theme = cx.theme();
    let progress = match activity.phase {
        DownloadPhase::Preparing => "Preparing download",
        DownloadPhase::Transferring => "Downloading",
        DownloadPhase::Verifying => "Verifying file",
        DownloadPhase::Finalizing => "Checking workspace",
        DownloadPhase::Finished => "Download finished",
        DownloadPhase::Stopped => "Download stopped",
        DownloadPhase::Failed => "Check download results",
    };
    let color = match activity.phase {
        DownloadPhase::Finished => theme.success,
        DownloadPhase::Failed => theme.danger,
        _ => theme.primary,
    };
    let processed = activity.processed();
    let remaining = activity.rows.saturating_sub(processed);

    v_flex()
        .min_w_0()
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius)
        .p_4()
        .gap_4()
        .child(
            h_flex()
                .justify_between()
                .gap_3()
                .child(div().text_lg().font_bold().child("Download"))
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded(theme.radius)
                        .bg(theme.muted)
                        .font_semibold()
                        .child(Text::new("download-phase".into(), progress.into())),
                ),
        )
        .when_some(activity.current.as_ref(), |panel, row| {
            let bytes = row.bytes.filter(|(_, total)| *total > 0);
            let fetching = row.outcome.is_none() && activity.phase == DownloadPhase::Transferring;
            let verifying = row.outcome.is_none() && activity.phase == DownloadPhase::Verifying;
            let verified = matches!(
                row.outcome,
                Some(RowOutcome::Verified | RowOutcome::AlreadyVerified)
            );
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
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_bold()
                                    .child(display_text(&row.name)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("Plan row {}", row.index)),
                            )
                            .when_some(row.outcome, |line, outcome| {
                                let color = if verified {
                                    theme.success
                                } else {
                                    theme.muted_foreground
                                };
                                line.child(
                                    div()
                                        .flex_shrink_0()
                                        .font_semibold()
                                        .text_color(color)
                                        .child(download_outcome_label(outcome)),
                                )
                            }),
                    )
                    .when_some(row.source.as_ref(), |panel, source| {
                        panel.child(
                            div()
                                .truncate()
                                .text_color(theme.muted_foreground)
                                .child(display_text(source)),
                        )
                    })
                    .when(verifying, |panel| {
                        panel.child(Text::new(
                            "file-verification-phase".into(),
                            "Verifying file…".into(),
                        ))
                    })
                    .when(verified, |panel| {
                        panel.when_some(
                            row.expected_digest.as_ref(),
                            |panel, (algorithm, digest)| {
                                panel.child(div().text_sm().whitespace_normal().child(Text::new(
                                    "verified-file-digest".into(),
                                    format!("Verified {algorithm} · {digest}").into(),
                                )))
                            },
                        )
                    })
                    .when(fetching, |panel| {
                        panel
                            .child(
                                Progress::new("current-download-bytes")
                                    .with_size(px(8.))
                                    .accessibility_label("Current transfer progress")
                                    .loading(bytes.is_none())
                                    .value(
                                        bytes.map_or(0., |(received, total)| pct(received, total)),
                                    ),
                            )
                            .when_some(bytes, |panel, (received, total)| {
                                panel.child(div().child(format!(
                                    "{} / {}",
                                    format_bytes(received),
                                    format_bytes(total)
                                )))
                            })
                            .child(render_rate(row, cx))
                    }),
            )
        })
        .when(activity.rows > 0, |panel| {
            panel.child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(div().font_semibold().child("Run progress"))
                            .child(
                                div().text_color(theme.muted_foreground).child(format!(
                                    "{processed} of {} rows processed",
                                    activity.rows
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
        .when_some(folder, |panel, folder| {
            panel.child(
                div()
                    .truncate()
                    .text_color(theme.muted_foreground)
                    .child(format!("Workspace  {}", folder.display())),
            )
        })
}

fn render_rate(row: &DownloadRow, cx: &App) -> Div {
    let rate = row.rate.filter(|rate| rate.is_current(Instant::now()));
    let speed = rate.map_or_else(
        || {
            if row.recent_rates.is_empty() {
                "Measuring speed…".into()
            } else {
                "Waiting for a new speed sample…".into()
            }
        },
        |rate| format!("Speed {}/s", format_bytes(rate.bytes_per_second())),
    );
    let eta_text = row
        .bytes
        .and_then(|(received, total)| rate?.eta(received, (total > 0).then_some(total)))
        .map_or_else(
            || "Current transfer ETA unavailable".into(),
            |eta| format!("Current transfer ETA {} s", eta.as_secs()),
        );
    let recent = row
        .recent_rates
        .iter()
        .copied()
        .map(|rate| rate.bytes_per_second())
        .collect::<Vec<_>>();
    let peak = recent.iter().copied().max();

    v_flex()
        .gap_4()
        .child(
            h_flex()
                .gap_3()
                .flex_wrap()
                .child(
                    div()
                        .font_semibold()
                        .child(Text::new("current-transfer-speed".into(), speed.into())),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(Text::new("current-transfer-eta".into(), eta_text.into())),
                ),
        )
        .when_some(peak.filter(|_| recent.len() > 1), |panel, peak| {
            let (unit, scale) = if peak < 1024 {
                ("B/s", 1.)
            } else {
                ("KiB/s", 1024.)
            };
            panel.child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(Text::new(
                                "recent-transfer-speed".into(),
                                format!(
                                    "Recent measured speed · {unit} · peak {}/s",
                                    format_bytes(peak)
                                )
                                .into(),
                            )),
                    )
                    .child(
                        div().h(px(86.)).child(
                            LineChart::new(recent.into_iter().enumerate())
                                .x(|(index, _)| index.to_string())
                                .y(move |(_, rate)| *rate as f64 / scale)
                                .y_domain(0., peak as f64 / scale)
                                .x_axis(false)
                                .stroke(cx.theme().primary)
                                .appear(false)
                                .interactive(false),
                        ),
                    ),
            )
        })
}

pub(super) fn download_outcome_label(outcome: RowOutcome) -> &'static str {
    match outcome {
        RowOutcome::Unresolved => "No source selected",
        _ => outcome.label(),
    }
}

fn metric(label: &'static str, value: usize, cx: &App) -> Div {
    v_flex()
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

fn pct(value: u64, total: u64) -> f32 {
    (value.min(total) as f64 / total as f64 * 100.) as f32
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1 << 30, "GiB"), (1 << 20, "MiB"), (1 << 10, "KiB")];
    if let Some((unit, label)) = UNITS.into_iter().find(|(unit, _)| bytes >= *unit) {
        format!("{:.1} {label}", bytes as f64 / unit as f64)
    } else {
        format!("{bytes} B")
    }
}
