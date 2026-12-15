//! Bounded native rows for the approved batch activity queue.
//!
//! The queue owns run identity and outcomes. This delegate caches one visible
//! page of presentation cells, so byte ticks never rebuild the full component
//! list or replace the table entity.

use std::sync::Arc;

use crate::activity::{ActivityQueue, QueueFilter, QueuePhase, QueueRowView};
use crate::review::display_text;
use crate::table_controls::{TableSort, sort_header};
use gpui_base::StyledExt;
use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

pub(crate) const ACTIVITY_PAGE_SIZE: usize = 200;

#[derive(Default)]
pub(crate) struct ActivityTable {
    rows: Vec<ActivityCell>,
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
    phase: QueuePhase,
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
            phase: row.phase,
            bytes: row.bytes,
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
            if cell.phase != row.phase || cell.bytes != row.bytes {
                cell.phase = row.phase;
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
            _ => ("progress", "File bytes", progress_width),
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
        sort_header(
            ("activity-sort", column),
            self.column(column, cx).name,
            column,
            self.sort,
        )
        .on_click(cx.listener(move |table, _, _, cx| {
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
        let Some(cell) = self.rows.get(row) else {
            return div();
        };
        let body = v_flex().min_w_0().h_full().justify_center().text_xs();
        match column {
            0 => {
                let name = cell.name_label.clone();
                let catalog = cell.catalog_label.clone();
                body.child(
                    div()
                        .id(("activity-component-name", cell.row))
                        .font_family(cx.theme().mono_font_family.clone())
                        .min_w_0()
                        .h(px(16.))
                        .line_height(px(16.))
                        .truncate()
                        .font_semibold()
                        .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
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
                        .tooltip(move |window, cx| Tooltip::new(catalog.clone()).build(window, cx))
                        .child(cell.catalog_label.clone()),
                )
            }
            1 => body.child(phase_badge(cell.phase, cx)),
            _ => {
                let detail: SharedString = match cell.bytes {
                    Some((received, total)) if total > 0 => {
                        format!("{received} of {total} file bytes").into()
                    }
                    Some((received, _)) => format!("{received} file bytes; total unknown").into(),
                    None => "No measured file bytes".into(),
                };
                body.child(
                    div()
                        .id(("activity-component-bytes", cell.row))
                        .truncate()
                        .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx))
                        .child(match cell.bytes {
                            Some((received, total)) if total > 0 => {
                                format!("{} / {}", compact_bytes(received), compact_bytes(total))
                            }
                            Some((received, _)) => compact_bytes(received),
                            None => "—".to_owned(),
                        }),
                )
            }
        }
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        let cell = self.rows.get(row)?;
        Some(match column {
            0 => format!("{} · {}", cell.name_label, cell.catalog_label).into(),
            1 => cell.phase.label().into(),
            _ => match cell.bytes {
                Some((received, total)) if total > 0 => {
                    format!("{received} of {total} file bytes").into()
                }
                Some((received, _)) => format!("{received} file bytes; total unknown").into(),
                None => "No measured file bytes".into(),
            },
        })
    }
}

pub(crate) fn phase_badge(phase: QueuePhase, cx: &App) -> Div {
    let (background, foreground) = match phase {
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

fn compact_bytes(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.1}G", bytes as f64 / (1u64 << 30) as f64)
    } else if bytes >= 1 << 20 {
        format!("{:.1}M", bytes as f64 / (1u64 << 20) as f64)
    } else if bytes >= 1 << 10 {
        format!("{:.1}K", bytes as f64 / (1u64 << 10) as f64)
    } else {
        format!("{bytes}B")
    }
}
