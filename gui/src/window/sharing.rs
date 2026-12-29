use gpui_base::StyledExt;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{SeedHold, SeedSnapshot, StoppedShareLabel};

use crate::review::display_text;

use super::FetcherWindow;
use super::presentation::technical;

#[derive(Clone)]
pub(super) struct SharingPayload {
    pub(super) info_hash: String,
    pub(super) members: Vec<SharingMember>,
}

#[derive(Clone)]
pub(super) struct SharingMember {
    pub(super) path: String,
    pub(super) bytes: u64,
}

pub(super) struct SharingTorrent {
    pub(super) key: String,
    pub(super) payload: SharingPayload,
    pub(super) stopped_label: Option<StoppedShareLabel>,
    pub(super) snapshot: Option<SeedSnapshot>,
    pub(super) state: SharingState,
    pub(super) pending: bool,
    pub(super) error: Option<String>,
    pub(super) resume_available: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SharingState {
    Checking,
    Sharing,
    Paused,
    Stopped,
    RatioStopped,
    NeedsReview,
    Unavailable,
}

impl SharingState {
    fn label(self) -> &'static str {
        match self {
            Self::Checking => "Checking verified payload…",
            Self::Sharing => "Sharing",
            Self::Paused => "Paused",
            Self::Stopped => "Stopped",
            Self::RatioStopped => "Stopped at ratio limit",
            Self::NeedsReview => "Sharing needs review",
            Self::Unavailable => "Sharing unavailable",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SharingControl {
    Pause,
    Resume,
    Stop,
}

impl SharingControl {
    fn label(self) -> &'static str {
        match self {
            Self::Pause => "Pause",
            Self::Resume => "Resume",
            Self::Stop => "Stop sharing",
        }
    }
}

pub(super) fn render_sharing_review(
    torrents: &[SharingPayload],
    download_only: bool,
    disabled: bool,
    cx: &mut Context<FetcherWindow>,
) -> Div {
    let muted = cx.theme().muted_foreground;
    v_flex().when(!torrents.is_empty(), |view| {
        view.gap_1()
            .px_3()
            .py_2()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .text_sm()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(div().font_bold().child("BitTorrent sharing review"))
                    .child(
                        Checkbox::new("download-only")
                            .label("Download only")
                            .checked(download_only)
                            .disabled(disabled)
                            .on_click(cx.listener(|this, checked, _, cx| {
                                this.set_download_only(*checked, cx);
                            })),
                    ),
            )
            .child(div().text_color(muted).child(if download_only {
                "Retro Fetcher will skip sharing files from this download."
            } else {
                "After verification, peers can receive whole torrent pieces covered by the approved files below."
            }))
            .child(
                v_flex()
                    .id("approved-sharing-payload")
                    .max_h(px(112.))
                    .overflow_y_scroll()
                    .gap_2()
                    .children(torrents.iter().map(|torrent| {
                        v_flex()
                            .flex_shrink_0()
                            .gap_1()
                            .when(torrents.len() > 1, |group| {
                                group.child(
                                    div()
                                        .text_color(muted)
                                        .child(format!("Torrent {}", torrent.info_hash)),
                                )
                            })
                            .children(torrent.members.iter().map(|member| {
                                h_flex()
                                    .flex_shrink_0()
                                    .items_start()
                                    .justify_between()
                                    .gap_2()
                                    .child(div().min_w_0().flex_1().child(display_text(&member.path)))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(muted)
                                            .child(format!("{} bytes", member.bytes)),
                                    )
                            }))
                    })),
            )
    })
}

pub(super) fn render_give_back(
    torrents: &[SharingTorrent],
    dismissed: bool,
    max_list_height: Option<Pixels>,
    cx: &mut Context<FetcherWindow>,
) -> Div {
    v_flex().when(!torrents.is_empty(), |view| {
        let muted = cx.theme().muted_foreground;
        view.gap_2()
            .text_sm()
            .when(!dismissed, |view| {
                let shared = torrents
                    .iter()
                    .filter_map(|torrent| torrent.snapshot)
                    .map(|snapshot| u128::from(snapshot.confirmed_payload_bytes))
                    .reduce(u128::saturating_add);
                let total = match shared {
                    Some(bytes) => format!("{bytes} confirmed bytes shared"),
                    None if torrents
                        .iter()
                        .any(|torrent| torrent.state == SharingState::Checking) =>
                    {
                        "Checking shared totals…".to_owned()
                    }
                    None => "Confirmed upload totals are unavailable.".to_owned(),
                };
                view.child(
                    h_flex()
                        .justify_between()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded(cx.theme().radius)
                        .child(
                            v_flex()
                                .gap_1()
                                .child(div().font_bold().child("Give Back"))
                                .child(div().text_color(muted).child(total))
                                .when(shared.is_some_and(|bytes| bytes > 0), |card| {
                                    card.child(div().text_color(muted).child(
                                        if shared.is_some_and(|bytes| bytes >= 1_073_741_824) {
                                            "1 GiB shared"
                                        } else {
                                            "First share"
                                        },
                                    ))
                                }),
                        )
                        .child(
                            Button::new("dismiss-give-back")
                                .debug_selector(|| "dismiss-give-back".into())
                                .small()
                                .label("Dismiss")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_give_back_dismissed(true, cx);
                                })),
                        ),
                )
            })
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(div().font_bold().child("Torrent sharing"))
                    .when(dismissed, |view| {
                        view.child(
                            Button::new("show-give-back")
                                .debug_selector(|| "show-give-back".into())
                                .small()
                                .label("Show Give Back")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_give_back_dismissed(false, cx);
                                })),
                        )
                    }),
            )
            .child(
                v_flex()
                    .id("sharing-torrents")
                    .when_some(max_list_height, |list, height| {
                        list.max_h(height).overflow_y_scroll()
                    })
                    .gap_2()
                    .children(torrents.iter().map(|torrent| render_torrent(torrent, cx))),
            )
    })
}

fn torrent_heading(torrent: &SharingTorrent, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let members = &torrent.payload.members;
    let heading = v_flex().min_w_0().flex_1().gap_1();
    if torrent.state == SharingState::Stopped {
        let file = members
            .first()
            .map(|member| (&member.path, members.len()))
            .or_else(|| {
                torrent
                    .stopped_label
                    .as_ref()
                    .map(|label| (&label.first_path, label.file_count))
            });
        return heading
            .child(div().font_bold().child(torrent.state.label()))
            .when_some(file, |view, (path, count)| {
                let label = if count > 1 {
                    format!("First of {count} files")
                } else {
                    "File".into()
                };
                view.child(technical("stopped-file", label, path, cx))
            })
            .when(file.is_none(), |view| {
                view.child(
                    div()
                        .text_color(muted)
                        .child("Saved file name unavailable."),
                )
            })
            .child(technical("stopped-torrent", "Torrent ID", &torrent.key, cx));
    }

    let name = members
        .first()
        .map(|member| display_text(&member.path))
        .unwrap_or_else(|| display_text(&torrent.payload.info_hash));
    let other_members = members.len().saturating_sub(1);
    heading
        .child(div().font_bold().child(name))
        .when(other_members > 0, |view| {
            view.child(div().text_color(muted).child(format!(
                "+ {other_members} {}",
                if other_members == 1 { "file" } else { "files" }
            )))
        })
        .child(div().text_color(muted).child(torrent.state.label()))
}

fn render_torrent(torrent: &SharingTorrent, cx: &mut Context<FetcherWindow>) -> Stateful<Div> {
    let muted = cx.theme().muted_foreground;
    let hold_message = torrent.snapshot.and_then(|snapshot| match snapshot.hold {
        Some(SeedHold::InterruptedUpload) => Some("An interrupted upload left bytes unconfirmed."),
        Some(SeedHold::PersistenceFailed) => Some("Upload accounting could not be saved."),
        None => None,
    });
    v_flex()
        .id(SharedString::from(torrent.key.clone()))
        .flex_shrink_0()
        .px_3()
        .py_2()
        .gap_1()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
        .child(
            h_flex()
                .justify_between()
                .gap_2()
                .child(torrent_heading(torrent, cx))
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .gap_2()
                        .when(torrent.state == SharingState::Sharing, |controls| {
                            controls.child(sharing_button(torrent, SharingControl::Pause, cx))
                        })
                        .when(torrent.resume_available, |controls| {
                            controls.child(sharing_button(torrent, SharingControl::Resume, cx))
                        })
                        .when(
                            !matches!(
                                torrent.state,
                                SharingState::Checking | SharingState::Stopped
                            ),
                            |controls| {
                                controls.child(sharing_button(torrent, SharingControl::Stop, cx))
                            },
                        ),
                ),
        )
        .when_some(torrent.snapshot, |view, snapshot| {
            view.child(div().text_color(muted).child(sharing_progress(snapshot)))
        })
        .when(
            torrent.pending && torrent.state != SharingState::Checking,
            |view| view.child(div().text_color(muted).child("Applying sharing change…")),
        )
        .when_some(torrent.error.as_deref(), |view, error| {
            view.child(div().child(display_text(error)))
        })
        .when_some(hold_message, |view, message| {
            view.child(div().child(message))
        })
}

fn sharing_button(
    torrent: &SharingTorrent,
    control: SharingControl,
    cx: &mut Context<FetcherWindow>,
) -> Button {
    let key = torrent.key.clone();
    Button::new(control.label())
        .debug_selector(move || {
            match control {
                SharingControl::Pause => "activity-pause-sharing",
                SharingControl::Resume => "activity-resume-sharing",
                SharingControl::Stop => "activity-stop-sharing",
            }
            .into()
        })
        .small()
        .label(control.label())
        .disabled(torrent.pending)
        .on_click(cx.listener(move |this, _, _, cx| this.control_sharing(&key, control, cx)))
}

fn sharing_progress(snapshot: SeedSnapshot) -> String {
    let bytes = snapshot.confirmed_payload_bytes;
    let files = snapshot.confirmed_distinct_members;
    let files_label = if files == 1 { "file" } else { "files" };
    let ratio = ratio_text(snapshot.confirmed_ratio_thousandths());
    let mut progress =
        format!("{bytes} bytes shared · {files} {files_label} contributed · Ratio {ratio}");
    if let Some(limit) = snapshot.ratio_limit {
        let limit = ratio_text(u128::from(limit.thousandths().get()));
        progress.push_str(&format!(" · Limit {limit}"));
    }
    progress
}

fn ratio_text(thousandths: u128) -> String {
    format!("{}.{:03}", thousandths / 1_000, thousandths % 1_000)
}
