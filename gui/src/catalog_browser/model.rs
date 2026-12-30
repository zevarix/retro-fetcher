use std::collections::VecDeque;

use retro_fetcher::catalog_feed::{CatalogFeedProgress, CatalogOffer};

pub(super) const MAX_PICKS: usize = 256;

/// A retained choice/attempt, not a row number. Removing, replacing or retrying
/// creates a fresh token, so a late worker cannot satisfy the new request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PickToken(u64);

#[derive(Default)]
pub(super) struct PickTokens(u64);

impl PickTokens {
    pub(super) fn next(&mut self) -> Option<PickToken> {
        self.0 = self.0.checked_add(1)?;
        Some(PickToken(self.0))
    }
}

pub(super) struct PickedCatalog {
    pub(super) token: PickToken,
    pub(super) offer: CatalogOffer,
    pub(super) state: PickState,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum PickState {
    Picked,
    Pending,
    Downloading { received: u64, expected: u64 },
    Verifying,
    Parsing,
    Admitting,
    Failed(String),
    Cancelled,
}

impl PickState {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Picked => "Picked",
            Self::Pending => "Pending",
            Self::Downloading { .. } => "Downloading",
            Self::Verifying => "Verifying metadata",
            Self::Parsing => "Validating DAT",
            Self::Admitting => "Adding to plan",
            Self::Failed(_) => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }

    pub(super) fn detail(&self) -> String {
        match self {
            Self::Downloading { received, expected } => {
                format!("{} of {}", bytes_label(*received), bytes_label(*expected))
            }
            Self::Failed(reason) => reason.clone(),
            Self::Cancelled => "Not added. Retry fetches the same pinned metadata.".into(),
            _ => self.label().into(),
        }
    }

    pub(super) fn progress(progress: CatalogFeedProgress) -> Option<Self> {
        match progress {
            CatalogFeedProgress::Downloading {
                received_bytes,
                expected_bytes,
            } => Some(Self::Downloading {
                received: received_bytes,
                expected: expected_bytes,
            }),
            CatalogFeedProgress::Verifying => Some(Self::Verifying),
            CatalogFeedProgress::Parsing => Some(Self::Parsing),
            _ => None,
        }
    }
}

/// Only one catalog may be downloading or awaiting parent admission. A stop
/// clears future work but retains the current token until its outcome arrives.
#[derive(Default)]
pub(super) struct ImportQueue {
    running: bool,
    stopping: bool,
    pending: VecDeque<PickToken>,
    current: Option<PickToken>,
}

impl ImportQueue {
    pub(super) fn start(&mut self, tokens: Vec<PickToken>) -> bool {
        if self.running {
            return false;
        }
        self.running = true;
        self.stopping = false;
        self.pending = tokens.into();
        true
    }

    pub(super) fn is_running(&self) -> bool {
        self.running
    }

    pub(super) fn is_stopping(&self) -> bool {
        self.stopping
    }

    pub(super) fn current(&self) -> Option<PickToken> {
        self.current
    }

    pub(super) fn next(&mut self) -> Option<PickToken> {
        if !self.running || self.current.is_some() {
            return None;
        }
        self.current = self.pending.pop_front();
        self.current
    }

    pub(super) fn accepts(&self, token: PickToken) -> bool {
        self.running && self.current == Some(token)
    }

    pub(super) fn complete(&mut self, token: PickToken) -> bool {
        if !self.accepts(token) {
            return false;
        }
        self.current = None;
        true
    }

    pub(super) fn cancel(&mut self) {
        if self.running {
            self.stopping = true;
            self.pending.clear();
        }
    }

    /// Returns true once, for the parent's matching ImportFinished event.
    pub(super) fn finish(&mut self) -> bool {
        if self.running && self.current.is_none() && self.pending.is_empty() {
            self.running = false;
            return true;
        }
        false
    }
}

pub(super) fn same_selection(left: &CatalogOffer, right: &CatalogOffer) -> bool {
    left.identity() == right.identity()
        && left.version() == right.version()
        && left.sha256() == right.sha256()
        && left.bytes() == right.bytes()
}

pub(super) fn offer_title(offer: &CatalogOffer) -> String {
    match offer.identity().series() {
        Some(series) => format!("{} · {series}", offer.identity().system()),
        None => offer.identity().system().into(),
    }
}

/// Keep the original publisher ID for filtering, provenance and exact selection.
pub(super) fn publisher_name(provider: &str) -> String {
    match provider {
        "no_intro" | "no-intro" | "nointro" => "No-Intro".into(),
        "redump" => "Redump".into(),
        "tosec" => "TOSEC".into(),
        _ => provider.replace('_', " "),
    }
}

pub(super) fn matches_offer(offer: &CatalogOffer, query: &str, provider: Option<&str>) -> bool {
    if provider.is_some_and(|provider| provider != offer.identity().provider()) {
        return false;
    }
    if query.is_empty() {
        return true;
    }
    let searchable = format!(
        "{} {} {} {} {}",
        offer.identity().provider(),
        publisher_name(offer.identity().provider()),
        offer.identity().system(),
        offer.identity().series().unwrap_or_default(),
        offer.version(),
    )
    .to_lowercase();
    query
        .split_whitespace()
        .all(|word| searchable.contains(word))
}

pub(super) fn bytes_label(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024. * 1024.))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} bytes")
    }
}

#[cfg(test)]
mod tests {
    use super::{ImportQueue, PickTokens};

    #[test]
    fn late_result_cannot_complete_another_pick_or_a_new_attempt() {
        let mut tokens = PickTokens::default();
        let removed = tokens.next().unwrap();
        let replacement = tokens.next().unwrap();
        let mut queue = ImportQueue::default();
        assert!(queue.start(vec![removed, replacement]));
        assert_eq!(queue.next(), Some(removed));
        assert_eq!(queue.next(), None, "one result may be outstanding");
        assert!(!queue.complete(replacement));
        assert!(queue.complete(removed));
        assert_eq!(queue.next(), Some(replacement));
        assert!(
            !queue.complete(removed),
            "late completion must not advance replacement"
        );
        assert!(queue.complete(replacement));
        assert!(queue.finish());
        let retry = tokens.next().unwrap();
        assert!(queue.start(vec![retry]));
        assert_eq!(queue.next(), Some(retry));
        assert!(
            !queue.complete(replacement),
            "previous attempt cannot complete retry"
        );
    }

    #[test]
    fn stopping_waits_for_current_admission_and_finishes_once() {
        let mut tokens = PickTokens::default();
        let first = tokens.next().unwrap();
        let second = tokens.next().unwrap();
        let mut queue = ImportQueue::default();
        assert!(queue.start(vec![first, second]));
        assert_eq!(queue.next(), Some(first));
        queue.cancel();
        assert!(queue.is_running());
        assert!(queue.is_stopping());
        assert!(
            !queue.finish(),
            "parent remains blocked until current result"
        );
        assert!(
            queue.accepts(first),
            "an admitted current result remains authoritative"
        );
        assert!(queue.complete(first));
        assert_eq!(
            queue.next(),
            None,
            "stopped queue must not start second pick"
        );
        assert!(queue.finish());
        assert!(!queue.finish(), "one completion event per accepted import");
        assert!(!queue.is_running());
    }

    #[test]
    fn empty_import_finishes_without_retaining_the_parent_blocker() {
        let mut queue = ImportQueue::default();
        assert!(queue.start(Vec::new()));
        assert!(
            !queue.start(Vec::new()),
            "duplicate start must not replace active work"
        );
        assert_eq!(queue.next(), None);
        assert!(queue.finish());
        assert!(!queue.finish());
    }
}
