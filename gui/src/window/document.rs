use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use gpui_kit::component::button::Button;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::FetcherWindow;

const RECENT_DAT_LIMIT: usize = 6;

impl FetcherWindow {
    pub(super) fn render_document_input(&self, cx: &Context<Self>) -> impl IntoElement {
        let path = self.document.read(cx).value();
        let tooltip = self
            .recent_dat_choice
            .as_ref()
            .filter(|(_, value)| value == &path)
            .map_or(path, |(native, _)| path_text(native).into());
        let owner = cx.weak_entity();
        div()
            .id("plan-document-input")
            .min_w_0()
            .flex_1()
            .when(!tooltip.is_empty(), |field| {
                field.tooltip(full_text_tooltip(tooltip))
            })
            .child(
                Input::new(&self.document)
                    .font_family(cx.theme().mono_font_family.clone())
                    .aria_label("Catalog, collection request, or saved plan path")
                    .when(!self.recent_dats.is_empty(), |input| {
                        input.suffix(
                            Button::new("recent-dats")
                                .label("Recent catalogs and requests")
                                .small()
                                .disabled(self.busy())
                                .dropdown_menu(move |menu, _, cx| {
                                    let Some(view) = owner.upgrade() else {
                                        return menu;
                                    };
                                    view.read(cx).recent_dats.iter().fold(menu, |menu, path| {
                                        let label = middle_elide_path(&path_text(path));
                                        let path = path.clone();
                                        let owner = owner.clone();
                                        menu.item(PopupMenuItem::new(label).on_click(
                                            move |_, window, cx| {
                                                let _ = owner.update(cx, |view, cx| {
                                                    view.choose_recent_dat(&path, window, cx);
                                                });
                                            },
                                        ))
                                    })
                                }),
                        )
                    }),
            )
    }

    fn choose_recent_dat(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let value = self.document.update(cx, |input, cx| {
            input.set_value(path.to_string_lossy().into_owned(), window, cx);
            input.value()
        });
        self.recent_dat_choice = Some((path.to_owned(), value));
        self.error = None;
        cx.notify();
    }

    pub(super) fn document_input_path(&self, cx: &App) -> Option<PathBuf> {
        let value = self.document.read(cx).value();
        if let Some((path, _)) = self
            .recent_dat_choice
            .as_ref()
            .filter(|(_, chosen)| chosen == &value)
        {
            return Some(path.clone());
        }
        let value = value.trim();
        (!value.is_empty()).then(|| PathBuf::from(value))
    }
}

pub(super) fn full_text_tooltip(text: SharedString) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| Tooltip::new(text.clone()).max_w(px(540.)).build(window, cx)
}

pub(super) fn path_text(path: &Path) -> String {
    path.to_str()
        .map_or_else(|| format!("{path:?}"), str::to_owned)
}

pub(super) fn remember_recent_dat(paths: &mut VecDeque<PathBuf>, path: &Path) {
    paths.retain(|previous| previous != path);
    paths.push_front(path.to_owned());
    paths.truncate(RECENT_DAT_LIMIT);
}

pub(super) fn middle_elide_path(value: &str) -> String {
    const EDGE_CHARS: usize = 24;
    let Some((leading_end, _)) = value.char_indices().nth(EDGE_CHARS) else {
        return value.to_owned();
    };
    let Some((trailing_start, _)) = value.char_indices().nth_back(EDGE_CHARS - 1) else {
        return value.to_owned();
    };
    if trailing_start <= leading_end {
        return value.to_owned();
    }
    format!("{}…{}", &value[..leading_end], &value[trailing_start..])
}

#[cfg(test)]
mod tests {
    use super::{RECENT_DAT_LIMIT, middle_elide_path, remember_recent_dat};
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};

    #[test]
    fn recent_dats_keep_unique_paths_in_open_order() {
        let mut paths = VecDeque::new();
        for index in 0..=RECENT_DAT_LIMIT {
            remember_recent_dat(&mut paths, Path::new(&format!("{index}.dat")));
        }

        assert_eq!(paths.len(), RECENT_DAT_LIMIT);
        assert_eq!(paths.back(), Some(&PathBuf::from("1.dat")));
        remember_recent_dat(&mut paths, Path::new("2.dat"));
        assert_eq!(paths.front(), Some(&PathBuf::from("2.dat")));
        assert_eq!(
            paths
                .iter()
                .filter(|path| path.as_path() == Path::new("2.dat"))
                .count(),
            1
        );
    }

    #[test]
    fn long_path_preview_keeps_both_ends_of_unicode_path() {
        let full = format!("/資料/{}/保存/catalog.dat", "中".repeat(60));
        let preview = middle_elide_path(&full);

        assert!(preview.starts_with("/資料/"));
        assert!(preview.ends_with("/保存/catalog.dat"));
        assert!(preview.contains('…'));
        assert!(preview.chars().count() < full.chars().count());
        assert_eq!(middle_elide_path("/資料/catalog.dat"), "/資料/catalog.dat");
    }
}
