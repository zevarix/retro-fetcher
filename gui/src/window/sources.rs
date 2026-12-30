use std::fs;
use std::io;
use std::ops::Range;

use gpui_base::{
    InteractiveElementExt as _, LogicalStyledExt as _, StyledExt, Switch, SwitchThumb, SwitchTrack,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::internet_archive_item_id;
use retro_fetcher::sources::{
    GithubReleaseScope, ProviderId, SharingSettings, SourceAvailability, SourceDefinition,
    SourceId, SourcePreferences,
};

use crate::review::display_text;

use super::presentation::{Tone, technical, technical_path};
use super::{FetcherWindow, Section};

mod sharing;

pub(super) use sharing::SharingInputs;

::gpui::actions!(settings, [EnterSettingsPanel]);

const TAB_STRIP_CONTEXT: &str = "SettingsTabStrip";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum SettingsTab {
    #[default]
    Sources,
    Storage,
    TorrentSharing,
}

impl SettingsTab {
    const ALL: [Self; 3] = [Self::Sources, Self::Storage, Self::TorrentSharing];

    fn index(self) -> usize {
        match self {
            Self::Sources => 0,
            Self::Storage => 1,
            Self::TorrentSharing => 2,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Sources => "Sources",
            Self::Storage => "Storage",
            Self::TorrentSharing => "Torrent Sharing",
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::Sources => "settings-sources-tab",
            Self::Storage => "settings-storage-tab",
            Self::TorrentSharing => "settings-sharing-tab",
        }
    }
}

pub(super) struct SettingsFocus {
    roots: [FocusHandle; 3],
    anchors: [Option<WeakFocusHandle>; 3],
    pending: Option<(SettingsTab, Option<FocusHandle>)>,
    _subscriptions: [Subscription; 3],
}

impl SettingsFocus {
    pub(super) fn new(window: &mut Window, cx: &mut Context<FetcherWindow>) -> Self {
        let roots = SettingsTab::ALL.map(|_| cx.focus_handle());
        let subscriptions = SettingsTab::ALL.map(|tab| {
            let index = tab.index();
            cx.on_focus_out(&roots[index], window, move |view, event, _, _| {
                view.settings_focus.anchors[index] = Some(event.blurred);
            })
        });
        Self {
            roots,
            anchors: Default::default(),
            pending: None,
            _subscriptions: subscriptions,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum PreferenceField {
    ArchiveItem,
    GithubRelease,
    MinervaScope,
    SharingLimits,
}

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
    pub(crate) fn bind_settings_keys(cx: &mut App) {
        cx.bind_keys([KeyBinding::new(
            "tab",
            EnterSettingsPanel,
            Some(TAB_STRIP_CONTEXT),
        )]);
    }

    pub(super) fn select_settings_tab(
        &mut self,
        tab: SettingsTab,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_tab = tab;
        self.settings_focus.pending = None;
        cx.notify();
    }

    fn focus_settings_panel(&self, window: &mut Window, cx: &mut App) {
        let index = self.settings_tab.index();
        let root = &self.settings_focus.roots[index];
        if !root.is_rendered(window) {
            return;
        }
        let remembered = self.settings_focus.anchors[index]
            .as_ref()
            .and_then(WeakFocusHandle::upgrade)
            .filter(|handle| root.contains(handle, window));
        let fallback = match self.settings_tab {
            SettingsTab::TorrentSharing if !self.preferences_busy() => self.sharing.rate_focus(cx),
            _ => root.clone(),
        };
        let target = remembered.as_ref().unwrap_or_else(|| {
            if root.contains(&fallback, window) {
                &fallback
            } else {
                root
            }
        });
        target.focus(window, cx);
    }

    pub(super) fn request_settings_panel_focus(&mut self, window: &Window, cx: &App) {
        self.settings_focus.pending = Some((self.settings_tab, window.focused(cx)));
    }

    pub(super) fn restore_requested_settings_focus(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some((tab, origin)) = self.settings_focus.pending.take() else {
            return;
        };
        let owner = cx.weak_entity();
        // Resolve the remembered control after the Settings panel remounts.
        window.defer(cx, move |window, cx| {
            let _ = owner.update(cx, |view, cx| {
                if view.section != Section::Sources || view.settings_tab != tab {
                    return;
                }
                let focused = window.focused(cx);
                let origin_unmounted = focused.is_none()
                    && origin
                        .as_ref()
                        .is_some_and(|handle| !handle.is_rendered(window));
                if focused == origin || origin_unmounted {
                    view.focus_settings_panel(window, cx);
                }
            });
        });
    }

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

    fn clear_preference_validation(&mut self, field: PreferenceField) {
        if self.preference_validation_field == Some(field) {
            self.preference_validation_field = None;
            self.preference_validation_error = None;
        }
    }

    fn show_preference_validation(&mut self, field: PreferenceField, error: String) {
        self.section_notice = None;
        self.preference_validation_field = Some(field);
        self.preference_validation_error = Some(error);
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
        if self.loading_preferences || self.saving_preferences {
            return;
        }
        self.loading_preferences = true;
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
                        this.section_notice = None;
                        this.preferences_read_failed = true;
                        this.preference_io_error = Some(error.to_string());
                    }
                }
                if !this.preferences_read_failed {
                    this.preference_io_error = None;
                    this.clear_preference_validation(PreferenceField::SharingLimits);
                    this.apply_sharing_settings(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn save_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.preferences_path.clone() else {
            self.section_notice = None;
            self.preference_io_error =
                Some("A local application data folder is unavailable.".into());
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
                self.show_preference_validation(PreferenceField::SharingLimits, error);
                cx.notify();
                return;
            }
        };
        self.clear_preference_validation(PreferenceField::SharingLimits);
        let sharing_changed = sharing != self.saved_sharing_settings();
        if !self.preferences_dirty && !sharing_changed {
            self.sharing.set_values(sharing, window, cx);
            cx.notify();
            return;
        }
        self.saving_preferences = true;
        let window = self.window;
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
                        // Only a confirmed write may replace the literal draft.
                        let _ = window.update(cx, |_, window, cx| {
                            this.sharing
                                .set_values(saved.sharing_settings(), window, cx);
                        });
                        this.preferences = saved.clone();
                        this.saved_preferences = Some(saved);
                        this.preferences_dirty = false;
                        this.preference_io_error = None;
                        this.show_section_notice(
                            Section::Sources,
                            Tone::Success,
                            "Preferences saved",
                        );
                        this.apply_sharing_settings(cx);
                        this.refresh_catalog_readiness(cx);
                    }
                    Err(error) => {
                        this.section_notice = None;
                        this.preference_io_error = Some(error.to_string());
                    }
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
            self.clear_preference_validation(PreferenceField::ArchiveItem);
            cx.notify();
            return;
        }
        match internet_archive_item_id(item)
            .and_then(|id| self.preferences.add_internet_archive_item(id))
        {
            Ok(()) => {
                self.preferences_dirty = true;
                self.clear_preference_validation(PreferenceField::ArchiveItem);
                self.new_source
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            Err(error) => {
                self.show_preference_validation(PreferenceField::ArchiveItem, error.to_string());
            }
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
                self.clear_preference_validation(PreferenceField::GithubRelease);
                self.github_release
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.update_review_rows(cx);
            }
            Err(error) => {
                self.show_preference_validation(PreferenceField::GithubRelease, error.to_string());
            }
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
                self.clear_preference_validation(PreferenceField::MinervaScope);
                self.minerva_scope
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            Err(error) => {
                self.show_preference_validation(PreferenceField::MinervaScope, error.to_string());
            }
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
        v_flex()
            .size_full()
            .min_h_0()
            .p_4()
            .gap_3()
            .child(div().text_xl().font_bold().child("Settings"))
            .child(
                div()
                    .flex_shrink_0()
                    .key_context(TAB_STRIP_CONTEXT)
                    .on_action(cx.listener(|this, _: &EnterSettingsPanel, window, cx| {
                        this.focus_settings_panel(window, cx);
                    }))
                    .child(
                        TabBar::new("settings-tabs")
                            .small()
                            .underline()
                            .selected_index(self.settings_tab.index())
                            .children(SettingsTab::ALL.map(|tab| {
                                Tab::new()
                                    .label(tab.label())
                                    .debug_selector(move || tab.selector().into())
                            }))
                            .on_click(cx.listener(|this, index: &usize, window, cx| {
                                this.select_settings_tab(SettingsTab::ALL[*index], window, cx);
                            })),
                    ),
            )
            .child(self.render_settings_panel(cx))
            .child(self.render_preference_strip(cx))
    }

    fn render_settings_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        let tab = self.settings_tab;
        let root = &self.settings_focus.roots[tab.index()];
        let (id, scroll, content) = match tab {
            SettingsTab::Sources => (
                "source-catalog",
                &self.settings_scroll,
                self.render_source_inventory(cx).into_any_element(),
            ),
            SettingsTab::Storage => (
                "settings-storage-scroll",
                &self.storage_scroll,
                self.render_storage(cx).into_any_element(),
            ),
            SettingsTab::TorrentSharing => (
                "settings-sharing-scroll",
                &self.sharing_settings_scroll,
                self.render_sharing_settings(cx).into_any_element(),
            ),
        };

        v_flex()
            .id(("settings-panel", tab.index()))
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .role(Role::TabPanel)
            .aria_label(tab.label())
            .track_focus(root)
            .border_1()
            .border_color(cx.theme().transparent)
            .rounded(cx.theme().radius)
            .focus(|panel| panel.border_color(cx.theme().ring))
            .child(
                v_flex()
                    .id(id)
                    .size_full()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .lock_scroll_axis()
                    .child(v_flex().flex_none().pr_3().child(content)),
            )
            .child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Always))
    }

    fn render_preference_strip(&self, cx: &Context<Self>) -> impl IntoElement {
        let busy = self.preferences_busy();
        let has_changes =
            self.preferences_dirty || self.sharing.changed(self.saved_sharing_settings(), cx);
        let show_unsaved = !busy && has_changes;
        let theme = cx.theme();
        let save_status = if self.saving_preferences {
            "Saving your changes."
        } else if self.loading_preferences {
            "Loading preferences."
        } else if self.preferences_read_failed {
            "Reload preferences before saving."
        } else if has_changes {
            "Unsaved changes"
        } else {
            "No changes to save."
        };
        v_flex()
            .flex_shrink_0()
            .gap_2()
            .border_t_1()
            .border_color(theme.border)
            .pt_3()
            .when_some(
                self.preference_validation_error.as_deref(),
                |strip, error| {
                    strip.child(preference_error("preference-validation-error", error, cx))
                },
            )
            .when_some(self.preference_io_error.as_deref(), |strip, error| {
                strip.child(preference_error("preference-io-error", error, cx))
            })
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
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
                    .when(self.preferences_read_failed, |row| {
                        row.child(
                            Button::new("reload-sources")
                                .debug_selector(|| "reload-sources".into())
                                .label("Retry")
                                .disabled(self.loading_preferences)
                                .on_click(cx.listener(|this, _, _, cx| this.load_preferences(cx))),
                        )
                    })
                    .child(
                        Button::new("save-sources")
                            .debug_selector(|| "save-sources".into())
                            .label(if self.saving_preferences {
                                "Saving preferences"
                            } else {
                                "Save preferences"
                            })
                            .primary()
                            .disabled(busy || !has_changes)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_preferences(window, cx);
                            })),
                    ),
            )
    }

    fn render_source_inventory(&self, cx: &Context<Self>) -> impl IntoElement {
        let (editable, mut reference): (Vec<_>, Vec<_>) = self
            .preferences
            .ordered_sources()
            .partition(|(source, _)| source.availability.is_available());
        // Only the reference list can be grouped without changing search priority.
        reference.sort_by_key(|(source, _)| {
            let has_route = matches!(
                source.availability,
                SourceAvailability::ItemSuggestions(_) | SourceAvailability::TransferOnly(_)
            );
            (!has_route, source.availability.label())
        });
        v_flex()
            .gap_4()
            .child(div().text_sm().child(
                "Search checks compatible enabled sources in order. Drag a row or use Up and Down to change priority. Editing a disabled source leaves it disabled.",
            ))
            .child(self.render_editable_sources(&editable, cx))
            .child(render_reference_sources(&reference, cx))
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
                    .child("Editable sources · search priority"),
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
                    .bg(cx.theme().muted)
                    .when(!busy, |header| draggable(header, id, index, "MiNERVA"))
                    .child(div().text_sm().font_semibold().child("MiNERVA"))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Move this group together or reorder its catalogs below."),
                    )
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
                reorder_button("catalog-up", name, InsertionEdge::Before)
                    .disabled(busy || previous.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(target) = previous {
                            this.move_catalog_source(id, target, cx);
                        }
                    })),
            )
            .child(
                reorder_button("catalog-down", name, InsertionEdge::After)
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
            })
            .when(id == SourceId::CustomHttps, |row| {
                row.child(self.render_manifest_setup(cx))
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
        let status = match id {
            _ if !enabled => "Disabled",
            SourceId::BitTorrentMagnet => "Enabled · transfer only",
            SourceId::MinervaCustom if self.preferences.minerva_custom_scope().is_none() => {
                "Enabled · set a directory"
            }
            SourceId::InternetArchiveItems
                if self.preferences.internet_archive_items().is_empty() =>
            {
                "Enabled · add an item"
            }
            SourceId::GithubReleases if self.preferences.github_releases().is_empty() => {
                "Enabled · add a release"
            }
            _ => "Enabled",
        };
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
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .text_color(if enabled {
                        theme.primary
                    } else {
                        theme.muted_foreground
                    })
                    .child(status),
            )
    }

    fn render_manifest_setup(&self, cx: &App) -> Div {
        let section = v_flex().pl_10().gap_1().text_xs();
        let Some(path) = self.preferences_path.as_deref() else {
            return section.child("The local preferences file is unavailable. Manifest setup requires a local configuration folder.");
        };
        section
            .child("Save your changes and quit Retro Fetcher. Add the manifest ID, absolute path and approved hosts to the preferences file, then reopen the app.")
            .child(technical_path("manifest-preferences-path", "Preferences file", path, cx))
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
                                .font_family(cx.theme().mono_font_family.clone())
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
                        .child(div().flex_1().min_w_0().child(technical(
                            "minerva-configured-path",
                            "Configured directory",
                            scope,
                            cx,
                        )))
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
                        reorder_button("github-release-up", &label, InsertionEdge::Before)
                            .disabled(busy || index == 0)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_github_release(&up, index.saturating_sub(1), cx);
                            })),
                    )
                    .child(
                        reorder_button("github-release-down", &label, InsertionEdge::After)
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
                                .font_family(cx.theme().mono_font_family.clone())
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
                    reorder_button("item-up", &label, InsertionEdge::Before)
                        .disabled(index == 0 || busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.move_item(&up, index.saturating_sub(1), cx)
                        })),
                )
                .child(
                    reorder_button("item-down", &label, InsertionEdge::After)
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
                                .font_family(cx.theme().mono_font_family.clone())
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

fn preference_error(id: &'static str, error: &str, cx: &App) -> impl IntoElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .min_w_0()
        .text_sm()
        .text_color(cx.theme().danger)
        .whitespace_normal()
        .child(display_text(error))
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

fn reorder_button(id: &'static str, name: &str, edge: InsertionEdge) -> Button {
    let (icon, direction, label) = match edge {
        InsertionEdge::Before => (IconName::ArrowUp, "Up", format!("Move {name} up")),
        InsertionEdge::After => (IconName::ArrowDown, "Down", format!("Move {name} down")),
    };
    Button::new(id)
        .icon(icon)
        .label(direction)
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
                .child(div().font_semibold().child("Reference sources · read only"))
                .child(div().text_sm().text_color(theme.muted_foreground).child(
                    "These entries are grouped by capability. They cannot be enabled or reordered here.",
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
pub(super) mod preference_tests {
    use super::super::catalog_picker::CatalogContext;
    use super::super::{FetcherWindow, Section};
    use super::{SettingsTab, Tone};
    use crate::batch_workflow::BatchApproval;
    use crate::catalog_browser::CatalogBrowser;
    use crate::catalog_document::CatalogDocument;
    use crate::theme;
    use gpui::{
        AppContext, Entity, Focusable as _, KeyUpEvent, Keystroke, TestAppContext,
        VisualTestContext, px, size,
    };
    use retro_fetcher::application::{BatchSelection, RatioLimit, Session, SourcePreferences};
    use retro_fetcher::sources::{SharingSettings, SourceId};
    use std::fs;
    use std::num::NonZeroU64;
    use std::path::Path;
    use std::time::{Duration, Instant};

    pub(in crate::window) fn offline_settings_window(
        path: &Path,
        cx: &mut TestAppContext,
    ) -> (Entity<FetcherWindow>, VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            FetcherWindow::bind_settings_keys(cx);
        });
        let path = path.to_owned();
        let window = cx.open_window(size(px(1000.), px(680.)), move |window, cx| {
            let view = cx.new(|cx| {
                let mut view = FetcherWindow::with_catalog_browser_factory(
                    theme::Preference::for_test(),
                    Some(path),
                    CatalogBrowser::initialize,
                    window,
                    cx,
                );
                view.section = Section::Sources;
                view
            });
            gpui_base::Root::new(view, window, cx)
        });
        window
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        let view = window.root(cx).unwrap().read_with(cx, |root, _| {
            root.view()
                .clone()
                .downcast::<FetcherWindow>()
                .ok()
                .unwrap()
        });
        let mut cx = VisualTestContext::from_window(*window, cx);
        settings_frame(&mut cx);
        (view, cx)
    }

    pub(in crate::window) fn settings_frame(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }

    pub(in crate::window) fn close_settings_window(
        view: &Entity<FetcherWindow>,
        cx: &mut VisualTestContext,
    ) {
        let runtime = view.update(cx, |view, _| {
            view._sharing_task = None;
            view.sharing_runtime.take()
        });
        if let Some(runtime) = runtime {
            runtime.shutdown().unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !runtime.is_closed() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(runtime.is_closed(), "the owned sharing service must finish");
        }
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }

    fn preferences_fixture(path: &Path) -> SourcePreferences {
        let mut preferences = SourcePreferences::default();
        preferences.set_enabled(SourceId::BitTorrentMagnet, false);
        preferences.set_enabled(SourceId::InternetArchiveItems, true);
        preferences.save(path, None).unwrap();
        preferences
    }

    fn enter_ratio(view: &Entity<FetcherWindow>, value: &str, cx: &mut VisualTestContext) {
        let ratio = view.read_with(cx, |view, _| view.sharing.ratio_input());
        cx.update(|window, cx| {
            ratio.update(cx, |input, cx| input.set_value("", window, cx));
            ratio.read(cx).focus_handle(cx).focus(window, cx);
        });
        settings_frame(cx);
        cx.simulate_input(value);
        settings_frame(cx);
        assert_eq!(
            ratio.read_with(cx, |input, _| input.value().to_string()),
            value
        );
    }

    pub(in crate::window) fn click_settings(selector: &'static str, cx: &mut VisualTestContext) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("Expected a rendered {selector} control"));
        cx.simulate_click(bounds.center(), Default::default());
        settings_frame(cx);
    }

    pub(in crate::window) fn save_settings(cx: &mut VisualTestContext) {
        click_settings("save-sources", cx);
        cx.run_until_parked();
        settings_frame(cx);
    }

    fn press_tab_key(key: &'static str, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes(key);
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse(key).unwrap(),
        });
        settings_frame(cx);
    }

    #[gpui::test]
    fn settings_tabs_preserve_invalid_draft_and_save_both_preferences(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let path = owned.path().join("preferences.json");
        let preferences = preferences_fixture(&path);
        let original = fs::read(&path).unwrap();
        let mut document = CatalogDocument::new();
        let mut session = None;
        document
            .admit_session(ready_catalog(owned.path(), 'a'), &mut session)
            .unwrap();
        let mut approval = BatchApproval::prepare(document.batch(), &preferences).unwrap();
        let folder = owned.path().join("approved");
        let (_, snapshot) = approval
            .run_mut()
            .approve_download_destination(&folder, &preferences)
            .unwrap();
        let approved_bytes = fs::read(&snapshot).unwrap();
        let fingerprint = approval.run().saved_plan_sha256().unwrap().to_owned();
        let (view, ref mut cx) = offline_settings_window(&path, cx);
        view.update(cx, |view, cx| {
            view.catalog_context = CatalogContext::from_document(&document, &preferences);
            view.catalog_document = document;
            view.session = session;
            view.batch_flow.approval = Some(approval);
            view.set_source_enabled(SourceId::InternetArchiveItems, false, cx);
            view.error = Some("An unrelated workflow failed.".into());
        });
        click_settings("settings-sources-tab", cx);
        press_tab_key("end", cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings_tab, SettingsTab::Sources)
        });
        let tab_focus = cx.update(|window, cx| window.focused(cx).unwrap());
        press_tab_key("space", cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings_tab, SettingsTab::TorrentSharing)
        });
        cx.update(|window, _| assert!(tab_focus.is_focused(window)));

        enter_ratio(&view, "1.2345", cx);
        let ratio_focus = cx.update(|window, cx| window.focused(cx).unwrap());
        click_settings("settings-storage-tab", cx);
        save_settings(cx);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read(&snapshot).unwrap(), approved_bytes);
        super::super::storage::tests::inspect_owned_storage(&view, folder, cx);
        click_settings("settings-sharing-tab", cx);
        press_tab_key("tab", cx);
        cx.update(|window, _| assert!(ratio_focus.is_focused(window)));
        view.read_with(cx, |view, cx| {
            let (tone, message) = view.idle_footer();
            assert!(matches!(tone, Tone::Success));
            assert!(message.starts_with("Storage measured."));
            assert_eq!(view.error.as_deref(), Some("An unrelated workflow failed."));
            assert!(view.preferences_dirty);
            assert!(!view.preferences.is_enabled(SourceId::InternetArchiveItems));
            assert_eq!(
                view.sharing.ratio_input().read(cx).value().as_ref(),
                "1.2345"
            );
            assert_eq!(
                view.preference_validation_error.as_deref(),
                Some("Enter a positive ratio with up to three decimal places, such as 0.500.")
            );
        });
        assert!(cx.debug_bounds("preference-validation-error").is_some());

        view.update(cx, |view, cx| {
            view.section = Section::Plan;
            assert!(matches!(
                view.idle_footer(),
                (Tone::Error, "An unrelated workflow failed.")
            ));
            cx.notify();
        });
        settings_frame(cx);
        click_settings("nav-settings", cx);
        view.read_with(cx, |view, _| {
            assert!(view.section == Section::Sources);
            assert_eq!(view.settings_tab, SettingsTab::TorrentSharing);
        });
        cx.update(|window, _| assert!(ratio_focus.is_focused(window)));

        enter_ratio(&view, "1.25", cx);
        save_settings(cx);
        let saved = SourcePreferences::open(&path).unwrap();
        assert!(!saved.is_enabled(SourceId::InternetArchiveItems));
        assert_eq!(
            saved
                .sharing_settings()
                .ratio_limit
                .unwrap()
                .thousandths()
                .get(),
            1250
        );
        view.read_with(cx, |view, cx| {
            assert!(!view.preferences_dirty);
            assert!(!view.sharing.changed(view.saved_sharing_settings(), cx));
            assert!(view.preference_validation_error.is_none());
            assert!(matches!(
                view.idle_footer(),
                (Tone::Success, "Preferences saved")
            ));
            assert_eq!(
                view.batch_flow
                    .approval
                    .as_ref()
                    .unwrap()
                    .run()
                    .saved_plan_sha256(),
                Some(fingerprint.as_str())
            );
        });
        assert_eq!(fs::read(&snapshot).unwrap(), approved_bytes);
        close_settings_window(&view, cx);
    }

    #[gpui::test]
    fn settings_tabs_failed_save_retains_literal_and_feedback(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let path = owned.path().join("preferences.json");
        let preferences = preferences_fixture(&path);
        let original = fs::read(&path).unwrap();
        let mut session = ready_catalog(owned.path(), 'a');
        let folder = owned.path().join("download");
        session
            .approve_download_destination(&folder, &preferences)
            .unwrap();
        let (view, ref mut cx) = offline_settings_window(&path, cx);
        view.update(cx, |view, cx| {
            view.set_source_enabled(SourceId::InternetArchiveItems, false, cx);
        });
        click_settings("settings-sharing-tab", cx);
        enter_ratio(&view, "1.20", cx);
        let mut external = preferences.clone();
        external.add_internet_archive_item("external-edit").unwrap();
        external.save(&path, Some(&preferences)).unwrap();
        let external_bytes = fs::read(&path).unwrap();
        save_settings(cx);
        let io_error = view.read_with(cx, |view, cx| {
            assert!(!view.saving_preferences);
            assert!(view.preferences_dirty);
            assert_eq!(
                view.sharing.ratio_input().read(cx).value().as_ref(),
                "1.20",
                "a write conflict must retain the literal draft"
            );
            view.preference_io_error.as_ref().unwrap().clone()
        });
        assert!(io_error.contains("changed since they were loaded"));
        assert_eq!(fs::read(&path).unwrap(), external_bytes);

        enter_ratio(&view, "1.2345", cx);
        click_settings("settings-storage-tab", cx);
        save_settings(cx);
        super::super::storage::tests::inspect_owned_storage(&view, folder, cx);
        click_settings("settings-sharing-tab", cx);
        view.read_with(cx, |view, cx| {
            let (tone, message) = view.idle_footer();
            assert!(matches!(tone, Tone::Success));
            assert!(message.starts_with("Storage measured."));
            assert_eq!(
                view.sharing.ratio_input().read(cx).value().as_ref(),
                "1.2345"
            );
            assert_eq!(view.preference_io_error.as_deref(), Some(io_error.as_str()));
            assert_eq!(
                view.preference_validation_error.as_deref(),
                Some("Enter a positive ratio with up to three decimal places, such as 0.500.")
            );
        });
        assert!(cx.debug_bounds("preference-io-error").is_some());
        assert!(cx.debug_bounds("preference-validation-error").is_some());
        assert_eq!(fs::read(&path).unwrap(), external_bytes);

        fs::write(&path, original).unwrap();
        enter_ratio(&view, "1.20", cx);
        save_settings(cx);
        let saved = SourcePreferences::open(&path).unwrap();
        assert!(!saved.is_enabled(SourceId::InternetArchiveItems));
        assert_eq!(
            saved
                .sharing_settings()
                .ratio_limit
                .unwrap()
                .thousandths()
                .get(),
            1200
        );
        view.read_with(cx, |view, cx| {
            assert!(!view.preferences_dirty);
            assert!(!view.sharing.changed(view.saved_sharing_settings(), cx));
            assert!(view.preference_io_error.is_none());
            assert!(view.preference_validation_error.is_none());
        });
        close_settings_window(&view, cx);
    }

    #[gpui::test]
    fn settings_tabs_normalize_unchanged_ratio_without_writing(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let path = owned.path().join("preferences.json");
        let baseline = preferences_fixture(&path);
        let mut preferences = baseline.clone();
        preferences
            .set_sharing_settings(SharingSettings {
                ratio_limit: Some(RatioLimit::from_thousandths(NonZeroU64::new(1200).unwrap())),
                ..SharingSettings::default()
            })
            .unwrap();
        preferences.save(&path, Some(&baseline)).unwrap();
        let mut original = fs::read(&path).unwrap();
        // Preserve deliberate byte-level differences that a redundant Save would rewrite.
        original.extend(b" \n");
        fs::write(&path, &original).unwrap();
        let (view, ref mut cx) = offline_settings_window(&path, cx);
        click_settings("settings-sharing-tab", cx);
        enter_ratio(&view, "1.20", cx);
        save_settings(cx);
        assert_eq!(fs::read(&path).unwrap(), original);
        view.read_with(cx, |view, cx| {
            assert_eq!(
                view.sharing.ratio_input().read(cx).value().as_ref(),
                "1.200"
            );
            assert!(!view.preferences_dirty);
            assert!(!view.sharing.changed(view.saved_sharing_settings(), cx));
        });

        let mut external = preferences.clone();
        external.add_internet_archive_item("external-edit").unwrap();
        external.save(&path, Some(&preferences)).unwrap();
        let external_bytes = fs::read(&path).unwrap();
        enter_ratio(&view, "1.30", cx);
        save_settings(cx);
        let io_error = view.read_with(cx, |view, _| view.preference_io_error.clone().unwrap());
        enter_ratio(&view, "1.20", cx);
        save_settings(cx);
        assert_eq!(fs::read(&path).unwrap(), external_bytes);
        view.read_with(cx, |view, cx| {
            assert_eq!(
                view.sharing.ratio_input().read(cx).value().as_ref(),
                "1.200"
            );
            assert!(!view.sharing.changed(view.saved_sharing_settings(), cx));
            assert_eq!(view.preference_io_error.as_deref(), Some(io_error.as_str()));
        });
        close_settings_window(&view, cx);
    }

    #[gpui::test]
    fn settings_tabs_reverting_invalid_ratio_to_saved_value_clears_validation(
        cx: &mut TestAppContext,
    ) {
        let saved = NonZeroU64::new(1200).map(RatioLimit::from_thousandths);
        check_reverted_sharing_validation(saved, "1.200", cx);
    }

    #[gpui::test]
    fn settings_tabs_reverting_invalid_ratio_to_off_clears_validation(cx: &mut TestAppContext) {
        check_reverted_sharing_validation(None, "", cx);
    }

    fn check_reverted_sharing_validation(
        ratio_limit: Option<RatioLimit>,
        saved_text: &str,
        cx: &mut TestAppContext,
    ) {
        let owned = tempfile::tempdir().unwrap();
        let path = owned.path().join("preferences.json");
        let baseline = preferences_fixture(&path);
        let mut preferences = baseline.clone();
        preferences
            .set_sharing_settings(SharingSettings {
                ratio_limit,
                ..SharingSettings::default()
            })
            .unwrap();
        preferences.save(&path, Some(&baseline)).unwrap();
        let (view, ref mut cx) = offline_settings_window(&path, cx);
        click_settings("settings-sharing-tab", cx);

        let mut external = preferences.clone();
        external.add_internet_archive_item("external-edit").unwrap();
        external.save(&path, Some(&preferences)).unwrap();
        let external_bytes = fs::read(&path).unwrap();
        enter_ratio(&view, "1.30", cx);
        save_settings(cx);
        let io_error = view.read_with(cx, |view, _| {
            assert!(!view.preferences_dirty);
            view.preference_io_error.clone().unwrap()
        });
        assert!(io_error.contains("changed since they were loaded"));

        enter_ratio(&view, "1.2345", cx);
        assert!(cx.debug_bounds("preference-validation-error").is_none());
        save_settings(cx);
        assert!(cx.debug_bounds("preference-validation-error").is_some());

        if saved_text.is_empty() {
            cx.simulate_keystrokes("backspace backspace backspace backspace backspace backspace");
            settings_frame(cx);
        } else {
            enter_ratio(&view, saved_text, cx);
        }
        let visible_on_sharing = cx.debug_bounds("preference-validation-error").is_some();
        click_settings("settings-storage-tab", cx);
        let visible_on_storage = cx.debug_bounds("preference-validation-error").is_some();
        assert!(cx.debug_bounds("preference-io-error").is_some());
        let validation_error = view.read_with(cx, |view, cx| {
            assert!(!view.preferences_dirty);
            assert!(!view.sharing.changed(view.saved_sharing_settings(), cx));
            assert_eq!(
                view.sharing.ratio_input().read(cx).value().as_ref(),
                saved_text
            );
            assert_eq!(view.preference_io_error.as_deref(), Some(io_error.as_str()));
            view.preference_validation_error.clone()
        });
        assert_eq!(fs::read(&path).unwrap(), external_bytes);
        close_settings_window(&view, cx);
        assert_eq!(
            validation_error, None,
            "restoring the saved ratio {saved_text:?} must clear its validation"
        );
        assert!(!visible_on_sharing && !visible_on_storage);
    }

    #[gpui::test]
    fn settings_tabs_read_failure_retry_is_shared(cx: &mut TestAppContext) {
        let owned = tempfile::tempdir().unwrap();
        let path = owned.path().join("preferences.json");
        fs::write(&path, b"{invalid preferences").unwrap();
        let (view, ref mut cx) = offline_settings_window(&path, cx);
        click_settings("settings-storage-tab", cx);
        assert!(cx.debug_bounds("preference-io-error").is_some());
        view.read_with(cx, |view, _| {
            assert!(!view.preferences_ready());
            assert!(view.preferences_read_failed);
        });
        click_settings("save-sources", cx);
        assert_eq!(fs::read(&path).unwrap(), b"{invalid preferences");
        fs::rename(&path, owned.path().join("malformed.json")).unwrap();
        let expected = preferences_fixture(&path);

        click_settings("reload-sources", cx);
        cx.run_until_parked();
        settings_frame(cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.settings_tab, SettingsTab::Storage);
            assert!(view.preferences_ready());
            assert_eq!(view.saved_preferences.as_ref(), Some(&expected));
            assert!(view.preference_io_error.is_none());
        });
        assert!(cx.debug_bounds("preference-io-error").is_none());
        close_settings_window(&view, cx);
    }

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
                            view.idle_footer().1.to_owned(),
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
