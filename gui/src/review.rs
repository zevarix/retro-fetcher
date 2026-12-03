use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::{
    App, Context, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div, px,
};
use retro_fetcher::application::{ReviewRow, SourceReview};

pub(crate) const PAGE_SIZE: usize = 200;

#[derive(Default)]
pub(crate) struct ReviewTable {
    pub(crate) rows: Vec<ReviewEntry>,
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
    pub(crate) md5: Option<SharedString>,
    pub(crate) sha1: Option<SharedString>,
    pub(crate) sha256: Option<SharedString>,
    pub(crate) evidence: Option<SharedString>,
    pub(crate) reason: Option<SharedString>,
    pub(crate) ambiguity: Option<AmbiguityDetails>,
    pub(crate) source_review: Option<SourceReview>,
    pub(crate) skipped: bool,
    warning: bool,
}

#[derive(Clone)]
pub(crate) struct AmbiguityDetails {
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
            item_id: row.item_id.map(display_text),
            file_path: row.file_path.map(display_text),
            size: row.size,
            md5: row.md5.map(display_text),
            sha1: row.sha1.map(display_text),
            sha256: row.sha256.map(display_text),
            evidence: row.evidence.map(display_text),
            reason: row.review_reason.map(display_text),
            ambiguity: row.ambiguity.map(|ambiguity| AmbiguityDetails {
                item_id: ambiguity.item_id.clone().into(),
                total: ambiguity.total,
                examples: ambiguity.examples.iter().cloned().map(Into::into).collect(),
            }),
            source_review: row.source_review,
            skipped: row.skipped,
            warning: row.warning,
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
    fn cell(&self, column: usize) -> SharedString {
        match column {
            0 => self.set.clone(),
            1 => self.rom.clone(),
            2 => self.provider.clone().unwrap_or_default(),
            3 => self.item_id.clone().unwrap_or_default(),
            4 => self.file_path.clone().unwrap_or_default(),
            _ => {
                if self.skipped {
                    "Skipped".into()
                } else if self.ambiguity.is_some() {
                    "Ambiguous".into()
                } else if self.warning
                    || self.source_review.is_some()
                    || (self.item_id.is_some() && self.reason.is_some())
                {
                    "Needs review".into()
                } else if self.item_id.is_none() {
                    "Unresolved".into()
                } else {
                    "Candidate".into()
                }
            }
        }
    }
}

impl TableDelegate for ReviewTable {
    fn columns_count(&self, _: &App) -> usize {
        6
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, ix: usize, _: &App) -> Column {
        let (id, label, width) = [
            ("set", "Set", 150.),
            ("rom", "ROM", 150.),
            ("provider", "Provider", 126.),
            ("item", "Source item", 146.),
            ("file", "Source file", 156.),
            ("status", "Status", 108.),
        ][ix];
        Column::new(id, label).width(px(width)).movable(false)
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div().truncate().child(
            self.rows
                .get(row)
                .map(|entry| entry.cell(column))
                .unwrap_or_default(),
        )
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        self.rows.get(row).map(|entry| entry.cell(column))
    }
}
