use std::fs;
use std::io;

use gpui_base::{LogicalStyledExt as _, StyledExt, Switch, SwitchThumb, SwitchTrack};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::internet_archive_item_id;
use retro_fetcher::sources::{
    GithubReleaseScope, SharingSettings, SourceDefinition, SourceId, SourcePreferences,
};

use super::FetcherWindow;

mod sharing;

pub(super) use sharing::SharingInputs;

#[derive(Clone)]
enum SourceDrag {
    Catalog(SourceId),
    InternetArchiveItem(String),
}

impl Render for SourceDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = match self {
            Self::Catalog(id) => id.definition().name.to_owned(),
            Self::InternetArchiveItem(item) => item.clone(),
        };
        div()
            .px_3()
            .py_2()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .child(label)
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

    pub(super) fn render_sources(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let preferences_busy = self.preferences_busy();
        let has_changes =
            self.preferences_dirty || self.sharing.changed(self.saved_sharing_settings(), cx);
        let (available, unavailable): (Vec<_>, Vec<_>) = self
            .preferences
            .ordered_sources()
            .partition(|(source, _)| source.availability.is_available());
        let available_rows = available
            .iter()
            .enumerate()
            .map(|(index, (source, enabled))| {
                let previous = index.checked_sub(1).map(|target| available[target].0.id);
                let next = available.get(index + 1).map(|(target, _)| target.id);
                self.render_available_source(source, *enabled, previous, next, cx)
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let unavailable_rows = unavailable.iter().map(|(source, _)| {
            v_flex()
                .px_3()
                .py_2()
                .gap_1()
                .bg(cx.theme().muted)
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    h_flex()
                        .justify_between()
                        .gap_3()
                        .child(div().font_bold().child(source.name))
                        .child(div().text_sm().child(source.availability.label())),
                )
                .child(div().text_sm().child(source.coverage))
                .when_some(source.availability.reason(), |row, reason| {
                    row.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(reason),
                    )
                })
        });
        v_flex()
            .size_full()
            .min_h_0()
            .p_4()
            .gap_3()
            .child(div().text_xl().font_bold().child("Settings"))
            .when(self.loading_preferences, |view| {
                view.child(div().text_sm().child("Loading preferences"))
            })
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
                    .flex_1()
                    .min_h_0()
                    .child(self.render_sharing_settings(cx))
                    .child(div().pb_2().font_bold().child("Sources"))
                    .child(div().pb_1().text_sm().child("Search priority"))
                    .children(available_rows)
                    .child(
                        div()
                            .pt_4()
                            .pb_1()
                            .font_bold()
                            .child("Other sources · reference only"),
                    )
                    .child(
                        div()
                            .pb_2()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("These sources can’t be enabled."),
                    )
                    .children(unavailable_rows)
                    .overflow_y_scrollbar()
                    .id("source-catalog"),
            )
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .items_center()
                    .child(
                        Button::new("save-sources")
                            .label(if self.saving_preferences {
                                "Saving preferences"
                            } else {
                                "Save preferences"
                            })
                            .disabled(preferences_busy || !has_changes)
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.save_preferences(window, cx)
                                }),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(if self.preferences_read_failed {
                                "Reload preferences before saving."
                            } else if self.saving_preferences {
                                "Saving your changes…"
                            } else if self.loading_preferences {
                                "Loading preferences…"
                            } else if has_changes {
                                "Unsaved changes"
                            } else {
                                "No changes to save."
                            }),
                    ),
            )
    }

    fn render_available_source(
        &self,
        source: &SourceDefinition,
        enabled: bool,
        previous: Option<SourceId>,
        next: Option<SourceId>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = source.id;
        let busy = self.preferences_busy();
        let can_reorder = previous.is_some() || next.is_some();
        v_flex()
            .px_3()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .id(SharedString::from(format!("{}-{}", "source", source.name)))
                    .gap_2()
                    .when(can_reorder && !busy, |row| {
                        row.on_drag(SourceDrag::Catalog(id), |drag, _, _, cx| {
                            cx.new(|_| drag.clone())
                        })
                        .on_drop(cx.listener(
                            move |this, drag: &SourceDrag, _, cx| {
                                if let SourceDrag::Catalog(from) = drag {
                                    this.move_catalog_source(*from, id, cx);
                                }
                            },
                        ))
                    })
                    .child(self.render_source_switch(source, enabled, cx))
                    .child(div().flex_1().min_w_0())
                    .child(div().text_sm().child(source.availability.label()))
                    .when(can_reorder, |row| {
                        row.child(
                            Button::new(SharedString::from(format!(
                                "{}-{}",
                                "catalog-up", source.name
                            )))
                            .label("Move up")
                            .small()
                            .disabled(busy || previous.is_none())
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(target) = previous {
                                        this.move_catalog_source(id, target, cx);
                                    }
                                },
                            )),
                        )
                        .child(
                            Button::new(SharedString::from(format!(
                                "{}-{}",
                                "catalog-down", source.name
                            )))
                            .label("Move down")
                            .small()
                            .disabled(busy || next.is_none())
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(target) = next {
                                        this.move_catalog_source(id, target, cx);
                                    }
                                },
                            )),
                        )
                    }),
            )
            .child(div().text_sm().child(source.coverage))
            .when(id == SourceId::InternetArchiveItems, |row| {
                row.child(self.render_internet_archive_items(cx))
            })
            .when(id == SourceId::GithubReleases, |row| {
                row.child(self.render_github_releases(cx))
            })
            .when(id == SourceId::MinervaCustom, |row| {
                row.child(self.render_minerva_scope(cx))
            })
    }

    fn render_source_switch(
        &self,
        source: &SourceDefinition,
        enabled: bool,
        cx: &mut Context<Self>,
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
            .child(div().text_sm().child(source.name))
    }

    fn render_minerva_scope(&self, cx: &mut Context<Self>) -> impl IntoElement {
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

    fn render_github_releases(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                        Button::new("github-release-up")
                            .label("Move up")
                            .accessibility_label(format!("Move {label} up"))
                            .small()
                            .disabled(busy || index == 0)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_github_release(&up, index.saturating_sub(1), cx);
                            })),
                    )
                    .child(
                        Button::new("github-release-down")
                            .label("Move down")
                            .accessibility_label(format!("Move {label} down"))
                            .small()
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

    fn render_internet_archive_items(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.preferences_busy();
        let items = self.preferences.internet_archive_items();
        let rows = items.iter().enumerate().map(|(index, item)| {
            let label = SharedString::from(item.clone());
            let drag = item.clone();
            let up = item.clone();
            let down = item.clone();
            let remove = item.clone();
            h_flex()
                .id(SharedString::from(format!(
                    "{}-{label}",
                    "internet-archive-item"
                )))
                .px_3()
                .py_1()
                .gap_2()
                .when(!busy && items.len() > 1, |row| {
                    row.on_drag(SourceDrag::InternetArchiveItem(drag), |drag, _, _, cx| {
                        cx.new(|_| drag.clone())
                    })
                    .on_drop(cx.listener(
                        move |this, drag: &SourceDrag, _, cx| {
                            if let SourceDrag::InternetArchiveItem(from) = drag {
                                this.move_item(from, index, cx);
                            }
                        },
                    ))
                })
                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                .child(
                    Button::new(SharedString::from(format!("{}-{label}", "item-up")))
                        .label("Move up")
                        .small()
                        .disabled(index == 0 || busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.move_item(&up, index.saturating_sub(1), cx)
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("{}-{label}", "item-down")))
                        .label("Move down")
                        .small()
                        .disabled(index + 1 == items.len() || busy)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.move_item(&down, index + 1, cx)),
                        ),
                )
                .child(
                    Button::new(SharedString::from(format!("{}-{label}", "remove-item")))
                        .label("Remove")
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
                        .child(
                            "Drag items or use Move up and Move down to set their search order.",
                        ),
                )
            })
            .children(rows)
    }
}
