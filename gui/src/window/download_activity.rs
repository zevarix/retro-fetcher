use std::path::Path;

use gpui_base::StyledExt;

use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::activity::{DownloadActivity, DownloadPhase};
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
    let working = matches!(
        activity.phase,
        DownloadPhase::Preparing | DownloadPhase::Transferring | DownloadPhase::Verifying
    );
    let color = match activity.phase {
        DownloadPhase::Finished => theme.success,
        DownloadPhase::Failed => theme.danger,
        _ => theme.primary,
    };
    let processed = activity.processed();
    let remaining = activity.rows.saturating_sub(processed);
    let current = activity.current.as_ref().filter(|_| working);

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
                        .child(progress),
                ),
        )
        .when_some(current, |panel, row| {
            let bytes = row.bytes.filter(|(_, total)| *total > 0);
            let fetching = activity.phase == DownloadPhase::Transferring;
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
                            ),
                    )
                    .when_some(row.source.as_ref(), |panel, source| {
                        panel.child(
                            div()
                                .truncate()
                                .text_color(theme.muted_foreground)
                                .child(display_text(source)),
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
