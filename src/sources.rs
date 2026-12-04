//! Built-in source adapter capabilities and local search preferences.
//!
//! Source definitions describe the discovery and transfer operations available to
//! the shared plan review and download queue used by the desktop and CLI.

use std::io;

mod catalog;
mod preferences;

pub use crate::github_releases::GithubReleaseScope;
pub use catalog::{
    DiscoveryCapability, ProviderId, SourceAvailability, SourceDefinition, SourceId,
    TransferCapability,
};
pub(crate) use preferences::DiscoveryRoute;
pub use preferences::{SharingSettings, SourcePreferences};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceReview {
    Disabled,
    Unavailable,
    NeedsAccess,
    Changed,
    MissingManifest,
    CouldNotCheck,
    CheckPending,
}

impl SourceReview {
    pub(crate) fn from_listing_error(kind: io::ErrorKind) -> Self {
        match kind {
            io::ErrorKind::PermissionDenied => Self::NeedsAccess,
            io::ErrorKind::NotFound => Self::Unavailable,
            _ => Self::CouldNotCheck,
        }
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::Disabled => "The saved source is disabled in Sources.",
            Self::Unavailable => "The saved file is missing from the listing or requires access.",
            Self::NeedsAccess => {
                "The saved source requires access. This adapter uses public files."
            }
            Self::Changed => "The current listing does not confirm the saved file identity.",
            Self::MissingManifest => "Configure the local HTTPS manifest for this saved file.",
            Self::CouldNotCheck => {
                "The current listing could not be checked. See Activity for details."
            }
            Self::CheckPending => {
                "This saved file has not been checked yet. Check the next saved sources."
            }
        }
    }
}
