#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ArchiveFormat {
    Zip,
    SevenZip,
}

impl ArchiveFormat {
    pub(crate) const ALL: [Self; 2] = [Self::Zip, Self::SevenZip];

    pub(crate) const fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::SevenZip => "7z",
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Zip => "ZIP",
            Self::SevenZip => "7z",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        let (_, extension) = name.rsplit_once('.')?;
        Self::ALL
            .into_iter()
            .find(|format| extension.eq_ignore_ascii_case(format.extension()))
    }

    /// A DAT can explicitly request the archive file itself.
    pub(crate) fn for_member(source_path: &str, rom_name: &str) -> Option<Self> {
        if Self::from_name(rom_name).is_some() {
            return None;
        }
        Self::from_name(source_path)
    }
}
