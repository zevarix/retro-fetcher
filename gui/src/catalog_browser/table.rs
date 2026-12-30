use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_base::StyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, v_flex};
use gpui_kit::*;
use retro_fetcher::catalog_feed::{
    CatalogCompatibility, CatalogIdentity, CatalogIndex, CatalogOffer,
};

use super::CatalogBrowser;
use super::model::{
    PickState, PickedCatalog, bytes_label, offer_title, publisher_name, same_selection,
};
use super::view::tooltip;

pub(super) struct CatalogTable {
    pub(super) index: Option<Arc<CatalogIndex>>,
    pub(super) visible: Vec<usize>,
    pub(super) name_width: Pixels,
    picked: HashMap<CatalogIdentity, (CatalogOffer, bool)>,
    loaded: HashSet<String>,
    owner: WeakEntity<CatalogBrowser>,
}

impl CatalogTable {
    pub(super) fn new(owner: WeakEntity<CatalogBrowser>) -> Self {
        Self {
            index: None,
            visible: Vec::new(),
            name_width: px(330.),
            picked: HashMap::new(),
            loaded: HashSet::new(),
            owner,
        }
    }

    pub(super) fn offer(&self, row: usize) -> Option<&CatalogOffer> {
        self.index.as_ref()?.offers().get(*self.visible.get(row)?)
    }

    pub(super) fn set_picks(&mut self, picks: &[PickedCatalog], loaded: &HashSet<String>) {
        self.picked = picks
            .iter()
            .map(|pick| {
                (
                    pick.offer.identity().clone(),
                    (
                        pick.offer.clone(),
                        matches!(pick.state, PickState::Admitting),
                    ),
                )
            })
            .collect();
        self.loaded.clone_from(loaded);
    }

    fn action(&self, offer: &CatalogOffer) -> (&'static str, bool, bool) {
        if self.loaded.contains(offer.sha256()) {
            ("In plan", true, true)
        } else if matches!(offer.compatibility(), CatalogCompatibility::TooLarge { .. }) {
            ("Too large", true, false)
        } else if let Some((pick, admitting)) = self.picked.get(offer.identity()) {
            if !same_selection(pick, offer) {
                ("Review pick", *admitting, false)
            } else if *admitting {
                ("Adding…", true, true)
            } else {
                ("Remove", false, true)
            }
        } else {
            ("Pick", false, false)
        }
    }
}

impl TableDelegate for CatalogTable {
    fn columns_count(&self, _: &App) -> usize {
        2
    }

    fn rows_count(&self, _: &App) -> usize {
        self.visible.len()
    }

    fn column(&self, column: usize, _: &App) -> Column {
        let column = if column == 0 {
            Column::new("catalog", "Catalog / publisher").width(self.name_width)
        } else {
            Column::new("pick", "Pick")
                .width(px(100.))
                .selectable(false)
        };
        column.movable(false).resizable(false).paddings(Edges {
            top: px(0.),
            right: px(8.),
            bottom: px(0.),
            left: px(8.),
        })
    }

    fn render_th(
        &mut self,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .text_xs()
            .font_semibold()
            .text_color(cx.theme().muted_foreground)
            .child(self.column(column, cx).name)
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(offer) = self.offer(row) else {
            return div();
        };
        let cell = v_flex().h_full().min_w_0().justify_center();
        if column == 0 {
            cell.gap(px(2.))
                .child(
                    div()
                        .id(("catalog-result-title", row))
                        .truncate()
                        .text_ellipsis_middle()
                        .tooltip(tooltip(offer_title(offer)))
                        .text_sm()
                        .font_semibold()
                        .child(offer_title(offer)),
                )
                .child(
                    div()
                        .id(("catalog-result-publisher", row))
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .tooltip(tooltip(format!(
                            "Publisher {} · Version {} · {} bytes",
                            offer.identity().provider(),
                            offer.version(),
                            offer.bytes()
                        )))
                        .child(format!(
                            "{} · {} · {}",
                            publisher_name(offer.identity().provider()),
                            offer.version(),
                            bytes_label(offer.bytes())
                        )),
                )
        } else {
            let (label, disabled, picked) = self.action(offer);
            let description = format!(
                "{label}: {} · {} · version {}",
                offer_title(offer),
                offer.identity().provider(),
                offer.version()
            );
            let owner = self.owner.clone();
            let offer = offer.clone();
            cell.child(
                Button::new(("catalog-pick", row))
                    .small()
                    .h(px(34.))
                    .label(label)
                    .toggled(picked)
                    .disabled(disabled)
                    .accessibility_label(description.clone())
                    .tooltip(description)
                    .on_click(move |_, _, cx| {
                        let _ =
                            owner.update(cx, |browser, cx| browser.pick_offer(offer.clone(), cx));
                    }),
            )
        }
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        let offer = self.offer(row)?;
        Some(if column == 0 {
            format!(
                "{}. Publisher {}. Version {}. {} bytes of DAT metadata.",
                offer_title(offer),
                offer.identity().provider(),
                offer.version(),
                offer.bytes()
            )
            .into()
        } else {
            self.action(offer).0.into()
        })
    }
}
