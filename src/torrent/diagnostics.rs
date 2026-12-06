//! Bounded failure observations, separate from download and recovery authority.

use std::fmt;
use std::io;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};

use super::batch_download::TorrentBatchState;

/// Observations at one shared torrent failure. Counters do not authorize a retry
/// or prove DAT verification. No paths, peer addresses or free-form engine data
/// are included; the result row still binds the exact reviewed source.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TorrentFailureDiagnostics {
    #[serde(deserialize_with = "read_info_hash")]
    pub info_hash: String,
    pub phase: TorrentBatchState,
    pub elapsed_ms: u64,
    /// None until the selected-file receive loop has started.
    pub no_progress_ms: Option<u64>,
    /// None when the failure boundary had no live engine observation.
    pub connected_peers: Option<u32>,
    pub seeders: Option<u32>,
    /// Received chunk payload this run, including duplicate/unverified chunks.
    /// This is not a unique-file or verified-output byte count.
    pub received_bytes: Option<u64>,
    /// Observed selected-member coverage from verified torrent pieces. This can
    /// include cache coverage and is distinct from subsequent DAT verification.
    pub verified_member_bytes: u64,
    pub selected_member_bytes: u64,
    pub selected_members: usize,
    pub unfinished_members: usize,
}

fn read_info_hash<'de, D: Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let value = String::deserialize(input)?;
    if value.len() != 40 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(serde::de::Error::custom(
            "Invalid torrent diagnostic identity",
        ));
    }
    Ok(value)
}

#[derive(Clone, Debug)]
struct TorrentFailure {
    cause: Arc<io::Error>,
    diagnostics: TorrentFailureDiagnostics,
}

impl fmt::Display for TorrentFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.cause.fmt(formatter)
    }
}

impl std::error::Error for TorrentFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.cause.as_ref())
    }
}

pub(crate) fn failure_diagnostics(error: &io::Error) -> Option<&TorrentFailureDiagnostics> {
    error
        .get_ref()?
        .downcast_ref::<TorrentFailure>()
        .map(|failure| &failure.diagnostics)
}

pub(super) fn with_diagnostics(
    error: io::Error,
    diagnostics: TorrentFailureDiagnostics,
) -> io::Error {
    // Preserve an earlier, more precise observation across teardown/fanout.
    if failure_diagnostics(&error).is_some() {
        return error;
    }
    io::Error::new(
        error.kind(),
        TorrentFailure {
            cause: Arc::new(error),
            diagnostics,
        },
    )
}

pub(crate) fn copy_error(error: &io::Error) -> io::Error {
    match error
        .get_ref()
        .and_then(|error| error.downcast_ref::<TorrentFailure>())
    {
        Some(failure) => io::Error::new(error.kind(), failure.clone()),
        None => io::Error::new(error.kind(), error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observation() -> TorrentFailureDiagnostics {
        TorrentFailureDiagnostics {
            info_hash: "a".repeat(40),
            phase: TorrentBatchState::FindingMetadata,
            elapsed_ms: 60_000,
            no_progress_ms: None,
            connected_peers: None,
            seeders: None,
            received_bytes: None,
            verified_member_bytes: 0,
            selected_member_bytes: 32,
            selected_members: 2,
            unfinished_members: 2,
        }
    }

    #[test]
    fn torrent_diagnostics_preserve_unknown_stats_without_serializing_engine_secrets()
    -> io::Result<()> {
        let original = with_diagnostics(
            io::Error::new(
                io::ErrorKind::TimedOut,
                "owned fixture: /private/path; peer 192.0.2.1; token=fixture-secret",
            ),
            observation(),
        );
        let copied = copy_error(&copy_error(&original));
        assert_eq!(copied.kind(), io::ErrorKind::TimedOut);
        let diagnostic = failure_diagnostics(&copied).expect("Fanout preserves observation");
        let encoded = serde_json::to_string(diagnostic)?;
        assert!(encoded.len() < 1024);
        for secret in ["/private/path", "192.0.2.1", "fixture-secret", "cause"] {
            assert!(!encoded.contains(secret), "Diagnostic leaked {secret}");
        }
        let value: serde_json::Value = serde_json::from_str(&encoded)?;
        assert_eq!(value["phase"], "finding_metadata");
        for field in [
            "no_progress_ms",
            "connected_peers",
            "seeders",
            "received_bytes",
        ] {
            assert!(value[field].is_null(), "Unknown {field} must stay unknown");
        }
        assert_eq!(
            serde_json::from_str::<TorrentFailureDiagnostics>(&encoded)?,
            *diagnostic
        );
        let later = TorrentFailureDiagnostics {
            elapsed_ms: 90_000,
            ..observation()
        };
        assert_eq!(
            failure_diagnostics(&with_diagnostics(copied, later)),
            Some(&observation()),
            "Teardown must not replace the failure-boundary observation"
        );
        Ok(())
    }

    #[test]
    fn torrent_diagnostics_reject_unbounded_identity_or_address_fields() -> io::Result<()> {
        let mut value = serde_json::to_value(observation())?;
        for bad in [
            "",
            "https://example.invalid/?token=fixture",
            &"a".repeat(41),
        ] {
            value["info_hash"] = serde_json::json!(bad);
            assert!(serde_json::from_value::<TorrentFailureDiagnostics>(value.clone()).is_err());
        }
        value["info_hash"] = serde_json::json!("a".repeat(40));
        value["peer_address"] = serde_json::json!("192.0.2.1");
        assert!(serde_json::from_value::<TorrentFailureDiagnostics>(value).is_err());
        Ok(())
    }
}
