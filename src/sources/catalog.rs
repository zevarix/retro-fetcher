//! Sources assessed for this release. Availability describes Retro Fetcher's adapter.

use serde::{Deserialize, Serialize};

/// Stable identity of the upstream provider or local comparison workflow.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    InternetArchive,
    Github,
    BitTorrent,
    PlanetEmu,
    RomHustler,
    CoolRom,
    RomsXisos,
    NoPayStation,
    HShop,
    VimmsLair,
    LolRoms,
    RetroGameSets,
    StartGame,
    Minerva,
    Myrient,
    EdgeEmu,
    OneFichier,
    Debrid,
    Custom,
    LocalChecksum,
    RomGoGetter,
}

/// Stable identity of one independently configurable discovery or transfer source.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceId {
    InternetArchiveItems,
    InternetArchiveSearch,
    InternetArchiveTargeted,
    GithubReleases,
    BitTorrentMagnet,
    PlanetEmu,
    RomHustler,
    CoolRom,
    RomsXisos,
    NoPayStation,
    HShop,
    VimmsLair,
    LolRoms,
    RetroGameSets,
    StartGame,
    MinervaNoIntro,
    MinervaRedump,
    MinervaTosec,
    MinervaCustom,
    Myrient,
    EdgeEmu,
    OneFichier,
    Debrid,
    CustomHttps,
    LocalChecksum,
    RomGoGetterDirectory,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiscoveryCapability {
    InternetArchiveItems,
    GithubReleases,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferCapability {
    InternetArchiveFile,
    GithubReleaseAsset,
    BitTorrentFile,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceAvailability {
    Available,
    Deferred(&'static str),
    Eligible(&'static str),
    ItemSuggestions(&'static str),
    Unsupported(&'static str),
    TransferOnly(&'static str),
    Unavailable(&'static str),
    Retired(&'static str),
    Reference(&'static str),
}

impl SourceAvailability {
    pub fn is_available(self) -> bool {
        self == Self::Available
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Available => "Available",
            Self::Deferred(_) => "Deferred",
            Self::Eligible(_) => "Pending adapter",
            Self::ItemSuggestions(_) => "Item suggestions",
            Self::Unsupported(_) => "Unsupported",
            Self::TransferOnly(_) => "Transfer only",
            Self::Unavailable(_) => "Unavailable",
            Self::Retired(_) => "Retired",
            Self::Reference(_) => "Reference",
        }
    }

    pub fn reason(self) -> Option<&'static str> {
        match self {
            Self::Available => None,
            Self::Deferred(reason)
            | Self::Eligible(reason)
            | Self::ItemSuggestions(reason)
            | Self::Unsupported(reason)
            | Self::TransferOnly(reason)
            | Self::Unavailable(reason)
            | Self::Retired(reason)
            | Self::Reference(reason) => Some(reason),
        }
    }
}

pub struct SourceDefinition {
    pub id: SourceId,
    pub provider: ProviderId,
    pub name: &'static str,
    pub coverage: &'static str,
    pub availability: SourceAvailability,
    pub discovery: Option<DiscoveryCapability>,
    pub transfer: Option<TransferCapability>,
}

impl SourceId {
    pub fn definition(self) -> &'static SourceDefinition {
        SOURCE_CATALOG
            .iter()
            .find(|source| source.id == self)
            .expect("every source ID has a catalog entry")
    }
}

use SourceAvailability::{
    Deferred, ItemSuggestions, Reference, Retired, TransferOnly, Unavailable, Unsupported,
};

pub const SOURCE_CATALOG: &[SourceDefinition] = &[
    SourceDefinition {
        id: SourceId::InternetArchiveItems,
        provider: ProviderId::InternetArchive,
        name: "Internet Archive user-supplied items",
        coverage: "Systems in the public items you select",
        availability: SourceAvailability::Available,
        discovery: Some(DiscoveryCapability::InternetArchiveItems),
        transfer: Some(TransferCapability::InternetArchiveFile),
    },
    catalog_entry(
        SourceId::InternetArchiveSearch,
        ProviderId::InternetArchive,
        "Internet Archive general search",
        "Public item metadata across systems",
        ItemSuggestions(
            "Use Suggest items in Plan to review public item listings before searching their files.",
        ),
    ),
    catalog_entry(
        SourceId::InternetArchiveTargeted,
        ProviderId::InternetArchive,
        "Internet Archive targeted system catalogs",
        "System-scoped items, including PlayStation, No-Intro, and Redump collections",
        ItemSuggestions(
            "Suggest items in Plan uses DAT catalog and system terms. Review the selected public item before searching.",
        ),
    ),
    SourceDefinition {
        id: SourceId::GithubReleases,
        provider: ProviderId::Github,
        name: "GitHub Releases",
        coverage: "Standalone files in the public releases you select",
        availability: SourceAvailability::Available,
        discovery: Some(DiscoveryCapability::GithubReleases),
        transfer: Some(TransferCapability::GithubReleaseAsset),
    },
    SourceDefinition {
        id: SourceId::BitTorrentMagnet,
        provider: ProviderId::BitTorrent,
        name: "BitTorrent magnet links",
        coverage: "Approved v1 torrent files. Contacts peers with upload disabled.",
        availability: SourceAvailability::Available,
        discovery: None,
        transfer: Some(TransferCapability::BitTorrentFile),
    },
    catalog_entry(
        SourceId::PlanetEmu,
        ProviderId::PlanetEmu,
        "PlanetEmu",
        "Retro consoles, computers, and arcade",
        Deferred("Provider download controls and an authorized package still need qualification."),
    ),
    catalog_entry(
        SourceId::RomHustler,
        ProviderId::RomHustler,
        "RomHustler",
        "Retro consoles, handhelds, and arcade",
        Deferred("Guest transfer and an authorized ZIP still need qualification."),
    ),
    catalog_entry(
        SourceId::CoolRom,
        ProviderId::CoolRom,
        "CoolROM",
        "Retro consoles, handhelds, computers, and arcade",
        Deferred("Provider tokens and an authorized download still need qualification."),
    ),
    catalog_entry(
        SourceId::RomsXisos,
        ProviderId::RomsXisos,
        "RomsXISOs",
        "Cartridge, disc, arcade, and computer systems",
        Deferred("Linked hosts, packaging, and an authorized download still need qualification."),
    ),
    catalog_entry(
        SourceId::NoPayStation,
        ProviderId::NoPayStation,
        "NoPayStation",
        "PlayStation Vita, Mobile, PSP, PSX, PS3, and PS2 package links",
        Unsupported(
            "PlayStation packages require an entitlement workflow outside the supported DAT path.",
        ),
    ),
    catalog_entry(
        SourceId::HShop,
        ProviderId::HShop,
        "hShop",
        "Nintendo 3DS",
        Unsupported(
            "3DS CIA packages and the installation workflow fall outside the supported DAT path.",
        ),
    ),
    catalog_entry(
        SourceId::VimmsLair,
        ProviderId::VimmsLair,
        "Vimm's Lair",
        "Retro consoles and handhelds",
        Deferred("Selectable media and an authorized transfer still need qualification."),
    ),
    catalog_entry(
        SourceId::LolRoms,
        ProviderId::LolRoms,
        "LoLROMs",
        "Computers, arcade, consoles, and handhelds",
        Unavailable(
            "The catalog blocked direct access during qualification. Its hosted 7z route needs an authorized transfer sample.",
        ),
    ),
    catalog_entry(
        SourceId::RetroGameSets,
        ProviderId::RetroGameSets,
        "RetroGameSets",
        "Arcade, computer, and console collections",
        Deferred("This catalog needs a qualified file host route and an authorized pack."),
    ),
    catalog_entry(
        SourceId::StartGame,
        ProviderId::StartGame,
        "StartGame",
        "Listed No-Intro and Redump collections",
        Unavailable(
            "The catalog returned a service error. Hosted transfer still needs qualification.",
        ),
    ),
    catalog_entry(
        SourceId::MinervaNoIntro,
        ProviderId::Minerva,
        "MiNERVA No-Intro",
        "No-Intro cartridge and other DAT sets",
        Deferred("The peer-to-peer transport has yet to qualify for the built-in queue."),
    ),
    catalog_entry(
        SourceId::MinervaRedump,
        ProviderId::Minerva,
        "MiNERVA Redump",
        "Redump optical disc sets",
        Deferred("The peer-to-peer transport has yet to qualify for the built-in queue."),
    ),
    catalog_entry(
        SourceId::MinervaTosec,
        ProviderId::Minerva,
        "MiNERVA TOSEC",
        "TOSEC computer, console, and disc sets",
        Deferred("The peer-to-peer transport has yet to qualify for the built-in queue."),
    ),
    catalog_entry(
        SourceId::MinervaCustom,
        ProviderId::Minerva,
        "MiNERVA custom catalogs",
        "Scope depends on the selected collection",
        Deferred("Custom catalogs and the peer-to-peer transport still require qualification."),
    ),
    catalog_entry(
        SourceId::Myrient,
        ProviderId::Myrient,
        "Myrient",
        "Former HTTP collection spanning many systems",
        Retired("Myrient ended its HTTP download service on 2026-03-31."),
    ),
    catalog_entry(
        SourceId::EdgeEmu,
        ProviderId::EdgeEmu,
        "EdgeEmu",
        "Arcade, computers, consoles, and handhelds",
        Deferred("Provider limits and an authorized file transfer still need qualification."),
    ),
    catalog_entry(
        SourceId::OneFichier,
        ProviderId::OneFichier,
        "1fichier legacy gateway",
        "Hosted files linked from other catalogs",
        TransferOnly(
            "1fichier supplies hosted links for other catalogs. A transfer route still needs qualification.",
        ),
    ),
    catalog_entry(
        SourceId::Debrid,
        ProviderId::Debrid,
        "AllDebrid and Real-Debrid",
        "Optional file-host transfer services",
        Deferred(
            "These account-backed transfer services fall outside the supported public routes.",
        ),
    ),
    catalog_entry(
        SourceId::CustomHttps,
        ProviderId::Custom,
        "Custom HTTPS sources",
        "Systems depend on the catalog you supply",
        Deferred(
            "Arbitrary HTTP catalogs, credentials, and transfer endpoints have yet to qualify.",
        ),
    ),
    catalog_entry(
        SourceId::LocalChecksum,
        ProviderId::LocalChecksum,
        "Local checksum lookup",
        "Systems present in the local checksum index",
        Reference("The comparator's local lookup matches metadata without a remote transfer."),
    ),
    catalog_entry(
        SourceId::RomGoGetterDirectory,
        ProviderId::RomGoGetter,
        "RomGoGetter local directory",
        "Systems present in local directories",
        Reference("Use Retro Distro to review files you already have on disk."),
    ),
];

const fn catalog_entry(
    id: SourceId,
    provider: ProviderId,
    name: &'static str,
    coverage: &'static str,
    availability: SourceAvailability,
) -> SourceDefinition {
    SourceDefinition {
        id,
        provider,
        name,
        coverage,
        availability,
        discovery: None,
        transfer: None,
    }
}
