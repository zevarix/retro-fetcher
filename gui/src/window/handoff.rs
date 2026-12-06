use std::path::PathBuf;

use gpui_base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use retro_fetcher::application::{BatchVerifiedHandoff, ReviewRow, Session, VerifiedHandoff};

use crate::review::display_text;

use super::{FetcherWindow, Section, Work, input_path};

const HANDOFF_PAGE_SIZE: usize = 40;

pub(super) struct HandoffReview {
    workspace: PathBuf,
    result: VerifiedHandoff,
    page: usize,
}

pub(super) struct BatchHandoffReview {
    workspace: PathBuf,
    fingerprint: String,
    result: BatchVerifiedHandoff,
    page: usize,
}

impl FetcherWindow {
    fn current_batch_handoff(&self) -> Option<&BatchHandoffReview> {
        let review = self.batch_handoff.as_ref()?;
        let current = self.batch_flow.last_run.as_ref()?;
        (review.workspace == current.folder && review.fingerprint == current.fingerprint)
            .then_some(review)
    }

    pub(super) fn check_batch_handoff(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(current) = &self.batch_flow.last_run else {
            return;
        };
        let workspace = current.folder.clone();
        let fingerprint = current.fingerprint.clone();
        self.show_batch_handoff = true;
        self.batch_handoff = None;
        self.section = Section::Handoff;
        let output = self.begin(Work::VerifyHandoff, cx);
        let job = cx.background_spawn(async move {
            let run = super::batch_recovery::open_activity_run(&workspace, &fingerprint)?;
            let result = run.verified_handoff(&workspace)?;
            Ok::<_, std::io::Error>(BatchHandoffReview {
                workspace,
                fingerprint,
                result,
                page: 0,
            })
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let _ = this.finish(&output);
                match result {
                    Ok(review)
                        if this.batch_flow.last_run.as_ref().is_some_and(|run| {
                            run.folder == review.workspace && run.fingerprint == review.fingerprint
                        }) =>
                    {
                        this.status = format!(
                            "Verified folder checked: {} verified, {} remaining",
                            review.result.verified_rows, review.result.remaining_rows
                        );
                        this.batch_handoff = Some(review);
                    }
                    Ok(_) => {}
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn current_handoff(&self, cx: &App) -> Option<&HandoffReview> {
        let review = self.handoff.as_ref()?;
        let workspace = input_path(&self.workspace, cx)?;
        (review.workspace == workspace).then_some(review)
    }

    fn check_handoff(&mut self, cx: &mut Context<Self>) {
        if self.busy()
            || self.catalogs_overview_visible()
            || !self.session.as_ref().is_some_and(supports_handoff)
        {
            return;
        }
        let Some(workspace) = input_path(&self.workspace, cx) else {
            return;
        };
        let Some(session) = self.session.take() else {
            return;
        };
        self.show_batch_handoff = false;
        let output = self.begin(Work::VerifyHandoff, cx);
        let job = cx.background_spawn(async move {
            let result = session
                .verified_handoff(&workspace)
                .map(|result| HandoffReview {
                    workspace,
                    result,
                    page: 0,
                });
            (session, result)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let (session, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.session = Some(session);
                let _ = this.finish(&output);
                match result {
                    Ok(review)
                        if input_path(&this.workspace, cx).as_ref() == Some(&review.workspace) =>
                    {
                        this.handoff = Some(review);
                        this.status = "Verified folder ready for Retro Distro review".into();
                    }
                    Ok(_) => {}
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn copy_handoff_folder(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self
            .current_handoff(cx)
            .and_then(|review| review.result.folder.to_str())
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(folder.to_owned()));
        self.error = None;
        self.status = "Verified folder path copied".into();
        cx.notify();
    }

    pub(super) fn render_handoff(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.show_batch_handoff && self.batch_flow.last_run.is_some() {
            return self.render_batch_handoff(cx).into_any_element();
        }
        let has_workspace = input_path(&self.workspace, cx).is_some();
        let has_dat_plan = self.session.as_ref().is_some_and(supports_handoff);
        let recheck_hint = if self.busy() {
            Some("Wait for the current operation to finish.")
        } else if self.catalogs_overview_visible() {
            Some("Select a catalog in Plan to recheck its verified files.")
        } else if !has_workspace {
            Some("Enter a workspace folder to recheck it.")
        } else if !has_dat_plan {
            Some("Open the approved workspace or load its original DAT plan first.")
        } else {
            None
        };
        v_flex()
            .size_full()
            .min_h_0()
            .p_4()
            .gap_3()
            .child(div().text_xl().font_bold().child("Retro Distro handoff"))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child("Workspace"))
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.workspace)
                                .aria_label("Download workspace folder")
                                .disabled(self.busy() || self.catalogs_overview_visible()),
                        ),
                    )
                    .child(
                        Button::new("verify-handoff-folder")
                            .primary()
                            .label("Recheck verified folder")
                            .disabled(recheck_hint.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.check_handoff(cx))),
                    )
                    .child(
                        Button::new("open-handoff-workspace")
                            .label("Open workspace")
                            .disabled(self.busy() || self.catalogs_overview_visible() || input_path(&self.workspace, cx).is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.open_approved_workspace(cx))),
                    ),
            )
            .when_some(recheck_hint, |view, hint| {
                view.child(div().text_sm().text_color(cx.theme().muted_foreground).child(hint))
            })
            .map(|view| {
                if let Some(review) = self.current_handoff(cx) {
                    view.child(self.render_handoff_report(review, cx))
                } else {
                    view.child(
                        v_flex().gap_2().p_4().rounded(cx.theme().radius).bg(cx.theme().muted)
                            .child(div().font_semibold().child("No verified folder to hand off yet"))
                            .child(div().text_sm().child("Start a reviewed download from Plan, or reopen a workspace to recheck its verified files."))
                            .child(h_flex().child(Button::new("handoff-go-to-plan")
                                .label("Go to Plan")
                                .primary()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.section = Section::Plan;
                                    cx.notify();
                                })))),
                    )
                }
            })
            .into_any_element()
    }

    fn render_batch_handoff(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let review = self.current_batch_handoff();
        v_flex()
            .size_full()
            .min_h_0()
            .p_4()
            .gap_3()
            .child(
                h_flex().gap_2()
                    .child(div().flex_1().text_xl().font_bold().child("Retro Distro handoff"))
                    .child(Button::new("batch-handoff-back-activity")
                        .label("Back to Activity")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_batch_activity = true;
                            this.section = Section::Activity;
                            cx.notify();
                        })))
                    .child(Button::new("batch-handoff-recheck")
                        .label("Recheck verified folder")
                        .disabled(self.busy())
                        .on_click(cx.listener(|this, _, _, cx| this.check_batch_handoff(cx)))),
            )
            .when_some(self.batch_flow.last_run.as_ref(), |view, run| {
                view.child(div().text_sm().truncate()
                    .child(format!("Approved run · {} catalogs · {} components · {}",
                        run.review.summary.catalogs, run.review.summary.components,
                        run.folder.display())))
            })
            .map(|view| {
                if let Some(review) = review {
                    let result = &review.result;
                    let start = review.page.saturating_mul(HANDOFF_PAGE_SIZE);
                    let end = (start + HANDOFF_PAGE_SIZE).min(result.catalogs.len());
                    view.child(
                        v_flex().flex_1().min_h_0().gap_3()
                            .child(v_flex().gap_2().p_3().rounded(cx.theme().radius).bg(cx.theme().muted)
                                .child(div().font_bold().child(if result.remaining_rows == 0 {
                                    "All requested components are verified"
                                } else {
                                    "Partial verified results are available"
                                }))
                                .child(div().text_sm().child(format!(
                                    "{} verified · {} remaining at this check",
                                    result.verified_rows, result.remaining_rows)))
                                .child(div().text_sm().truncate().child(result.folder.display().to_string()))
                                .child(h_flex().child(Button::new("copy-batch-verified-folder")
                                    .label("Copy verified folder path")
                                    .disabled(result.folder.to_str().is_none())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let Some(folder) = this.current_batch_handoff()
                                            .and_then(|review| review.result.folder.to_str()) else { return; };
                                        cx.write_to_clipboard(ClipboardItem::new_string(folder.to_owned()));
                                        this.status = "Verified folder path copied".into();
                                        cx.notify();
                                    })))),
                            )
                            .child(handoff_steps())
                            .child(h_flex().gap_2()
                                .child(div().flex_1().text_sm().font_semibold().child(format!(
                                    "Catalogs {}–{end} of {}", start + usize::from(end > start), result.catalogs.len())))
                                .when(result.catalogs.len() > HANDOFF_PAGE_SIZE, |line| {
                                    line.child(Button::new("batch-handoff-previous").small().label("Previous")
                                        .disabled(start == 0)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(review) = &mut this.batch_handoff {
                                                review.page = review.page.saturating_sub(1);
                                            }
                                            cx.notify();
                                        })))
                                        .child(Button::new("batch-handoff-next").small().label("Next")
                                            .disabled(end >= result.catalogs.len())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(review) = &mut this.batch_handoff { review.page += 1; }
                                                cx.notify();
                                            })))
                                }))
                            .child(v_flex().flex_1().min_h_0().text_sm()
                                .children(result.catalogs.iter().skip(start).take(HANDOFF_PAGE_SIZE).map(|catalog| {
                                    v_flex().flex_shrink_0().gap_1().py_2().border_t_1().border_color(cx.theme().border)
                                        .child(div().font_semibold().truncate().child(display_text(
                                            catalog.catalog_name.as_deref().unwrap_or("Original catalog"))))
                                        .when_some(catalog.catalog_version.as_ref(), |row, version| {
                                            row.child(div().text_color(cx.theme().muted_foreground).truncate().child(display_text(version)))
                                        })
                                        .child(format!("{} verified · {} remaining", catalog.verified_rows, catalog.remaining_rows))
                                        .child(div().text_xs().text_color(cx.theme().muted_foreground).truncate()
                                            .child(format!("DAT SHA-256 {}", catalog.catalog_sha256)))
                                }))
                                .overflow_y_scrollbar().id(("batch-handoff-catalogs", review.page))),
                    )
                } else {
                    view.child(v_flex().gap_2().p_4().rounded(cx.theme().radius).bg(cx.theme().muted)
                        .child(div().font_semibold().child(if self.busy() {
                            "Checking the current run’s verified files"
                        } else {
                            "Recheck this run to see its verified results"
                        }))
                        .child(div().text_sm().child(
                            "The checked folder contains only files that pass their original catalog verification. Remaining components stay visible in Activity.")))
                }
            })
    }

    fn render_handoff_report(
        &self,
        review: &HandoffReview,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let result = &review.result;
        let catalog = result.catalog_name.as_deref().unwrap_or("Originating DAT");
        let can_copy_folder = result.folder.to_str().is_some();
        let total = result.verified_rows + result.remaining_rows;
        let start = review.page * HANDOFF_PAGE_SIZE;
        let end = (start + HANDOFF_PAGE_SIZE).min(total);
        let rows = self
            .session
            .as_ref()
            .into_iter()
            .flat_map(Session::review_rows)
            .filter(|row| row.index.is_some())
            .skip(start)
            .take(HANDOFF_PAGE_SIZE);
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .text_sm()
            .child(
                h_flex()
                    .gap_2()
                    .p_3()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().muted)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_bold().child("Verified folder"))
                            .child(div().truncate().child(result.folder.display().to_string()))
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(Text::new(
                                        "handoff-verification-summary".into(),
                                        format!(
                                            "{} verified · {} remaining at last check",
                                            result.verified_rows, result.remaining_rows
                                        )
                                        .into(),
                                    )),
                            ),
                    )
                    .child(
                        Button::new("copy-verified-folder")
                            .label("Copy folder path")
                            .disabled(!can_copy_folder)
                            .on_click(cx.listener(|this, _, _, cx| this.copy_handoff_folder(cx))),
                    ),
            )
            .child(handoff_steps())
            .child(
                v_flex()
                    .gap_1()
                    .child(div().font_bold().child("Catalog and results"))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().min_w_0().truncate().child(display_text(catalog)))
                            .when_some(result.catalog_version.as_deref(), |line, version| {
                                line.child(div().min_w_0().truncate().child(display_text(version)))
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .child(format!("DAT SHA-256 {}", result.catalog_sha256)),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(format!("Rows {}–{end} of {total}", start + 1)),
                    )
                    .child(
                        Button::new("handoff-plan-outcomes")
                            .small()
                            .label("View plan outcomes")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.section = Section::Plan;
                                cx.notify();
                            })),
                    )
                    .when(total > HANDOFF_PAGE_SIZE, |line| {
                        line.child(
                            Button::new("handoff-previous-rows")
                                .small()
                                .label("Previous")
                                .disabled(start == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(review) = &mut this.handoff {
                                        review.page = review.page.saturating_sub(1);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("handoff-next-rows")
                                .small()
                                .label("Next")
                                .disabled(end == total)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(review) = &mut this.handoff {
                                        review.page += 1;
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .children(rows.filter_map(|row| {
                        let number = row.index?.checked_add(1)?;
                        let qualified = result.verified_row_indices.binary_search(&number).is_ok();
                        Some(render_handoff_row(row, number, qualified, cx))
                    }))
                    .overflow_y_scrollbar()
                    .id(("handoff-result-rows", review.page)),
            )
    }
}

fn supports_handoff(session: &Session) -> bool {
    session.can_download() && !session.is_archive_download()
}

fn handoff_steps() -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().font_bold().child("In Retro Distro"))
        .child("1. Open the original archive. In Setup, add the verified folder as a source. In Library, choose Scan source, then Queue hashing.")
        .child("2. In Plans, create an Archive Draft using that source. Review the matches and run the reviewed copy. Keep the original source files.")
        .child("3. Refresh Catalogs → Completeness for the original catalog version and review the remaining gaps.")
}

fn render_handoff_row(
    row: ReviewRow<'_>,
    number: usize,
    qualified: bool,
    cx: &App,
) -> impl IntoElement {
    let status = if qualified {
        "Verified"
    } else if row.skipped {
        "Skipped"
    } else {
        "Remaining"
    };
    let set = display_text(row.set);
    let rom = display_text(row.rom);
    v_flex()
        .flex_shrink_0()
        .gap_1()
        .py_2()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .font_bold()
                .truncate()
                .child(format!("Row {number} · {set} / {rom} · {status}")),
        )
        .when_some(row.size, |view, bytes| {
            view.child(format!("{bytes} expected bytes"))
        })
        .children(
            [
                ("MD5", row.md5),
                ("SHA-1", row.sha1),
                ("SHA-256", row.sha256),
            ]
            .into_iter()
            .filter_map(|(label, hash)| {
                hash.map(|hash| {
                    div()
                        .truncate()
                        .child(format!("{label} {}", display_text(hash)))
                })
            }),
        )
        .when_some(
            row.provider.zip(row.item_id.as_deref()),
            |view, (provider, scope)| {
                view.child(
                    div()
                        .truncate()
                        .child(format!("{provider} · {}", display_text(scope))),
                )
            },
        )
        .when_some(row.file_path, |view, path| {
            view.child(div().line_clamp(2).child(display_text(path)))
        })
        .when_some(row.evidence, |view, evidence| {
            view.child(div().truncate().child(display_text(evidence)))
        })
        .when_some(row.transfer_md5, |view, hash| {
            view.child(
                div()
                    .truncate()
                    .child(format!("Listing MD5 {}", display_text(hash))),
            )
        })
        .when_some(row.source_listing_sha256, |view, hash| {
            view.child(
                div()
                    .truncate()
                    .child(format!("Listing SHA-256 {}", display_text(hash))),
            )
        })
        .when_some(row.review_reason.filter(|_| !qualified), |view, reason| {
            view.child(div().line_clamp(2).child(display_text(reason)))
        })
}
