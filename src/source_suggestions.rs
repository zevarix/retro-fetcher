//! Read-only evidence for choosing public Internet Archive item scopes.

use std::io::{self, Write};

use crate::discovery::{CatalogMatches, Evidence, Match};
use crate::internet_archive::{
    InspectedItem, InternetArchive, ItemIdentity, ItemListing, MAX_SEARCH_ITEM_ID_BYTES,
    MAX_SEARCH_ITEMS,
};
use crate::plan::{CatalogHeader, Plan, Rom, validate_internet_archive_item_id};
use crate::safe_diagnostic;

const MAX_SCOPE_TERMS: usize = 8;
const MAX_TERM_BYTES: usize = 32;
const MAX_COVERAGE_ROWS: usize = 128;
const MAX_COLLECTION_SUGGESTIONS: usize = 3;

/// The contents of an Internet Archive listing can still change before transfer.
#[derive(Clone)]
pub enum ItemAvailability {
    Listed {
        public_files: usize,
        coverage: Result<ListingCoverage, String>,
    },
    Unavailable(String),
}

/// Listing evidence for a bounded sample of outstanding, searchable DAT rows.
#[derive(Clone, Default)]
pub struct ListingCoverage {
    pub digest_matches: usize,
    pub name_matches: usize,
    pub ambiguous: usize,
    pub unresolved: usize,
}

/// A public item considered for inclusion in candidate discovery.
#[derive(Clone)]
pub struct ItemSuggestion {
    pub item_id: String,
    pub title: Option<String>,
    pub collections: Vec<String>,
    pub matching_terms: Vec<String>,
    pub system_collection: Option<&'static str>,
    pub availability: ItemAvailability,
}

impl ItemSuggestion {
    pub fn is_selectable(&self) -> bool {
        matches!(
            self.availability,
            ItemAvailability::Listed {
                public_files: 1..,
                ..
            }
        )
    }
}

/// Evidence for choosing item scopes. A suggestion never selects a source.
#[derive(Clone)]
pub struct ItemSuggestions {
    pub catalog_terms: Vec<String>,
    pub searchable_rows: usize,
    pub sampled_rows: usize,
    pub items: Vec<ItemSuggestion>,
}

impl ItemSuggestions {
    /// All successful listings evaluate the same sample of eligible DAT rows.
    pub fn checked_rows(&self) -> usize {
        if self.items.iter().any(|item| {
            matches!(
                item.availability,
                ItemAvailability::Listed {
                    coverage: Ok(_),
                    ..
                }
            )
        }) {
            self.sampled_rows
        } else {
            0
        }
    }
}

pub(crate) enum AlreadySelected<'a> {
    PlanSources,
    SavedRows(&'a [bool]),
}

impl AlreadySelected<'_> {
    fn contains(&self, index: usize, rom: &Rom) -> bool {
        match self {
            Self::PlanSources => rom.source.is_some(),
            Self::SavedRows(rows) => rows.get(index).copied().unwrap_or(false),
        }
    }
}

pub fn internet_archive_item_id(scope: &str) -> io::Result<&str> {
    let scope = scope.trim();
    let invalid_scope = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter an Internet Archive item ID or item link (archive.org/details/ITEM).",
        )
    };
    let item_id = if let Some((scheme, rest)) = scope.split_once("://") {
        let path = rest.split(['?', '#']).next().unwrap_or(rest);
        let (host, path) = path.split_once('/').ok_or_else(invalid_scope)?;
        if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
            || !(host.eq_ignore_ascii_case("archive.org")
                || host.eq_ignore_ascii_case("www.archive.org"))
        {
            return Err(invalid_scope());
        }
        let (endpoint, id) = path.split_once('/').ok_or_else(invalid_scope)?;
        if !matches!(endpoint, "details" | "download" | "metadata") {
            return Err(invalid_scope());
        }
        id.strip_suffix('/').unwrap_or(id)
    } else {
        scope
    };
    if item_id.len() > MAX_SEARCH_ITEM_ID_BYTES
        || validate_internet_archive_item_id(item_id).is_err()
    {
        return Err(invalid_scope());
    }
    Ok(item_id)
}

pub(crate) fn suggest(
    plan: &Plan,
    item: Option<&str>,
    selected: AlreadySelected<'_>,
    output: &mut impl Write,
) -> io::Result<ItemSuggestions> {
    let archive = InternetArchive::new();
    suggest_with(
        plan,
        item,
        selected,
        output,
        |query| archive.search_items(query),
        |item| archive.inspect_item(item),
    )
}

fn suggest_with(
    plan: &Plan,
    item: Option<&str>,
    selected: AlreadySelected<'_>,
    output: &mut impl Write,
    mut search: impl FnMut(&str) -> io::Result<Vec<ItemIdentity>>,
    inspect: impl Fn(&str) -> io::Result<InspectedItem>,
) -> io::Result<ItemSuggestions> {
    let scopes = catalog_scopes(&plan.catalog().header);
    let system_collection = system_collection(&scopes);
    let identities = if let Some(item) = item {
        let item_id = internet_archive_item_id(item)?.to_owned();
        vec![ItemIdentity {
            item_id,
            title: None,
            collection: Default::default(),
            subject: Default::default(),
        }]
    } else {
        if scopes.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This DAT has no usable catalog or system terms. Enter an Internet Archive item ID or link.",
            ));
        }
        let scope = scopes
            .iter()
            .map(|terms| terms.join(" "))
            .collect::<Vec<_>>()
            .join(" or ");
        writeln!(
            output,
            "Searching Internet Archive software items for {scope} (up to {MAX_SEARCH_ITEMS} items)",
        )?;
        output.flush()?;
        let general = search(&search_query(&scopes))?;
        if let Some(collection) = system_collection {
            suggest_from_collection(collection, general, output, &mut search)?
        } else {
            general
        }
    };
    let mut catalog_terms = Vec::new();
    for term in scopes.into_iter().flatten() {
        if !catalog_terms.contains(&term) {
            catalog_terms.push(term);
        }
    }

    let mut sample = Vec::new();
    let mut searchable_rows = 0;
    let rows = plan
        .sets()
        .iter()
        .flat_map(|set| set.roms.iter().map(|rom| (set.name.as_str(), rom)));
    for (index, (set, rom)) in rows.enumerate() {
        if !selected.contains(index, rom) && rom.review_reason().is_none() {
            searchable_rows += 1;
            if sample.len() < MAX_COVERAGE_ROWS {
                sample.push((set, rom));
            }
        }
    }

    let mut items = Vec::with_capacity(identities.len());
    let total = identities.len();
    for (index, identity) in identities.into_iter().enumerate() {
        let item_id = &identity.item_id;
        writeln!(output, "Checking item {}/{total} {item_id:?}", index + 1)?;
        output.flush()?;
        let (identity, availability) = match inspect(item_id) {
            Ok(item) => {
                let public_files = item.listing.files.len();
                let coverage =
                    listing_coverage(&item.listing, &sample).map_err(|error| error.to_string());
                (
                    item.identity,
                    ItemAvailability::Listed {
                        public_files,
                        coverage,
                    },
                )
            }
            Err(error) => (identity, ItemAvailability::Unavailable(error.to_string())),
        };
        items.push(item_suggestion(
            identity,
            &catalog_terms,
            system_collection,
            availability,
        ));
    }
    Ok(ItemSuggestions {
        catalog_terms,
        searchable_rows,
        sampled_rows: sample.len(),
        items,
    })
}

fn suggest_from_collection(
    collection: &str,
    general: Vec<ItemIdentity>,
    output: &mut impl Write,
    search: impl FnOnce(&str) -> io::Result<Vec<ItemIdentity>>,
) -> io::Result<Vec<ItemIdentity>> {
    writeln!(
        output,
        "Checking Internet Archive system collection {collection}"
    )?;
    output.flush()?;
    let items = match search(&format!(
        "mediatype:software AND collection:\"{collection}\""
    )) {
        Ok(items) => items,
        Err(error) => {
            writeln!(
                output,
                "System collection search unavailable. {}",
                safe_diagnostic(&error.to_string())
            )?;
            return Ok(general);
        }
    };
    let mut suggestions: Vec<_> = items
        .into_iter()
        .filter(|item| has_collection(item, collection))
        .take(MAX_COLLECTION_SUGGESTIONS)
        .collect();
    for item in general {
        if suggestions.len() == MAX_SEARCH_ITEMS {
            break;
        }
        if !suggestions
            .iter()
            .any(|suggestion| suggestion.item_id == item.item_id)
        {
            suggestions.push(item);
        }
    }
    Ok(suggestions)
}

fn catalog_scopes(header: &CatalogHeader) -> Vec<Vec<String>> {
    // Only catalog descriptors participate. Set names, ROM names and digests remain local.
    let mut scopes = [retro_distro_system(header), header.name.as_deref()]
        .into_iter()
        .flatten()
        .map(scope_terms)
        .filter(|terms| !terms.is_empty())
        .collect::<Vec<_>>();
    scopes.dedup();
    if scopes.is_empty()
        && let Some(description) = header.description.as_deref()
    {
        let terms = scope_terms(description);
        if !terms.is_empty() {
            scopes.push(terms);
        }
    }
    scopes
}

fn system_collection(scopes: &[Vec<String>]) -> Option<&'static str> {
    scopes
        .iter()
        .find_map(|terms| match terms.join(" ").as_str() {
            "sega mega drive genesis" | "sega mega drive" | "sega genesis" | "sega megadrive" => {
                Some("sega_genesis_library")
            }
            "atari 2600" => Some("atari_2600_library"),
            "atari 5200" => Some("atari_5200_library"),
            "atari 7800" => Some("atari_7800_library"),
            _ => None,
        })
}

fn scope_terms(text: &str) -> Vec<String> {
    let primary = text.split('(').next().unwrap_or(text);
    let mut terms = Vec::new();
    for term in words(primary) {
        if term.len() > MAX_TERM_BYTES
            || matches!(
                term.as_str(),
                "the"
                    | "and"
                    | "or"
                    | "for"
                    | "of"
                    | "no"
                    | "intro"
                    | "redump"
                    | "tosec"
                    | "fixdat"
                    | "dat"
                    | "missing"
                    | "roms"
                    | "rom"
                    | "catalog"
                    | "collection"
                    | "retro"
                    | "distro"
            )
            || terms.contains(&term)
        {
            continue;
        }
        terms.push(term);
        if terms.len() == MAX_SCOPE_TERMS {
            break;
        }
    }
    terms
}

fn retro_distro_system(header: &CatalogHeader) -> Option<&str> {
    let name = header.name.as_deref()?;
    if header.author.as_deref() != Some("Retro Distro") || !name.ends_with(" FixDAT") {
        return None;
    }
    // Retro Distro appends its dataset system after the provider and version.
    let (_, system) = header.description.as_deref()?.rsplit_once(" · ")?;
    Some(system)
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
}

fn search_query(scopes: &[Vec<String>]) -> String {
    let clauses = |terms: &[String]| {
        terms
            .iter()
            .map(|term| {
                format!("(title:\"{term}\" OR subject:\"{term}\" OR collection:\"{term}\")")
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    };
    if let [terms] = scopes {
        return format!("mediatype:software AND {}", clauses(terms));
    }
    let alternatives = scopes
        .iter()
        .map(|terms| format!("({})", clauses(terms)))
        .collect::<Vec<_>>()
        .join(" OR ");
    format!("mediatype:software AND ({alternatives})")
}

fn item_suggestion(
    identity: ItemIdentity,
    terms: &[String],
    system_collection: Option<&'static str>,
    availability: ItemAvailability,
) -> ItemSuggestion {
    let system_collection = system_collection.filter(|collection| {
        matches!(availability, ItemAvailability::Listed { .. })
            && has_collection(&identity, collection)
    });
    let metadata = std::iter::once(identity.item_id.as_str())
        .chain(identity.title.as_deref())
        .chain(identity.collection.as_slice().iter().map(String::as_str))
        .chain(identity.subject.as_slice().iter().map(String::as_str));
    let mut matching_terms = vec![false; terms.len()];
    for word in metadata.flat_map(words) {
        if let Some(index) = terms.iter().position(|term| term == &word) {
            matching_terms[index] = true;
        }
    }
    ItemSuggestion {
        item_id: identity.item_id,
        title: identity
            .title
            .as_deref()
            .map(display_value)
            .filter(|text| !text.is_empty()),
        collections: identity
            .collection
            .as_slice()
            .iter()
            .take(6)
            .map(|text| display_value(text))
            .filter(|text| !text.is_empty())
            .collect(),
        matching_terms: terms
            .iter()
            .zip(matching_terms)
            .filter(|(_, matched)| *matched)
            .map(|(term, _)| term.clone())
            .collect(),
        system_collection,
        availability,
    }
}

fn has_collection(item: &ItemIdentity, collection: &str) -> bool {
    item.collection
        .as_slice()
        .iter()
        .any(|value| value == collection)
}

fn display_value(text: &str) -> String {
    safe_diagnostic(&text.trim().chars().take(200).collect::<String>())
}

fn listing_coverage(listing: &ItemListing, rows: &[(&str, &Rom)]) -> io::Result<ListingCoverage> {
    let mut coverage = ListingCoverage::default();
    if rows.is_empty() {
        return Ok(coverage);
    }
    let mut matches = CatalogMatches::archive(listing);
    for (set, rom) in rows {
        match matches.find(set, rom)? {
            Match::Candidate {
                evidence: Evidence::Sha1 | Evidence::Md5,
                ..
            } => {
                coverage.digest_matches += 1;
            }
            Match::Candidate { .. } => coverage.name_matches += 1,
            Match::Ambiguous { .. } => coverage.ambiguous += 1,
            Match::Review(_) | Match::Unresolved => coverage.unresolved += 1,
        }
    }
    Ok(coverage)
}

pub(crate) fn report(suggestions: &ItemSuggestions, output: &mut impl Write) -> io::Result<()> {
    writeln!(
        output,
        "Coverage checked for {} of {} searchable rows.",
        suggestions.checked_rows(),
        suggestions.searchable_rows
    )?;
    if suggestions.items.is_empty() {
        return writeln!(
            output,
            "No items found. Try a known Internet Archive item ID or link with --item."
        );
    }
    for item in &suggestions.items {
        writeln!(
            output,
            "\nItem https://archive.org/details/{}",
            item.item_id
        )?;
        if let Some(title) = &item.title {
            writeln!(output, "  Title {title:?}")?;
        }
        if !item.collections.is_empty() {
            writeln!(output, "  Collections {}", item.collections.join(", "))?;
        }
        if let Some(collection) = item.system_collection {
            writeln!(
                output,
                "  DAT system collection in current listing: {collection}"
            )?;
        }
        if !item.matching_terms.is_empty() {
            writeln!(
                output,
                "  Catalog/system terms in item metadata: {}",
                item.matching_terms.join(", ")
            )?;
        } else if item.system_collection.is_none() {
            writeln!(output, "  Catalog/system evidence: none in item metadata")?;
        }
        match &item.availability {
            ItemAvailability::Listed {
                public_files,
                coverage,
            } => {
                writeln!(output, "  Public listing: {public_files} files")?;
                match coverage {
                    Ok(coverage) => writeln!(
                        output,
                        "  Catalog coverage: {} digest matches, {} name-based candidates, {} ambiguous, {} unresolved",
                        coverage.digest_matches,
                        coverage.name_matches,
                        coverage.ambiguous,
                        coverage.unresolved
                    )?,
                    Err(error) => {
                        writeln!(output, "  Coverage unavailable. {}", safe_diagnostic(error))?
                    }
                }
            }
            ItemAvailability::Unavailable(error) => {
                writeln!(output, "  Listing unavailable. {}", safe_diagnostic(error))?;
            }
        }
    }
    if suggestions.items.iter().any(ItemSuggestion::is_selectable) {
        writeln!(
            output,
            "\nChoose reviewed item IDs with discover --item (repeat for multiple items)."
        )
    } else {
        writeln!(
            output,
            "\nRetry later or enter a different public item ID or link."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::internet_archive::{ListedFile, TextValues};
    use crate::plan::ProviderLocator;

    #[test]
    fn searches_the_exported_system_or_the_retro_distro_catalog_title_in_one_request() {
        let mut header = CatalogHeader {
            name: Some("Nintendo Entertainment System FixDAT".to_owned()),
            description: Some("No-Intro 2026.1 · owned.nes".to_owned()),
            version: Some("2026.1".to_owned()),
            author: Some("Retro Distro".to_owned()),
        };
        let scopes = catalog_scopes(&header);
        assert_eq!(scopes[0], ["owned", "nes"]);
        assert_eq!(scopes[1], ["nintendo", "entertainment", "system"]);
        let query = search_query(&scopes);
        assert!(query.starts_with("mediatype:software AND (((title:\"owned\""));
        assert!(query.contains("collection:\"nes\")) OR ((title:\"nintendo\""));
        assert!(!query.contains("2026"));

        header.name = Some("Missing ROM Catalog FixDAT".to_owned());
        assert_eq!(catalog_scopes(&header), [vec!["owned", "nes"]]);
        header.name = Some("Published catalog FixDAT".to_owned());
        header.author = None;
        assert_eq!(catalog_scopes(&header), [vec!["published"]]);
    }

    #[test]
    fn accepts_only_ia_item_scopes_and_normalizes_links() -> io::Result<()> {
        for scope in [
            " legitimate-item ",
            "https://archive.org/details/legitimate-item/?tab=about",
            "https://www.archive.org/download/legitimate-item#files",
            "http://archive.org/metadata/legitimate-item",
        ] {
            assert_eq!(internet_archive_item_id(scope)?, "legitimate-item");
        }
        for scope in [
            "",
            "..",
            "https://archive.org.evil.example/details/some-item",
            "https://archive.org@evil.example/details/some-item",
            "https://archive.org/search?query=example",
            "https://archive.org/download/example/file.bin",
            "https://archive.org/details/%2E%2E",
            "https://archive.org/details/example/../other",
        ] {
            assert!(internet_archive_item_id(scope).is_err(), "{scope:?}");
        }
        Ok(())
    }

    #[test]
    fn reviews_suggested_items_from_catalog_terms_and_keeps_coverage_bounded() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("catalog.dat");
        let entries = (1..=MAX_COVERAGE_ROWS + 2)
            .map(|index| {
                format!(r#"<rom name="private-{index}.bin" size="4" md5="{index:032x}"/>"#)
            })
            .collect::<Vec<_>>()
            .join("");
        std::fs::write(
            &path,
            format!(
                r#"
            <datafile>
                <header><name>Sega - Master System (2024)</name><author>Private User</author></header>
                <game name="Private Set">{entries}</game>
            </datafile>
        "#
            ),
        )?;
        let plan = Plan::open_dat(&path)?;
        let mut output = Vec::new();
        let suggestions = suggest_with(
            &plan,
            None,
            AlreadySelected::PlanSources,
            &mut output,
            |query| {
                assert_eq!(
                    query,
                    "mediatype:software AND (title:\"sega\" OR subject:\"sega\" OR collection:\"sega\") AND (title:\"master\" OR subject:\"master\" OR collection:\"master\") AND (title:\"system\" OR subject:\"system\" OR collection:\"system\")"
                );
                Ok(vec![
                    test_identity("example-homebrew"),
                    test_identity("unavailable-homebrew"),
                ])
            },
            |item_id| {
                if item_id == "unavailable-homebrew" {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "restricted",
                    ));
                }
                Ok(InspectedItem {
                    identity: test_identity(item_id),
                    listing: ItemListing {
                        item_id: item_id.to_owned(),
                        files: vec![
                            ListedFile {
                                path: "renamed-test.bin".to_owned(),
                                size: Some(4),
                                md5: Some(format!("{:032x}", 1)),
                                sha1: None,
                                crc32: None,
                            },
                            ListedFile {
                                path: "private-2.bin".to_owned(),
                                size: Some(4),
                                md5: None,
                                sha1: None,
                                crc32: None,
                            },
                            ListedFile {
                                path: format!("private-{}.bin", MAX_COVERAGE_ROWS + 1),
                                size: Some(4),
                                md5: None,
                                sha1: None,
                                crc32: None,
                            },
                        ],
                    },
                })
            },
        )?;
        assert_eq!(suggestions.sampled_rows, MAX_COVERAGE_ROWS);
        assert_eq!(suggestions.searchable_rows, MAX_COVERAGE_ROWS + 2);
        let item = &suggestions.items[0];
        assert!(item.is_selectable());
        assert_eq!(item.matching_terms, ["sega", "master", "system"]);
        let ItemAvailability::Listed {
            public_files: 3,
            coverage: Ok(coverage),
        } = &item.availability
        else {
            panic!("Expected public listing coverage");
        };
        assert_eq!(coverage.digest_matches, 1);
        assert_eq!(coverage.name_matches, 1);
        assert_eq!(coverage.unresolved, MAX_COVERAGE_ROWS - 2);
        assert!(!suggestions.items[1].is_selectable());
        assert!(matches!(
            suggestions.items[1].availability,
            ItemAvailability::Unavailable(_)
        ));
        assert!(plan.sets()[0].roms.iter().all(|rom| rom.source.is_none()));
        report(&suggestions, &mut output)?;
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("Checking item 2/2"));
        assert!(output.contains("128 of 130 searchable rows"));
        assert!(output.contains("Listing unavailable. restricted"));
        Ok(())
    }

    #[test]
    fn reports_no_checked_rows_without_a_successfully_checked_listing() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("catalog.dat");
        std::fs::write(
            &path,
            r#"<datafile>
                <header><name>Test System</name></header>
                <game name="Example">
                    <rom name="example.bin" size="4" md5="0123456789abcdef0123456789abcdef"/>
                </game>
            </datafile>"#,
        )?;
        let plan = Plan::open_dat(&path)?;

        for (case, item_id) in [
            ("no items returned", None),
            ("listing unavailable", Some("unavailable-homebrew")),
        ] {
            let suggestions = suggest_with(
                &plan,
                None,
                AlreadySelected::PlanSources,
                &mut Vec::new(),
                |_| Ok(item_id.into_iter().map(test_identity).collect()),
                |_| {
                    Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "restricted",
                    ))
                },
            )?;

            let mut output = Vec::new();
            report(&suggestions, &mut output)?;
            let output = String::from_utf8(output).unwrap();
            assert!(
                output.contains("0 of 1 searchable rows"),
                "{case}: {output}"
            );
        }
        Ok(())
    }

    #[test]
    fn an_explicit_id_or_link_inspects_only_the_chosen_listing() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("catalog.dat");
        std::fs::write(&path, "<datafile/>")?;
        let plan = Plan::open_dat(&path)?;
        let suggestions = suggest_with(
            &plan,
            Some("https://archive.org/details/example-homebrew"),
            AlreadySelected::PlanSources,
            &mut Vec::new(),
            |_| panic!("Explicit review must bypass catalog search"),
            |item_id| {
                assert_eq!(item_id, "example-homebrew");
                Err(io::Error::new(io::ErrorKind::NotFound, "Missing item"))
            },
        )?;
        assert!(suggestions.catalog_terms.is_empty());
        assert_eq!(suggestions.items.len(), 1);
        assert!(!suggestions.items[0].is_selectable());
        assert!(matches!(
            suggestions.items[0].availability,
            ItemAvailability::Unavailable(_)
        ));
        Ok(())
    }

    #[test]
    fn genesis_dat_and_fixdat_can_review_an_item_with_only_collection_evidence() -> io::Result<()> {
        const ITEM: &str = "240p_Test_Suite_v1.07_by_Artemio_Ua_PD";
        const FILE: &str = "240p_Test_Suite_v1.07_by_Artemio_Urbina_PD.bin";
        const MD5: &str = "46e3997a8fb86634a2091df467295e79";
        const COLLECTION: &str = "sega_genesis_library";
        let identity = || ItemIdentity {
            item_id: ITEM.to_owned(),
            title: Some("240p Test Suite v1.07 by Artemio Ua (PD)".to_owned()),
            collection: TextValues::One(COLLECTION.to_owned()),
            subject: TextValues::default(),
        };
        let directory = tempfile::tempdir()?;
        for (filename, header) in [
            ("full.dat", "<name>Sega - Mega Drive - Genesis</name>"),
            (
                "missing.dat",
                "<name>Missing ROM Catalog FixDAT</name><description>No-Intro · Sega - Mega Drive - Genesis</description><author>Retro Distro</author>",
            ),
        ] {
            let path = directory.path().join(filename);
            std::fs::write(
                &path,
                format!(
                    r#"
                <datafile><header>{header}</header>
                    <game name="240p Test Suite"><rom name="{FILE}" size="262144" md5="{MD5}"/></game>
                </datafile>
            "#
                ),
            )?;
            let plan = Plan::open_dat(&path)?;
            let mut output = Vec::new();
            let suggestions = suggest_with(
                &plan,
                None,
                AlreadySelected::PlanSources,
                &mut output,
                |query| {
                    if query == "mediatype:software AND collection:\"sega_genesis_library\"" {
                        return Ok(vec![identity()]);
                    }
                    assert!(query.contains("title:\"genesis\""), "{filename}");
                    assert!(!query.contains(FILE), "{filename}");
                    assert!(!query.contains(MD5), "{filename}");
                    Ok(vec![test_identity("inactive-example")])
                },
                |item_id| {
                    if item_id != ITEM {
                        return Err(io::Error::new(io::ErrorKind::NotFound, "Missing item"));
                    }
                    Ok(InspectedItem {
                        identity: identity(),
                        listing: ItemListing {
                            item_id: ITEM.to_owned(),
                            files: vec![ListedFile {
                                path: FILE.to_owned(),
                                size: Some(262_144),
                                md5: Some(MD5.to_owned()),
                                sha1: None,
                                crc32: None,
                            }],
                        },
                    })
                },
            )?;
            assert_eq!(suggestions.sampled_rows, 1, "{filename}");
            let item = &suggestions.items[0];
            assert_eq!(item.item_id, ITEM, "{filename}");
            assert_eq!(item.system_collection, Some(COLLECTION), "{filename}");
            let ItemAvailability::Listed {
                coverage: Ok(coverage),
                ..
            } = &item.availability
            else {
                panic!("Expected public listing coverage for {filename}");
            };
            assert_eq!(coverage.digest_matches, 1, "{filename}");
            assert!(!suggestions.items[1].is_selectable(), "{filename}");
            assert!(plan.sets()[0].roms[0].source.is_none(), "{filename}");
            report(&suggestions, &mut output)?;
            assert!(
                String::from_utf8(output)
                    .unwrap()
                    .contains("DAT system collection in current listing: sega_genesis_library"),
                "{filename}"
            );
        }
        Ok(())
    }

    #[test]
    fn collection_search_reserves_three_distinct_slots_and_keeps_general_results() -> io::Result<()>
    {
        let general = || {
            (0..MAX_SEARCH_ITEMS)
                .map(|index| test_identity(&format!("item-{index}")))
                .collect()
        };
        let mut output = Vec::new();
        let suggestions =
            suggest_from_collection("system-library", general(), &mut output, |_| {
                Ok((1..7)
                    .map(|index| ItemIdentity {
                        collection: TextValues::One("system-library".to_owned()),
                        ..test_identity(&format!("item-{index}"))
                    })
                    .collect())
            })?;
        let ids: Vec<_> = suggestions
            .iter()
            .map(|item| item.item_id.as_str())
            .collect();
        assert_eq!(
            ids,
            ["item-1", "item-2", "item-3", "item-0", "item-4", "item-5"]
        );

        let fallback = suggest_from_collection("system-library", general(), &mut output, |_| {
            Err(io::Error::other("listing service unavailable"))
        })?;
        let ids: Vec<_> = fallback.iter().map(|item| item.item_id.as_str()).collect();
        assert_eq!(
            ids,
            ["item-0", "item-1", "item-2", "item-3", "item-4", "item-5"]
        );
        assert!(
            String::from_utf8(output)
                .unwrap()
                .contains("System collection search unavailable.")
        );
        Ok(())
    }

    #[test]
    fn desktop_coverage_includes_unsaved_candidates_that_the_next_search_will_replace()
    -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("catalog.dat");
        std::fs::write(
            &path,
            r#"
            <datafile><game name="test">
                <rom name="saved.bin" size="4" md5="00000000000000000000000000000001"/>
                <rom name="proposed.bin" size="4" md5="00000000000000000000000000000002"/>
                <rom name="unresolved.bin" size="4" md5="00000000000000000000000000000003"/>
            </game></datafile>
        "#,
        )?;
        let mut plan = Plan::open_dat(&path)?;
        for rom in &mut plan.sets_mut()[0].roms[..2] {
            rom.source = Some(ProviderLocator::InternetArchive {
                item_id: "original-item".to_owned(),
                file_path: rom.name.clone(),
                file_size: Some(4),
                file_md5: rom.hashes.md5.clone(),
            });
        }
        for (selected, expected_matches) in [
            (AlreadySelected::SavedRows(&[true, false, false]), 1),
            (AlreadySelected::PlanSources, 0),
        ] {
            let suggestions = suggest_with(
                &plan,
                Some("replacement-item"),
                selected,
                &mut Vec::new(),
                |_| panic!("Explicit review must bypass catalog search"),
                |item_id| {
                    Ok(InspectedItem {
                        identity: test_identity(item_id),
                        listing: ItemListing {
                            item_id: item_id.to_owned(),
                            files: vec![ListedFile {
                                path: "proposed.bin".to_owned(),
                                size: Some(4),
                                md5: None,
                                sha1: None,
                                crc32: None,
                            }],
                        },
                    })
                },
            )?;
            assert_eq!(suggestions.searchable_rows, expected_matches + 1);
            let ItemAvailability::Listed {
                coverage: Ok(coverage),
                ..
            } = &suggestions.items[0].availability
            else {
                panic!("Expected public listing coverage");
            };
            assert_eq!(coverage.name_matches, expected_matches);
            assert_eq!(coverage.unresolved, 1);
        }
        assert!(plan.sets()[0].roms[1].source.is_some());
        Ok(())
    }

    fn test_identity(item_id: &str) -> ItemIdentity {
        ItemIdentity {
            item_id: item_id.to_owned(),
            title: Some("Example Sega Homebrew".to_owned()),
            collection: TextValues::One("test_collection".to_owned()),
            subject: TextValues::One("Master System".to_owned()),
        }
    }
}
