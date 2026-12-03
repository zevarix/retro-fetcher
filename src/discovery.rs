//! Ranks the evidence in ordered provider listings without reading file contents.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::io;

use crate::internet_archive::{ItemListing, ListedFile};
use crate::plan::Rom;

const MAX_AMBIGUITY_EXAMPLES: usize = 5;
const MAX_RAW_COMPARISONS: usize = 5_000_000;

pub(crate) struct CatalogMatches<'a> {
    items: Vec<ItemIndex<'a>>,
    remaining_raw_comparisons: usize,
}

pub(crate) enum Match<'a> {
    Candidate {
        item_id: &'a str,
        file: &'a ListedFile,
        evidence: Evidence,
    },
    Ambiguous {
        item_id: &'a str,
        evidence: Evidence,
        total: usize,
        examples: Vec<&'a ListedFile>,
    },
    Unresolved,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Evidence {
    RomZip,
    SetZip,
    Name,
    NameAndSize,
    Md5,
    Sha1,
}

impl Evidence {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::RomZip => "ZIP name matches ROM stem",
            Self::SetZip => "ZIP name matches set",
            Self::Name => "filename match",
            Self::NameAndSize => "filename and listing size match",
            Self::Md5 => "listing MD5 matches",
            Self::Sha1 => "listing SHA-1 matches",
        }
    }
}

impl<'a> CatalogMatches<'a> {
    pub(crate) fn new(listings: &'a [ItemListing]) -> Self {
        Self {
            items: listings.iter().map(ItemIndex::new).collect(),
            remaining_raw_comparisons: MAX_RAW_COMPARISONS,
        }
    }

    pub(crate) fn find(&mut self, set_name: &str, rom: &Rom) -> io::Result<Match<'a>> {
        let name = basename(&rom.name).to_ascii_lowercase();
        let sha1 = rom.hashes.sha1.as_deref().map(str::to_ascii_lowercase);
        let md5 = rom.hashes.md5.as_deref().map(str::to_ascii_lowercase);
        let set_zip = format!("{}.zip", set_name.to_ascii_lowercase());
        let stem = name
            .rsplit_once('.')
            .filter(|(stem, _)| !stem.is_empty())
            .map_or(name.as_str(), |(stem, _)| stem);
        let rom_zip = format!("{stem}.zip");

        for item in &self.items {
            let raw = item.find_raw(
                rom,
                &name,
                sha1.as_deref(),
                md5.as_deref(),
                &mut self.remaining_raw_comparisons,
            )?;
            if let Some(found) = raw {
                return Ok(found);
            }
            if !name.ends_with(".zip")
                && let Some(found) = item.find_zip(&set_zip, &rom_zip)
            {
                return Ok(found);
            }
        }
        Ok(Match::Unresolved)
    }
}

struct ItemIndex<'a> {
    item_id: &'a str,
    names: HashMap<String, Vec<&'a ListedFile>>,
    sha1: HashMap<&'a str, Vec<&'a ListedFile>>,
    md5: HashMap<&'a str, Vec<&'a ListedFile>>,
}

impl<'a> ItemIndex<'a> {
    fn new(listing: &'a ItemListing) -> Self {
        let mut index = Self {
            item_id: &listing.item_id,
            names: HashMap::new(),
            sha1: HashMap::new(),
            md5: HashMap::new(),
        };
        for file in &listing.files {
            let name = basename(&file.path).to_ascii_lowercase();
            index.names.entry(name).or_default().push(file);
            if let Some(digest) = &file.sha1 {
                index.sha1.entry(digest).or_default().push(file);
            }
            if let Some(digest) = &file.md5 {
                index.md5.entry(digest).or_default().push(file);
            }
        }
        index
    }

    fn find_raw(
        &self,
        rom: &Rom,
        name: &str,
        sha1: Option<&str>,
        md5: Option<&str>,
        remaining_raw_comparisons: &mut usize,
    ) -> io::Result<Option<Match<'a>>> {
        let expects_zip_file = name.ends_with(".zip");
        for (digest, index, evidence) in [
            (sha1, &self.sha1, Evidence::Sha1),
            (md5, &self.md5, Evidence::Md5),
        ] {
            let Some(files) = digest.and_then(|digest| index.get(digest)) else {
                continue;
            };
            charge_raw_comparisons(remaining_raw_comparisons, files.len())?;
            let candidates = files
                .iter()
                .copied()
                .filter(|file| expects_zip_file || !has_zip_extension(&file.path))
                .filter(|file| compatible_raw_file(rom, file))
                .map(|file| (file, evidence));
            if let Some(found) = best_match(self.item_id, candidates) {
                return Ok(Some(found));
            }
        }

        let Some(files) = self.names.get(name) else {
            return Ok(None);
        };
        charge_raw_comparisons(remaining_raw_comparisons, files.len())?;
        let candidates = files
            .iter()
            .copied()
            .filter(|file| compatible_raw_file(rom, file))
            .map(|file| {
                let evidence = if rom.size.is_some() && rom.size == file.size {
                    Evidence::NameAndSize
                } else {
                    Evidence::Name
                };
                (file, evidence)
            });
        Ok(best_match(self.item_id, candidates))
    }

    fn find_zip(&self, set_zip: &str, rom_zip: &str) -> Option<Match<'a>> {
        // A listing describes the ZIP container. Review its members after transfer.
        let (files, evidence) = if let Some(files) = self.names.get(set_zip) {
            (files, Evidence::SetZip)
        } else {
            (self.names.get(rom_zip)?, Evidence::RomZip)
        };
        match files.as_slice() {
            [] => None,
            [file] => Some(Match::Candidate {
                item_id: self.item_id,
                file,
                evidence,
            }),
            files => Some(Match::Ambiguous {
                item_id: self.item_id,
                evidence,
                total: files.len(),
                examples: files.iter().take(MAX_AMBIGUITY_EXAMPLES).copied().collect(),
            }),
        }
    }
}

fn charge_raw_comparisons(remaining: &mut usize, count: usize) -> io::Result<()> {
    *remaining = remaining.checked_sub(count).ok_or_else(|| {
        io::Error::other(
            "This search exceeds the raw candidate comparison limit. Choose fewer sources or split the DAT.",
        )
    })?;
    Ok(())
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn has_zip_extension(path: &str) -> bool {
    path.as_bytes()
        .last_chunk::<4>()
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".zip"))
}

fn compatible_raw_file(rom: &Rom, file: &ListedFile) -> bool {
    let size_conflicts =
        matches!((rom.size, file.size), (Some(expected), Some(listed)) if expected != listed);
    !size_conflicts
        && [
            (rom.hashes.sha1.as_deref(), file.sha1.as_deref()),
            (rom.hashes.md5.as_deref(), file.md5.as_deref()),
            (rom.hashes.crc32.as_deref(), file.crc32.as_deref()),
        ]
        .into_iter()
        .all(|(expected, listed)| match (expected, listed) {
            (Some(expected), Some(listed)) => expected.eq_ignore_ascii_case(listed),
            _ => true,
        })
}

fn best_match<'a>(
    item_id: &'a str,
    mut candidates: impl Iterator<Item = (&'a ListedFile, Evidence)>,
) -> Option<Match<'a>> {
    let (mut best_file, mut best_evidence) = candidates.next()?;
    let mut total = 1;
    let mut examples = Vec::new();
    for (file, evidence) in candidates {
        match evidence.cmp(&best_evidence) {
            Ordering::Greater => {
                best_file = file;
                best_evidence = evidence;
                total = 1;
                examples.clear();
            }
            Ordering::Equal => {
                total += 1;
                if examples.is_empty() {
                    examples.push(best_file);
                }
                if examples.len() < MAX_AMBIGUITY_EXAMPLES {
                    examples.push(file);
                }
            }
            Ordering::Less => {}
        }
    }
    if total == 1 {
        Some(Match::Candidate {
            item_id,
            file: best_file,
            evidence: best_evidence,
        })
    } else {
        Some(Match::Ambiguous {
            item_id,
            evidence: best_evidence,
            total,
            examples,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Hashes;

    const SHA1: &str = "0123456789abcdef0123456789abcdef01234567";
    const MD5: &str = "0123456789abcdef0123456789abcdef";

    fn rom() -> Rom {
        Rom {
            name: "game.rom".into(),
            size: Some(8),
            hashes: Hashes {
                sha1: Some(SHA1.to_ascii_uppercase()),
                md5: Some(MD5.into()),
                crc32: Some("12345678".into()),
                sha256: None,
            },
            merge: None,
            status: None,
            source: None,
        }
    }

    fn file(path: &str, size: Option<u64>) -> ListedFile {
        ListedFile {
            path: path.into(),
            size,
            md5: None,
            sha1: None,
            crc32: None,
        }
    }

    #[test]
    fn listing_sha1_can_resolve_a_renamed_file_before_a_name_match() -> io::Result<()> {
        let mut renamed = file("folder/New name.rom", Some(8));
        renamed.sha1 = Some(SHA1.into());
        let listings = [ItemListing {
            item_id: "one".into(),
            files: vec![file("game.rom", Some(8)), renamed],
        }];
        let mut matches = CatalogMatches::new(&listings);

        assert!(matches!(
            matches.find("Set", &rom())?,
            Match::Candidate { item_id: "one", file, evidence: Evidence::Sha1 }
                if file.path == "folder/New name.rom"
        ));
        Ok(())
    }

    #[test]
    fn first_compatible_item_has_priority_over_later_evidence() -> io::Result<()> {
        let mut later = file("other.rom", Some(8));
        later.md5 = Some(MD5.into());
        let listings = [
            ItemListing {
                item_id: "first".into(),
                files: vec![file("nested/Game.ROM", None)],
            },
            ItemListing {
                item_id: "second".into(),
                files: vec![later],
            },
        ];
        let mut matches = CatalogMatches::new(&listings);

        assert!(matches!(
            matches.find("Set", &rom())?,
            Match::Candidate {
                item_id: "first",
                evidence: Evidence::Name,
                ..
            }
        ));
        Ok(())
    }

    #[test]
    fn skips_conflicting_raw_files_and_uses_zip_listing_evidence() -> io::Result<()> {
        let mut conflicting = file("game.rom", Some(8));
        conflicting.sha1 = Some(SHA1.into());
        conflicting.crc32 = Some("00000000".into());
        let listings = [ItemListing {
            item_id: "one".into(),
            files: vec![
                conflicting,
                file("other/game.rom", Some(9)),
                file("Set.zip", Some(1000)),
            ],
        }];
        let mut matches = CatalogMatches::new(&listings);

        assert!(matches!(
            matches.find("Set", &rom())?,
            Match::Candidate { file, evidence: Evidence::SetZip, .. }
                if file.path == "Set.zip"
        ));
        assert!(matches!(
            matches.find("Other Set", &rom())?,
            Match::Unresolved
        ));
        Ok(())
    }

    #[test]
    fn reports_ties_and_limits_cumulative_candidate_comparisons() -> io::Result<()> {
        let listings = [ItemListing {
            item_id: "one".into(),
            files: (0..7)
                .map(|folder| file(&format!("folder{folder}/game.rom"), Some(8)))
                .collect(),
        }];
        let mut matches = CatalogMatches::new(&listings);
        matches.remaining_raw_comparisons = 7;

        match matches.find("Set", &rom())? {
            Match::Ambiguous {
                item_id,
                evidence,
                total,
                examples,
            } => {
                assert_eq!(item_id, "one");
                assert_eq!(evidence, Evidence::NameAndSize);
                assert_eq!(total, 7);
                assert_eq!(examples.len(), MAX_AMBIGUITY_EXAMPLES);
                assert_eq!(examples[0].path, "folder0/game.rom");
            }
            _ => panic!("expected ambiguous listing"),
        }
        let Err(error) = matches.find("Set", &rom()) else {
            panic!("expected candidate comparison limit");
        };
        assert!(
            error
                .to_string()
                .contains("Choose fewer sources or split the DAT")
        );
        Ok(())
    }

    #[test]
    fn expected_zip_file_can_match_a_renamed_archive_by_its_own_digest() -> io::Result<()> {
        let mut renamed = file("folder/renamed.ZIP", Some(8));
        renamed.sha1 = Some(SHA1.into());
        let listings = [ItemListing {
            item_id: "one".into(),
            files: vec![renamed, file("expected.zip", Some(8))],
        }];
        let mut matches = CatalogMatches::new(&listings);
        let mut expected = rom();
        expected.name = "expected.zip".into();

        assert!(matches!(
            matches.find("Set", &expected)?,
            Match::Candidate { file, evidence: Evidence::Sha1, .. }
                if file.path == "folder/renamed.ZIP"
        ));
        expected.hashes = Hashes::default();
        assert!(matches!(
            matches.find("Set", &expected)?,
            Match::Candidate { file, evidence: Evidence::NameAndSize, .. }
                if file.path == "expected.zip"
        ));
        assert!(matches!(matches.find("Set", &rom())?, Match::Unresolved));
        Ok(())
    }
}
