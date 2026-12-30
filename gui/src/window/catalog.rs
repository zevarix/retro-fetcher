//! Review catalog-suggested or explicitly scoped item listings before search.

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{ItemAvailability, ItemSuggestion, internet_archive_item_id};

use super::{DiscoveryScope, FetcherWindow, Section, Work};

impl FetcherWindow {
    pub(super) fn suggest_items(&mut self, item: Option<String>, cx: &mut Context<Self>) {
        if !self.require_selected_catalog(cx) {
            return;
        }
        if self.busy()
            || self.session.is_none()
            || self.is_archive_review(cx)
            || !self.preferences_ready()
        {
            return;
        }
        if !self.preferences.internet_archive_enabled() {
            self.error = Some("Enable Internet Archive in Sources to check item listings.".into());
            self.open_source_settings(cx);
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
        if !self.require_selected_catalog(cx) {
            return;
        }
        let text = self.catalog_item.read(cx).value();
        let input = text.trim();
        match internet_archive_item_id(input) {
            Ok(item_id) if self.session.is_some() && !self.is_archive_review(cx) => {
                self.dismissed_catalog_items.remove(item_id);
                self.suggest_items(Some(item_id.to_owned()), cx);
            }
            Ok(item_id) => {
                self.review_archive_download(&format!("https://archive.org/details/{item_id}"), cx);
            }
            Err(_) if input.contains("://") => self.review_archive_download(input, cx),
            Err(error) => {
                self.set_workflow_error(error.to_string());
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
            self.error =
                Some("Enable Internet Archive in Sources to search selected items.".into());
            self.open_source_settings(cx);
            return;
        }
        self.run_discovery(DiscoveryScope::InternetArchiveItems(items), cx);
    }

    pub(super) fn render_catalog(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_session = self.session.is_some();
        let archive_download = self.is_archive_review(cx);
        let all = self.catalogs_overview_visible();
        let ready = has_session && !self.busy() && !all && self.preferences_ready();
        let guidance = if self.busy() {
            "Wait for the current operation to finish before reviewing items."
        } else if !self.preferences_ready() {
            "Load source settings before requesting suggestions or reviewing an item."
        } else if all {
            "Choose a catalog above to enable suggestions and item review. Each search applies to one DAT."
        } else if !self.preferences.internet_archive_enabled() {
            "Enable Internet Archive in Sources before reviewing items or requesting suggestions."
        } else if !has_session || archive_download {
            "Open a DAT or FixDAT in Plan for suggestions. You can review an item or file directly here."
        } else {
            "Review an item against this catalog, or enter a file URL for direct download review."
        };
        let suggestions = self
            .session
            .as_ref()
            .filter(|_| !all)
            .and_then(|session| session.item_suggestions());
        let visible_items = suggestions
            .into_iter()
            .flat_map(|suggestions| &suggestions.items)
            .filter(|item| !self.dismissed_catalog_items.contains(&item.item_id))
            .collect::<Vec<_>>();
        v_flex()
            .size_full()
            .min_h_0()
            .p_4()
            .gap_3()
            .child(div().text_xl().font_bold().child("Internet Archive"))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("catalog-lookup")
                            .label("Suggest from DAT")
                            .disabled(!ready || archive_download)
                            .on_click(cx.listener(|this, _, _, cx| this.suggest_items(None, cx))),
                    )
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.catalog_item).font_family(cx.theme().mono_font_family.clone())
                                .aria_label("Internet Archive item ID, item URL, or file URL")
                                .disabled(self.busy()),
                        ),
                    )
                    .child(
                        Button::new("catalog-scope")
                            .label("Review")
                            .disabled(self.busy() || all || !self.preferences_ready())
                            .on_click(cx.listener(|this, _, _, cx| this.review_typed_item(cx))),
                    ),
            )
            .child(v_flex().gap_1()
                .child(div().text_sm().child(guidance))
                .child(div().text_xs().text_color(cx.theme().muted_foreground)
                    .font_family(cx.theme().mono_font_family.clone())
                    .child("Item ID  ·  https://archive.org/details/ID  ·  https://archive.org/download/ID/file")))
            .when_some(suggestions, |view, suggestions| {
                view.when(!suggestions.catalog_terms.is_empty(), |view| {
                    view.child(div().text_sm().child(Text::new(
                        "archive-catalog-system-terms".into(),
                        format!("DAT catalog/system terms: {}", suggestions.catalog_terms.join(", ")).into(),
                    )))
                })
                .child({
                    let eligible = suggestions.searchable_rows;
                    let checked = suggestions.checked_rows();
                    let verification_note = if checked > 0 {
                        " Files still need verification."
                    } else {
                        ""
                    };
                    v_flex().gap_1()
                        .child(div().text_sm().child(Text::new(
                            "archive-suggestion-coverage-text".into(),
                            format!("Checked {checked} of {eligible} eligible DAT rows against item listings in this search.{verification_note}").into(),
                        )))
                        .when(eligible > 0, |coverage| coverage.child(
                            Progress::new("archive-suggestion-coverage")
                                .with_size(px(6.))
                                .accessibility_label("Internet Archive listing coverage")
                                .value((checked as f64 / eligible as f64 * 100.) as f32)
                        ))
                })
                .when(visible_items.is_empty(), |view| {
                    view.child(Text::new(
                        "archive-suggestions-empty".into(),
                        "No suggestions to show. Try a known Internet Archive item ID or link.".into(),
                    ))
                })
                .child(
                    v_flex()
                        .min_h_0()
                        .flex_1()
                        .pr_3()
                        .gap_2()
                        .children(visible_items.iter().map(|item| {
                            self.render_catalog_item(item, ready, cx)
                        }))
                        .overflow_y_scrollbar(),
                )
                .when(!visible_items.is_empty(), |view| {
                    view.child(h_flex().gap_3().flex_wrap().child(
                        Button::new("search-reviewed-items")
                            .label(format!("Search selected items ({})", self.catalog_selection.len()))
                            .primary()
                            .disabled(!ready || self.catalog_selection.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.search_reviewed_items(cx))),
                    ).when(self.catalog_selection.is_empty(), |line| line.child(
                        div().text_sm().child(Text::new(
                            "archive-search-selection-hint".into(),
                            "Select at least one item to search.".into(),
                        ))
                    )))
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
        let dismiss_id = item.item_id.clone();
        let text_id = |field| format!("archive-{field}-{}", item.item_id).into();
        let weak_match = item.system_collection.is_none()
            && !item.matching_terms.is_empty()
            && matches!(&item.availability, ItemAvailability::Listed { coverage: Ok(counts), .. }
                if counts.digest_matches == 0 && counts.name_matches == 0);
        let (availability, coverage) = match &item.availability {
            ItemAvailability::Listed {
                public_files,
                coverage,
            } => {
                let coverage = match coverage {
                    Ok(counts) => format!(
                        "{} digest matches · {} name-based candidates · {} ambiguous · {} unresolved in this listing",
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
                        if this.busy() || !this.require_selected_catalog(cx) {
                            return;
                        }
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
            .child(div().child(Text::new(
                text_id("item-url"),
                format!("archive.org/details/{}", item.item_id).into(),
            )))
            .when(weak_match, |card| {
                card.child(
                    div()
                        .font_semibold()
                        .child(Text::new(text_id("weak-match"), "Weak match".into())),
                )
            })
            .when(!item.collections.is_empty(), |view| {
                view.child(div().child(Text::new(
                    text_id("collections"),
                    format!("Collections: {}", item.collections.join(", ")).into(),
                )))
            })
            .when(!item.matching_terms.is_empty(), |view| {
                view.child(
                    div().child(Text::new(
                        text_id("matching-terms"),
                        format!(
                            "DAT terms in item metadata: {}",
                            item.matching_terms.join(", ")
                        )
                        .into(),
                    )),
                )
            })
            .when_some(item.system_collection, |view, collection| {
                view.child(div().child(Text::new(
                    text_id("system-collection"),
                    format!("DAT system collection in current listing: {collection}").into(),
                )))
            })
            .when(
                item.matching_terms.is_empty() && item.system_collection.is_none(),
                |view| {
                    view.child(div().child(Text::new(
                        text_id("no-system-evidence"),
                        "No DAT system evidence in item metadata.".into(),
                    )))
                },
            )
            .child(div().child(Text::new(text_id("availability"), availability.into())))
            .when_some(coverage, |view, coverage| {
                view.child(div().child(Text::new(text_id("file-coverage"), coverage.into())))
            })
            .child(
                h_flex().child(
                    Button::new(SharedString::from(format!("dismiss-{}", item.item_id)))
                        .small()
                        .label("Dismiss")
                        .disabled(!ready)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.busy() || !this.require_selected_catalog(cx) {
                                return;
                            }
                            this.catalog_selection.retain(|id| id != &dismiss_id);
                            this.dismissed_catalog_items.insert(dismiss_id.clone());
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }
}
