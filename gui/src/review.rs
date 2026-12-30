use std::cmp::Ordering;

use crate::table_controls::{TableSort, sort_header};
use gpui_base::StyledExt;
use gpui_kit::assets::IconName;
use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Div, Edges, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px,
    rgb,
};
use retro_fetcher::application::{ReviewRow, RowOutcome, SourceReview, UnresolvedDiscovery};

pub(crate) const PAGE_SIZE: usize = 200;

#[derive(Default)]
pub(crate) struct ReviewCoverage {
    pub(crate) selected: usize,
    pub(crate) needs_review: usize,
    pub(crate) no_match: usize,
    pub(crate) unchecked: usize,
    pub(crate) deferred: usize,
    pub(crate) skipped: usize,
    pub(crate) warnings: usize,
}

impl ReviewCoverage {
    pub(crate) fn record(&mut self, row: &ReviewRow<'_>) {
        match CoverageFilter::from_row(row) {
            Some(CoverageFilter::Selected) => self.selected += 1,
            Some(CoverageFilter::NeedsReview) => self.needs_review += 1,
            Some(CoverageFilter::NoMatch) => self.no_match += 1,
            Some(CoverageFilter::Unchecked) => self.unchecked += 1,
            Some(CoverageFilter::Deferred) => self.deferred += 1,
            Some(CoverageFilter::Skipped) => self.skipped += 1,
            None => self.warnings += 1,
        }
    }

    pub(crate) fn total(&self) -> usize {
        self.selected
            + self.needs_review
            + self.no_match
            + self.unchecked
            + self.deferred
            + self.skipped
    }

    pub(crate) fn count(&self, filter: CoverageFilter) -> usize {
        match filter {
            CoverageFilter::Selected => self.selected,
            CoverageFilter::NeedsReview => self.needs_review,
            CoverageFilter::NoMatch => self.no_match,
            CoverageFilter::Unchecked => self.unchecked,
            CoverageFilter::Deferred => self.deferred,
            CoverageFilter::Skipped => self.skipped,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoverageFilter {
    Selected,
    NeedsReview,
    NoMatch,
    Unchecked,
    Deferred,
    Skipped,
}

impl CoverageFilter {
    pub(crate) fn from_row(row: &ReviewRow<'_>) -> Option<Self> {
        row.index?;
        Some(match RowStatus::from_row(row) {
            RowStatus::Selected => Self::Selected,
            RowStatus::Ambiguous
            | RowStatus::Minerva
            | RowStatus::EdgeEmu
            | RowStatus::NeedsReview => Self::NeedsReview,
            RowStatus::NoMatch => Self::NoMatch,
            RowStatus::Unchecked => Self::Unchecked,
            RowStatus::Deferred => Self::Deferred,
            RowStatus::Skipped => Self::Skipped,
        })
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Selected => "Source selected",
            Self::NeedsReview => "Needs review",
            Self::NoMatch => "No match",
            Self::Unchecked => "Unchecked",
            Self::Deferred => "Search deferred",
            Self::Skipped => "Skipped",
        }
    }
}

#[derive(Clone, Copy)]
enum RowStatus {
    Selected,
    Ambiguous,
    Minerva,
    EdgeEmu,
    NeedsReview,
    NoMatch,
    Unchecked,
    Deferred,
    Skipped,
}

impl RowStatus {
    fn from_row(row: &ReviewRow<'_>) -> Self {
        if row.skipped {
            Self::Skipped
        } else if row.warning
            || row.source_review.is_some()
            || row.discovery_needs_review
            || (row.provider.is_some() && row.review_reason.is_some())
        {
            Self::NeedsReview
        } else if row.ambiguity.is_some() {
            Self::Ambiguous
        } else if row.provider.is_none()
            && row.unresolved_discovery == Some(UnresolvedDiscovery::Deferred)
        {
            // A retained candidate can still be waiting for its bounded
            // metadata check. Keep that work visible in the matching filter.
            Self::Deferred
        } else if row.provider.is_none()
            && row.unresolved_discovery == Some(UnresolvedDiscovery::Unchecked)
        {
            Self::Unchecked
        } else if row.has_minerva_candidates {
            Self::Minerva
        } else if row.has_edge_emu_candidates {
            Self::EdgeEmu
        } else if row.provider.is_none() {
            match row.unresolved_discovery {
                Some(UnresolvedDiscovery::NoMatch) => Self::NoMatch,
                Some(UnresolvedDiscovery::Deferred) => Self::Deferred,
                Some(UnresolvedDiscovery::Unchecked) | None => Self::Unchecked,
            }
        } else {
            Self::Selected
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Selected => "Source selected",
            Self::Ambiguous => "Ambiguous",
            Self::Minerva => "Review MiNERVA",
            Self::EdgeEmu => "Review EdgeEmu",
            Self::NeedsReview => "Needs review",
            Self::NoMatch => "No match",
            Self::Unchecked => "Unchecked",
            Self::Deferred => "Search deferred",
            Self::Skipped => "Skipped",
        }
    }

    fn badge(self, dark: bool) -> Div {
        let (icon, light, dark_colors) = match self {
            Self::Selected => (IconName::Check, (0xe4eef8, 0x164b83), (0x223d59, 0xaad5ff)),
            Self::Ambiguous | Self::Minerva | Self::EdgeEmu | Self::NeedsReview => (
                IconName::TriangleAlert,
                (0xfff2dc, 0x805109),
                (0x46321c, 0xffd797),
            ),
            Self::NoMatch => (IconName::X, (0xeae6df, 0x45403b), (0x3e3934, 0xe4ddd4)),
            Self::Unchecked | Self::Deferred => {
                (IconName::Circle, (0xf2efea, 0x5b574f), (0x353430, 0xe0d9cc))
            }
            Self::Skipped => (IconName::Minus, (0xf0ebf2, 0x64556a), (0x3a303d, 0xe1cee5)),
        };
        let (background, foreground) = if dark { dark_colors } else { light };
        h_flex()
            .gap_1()
            .self_start()
            .px_2()
            .py(px(2.))
            .rounded_full()
            .bg(rgb(background))
            .text_color(rgb(foreground))
            .text_xs()
            .font_semibold()
            .child(Icon::new(icon).size(px(13.)).text_color(rgb(foreground)))
            .child(self.label())
    }
}

#[derive(Default)]
pub(crate) struct ReviewTable {
    pub(crate) rows: Vec<ReviewEntry>,
    pub(crate) archive_download: bool,
    pub(crate) workspace_checked: bool,
    pub(crate) sort: Option<TableSort>,
    viewport_width: Pixels,
}

#[derive(Clone)]
pub(crate) struct ReviewEntry {
    pub(crate) index: Option<usize>,
    pub(crate) set: SharedString,
    pub(crate) rom: SharedString,
    pub(crate) provider: Option<SharedString>,
    pub(crate) item_id: Option<SharedString>,
    pub(crate) file_path: Option<SharedString>,
    pub(crate) size: Option<u64>,
    pub(crate) transfer_size: Option<u64>,
    pub(crate) transfer_md5: Option<SharedString>,
    pub(crate) source_listing_sha256: Option<SharedString>,
    pub(crate) crc32: Option<SharedString>,
    pub(crate) md5: Option<SharedString>,
    pub(crate) sha1: Option<SharedString>,
    pub(crate) sha256: Option<SharedString>,
    pub(crate) evidence: Option<SharedString>,
    pub(crate) reason: Option<SharedString>,
    pub(crate) ambiguity: Option<AmbiguityDetails>,
    pub(crate) source_review: Option<SourceReview>,
    pub(crate) skipped: bool,
    pub(crate) last_outcome: Option<RowOutcome>,
    status: RowStatus,
}

#[derive(Clone)]
pub(crate) struct AmbiguityDetails {
    pub(crate) provider: &'static str,
    pub(crate) item_id: SharedString,
    pub(crate) total: usize,
    pub(crate) examples: Vec<SharedString>,
}

impl From<ReviewRow<'_>> for ReviewEntry {
    fn from(row: ReviewRow<'_>) -> Self {
        Self {
            index: row.index,
            set: display_text(row.set),
            rom: display_text(row.rom),
            provider: row.provider.map(display_text),
            item_id: row.item_id.as_deref().map(display_text),
            file_path: row.file_path.map(display_text),
            size: row.size,
            transfer_size: row.transfer_size,
            transfer_md5: row.transfer_md5.map(display_text),
            source_listing_sha256: row.source_listing_sha256.map(display_text),
            crc32: row.crc32.map(display_text),
            md5: row.md5.map(display_text),
            sha1: row.sha1.map(display_text),
            sha256: row.sha256.map(display_text),
            evidence: row.evidence.map(display_text),
            reason: row.review_reason.map(display_text),
            ambiguity: row.ambiguity.map(|ambiguity| AmbiguityDetails {
                provider: ambiguity.provider,
                item_id: ambiguity.item_id.clone().into(),
                total: ambiguity.total,
                examples: ambiguity.examples.iter().cloned().map(Into::into).collect(),
            }),
            source_review: row.source_review,
            skipped: row.skipped,
            last_outcome: None,
            status: RowStatus::from_row(&row),
        }
    }
}

pub(crate) fn display_text(value: &str) -> SharedString {
    const MAX_DISPLAY_BYTES: usize = 2048;
    if value.len() > MAX_DISPLAY_BYTES {
        format!(
            "{}…",
            &value[..value.floor_char_boundary(MAX_DISPLAY_BYTES)]
        )
        .into()
    } else {
        value.to_owned().into()
    }
}

impl ReviewEntry {
    /// The compact line and the full accessible description share the same
    /// review evidence. Neither implies that a candidate has been accepted.
    fn review_hint(&self) -> Option<(&str, String)> {
        let (short, action) = match self.status {
            RowStatus::Skipped => ("No download", "Open ROM details to restore this row."),
            RowStatus::Ambiguous => ("Equal matches", "Open ROM details to compare candidates."),
            RowStatus::Minerva | RowStatus::EdgeEmu => (
                self.reason.as_deref().unwrap_or("Candidate choices"),
                "Open ROM details to compare candidates before choosing a source.",
            ),
            RowStatus::NeedsReview => {
                let reason = match self.source_review {
                    Some(SourceReview::Disabled) => "Source disabled",
                    Some(SourceReview::Unavailable) => "File unavailable",
                    Some(SourceReview::NeedsAccess) => "Access required",
                    Some(SourceReview::Changed) => "Listing changed",
                    Some(SourceReview::MissingManifest) => "Manifest needed",
                    Some(SourceReview::CouldNotCheck) => "Check failed",
                    Some(SourceReview::CheckPending) => "Check pending",
                    None => self.reason.as_deref().unwrap_or("Check source details"),
                };
                (
                    reason,
                    "Open ROM details to inspect the evidence before selecting a source.",
                )
            }
            _ => return None,
        };
        let reason = self
            .source_review
            .map(SourceReview::reason)
            .or(self.reason.as_deref())
            .unwrap_or(short);
        Some((short, format!("{reason} {action}")))
    }

    fn cell(&self, column: usize, archive_download: bool) -> SharedString {
        if archive_download {
            return match column {
                0 => self.file_path.clone().unwrap_or_else(|| self.rom.clone()),
                1 => self
                    .transfer_size
                    .map_or_else(|| "Unknown".into(), |bytes| format!("{bytes}").into()),
                _ if self.reason.is_some() || self.file_path.is_none() => "Unavailable".into(),
                _ if self.skipped => "Excluded".into(),
                _ => "Included".into(),
            };
        }
        match column {
            0 => format!("{}\n{}", self.set, self.rom).into(),
            1 => self.size.map_or_else(|| "Unknown".into(), compact_bytes),
            _ => match self.review_hint() {
                Some((_, detail)) => format!("{}. {detail}", self.status.label()).into(),
                None => self.status.label().into(),
            },
        }
    }
}

/// Filter and sort borrowed full-data rows before constructing a bounded page.
/// Stable sorting keeps equal values in original plan order; indices continue
/// to identify the source-choice and recovery rows after their positions change.
pub(crate) fn ordered_review_rows<'a>(
    rows: impl Iterator<Item = ReviewRow<'a>>,
    filter: Option<CoverageFilter>,
    sort: Option<TableSort>,
    archive: bool,
    outcome: impl Fn(usize) -> Option<RowOutcome>,
) -> Vec<(ReviewRow<'a>, Option<RowOutcome>)> {
    let mut rows: Vec<_> = rows
        .filter(|row| filter.is_none_or(|filter| CoverageFilter::from_row(row) == Some(filter)))
        .map(|row| {
            let last = row.index.and_then(&outcome);
            (row, last)
        })
        .collect();
    if let Some(sort) = sort {
        rows.sort_by(|(a, a_outcome), (b, b_outcome)| {
            let order = match sort.column {
                0 if archive => a
                    .file_path
                    .unwrap_or(a.rom)
                    .cmp(b.file_path.unwrap_or(b.rom)),
                0 => a.set.cmp(b.set).then_with(|| a.rom.cmp(b.rom)),
                1 => optional_size(
                    if archive { a.transfer_size } else { a.size },
                    if archive { b.transfer_size } else { b.size },
                ),
                2 if archive => archive_status(a).cmp(&archive_status(b)),
                2 => {
                    status_order(RowStatus::from_row(a)).cmp(&status_order(RowStatus::from_row(b)))
                }
                _ => outcome_order(*a_outcome).cmp(&outcome_order(*b_outcome)),
            };
            sort.order(order)
        });
    }
    rows
}

fn optional_size(a: Option<u64>, b: Option<u64>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn archive_status(row: &ReviewRow<'_>) -> u8 {
    if row.review_reason.is_some() || row.file_path.is_none() {
        2
    } else if row.skipped {
        1
    } else {
        0
    }
}

fn status_order(status: RowStatus) -> u8 {
    match status {
        RowStatus::Unchecked | RowStatus::Deferred => 0,
        RowStatus::NoMatch => 1,
        RowStatus::Ambiguous => 2,
        RowStatus::Minerva => 3,
        RowStatus::EdgeEmu => 4,
        RowStatus::NeedsReview => 5,
        RowStatus::Selected => 6,
        RowStatus::Skipped => 7,
    }
}

fn outcome_order(outcome: Option<RowOutcome>) -> u8 {
    match outcome {
        Some(RowOutcome::Pending) => 0,
        Some(RowOutcome::Verified) => 1,
        Some(RowOutcome::AlreadyVerified) => 2,
        Some(RowOutcome::Failed) => 3,
        Some(RowOutcome::Unresolved) => 4,
        Some(RowOutcome::NeedsReview) => 5,
        Some(RowOutcome::Skipped) => 6,
        Some(RowOutcome::Stopped) => 7,
        None => 8,
    }
}

fn compact_bytes(bytes: u64) -> SharedString {
    [
        (1_u64 << 40, "TiB"),
        (1 << 30, "GiB"),
        (1 << 20, "MiB"),
        (1 << 10, "KiB"),
    ]
    .into_iter()
    .find(|(unit, _)| bytes >= *unit)
    .map_or_else(
        || format!("{bytes} B").into(),
        |(unit, label)| format!("{:.1} {label}", bytes as f64 / unit as f64).into(),
    )
}

fn name_cell(id: impl Into<ElementId>, name: &SharedString) -> Stateful<Div> {
    let tooltip = name.clone();
    div()
        .id(id)
        .truncate()
        // Each fixed-height row has exactly one set line and one ROM line.
        // Keep both the identifying title and its region/revision suffix.
        .text_ellipsis_middle()
        .h(px(16.))
        .line_height(px(16.))
        .tooltip(move |window, cx| {
            Tooltip::new(tooltip.clone())
                .max_w(px(420.))
                .build(window, cx)
        })
        .child(name.clone())
}

impl TableDelegate for ReviewTable {
    fn columns_count(&self, _: &App) -> usize {
        self.columns().len() + usize::from(self.workspace_checked)
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, ix: usize, _: &App) -> Column {
        let (id, label, width) = if self.workspace_checked && ix == self.columns().len() {
            ("last-outcome", "Last outcome", 146.)
        } else {
            self.columns()[ix]
        };
        let width = if ix == 0 {
            let other_columns = self
                .columns()
                .iter()
                .skip(1)
                .map(|(_, _, width)| width)
                .sum::<f32>()
                + if self.workspace_checked { 146. } else { 0. };
            // Reserve the visible vertical scrollbar. The name column receives
            // the remaining width without resizing the inspector or the rows.
            px(width).max(self.viewport_width - px(other_columns + 16.))
        } else {
            px(width)
        };
        let column = Column::new(id, label).width(width).movable(false);
        if self.archive_download {
            column
        } else {
            column.paddings(Edges {
                top: px(0.),
                right: px(6.),
                bottom: px(0.),
                left: px(6.),
            })
        }
    }

    fn render_th(
        &mut self,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let header = sort_header(
            ("plan-sort", column),
            self.column(column, cx).name,
            column,
            self.sort,
        );
        let header = header.when(column == 1, |header| header.justify_end());
        #[cfg(test)]
        let header = header.when(column == 1, |header| {
            header.debug_selector(|| "plan-size-header".into())
        });
        header.on_click(cx.listener(move |table, _, _, cx| {
            let sort = TableSort::next(table.delegate().sort, column);
            table.delegate_mut().sort = sort;
            cx.notify();
        }))
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if self.archive_download {
            return div()
                .w_full()
                .truncate()
                .when(column == 1, |cell| cell.text_right())
                .child(self.cell(row, column).unwrap_or_default());
        }
        let Some(entry) = self.rows.get(row) else {
            return div();
        };
        let cell = v_flex().min_w_0().h_full().justify_center().text_xs();
        #[cfg(test)]
        let cell = cell.when(row == 0 && column == 1, |cell| {
            cell.debug_selector(|| "plan-size-first-cell".into())
        });
        match column {
            0 => cell
                .child(name_cell(("plan-set-name", row), &entry.set).font_semibold())
                .child(
                    name_cell(("plan-rom-name", row), &entry.rom)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(cx.theme().muted_foreground),
                ),
            1 => {
                let exact: SharedString = entry.size.map_or_else(
                    || "Expected size unavailable".into(),
                    |bytes| format!("{bytes} bytes").into(),
                );
                cell.child(
                    div()
                        .id(("plan-rom-size", row))
                        .w_full()
                        .text_right()
                        .truncate()
                        .tooltip(move |window, cx| Tooltip::new(exact.clone()).build(window, cx))
                        .child(entry.cell(column, false)),
                )
            }
            2 => cell
                .child(entry.status.badge(cx.theme().is_dark()))
                .when_some(entry.review_hint(), |cell, (reason, detail)| {
                    cell.child(
                        div()
                            .id(("plan-review-hint", row))
                            // DAT descriptions put the specific problem at the end.
                            .truncate()
                            .text_ellipsis_start()
                            .h(px(16.))
                            .line_height(px(16.))
                            .tooltip(move |window, cx| {
                                Tooltip::new(detail.clone())
                                    .max_w(px(420.))
                                    .build(window, cx)
                            })
                            .child(reason.to_owned()),
                    )
                }),
            _ => cell.child(
                div()
                    .truncate()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(self.cell(row, column).unwrap_or_default()),
            ),
        }
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        if !self.archive_download && column == 1 {
            return self.rows.get(row).map(|entry| {
                entry.size.map_or_else(
                    || "Expected size unavailable".into(),
                    |bytes| format!("{bytes} bytes").into(),
                )
            });
        }
        self.cell(row, column)
    }
}

impl ReviewTable {
    pub(crate) fn set_viewport_width(&mut self, width: Pixels) -> bool {
        let width = px(f32::from(width).floor());
        if self.viewport_width == width {
            return false;
        }
        self.viewport_width = width;
        true
    }

    fn cell(&self, row: usize, column: usize) -> Option<SharedString> {
        let entry = self.rows.get(row)?;
        if self.workspace_checked && column == self.columns().len() {
            return entry.last_outcome.map(|outcome| outcome.label().into());
        }
        Some(entry.cell(column, self.archive_download))
    }

    fn columns(&self) -> &'static [(&'static str, &'static str, f32)] {
        if self.archive_download {
            &[
                ("file", "Source file", 248.),
                ("bytes", "Bytes", 88.),
                ("status", "Status", 102.),
            ]
        } else {
            &[
                ("set-rom", "Set / ROM", 220.),
                ("size", "Size", 84.),
                ("status", "Status", 160.),
            ]
        }
    }
}

#[cfg(test)]
mod sorting_tests {
    use super::*;

    fn row(index: usize, name: &str, size: u64) -> ReviewRow<'_> {
        ReviewRow {
            index: Some(index),
            skipped: false,
            provider: Some("BitTorrent"),
            set: name,
            rom: name,
            item_id: None,
            file_path: Some(name),
            size: Some(size),
            transfer_size: Some(size),
            transfer_md5: None,
            source_listing_sha256: None,
            crc32: None,
            md5: None,
            sha1: None,
            sha256: None,
            review_reason: None,
            source_review: None,
            evidence: None,
            ambiguity: None,
            has_minerva_candidates: false,
            has_edge_emu_candidates: false,
            discovery_needs_review: false,
            unresolved_discovery: None,
            warning: false,
        }
    }

    #[test]
    fn deferred_unchecked_and_no_match_remain_distinct_review_filters() {
        let rows: Vec<_> = [
            UnresolvedDiscovery::Unchecked,
            UnresolvedDiscovery::Deferred,
            UnresolvedDiscovery::NoMatch,
        ]
        .into_iter()
        .enumerate()
        .map(|(index, discovery)| {
            let mut row = row(index, "owned.bin", 3);
            row.provider = None;
            row.unresolved_discovery = Some(discovery);
            row
        })
        .collect();
        let mut coverage = ReviewCoverage::default();
        for row in &rows {
            coverage.record(row);
        }
        assert_eq!(
            (
                coverage.unchecked,
                coverage.deferred,
                coverage.no_match,
                coverage.total()
            ),
            (1, 1, 1, 3)
        );
        assert!(CoverageFilter::from_row(&rows[0]) == Some(CoverageFilter::Unchecked));
        assert!(CoverageFilter::from_row(&rows[1]) == Some(CoverageFilter::Deferred));
        assert!(CoverageFilter::from_row(&rows[2]) == Some(CoverageFilter::NoMatch));
        let filtered = ordered_review_rows(
            rows.into_iter(),
            Some(CoverageFilter::Deferred),
            None,
            false,
            |_| None,
        );
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].0.index, Some(1));
        assert_eq!(
            ReviewEntry::from(filtered.into_iter().next().unwrap().0)
                .status
                .label(),
            "Search deferred"
        );
    }

    #[test]
    fn metadata_candidates_keep_deferred_filters_without_hiding_explicit_review() {
        let rows: Vec<_> = (0..5)
            .map(|index| {
                let mut row = row(index, "owned-metadata.bin", 3);
                row.provider = None;
                row.has_minerva_candidates = true;
                row.review_reason = Some("Torrent metadata has not been checked");
                row.unresolved_discovery = Some(UnresolvedDiscovery::Deferred);
                match index {
                    1 => row.unresolved_discovery = Some(UnresolvedDiscovery::Unchecked),
                    2 => {
                        row.discovery_needs_review = true;
                        row.review_reason =
                            Some("The selected torrent crosses a reviewed boundary");
                    }
                    3 => {
                        row.warning = true;
                        row.review_reason = Some("The catalog marks this component as a bad dump");
                    }
                    4 => {
                        row.unresolved_discovery = None;
                        row.review_reason =
                            Some("Choose a torrent member after reviewing metadata");
                    }
                    _ => {}
                }
                row
            })
            .collect();
        let mut coverage = ReviewCoverage::default();
        for row in &rows {
            coverage.record(row);
        }
        assert_eq!(
            (coverage.deferred, coverage.unchecked, coverage.needs_review),
            (1, 1, 3)
        );
        assert!(matches!(
            RowStatus::from_row(&rows[2]),
            RowStatus::NeedsReview
        ));
        assert!(matches!(
            RowStatus::from_row(&rows[3]),
            RowStatus::NeedsReview
        ));
        assert!(matches!(RowStatus::from_row(&rows[4]), RowStatus::Minerva));
        let filtered = ordered_review_rows(
            rows.into_iter(),
            Some(CoverageFilter::Deferred),
            None,
            false,
            |_| None,
        );
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].0.index, Some(0));
        assert!(
            filtered[0].0.has_minerva_candidates,
            "candidate inspection remains available"
        );
        assert_eq!(
            ReviewEntry::from(filtered.into_iter().next().unwrap().0)
                .status
                .label(),
            "Search deferred"
        );
    }

    #[test]
    fn plan_sort_and_state_filter_apply_before_page_selection() {
        let names: Vec<_> = (0..620)
            .map(|index| format!("owned-{index:04}.bin"))
            .collect();
        let rows = names.iter().enumerate().map(|(index, name)| {
            let mut row = row(index, name, index as u64);
            if index % 2 == 1 {
                row.provider = None;
            }
            row
        });
        let ordered = ordered_review_rows(
            rows,
            Some(CoverageFilter::Selected),
            Some(TableSort {
                column: 0,
                descending: true,
            }),
            false,
            |index| {
                Some(if index == 2 {
                    RowOutcome::Failed
                } else {
                    RowOutcome::Verified
                })
            },
        );
        assert_eq!(ordered.len(), 310);
        assert_eq!(ordered[0].0.index, Some(618));
        assert_eq!(ordered[PAGE_SIZE].0.index, Some(218));
        // The retained source/recovery identity is index 2 even after it moves
        // to another page; its recorded outcome moves with that same row.
        let position = ordered
            .iter()
            .position(|(row, _)| row.index == Some(2))
            .unwrap();
        assert_eq!(position, 308);
        assert_eq!(ordered[position].1, Some(RowOutcome::Failed));
        assert_eq!(
            ReviewEntry::from(ordered.into_iter().nth(position).unwrap().0).index,
            Some(2)
        );
    }

    #[test]
    fn sizes_are_numeric_with_stable_ties_for_both_review_modes() {
        for archive in [false, true] {
            for (descending, expected) in [(false, vec![1, 2, 3, 0]), (true, vec![0, 2, 3, 1])] {
                let rows = [100, 2, 10, 10]
                    .into_iter()
                    .enumerate()
                    .map(|(index, size)| row(index, "owned.bin", size));
                let ordered = ordered_review_rows(
                    rows,
                    None,
                    Some(TableSort {
                        column: 1,
                        descending,
                    }),
                    archive,
                    |_| None,
                );
                assert_eq!(
                    ordered
                        .iter()
                        .map(|(row, _)| row.index.unwrap())
                        .collect::<Vec<_>>(),
                    expected,
                    "archive={archive}, descending={descending}"
                );
            }
        }
    }

    #[test]
    fn state_and_recorded_outcome_have_defined_workflow_order() {
        let rows = (0..4).map(|index| {
            let mut row = row(index, "owned.bin", 10);
            match index {
                1 => row.provider = None,
                2 => row.skipped = true,
                3 => row.discovery_needs_review = true,
                _ => {}
            }
            row
        });
        let ordered = ordered_review_rows(
            rows,
            None,
            Some(TableSort {
                column: 2,
                descending: false,
            }),
            false,
            |_| None,
        );
        assert_eq!(
            ordered
                .iter()
                .map(|(row, _)| row.index.unwrap())
                .collect::<Vec<_>>(),
            vec![1, 3, 0, 2]
        );
        let rows = (0..4).map(|index| row(index, "owned.bin", 10));
        let ordered = ordered_review_rows(
            rows,
            None,
            Some(TableSort {
                column: 3,
                descending: false,
            }),
            false,
            |index| {
                [
                    Some(RowOutcome::Failed),
                    None,
                    Some(RowOutcome::Verified),
                    Some(RowOutcome::Pending),
                ][index]
            },
        );
        assert_eq!(
            ordered
                .iter()
                .map(|(row, _)| row.index.unwrap())
                .collect::<Vec<_>>(),
            vec![3, 2, 0, 1]
        );
    }
}
