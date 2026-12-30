use std::time::Instant;

use gpui_base::{Disableable, StyledExt};
use gpui_kit::component::button::Button;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::TorrentBatchState;

use super::FetcherWindow;
use super::download_activity::{clock, download_outcome_label, format_bytes};
use crate::activity::{DownloadPhase, QueuePhase, TorrentActivity, TorrentGroup};
use crate::review::display_text;

const PARENTS_PER_PAGE: usize = 10;
const FILES_PER_PAGE: usize = 16;

#[derive(Clone, Copy, Default)]
pub(super) struct Selection {
    parent: usize,
    parent_page: usize,
    file_page: usize,
}

pub(super) fn render(
    activity: &TorrentActivity,
    selection: Selection,
    phase: DownloadPhase,
    cx: &Context<FetcherWindow>,
) -> Div {
    let groups = &activity.groups;
    let selected = selection.parent.min(groups.len().saturating_sub(1));
    let parent_start = selection.parent_page * PARENTS_PER_PAGE;
    let stopped = phase == DownloadPhase::Stopped;
    let downloading = groups
        .iter()
        .filter(|g| {
            g.stats.is_some_and(|stat| {
                matches!(
                    stat.state,
                    TorrentBatchState::FindingMetadata
                        | TorrentBatchState::CheckingFiles
                        | TorrentBatchState::Downloading
                        | TorrentBatchState::WaitingForPieces
                )
            })
        })
        .count();
    let waiting = groups.iter().filter(|group| group.stats.is_none()).count();
    let summary = if stopped {
        format!("{} torrents", groups.len())
    } else {
        format!(
            "{downloading} active · {waiting} queued · {} total",
            groups.len()
        )
    };
    let theme = cx.theme();
    v_flex()
        .min_w_0()
        .gap_2()
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius)
        .p_3()
        .child(
            h_flex()
                .justify_between()
                .gap_2()
                .child(div().font_bold().child("Torrent transfers"))
                .child(div().text_color(theme.muted_foreground).child(summary)),
        )
        .children(
            groups
                .iter()
                .enumerate()
                .skip(parent_start)
                .take(PARENTS_PER_PAGE)
                .map(|(id, group)| parent_row(id, group, id == selected, stopped, cx)),
        )
        .when(groups.len() > PARENTS_PER_PAGE, |panel| {
            panel.child(page_controls(
                "torrents",
                selection.parent_page,
                groups.len(),
                PARENTS_PER_PAGE,
                cx,
                |selection, page| {
                    selection.parent_page = page;
                    selection.parent = page * PARENTS_PER_PAGE;
                    selection.file_page = 0;
                },
            ))
        })
        .when_some(groups.get(selected), |panel, group| {
            panel.child(files(group, selection.file_page, stopped, cx))
        })
}

fn parent_row(
    id: usize,
    group: &TorrentGroup,
    selected: bool,
    stopped: bool,
    cx: &Context<FetcherWindow>,
) -> Div {
    let theme = cx.theme();
    let label = group.name.as_deref().map(display_text).unwrap_or_else(|| {
        group
            .files
            .values()
            .next()
            .map(|file| display_text(&file.name))
            .unwrap_or_else(|| "Torrent".into())
    });
    let received = group.stats.map_or(0, |stats| stats.received);
    let now = Instant::now();
    let status = state_label(group, stopped, now);
    let status_line = if let Some(stats) = group.stats {
        let remaining = group.total.saturating_sub(received);
        let eta = if group.has_current_stats(now)
            && stats.down_bytes_per_second > 0
            && remaining > 0
            && stats.state == TorrentBatchState::Downloading
        {
            format!(
                " · ETA {}",
                clock(remaining.div_ceil(stats.down_bytes_per_second))
            )
        } else {
            String::new()
        };
        format!(
            "{status} · {} · {}{eta}",
            checked_source_bytes(received, group.total),
            network_status(group, now)
        )
    } else {
        format!("{status} · {}", format_bytes(group.total))
    };
    v_flex()
        .min_w_0()
        .p_2()
        .gap_1()
        .rounded(theme.radius)
        .when(selected, |row| row.bg(theme.muted))
        .child(
            h_flex()
                .justify_between()
                .min_w_0()
                .gap_2()
                .child(div().truncate().font_semibold().child(label))
                .child(
                    Button::new(SharedString::from(format!("torrent-transfer-{id}")))
                        .small()
                        .label(if selected { "Selected" } else { "View files" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.activity_torrent_selection_mut().parent = id;
                            this.activity_torrent_selection_mut().file_page = 0;
                            cx.notify();
                        })),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(status_line),
        )
        .child(
            Progress::new(SharedString::from(format!("torrent-bytes-{id}")))
                .with_size(px(4.))
                .accessibility_label("Torrent payload progress")
                .value(percent(received, group.total)),
        )
}

fn files(group: &TorrentGroup, page: usize, stopped: bool, cx: &Context<FetcherWindow>) -> Div {
    let theme = cx.theme();
    let state = state_label(group, stopped, Instant::now());
    v_flex()
        .min_w_0()
        .p_2()
        .gap_2()
        .border_t_1()
        .border_color(theme.border)
        .child(
            div()
                .font_semibold()
                .child(format!("Selected files ({})", group.files.len())),
        )
        .children(
            group
                .files
                .iter()
                .skip(page * FILES_PER_PAGE)
                .take(FILES_PER_PAGE)
                .map(|(index, file)| {
                    let status = file.outcome.map(download_outcome_label).unwrap_or(
                        if file.received >= file.size {
                            "Ready to verify"
                        } else if state == "Downloading" && file.received > 0 {
                            "Downloading"
                        } else if state == "Downloading" {
                            "Waiting for pieces"
                        } else {
                            state
                        },
                    );
                    v_flex()
                        .gap_1()
                        .min_w_0()
                        .child(
                            h_flex()
                                .justify_between()
                                .min_w_0()
                                .gap_2()
                                .child(div().truncate().child(display_text(&file.name)))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(format!(
                                            "{status} · {} / {}",
                                            format_bytes(file.received),
                                            format_bytes(file.size)
                                        )),
                                ),
                        )
                        .child(
                            Progress::new(SharedString::from(format!("torrent-member-{index}")))
                                .with_size(px(3.))
                                .accessibility_label("Selected file progress")
                                .value(percent(file.received, file.size)),
                        )
                }),
        )
        .when(group.files.len() > FILES_PER_PAGE, |panel| {
            panel.child(page_controls(
                "torrent-files",
                page,
                group.files.len(),
                FILES_PER_PAGE,
                cx,
                |selection, page| selection.file_page = page,
            ))
        })
}

fn page_controls(
    id: &'static str,
    page: usize,
    count: usize,
    size: usize,
    cx: &Context<FetcherWindow>,
    update: fn(&mut Selection, usize),
) -> Div {
    let pages = count.div_ceil(size);
    h_flex()
        .gap_2()
        .child(
            Button::new(SharedString::from(format!("{id}-previous")))
                .small()
                .label("Previous")
                .disabled(page == 0)
                .on_click(cx.listener(move |this, _, _, cx| {
                    update(
                        this.activity_torrent_selection_mut(),
                        page.saturating_sub(1),
                    );
                    cx.notify();
                })),
        )
        .child(
            div()
                .text_xs()
                .child(format!("Page {} of {pages}", page + 1)),
        )
        .child(
            Button::new(SharedString::from(format!("{id}-next")))
                .small()
                .label("Next")
                .disabled(page + 1 >= pages)
                .on_click(cx.listener(move |this, _, _, cx| {
                    update(
                        this.activity_torrent_selection_mut(),
                        (page + 1).min(pages - 1),
                    );
                    cx.notify();
                })),
        )
}

fn percent(received: u64, total: u64) -> f32 {
    if total == 0 {
        0.
    } else {
        (100. * received.min(total) as f64 / total as f64) as f32
    }
}

pub(super) fn state_label(group: &TorrentGroup, stopped: bool, now: Instant) -> &'static str {
    match group.stats {
        Some(stats) if stats.state == TorrentBatchState::Finished && group.failed > 0 => {
            "Check file results"
        }
        Some(stats)
            if matches!(
                stats.state,
                TorrentBatchState::Downloading | TorrentBatchState::WaitingForPieces
            ) && !group.has_current_stats(now) =>
        {
            "Transfer update delayed"
        }
        Some(stats) if stats.state == TorrentBatchState::WaitingForPieces => {
            QueuePhase::batch_wait(stats.connected).label()
        }
        Some(stats) => stats.state.label(),
        None if stopped => "Not started",
        None => "Queued",
    }
}

pub(super) fn checked_source_bytes(received: u64, total: u64) -> String {
    if total == 0 {
        format!(
            "Checked source bytes · {} · total unknown",
            format_bytes(received)
        )
    } else {
        format!(
            "Checked source bytes · {} / {}",
            format_bytes(received),
            format_bytes(total)
        )
    }
}

/// Expired observations cannot supply a current rate, peer count or ETA.
pub(super) fn network_status(group: &TorrentGroup, now: Instant) -> String {
    if group.has_current_stats(now) {
        let stats = group.stats.expect("a current observation has statistics");
        let resumed = if group.recently_resumed(now) {
            "File progress resumed · "
        } else {
            ""
        };
        format!(
            "{resumed}Torrent download {}/s · Upload {}/s · {} peers · {} seeders",
            format_bytes(stats.down_bytes_per_second),
            format_bytes(stats.up_bytes_per_second),
            stats.connected,
            stats.seeders
        )
    } else {
        group.observation_age(now).map_or_else(
            || "Current speed and peer counts unavailable".to_owned(),
            |age| {
                format!(
                    "Last observed {} ago · current speed and peer counts unavailable",
                    clock(age.as_secs())
                )
            },
        )
    }
}

/// One physical transfer behind the selected logical component. The unified
/// queue remains the only component list.
pub(super) fn render_component_transfer(
    activity: &TorrentActivity,
    transfer: (usize, usize),
    phase: DownloadPhase,
    cx: &App,
) -> Option<Div> {
    let (group_id, member_id) = transfer;
    let group = activity.groups.get(group_id)?;
    let member = group.files.get(&member_id);
    let stats = group.stats;
    let now = Instant::now();
    let received = stats.map_or(0, |stats| stats.received);
    let stopped = phase == DownloadPhase::Stopped;
    let done = matches!(
        phase,
        DownloadPhase::Finalizing
            | DownloadPhase::Finished
            | DownloadPhase::Stopped
            | DownloadPhase::Failed
    );
    Some(
        v_flex()
            .min_w_0()
            .gap_2()
            .pt_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(div().font_semibold().child("Torrent transfer"))
            .when_some(group.name.as_ref(), |view, name| {
                view.child(div().whitespace_normal().child(display_text(name)))
            })
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(state_label(group, stopped, now)),
            )
            .when(stats.is_some() && group.total > 0, |view| view.child(
                Progress::new("activity-selected-torrent-progress")
                    .with_size(px(5.))
                    .accessibility_label("Selected torrent source file progress")
                    .value(percent(received, group.total)),
            ))
            .when_some(stats, |view, stats| {
                view.child(div().child(checked_source_bytes(received, group.total)))
                    .child(div().whitespace_normal().child(network_status(group, now)))
                    .when(!done, |view| {
                        view.child(div().text_color(cx.theme().muted_foreground).child(
                            if group.has_current_stats(now)
                                && stats.state == TorrentBatchState::Downloading
                                && stats.down_bytes_per_second > 0
                                && received < group.total
                            {
                                format!(
                                    "Torrent ETA {}",
                                    clock(
                                        (group.total - received)
                                            .div_ceil(stats.down_bytes_per_second)
                                    )
                                )
                            } else {
                                "Torrent ETA unknown".to_owned()
                            },
                        ))
                    })
            })
            .when_some(member, |view, member| {
                view.child(div().text_color(cx.theme().muted_foreground).child(format!(
                    "Selected source · {} / {}",
                    format_bytes(member.received),
                    format_bytes(member.size)
                )))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .whitespace_normal()
                    .child("Checked source bytes include reused data. The run counts each torrent once, including extra piece bytes."),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::{network_status, state_label};
    use crate::activity::TorrentGroup;
    use retro_fetcher::application::{TorrentBatchState, TorrentBatchStats};
    use std::time::{Duration, Instant};

    #[test]
    fn batch_wait_uses_peer_count_only_for_current_observations() {
        let at = Instant::now();
        let mut group = TorrentGroup {
            stats: Some(TorrentBatchStats {
                state: TorrentBatchState::WaitingForPieces,
                observed_at: Some(at),
                received: 0,
                total: 200,
                downloaded_this_run: 0,
                down_bytes_per_second: 0,
                up_bytes_per_second: 0,
                connected: 0,
                seeders: 0,
            }),
            ..TorrentGroup::default()
        };
        assert_eq!(state_label(&group, false, at), "Waiting for peers");
        assert!(network_status(&group, at).contains("Torrent download 0 B/s"));
        let stale = at + Duration::from_secs(3);
        assert_eq!(state_label(&group, false, stale), "Transfer update delayed");
        group.stats.as_mut().unwrap().connected = 1;
        assert_eq!(state_label(&group, false, at), "Waiting for pieces");
        group.stats.as_mut().unwrap().observed_at = None;
        assert_eq!(state_label(&group, false, at), "Transfer update delayed");
    }

    #[test]
    fn stale_shared_observations_do_not_present_live_speed_peers_or_phase() {
        let at = Instant::now();
        let mut group = TorrentGroup {
            stats: Some(TorrentBatchStats {
                state: TorrentBatchState::Downloading,
                observed_at: Some(at),
                received: 100,
                total: 200,
                downloaded_this_run: 100,
                down_bytes_per_second: 1_024,
                up_bytes_per_second: 0,
                connected: 16,
                seeders: 16,
            }),
            ..TorrentGroup::default()
        };
        assert_eq!(state_label(&group, false, at), "Downloading");
        assert!(network_status(&group, at).contains("16 peers"));
        assert!(network_status(&group, at).contains("1.0 KiB/s"));
        let stale = at + Duration::from_secs(3);
        assert_eq!(state_label(&group, false, stale), "Transfer update delayed");
        let message = network_status(&group, stale);
        assert!(message.contains("Last observed 00:03 ago"));
        assert!(message.contains("current speed and peer counts unavailable"));
        assert!(!message.contains("16 peers"));
        assert!(!message.contains("1.0 KiB/s"));
        group.stats.as_mut().unwrap().observed_at = None;
        group.stats.as_mut().unwrap().state = TorrentBatchState::CheckingFiles;
        assert_eq!(state_label(&group, false, stale), "Checking files");
        assert_eq!(
            network_status(&group, stale),
            "Current speed and peer counts unavailable"
        );
        group.stats.as_mut().unwrap().state = TorrentBatchState::Finished;
        assert_eq!(state_label(&group, false, stale), "Finished");
    }
}
