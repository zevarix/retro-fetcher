use super::{MenuState, menu_trigger};
use gpui::{
    AccessibleAction, AppContext as _, Element as _, InteractiveElement as _, Role, TestAppContext,
    accesskit, div,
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

            assert_eq!(node.is_expanded(), Some(open));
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
