use gpui_base::StyledExt;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::FetcherWindow;
use super::plan_overview::plan_card;
use super::presentation::selected_filter;
use crate::activity::RunLog;
use crate::review::display_text;

pub(super) fn render(
    log: &RunLog,
    filter: Option<&'static str>,
    cx: &mut Context<FetcherWindow>,
) -> impl IntoElement {
    let mut entries = log
        .outcomes
        .iter()
        .filter(|group| filter.is_none_or(|label| label == group.label))
        .flat_map(|group| group.entries.iter().map(|entry| (group.label, entry)))
        .collect::<Vec<_>>();
    entries.sort_unstable_by_key(|(_, entry)| (entry.elapsed, entry.row));
    let total = filter
        .and_then(|label| log.outcomes.iter().find(|group| group.label == label))
        .map_or(log.total, |group| group.count);
    let count = entries.len();
    v_flex()
        .gap_2()
        .p_3()
        .flex_shrink_0()
        .bg(plan_card(cx))
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
        .child(
            div()
                .font_semibold()
                .child(Text::new("activity-results-title".into(), log.title.into())),
        )
        .child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(filter_button(None, filter, log.total, cx))
                .children(
                    log.outcomes
                        .iter()
                        .map(|group| filter_button(Some(group.label), filter, group.count, cx)),
                ),
        )
        .child(div().text_xs().text_color(cx.theme().muted_foreground)
            .child("Times are elapsed from start. Discovery results share the search completion time."))
        .when(count < total, |card| {
            card.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(Text::new(
                        "activity-results-count".into(),
                        format!(
                            "Showing {count} of {total} rows. The filters show the full counts."
                        )
                        .into(),
                    )),
            )
        })
        .children(entries.into_iter().map(|(outcome, entry)| {
            let elapsed = if entry.elapsed.is_zero() {
                "time unavailable".to_owned()
            } else if entry.elapsed.as_secs() == 0 {
                format!("{} ms", entry.elapsed.as_millis())
            } else {
                let seconds = entry.elapsed.as_secs();
                format!("{}m {:02}s", seconds / 60, seconds % 60)
            };
            let name = display_text(&entry.name);
            let source = entry.source.as_deref().map(display_text);
            v_flex()
                .id(("activity-result", entry.row))
                .role(Role::Group)
                .aria_label(format!("Row {} · {name} · {outcome}", entry.row))
                .gap_1()
                .border_t_1()
                .border_color(cx.theme().border)
                .pt_2()
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(div().font_medium().child(name))
                        .child(div().child(outcome))
                        .child(div().text_color(cx.theme().muted_foreground).child(format!(
                            "Row {} · {elapsed}",
                            entry.row
                        ))),
                )
                .children(
                    source
                        .into_iter()
                        .chain(entry.detail.clone())
                        .map(|detail| {
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .whitespace_normal()
                                .child(super::presentation::wrapped(&detail))
                        }),
                )
        }))
}

fn filter_button(
    label: Option<&'static str>,
    selected: Option<&'static str>,
    count: usize,
    cx: &mut Context<FetcherWindow>,
) -> Button {
    let title = label.unwrap_or("All outcomes");
    selected_filter(
        SharedString::from(format!("activity-outcome-{title}")),
        label == selected,
    )
    .small()
    .label(format!("{title} {count}"))
    .on_click(cx.listener(move |this, _, _, cx| {
        this.set_activity_filter(label);
        cx.notify();
    }))
}
