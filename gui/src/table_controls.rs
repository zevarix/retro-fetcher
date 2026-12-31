//! Shared table controls. Presentation order never becomes an operation identity.

use std::cmp::Ordering;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TableSort {
    pub(crate) column: usize,
    pub(crate) descending: bool,
}

impl TableSort {
    pub(crate) fn next(current: Option<Self>, column: usize) -> Option<Self> {
        match current.filter(|sort| sort.column == column) {
            None => Some(Self {
                column,
                descending: false,
            }),
            Some(Self {
                descending: false, ..
            }) => Some(Self {
                column,
                descending: true,
            }),
            Some(_) => None,
        }
    }

    pub(crate) fn order(self, order: Ordering) -> Ordering {
        if self.descending {
            order.reverse()
        } else {
            order
        }
    }
}

/// The whole heading is a native, keyboard-focusable button. The label states
/// both the current direction and the next action, including the reset to plan order.
pub(crate) fn sort_header(
    id: impl Into<ElementId>,
    name: SharedString,
    column: usize,
    sort: Option<TableSort>,
) -> Button {
    make_sort_header(id, name, column, sort, true)
}

/// In dense Activity tables a tooltip would cover the filters or live rows.
pub(crate) fn inline_sort_header(
    id: impl Into<ElementId>,
    name: SharedString,
    column: usize,
    sort: Option<TableSort>,
) -> Button {
    make_sort_header(id, name, column, sort, false)
}

fn make_sort_header(
    id: impl Into<ElementId>,
    name: SharedString,
    column: usize,
    sort: Option<TableSort>,
    show_tooltip: bool,
) -> Button {
    let active = sort.filter(|sort| sort.column == column);
    let (symbol, current, next) = match active {
        None => ("↕", "original order", "sort ascending"),
        Some(TableSort {
            descending: false, ..
        }) => ("↑", "ascending", "sort descending"),
        Some(_) => ("↓", "descending", "restore original order"),
    };
    Button::new(id)
        .ghost()
        .small()
        .compact()
        .w_full()
        .justify_start()
        .label(format!("{name} {symbol}"))
        .accessibility_label(format!("{name}, {current}. Activate to {next}"))
        .when(show_tooltip, |button| {
            button.tooltip(format!("{name}: {current}; {next}"))
        })
}

type MenuBuilder = Box<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// The stock dropdown attaches activation to a parent, leaving its Button
/// without an accessibility Press action. Keep the same PopupMenu navigation,
/// while giving the actual filter button a controlled activation path.
#[derive(IntoElement)]
pub(crate) struct AccessibleMenu {
    id: &'static str,
    button: Button,
    build: MenuBuilder,
}

impl AccessibleMenu {
    pub(crate) fn new(
        id: &'static str,
        button: Button,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        Self {
            id,
            button,
            build: Box::new(build),
        }
    }
}

struct MenuState {
    open: bool,
    menu: Option<Entity<PopupMenu>>,
    focus: FocusHandle,
}

impl RenderOnce for AccessibleMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |_, cx| MenuState {
            open: false,
            menu: None,
            focus: cx.focus_handle(),
        });
        let parent = window.current_view();
        let open = state.read(cx).open;
        if open && state.read(cx).menu.is_none() {
            let menu = PopupMenu::build(window, cx, self.build);

            let weak = state.downgrade();
            window
                .subscribe(&menu, cx, move |_, _: &DismissEvent, _, cx| {
                    _ = weak.update(cx, |state, _| {
                        state.open = false;
                        state.menu = None;
                    });
                    cx.notify(parent);
                })
                .detach();
            let menu_focus = menu.focus_handle(cx);
            state.update(cx, |state, _| state.menu = Some(menu));
            let weak = state.downgrade();
            window.defer(cx, move |window, cx| {
                if let Some(state) = weak.upgrade()
                    && state.read(cx).open
                {
                    menu_focus.focus(window, cx);
                }
            });
        }
        let menu = state.read(cx).menu.clone();
        let changed = state.downgrade();
        Popover::new(SharedString::from(format!("{}-popover", self.id)))
            .appearance(false)
            .overlay_closable(false)
            .open(open)
            .when_some(menu.as_ref(), |popover, menu| {
                popover.track_focus(&menu.focus_handle(cx))
            })
            .trigger(menu_trigger(self.button, &state, parent, cx))
            .on_open_change(move |open, _, cx| {
                _ = changed.update(cx, |state, _| {
                    state.open = *open;
                    if !open {
                        state.menu = None;
                    }
                });
                cx.notify(parent);
            })
            .content(move |_, _, _| {
                menu.clone()
                    .map(IntoElement::into_any_element)
                    .unwrap_or_else(|| div().into_any_element())
            })
    }
}

// Kit's Button already owns a stable native element ID and delegates its
// interactivity, but does not expose GPUI's stateful action builder. This
// adapter attaches callbacks to that existing element without adding a node.
struct StatefulMenuTrigger(Button);

impl InteractiveElement for StatefulMenuTrigger {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.0.interactivity()
    }
}

impl StatefulInteractiveElement for StatefulMenuTrigger {}

fn menu_trigger(button: Button, state: &Entity<MenuState>, parent: EntityId, cx: &App) -> Button {
    let open = state.read(cx).open;
    let focus = state.read(cx).focus.clone();
    let activate = state.downgrade();
    let activation_focus = focus.clone();
    let expand = state.downgrade();
    let collapse = state.downgrade();
    let button = button
        .dropdown_caret(true)
        .aria_expanded(open)
        .track_focus(&focus)
        .on_click(move |event, window, cx| {
            // Mouse-down already opens the surrounding popover.
            // Keyboard/native Press directly activates this button.
            if event.is_keyboard() {
                activation_focus.focus(window, cx);
                _ = activate.update(cx, |state, _| {
                    state.open = !state.open;
                    if !state.open {
                        state.menu = None;
                    }
                });
                cx.notify(parent);
            }
        });
    StatefulMenuTrigger(button)
        .on_a11y_action(AccessibleAction::Expand, move |_, window, cx| {
            request_menu_expansion(&expand, parent, true, window, cx);
        })
        .on_a11y_action(AccessibleAction::Collapse, move |_, window, cx| {
            request_menu_expansion(&collapse, parent, false, window, cx);
        })
        .0
}

/// Accessibility requests describe the desired state; repeated requests must not
/// toggle the menu or move focus away from the current menu item.
fn request_menu_expansion(
    state: &WeakEntity<MenuState>,
    parent: EntityId,
    open: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(state) = state.upgrade() else {
        return;
    };
    if state.read(cx).open == open {
        return;
    }
    if open {
        // The controlled Popover captures this as the return target. Its existing
        // close lifecycle restores focus only while focus remains in the menu.
        state.read(cx).focus.clone().focus(window, cx);
    }
    state.update(cx, |state, _| {
        state.open = open;
        if !open {
            state.menu = None;
        }
    });
    cx.notify(parent);
}

#[cfg(test)]
mod tests;
