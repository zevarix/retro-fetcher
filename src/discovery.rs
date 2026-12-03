//! Ranks the evidence in ordered provider listings without reading file contents.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::io;

use serde::{Deserialize, Serialize};

use crate::internet_archive::{ItemListing, ListedFile};
use crate::package::ArchiveFormat;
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

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Evidence {
    RomPackage,
    SetPackage,
    Name,
    NameAndSize,
    Md5,
    Sha1,
}

impl Evidence {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::RomPackage => "package name matches ROM stem",
            Self::SetPackage => "package name matches set",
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
        let stem = name
            .rsplit_once('.')
            .filter(|(stem, _)| !stem.is_empty())
            .map_or(name.as_str(), |(stem, _)| stem);
        let standalone_format = ArchiveFormat::from_name(&name);
        let set_packages = package_names(&set_name.to_ascii_lowercase(), standalone_format);
        let rom_packages = package_names(stem, standalone_format);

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
            if let Some(found) = item.find_package(&set_packages, &rom_packages) {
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
                .filter(|file| ArchiveFormat::for_member(&file.path, name).is_none())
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

    fn find_package(
        &self,
        set_packages: &[Option<String>; ArchiveFormat::ALL.len()],
        rom_packages: &[Option<String>; ArchiveFormat::ALL.len()],
    ) -> Option<Match<'a>> {
        // The listing describes the package, so its size and hashes do not describe the ROM.
        for (names, evidence) in [
            (set_packages, Evidence::SetPackage),
            (rom_packages, Evidence::RomPackage),
        ] {
            let files = names.each_ref().map(|name| {
                name.as_ref()
                    .and_then(|name| self.names.get(name))
                    .map_or(&[][..], Vec::as_slice)
            });
            let total = files.iter().map(|files| files.len()).sum::<usize>();
            let mut candidates = files.into_iter().flatten().copied();
            if let Some(file) = candidates.next() {
                return if total == 1 {
                    Some(Match::Candidate {
                        item_id: self.item_id,
                        file,
                        evidence,
                    })
                } else {
                    let examples = std::iter::once(file)
                        .chain(candidates)
                        .take(MAX_AMBIGUITY_EXAMPLES)
                        .collect();
                    Some(Match::Ambiguous {
                        item_id: self.item_id,
                        evidence,
                        total,
                        examples,
                    })
                };
            }
        }
        None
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

fn package_names(
    stem: &str,
    standalone_format: Option<ArchiveFormat>,
) -> [Option<String>; ArchiveFormat::ALL.len()] {
    ArchiveFormat::ALL.map(|format| {
        (Some(format) != standalone_format).then(|| format!("{stem}.{}", format.extension()))
    })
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
            skipped: false,
            evidence: None,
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
            Match::Candidate { file, evidence: Evidence::SetPackage, .. }
                if file.path == "Set.zip"
        ));
        assert!(matches!(
            matches.find("Other Set", &rom())?,
            Match::Unresolved
        ));
        Ok(())
    }

    #[test]
    fn finds_seven_zip_candidates_by_name_despite_different_transfer_identity() -> io::Result<()> {
        let mut package = file("nested/GAME.7Z", Some(1000));
        package.md5 = Some("0".repeat(32));
        package.sha1 = Some("0".repeat(40));
        let mut wrong_name = file("unrelated.7z", Some(8));
        wrong_name.sha1 = Some(SHA1.into());
        let listings = [ItemListing {
            item_id: "one".into(),
            files: vec![package, wrong_name],
        }];
        let mut matches = CatalogMatches::new(&listings);

        for (set, expected) in [
            ("Game", Evidence::SetPackage),
            ("Other", Evidence::RomPackage),
        ] {
            assert!(matches!(
                matches.find(set, &rom())?,
                Match::Candidate { file, evidence, .. }
                    if file.path == "nested/GAME.7Z" && evidence == expected
            ));
        }
        Ok(())
    }

    #[test]
    fn leaves_equally_ranked_zip_and_seven_zip_candidates_for_review() -> io::Result<()> {
        let listings = [ItemListing {
            item_id: "one".into(),
            files: vec![file("Set.zip", Some(1000)), file("Set.7z", Some(900))],
        }];
        let mut matches = CatalogMatches::new(&listings);

        assert!(matches!(
            matches.find("Set", &rom())?,
            Match::Ambiguous { evidence: Evidence::SetPackage, total: 2, examples, .. }
                if examples.iter().map(|file| file.path.as_str()).eq(["Set.zip", "Set.7z"])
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
    fn discovers_cross_format_archive_members_by_set_or_stem() -> io::Result<()> {
        for (member_ext, package_ext) in [("7z", "zip"), ("zip", "7z")] {
            let mut member = rom();
            member.name = format!("game.{member_ext}");
            let set_package = format!("Set.{package_ext}");
            let rom_package = format!("Game.{package_ext}");
            let mut unrelated = file(&format!("other.{package_ext}"), member.size);
            unrelated.sha1 = Some(SHA1.into());
            let listings = [ItemListing {
                item_id: "one".into(),
                files: vec![
                    unrelated,
                    file(&set_package, Some(1000)),
                    file(&rom_package, Some(1000)),
                    file(&format!("Set.{member_ext}"), Some(1000)),
                ],
            }];
            let mut matches = CatalogMatches::new(&listings);

            assert!(matches!(
                matches.find("Set", &member)?,
                Match::Candidate { file, evidence: Evidence::SetPackage, .. }
                    if file.path == set_package
            ));
            assert!(matches!(
                matches.find("Unlisted set", &member)?,
                Match::Candidate { file, evidence: Evidence::RomPackage, .. }
                    if file.path == rom_package
            ));
        }
        Ok(())
    }

    #[test]
    fn dat_can_request_the_archive_itself() -> io::Result<()> {
        for (suffix, uppercase) in [("zip", "ZIP"), ("7z", "7Z")] {
            let renamed_path = format!("folder/renamed.{uppercase}");
            let expected_path = format!("expected.{suffix}");
            let mut renamed = file(&renamed_path, Some(8));
            renamed.sha1 = Some(SHA1.into());
            let listings = [ItemListing {
                item_id: "one".into(),
                files: vec![renamed, file(&expected_path, Some(8))],
            }];
            let mut matches = CatalogMatches::new(&listings);
            let mut expected = rom();
            expected.name = expected_path.clone();

            assert!(matches!(
                matches.find("Set", &expected)?,
                Match::Candidate { file, evidence: Evidence::Sha1, .. }
                    if file.path == renamed_path
            ));
            expected.hashes = Hashes::default();
            assert!(matches!(
                matches.find("Set", &expected)?,
                Match::Candidate { file, evidence: Evidence::NameAndSize, .. }
                    if file.path == expected_path
            ));
            assert!(matches!(matches.find("Set", &rom())?, Match::Unresolved));
        }
        Ok(())
    }
}
