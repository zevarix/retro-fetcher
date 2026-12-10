//! Offer an incoming request without replacing the current draft or download.

use super::*;
use retro_fetcher::application::desktop_handoff::{Inbox, Incoming};

#[derive(Default)]
pub(super) struct CollectionRequests {
    inbox: Option<Arc<Inbox>>,
    pending: Option<Incoming>,
    _watch: Option<Task<()>>,
}

impl FetcherWindow {
    pub(crate) fn watch_collection_requests(&mut self, inbox: Inbox, cx: &mut Context<Self>) {
        let inbox = Arc::new(inbox);
        self.incoming.inbox = Some(Arc::clone(&inbox));
        let executor = cx.background_executor().clone();
        self.incoming._watch = Some(cx.spawn(async move |this, cx| {
            loop {
                let needs_request = this.update(cx, |window, _| {
                    window.incoming.pending.is_none()
                        && !matches!(window.work, Some(Work::AddCatalog))
                });
                match needs_request {
                    Ok(true) => {
                        let inbox = Arc::clone(&inbox);
                        let pending = executor.spawn(async move { inbox.next() }).await;
                        if let Ok(Some(request)) = pending
                            && this
                                .update(cx, |this, cx| this.offer_incoming(request, cx))
                                .is_err()
                        {
                            break;
                        }
                    }
                    Ok(false) => {}
                    Err(_) => break,
                }
                executor.timer(Duration::from_millis(750)).await;
            }
        }));
    }

    fn offer_incoming(&mut self, request: Incoming, cx: &mut Context<Self>) {
        self.incoming.pending = Some(request);
        if !self.busy() {
            let window = self.window;
            let _ = window.update(cx, |_, window, _| window.activate_window());
        }
        if !self.busy() && self.session.is_none() && self.batch_flow.last_run.is_none() {
            self.open_incoming(cx);
        }
        cx.notify();
    }

    fn open_incoming(&mut self, cx: &mut Context<Self>) {
        if self.busy()
            || self
                .session
                .as_ref()
                .is_some_and(Session::is_archive_download)
        {
            return;
        }
        if let Some(request) = self.incoming.pending.take() {
            self.add_catalog_file(request.request.clone(), Some(request), cx);
        }
    }

    pub(super) fn finish_incoming(&mut self, request: Incoming, completed: bool) {
        if !completed {
            self.incoming.pending = Some(request);
        } else if let Some(inbox) = &self.incoming.inbox
            && let Err(error) = inbox.acknowledge(&request)
        {
            self.error = Some(format!(
                "Could not clear the pending collection request. {error}"
            ));
            self.incoming.pending = Some(request);
        }
    }

    pub(super) fn incoming_request_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let request = self.incoming.pending.as_ref()?;
        let title = request
            .request
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let archive_open = self
            .session
            .as_ref()
            .is_some_and(Session::is_archive_download);
        Some(
            v_flex()
                .flex_shrink_0()
                .mx_4()
                .mt_3()
                .p_3()
                .gap_2()
                .border_1()
                .border_color(cx.theme().border)
                .rounded(cx.theme().radius)
                .child(
                    div()
                        .font_semibold()
                        .child("Collection request ready to review"),
                )
                .child(div().text_sm().child(display_text(&title)))
                .when(self.busy() || archive_open, |view| {
                    view.child(div().text_sm().child(if self.busy() {
                        "Finish the current operation before reviewing this request."
                    } else {
                        "Close the current archive download before adding this request."
                    }))
                })
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("open-incoming-collection-request")
                                .primary()
                                .label("Review collection request")
                                .disabled(self.busy() || archive_open)
                                .on_click(cx.listener(|this, _, _, cx| this.open_incoming(cx))),
                        )
                        .child(
                            Button::new("dismiss-incoming-collection-request")
                                .label("Dismiss")
                                .disabled(self.busy())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(request) = this.incoming.pending.take() {
                                        this.finish_incoming(request, true);
                                        cx.notify();
                                    }
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}
