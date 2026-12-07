//! Busy indicators use the normal GPUI timer scheduler instead of requesting
//! every display frame. Unbounded repeating animations can starve macOS main
//! queue progress/completion delivery even while the window keeps drawing (#187).
use gpui_base::{
    LayoutDirection, LogicalStyledExt as _, Progress as BaseProgress, ProgressIndicator,
    ProgressTrack,
};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::time::Duration;

fn animation(duration: Duration) -> Animation {
    Animation::new(duration).repeat().with_max_fps(30.0)
}

pub(crate) fn spinner(id: impl Into<ElementId>, color: Option<Hsla>) -> impl IntoElement {
    div().id(id).child(
        Icon::new(IconName::Loader)
            .small()
            .when_some(color, |icon, color| icon.text_color(color))
            .with_animation(
                "busy-rotation",
                animation(Duration::from_millis(800)).with_easing(ease_in_out),
                |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
            ),
    )
}

/// A known value uses the ordinary determinate component. Unknown work retains
/// indeterminate accessibility semantics and the same theme/size, with paced motion.
pub(crate) fn progress(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    value: Option<f32>,
    height: Pixels,
    color: Option<Hsla>,
    cx: &App,
) -> AnyElement {
    let id = id.into();
    let label = label.into();
    if let Some(value) = value {
        return Progress::new(id)
            .with_size(height)
            .accessibility_label(label)
            .when_some(color, |bar, color| bar.color(color))
            .value(value)
            .into_any_element();
    }
    let background = color
        .map(Background::from)
        .unwrap_or(cx.theme().tokens.progress_bar.into());
    let radius = if cx.theme().radius.is_zero() {
        px(0.)
    } else {
        height / 2.
    };
    let rtl = LayoutDirection::global(cx).is_rtl();
    let indicator = ProgressIndicator::new()
        .absolute()
        .top_0()
        .inset_s(px(0.), cx)
        .h_full()
        .bg(background)
        .rounded(radius);
    let indicator = if cx.reduce_motion() {
        indicator
            .left(relative(0.325))
            .right(relative(0.325))
            .into_any_element()
    } else {
        indicator
            .with_animation(
                "busy-progress",
                animation(Duration::from_secs(1)),
                move |bar, delta| {
                    let start = relative(ease_in_out(((delta - 0.5) / 0.5).clamp(0., 1.)));
                    let end = relative(ease_in_out(1.0 - delta));
                    if rtl {
                        bar.when(delta > 0.5, |bar| bar.right(start)).left(end)
                    } else {
                        bar.when(delta > 0.5, |bar| bar.left(start)).right(end)
                    }
                },
            )
            .into_any_element()
    };
    BaseProgress::new(id)
        .value(0.)
        .indeterminate(true)
        .accessibility_label(label)
        .w_full()
        .relative()
        .h(height)
        .rounded(radius)
        .child(
            ProgressTrack::new()
                .absolute()
                .size_full()
                .bg(background.opacity(0.2))
                .rounded(radius),
        )
        .child(indicator)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::animation;
    use gpui_kit::{
        AnimationExt as _, Context, IntoElement, Render, Styled as _, TestAppContext, Window, div,
        px, size,
    };
    use std::{cell::Cell, rc::Rc, time::Duration};

    struct AnimationHost {
        renders: Rc<Cell<usize>>,
    }
    impl Render for AnimationHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let renders = Rc::clone(&self.renders);
            div().size_full().with_animation(
                "production-busy-animation",
                animation(Duration::from_secs(1)),
                move |element, _| {
                    renders.set(renders.get() + 1);
                    element
                },
            )
        }
    }

    #[gpui::test]
    fn busy_animation_uses_timer_frames_and_keeps_animating(cx: &mut TestAppContext) {
        let renders = Rc::new(Cell::new(0));
        let window = cx.open_window(size(px(100.), px(100.)), {
            let renders = Rc::clone(&renders);
            move |_, _| AnimationHost { renders }
        });
        cx.run_until_parked();
        assert_eq!(renders.get(), 1);
        assert_eq!(
            window
                .update(cx, |_, window, cx| window.simulate_next_frame(cx))
                .unwrap(),
            0,
            "busy animation must leave the display-frame loop idle between timer ticks",
        );
        for _ in 0..2 {
            let before = renders.get();
            cx.executor().advance_clock(Duration::from_millis(50));
            cx.run_until_parked();
            assert!(
                renders.get() > before,
                "the paced indicator must still animate"
            );
            assert_eq!(
                window
                    .update(cx, |_, window, cx| window.simulate_next_frame(cx))
                    .unwrap(),
                0,
            );
        }
    }

    #[gpui::test]
    fn reduced_motion_busy_animation_is_static_without_scheduled_frames(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let renders = Rc::new(Cell::new(0));
        let window = cx.open_window(size(px(100.), px(100.)), {
            let renders = Rc::clone(&renders);
            move |_, _| AnimationHost { renders }
        });
        cx.run_until_parked();
        assert_eq!(renders.get(), 1);
        assert_eq!(
            window
                .update(cx, |_, window, cx| window.simulate_next_frame(cx))
                .unwrap(),
            0,
        );
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(renders.get(), 1);
    }
}
