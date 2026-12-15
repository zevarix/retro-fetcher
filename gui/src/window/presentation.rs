//! Shared message meanings and lossless technical values.
use gpui_base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _,
    alert::Alert,
    button::Button,
    h_flex,
    live_region::LiveRegion,
    notification::{Notification, NotificationDelivery, NotificationType},
};
use gpui_kit::*;

#[derive(Clone, Copy)]
pub(super) enum Tone {
    Info,
    Success,
    Warning,
    Error,
    Stopped,
}

impl Tone {
    pub(super) fn notice(
        self,
        cx: &App,
        id: impl Into<ElementId>,
        body: impl Into<String>,
    ) -> Alert {
        let body = body.into();
        match self {
            Self::Info => Alert::info(id, body),
            Self::Success => Alert::success(id, body),
            Self::Warning => Alert::warning(id, format!("Needs review · {body}")),
            Self::Error => Alert::error(id, format!("Error · {body}")),
            Self::Stopped => Alert::info(id, format!("Stopped · {body}")),
        }
        .small()
        .text_color(cx.theme().foreground)
    }

    pub(super) fn footer(self, status: String, cx: &App) -> Div {
        let (label, icon, tint) = match self {
            Self::Info => ("Info", IconName::Info, cx.theme().info),
            Self::Success => ("Success", IconName::CircleCheck, cx.theme().success),
            Self::Warning => ("Needs review", IconName::TriangleAlert, cx.theme().warning),
            Self::Error => ("Error", IconName::CircleX, cx.theme().danger),
            Self::Stopped => ("Stopped", IconName::Info, cx.theme().muted_foreground),
        };
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .text_sm()
            .child(Icon::new(icon).small().text_color(tint))
            .child(div().font_semibold().child(label))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(LiveRegion::new("workflow-status", status)),
            )
    }
}

/// Wrap by Unicode scalar boundaries. Only the display string gets break points.
fn wrapped(raw: &str) -> String {
    let mut value = String::with_capacity(raw.len());
    for (i, c) in raw.chars().enumerate() {
        if i > 0 && i % 24 == 0 {
            value.push('\u{200b}');
        }
        value.push(c);
    }
    value
}

pub(super) fn technical(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    raw: &str,
    cx: &App,
) -> Div {
    let id = id.into();
    let label = label.into();
    let exact = raw.to_owned();
    let copy_label = format!("Copy {label}");
    h_flex()
        .w_full()
        .items_start()
        .min_w_0()
        .gap_2()
        .text_xs()
        .child(
            div()
                .w(px(168.))
                .flex_shrink_0()
                .font_medium()
                .child(label.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .font_family(cx.theme().mono_font_family.clone())
                .id(ElementId::NamedChild(id.clone().into(), "value".into()))
                .role(Role::Label)
                .aria_label(label)
                .aria_value(exact.clone())
                .child(wrapped(raw)),
        )
        .child(
            Button::new(id)
                .small()
                .label("Copy")
                .accessibility_label(copy_label.clone())
                .tooltip(copy_label)
                .on_click(move |_, window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(exact.clone()));
                    let copied = cx.read_from_clipboard().and_then(|item| item.text());
                    let (tone, body) = if copied.as_deref() == Some(exact.as_str()) {
                        (NotificationType::Success, "Copied full value")
                    } else {
                        (
                            NotificationType::Error,
                            "Copy could not be confirmed. Try again.",
                        )
                    };
                    window.push_notification(
                        Notification::new()
                            .id1::<Tone>("technical-copy")
                            .with_type(tone)
                            .content(move |_, _, _| {
                                LiveRegion::new("copy-status", body)
                                    .text_sm()
                                    .into_any_element()
                            })
                            .delivery(NotificationDelivery::InApp)
                            .placement(Anchor::TopCenter),
                        cx,
                    );
                }),
        )
}
