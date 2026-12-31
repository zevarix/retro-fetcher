//! Shared control states, message meanings and lossless technical values.
use gpui_base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    h_flex,
    live_region::LiveRegion,
    notification::{Notification, NotificationDelivery, NotificationType},
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// Format unsigned quantities for display. Keep identifiers and copy targets verbatim.
pub(super) fn grouped(value: impl ToString) -> String {
    let mut digits = value.to_string();
    if digits.len() <= 3 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return digits;
    }
    let mut end = digits.len();
    while end > 3 {
        end -= 3;
        digits.insert(end, ',');
    }
    digits
}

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

fn copyable_path(path: &std::path::Path) -> Option<&str> {
    path.to_str()
        .filter(|text| !text.chars().any(char::is_control))
}

/// Keep escaped native spellings readable without copying them as literal paths.
pub(super) fn technical_path(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    path: &std::path::Path,
    cx: &App,
) -> Div {
    if let Some(value) = copyable_path(path) {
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
pub(crate) fn compact_technical(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    raw: &str,
    cx: &App,
) -> Div {
    technical_field(id.into(), label.into(), raw, true, cx)
}

fn technical_field(id: ElementId, label: String, raw: &str, compact: bool, cx: &App) -> Div {
    let exact = raw.to_owned();
    let copy = technical_copy(id.clone(), &label, exact.clone());
    let title = div().font_medium().child(label.clone());
    let value = div()
        .min_w_0()
        .whitespace_normal()
        .font_family(cx.theme().mono_font_family.clone())
        .id(ElementId::NamedChild(id.into(), "value".into()))
        .role(Role::Label)
        .aria_label(label)
        .aria_value(exact)
        .child(wrapped(raw));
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

fn technical_copy(id: ElementId, label: &str, exact: String) -> Button {
    let copy_label = format!("Copy {label}");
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
        })
}

/// Keep the action and surrounding rows still while the verifier changes files.
/// Only the value scrolls. A different path starts at the top, with no stale hover.
pub(super) fn current_file(path: &std::path::Path, cx: &App) -> Div {
    let raw = copyable_path(path);
    let label = "Current file";
    let value = match raw {
        Some(text) => text.to_owned(),
        None => format!("Escaped path, unavailable to copy · {path:?}"),
    };
    let display = wrapped(&value);
    let accessible = SharedString::from(value);
    let text = div()
        .id("handoff-current-file-value")
        .debug_selector(|| "handoff-current-file-value".into())
        .role(Role::Label)
        // macOS exposes a static text label as its value. Keep the exact path
        // in both fields so the display-only line breaks never reach readers.
        .aria_label(accessible.clone())
        .aria_description(label)
        .aria_value(accessible)
        .font_family(cx.theme().mono_font_family.clone())
        .line_height(rems(1.))
        .whitespace_normal()
        .child(display);
    h_flex()
        .debug_selector(|| "handoff-current-file".into())
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .items_start()
        .gap_2()
        .text_xs()
        .child(div().flex_shrink_0().font_medium().child(label))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h(rems(4.))
                .pr_2()
                .child(text)
                .overflow_y_scrollbar()
                .id(ElementId::Path(path.into())),
        )
        .when_some(raw, |row, exact| {
            row.child(
                technical_copy("handoff-copy-current-file".into(), label, exact.to_owned())
                    .debug_selector(|| "handoff-copy-current-file".into()),
            )
        })
}
