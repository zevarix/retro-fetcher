//! Shared control states, message meanings and lossless technical values.
use gpui_base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    h_flex,
    live_region::LiveRegion,
    notification::{Notification, NotificationDelivery, NotificationType},
    v_flex,
};
use gpui_kit::*;

/// Keep the visible check and the toggle exposed to assistive technology in sync.
pub(super) fn selected_filter(id: impl Into<ElementId>, selected: bool) -> Button {
    let button = Button::new(id).selected(selected).toggled(selected);
    if selected {
        button.primary().icon(IconName::Check)
    } else {
        button
    }
}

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
pub(super) fn wrapped(raw: &str) -> String {
    let mut value = String::with_capacity(raw.len());
    for (i, c) in raw.chars().enumerate() {
        if i > 0 && i % 24 == 0 {
            value.push('\u{200b}');
        }
        value.push(c);
    }
    value
}

/// Keep escaped native spellings readable without copying them as literal paths.
pub(super) fn technical_path(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    path: &std::path::Path,
    cx: &App,
) -> Div {
    if let Some(value) = path
        .to_str()
        .filter(|text| !text.chars().any(char::is_control))
    {
        return technical(id, label, value, cx);
    }
    let label = label.into();
    let escaped = format!("{path:?}");
    v_flex()
        .min_w_0()
        .text_xs()
        .child(format!("{label} · Escaped path, unavailable to copy"))
        .child(
            div()
                .id(id)
                .role(Role::Label)
                .aria_label(label)
                .aria_value(escaped.clone())
                .whitespace_normal()
                .font_family(cx.theme().mono_font_family.clone())
                .child(wrapped(&escaped)),
        )
}

pub(super) fn technical(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    raw: &str,
    cx: &App,
) -> Div {
    technical_field(id.into(), label.into(), raw, false, cx)
}

/// Side inspectors put the unabridged value below the label and copy button.
pub(super) fn compact_technical(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    raw: &str,
    cx: &App,
) -> Div {
    technical_field(id.into(), label.into(), raw, true, cx)
}

fn technical_field(id: ElementId, label: String, raw: &str, compact: bool, cx: &App) -> Div {
    let exact = raw.to_owned();
    let copy_label = format!("Copy {label}");
    let title = div().font_medium().child(label.clone());
    let value = div()
        .min_w_0()
        .whitespace_normal()
        .font_family(cx.theme().mono_font_family.clone())
        .id(ElementId::NamedChild(id.clone().into(), "value".into()))
        .role(Role::Label)
        .aria_label(label)
        .aria_value(exact.clone())
        .child(wrapped(raw));
    let copy = Button::new(id)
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
        });
    if compact {
        v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .text_xs()
            .child(h_flex().gap_1().justify_between().child(title).child(copy))
            .child(value.w_full())
    } else {
        h_flex()
            .w_full()
            .items_start()
            .min_w_0()
            .gap_2()
            .text_xs()
            .child(title.w(px(168.)).flex_shrink_0())
            .child(value.flex_1())
            .child(copy)
    }
}
