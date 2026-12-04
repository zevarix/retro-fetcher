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
    Minerva,
    EdgeEmu,
    HttpsManifests,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferCapability {
    InternetArchiveFile,
    GithubReleaseAsset,
    BitTorrentFile,
    EdgeEmuZip,
    CustomHttpsFile,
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
        "Sega Mega Drive / Genesis and Atari 2600, 5200, and 7800 collections",
        ItemSuggestions(
            "Use Suggest from DAT to review system collection membership and listing coverage.",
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
        coverage: "Approved v1 torrent files with DHT peer discovery. The desktop can share verified pieces.",
        availability: SourceAvailability::Available,
        discovery: None,
        transfer: Some(TransferCapability::BitTorrentFile),
    },
    catalog_entry(
        SourceId::PlanetEmu,
        ProviderId::PlanetEmu,
        "PlanetEmu",
        "Retro consoles, computers, and arcade",
        Deferred("The provider currently supports browser downloads only."),
    ),
    catalog_entry(
        SourceId::RomHustler,
        ProviderId::RomHustler,
        "RomHustler",
        "Retro consoles, handhelds, and arcade",
        Deferred("An authorized sample and supported transfer path still need qualification."),
    ),
    catalog_entry(
        SourceId::CoolRom,
        ProviderId::CoolRom,
        "CoolROM",
        "Retro consoles, handhelds, computers, and arcade",
        Deferred("An authorized sample and supported transfer path still need qualification."),
    ),
    catalog_entry(
        SourceId::RomsXisos,
        ProviderId::RomsXisos,
        "RomsXISOs",
        "Cartridge, disc, arcade, and computer systems",
        Deferred(
            "A reviewed public Drive file can use Custom HTTPS manifests. Direct catalog search needs qualification.",
        ),
    ),
    catalog_entry(
        SourceId::NoPayStation,
        ProviderId::NoPayStation,
        "NoPayStation",
        "PlayStation Vita, Mobile, PSP, PSX, PS3, and PS2 package links",
        Unsupported("An authorized PKG transfer with exact DAT verification has yet to qualify."),
    ),
    catalog_entry(
        SourceId::HShop,
        ProviderId::HShop,
        "hShop",
        "Nintendo 3DS",
        Unsupported("An authorized CIA transfer with exact DAT verification has yet to qualify."),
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
        Unavailable("The public catalog returned HTTP 403 during qualification."),
    ),
    catalog_entry(
        SourceId::RetroGameSets,
        ProviderId::RetroGameSets,
        "RetroGameSets",
        "Arcade, computer, and console collections",
        Deferred(
            "Open a public Internet Archive item link with Review URL in Plan. Direct catalog search and other linked hosts still need qualification.",
        ),
    ),
    catalog_entry(
        SourceId::StartGame,
        ProviderId::StartGame,
        "StartGame",
        "Listed No-Intro and Redump collections",
        Unavailable(
            "The catalog hostname did not resolve in the latest check. Hosted transfers still need qualification.",
        ),
    ),
    minerva_entry(
        SourceId::MinervaNoIntro,
        "MiNERVA No-Intro",
        "No-Intro cartridge, tape, and other sets",
    ),
    minerva_entry(
        SourceId::MinervaRedump,
        "MiNERVA Redump",
        "Optical disc listings. SBI transfers verified. Optical-disc transfers are still being qualified.",
    ),
    minerva_entry(
        SourceId::MinervaTosec,
        "MiNERVA TOSEC",
        "TOSEC computer, console, and disc sets",
    ),
    minerva_entry(
        SourceId::MinervaCustom,
        "MiNERVA custom directory",
        "A chosen directory in No-Intro, Redump, or TOSEC",
    ),
    catalog_entry(
        SourceId::Myrient,
        ProviderId::Myrient,
        "Myrient",
        "Former HTTP collection spanning many systems",
        Retired("Myrient ended its HTTP download service on 2026-03-31."),
    ),
    SourceDefinition {
        id: SourceId::EdgeEmu,
        provider: ProviderId::EdgeEmu,
        name: "EdgeEmu",
        coverage: "Public ZIP listings with individual DAT row review",
        availability: SourceAvailability::Available,
        discovery: Some(DiscoveryCapability::EdgeEmu),
        transfer: Some(TransferCapability::EdgeEmuZip),
    },
    catalog_entry(
        SourceId::OneFichier,
        ProviderId::OneFichier,
        "1fichier",
        "Hosted files linked from other catalogs",
        TransferOnly(
            "Use Custom HTTPS manifests for direct public shares with approved hosts. Browser-gated and account-token downloads still need qualification.",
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
    SourceDefinition {
        id: SourceId::CustomHttps,
        provider: ProviderId::Custom,
        name: "Custom HTTPS manifests",
        coverage: "Locally configured manifests with approved HTTPS hosts",
        availability: SourceAvailability::Available,
        discovery: Some(DiscoveryCapability::HttpsManifests),
        transfer: Some(TransferCapability::CustomHttpsFile),
    },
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

const fn minerva_entry(
    id: SourceId,
    name: &'static str,
    coverage: &'static str,
) -> SourceDefinition {
    SourceDefinition {
        discovery: Some(DiscoveryCapability::Minerva),
        ..catalog_entry(
            id,
            ProviderId::Minerva,
            name,
            coverage,
            SourceAvailability::Available,
        )
    }
}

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
