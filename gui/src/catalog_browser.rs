//! Mirror metadata has its own lifetime. It never replaces the desktop document
//! or starts payload downloads; the parent admits one verified catalog at a time.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::*;
use retro_fetcher::catalog_feed::{
    CatalogCompatibility, CatalogFeed, CatalogFeedError, CatalogFeedProgress, CatalogIndex,
    CatalogOffer, VerifiedCatalog,
};

use crate::review::display_text;

mod model;
mod table;
mod view;

pub(crate) use model::PickToken;
use model::{
    ImportQueue, MAX_PICKS, PickState, PickTokens, PickedCatalog, matches_offer, same_selection,
};
use table::CatalogTable;

pub(crate) enum BrowserEvent {
    AddRequested,
    VerifiedReady,
    ImportFinished,
    OpenPlan,
}

struct FeedOperation {
    stopped: Arc<AtomicBool>,
    progress: Arc<Mutex<Option<CatalogFeedProgress>>>,
}

impl FeedOperation {
    fn new() -> Self {
        Self {
            stopped: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(Mutex::new(None)),
        }
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct CatalogBrowser {
    feed: Arc<CatalogFeed>,
    index: Option<Arc<CatalogIndex>>,
    refreshed_at: Option<Instant>,
    index_error: Option<String>,
    index_progress: Option<CatalogFeedProgress>,
    refresh_operation: Option<FeedOperation>,
    search: Entity<InputState>,
    query: String,
    provider: Option<String>,
    providers: BTreeMap<String, usize>,
    table: Entity<TableState<CatalogTable>>,
    inspected: Option<CatalogOffer>,
    inspector_scroll: ScrollHandle,
    tray_scroll: ScrollHandle,
    picks: Vec<PickedCatalog>,
    tokens: PickTokens,
    loaded: HashSet<String>,
    admission_blocker: Option<String>,
    requested_pick: Option<PickToken>,
    imports: ImportQueue,
    import_operation: Option<FeedOperation>,
    active_offer: Option<CatalogOffer>,
    verified: Option<(PickToken, VerifiedCatalog)>,
    awaiting_admission: bool,
    added: usize,
    notice: Option<String>,
    _search_subscription: Subscription,
    _table_subscription: Subscription,
    _refresh_task: Option<Task<()>>,
    _import_task: Option<Task<()>>,
    _progress_task: Option<Task<()>>,
}

impl EventEmitter<BrowserEvent> for CatalogBrowser {}

impl CatalogBrowser {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::initialize(window, cx);
        this.observe_progress(cx);
        this.refresh(cx);
        this
    }

    pub(crate) fn initialize(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search systems, series or versions")
        });
        let search_subscription = cx.subscribe(&search, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = input.read(cx).value().trim().to_lowercase();
                this.update_filter(cx);
            }
        });
        let owner = cx.weak_entity();
        let table = cx.new(|cx| TableState::new(CatalogTable::new(owner), window, cx));
        let table_subscription = cx.subscribe(&table, |this, table, event, cx| {
            if let TableEvent::SelectRow(row) = event {
                let offer = table.read(cx).delegate().offer(*row).cloned();
                if offer != this.inspected {
                    this.inspected = offer;
                    this.inspector_scroll.set_offset(Point::default());
                    cx.notify();
                }
            }
            // Clearing table selection during filtering does not clear the
            // inspector's pinned identity. Hidden selection is stated in view.
        });
        Self {
            feed: Arc::new(CatalogFeed::new()),
            index: None,
            refreshed_at: None,
            index_error: None,
            index_progress: None,
            refresh_operation: None,
            search,
            query: String::new(),
            provider: None,
            providers: BTreeMap::new(),
            table,
            inspected: None,
            inspector_scroll: ScrollHandle::new(),
            tray_scroll: ScrollHandle::new(),
            picks: Vec::new(),
            tokens: PickTokens::default(),
            loaded: HashSet::new(),
            admission_blocker: None,
            requested_pick: None,
            imports: ImportQueue::default(),
            import_operation: None,
            active_offer: None,
            verified: None,
            awaiting_admission: false,
            added: 0,
            notice: None,
            _search_subscription: search_subscription,
            _table_subscription: table_subscription,
            _refresh_task: None,
            _import_task: None,
            _progress_task: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn has_initial_tasks(&self) -> bool {
        self.refresh_operation.is_some()
            || self._refresh_task.is_some()
            || self._progress_task.is_some()
    }

    pub(crate) fn set_admission_blocker(&mut self, reason: Option<String>, cx: &mut Context<Self>) {
        if self.admission_blocker != reason {
            self.admission_blocker = reason;
            cx.notify();
        }
    }

    pub(crate) fn set_loaded_catalogs(&mut self, digests: Vec<String>, cx: &mut Context<Self>) {
        let loaded = digests.into_iter().collect();
        if self.loaded != loaded {
            self.loaded = loaded;
            self.update_pick_status(cx);
        }
    }

    pub(crate) fn is_importing(&self) -> bool {
        self.imports.is_running()
    }

    /// Called only after the parent has reserved the editable document. UI
    /// availability is advisory; the parent rechecks document state at admission.
    pub(crate) fn start_import(&mut self, cx: &mut Context<Self>) {
        if self.is_importing() {
            return;
        }
        let requested = self.requested_pick.take();
        self.picks
            .retain(|pick| !self.loaded.contains(pick.offer.sha256()));
        let mut attempt = Vec::new();
        for pick in &mut self.picks {
            if requested.is_some_and(|requested| requested != pick.token)
                || self.loaded.contains(pick.offer.sha256())
            {
                continue;
            }
            // Retry gets a fresh token as well: a repeated parent acknowledgement
            // from a preceding attempt cannot complete the retry.
            let Some(token) = self.tokens.next() else {
                pick.state = PickState::Failed(
                    "Catalog request limit reached. Reopen the application.".into(),
                );
                continue;
            };
            pick.token = token;
            pick.state = PickState::Pending;
            attempt.push(token);
        }
        self.added = 0;
        self.notice = None;
        if self.imports.start(attempt) {
            self.start_next(cx);
        }
    }

    /// At most one parsed candidate exists. Ownership moves to the parent, which
    /// must answer with finish_admission even when the document rejects it.
    pub(crate) fn take_verified(&mut self) -> Option<(PickToken, VerifiedCatalog)> {
        let (token, _) = self.verified.as_ref()?;
        if !self.imports.accepts(*token) {
            return None;
        }
        self.awaiting_admission = true;
        self.verified.take()
    }

    pub(crate) fn finish_admission(
        &mut self,
        token: PickToken,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if !self.awaiting_admission || !self.imports.complete(token) {
            return;
        }
        self.awaiting_admission = false;
        match result {
            Ok(()) => {
                if let Some(offer) = &self.active_offer {
                    self.loaded.insert(offer.sha256().into());
                }
                self.picks.retain(|pick| pick.token != token);
                self.added += 1;
            }
            Err(reason) => {
                if let Some(pick) = self.pick_mut(token) {
                    pick.state = PickState::Failed(display_text(&reason).to_string());
                }
            }
        }
        self.active_offer = None;
        self.start_next(cx);
    }

    pub(crate) fn cancel_import(&mut self, cx: &mut Context<Self>) {
        self.imports.cancel();
        if let Some(operation) = &self.import_operation {
            operation.stop();
        }
        for pick in &mut self.picks {
            if matches!(pick.state, PickState::Pending) {
                pick.state = PickState::Cancelled;
            }
        }
        // Parent admission may already be in progress. Retain that token until
        // its actual outcome; cancelling does not undo an accepted catalog.
        if !self.awaiting_admission
            && let Some((token, _)) = self.verified.take()
        {
            if let Some(pick) = self.pick_mut(token) {
                pick.state = PickState::Cancelled;
            }
            self.imports.complete(token);
            self.active_offer = None;
        }
        self.finish_if_done(cx);
        self.update_pick_status(cx);
    }

    fn start_next(&mut self, cx: &mut Context<Self>) {
        while let Some(token) = self.imports.next() {
            let Some(pick) = self.picks.iter_mut().find(|pick| pick.token == token) else {
                self.imports.complete(token);
                continue;
            };
            if self.loaded.contains(pick.offer.sha256()) {
                self.picks.retain(|pick| pick.token != token);
                self.imports.complete(token);
                continue;
            }
            pick.state = PickState::Downloading {
                received: 0,
                expected: pick.offer.bytes(),
            };
            let offer = pick.offer.clone();
            self.active_offer = Some(offer.clone());
            let operation = FeedOperation::new();
            let stopped = Arc::clone(&operation.stopped);
            let progress = Arc::clone(&operation.progress);
            let feed = Arc::clone(&self.feed);
            let task = cx.background_spawn(async move {
                feed.download(&offer, &stopped, &mut |event| {
                    if let Ok(mut progress) = progress.lock() {
                        *progress = Some(event);
                    }
                })
            });
            self.import_operation = Some(operation);
            self._import_task = Some(cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| this.download_finished(token, result, cx));
            }));
            self.update_pick_status(cx);
            return;
        }
        self.finish_if_done(cx);
        self.update_pick_status(cx);
    }

    fn download_finished(
        &mut self,
        token: PickToken,
        result: Result<VerifiedCatalog, CatalogFeedError>,
        cx: &mut Context<Self>,
    ) {
        if !self.imports.accepts(token) {
            return;
        }
        let stopped = self
            .import_operation
            .take()
            .is_some_and(|operation| operation.stopped.load(Ordering::Relaxed));
        let retained = self.picks.iter().any(|pick| pick.token == token);
        if !retained || stopped || self.imports.is_stopping() {
            if let Some(pick) = self.pick_mut(token) {
                pick.state = PickState::Cancelled;
            }
        } else {
            match result {
                Ok(verified) => {
                    if let Some(pick) = self.pick_mut(token) {
                        pick.state = PickState::Admitting;
                    }
                    self.verified = Some((token, verified));
                    self.update_pick_status(cx);
                    cx.emit(BrowserEvent::VerifiedReady);
                    return;
                }
                Err(error) => {
                    if let Some(pick) = self.pick_mut(token) {
                        pick.state = if matches!(error, CatalogFeedError::Cancelled) {
                            PickState::Cancelled
                        } else {
                            PickState::Failed(display_text(&error.to_string()).to_string())
                        };
                    }
                }
            }
        }
        self.imports.complete(token);
        self.active_offer = None;
        self.start_next(cx);
    }

    fn finish_if_done(&mut self, cx: &mut Context<Self>) {
        if self.imports.finish() {
            let remaining = self.picks.len();
            self.notice = Some(format!(
                "{} {} added to plan. {} {} retained.",
                self.added,
                if self.added == 1 {
                    "catalog"
                } else {
                    "catalogs"
                },
                remaining,
                if remaining == 1 { "pick" } else { "picks" },
            ));
            cx.emit(BrowserEvent::ImportFinished);
            cx.notify();
        }
    }

    fn request_import(&mut self, pick: Option<PickToken>, cx: &mut Context<Self>) {
        if self.admission_blocker.is_some() || self.is_importing() || self.picks.is_empty() {
            return;
        }
        self.requested_pick = pick;
        cx.emit(BrowserEvent::AddRequested);
    }

    fn pick_mut(&mut self, token: PickToken) -> Option<&mut PickedCatalog> {
        self.picks.iter_mut().find(|pick| pick.token == token)
    }

    fn pick_offer(&mut self, offer: CatalogOffer, cx: &mut Context<Self>) {
        self.inspected = Some(offer.clone());
        if self.loaded.contains(offer.sha256()) {
            self.notice = Some("This catalog's metadata is already in the plan.".into());
        } else if matches!(offer.compatibility(), CatalogCompatibility::TooLarge { .. }) {
            self.notice = Some("This catalog exceeds the 64 MiB metadata limit.".into());
        } else if let Some(pick) = self
            .picks
            .iter()
            .find(|pick| pick.offer.identity() == offer.identity())
        {
            if same_selection(&pick.offer, &offer) {
                self.remove_pick(pick.token, cx);
                return;
            }
            self.notice = Some("A different version is picked. Review it in the tray or explicitly replace the pick.".into());
        } else if self
            .picks
            .iter()
            .any(|pick| pick.offer.sha256() == offer.sha256())
        {
            self.notice = Some(
                "The same metadata bytes are already picked under another catalog name.".into(),
            );
        } else if self.picks.len() == MAX_PICKS {
            self.notice = Some(
                "Up to 256 catalogs may be picked. Remove a pick before adding another.".into(),
            );
        } else if let Some(token) = self.tokens.next() {
            self.picks.push(PickedCatalog {
                token,
                offer,
                state: PickState::Picked,
            });
            self.notice = None;
        } else {
            self.notice = Some("Catalog request limit reached. Reopen the application.".into());
        }
        self.sync_table_selection(cx);
        self.update_pick_status(cx);
    }

    fn remove_pick(&mut self, token: PickToken, cx: &mut Context<Self>) {
        if self
            .picks
            .iter()
            .any(|pick| pick.token == token && matches!(pick.state, PickState::Admitting))
        {
            return;
        }
        if self.imports.current() == Some(token)
            && let Some(operation) = &self.import_operation
        {
            operation.stop();
        }
        self.picks.retain(|pick| pick.token != token);
        self.update_pick_status(cx);
    }

    fn replace_pick(&mut self, offer: CatalogOffer, cx: &mut Context<Self>) {
        if let Some(pick) = self
            .picks
            .iter()
            .find(|pick| pick.offer.identity() == offer.identity())
        {
            if matches!(pick.state, PickState::Admitting) {
                return;
            }
            let token = pick.token;
            self.remove_pick(token, cx);
        }
        self.pick_offer(offer, cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refresh_operation.is_some() {
            return;
        }
        let operation = FeedOperation::new();
        let stopped = Arc::clone(&operation.stopped);
        let progress = Arc::clone(&operation.progress);
        let feed = Arc::clone(&self.feed);
        self.index_error = None;
        self.index_progress = None;
        let task = cx.background_spawn(async move {
            feed.fetch_index(&stopped, &mut |event| {
                if let Ok(mut progress) = progress.lock() {
                    *progress = Some(event);
                }
            })
        });
        self.refresh_operation = Some(operation);
        self._refresh_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let stopped = this
                    .refresh_operation
                    .take()
                    .is_some_and(|operation| operation.stopped.load(Ordering::Relaxed));
                if stopped {
                    this.index_error = Some("Refresh cancelled. Picks are retained.".into());
                } else {
                    match result {
                        Ok(index) => {
                            this.providers.clear();
                            for offer in index.offers() {
                                *this
                                    .providers
                                    .entry(offer.identity().provider().into())
                                    .or_default() += 1;
                            }
                            this.index = Some(Arc::new(index));
                            this.refreshed_at = Some(Instant::now());
                            if this.inspected.is_none() {
                                this.inspected = this
                                    .index
                                    .as_ref()
                                    .and_then(|index| index.offers().first().cloned());
                            }
                            this.update_filter(cx);
                        }
                        Err(error) => {
                            this.index_error = Some(display_text(&error.to_string()).to_string())
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn update_filter(&mut self, cx: &mut Context<Self>) {
        let visible = self.index.as_ref().map_or_else(Vec::new, |index| {
            index
                .offers()
                .iter()
                .enumerate()
                .filter_map(|(index, offer)| {
                    matches_offer(offer, &self.query, self.provider.as_deref()).then_some(index)
                })
                .collect()
        });
        self.table.update(cx, |table, cx| {
            table.delegate_mut().index = self.index.clone();
            table.delegate_mut().visible = visible;
            table.scroll_to_row(0, cx);
            cx.notify();
        });
        self.sync_table_selection(cx);
        self.update_pick_status(cx);
    }

    fn sync_table_selection(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            let selected = self.inspected.as_ref().and_then(|selected| {
                table.delegate().visible.iter().position(|index| {
                    table
                        .delegate()
                        .index
                        .as_ref()
                        .and_then(|index_data| index_data.offers().get(*index))
                        .is_some_and(|offer| same_selection(selected, offer))
                })
            });
            if let Some(selected) = selected {
                table.set_selected_row(selected, cx);
            } else {
                table.clear_selection(cx);
            }
            cx.notify();
        });
    }

    fn update_pick_status(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_picks(&self.picks, &self.loaded);
            cx.notify();
        });
        cx.notify();
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.provider = None;
        self.query.clear();
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.update_filter(cx);
    }

    fn observe_progress(&mut self, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        self._progress_task = Some(cx.spawn(async move |this, cx| {
            loop {
                executor.timer(Duration::from_millis(150)).await;
                if this
                    .update(cx, |this, cx| {
                        let index_progress =
                            this.refresh_operation.as_ref().and_then(|operation| {
                                operation
                                    .progress
                                    .lock()
                                    .ok()
                                    .and_then(|mut progress| progress.take())
                            });
                        if let Some(progress) = index_progress {
                            this.index_progress = Some(progress);
                            cx.notify();
                        }
                        let progress = this.import_operation.as_ref().and_then(|operation| {
                            operation
                                .progress
                                .lock()
                                .ok()
                                .and_then(|mut progress| progress.take())
                        });
                        if let Some(progress) = progress.and_then(PickState::progress)
                            && let Some(token) = this.imports.current()
                            && let Some(pick) = this.pick_mut(token)
                        {
                            pick.state = progress;
                            this.update_pick_status(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
}

impl Drop for CatalogBrowser {
    fn drop(&mut self) {
        if let Some(operation) = &self.refresh_operation {
            operation.stop();
        }
        if let Some(operation) = &self.import_operation {
            operation.stop();
        }
    }
}
