//! Bounded native rows for the approved batch activity queue.
//!
//! The queue owns run identity and outcomes. This delegate caches one visible
//! page of presentation cells, so byte ticks never rebuild the full component
//! list or replace the table entity.

use std::sync::Arc;

use crate::activity::{ActivityQueue, QueueFilter, QueuePhase, QueueRowView};
use crate::review::display_text;
use crate::table_controls::{TableSort, inline_sort_header};
use gpui_base::StyledExt;
use gpui_kit::component::table::{Column, TableDelegate, TableSelection, TableState};
use gpui_kit::component::{
    ActiveTheme as _, IconName, button::ButtonVariants as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

pub(crate) const ACTIVITY_PAGE_SIZE: usize = 200;

#[derive(Default)]
pub(crate) struct ActivityTable {
    rows: Vec<ActivityCell>,
    // Local to the visible page. Only the window owns the run-wide selection.
    pub(crate) displayed_selection: TableSelection,
    viewport_width: Pixels,
    page_key: Option<PageKey>,
    scope_ordinals: Vec<usize>,
    pub(crate) sort: Option<TableSort>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PageKey {
    revision: u64,
    page: usize,
    scope: Option<(QueueFilter, usize)>,
}

struct ActivityCell {
    row: usize,
    name: Arc<str>,
    catalog: Arc<str>,
    name_label: SharedString,
    catalog_label: SharedString,
    review_reason: Option<Arc<str>>,
    phase: QueuePhase,
    size_label: &'static str,
    bytes: Option<(u64, u64)>,
}

impl ActivityCell {
    fn new(row: QueueRowView<'_>) -> Self {
        Self {
            row: row.row,
            name: Arc::clone(row.name),
            catalog: Arc::clone(row.catalog),
            name_label: display_text(row.name),
            catalog_label: display_text(row.catalog),
            review_reason: row
                .detail
                .filter(|_| row.phase == QueuePhase::NeedsReview)
                .cloned(),
            phase: row.phase,
            size_label: row.size_label(),
            bytes: row.bytes,
        }
    }

    fn size_detail(&self) -> SharedString {
        let label = self.size_label;
        match self.bytes {
            Some((size, _)) if self.phase.shows_output() => {
                format!("{label} · {size} bytes").into()
            }
            Some((received, total)) if total > 0 => {
                format!("{label} · {received} of {total} bytes").into()
            }
            Some((received, _)) => format!("{label} · {received} bytes · total unknown").into(),
            None => "Size unavailable".into(),
        }
    }

    fn same_component(&self, row: QueueRowView<'_>) -> bool {
        self.row == row.row
            && Arc::ptr_eq(&self.name, row.name)
            && Arc::ptr_eq(&self.catalog, row.catalog)
    }
}

impl ActivityTable {
    pub(crate) fn update_page(&mut self, queue: &ActivityQueue, page: usize) -> bool {
        let key = PageKey {
            revision: queue.revision(),
            page,
            scope: None,
        };
        if self.page_key == Some(key) {
            return false;
        }
        self.page_key = Some(key);
        let visible =
            queue.visible_rows(page.saturating_mul(ACTIVITY_PAGE_SIZE), ACTIVITY_PAGE_SIZE);
        self.update_rows(visible)
    }

    /// Recovery review presents the exact approved subset, independently of
    /// ordinary search/outcome filters. Cache identity includes the exact subset,
    /// so replacing it with another subset of the same size refreshes the rows.
    pub(crate) fn update_scope(
        &mut self,
        queue: &ActivityQueue,
        ordinals: &[usize],
        page: usize,
        kind: QueueFilter,
    ) -> bool {
        let key = PageKey {
            revision: queue.revision(),
            page,
            scope: Some((kind, ordinals.len())),
        };
        if self.page_key == Some(key) && self.scope_ordinals == ordinals {
            return false;
        }
        self.page_key = Some(key);
        if self.scope_ordinals != ordinals {
            self.scope_ordinals.clear();
            self.scope_ordinals.extend_from_slice(ordinals);
        }
        let visible = queue.scope_rows(
            ordinals,
            page.saturating_mul(ACTIVITY_PAGE_SIZE),
            ACTIVITY_PAGE_SIZE,
        );
        self.update_rows(visible)
    }

    fn update_rows(&mut self, visible: Vec<QueueRowView<'_>>) -> bool {
        if self.rows.len() != visible.len()
            || !self
                .rows
                .iter()
                .zip(&visible)
                .all(|(cell, row)| cell.same_component(*row))
        {
            self.rows = visible.into_iter().map(ActivityCell::new).collect();
            return true;
        }
        let mut changed = false;
        for (cell, row) in self.rows.iter_mut().zip(visible) {
            let reason = row.detail.filter(|_| row.phase == QueuePhase::NeedsReview);
            if cell.phase != row.phase
                || cell.bytes != row.bytes
                || cell.review_reason.as_ref() != reason
            {
                cell.review_reason = reason.cloned();
                cell.phase = row.phase;
                cell.size_label = row.size_label();
                cell.bytes = row.bytes;
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn invalidate(&mut self) {
        self.page_key = None;
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn global_row(&self, displayed: usize) -> Option<usize> {
        self.rows.get(displayed).map(|row| row.row)
    }

    pub(crate) fn displayed_row(&self, global: usize) -> Option<usize> {
        self.rows.iter().position(|row| row.row == global)
    }

    pub(crate) fn set_viewport_width(&mut self, width: Pixels) -> bool {
        let width = px(f32::from(width).floor());
        if self.viewport_width == width {
            return false;
        }
        self.viewport_width = width;
        true
    }
}

impl TableDelegate for ActivityTable {
    fn columns_count(&self, _: &App) -> usize {
        3
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, index: usize, _: &App) -> Column {
        let state_width = px(148.);
        let progress_width = px(108.);
        let (id, name, width) = match index {
            0 => (
                "component",
                "Component / catalog",
                px(196.).max(self.viewport_width - state_width - progress_width - px(16.)),
            ),
            1 => ("state", "State", state_width),
            _ => ("progress", "Bytes", progress_width),
        };
        Column::new(id, name)
            .width(width)
            .movable(false)
            .paddings(Edges {
                top: px(0.),
                right: px(6.),
                bottom: px(0.),
                left: px(6.),
            })
    }

    fn render_th(
        &mut self,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        inline_sort_header(
            ("activity-sort", column),
            self.column(column, cx).name,
            column,
            self.sort,
        )
        .when(column == 2, |header| header.justify_end())
        .when(
            self.sort.is_some_and(|sort| sort.column == column),
            |header| header.primary(),
        )
        .when(
            self.displayed_selection == TableSelection::Column(column),
            |button| button.primary().icon(IconName::Check).toggled(true),
        )
        .on_click(cx.listener(move |table, _, _, cx| {
            let sort = TableSort::next(table.delegate().sort, column);
            table.delegate_mut().sort = sort;
            cx.notify();
        }))
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div().id(("row", row)).relative().when(
            self.displayed_selection == TableSelection::Row(row),
            |line| {
                line.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(2.))
                        .bg(cx.theme().table_active_border),
                )
            },
        )
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(cell) = self.rows.get(row) else {
            return div();
        };
        let body = v_flex().min_w_0().h_full().justify_center().text_xs();
        match column {
            0 => {
                let context = cell.review_reason.as_deref().map_or_else(
                    || cell.catalog_label.clone(),
                    |reason| format!("{reason} · {}", cell.catalog_label).into(),
                );
                body.child(
                    div()
                        .id(("activity-component-name", cell.row))
                        .font_family(cx.theme().mono_font_family.clone())
                        .min_w_0()
                        .h(px(16.))
                        .line_height(px(16.))
                        .truncate()
                        .font_semibold()
                        .child(cell.name_label.clone()),
                )
                .child(
                    div()
                        .id(("activity-component-catalog", cell.row))
                        .min_w_0()
                        .h(px(16.))
                        .line_height(px(16.))
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(context),
                )
            }
            1 if cell.phase == QueuePhase::NeedsReview => body
                .child(phase_badge(cell.phase, cx))
                .child(div().line_height(px(16.)).child("Review in Plan")),
            1 => body.child(phase_badge(cell.phase, cx)),
            _ => {
                let body = body.w_full().text_right();
                let Some((received, total)) = cell.bytes else {
                    return body.child("—");
                };
                let (value, unit) = compact_bytes(received);
                let progress = if cell.phase.shows_output() {
                    format!("{value} {unit}")
                } else if total == 0 {
                    format!("{value} {unit} / ?")
                } else {
                    let (limit, scale) = compact_bytes(total);
                    if unit == scale || received == 0 {
                        format!("{value}/{limit} {scale}")
                    } else {
                        format!("{value} {unit}/{limit} {scale}")
                    }
                };
                body.child(
                    v_flex()
                        .w_full()
                        .line_height(px(16.))
                        .child(div().truncate().child(progress))
                        .child(
                            div()
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(cell.size_label),
                        ),
                )
            }
        }
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        let cell = self.rows.get(row)?;
        Some(match column {
            // Some native bridges expose row focus but omit the grid selection.
            // The default accessible row name includes this first cell.
            0 if self.displayed_selection == TableSelection::Row(row) => {
                format!("Selected · {} · {}", cell.name_label, cell.catalog_label).into()
            }
            0 => format!("{} · {}", cell.name_label, cell.catalog_label).into(),
            1 if cell.phase == QueuePhase::NeedsReview => {
                let reason = cell
                    .review_reason
                    .as_deref()
                    .unwrap_or("Reason unavailable");
                format!("Needs review · {reason} · Review in Plan").into()
            }
            1 => cell.phase.label().into(),
            _ => cell.size_detail(),
        })
    }
}

pub(crate) fn phase_badge(phase: QueuePhase, cx: &App) -> Div {
    let (background, foreground) = match phase {
        QueuePhase::Active | QueuePhase::Verifying if cx.theme().is_dark() => (0x223d59, 0xaad5ff),
        QueuePhase::Active | QueuePhase::Verifying => (0xe4eef8, 0x164b83),
        QueuePhase::Verified | QueuePhase::AlreadyVerified if cx.theme().is_dark() => {
            (0x253c2e, 0xbcebc9)
        }
        QueuePhase::Verified | QueuePhase::AlreadyVerified => (0xe5f2e9, 0x245c34),
        QueuePhase::Failed if cx.theme().is_dark() => (0x4a2827, 0xffc6bf),
        QueuePhase::Failed => (0xffe7e3, 0x8d2723),
        QueuePhase::NeedsReview
        | QueuePhase::Unresolved
        | QueuePhase::WaitingForPeers
        | QueuePhase::WaitingForPieces
            if cx.theme().is_dark() =>
        {
            (0x463a23, 0xffdfa0)
        }
        QueuePhase::NeedsReview
        | QueuePhase::Unresolved
        | QueuePhase::WaitingForPeers
        | QueuePhase::WaitingForPieces => (0xfff2d7, 0x765116),
        _ if cx.theme().is_dark() => (0x343432, 0xe0ddd6),
        _ => (0xebe8e1, 0x49453e),
    };
    h_flex()
        .self_start()
        .min_w_0()
        .px_2()
        .py(px(2.))
        .rounded_full()
        .bg(rgb(background))
        .text_color(rgb(foreground))
        .text_xs()
        .font_semibold()
        .child(phase.label())
}

fn compact_bytes(bytes: u64) -> (String, &'static str) {
    for (unit, label) in [
        (1_u64 << 40, "TiB"),
        (1 << 30, "GiB"),
        (1 << 20, "MiB"),
        (1 << 10, "KiB"),
    ] {
        if bytes >= unit {
            return (format!("{:.1}", bytes as f64 / unit as f64), label);
        }
    }
    (bytes.to_string(), "B")
}
