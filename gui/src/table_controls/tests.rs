use super::{AccessibleMenu, MenuState, menu_trigger, request_menu_expansion};
use gpui::{
    AccessibleAction, AppContext as _, Context, Element as _, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, RenderOnce as _, Role,
    Styled as _, TestAppContext, VisualTestContext, Window, accesskit, div,
};
use gpui_kit::component::button::Button;

/// GPUI's headless platform does not expose native accessibility dispatch.
/// Inspect the actual trigger's registered interactivity through the same public
/// element projection that registers those actions during rendering.
#[gpui::test]
fn filter_trigger_registers_its_advertised_expand_collapse_actions(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let parent = cx.new(|_| ());
        for open in [false, true] {
            let state = cx.new(|cx| MenuState {
                open,
                menu: None,
                focus: cx.focus_handle(),
            });
            let mut trigger = menu_trigger(
                Button::new("activity-state-filter"),
                &state,
                parent.entity_id(),
                cx,
            );
            let mut projection = div();
            *projection.interactivity() = std::mem::take(trigger.interactivity());
            let mut node = accesskit::Node::new(Role::Button);
            projection.write_a11y_info(&mut node);

            assert!(
                node.supports_action(AccessibleAction::Expand),
                "a filter advertising expanded state must handle Expand",
            );
            assert!(
                node.supports_action(AccessibleAction::Collapse),
                "a filter advertising expanded state must handle Collapse",
            );
        }
    });
}

#[gpui::test]
fn accessibility_requests_preserve_menu_and_focus_when_already_in_requested_state(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let cx = cx.add_empty_window();
    cx.update(|window, cx| {
        let parent = cx.new(|_| ());
        let state = cx.new(|cx| MenuState {
            open: false,
            menu: None,
            focus: cx.focus_handle(),
        });
        let weak = state.downgrade();
        let elsewhere = cx.focus_handle();
        elsewhere.focus(window, cx);

        request_menu_expansion(&weak, parent.entity_id(), false, window, cx);
        assert!(
            elsewhere.is_focused(window),
            "repeated Collapse must not steal focus"
        );

        request_menu_expansion(&weak, parent.entity_id(), true, window, cx);
        assert!(state.read(cx).open);
        assert!(state.read(cx).focus.is_focused(window));

        let menu = gpui_kit::component::menu::PopupMenu::build(window, cx, |menu, _, _| menu);
        let menu_focus = menu.focus_handle(cx);
        state.update(cx, |state, _| state.menu = Some(menu.clone()));
        menu_focus.focus(window, cx);

        request_menu_expansion(&weak, parent.entity_id(), true, window, cx);
        assert!(state.read(cx).open);
        assert_eq!(
            state.read(cx).menu.as_ref().map(Entity::entity_id),
            Some(menu.entity_id())
        );
        assert!(
            menu_focus.is_focused(window),
            "repeated Expand must keep the menu's focus"
        );

        request_menu_expansion(&weak, parent.entity_id(), false, window, cx);
        assert!(!state.read(cx).open);
        assert!(state.read(cx).menu.is_none());

        elsewhere.focus(window, cx);
        request_menu_expansion(&weak, parent.entity_id(), false, window, cx);
        assert!(elsewhere.is_focused(window));
    });
}

struct MenuHost {
    selected: &'static str,
    selections: usize,
    menu_state: Option<Entity<MenuState>>,
}

impl Render for MenuHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.entity().downgrade();
        let menu = AccessibleMenu::new(
            "activity-state-menu",
            Button::new("activity-state-filter")
                .debug_selector(|| "activity-state-trigger".into())
                .label(self.selected)
                .accessibility_label(format!("Filter Activity by state: {}", self.selected)),
            move |menu, _, _| {
                ["Failed", "All states"]
                    .into_iter()
                    .fold(menu, |menu, label| {
                        let owner = owner.clone();
                        menu.item(
                            gpui_kit::component::menu::PopupMenuItem::element(move |_, _| {
                                div()
                                    .debug_selector(move || format!("state-item-{label}"))
                                    .child(label)
                            })
                            .accessibility_label(label)
                            .on_click(move |_, _, cx| {
                                _ = owner.update(cx, |host, cx| {
                                    host.selected = label;
                                    host.selections += 1;
                                    cx.notify();
                                });
                            }),
                        )
                    })
            },
        )
        .render(window, cx)
        .into_any_element();
        // Read the state just created by the real RenderOnce implementation in
        // this element namespace. Never substitute a test-owned menu state.
        self.menu_state = Some(window.use_keyed_state("activity-state-menu", cx, |_, _| {
            panic!("AccessibleMenu must have created its actual keyed state")
        }));
        div()
            .size_full()
            .child(menu)
            .child(Button::new("other-control").label("Other control"))
    }
}

fn draw_menu(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn live_menu_state(host: &Entity<MenuHost>, cx: &mut VisualTestContext) -> Entity<MenuState> {
    host.read_with(cx, |host, _| {
        host.menu_state.clone().expect("the real menu was rendered")
    })
}

#[gpui::test]
fn rendered_menu_preserves_pointer_selection_and_current_filter(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (host, cx) = cx.add_window_view(|_, _| MenuHost {
        selected: "All states",
        selections: 0,
        menu_state: None,
    });
    draw_menu(cx);
    let state = live_menu_state(&host, cx);
    assert!(!state.read_with(cx, |state, _| state.open));

    let trigger = cx
        .debug_bounds("activity-state-trigger")
        .expect("the actual trigger is rendered");
    cx.simulate_click(trigger.center(), Default::default());
    draw_menu(cx);
    assert!(state.read_with(cx, |state, _| state.open));
    let failed = cx
        .debug_bounds("state-item-Failed")
        .expect("the actual menu item is rendered");
    cx.simulate_click(failed.center(), Default::default());
    draw_menu(cx);
    assert_eq!(
        host.read_with(cx, |host, _| (host.selected, host.selections)),
        ("Failed", 1)
    );
    assert!(!state.read_with(cx, |state, _| state.open));
    assert!(cx.debug_bounds("state-item-Failed").is_none());
}

#[gpui::test]
fn rendered_menu_preserves_keyboard_dismissal_selection_and_return_focus(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (host, cx) = cx.add_window_view(|_, _| MenuHost {
        selected: "All states",
        selections: 0,
        menu_state: None,
    });
    draw_menu(cx);
    let state = live_menu_state(&host, cx);
    cx.update(|window, cx| window.focus_next(cx));
    draw_menu(cx);
    cx.update(|window, cx| assert!(state.read(cx).focus.is_focused(window)));

    cx.simulate_keystrokes("space");
    draw_menu(cx);
    assert!(state.read_with(cx, |state, _| state.open));
    assert!(cx.debug_bounds("state-item-Failed").is_some());
    cx.simulate_keystrokes("escape");
    draw_menu(cx);
    assert!(!state.read_with(cx, |state, _| state.open));
    cx.update(|window, cx| assert!(state.read(cx).focus.is_focused(window)));
    assert_eq!(host.read_with(cx, |host, _| host.selections), 0);

    cx.simulate_keystrokes("space down enter");
    draw_menu(cx);
    assert_eq!(
        host.read_with(cx, |host, _| (host.selected, host.selections)),
        ("Failed", 1)
    );
    assert!(!state.read_with(cx, |state, _| state.open));
    cx.update(|window, cx| assert!(state.read(cx).focus.is_focused(window)));
}
