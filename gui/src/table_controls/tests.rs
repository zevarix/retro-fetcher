use super::{MenuState, menu_trigger};
use gpui::{
    AccessibleAction, AppContext as _, Element as _, IntoElement as _, RenderOnce as _, Role,
    TestAppContext, accesskit,
};
use gpui_kit::component::button::Button;

#[gpui::test]
fn rendered_filter_trigger_handles_its_expand_collapse_actions(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let cx = cx.add_empty_window();
    cx.update(|window, cx| {
        let parent = cx.new(|_| ());
        for open in [false, true] {
            let state = cx.new(|cx| MenuState {
                open,
                menu: None,
                focus: cx.focus_handle(),
            });
            let mut node = accesskit::Node::new(Role::Button);
            menu_trigger(
                Button::new("activity-state-filter")
                    .label("All states")
                    .accessibility_label("Filter Activity by state: All states"),
                &state,
                parent.entity_id(),
                cx,
            )
            .render(window, cx)
            .into_element()
            .write_a11y_info(&mut node);

            assert_eq!(node.label(), Some("Filter Activity by state: All states"));
            assert_eq!(node.is_expanded(), Some(open));
            assert!(node.supports_action(AccessibleAction::Click));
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
