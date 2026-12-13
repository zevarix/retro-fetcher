//! Typed, redacted outcomes for provider discovery.

use std::error::Error;
use std::fmt;
use std::io;

use crate::sources::SourceId;

/// Work performed by a source request. Cached matching does not emit these phases.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiscoverySourcePhase {
    Listing,
    Lookup,
    TorrentMetadata,
}

impl DiscoverySourcePhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::TorrentMetadata => "Reading torrent metadata",
            Self::Listing => "Reading listing",
            Self::Lookup => "Looking up candidates",
        }
    }
}

/// How much of discovery was completed for a row without a chosen source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnresolvedDiscovery {
    Unchecked,
    /// The bounded provider pass ended before this row could be resolved.
    Deferred,
    NoMatch,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DiscoveryProblem {
    TimedOut,
    CertificateValidation,
    RetryLater,
    SearchLimit,
    IncompleteListing,
    Unavailable,
}

impl DiscoveryProblem {
    pub fn label(self) -> &'static str {
        match self {
            Self::TimedOut => "Connection timed out",
            Self::CertificateValidation => "TLS certificate validation failed",
            Self::RetryLater => "Rate limit or temporary outage — retry later",
            Self::SearchLimit => "Batch request, time, or comparison limit reached",
            Self::IncompleteListing => "Incomplete or conflicting catalog listing",
            Self::Unavailable => "Source could not be checked",
        }
    }

    pub(crate) fn from_error(error: &io::Error) -> Self {
        if certificate_context(error).is_some() {
            return Self::CertificateValidation;
        }
        match error.kind() {
            io::ErrorKind::TimedOut => Self::TimedOut,
            io::ErrorKind::WouldBlock => Self::RetryLater,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DiscoveryDiagnostic {
    pub source: SourceId,
    pub problem: DiscoveryProblem,
}

#[derive(Debug)]
struct CertificateContext(String);

impl fmt::Display for CertificateContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for CertificateContext {}

pub(crate) fn certificate_error(kind: io::ErrorKind, context: String) -> io::Error {
    io::Error::new(kind, CertificateContext(context))
}

fn certificate_context(error: &io::Error) -> Option<&CertificateContext> {
    error.get_ref()?.downcast_ref()
}

/// Copy a cached failure without losing its safe certificate classification.
pub(crate) fn copy_catalog_error(error: &io::Error) -> io::Error {
    match certificate_context(error) {
        Some(context) => certificate_error(error.kind(), context.0.clone()),
        None => io::Error::new(error.kind(), error.to_string()),
    }
}

pub(crate) fn is_certificate_error(error: &ureq::Error) -> bool {
    // A Rustls handshake can surface as an io::Error through complete_io.
    let tls = match error {
        ureq::Error::Rustls(error) => Some(error),
        ureq::Error::Io(error) => error.get_ref().and_then(|cause| cause.downcast_ref()),
        _ => None,
    };
    matches!(tls, Some(rustls::Error::InvalidCertificate(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn certificate_failure_survives_io_wrapping_and_the_catalog_cache() {
        let invalid = rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer);
        let http = ureq::Error::Io(io::Error::new(io::ErrorKind::InvalidData, invalid));
        assert!(is_certificate_error(&http));
        let safe = certificate_error(
            io::ErrorKind::Other,
            "Test source certificate failed".into(),
        );
        assert_eq!(
            DiscoveryProblem::from_error(&copy_catalog_error(&safe)),
            DiscoveryProblem::CertificateValidation
        );
        let unrelated = io::Error::new(io::ErrorKind::InvalidData, "invalid peer certificate");
        assert_eq!(
            DiscoveryProblem::from_error(&unrelated),
            DiscoveryProblem::Unavailable
        );
    }
}
