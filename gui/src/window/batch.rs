use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{BatchEstimate, CandidateChoice, RowComparison, Session};
use retro_fetcher::sources::SourceId;

use crate::review::{ReviewEntry, display_text};

use super::plan_overview::plan_accent;
use super::{FetcherWindow, Work};

#[derive(Clone, Copy)]
pub(super) enum ReviewExport {
    Plan,
    Csv,
}

impl FetcherWindow {
    pub(super) fn save_review(&mut self, export: ReviewExport, cx: &mut Context<Self>) {
        if self.busy() || self.session.is_none() {
            return;
        }
        if matches!(export, ReviewExport::Plan) && self.archive_selection_empty(cx) {
            return;
        }
        let directory = self
            .document_path
            .as_deref()
            .and_then(Path::parent)
            .unwrap_or_else(|| Path::new("."));
        let filename = match export {
            ReviewExport::Plan => "retro-fetcher-plan.json",
            ReviewExport::Csv => "retro-fetcher-review.csv",
        };
        self.picker_open = true;
        let receiver = crate::picker::save(cx, directory, filename);
        self._picker_task = Some(cx.spawn(async move |this, cx| {
            let selection = receiver.await;
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match selection {
                    Ok(Some(path)) => match export {
                        ReviewExport::Plan => {
                            this.run_session(Work::ExportPlan, cx, move |session, _| {
                                session.export_plan(&path)
                            });
                        }
                        ReviewExport::Csv => {
                            let preferences = this.preferences.clone();
                            this.run_session(Work::ExportCsv, cx, move |session, _| {
                                session.export_csv_with_preferences(&path, Some(&preferences))
                            });
                        }
                    },
                    Err(error) => this.error = Some(error.to_string()),
                    Ok(None) => {}
                }
                this.sync_catalog_browser(cx);
                cx.notify();
            });
        }));
        self.sync_catalog_browser(cx);
        cx.notify();
    }

    fn compare_candidates(&mut self, row: usize, cx: &mut Context<Self>) {
        if self.busy() || self.is_archive_review(cx) || !self.preferences_ready() {
            return;
        }
        let preferences = self.preferences.clone();
        self.run_session(Work::Compare, cx, move |session, output| {
            session.compare_row(row, &preferences, output)
        });
    }

    fn find_in_minerva(&mut self, row: usize, cx: &mut Context<Self>) {
        if self.busy() || self.is_archive_review(cx) || !self.preferences_ready() {
            return;
        }
        if self.preferences.minerva_scopes().next().is_none() {
            self.error = Some("Set up a MiNERVA catalog in Sources before searching.".into());
            self.open_source_settings(cx);
            return;
        }
        let preferences = self.preferences.clone();
        self.run_session(Work::FindMinerva, cx, move |session, output| {
            session.compare_minerva(row, &preferences, output)
        });
    }

    fn find_in_edge_emu(&mut self, row: usize, cx: &mut Context<Self>) {
        if self.busy() || self.is_archive_review(cx) || !self.preferences_ready() {
            return;
        }
        let preferences = self.preferences.clone();
        self.run_session(Work::Compare, cx, move |session, output| {
            session.compare_edge_emu(row, &preferences, output)
        });
    }

    fn choose_candidate(&mut self, row: usize, candidate: usize, cx: &mut Context<Self>) {
        if self.is_archive_review(cx) {
            return;
        }
        self.run_session(Work::Choose, cx, move |session, _| {
            session.choose_candidate(row, candidate)
        });
    }

    fn check_torrent(&mut self, row: usize, candidate: usize, cx: &mut Context<Self>) {
        if self.busy()
            || self.is_archive_review(cx)
            || !self.preferences_ready()
            || !self.preferences.is_enabled(SourceId::BitTorrentMagnet)
        {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let preferences = self.preferences.clone();
        self.run_session(Work::CheckTorrent(stop.clone()), cx, move |session, _| {
            session.choose_minerva_candidate(row, candidate, &preferences, &stop)
        });
    }

    fn check_edge_emu_zip(&mut self, row: usize, candidate: usize, cx: &mut Context<Self>) {
        if self.is_archive_review(cx) || !self.preferences_ready() {
            return;
        }
        let preferences = self.preferences.clone();
        self.run_session(Work::Choose, cx, move |session, _| {
            session.choose_edge_emu_candidate(row, candidate, &preferences)
        });
    }

    fn set_skipped(&mut self, row: usize, skipped: bool, cx: &mut Context<Self>) {
        self.run_session(Work::Skip(skipped), cx, move |session, _| {
            session.set_skipped(row, skipped)
        });
    }

    fn copy_candidate_path(&mut self, row: usize, candidate: usize, cx: &mut Context<Self>) {
        let Some(candidate) = self
            .session
            .as_ref()
            .and_then(Session::comparison)
            .filter(|comparison| comparison.row == row)
            .and_then(|comparison| comparison.candidates.get(candidate))
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(candidate.file_path.clone()));
        self.error = None;
        self.status = "Source path copied".into();
        cx.notify();
    }

    pub(super) fn render_estimate(&self, cx: &App) -> impl IntoElement {
        let archive_download = self.is_archive_review(cx);
        v_flex()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .when_some(self.estimate.as_ref(), |summary, estimate| {
                summary
                    .when(archive_download, |summary| {
                        summary.child(div().child(format!(
                            "{} included · {} excluded",
                            estimate.selected, estimate.skipped
                        )))
                    })
                    .child(div().child(transfer_estimate(estimate)))
                    .child(div().child(format!(
                        "Workspace estimate · {} (transfers and verified output)",
                        if missing_coverage(estimate) {
                            "Total unknown".to_owned()
                        } else {
                            estimated_bytes(
                                estimate.transfer_bytes + estimate.output_bytes,
                                estimate.unknown_transfers + estimate.unknown_outputs,
                            )
                        },
                    )))
                    .when(estimate.selected > 0, |summary| {
                        summary.child(workspace_breakdown(estimate, cx))
                    })
            })
    }

    pub(super) fn render_row_actions(
        &self,
        row: usize,
        skipped: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let busy = self.busy();
        let archive_download = self.is_archive_review(cx);
        let discovery_disabled = busy || skipped || !self.preferences_ready();
        let minerva_label = if self
            .session
            .as_ref()
            .is_some_and(|session| session.has_minerva_batch_candidates(row, &self.preferences))
        {
            "Review MiNERVA candidates"
        } else {
            "Find in MiNERVA"
        };
        let edge_emu_label =
            if self.session.as_ref().is_some_and(|session| {
                session.has_edge_emu_batch_candidates(row, &self.preferences)
            }) {
                "Review EdgeEmu candidates"
            } else {
                "Find in EdgeEmu"
            };
        h_flex()
            .flex_wrap()
            .gap_2()
            .when(!archive_download, |actions| {
                actions
                    .child(
                        Button::new("compare-row-candidates")
                            .small()
                            .label("Compare candidates")
                            .disabled(discovery_disabled)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.compare_candidates(row, cx)),
                            ),
                    )
                    .when(self.preferences.is_enabled(SourceId::EdgeEmu), |actions| {
                        actions.child(
                            Button::new("find-in-edge-emu")
                                .small()
                                .label(edge_emu_label)
                                .disabled(discovery_disabled)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.find_in_edge_emu(row, cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("find-in-minerva")
                            .small()
                            .label(minerva_label)
                            .disabled(discovery_disabled)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.find_in_minerva(row, cx)),
                            ),
                    )
            })
            .child(
                Button::new("skip-or-restore-row")
                    .small()
                    .label(match (archive_download, skipped) {
                        (true, true) => "Include file",
                        (true, false) => "Exclude file",
                        (false, true) => "Restore row",
                        (false, false) => "Skip row",
                    })
                    .disabled(busy)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.set_skipped(row, !skipped, cx)),
                    ),
            )
    }

    pub(super) fn render_comparison(
        &self,
        entry: &ReviewEntry,
        comparison: &RowComparison,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let row = comparison.row;
        let has_torrent_candidates = comparison
            .candidates
            .iter()
            .any(CandidateChoice::requires_peers);
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_bold()
                            .truncate()
                            .child(format!("Candidates for {}", entry.rom)),
                    )
                    .child(
                        Button::new("close-candidate-comparison")
                            .small()
                            .label("Done")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.comparison_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .when_some(
                entry.item_id.as_ref().zip(entry.file_path.as_ref()),
                |view, (scope, file)| {
                    let provider = entry.provider.as_deref().unwrap_or("Source");
                    view.child(
                        div()
                            .truncate()
                            .child(format!("Current source · {provider} · {scope} · {file}")),
                    )
                },
            )
            .when(comparison.candidates.is_empty(), |view| {
                view.child("No compatible candidates. See Activity for listing details.")
            })
            .when(has_torrent_candidates, |view| {
                view.child(if self.preferences.is_enabled(SourceId::BitTorrentMagnet) {
                    "Check torrent contacts BitTorrent peers for file metadata."
                } else {
                    "Enable BitTorrent magnet links in Sources to check a torrent."
                })
            })
            .when(!comparison.candidates.is_empty(), |view| {
                view.child("Listing matches are tentative until the ROM bytes are verified.")
                    .child(
                        v_flex()
                            .id("comparison-candidate-list")
                            .max_h(px(144.))
                            .overflow_y_scroll()
                            .children(comparison.candidates.iter().enumerate().map(
                                |(index, candidate)| {
                                    self.render_candidate(row, index, candidate, cx)
                                },
                            )),
                    )
            })
    }

    fn render_candidate(
        &self,
        row: usize,
        index: usize,
        candidate: &CandidateChoice,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let file = display_text(&candidate.file_path);
        let scope = display_text(&candidate.item_id);
        let provider = candidate.provider;
        let requires_peers = candidate.requires_peers();
        let requires_zip_metadata = candidate.requires_zip_metadata();
        let choose_label = if requires_peers {
            "Check torrent"
        } else if requires_zip_metadata {
            "Check ZIP metadata"
        } else {
            "Choose"
        };
        let choose_disabled = self.busy()
            || !self.preferences_ready()
            || (requires_peers && !self.preferences.is_enabled(SourceId::BitTorrentMagnet))
            || (requires_zip_metadata && !self.preferences.is_enabled(SourceId::EdgeEmu));
        let size = candidate.size.map_or_else(
            || "size unknown".to_owned(),
            |bytes| format!("{bytes} listed bytes"),
        );
        v_flex()
            .flex_shrink_0()
            .gap_2()
            .py_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().line_clamp(2).child(file.clone()))
                    .child(div().truncate().child(format!("{provider} · {scope}")))
                    .when_some(candidate.manifest_asset_id(), |entry, id| {
                        entry.child(div().truncate().child(format!("Manifest asset {id}")))
                    })
                    .when_some(candidate.local_transfer_host(), |entry, host| {
                        entry.child(div().truncate().child(format!("Transfer host {host}")))
                    })
                    .child(
                        div()
                            .truncate()
                            .child(format!("{} · {size}", candidate.evidence)),
                    )
                    .when_some(candidate.listing_sha256(), |entry, hash| {
                        entry.child(div().truncate().child(format!("Listing SHA-256 {hash}")))
                    }),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new(("copy-candidate-path", index))
                            .small()
                            .label("Copy path")
                            .accessibility_label(format!("Copy path for {file} in {scope}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_candidate_path(row, index, cx);
                            })),
                    )
                    .child(
                        Button::new(("choose-candidate", index))
                            .small()
                            .primary()
                            .label(choose_label)
                            .accessibility_label(format!("{choose_label} for {file} in {scope}"))
                            .disabled(choose_disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if requires_peers {
                                    this.check_torrent(row, index, cx);
                                } else if requires_zip_metadata {
                                    this.check_edge_emu_zip(row, index, cx);
                                } else {
                                    this.choose_candidate(row, index, cx);
                                }
                            })),
                    ),
            )
            .into_any_element()
    }
}

pub(super) fn count_label(count: usize, singular: &str, plural: &str) -> String {
    format!(
        "{} {}",
        super::presentation::grouped(count),
        if count == 1 { singular } else { plural }
    )
}

pub(super) fn estimated_bytes(known: u128, unknown: usize) -> String {
    let unknown_label = if unknown == 1 { "size" } else { "sizes" };
    if known == 0 && unknown > 0 {
        return format!("{unknown} unknown {unknown_label}");
    }
    let value = [
        (1_u128 << 40, "TiB"),
        (1 << 30, "GiB"),
        (1 << 20, "MiB"),
        (1 << 10, "KiB"),
    ]
    .into_iter()
    .find(|(unit, _)| known >= *unit)
    .map_or_else(
        || format!("{known} bytes"),
        |(unit, label)| format!("{:.1} {label}", known as f64 / unit as f64),
    );
    if unknown == 0 {
        value
    } else {
        format!("{value} known + {unknown} unknown {unknown_label}")
    }
}

fn missing_coverage(estimate: &BatchEstimate) -> bool {
    estimate.torrent_members > 0 && estimate.torrent_boundary_bytes.is_none()
}

pub(super) fn transfer_estimate(estimate: &BatchEstimate) -> String {
    let files = count_label(estimate.transfer_files, "unique file", "unique files");
    let total = if missing_coverage(estimate) {
        "Total unknown".to_owned()
    } else {
        estimated_bytes(estimate.transfer_bytes, estimate.unknown_transfers)
    };
    format!("Transfer estimate · {files} · {total}")
}

fn torrent_detail(estimate: &BatchEstimate) -> Option<String> {
    if estimate.torrent_members == 0 {
        return None;
    }
    let members = count_label(estimate.torrent_members, "torrent file", "torrent files");
    let size = estimated_bytes(estimate.torrent_member_bytes, 0);
    let overhead = match estimate.torrent_boundary_bytes {
        Some(bytes) => estimated_bytes(bytes, 0),
        None => format!(
            "unknown ({} missing)",
            count_label(
                estimate.missing_piece_windows,
                "piece range",
                "piece ranges"
            )
        ),
    };
    Some(format!(
        "Before extraction · {members} · {size} · Extra piece bytes · {overhead}"
    ))
}

pub(super) fn workspace_breakdown(estimate: &BatchEstimate, cx: &App) -> impl IntoElement {
    let transfer = estimate.transfer_bytes;
    let output = estimate.output_bytes;
    let incomplete = missing_coverage(estimate);
    let total = transfer as f64 + output as f64;
    let show_chart = !incomplete
        && total > 0.
        && estimate.unknown_transfers == 0
        && estimate.unknown_outputs == 0;
    let staging = rgb(if cx.theme().is_dark() {
        0xb3a99f
    } else {
        0x45403b
    })
    .into();
    let parts = [
        (
            if incomplete {
                "Known staging"
            } else {
                "Transfer staging"
            },
            transfer,
            estimate.unknown_file_sizes,
            staging,
        ),
        (
            "Expected output after verification",
            output,
            estimate.unknown_outputs,
            plan_accent(cx),
        ),
    ];
    v_flex()
        .gap_1()
        .when_some(torrent_detail(estimate), |view, detail| {
            view.child(div().text_sm().child(detail))
        })
        .when(show_chart, |chart| {
            chart.child(
                h_flex()
                    .h(px(6.))
                    .w_full()
                    .max_w(px(420.))
                    .rounded_full()
                    .overflow_hidden()
                    .children(parts.map(|(_, bytes, _, color)| {
                        div()
                            .h_full()
                            .flex_shrink_0()
                            .w(relative((bytes as f64 / total) as f32))
                            .bg(color)
                    })),
            )
        })
        .child(
            h_flex()
                .flex_wrap()
                .gap_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .children(
                    parts
                        .into_iter()
                        .skip(usize::from(
                            incomplete && transfer == 0 && estimate.unknown_file_sizes == 0,
                        ))
                        .map(|(label, bytes, unknown, color)| {
                            h_flex()
                                .gap_1()
                                .when(show_chart, |row| {
                                    row.child(div().size(px(7.)).rounded_full().bg(color))
                                })
                                .child(format!("{label} · {}", estimated_bytes(bytes, unknown)))
                        }),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::{BatchEstimate, count_label, estimated_bytes, torrent_detail, transfer_estimate};

    #[test]
    fn known_members_survive_missing_piece_ranges() {
        let estimate = BatchEstimate {
            transfer_files: 483,
            torrent_members: 483,
            torrent_member_bytes: 6_586_600_687,
            unknown_transfers: 483,
            missing_piece_windows: 483,
            output_bytes: 8_726_290_672,
            ..BatchEstimate::default()
        };
        assert_eq!(
            transfer_estimate(&estimate),
            "Transfer estimate · 483 unique files · Total unknown"
        );
        assert_eq!(
            torrent_detail(&estimate).as_deref(),
            Some(
                "Before extraction · 483 torrent files · 6.1 GiB · Extra piece bytes · unknown (483 piece ranges missing)"
            )
        );
    }

    #[test]
    fn complete_pieces_include_boundary_bytes_once() {
        let estimate = BatchEstimate {
            transfer_files: 1,
            transfer_bytes: 33_642,
            torrent_members: 1,
            torrent_member_bytes: 2_922,
            torrent_boundary_bytes: Some(30_720),
            ..BatchEstimate::default()
        };
        assert_eq!(
            transfer_estimate(&estimate),
            "Transfer estimate · 1 unique file · 32.9 KiB"
        );
        assert_eq!(
            torrent_detail(&estimate).as_deref(),
            Some("Before extraction · 1 torrent file · 2.9 KiB · Extra piece bytes · 30.0 KiB")
        );
    }

    #[test]
    fn count_labels_use_singular_only_for_one() {
        assert_eq!(count_label(0, "catalog", "catalogs"), "0 catalogs");
        assert_eq!(count_label(1, "file", "files"), "1 file");
        assert_eq!(count_label(2, "file", "files"), "2 files");
        assert_eq!(
            count_label(4_050, "component", "components"),
            "4,050 components"
        );
    }

    #[test]
    fn estimate_distinguishes_unknown_sizes_from_empty_output() {
        assert_eq!(estimated_bytes(0, 0), "0 bytes");
        assert_eq!(estimated_bytes(0, 2), "2 unknown sizes");
        assert_eq!(estimated_bytes(2048, 1), "2.0 KiB known + 1 unknown size");
    }
}
