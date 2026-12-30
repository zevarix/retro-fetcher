use gpui_base::{Scrollbar, ScrollbarMode, StyledExt as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::table::DataTable;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::catalog_feed::{
    CatalogCompatibility, CatalogFeedProgress, CatalogIndexVersion, CatalogSelectionStatus,
};

use super::model::{
    PickState, bytes_label, matches_offer, offer_title, publisher_name, same_selection,
};
use super::{BrowserEvent, CatalogBrowser};
use crate::table_controls::{AccessibleMenu, TableSort, sort_header};

impl CatalogBrowser {
    fn render_heading(&self, cx: &mut Context<Self>) -> Div {
        h_flex().gap_3().flex_shrink_0()
            .child(v_flex().flex_1().min_w_0().gap_1()
                .child(div().text_xl().font_semibold().child("Browse catalogs"))
                .child(div().text_sm().text_color(cx.theme().muted_foreground)
                    .child("Pick DAT metadata for your plan. Game files download after source review.")))
            .child(Button::new("catalog-view-plan").label("View plan").icon(IconName::ArrowLeft)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(BrowserEvent::OpenPlan))))
    }

    fn index_status(&self) -> String {
        if let Some(operation) = &self.refresh_operation {
            if operation.stopped.load(std::sync::atomic::Ordering::Relaxed) {
                return "Stopping refresh…".into();
            }
            return match self.index_progress {
                Some(CatalogFeedProgress::ReadingIndex { received_bytes, .. }) => {
                    format!(
                        "Reading catalog index · {} received",
                        bytes_label(received_bytes)
                    )
                }
                Some(CatalogFeedProgress::FetchingIndex(CatalogIndexVersion::V1Compatibility)) => {
                    "Loading reduced compatibility index…".into()
                }
                _ => "Connecting to catalog mirror…".into(),
            };
        }
        if let Some(error) = &self.index_error {
            return if let Some(age) = self.refreshed_at {
                format!(
                    "{error} · cached index from {} ago",
                    age_label(age.elapsed().as_secs())
                )
            } else {
                error.clone()
            };
        }
        match &self.index {
            Some(index) => format!(
                "{} catalogs · fetched {} ago{}",
                index.offers().len(),
                self.refreshed_at.map_or_else(
                    || "this session".into(),
                    |at| age_label(at.elapsed().as_secs())
                ),
                if index.version() == CatalogIndexVersion::V1Compatibility {
                    " · reduced compatibility index"
                } else {
                    ""
                }
            ),
            None => "Catalog mirror has not been loaded".into(),
        }
    }

    fn render_mirror_status(&self, cx: &mut Context<Self>) -> Div {
        let status = self.index_status();
        h_flex()
            .h(px(44.))
            .px_3()
            .gap_3()
            .flex_shrink_0()
            .rounded(cx.theme().radius)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .flex_shrink_0()
                    .child("Catalog mirror"),
            )
            .child(
                div()
                    .id("catalog-mirror-status")
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .truncate()
                    .tooltip(tooltip(status.clone()))
                    .child(Text::new("catalog-index-status".into(), status.into())),
            )
            .child(if self.refresh_operation.is_some() {
                Button::new("catalog-cancel-refresh")
                    .small()
                    .label("Cancel refresh")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(operation) = &this.refresh_operation {
                            operation.stop();
                        }
                        cx.notify();
                    }))
            } else {
                Button::new("catalog-refresh")
                    .small()
                    .label("Refresh")
                    .icon(IconName::RefreshCw)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
            })
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> Div {
        let owner = cx.weak_entity();
        let label = self
            .provider
            .as_deref()
            .map(publisher_name)
            .unwrap_or_else(|| "All publishers".to_owned());
        h_flex()
            .gap_2()
            .flex_shrink_0()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.search)
                        .aria_label("Search catalog systems, series, publishers or versions")
                        .prefix(gpui_kit::component::Icon::new(IconName::Search).size_4())
                        .suffix(
                            Button::new("catalog-clear-query")
                                .small()
                                .icon(IconName::Close)
                                .accessibility_label("Clear catalog search")
                                .tooltip("Clear search")
                                .disabled(self.query.is_empty())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.query.clear();
                                    this.search
                                        .update(cx, |search, cx| search.set_value("", window, cx));
                                    this.update_filter(cx);
                                })),
                        ),
                ),
            )
            .child(AccessibleMenu::new(
                "catalog-publisher-menu",
                Button::new("catalog-publisher-filter")
                    .w(px(190.))
                    .label(label.clone())
                    .accessibility_label(format!("Filter by publisher: {label}"))
                    .tooltip(self.provider.clone().unwrap_or(label)),
                move |menu, _, cx| {
                    let Some(browser) = owner.upgrade() else {
                        return menu;
                    };
                    let browser = browser.read(cx);
                    let all_owner = owner.clone();
                    let total = browser
                        .index
                        .as_ref()
                        .map_or(0, |index| index.offers().len());
                    let menu = menu.scrollable(true).item(
                        PopupMenuItem::new(format!("All publishers ({total})"))
                            .checked(browser.provider.is_none())
                            .on_click(move |_, _, cx| {
                                let _ = all_owner.update(cx, |browser, cx| {
                                    browser.provider = None;
                                    browser.update_filter(cx);
                                });
                            }),
                    );
                    browser
                        .providers
                        .iter()
                        .fold(menu, |menu, (provider, count)| {
                            let selected = browser.provider.as_ref() == Some(provider);
                            let name = publisher_name(provider);
                            let label = if name == *provider {
                                format!("{provider} ({count})")
                            } else {
                                format!("{name} · {provider} ({count})")
                            };
                            let provider = provider.clone();
                            let owner = owner.clone();
                            menu.item(PopupMenuItem::new(label).checked(selected).on_click(
                                move |_, _, cx| {
                                    let _ = owner.update(cx, |browser, cx| {
                                        browser.provider = Some(provider.clone());
                                        browser.update_filter(cx);
                                    });
                                },
                            ))
                        })
                },
            ))
    }

    fn render_results(&self, cx: &mut Context<Self>) -> Div {
        let visible = self.table.read(cx).delegate().visible.len();
        let total = self.index.as_ref().map_or(0, |index| index.offers().len());
        h_flex()
            .gap_2()
            .flex_shrink_0()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .flex_wrap()
            .child(
                div()
                    .flex_1()
                    .child(format!("{visible} of {total} catalogs")),
            )
            .when(total > 1, |row| {
                row.children(
                    [
                        ("Catalog", 76.),
                        ("Publisher", 92.),
                        ("Version", 76.),
                        ("Size", 58.),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(column, (name, width))| {
                        div().w(px(width)).child(
                            sort_header(("catalog-sort", column), name.into(), column, self.sort)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.sort = TableSort::next(this.sort, column);
                                    this.update_filter(cx);
                                })),
                        )
                    }),
                )
            })
            .when(!self.query.is_empty() || self.provider.is_some(), |row| {
                row.child(
                    Button::new("catalog-clear-filters")
                        .ghost()
                        .xsmall()
                        .label("Clear filters")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.clear_filters(window, cx)),
                        ),
                )
            })
    }

    fn render_list(&self, cx: &mut Context<Self>) -> Div {
        let rows = self.table.read(cx).delegate().visible.len();
        div().flex_1().min_w_0().min_h_0().h_full().border_1().border_color(cx.theme().border)
            .rounded(cx.theme().radius).bg(cx.theme().popover).overflow_hidden()
            .when(rows > 0, |list| list.child(DataTable::new(&self.table)
                .accessibility_label("Catalog mirror results. Select a row for details; use Pick to retain it.")
                .stripe(false).header_row_height(px(28.)).with_size(px(54.))
                .scrollbar_mode(ScrollbarMode::Always)))
            .when(rows == 0, |list| list.child(v_flex().size_full().justify_center().items_center().gap_2().p_5()
                .child(div().text_lg().font_semibold().child(if self.index.is_none() {
                    if self.refresh_operation.is_some() { "Loading catalogs" } else { "Catalogs unavailable" }
                } else if total_empty(self) { "No catalogs listed" } else { "No matching catalogs" }))
                .child(div().text_sm().text_color(cx.theme().muted_foreground).text_center()
                    .child(if self.index.is_none() { "Refresh to try the mirror again. Local DATs and saved plans remain available in Plan." }
                        else if total_empty(self) { "The mirror returned an empty index. Your existing plan and retained picks are unchanged." }
                        else { "Try another system name or use Clear filters above. Your picks are kept." }))))
    }

    fn render_inspector(&self, width: Pixels, cx: &mut Context<Self>) -> Div {
        let content = v_flex().gap_3().p_4();
        let Some(offer) = &self.inspected else {
            return v_flex()
                .w(width)
                .flex_shrink_0()
                .h_full()
                .p_4()
                .gap_2()
                .border_1()
                .border_color(cx.theme().border)
                .rounded(cx.theme().radius)
                .bg(cx.theme().muted)
                .child(div().font_semibold().child("Catalog details"))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            "Select a catalog to inspect its version, size and metadata digest.",
                        ),
                );
        };
        let pick = self
            .picks
            .iter()
            .find(|pick| pick.offer.identity() == offer.identity());
        let exact_pick = pick.filter(|pick| same_selection(&pick.offer, offer));
        let loaded = self.loaded.contains(offer.sha256());
        let too_large = matches!(offer.compatibility(), CatalogCompatibility::TooLarge { .. });
        let replacement = pick.is_some() && exact_pick.is_none();
        let admitting = pick.is_some_and(|pick| matches!(pick.state, PickState::Admitting));
        let action = if loaded {
            "Already in plan"
        } else if too_large {
            "Metadata too large"
        } else if replacement {
            "Replace picked version"
        } else if exact_pick.is_some() {
            "Remove pick"
        } else {
            "Pick catalog"
        };
        let clicked_offer = offer.clone();
        let digest = offer.sha256().to_owned();
        let hash_lines = offer
            .sha256()
            .as_bytes()
            .chunks(16)
            .map(|chunk| String::from_utf8_lossy(chunk))
            .collect::<Vec<_>>()
            .join("\n");
        let mut content = content
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().primary)
                    .child("SELECTED CATALOG"),
            )
            .child(
                div()
                    .id("catalog-inspector-title")
                    .text_lg()
                    .font_semibold()
                    .whitespace_normal()
                    .line_clamp(3)
                    .tooltip(tooltip(offer_title(offer)))
                    .child(offer_title(offer)),
            )
            .child(
                Button::new("catalog-inspector-pick")
                    .primary()
                    .w_full()
                    .label(action)
                    .disabled(loaded || too_large || admitting)
                    .accessibility_label(format!("{action}: {}", offer_title(offer)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if replacement {
                            this.replace_pick(clicked_offer.clone(), cx);
                        } else {
                            this.pick_offer(clicked_offer.clone(), cx);
                        }
                    })),
            );
        if let Some(pick) = exact_pick {
            content = content.child(
                div()
                    .text_sm()
                    .whitespace_normal()
                    .text_color(if matches!(pick.state, PickState::Failed(_)) {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(Text::new(
                        "catalog-pick-detail".into(),
                        pick.state.detail().into(),
                    )),
            );
        }
        if !matches_offer(offer, &self.query, self.provider.as_deref()) {
            content = content.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child("This selected catalog is outside the current filter."),
            );
        }
        if let Some(index) = &self.index {
            match index.selection_status(offer) {
                CatalogSelectionStatus::Current => {}
                CatalogSelectionStatus::Replaced(current) => {
                    let current = current.clone();
                    content = content.child(div().text_xs().text_color(cx.theme().warning)
                        .child("The mirror lists a different version. This selection still pins the version below."))
                        .child(Button::new("catalog-inspect-current").small().label("Inspect current version")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.inspected = Some(current.clone());
                                this.inspector_scroll.set_offset(Point::default());
                                this.sync_table_selection(cx);
                                cx.notify();
                            })));
                }
                CatalogSelectionStatus::NotListed => {
                    content = content.child(div().text_xs().text_color(cx.theme().warning)
                        .child("This version is no longer listed. A retained pick still fetches its original digest."));
                }
                CatalogSelectionStatus::NotListedInCompatibilityIndex => {
                    content = content.child(div().text_xs().text_color(cx.theme().warning)
                        .child("Not present in the reduced compatibility index. This does not establish removal."));
                }
            }
        }
        content = content
            .child(metadata("Publisher", offer.identity().provider().into(), cx))
            .child(metadata("System", offer.identity().system().into(), cx))
            .when_some(offer.identity().series(), |content, series| content.child(metadata("Series", series.into(), cx)))
            .child(metadata("Feed version", offer.version().into(), cx))
            .child(metadata("DAT metadata size", format!("{} · {} bytes", bytes_label(offer.bytes()), offer.bytes()), cx))
            .child(metadata("Compatibility", if too_large { "Exceeds the 64 MiB DAT metadata limit." }
                else if loaded { "Verified and admitted to the plan." }
                else { "Unchecked. Format and record counts are checked after download." }.into(), cx))
            .child(v_flex().gap_1().border_t_1().border_color(cx.theme().border).pt_2()
                .child(h_flex().gap_2().child(div().flex_1().text_xs().text_color(cx.theme().muted_foreground).child("DAT SHA-256"))
                    .child(Button::new("catalog-copy-sha256").ghost().xsmall().label("Copy")
                        .accessibility_label("Copy full catalog metadata SHA-256")
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(digest.clone())))))
                .child(div().text_xs().font_family(cx.theme().mono_font_family.clone()).whitespace_normal()
                    .child(Text::new("catalog-full-sha256".into(), hash_lines.into()))))
            .child(match offer.upstream() {
                Some(upstream) => div()
                    .min_w_0()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .pt_2()
                    .child(crate::window::compact_technical(
                        "catalog-copy-upstream",
                        "Upstream provenance",
                        upstream,
                        cx,
                    )),
                None => metadata("Upstream provenance", "Not provided by this publisher".into(), cx),
            })
            .child(div().text_xs().text_color(cx.theme().muted_foreground)
                .child("Catalog publishers describe sets. They are separate from the sources used to download game files."));
        div()
            .w(width)
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .relative()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .bg(cx.theme().muted)
            .overflow_hidden()
            .child(
                div()
                    .id("catalog-inspector-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.inspector_scroll)
                    .child(content),
            )
            .child(Scrollbar::vertical(&self.inspector_scroll).mode(ScrollbarMode::Always))
    }

    fn render_tray(&self, cx: &mut Context<Self>) -> Div {
        let importing = self.is_importing();
        let total_bytes = self
            .picks
            .iter()
            .try_fold(0_u64, |sum, pick| sum.checked_add(pick.offer.bytes()));
        let bytes = total_bytes.map_or_else(|| "Size unavailable".into(), bytes_label);
        let summary = format!("{} picked · {bytes} of DAT metadata", self.picks.len());
        let mut tray = v_flex()
            .flex_shrink_0()
            .gap_2()
            .p_3()
            .border_1()
            .border_color(cx.theme().input)
            .rounded(cx.theme().radius)
            .bg(cx.theme().popover);
        let add_label = if self.picks.is_empty() {
            "Pick a catalog first".to_owned()
        } else if self
            .picks
            .iter()
            .any(|pick| matches!(pick.state, PickState::Failed(_) | PickState::Cancelled))
        {
            format!(
                "Retry {} {}",
                self.picks.len(),
                if self.picks.len() == 1 {
                    "pick"
                } else {
                    "picks"
                }
            )
        } else {
            format!("Add {} to plan", self.picks.len())
        };
        tray = tray.child(
            h_flex()
                .gap_3()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .id("catalog-tray-summary")
                                .text_sm()
                                .font_semibold()
                                .truncate()
                                .tooltip(tooltip(summary.clone()))
                                .child(summary),
                        )
                        .when_some(
                            self.imports.current().and_then(|token| {
                                self.picks.iter().find(|pick| pick.token == token)
                            }),
                            |column, active| {
                                let progress = format!(
                                    "{} · {}",
                                    offer_title(&active.offer),
                                    active.state.detail()
                                );
                                column.child(
                                    div()
                                        .id("catalog-import-progress")
                                        .debug_selector(|| "catalog-import-progress".into())
                                        .text_xs()
                                        .truncate()
                                        .tooltip(tooltip(progress.clone()))
                                        .child(Text::new(
                                            "catalog-current-progress".into(),
                                            progress.into(),
                                        )),
                                )
                            },
                        )
                        .when_some(self.notice.as_ref(), |column, notice| {
                            column.child(
                                div()
                                    .id("catalog-tray-notice")
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .tooltip(tooltip(notice.clone()))
                                    .child(Text::new(
                                        "catalog-import-outcome".into(),
                                        notice.clone().into(),
                                    )),
                            )
                        })
                        .when(!importing, |column| {
                            column.when_some(self.admission_blocker.as_ref(), |column, reason| {
                                column.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().warning)
                                        .whitespace_normal()
                                        .child(reason.clone()),
                                )
                            })
                        }),
                )
                .child(self.render_tray_disclosure(cx))
                .child(if importing {
                    Button::new("catalog-cancel-import")
                        .debug_selector(|| "catalog-cancel-import".into())
                        .label(if self.imports.is_stopping() {
                            "Stopping…"
                        } else {
                            "Cancel import"
                        })
                        .disabled(self.imports.is_stopping())
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_import(cx)))
                } else {
                    Button::new("catalog-add-picks")
                        .debug_selector(|| "catalog-add-picks".into())
                        .primary()
                        .label(add_label)
                        .disabled(self.picks.is_empty() || self.admission_blocker.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.request_import(None, cx)))
                }),
        );
        if self.tray_expanded && self.picks.is_empty() {
            tray = tray.child(
                div()
                    .id("catalog-tray-empty")
                    .debug_selector(|| "catalog-tray-empty".into())
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Pick catalogs from the results. Picks stay here while you browse."),
            );
        }
        if self.tray_expanded && !self.picks.is_empty() {
            let rows = self.picks.iter().enumerate().map(|(index, pick)| {
                let token = pick.token;
                let offer = pick.offer.clone();
                let title = offer_title(&offer);
                let details = format!(
                    "{} · {} · {}",
                    offer.identity().provider(),
                    offer.version(),
                    pick.state.detail()
                );
                let failed = matches!(pick.state, PickState::Failed(_) | PickState::Cancelled);
                h_flex()
                    .h(px(42.))
                    .flex_shrink_0()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().overflow_hidden().child(
                            Button::new(("catalog-tray-inspect", index))
                                .debug_selector(move || format!("catalog-tray-inspect-{index}"))
                                .ghost()
                                .small()
                                .w_full()
                                .label(format!("{title} · {}", pick.state.label()))
                                .tooltip(format!("{title}\n{details}"))
                                .accessibility_label(format!(
                                    "Inspect retained pick {title}. {details}"
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.inspected = Some(offer.clone());
                                    this.inspector_scroll.set_offset(Point::default());
                                    this.sync_table_selection(cx);
                                    cx.notify();
                                })),
                        ),
                    )
                    .when(failed, |row| {
                        row.child(
                            Button::new(("catalog-tray-retry", index))
                                .debug_selector(move || format!("catalog-tray-retry-{index}"))
                                .small()
                                .label("Retry")
                                .disabled(importing || self.admission_blocker.is_some())
                                .accessibility_label(format!(
                                    "Retry {title} using its retained metadata digest"
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.request_import(Some(token), cx)
                                })),
                        )
                    })
                    .child(
                        Button::new(("catalog-tray-remove", index))
                            .small()
                            .icon(IconName::Close)
                            .accessibility_label(format!("Remove picked catalog {title}"))
                            .tooltip("Remove pick")
                            .disabled(matches!(pick.state, PickState::Admitting))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.remove_pick(token, cx)),
                            ),
                    )
            });
            tray = tray.child(
                div()
                    .id("catalog-tray-content")
                    .track_focus(&self.tray_content_focus)
                    .relative()
                    .h(px(if self.picks.len() == 1 { 42. } else { 84. }))
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("catalog-tray-scroll")
                            .size_full()
                            .pr_3()
                            .overflow_y_scroll()
                            .track_scroll(&self.tray_scroll)
                            .children(rows),
                    )
                    .child(Scrollbar::vertical(&self.tray_scroll).mode(ScrollbarMode::Always)),
            );
        }
        tray
    }

    pub(super) fn render_tray_disclosure(&self, cx: &mut Context<Self>) -> Button {
        let button = Button::new("catalog-tray-disclosure")
            .debug_selector(|| "catalog-tray-disclosure".into())
            .label(match (self.picks.is_empty(), self.tray_expanded) {
                (true, true) => "Hide pick tips",
                (true, false) => "Show pick tips",
                (false, true) => "Collapse picks",
                (false, false) => "Show picks",
            })
            .icon(if self.tray_expanded {
                IconName::ChevronUp
            } else {
                IconName::ChevronDown
            })
            .aria_expanded(self.tray_expanded)
            .track_focus(&self.tray_disclosure_focus)
            .on_click(cx.listener(|this, _, window, cx| {
                this.tray_disclosure_focus.focus(window, cx);
                this.set_tray_expanded(!this.tray_expanded, window, cx);
            }));
        let expand = cx.weak_entity();
        let collapse = expand.clone();
        TrayDisclosure(button)
            .on_a11y_action(AccessibleAction::Expand, move |_, window, cx| {
                let _ = expand.update(cx, |this, cx| this.set_tray_expanded(true, window, cx));
            })
            .on_a11y_action(AccessibleAction::Collapse, move |_, window, cx| {
                let _ = collapse.update(cx, |this, cx| this.set_tray_expanded(false, window, cx));
            })
            .0
    }
}

// Attach native state-setting actions to Kit's existing Button element, which
// owns the stable focus and Press behavior but not the stateful builder API.
struct TrayDisclosure(Button);

impl InteractiveElement for TrayDisclosure {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.0.interactivity()
    }
}

impl StatefulInteractiveElement for TrayDisclosure {}

impl Render for CatalogBrowser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inspector_width = px(if window.viewport_size().width >= px(1200.) {
            300.
        } else {
            280.
        });
        // The existing shell owns a 212px sidebar. Columns fill the remaining
        // bounded list; resizing refreshes columns without recreating the table.
        let name_width =
            (window.viewport_size().width - inspector_width - px(212. + 32. + 8. + 114.))
                .max(px(240.));
        if self.table.read(cx).delegate().name_width != name_width {
            self.table.update(cx, |table, cx| {
                table.delegate_mut().name_width = name_width;
                table.refresh(cx);
            });
        }
        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .p_4()
            .gap_2()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_heading(cx))
            .child(self.render_mirror_status(cx))
            .child(self.render_filters(cx))
            .child(self.render_results(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap_2()
                    .items_stretch()
                    .child(self.render_list(cx))
                    .child(self.render_inspector(inspector_width, cx)),
            )
            .child(self.render_tray(cx))
    }
}

fn metadata(label: &'static str, value: String, cx: &App) -> Div {
    v_flex()
        .gap_1()
        .pt_2()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(
            div()
                .id(label)
                .text_sm()
                .whitespace_normal()
                .line_clamp(3)
                .tooltip(tooltip(value.clone()))
                .child(Text::new(label.into(), value.into())),
        )
}

pub(super) fn tooltip(value: String) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| {
        Tooltip::new(value.clone())
            .max_w(px(540.))
            .build(window, cx)
    }
}

fn total_empty(browser: &CatalogBrowser) -> bool {
    browser
        .index
        .as_ref()
        .is_some_and(|index| index.offers().is_empty())
}

fn age_label(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m", seconds / 60),
        _ => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
    }
}
