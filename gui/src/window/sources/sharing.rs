use std::num::{NonZeroU32, NonZeroU64};

use gpui_base::StyledExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use retro_fetcher::application::RatioLimit;
use retro_fetcher::sources::SharingSettings;

use super::{FetcherWindow, PreferenceField};

const BYTES_PER_KIB: u32 = 1_024;
const MAX_UPLOAD_KIB_PER_SECOND: u32 = u32::MAX / BYTES_PER_KIB;

pub(in crate::window) struct SharingInputs {
    rate: Entity<InputState>,
    ratio: Entity<InputState>,
    _subscriptions: [Subscription; 4],
}

impl SharingInputs {
    pub(in crate::window) fn new(window: &mut Window, cx: &mut Context<FetcherWindow>) -> Self {
        let rate = cx.new(|cx| InputState::new(window, cx).placeholder("No rate limit"));
        let ratio = cx.new(|cx| InputState::new(window, cx).placeholder("No ratio limit"));
        let subscriptions = [
            cx.observe(&rate, |_, _, cx| cx.notify()),
            cx.observe(&ratio, |_, _, cx| cx.notify()),
            cx.subscribe(&rate, FetcherWindow::revalidate_sharing_on_change),
            cx.subscribe(&ratio, FetcherWindow::revalidate_sharing_on_change),
        ];
        Self {
            rate,
            ratio,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn changed(&self, saved: SharingSettings, cx: &App) -> bool {
        let (rate, ratio) = displayed_limits(saved);
        self.rate.read(cx).value().trim() != rate || self.ratio.read(cx).value().trim() != ratio
    }

    pub(super) fn set_values(&self, settings: SharingSettings, window: &mut Window, cx: &mut App) {
        let (rate, ratio) = displayed_limits(settings);
        self.rate
            .update(cx, |input, cx| input.set_value(rate, window, cx));
        self.ratio
            .update(cx, |input, cx| input.set_value(ratio, window, cx));
    }

    pub(super) fn settings(&self, cx: &App) -> Result<SharingSettings, String> {
        parse_settings(&self.rate.read(cx).value(), &self.ratio.read(cx).value())
    }

    pub(super) fn rate_focus(&self, cx: &App) -> FocusHandle {
        self.rate.read(cx).focus_handle(cx)
    }

    #[cfg(test)]
    pub(super) fn ratio_input(&self) -> Entity<InputState> {
        self.ratio.clone()
    }
}

impl FetcherWindow {
    fn revalidate_sharing_on_change(
        &mut self,
        _: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Change)
            && self.preference_validation_field == Some(PreferenceField::SharingLimits)
            && self.sharing.settings(cx).is_ok()
        {
            self.clear_preference_validation(PreferenceField::SharingLimits);
            cx.notify();
        }
    }

    pub(super) fn render_sharing_settings(&self, cx: &App) -> impl IntoElement {
        let busy = self.preferences_busy();
        v_flex()
            .gap_2()
            .pb_4()
            .child(div().text_lg().font_semibold().child("Sharing limits"))
            .child(div().text_sm().child(
                "Choose whether to share when reviewing a download. Manage existing jobs in Activity → Torrent sharing.",
            ))
            .child(div().text_sm().child(
                "BitTorrent uses DHT to find peers even for Download only. These limits control uploads of verified data.",
            ))
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_sm().child("Maximum upload rate (KiB/s)"))
                            .child(
                                Input::new(&self.sharing.rate)
                                    .aria_label("Maximum upload rate (KiB/s)")
                                    .disabled(busy),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_sm().child("Stop sharing at upload ratio"))
                            .child(
                                Input::new(&self.sharing.ratio)
                                    .aria_label("Stop sharing at upload ratio")
                                    .disabled(busy),
                            ),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("A blank field leaves that limit uncapped. A ratio of 1.000 stops sharing when uploaded data reaches the verified download size."),
            )
    }
}

fn displayed_limits(settings: SharingSettings) -> (String, String) {
    let rate = settings
        .bytes_per_second
        .map(|rate| (rate.get() / BYTES_PER_KIB).to_string())
        .unwrap_or_default();
    let ratio = settings
        .ratio_limit
        .map(|ratio| {
            let thousandths = ratio.thousandths().get();
            format!("{}.{:03}", thousandths / 1_000, thousandths % 1_000)
        })
        .unwrap_or_default();
    (rate, ratio)
}

fn parse_settings(rate: &str, ratio: &str) -> Result<SharingSettings, String> {
    let rate = rate.trim();
    let ratio = ratio.trim();
    Ok(SharingSettings {
        bytes_per_second: if rate.is_empty() {
            None
        } else {
            Some(parse_upload_rate(rate).ok_or_else(|| {
                format!("Enter a whole upload rate from 1 to {MAX_UPLOAD_KIB_PER_SECOND} KiB/s.")
            })?)
        },
        ratio_limit: if ratio.is_empty() {
            None
        } else {
            Some(parse_ratio(ratio).ok_or_else(|| {
                "Enter a positive ratio with up to three decimal places, such as 0.500.".to_owned()
            })?)
        },
    })
}

fn parse_upload_rate(rate: &str) -> Option<NonZeroU32> {
    if !rate.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    NonZeroU32::new(rate.parse::<u32>().ok()?.checked_mul(BYTES_PER_KIB)?)
}

fn parse_ratio(ratio: &str) -> Option<RatioLimit> {
    let (whole, fraction) = match ratio.split_once('.') {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (ratio, ""),
    };
    if !whole.bytes().all(|digit| digit.is_ascii_digit())
        || fraction.len() > 3
        || !fraction.bytes().all(|digit| digit.is_ascii_digit())
    {
        return None;
    }
    let whole = if whole.is_empty() {
        0
    } else {
        whole.parse::<u64>().ok()?
    };
    let fraction = format!("{fraction:0<3}").parse::<u64>().ok()?;
    let thousandths = whole.checked_mul(1_000)?.checked_add(fraction)?;
    NonZeroU64::new(thousandths).map(RatioLimit::from_thousandths)
}

#[cfg(test)]
mod tests {
    use std::num::{NonZeroU32, NonZeroU64};

    use retro_fetcher::application::RatioLimit;
    use retro_fetcher::sources::SharingSettings;

    use super::{displayed_limits, parse_settings};

    #[test]
    fn empty_sharing_fields_turn_off_both_limits() {
        assert_eq!(parse_settings("", "  "), Ok(SharingSettings::default()));
    }

    #[test]
    fn sharing_input_is_converted_to_exact_payload_units() -> Result<(), String> {
        let settings = parse_settings(" 8 ", ".5")?;
        assert_eq!(settings.bytes_per_second, NonZeroU32::new(8_192));
        assert_eq!(
            settings.ratio_limit,
            NonZeroU64::new(500).map(RatioLimit::from_thousandths)
        );
        assert_eq!(displayed_limits(settings), ("8".into(), "0.500".into()));
        Ok(())
    }

    #[test]
    fn invalid_sharing_limits_are_rejected() {
        for rate in ["0", "-1", "+1", "1.5", "4194304"] {
            assert!(parse_settings(rate, "").is_err(), "{rate}");
        }
        for ratio in [
            "0",
            "0.000",
            "-1",
            "+1",
            "1.",
            "1.0001",
            "1e2",
            "18446744073709551.616",
        ] {
            assert!(parse_settings("", ratio).is_err(), "{ratio}");
        }
    }
}
