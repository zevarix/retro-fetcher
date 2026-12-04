//! Review catalog-suggested or explicitly scoped item listings before search.

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{ItemAvailability, ItemSuggestion, internet_archive_item_id};

use super::{DiscoveryScope, FetcherWindow, Section, Work};

impl FetcherWindow {
    pub(super) fn suggest_items(&mut self, item: Option<String>, cx: &mut Context<Self>) {
        if self.busy()
            || self.session.is_none()
            || self.is_archive_review(cx)
            || !self.preferences_ready()
        {
            return;
        }
        if !self.preferences.internet_archive_enabled() {
            self.section = Section::Sources;
            self.error = Some("Enable Internet Archive in Sources to check item listings.".into());
            cx.notify();
            return;
        }
        let preferences = self.preferences.clone();
        self.catalog_selection.clear();
        self.section = Section::Catalog;
        self.run_session(Work::Suggest, cx, move |session, output| {
            session.suggest_items(&preferences, item.as_deref(), output)
        });
    }

    fn review_typed_item(&mut self, cx: &mut Context<Self>) {
        let text = self.catalog_item.read(cx).value();
        match internet_archive_item_id(&text) {
            Ok(item_id) => self.suggest_items(Some(item_id.to_owned()), cx),
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    fn search_reviewed_items(&mut self, cx: &mut Context<Self>) {
        self.search_archive_items(self.catalog_selection.clone(), cx);
    }

    pub(super) fn search_archive_items(&mut self, items: Vec<String>, cx: &mut Context<Self>) {
        if self.busy()
            || self.session.is_none()
            || items.is_empty()
            || self.is_archive_review(cx)
            || !self.preferences_ready()
        {
            return;
        }
        if !self.preferences.internet_archive_enabled() {
            self.section = Section::Sources;
            self.error =
                Some("Enable Internet Archive in Sources to search selected items.".into());
            cx.notify();
            return;
        }
        let preferences = self.preferences.clone();
        self.last_discovery_scope = Some(DiscoveryScope::InternetArchiveItems(items.clone()));
        self.section = Section::Plan;
        self.run_session(Work::Search, cx, move |session, output| {
            session.search_internet_archive(&preferences, &items, output)
        });
    }

    pub(super) fn render_catalog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_session = self.session.is_some();
        let archive_download = self.is_archive_review(cx);
        let ready = has_session && !self.busy() && self.preferences_ready();
        let suggestions = self
            .session
            .as_ref()
            .and_then(|session| session.item_suggestions());
        v_flex()
            .size_full()
            .min_h_0()
            .p_4()
            .gap_3()
            .child(div().text_xl().font_bold().child("Internet Archive"))
            .child(self.render_archive_url_input(cx))
            .when(!has_session && !self.busy(), |view| {
                view.child("Open a DAT, FixDAT, or plan to look up matching items.")
            })
            .when(!archive_download, |view| view.child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("catalog-lookup")
                            .label("Suggest from DAT")
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| this.suggest_items(None, cx))),
                    )
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.catalog_item)
                                .aria_label("Internet Archive item ID or link")
                                .disabled(!ready),
                        ),
                    )
                    .child(
                        Button::new("catalog-scope")
                            .label("Review item")
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| this.review_typed_item(cx))),
                    ),
            ))
            .when_some(suggestions, |view, suggestions| {
                view.when(!suggestions.catalog_terms.is_empty(), |view| {
                    view.child(div().text_sm().child(format!(
                        "DAT catalog/system terms: {}",
                        suggestions.catalog_terms.join(", ")
                    )))
                })
                .when(!suggestions.items.is_empty(), |view| {
                    view.child(div().text_sm().child(format!(
                        "Coverage uses listings for {} of {} searchable rows. Files still need verification.",
                        suggestions.sampled_rows, suggestions.searchable_rows
                    )))
                })
                .when(suggestions.items.is_empty(), |view| {
                    view.child("No items found. Try a known Internet Archive item ID or link.")
                })
                .child(
                    v_flex()
                        .id("catalog-items")
                        .min_h_0()
                        .flex_1()
                        .overflow_y_scroll()
                        .gap_2()
                        .children(suggestions.items.iter().map(|item| {
                            self.render_catalog_item(item, ready, cx)
                        })),
                )
                .when(!suggestions.items.is_empty(), |view| {
                    view.child(
                        Button::new("search-reviewed-items")
                            .label(format!("Search selected items ({})", self.catalog_selection.len()))
                            .primary()
                            .disabled(!ready || self.catalog_selection.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.search_reviewed_items(cx))),
                    )
                })
            })
    }

    fn render_catalog_item(
        &self,
        item: &ItemSuggestion,
        ready: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.catalog_selection.contains(&item.item_id);
        let item_id = item.item_id.clone();
        let (availability, coverage) = match &item.availability {
            ItemAvailability::Listed {
                public_files,
                coverage,
            } => {
                let coverage = match coverage {
                    Ok(counts) => format!(
                        "{} digest matches · {} name-based candidates · {} ambiguous · {} unresolved",
                        counts.digest_matches,
                        counts.name_matches,
                        counts.ambiguous,
                        counts.unresolved,
                    ),
                    Err(error) => format!("Coverage unavailable. {error}"),
                };
                (
                    format!("Public listing · {public_files} files"),
                    Some(coverage),
                )
            }
            ItemAvailability::Unavailable(error) => (format!("Listing unavailable. {error}"), None),
        };
        v_flex()
            .gap_1()
            .p_3()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .text_sm()
            .child(
                Checkbox::new(SharedString::from(format!("catalog-{}", item.item_id)))
                    .label(item.title.clone().unwrap_or_else(|| item.item_id.clone()))
                    .checked(selected)
                    .disabled(!ready || !item.is_selectable())
                    .on_click(cx.listener(move |this, checked, _, cx| {
                        if *checked {
                            if !this.catalog_selection.contains(&item_id) {
                                this.catalog_selection.push(item_id.clone());
                            }
                        } else {
                            this.catalog_selection.retain(|id| id != &item_id);
                        }
                        cx.notify();
                    })),
            )
            .child(div().child(format!("archive.org/details/{}", item.item_id)))
            .when(!item.collections.is_empty(), |view| {
                view.child(div().child(format!("Collections: {}", item.collections.join(", "))))
            })
            .when(!item.matching_terms.is_empty(), |view| {
                view.child(div().child(format!(
                    "DAT terms in item metadata: {}",
                    item.matching_terms.join(", ")
                )))
            })
            .when_some(item.system_collection, |view, collection| {
                view.child(div().child(format!(
                    "DAT system collection in current listing: {collection}"
                )))
            })
            .when(
                item.matching_terms.is_empty() && item.system_collection.is_none(),
                |view| view.child(div().child("No DAT system evidence in item metadata.")),
            )
            .child(div().child(availability))
            .when_some(coverage, |view, coverage| view.child(div().child(coverage)))
            .into_any_element()
    }
}
