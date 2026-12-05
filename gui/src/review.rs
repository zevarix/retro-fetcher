use gpui_base::StyledExt;
use gpui_kit::assets::IconName;
use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::{
    App, Context, Div, Edges, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px, rgb,
};
use retro_fetcher::application::{ReviewRow, RowOutcome, SourceReview, UnresolvedDiscovery};

pub(crate) const PAGE_SIZE: usize = 200;

#[derive(Default)]
pub(crate) struct ReviewCoverage {
    pub(crate) selected: usize,
    pub(crate) needs_review: usize,
    pub(crate) no_match: usize,
    pub(crate) unchecked: usize,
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
            Some(CoverageFilter::Skipped) => self.skipped += 1,
            None => self.warnings += 1,
        }
    }

    pub(crate) fn total(&self) -> usize {
        self.selected + self.needs_review + self.no_match + self.unchecked + self.skipped
    }

    pub(crate) fn count(&self, filter: CoverageFilter) -> usize {
        match filter {
            CoverageFilter::Selected => self.selected,
            CoverageFilter::NeedsReview => self.needs_review,
            CoverageFilter::NoMatch => self.no_match,
            CoverageFilter::Unchecked => self.unchecked,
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
            RowStatus::Skipped => Self::Skipped,
        })
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Selected => "Source selected",
            Self::NeedsReview => "Needs review",
            Self::NoMatch => "No match",
            Self::Unchecked => "Unchecked",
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
    Skipped,
}

impl RowStatus {
    fn from_row(row: &ReviewRow<'_>) -> Self {
        if row.skipped {
            Self::Skipped
        } else if row.ambiguity.is_some() {
            Self::Ambiguous
        } else if row.has_minerva_candidates {
            Self::Minerva
        } else if row.has_edge_emu_candidates {
            Self::EdgeEmu
        } else if row.warning
            || row.source_review.is_some()
            || row.discovery_needs_review
            || (row.provider.is_some() && row.review_reason.is_some())
        {
            Self::NeedsReview
        } else if row.provider.is_none() {
            match row.unresolved_discovery {
                Some(UnresolvedDiscovery::NoMatch) => Self::NoMatch,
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
            Self::Skipped => "Skipped",
        }
    }

    fn badge(self, dark: bool) -> Div {
        let (icon, light, dark_colors) = match self {
            Self::Selected => (IconName::Check, (0x252321, 0xffffff), (0xe4ddd4, 0x272322)),
            Self::Ambiguous | Self::Minerva | Self::EdgeEmu | Self::NeedsReview => (
                IconName::Diamond,
                (0xfff2dc, 0x805109),
                (0x46321c, 0xffd797),
            ),
            Self::NoMatch => (IconName::X, (0xeae6df, 0x45403b), (0x3e3934, 0xe4ddd4)),
            Self::Unchecked => (IconName::Circle, (0xf2efea, 0x5b574f), (0x353430, 0xe0d9cc)),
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
            .child(Icon::new(icon).size(px(11.)))
            .child(self.label())
    }
}

#[derive(Default)]
pub(crate) struct ReviewTable {
    pub(crate) rows: Vec<ReviewEntry>,
    pub(crate) archive_download: bool,
    pub(crate) workspace_checked: bool,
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
    fn cell(&self, column: usize, archive_download: bool) -> SharedString {
        if archive_download {
            return match column {
                0 => self.file_path.clone().unwrap_or_else(|| self.rom.clone()),
                1 => self.item_id.clone().unwrap_or_default(),
                2 => self
                    .transfer_size
                    .map_or_else(|| "Unknown".into(), |bytes| format!("{bytes}").into()),
                _ if self.reason.is_some() || self.file_path.is_none() => "Unavailable".into(),
                _ if self.skipped => "Excluded".into(),
                _ => "Included".into(),
            };
        }
        match column {
            0 => self
                .index
                .map_or_else(|| "—".into(), |index| (index + 1).to_string().into()),
            1 => format!("{}\n{}", self.set, self.rom).into(),
            2 => self
                .size
                .map_or_else(|| "Unknown".into(), |bytes| format!("{bytes} bytes").into()),
            3 => self.dat_digest_label(),
            _ => self.status.label().into(),
        }
    }

    fn dat_digest_label(&self) -> SharedString {
        let digests = [
            (self.sha256.is_some(), "SHA-256"),
            (self.md5.is_some(), "MD5"),
            (self.sha1.is_some(), "SHA-1"),
            (self.crc32.is_some(), "CRC32"),
        ];
        let mut labels: Vec<_> = digests
            .into_iter()
            .filter_map(|(available, label)| available.then_some(label))
            .collect();
        if labels.is_empty() {
            return "None".into();
        }
        if self.sha256.is_none() {
            labels.push("no SHA-256");
        }
        let (first, second) = labels.split_at(labels.len().min(2));
        if second.is_empty() {
            first.join(" · ").into()
        } else {
            format!("{}\n{}", first.join(" · "), second.join(" · ")).into()
        }
    }
}

fn name_cell(id: impl Into<ElementId>, name: &SharedString) -> Stateful<Div> {
    let tooltip = name.clone();
    div()
        .id(id)
        .whitespace_normal()
        // Keep trailing region and revision details when the fixed row fills.
        .text_ellipsis_start()
        .line_clamp(2)
        .max_h(px(22.))
        .line_height(px(11.))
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
        let column = Column::new(id, label).width(px(width)).movable(false);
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
        let header = div().w_full().child(self.column(column, cx).name);
        if self.archive_download {
            header
        } else {
            header
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
        }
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
                .truncate()
                .child(self.cell(row, column).unwrap_or_default());
        }
        let Some(entry) = self.rows.get(row) else {
            return div();
        };
        let cell = v_flex().min_w_0().h_full().justify_center().text_xs();
        match column {
            1 => cell
                .child(name_cell(("plan-set-name", row), &entry.set).font_semibold())
                .child(
                    name_cell(("plan-rom-name", row), &entry.rom)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_color(cx.theme().muted_foreground),
                ),
            2 => cell.child(
                div()
                    .whitespace_normal()
                    .text_ellipsis_middle()
                    .line_clamp(2)
                    .line_height(px(13.))
                    .child(entry.cell(column, false)),
            ),
            3 => cell.child(
                div()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_size(px(11.))
                    .line_height(px(13.))
                    .child(entry.dat_digest_label()),
            ),
            4 => cell.child(entry.status.badge(cx.theme().is_dark())),
            _ => cell.child(
                div()
                    .truncate()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(self.cell(row, column).unwrap_or_default()),
            ),
        }
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        self.cell(row, column)
    }
}

impl ReviewTable {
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
                ("file", "Source file", 340.),
                ("item", "Source item", 160.),
                ("bytes", "Transfer bytes", 120.),
                ("status", "Status", 112.),
            ]
        } else {
            &[
                ("row", "Row", 52.),
                ("set-rom", "Set / ROM", 320.),
                ("size", "Size", 96.),
                ("dat-digests", "Digests in DAT", 120.),
                ("status", "Status", 134.),
            ]
        }
    }
}
