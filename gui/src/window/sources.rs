use std::fs;
use std::io;
use std::ops::Range;

use gpui_base::{
    InteractiveElementExt as _, LogicalStyledExt as _, StyledExt, Switch, SwitchThumb, SwitchTrack,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::internet_archive_item_id;
use retro_fetcher::sources::{
    GithubReleaseScope, ProviderId, SharingSettings, SourceDefinition, SourceId, SourcePreferences,
};

use super::FetcherWindow;

mod sharing;

pub(super) use sharing::SharingInputs;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InsertionEdge {
    Before,
    After,
}

fn insertion_edge(from: usize, target: usize) -> Option<InsertionEdge> {
    use std::cmp::Ordering;
    match from.cmp(&target) {
        Ordering::Less => Some(InsertionEdge::After),
        Ordering::Greater => Some(InsertionEdge::Before),
        Ordering::Equal => None,
    }
}

// GPUI consumes a matching drag type even when its drop predicate rejects it.
// Separate payload types let a drop on a MiNERVA child reach the group.
#[derive(Clone, Copy)]
struct MinervaCatalog(SourceId);

#[derive(Clone)]
struct ReorderDrag<T> {
    item: T,
    index: usize,
    label: SharedString,
}

fn draggable<T: Clone + 'static>(
    row: Stateful<Div>,
    item: T,
    index: usize,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let drag = ReorderDrag {
        item,
        index,
        label: label.into(),
    };
    row.on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
}

fn reorder_target<T: 'static>(
    row: Stateful<Div>,
    index: usize,
    on_drop: impl Fn(&ReorderDrag<T>, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    row.can_drop(move |value, _, _| {
        value
            .downcast_ref::<ReorderDrag<T>>()
            .is_some_and(|drag| insertion_edge(drag.index, index).is_some())
    })
    .drag_over(
        move |style, drag: &ReorderDrag<T>, _, cx| match insertion_edge(drag.index, index) {
            Some(InsertionEdge::Before) => style.border_t_2().border_color(cx.theme().primary),
            Some(InsertionEdge::After) => style.border_b_2().border_color(cx.theme().primary),
            None => style,
        },
    )
    .on_drop(on_drop)
}

impl<T: 'static> Render for ReorderDrag<T> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_2()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .child(self.label.clone())
    }
}

impl FetcherWindow {
    pub(super) fn preferences_ready(&self) -> bool {
        !self.loading_preferences && !self.preferences_read_failed
    }

    pub(super) fn saved_sharing_settings(&self) -> SharingSettings {
        self.saved_preferences
            .as_ref()
            .map(SourcePreferences::sharing_settings)
            .unwrap_or_default()
    }

    fn preferences_busy(&self) -> bool {
        !self.preferences_ready() || self.saving_preferences
    }

    fn set_source_enabled(&mut self, id: SourceId, enabled: bool, cx: &mut Context<Self>) {
        if !self.preferences_busy() && self.preferences.set_enabled(id, enabled) {
            self.preferences_dirty = true;
            self.update_review_rows(cx);
            cx.notify();
        }
    }

    pub(super) fn load_preferences(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.preferences_path.clone() else {
            return;
        };
        self.loading_preferences = true;
        self.error = None;
        let window = self.window;
        let task = cx.background_spawn(async move { SourcePreferences::open(&path) });
        self._preferences_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.loading_preferences = false;
                this.preferences_read_failed = false;
                match result {
                    Ok(preferences) => {
                        let _ = window.update(cx, |_, window, cx| {
                            this.sharing
                                .set_values(preferences.sharing_settings(), window, cx);
                        });
                        this.saved_preferences = Some(preferences.clone());
                        this.preferences = preferences;
                        this.update_review_rows(cx);
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => {
                        this.preferences_read_failed = true;
                        this.error = Some(error.to_string());
                    }
                }
                if !this.preferences_read_failed {
                    this.apply_sharing_settings(cx);
                }
                cx.notify();
            });
        }));
    }

    fn save_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.preferences_path.clone() else {
            self.error = Some("A local application data folder is unavailable.".into());
            cx.notify();
            return;
        };
        if self.preferences_busy() {
            return;
        }
        let mut preferences = self.preferences.clone();
        let sharing = match self.sharing.settings(cx).and_then(|settings| {
            preferences
                .set_sharing_settings(settings)
                .map_err(|error| error.to_string())?;
            Ok(settings)
        }) {
            Ok(settings) => settings,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        self.sharing.set_values(sharing, window, cx);
        self.error = None;
        let sharing_changed = sharing != self.saved_sharing_settings();
        if !self.preferences_dirty && !sharing_changed {
            cx.notify();
            return;
        }
        self.saving_preferences = true;
        let expected = self.saved_preferences.clone();
        let task = cx.background_spawn(async move {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            preferences.save(&path, expected.as_ref())?;
            Ok::<_, io::Error>(preferences)
        });
        self._preferences_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.saving_preferences = false;
                match result {
                    Ok(saved) => {
                        this.preferences = saved.clone();
                        this.saved_preferences = Some(saved);
                        this.preferences_dirty = false;
                        this.status = "Preferences saved".into();
                        this.apply_sharing_settings(cx);
                        this.refresh_catalog_readiness(cx);
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn add_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preferences_busy() {
            return;
        }
        let value = self.new_source.read(cx).value();
        let item = value.trim();
        if item.is_empty() {
            return;
        }
        match internet_archive_item_id(item)
            .and_then(|id| self.preferences.add_internet_archive_item(id))
        {
            Ok(()) => {
                self.preferences_dirty = true;
                self.error = None;
                self.new_source
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        cx.notify();
    }

    fn add_github_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preferences_busy() {
            return;
        }
        let value = self.github_release.read(cx).value();
        match GithubReleaseScope::parse(&value)
            .and_then(|scope| self.preferences.add_github_release(scope))
        {
            Ok(()) => {
                self.preferences_dirty = true;
                self.error = None;
                self.github_release
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.update_review_rows(cx);
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        cx.notify();
    }

    fn set_minerva_scope(
        &mut self,
        scope: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences_busy() {
            return;
        }
        match self.preferences.set_minerva_custom_scope(scope) {
            Ok(changed) => {
                self.preferences_dirty |= changed;
                self.error = None;
                self.minerva_scope
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        cx.notify();
    }

    fn move_catalog_source(&mut self, id: SourceId, target: SourceId, cx: &mut Context<Self>) {
        if !self.preferences_busy() && self.preferences.move_source(id, target) {
            self.preferences_dirty = true;
            cx.notify();
        }
    }

    fn move_item(&mut self, item: &str, target: usize, cx: &mut Context<Self>) {
        if !self.preferences_busy() && self.preferences.move_internet_archive_item(item, target) {
            self.preferences_dirty = true;
            cx.notify();
        }
    }

    fn move_github_release(
        &mut self,
        scope: &GithubReleaseScope,
        target: usize,
        cx: &mut Context<Self>,
    ) {
        if !self.preferences_busy() && self.preferences.move_github_release(scope, target) {
            self.preferences_dirty = true;
            cx.notify();
        }
    }

    pub(super) fn render_sources(&self, cx: &Context<Self>) -> impl IntoElement {
        let busy = self.preferences_busy();
        let has_changes =
            self.preferences_dirty || self.sharing.changed(self.saved_sharing_settings(), cx);
        let show_unsaved = !busy && has_changes;
        let theme = cx.theme();
        let save_status = if self.preferences_read_failed {
            "Reload preferences before saving."
        } else if self.saving_preferences {
            "Saving your changes."
        } else if self.loading_preferences {
            "Loading preferences."
        } else if has_changes {
            "Unsaved changes"
        } else {
            "No changes to save."
        };
        let (editable, reference): (Vec<_>, Vec<_>) = self
            .preferences
            .ordered_sources()
            .partition(|(source, _)| source.availability.is_available());

        v_flex()
            .size_full()
            .min_h_0()
            .p_4()
            .gap_3()
            .child(div().text_xl().font_bold().child("Settings"))
            .when(self.preferences_read_failed, |view| {
                view.child(
                    h_flex()
                        .gap_2()
                        .child(div().text_sm().child("Preferences could not be read."))
                        .child(
                            Button::new("reload-sources")
                                .label("Retry")
                                .small()
                                .disabled(self.loading_preferences)
                                .on_click(cx.listener(|this, _, _, cx| this.load_preferences(cx))),
                        ),
                )
            })
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("source-catalog")
                            .size_full()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.settings_scroll)
                            .lock_scroll_axis()
                            .child(
                                v_flex()
                                    .flex_none()
                                    .gap_4()
                                    .pr_3()
                                    .child(self.render_storage(cx))
                                    .child(
                                        v_flex()
                                            .gap_1()
                                            .child(div().text_lg().font_semibold().child("Sources"))
                                            .child(
                                                div().text_sm().text_color(theme.muted_foreground).child(
                                                    "Searches check enabled, compatible sources in priority order. Drag a row or use its arrows to move it.",
                                                ),
                                            ),
                                    )
                                    .child(self.render_editable_sources(&editable, cx))
                                    .child(self.render_sharing_settings(cx))
                                    .child(render_reference_sources(&reference, cx)),
                            ),
                    )
                    .child(
                        Scrollbar::vertical(&self.settings_scroll).mode(ScrollbarMode::Always),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .border_t_1()
                    .border_color(theme.border)
                    .pt_3()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .when(show_unsaved, |status| {
                                status.font_semibold().text_color(theme.primary)
                            })
                            .child(save_status),
                    )
                    .child(
                        Button::new("save-sources")
                            .label(if self.saving_preferences {
                                "Saving preferences"
                            } else {
                                "Save preferences"
                            })
                            .primary()
                            .disabled(busy || !has_changes)
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.save_preferences(window, cx)
                                }),
                            ),
                    ),
            )
    }

    fn render_editable_sources(
        &self,
        editable: &[(&SourceDefinition, bool)],
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let mut card = v_flex()
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .child(
                div()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .font_semibold()
                    .child("Editable sources"),
            );

        let mut index = 0;
        while let Some((source, _)) = editable.get(index) {
            if source.provider == ProviderId::Minerva {
                let end = index
                    + editable[index..]
                        .iter()
                        .take_while(|(entry, _)| entry.provider == ProviderId::Minerva)
                        .count();
                card = card.child(self.render_minerva_group(editable, index..end, cx));
                index = end;
            } else {
                card = card.child(self.render_available_source(editable, index, cx));
                index += 1;
            }
        }
        card
    }

    fn render_minerva_group(
        &self,
        editable: &[(&SourceDefinition, bool)],
        range: Range<usize>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let busy = self.preferences_busy();
        let index = range.start;
        let id = editable[index].0.id;
        let previous = index.checked_sub(1).map(|target| editable[target].0.id);
        let next = editable.get(range.end).map(|(target, _)| target.id);
        v_flex()
            .id("minerva-source-group")
            .when(!busy, |group| catalog_reorder_target(group, id, index, cx))
            .child(
                h_flex()
                    .id("minerva-source-group-header")
                    .px_3()
                    .py_2()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .when(!busy, |header| draggable(header, id, index, "MiNERVA"))
                    .child(div().flex_1().text_sm().font_semibold().child("MiNERVA"))
                    .child(self.render_catalog_arrows(id, "MiNERVA", previous, next, cx)),
            )
            .children(range.map(|member| self.render_available_source(editable, member, cx)))
    }

    fn render_catalog_arrows(
        &self,
        id: SourceId,
        name: &str,
        previous: Option<SourceId>,
        next: Option<SourceId>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let busy = self.preferences_busy();
        h_flex()
            .gap_2()
            .child(
                reorder_button("catalog-up", IconName::ArrowUp, name, "up")
                    .disabled(busy || previous.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(target) = previous {
                            this.move_catalog_source(id, target, cx);
                        }
                    })),
            )
            .child(
                reorder_button("catalog-down", IconName::ArrowDown, name, "down")
                    .disabled(busy || next.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(target) = next {
                            this.move_catalog_source(id, target, cx);
                        }
                    })),
            )
    }

    fn render_available_source(
        &self,
        editable: &[(&SourceDefinition, bool)],
        index: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (source, enabled) = editable[index];
        let id = source.id;
        let busy = self.preferences_busy();
        let minerva = source.provider == ProviderId::Minerva;
        let neighbor = |target: usize| {
            editable
                .get(target)
                .filter(|(entry, _)| !minerva || entry.provider == ProviderId::Minerva)
                .map(|(entry, _)| entry.id)
        };
        let previous = index.checked_sub(1).and_then(neighbor);
        let next = neighbor(index + 1);
        let name = match id {
            SourceId::MinervaNoIntro => "No-Intro",
            SourceId::MinervaRedump => "Redump",
            SourceId::MinervaTosec => "TOSEC",
            SourceId::MinervaCustom => "Custom directory",
            _ => source.name,
        };
        let contents = v_flex()
            .px_3()
            .when(minerva, |row| row.pl_7())
            .py_1()
            .gap_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .id(SharedString::from(format!("source-{}", source.name)))
                    .gap_2()
                    .when(!busy && (previous.is_some() || next.is_some()), |row| {
                        if minerva {
                            draggable(row, MinervaCatalog(id), index, name)
                        } else {
                            draggable(row, id, index, name)
                        }
                    })
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .items_start()
                            .child(self.render_source_switch(source, name, enabled, cx))
                            .child(
                                div()
                                    .pl_10()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(source.coverage),
                            ),
                    )
                    .child(self.render_catalog_arrows(id, source.name, previous, next, cx)),
            )
            .when(id == SourceId::InternetArchiveItems, |row| {
                row.child(self.render_internet_archive_items(cx))
            })
            .when(id == SourceId::GithubReleases, |row| {
                row.child(self.render_github_releases(cx))
            })
            .when(id == SourceId::MinervaCustom, |row| {
                row.child(self.render_minerva_scope(cx))
            });
        div()
            .id(SharedString::from(format!("drop-source-{}", source.name)))
            .when(!busy, |row| {
                if minerva {
                    reorder_target(
                        row,
                        index,
                        cx.listener(move |this, drag: &ReorderDrag<MinervaCatalog>, _, cx| {
                            this.move_catalog_source(drag.item.0, id, cx);
                        }),
                    )
                } else {
                    catalog_reorder_target(row, id, index, cx)
                }
            })
            .child(contents)
    }

    fn render_source_switch(
        &self,
        source: &SourceDefinition,
        name: &'static str,
        enabled: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let id = source.id;
        let key: ElementId = format!("enable-source-{}", source.name).into();
        let busy = self.preferences_busy();
        let view = cx.entity().downgrade();
        let a11y_view = view.clone();
        let theme = cx.theme();
        let track = if enabled {
            theme.tokens.primary
        } else {
            theme.tokens.switch
        };
        let focus = theme.ring;
        Switch::new(key.clone())
            .accessibility_label(source.name)
            .checked(enabled)
            .disabled(busy)
            .on_change(move |value, _, _, cx| {
                let _ = view.update(cx, |this, cx| this.set_source_enabled(id, value, cx));
            })
            .when(!busy, |toggle| {
                // GPUI's default accessibility click uses the switch's screen
                // coordinates, which can be clipped by the scrolling source list.
                toggle.on_a11y_action(accesskit::Action::Click, move |_, _, cx| {
                    let _ = a11y_view.update(cx, |this, cx| {
                        this.set_source_enabled(id, !enabled, cx);
                    });
                })
            })
            .h_flex()
            .items_center()
            .gap_2()
            .border_1()
            .border_color(theme.transparent)
            .rounded(theme.radius)
            .focus(move |style| style.border_color(focus))
            .when(busy, |toggle| toggle.text_color(theme.muted_foreground))
            .child(
                SwitchTrack::new((key, "track"))
                    .checked(enabled)
                    .disabled(busy)
                    .w(px(32.))
                    .h(px(18.))
                    .flex_shrink_0()
                    .rounded_full()
                    .p(px(2.))
                    .flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .when(enabled, |track| track.justify_end())
                    .bg(track.opacity(if busy { 0.5 } else { 1.0 }))
                    .child(
                        SwitchThumb::new(enabled)
                            .size(px(14.))
                            .rounded_full()
                            .bg(theme.tokens.switch_thumb),
                    ),
            )
            .child(div().text_sm().font_semibold().child(name))
    }

    fn render_minerva_scope(&self, cx: &Context<Self>) -> impl IntoElement {
        let busy = self.preferences_busy();
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.minerva_scope)
                                .aria_label("MiNERVA custom scope (path:<group>/<directory>)")
                                .disabled(busy),
                        ),
                    )
                    .child(
                        Button::new("set-minerva-directory")
                            .label("Set directory")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                let scope = this.minerva_scope.read(cx).value();
                                this.set_minerva_scope(Some(&scope), window, cx);
                            })),
                    ),
            )
            .when_some(self.preferences.minerva_custom_scope(), |section, scope| {
                let label = SharedString::from(scope.to_owned());
                section.child(
                    h_flex()
                        .px_3()
                        .py_1()
                        .gap_2()
                        .child(div().flex_1().min_w_0().line_clamp(2).child(label.clone()))
                        .child(
                            Button::new("edit-minerva-directory")
                                .label("Edit")
                                .small()
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.minerva_scope.update(cx, |input, cx| {
                                        input.set_value(label.clone(), window, cx);
                                    });
                                })),
                        )
                        .child(
                            Button::new("clear-minerva-directory")
                                .label("Clear directory")
                                .small()
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.set_minerva_scope(None, window, cx);
                                })),
                        ),
                )
            })
    }

    fn render_github_releases(&self, cx: &Context<Self>) -> impl IntoElement {
        let busy = self.preferences_busy();
        let releases = self.preferences.github_releases();
        let rows = releases.iter().enumerate().map(|(index, scope)| {
            let label = SharedString::from(scope.to_string());
            let up = scope.clone();
            let down = scope.clone();
            let remove = scope.clone();
            h_flex()
                .id(SharedString::from(format!("github-release-{label}")))
                .px_3()
                .py_1()
                .gap_2()
                .child(div().flex_1().min_w_0().line_clamp(2).child(label.clone()))
                .when(releases.len() > 1, |row| {
                    row.child(
                        reorder_button("github-release-up", IconName::ArrowUp, &label, "up")
                            .disabled(busy || index == 0)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_github_release(&up, index.saturating_sub(1), cx);
                            })),
                    )
                    .child(
                        reorder_button("github-release-down", IconName::ArrowDown, &label, "down")
                            .disabled(busy || index + 1 == releases.len())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_github_release(&down, index + 1, cx);
                            })),
                    )
                })
                .child(
                    Button::new("remove-github-release")
                        .label("Remove")
                        .accessibility_label(format!("Remove {label}"))
                        .small()
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.preferences_busy()
                                && this.preferences.remove_github_release(&remove)
                            {
                                this.preferences_dirty = true;
                                this.update_review_rows(cx);
                                cx.notify();
                            }
                        })),
                )
        });
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.github_release)
                                .aria_label("GitHub release (owner/repo@tag)")
                                .disabled(busy),
                        ),
                    )
                    .child(
                        Button::new("add-github-release")
                            .label("Add release")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_github_release(window, cx);
                            })),
                    ),
            )
            .children(rows)
    }

    fn render_internet_archive_items(&self, cx: &Context<Self>) -> impl IntoElement {
        let busy = self.preferences_busy();
        let items = self.preferences.internet_archive_items();
        let rows = items.iter().enumerate().map(|(index, item)| {
            let label = SharedString::from(item.clone());
            let drag = item.clone();
            let up = item.clone();
            let down = item.clone();
            let remove = item.clone();
            h_flex()
                .id(SharedString::from(format!("internet-archive-item-{label}")))
                .px_3()
                .py_1()
                .gap_2()
                .when(!busy && items.len() > 1, |row| {
                    let row = draggable(row, drag, index, label.clone());
                    reorder_target(
                        row,
                        index,
                        cx.listener(move |this, drag: &ReorderDrag<String>, _, cx| {
                            this.move_item(&drag.item, index, cx);
                        }),
                    )
                })
                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                .child(
                    reorder_button("item-up", IconName::ArrowUp, &label, "up")
                        .disabled(index == 0 || busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.move_item(&up, index.saturating_sub(1), cx)
                        })),
                )
                .child(
                    reorder_button("item-down", IconName::ArrowDown, &label, "down")
                        .disabled(index + 1 == items.len() || busy)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.move_item(&down, index + 1, cx)),
                        ),
                )
                .child(
                    Button::new(SharedString::from(format!("{}-{label}", "remove-item")))
                        .label("Remove")
                        .accessibility_label(format!("Remove {label}"))
                        .small()
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.preferences_busy()
                                && this.preferences.remove_internet_archive_item(&remove)
                            {
                                this.preferences_dirty = true;
                                cx.notify();
                            }
                        })),
                )
        });
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.new_source)
                                .aria_label("Internet Archive item ID or link")
                                .disabled(busy),
                        ),
                    )
                    .child(
                        Button::new("add-source")
                            .label("Add item")
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_source(window, cx)),
                            ),
                    ),
            )
            .when(items.len() > 1, |section| {
                section.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Drag items or use their arrows to change their search order."),
                )
            })
            .children(rows)
    }
}

fn catalog_reorder_target(
    row: Stateful<Div>,
    id: SourceId,
    index: usize,
    cx: &Context<FetcherWindow>,
) -> Stateful<Div> {
    reorder_target(
        row,
        index,
        cx.listener(move |this, drag: &ReorderDrag<SourceId>, _, cx| {
            this.move_catalog_source(drag.item, id, cx);
        }),
    )
}

fn reorder_button(id: &'static str, icon: IconName, name: &str, direction: &str) -> Button {
    let label = format!("Move {name} {direction}");
    Button::new(id)
        .icon(icon)
        .small()
        .accessibility_label(label.clone())
        .tooltip(label)
}

fn render_reference_sources(reference: &[(&SourceDefinition, bool)], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .bg(theme.muted)
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius)
        .child(
            v_flex()
                .px_3()
                .py_2()
                .gap_1()
                .child(div().font_semibold().child("Reference sources"))
                .child(div().text_sm().text_color(theme.muted_foreground).child(
                    "These entries document adapter status outside the editable priority list.",
                )),
        )
        .children(reference.iter().map(|(source, _)| {
            v_flex()
                .px_3()
                .py_2()
                .gap_1()
                .border_t_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .justify_between()
                        .gap_3()
                        .child(div().text_sm().font_semibold().child(source.name))
                        .child(
                            div()
                                .flex_shrink_0()
                                .px_2()
                                .py_0p5()
                                .rounded_full()
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.background)
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(source.availability.label()),
                        ),
                )
                .child(div().text_sm().child(source.coverage))
                .when_some(source.availability.reason(), |row, reason| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(reason),
                    )
                })
        }))
}

#[cfg(test)]
mod reorder_tests {
    use std::any::Any;

    use super::{InsertionEdge, MinervaCatalog, ReorderDrag, SourceId, insertion_edge};

    #[test]
    fn insertion_line_tracks_the_move() {
        assert_eq!(insertion_edge(2, 4), Some(InsertionEdge::After));
        assert_eq!(insertion_edge(6, 4), Some(InsertionEdge::Before));
        assert_eq!(insertion_edge(4, 4), None);
    }

    #[test]
    fn provider_drag_can_reach_the_group_through_nested_rows() {
        let drag = ReorderDrag {
            item: SourceId::BitTorrentMagnet,
            index: 0,
            label: "BitTorrent".into(),
        };
        let payload = &drag as &dyn Any;
        assert!(payload.is::<ReorderDrag<SourceId>>());
        assert!(!payload.is::<ReorderDrag<MinervaCatalog>>());
        assert!(!payload.is::<ReorderDrag<String>>());
    }
}

#[cfg(test)]
mod preference_tests {
    use super::super::catalog_picker::CatalogContext;
    use super::super::{FetcherWindow, Section};
    use crate::batch_workflow::BatchApproval;
    use crate::catalog_document::CatalogDocument;
    use crate::theme;
    use gpui_kit::{TestAppContext, px, size};
    use retro_fetcher::application::{BatchSelection, Session, SourcePreferences};
    use retro_fetcher::sources::SourceId;
    use std::fs;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn ready_catalog(folder: &Path, identity: char) -> Session {
        let path = folder.join(format!("{identity}.json"));
        let digest = identity.to_string().repeat(64);
        fs::write(
            &path,
            format!(
                r#"{{"schema_version":2,
                    "catalog":{{"sha256":"{digest}","header":{{"name":"Owned {identity}"}}}},
                    "sets":[{{"name":"Owned set","roms":[{{
                        "name":"{identity}.bin","size":3,
                        "hashes":{{"md5":"900150983cd24fb0d6963f7d28e17f72"}},
                        "source":{{"internet_archive":{{"item_id":"owned-fixture",
                            "file_path":"shared.bin","file_size":3,
                            "file_md5":"900150983cd24fb0d6963f7d28e17f72"}}}}
                    }}]}}]}}"#
            ),
        )
        .unwrap();
        Session::open_plan(&path).unwrap()
    }

    #[gpui::test]
    fn saving_preferences_refreshes_all_catalogs_without_leaving_settings(cx: &mut TestAppContext) {
        save_preferences_flow(cx, false);
    }

    #[gpui::test(iterations = 10)]
    fn saving_preferences_during_readiness_refresh_uses_the_latest_snapshot(
        cx: &mut TestAppContext,
    ) {
        save_preferences_flow(cx, true);
    }

    fn save_preferences_flow(cx: &mut TestAppContext, during_refresh: bool) {
        let owned = tempfile::tempdir().unwrap();
        let path = owned.path().join("preferences.json");
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::BitTorrentMagnet, false);
        preferences.set_enabled(SourceId::InternetArchiveItems, true);
        preferences.save(&path, None).unwrap();

        let mut document = CatalogDocument::new();
        let mut session = None;
        for identity in ['a', 'b'] {
            document
                .admit_session(ready_catalog(owned.path(), identity), &mut session)
                .unwrap();
        }
        document.select_all(&mut session).unwrap();
        let retained_editor = document.active_id();
        let mut approval = BatchApproval::prepare(document.batch(), &preferences).unwrap();
        let (_, snapshot) = approval
            .run_mut()
            .approve_download_destination(&owned.path().join("approved"), &preferences)
            .unwrap();
        let approved_bytes = fs::read(&snapshot).unwrap();
        let fingerprint = approval.run().saved_plan_sha256().unwrap().to_owned();

        cx.update(gpui_kit::init);
        let window = cx.open_window(size(px(1280.), px(800.)), {
            let path = path.clone();
            move |window, cx| {
                FetcherWindow::with_preferences_path(
                    theme::Preference::for_test(),
                    Some(path),
                    window,
                    cx,
                )
            }
        });
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                assert_eq!(view.preferences, preferences);
                view.section = Section::Sources;
                view.catalog_context = CatalogContext::from_document(&document, &preferences);
                view.catalog_document = document;
                view.session = session;
                view.batch_flow.approval = Some(approval);
                view.update_review_rows(cx);
                assert_eq!(view.catalog_context.ready_sources(), 2);
            })
            .unwrap();

        let mut observations = Vec::new();
        let enabled_cases = if during_refresh {
            vec![true]
        } else {
            vec![false, true]
        };
        for &enabled in &enabled_cases {
            window
                .update(cx, |view, window, cx| {
                    if during_refresh {
                        view.set_source_enabled(SourceId::InternetArchiveItems, false, cx);
                        view.refresh_catalog_readiness(cx);
                        assert!(
                            view.busy(),
                            "the earlier readiness worker must own the draft"
                        );
                    }
                    view.set_source_enabled(SourceId::InternetArchiveItems, enabled, cx);
                    view.save_preferences(window, cx);
                    assert!(view.saving_preferences);
                })
                .unwrap();
            cx.run_until_parked();
            observations.push(
                window
                    .update(cx, |view, _, _| {
                        (
                            view.catalog_context.ready_sources(),
                            view.section == Section::Sources,
                            !view.saving_preferences
                                && !view.busy()
                                && view._catalog_readiness_subscription.is_none(),
                            view.error.clone(),
                            view.catalog_document.selection(),
                            view.catalog_document.active_id(),
                            view.batch_flow
                                .approval
                                .as_ref()
                                .unwrap()
                                .run()
                                .saved_plan_sha256()
                                .unwrap()
                                .to_owned(),
                            view.status.clone(),
                        )
                    })
                    .unwrap(),
            );
            assert_eq!(
                SourcePreferences::open(&path)
                    .unwrap()
                    .is_enabled(SourceId::InternetArchiveItems),
                enabled
            );
            assert_eq!(fs::read(&snapshot).unwrap(), approved_bytes);
        }

        // The real Save path configures sharing, using only this temporary root.
        // Close that idle service before the temporary directory is reclaimed.
        let runtime = window
            .update(cx, |view, _, _| {
                view._sharing_task = None;
                view.sharing_runtime.take().unwrap()
            })
            .unwrap();
        runtime.shutdown().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !runtime.is_closed() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(runtime.is_closed(), "the owned sharing service must finish");
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();

        for (observation, enabled) in observations.into_iter().zip(enabled_cases) {
            let ready = if enabled { 2 } else { 0 };
            let (actual, settings, finished, error, selection, active, approval, status) =
                observation;
            assert_eq!(actual, ready, "Save must refresh the all-catalog readiness");
            assert!(settings, "saving preferences must retain Settings");
            assert_eq!(status, "Preferences saved");
            assert!(finished, "Save and its readiness worker must finish");
            assert!(error.is_none(), "{error:?}");
            assert_eq!(selection, BatchSelection::All);
            assert_eq!(active, retained_editor);
            assert_eq!(approval, fingerprint);
        }
    }
}
