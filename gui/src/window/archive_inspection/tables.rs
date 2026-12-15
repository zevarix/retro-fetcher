//! GPUI virtualizes both tables. The highlighted index is local to a view.
//! Only checked run ordinals are submitted for inspection.
use std::collections::BTreeSet;

use gpui_base::{ElementExt as _, ScrollbarMode, StyledExt};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex};
use gpui_kit::*;
use retro_fetcher::application::ArchiveInspection;

use crate::review::display_text;
use crate::table_controls::{TableSort, sort_header};

fn column(id: &'static str, title: &'static str, width: Pixels) -> Column {
    Column::new(id, title)
        .width(width)
        .movable(false)
        .paddings(Edges {
            top: px(0.),
            right: px(6.),
            bottom: px(0.),
            left: px(6.),
        })
}

pub(super) fn viewport<T: TableDelegate>(
    table: &Entity<TableState<T>>,
    label: &'static str,
    width: fn(&mut T) -> &mut Pixels,
    height: f32,
) -> Div {
    let handle = table.clone();
    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .on_prepaint(move |bounds, _, cx| {
            let handle = handle.clone();
            let new = px(f32::from(bounds.size.width).floor());
            cx.defer(move |cx| {
                handle.update(cx, |state, cx| {
                    let old = width(state.delegate_mut());
                    if *old != new {
                        *old = new;
                        state.refresh(cx);
                        cx.notify();
                    }
                })
            });
        })
        .child(
            DataTable::new(table)
                .accessibility_label(label)
                .stripe(true)
                .header_row_height(px(30.))
                .with_size(px(height))
                .scrollbar_mode(ScrollbarMode::Always),
        )
}

fn file(id: &'static str, ordinal: usize, name: SharedString, cx: &App) -> impl IntoElement {
    div()
        .id((id, ordinal))
        .min_w_0()
        .truncate()
        .text_xs()
        .font_family(cx.theme().mono_font_family.clone())
        .child(name.clone())
        .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
}

struct Entry {
    ordinal: usize,
    name: SharedString,
    key: String,
}

#[derive(Default)]
pub(super) struct Choices {
    entries: Vec<Entry>,
    visible: Vec<usize>,
    sort: Option<TableSort>,
    pub width: Pixels,
    pub checked: BTreeSet<usize>,
    pub hidden: usize,
    pub busy: bool,
}

impl Choices {
    pub fn new<'a>(rows: impl Iterator<Item = (usize, &'a str)>) -> Self {
        let entries: Vec<_> = rows
            .map(|(ordinal, name)| Entry {
                ordinal,
                name: display_text(name),
                key: name.to_lowercase(),
            })
            .collect();
        Self {
            checked: entries.iter().map(|entry| entry.ordinal).collect(),
            visible: (0..entries.len()).collect(),
            entries,
            ..Self::default()
        }
    }

    pub fn total(&self) -> usize {
        self.entries.len()
    }

    fn entry(&self, index: usize) -> Option<&Entry> {
        self.entries.get(*self.visible.get(index)?)
    }

    pub fn filter(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        let row = query.trim_start_matches('#').parse::<usize>().ok();
        self.visible = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| row == Some(e.ordinal) || e.key.contains(&query))
            .map(|(index, _)| index)
            .collect();
        self.hidden = self.checked.len()
            - self
                .visible
                .iter()
                .filter(|&&i| self.checked.contains(&self.entries[i].ordinal))
                .count();
        self.order();
    }

    fn order(&mut self) {
        let Some(sort) = self.sort else {
            self.visible.sort_unstable();
            return;
        };
        let entries = &self.entries;
        self.visible.sort_unstable_by(|&a, &b| {
            sort.order(if sort.column == 1 {
                a.cmp(&b)
            } else {
                entries[a].key.cmp(&entries[b].key).then(a.cmp(&b))
            })
        });
    }

    pub fn toggle(&mut self, position: usize) {
        if let Some(id) = self.entry(position).map(|e| e.ordinal)
            && !self.checked.remove(&id)
        {
            self.checked.insert(id);
        }
    }

    pub fn check_matching(&mut self, checked: bool) {
        for &index in &self.visible {
            let row = self.entries[index].ordinal;
            if checked {
                self.checked.insert(row);
            } else {
                self.checked.remove(&row);
            }
        }
    }
}

impl TableDelegate for Choices {
    fn columns_count(&self, _: &App) -> usize {
        3
    }

    fn rows_count(&self, _: &App) -> usize {
        self.visible.len()
    }

    fn column(&self, index: usize, _: &App) -> Column {
        match index {
            0 => column("include", "Include", px(76.)),
            1 => column("row", "Row", px(88.)),
            _ => column(
                "filename",
                "Filename",
                (self.width - px(180.)).max(px(180.)),
            ),
        }
    }

    fn render_th(
        &mut self,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let title = self.column(col, cx).name;
        if col == 0 {
            return div()
                .w_full()
                .text_center()
                .text_sm()
                .child(title)
                .into_any_element();
        }
        sort_header(("inspector-sort", col), title, col, self.sort)
            .disabled(self.busy)
            .on_click(cx.listener(move |table, _, _, cx| {
                if table.delegate().busy {
                    return;
                }
                let current = table
                    .selected_row()
                    .and_then(|pos| table.delegate().visible.get(pos).copied());
                let data = table.delegate_mut();
                data.sort = TableSort::next(data.sort, col);
                data.order();
                if let Some(pos) = current.and_then(|i| data.visible.iter().position(|v| *v == i)) {
                    table.set_selected_row(pos, cx);
                }
                table.scroll_to_row(0, cx);
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_td(
        &mut self,
        pos: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(entry) = self.entry(pos) else {
            return div();
        };
        let id = entry.ordinal;
        let cell = h_flex().min_w_0().h_full().text_xs();
        match col {
            0 => cell.justify_center().child(
                Checkbox::new(("archive-row", id))
                    .accessibility_label(format!("Include row {id}, {}", entry.name))
                    .checked(self.checked.contains(&id))
                    .disabled(self.busy)
                    .on_click(cx.listener(move |table, value, _, cx| {
                        let data = table.delegate_mut();
                        if data.busy || data.entry(pos).map(|e| e.ordinal) != Some(id) {
                            return;
                        }
                        if *value {
                            data.checked.insert(id);
                        } else {
                            data.checked.remove(&id);
                        }
                        cx.notify();
                    })),
            ),
            1 => cell.child(format!("#{id}")),
            _ => cell.child(file("choice-name", id, entry.name.clone(), cx)),
        }
    }

    fn cell_label(&self, pos: usize, col: usize, _: &App) -> Option<SharedString> {
        let entry = self.entry(pos)?;
        Some(match col {
            0 => if self.checked.contains(&entry.ordinal) {
                "Included"
            } else {
                "Excluded"
            }
            .into(),
            1 => entry.ordinal.to_string().into(),
            _ => entry.name.clone(),
        })
    }
}

#[derive(Default)]
pub(super) struct Results {
    pub rows: Vec<ArchiveInspection>,
    visible: Vec<usize>,
    pub width: Pixels,
    pub different: bool,
    pub original: usize,
    pub alternatives: usize,
    pub bytes: u64,
}

impl Results {
    pub fn replace(&mut self, rows: Vec<ArchiveInspection>) {
        *self = Self {
            width: self.width,
            visible: (0..rows.len()).collect(),
            rows,
            ..Self::default()
        };
        for row in &self.rows {
            if let Ok(found) = &row.result {
                if found.target == row.origin {
                    self.original += 1;
                } else {
                    self.alternatives += 1;
                }
                self.bytes += found.length;
            }
        }
    }

    pub fn item(&self, index: usize) -> Option<&ArchiveInspection> {
        self.rows.get(*self.visible.get(index)?)
    }

    pub fn filter(&mut self, different: bool, active: Option<usize>) -> Option<usize> {
        self.different = different;
        self.visible = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                !different
                    || row
                        .result
                        .as_ref()
                        .is_ok_and(|found| found.target != row.origin)
            })
            .map(|(i, _)| i)
            .collect();
        if self.visible.is_empty() {
            return None;
        }
        Some(
            self.visible
                .iter()
                .position(|&i| Some(self.rows[i].row) == active)
                .unwrap_or(0),
        )
    }
}

impl TableDelegate for Results {
    fn columns_count(&self, _: &App) -> usize {
        3
    }

    fn rows_count(&self, _: &App) -> usize {
        self.visible.len()
    }

    fn column(&self, index: usize, _: &App) -> Column {
        let names = (self.width - px(178.)).max(px(340.));
        match index {
            0 => column("requested", "Requested", names * 0.52),
            1 => column("outcome", "Outcome", px(162.)),
            _ => column("found", "Found revision", names * 0.48),
        }
    }

    fn render_td(
        &mut self,
        pos: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(row) = self.item(pos) else {
            return div();
        };
        let Some(label) = self.cell_label(pos, col, cx) else {
            return div();
        };
        let cell = h_flex().min_w_0().h_full().text_xs();
        if col != 1 {
            return cell.child(file(
                if col == 0 {
                    "requested-name"
                } else {
                    "found-name"
                },
                row.row,
                label,
                cx,
            ));
        }
        match &row.result {
            Ok(found) if found.target == row.origin => cell.child(label),
            result => {
                let tint = if result.is_err() {
                    cx.theme().danger
                } else {
                    cx.theme().warning
                };
                cell.gap_1()
                    .font_semibold()
                    .child(div().text_color(tint).child("▲"))
                    .child(label)
            }
        }
    }

    fn cell_label(&self, pos: usize, col: usize, _: &App) -> Option<SharedString> {
        let row = self.item(pos)?;
        Some(match (col, &row.result) {
            (0, _) => format!("#{}  {}", row.row, display_text(&row.requested)).into(),
            (1, Err(_)) => "Unavailable".into(),
            (1, Ok(found)) if found.target != row.origin => "Different revision".into(),
            (1, _) => "Original request".into(),
            (_, Ok(found)) if found.target != row.origin => format!(
                "#{}  {}",
                found.target_row,
                display_text(&found.target_name)
            )
            .into(),
            _ => "—".into(),
        })
    }
}
