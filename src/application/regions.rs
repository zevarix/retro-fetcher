use std::collections::{BTreeSet, HashSet};
use std::io;
use std::sync::OnceLock;

use crate::plan::{Plan, PlanKind};
use crate::sources::SourceId;

use super::Session;
use super::minerva_review::output_bytes;

/// A region recognized in a trailing DAT set-name tag.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Region(&'static str);

impl Region {
    pub fn label(self) -> &'static str {
        self.0
    }

    fn from_tag(value: &str) -> Option<Self> {
        const REGIONS: &[&str] = &[
            "Argentina",
            "Asia",
            "Australia",
            "Austria",
            "Belgium",
            "Brazil",
            "Canada",
            "China",
            "Denmark",
            "Europe",
            "Finland",
            "France",
            "Germany",
            "Greece",
            "Hong Kong",
            "India",
            "Israel",
            "Italy",
            "Japan",
            "Korea",
            "Latin America",
            "Mexico",
            "Netherlands",
            "New Zealand",
            "Norway",
            "Poland",
            "Portugal",
            "Russia",
            "Scandinavia",
            "South Africa",
            "Spain",
            "Sweden",
            "Switzerland",
            "Taiwan",
            "Turkey",
            "UK",
            "USA",
            "World",
        ];
        REGIONS
            .iter()
            .find(|region| region.eq_ignore_ascii_case(value.trim()))
            .map(|&region| Self(region))
    }
}

fn regions_in_name(mut name: &str) -> impl Iterator<Item = Region> {
    // Read only trailing tags. A parenthesized word within the title is
    // ordinary title text. Revision, language and dump tags can follow a region.
    std::iter::from_fn(move || {
        let remaining = name.trim_end();
        let (prefix, tag) = if let Some(suffix) = remaining.strip_suffix(')') {
            suffix.rsplit_once(" (")?
        } else {
            let suffix = remaining.strip_suffix(']')?;
            let (prefix, _) = suffix.rsplit_once(" [")?;
            name = prefix;
            return Some("");
        };
        if tag.contains(['(', ')']) {
            return None;
        }
        name = prefix;
        Some(tag)
    })
    .filter(|tag| tag.split(',').all(|part| Region::from_tag(part).is_some()))
    .flat_map(|tag| tag.split(',').filter_map(Region::from_tag))
}

fn available_regions(plan: &Plan) -> Vec<Region> {
    if plan.kind() != PlanKind::Dat {
        return Vec::new();
    }
    plan.sets()
        .iter()
        .flat_map(|set| regions_in_name(&set.name))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[derive(Clone)]
pub(super) struct RegionSelection {
    region: Region,
    included_sets: Vec<bool>,
    projection: OnceLock<RegionalPlan>,
    full_plan_fingerprint: Option<String>,
}

#[derive(Clone)]
pub(super) struct RegionalPlan {
    pub(super) plan: Plan,
    pub(super) source_ids: HashSet<SourceId>,
    pub(super) torrent_bytes: Option<u128>,
    pub(super) torrent_output_bytes: Option<u128>,
}

impl Session {
    pub fn regions(&self) -> &[Region] {
        self.regions.get_or_init(|| available_regions(&self.plan))
    }

    pub fn region(&self) -> Option<Region> {
        self.region_selection.as_ref().map(|scope| scope.region)
    }

    /// Narrow the Plan without editing the underlying DAT or its reviewed choices.
    pub fn set_region(&mut self, region: Option<Region>) -> io::Result<()> {
        if region == self.region() {
            return Ok(());
        }
        if region.is_some_and(|region| !self.regions().contains(&region)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This catalog has no sets for the chosen region",
            ));
        }
        let full_plan_fingerprint = match self.region_selection.take() {
            Some(previous) => previous.full_plan_fingerprint,
            None => self.fingerprint.take(),
        };
        if let Some(region) = region {
            self.region_selection = Some(RegionSelection {
                region,
                included_sets: self
                    .plan
                    .sets()
                    .iter()
                    .map(|set| regions_in_name(&set.name).any(|tag| tag == region))
                    .collect(),
                projection: OnceLock::new(),
                full_plan_fingerprint,
            });
            self.fingerprint = None;
        } else {
            self.fingerprint = full_plan_fingerprint;
        }
        self.comparison = None;
        Ok(())
    }

    pub(super) fn region_includes(&self, set_index: usize) -> bool {
        self.region_selection
            .as_ref()
            .is_none_or(|scope| scope.included_sets[set_index])
    }

    pub(super) fn invalidate_regional_plan(&mut self) {
        if let Some(scope) = &mut self.region_selection {
            scope.projection.take();
            scope.full_plan_fingerprint = None;
        }
    }

    pub(super) fn regional_plan(&self) -> Option<&RegionalPlan> {
        let scope = self.region_selection.as_ref()?;
        Some(scope.projection.get_or_init(|| {
            let mut plan = self.plan.clone();
            // Preserve row numbers for exact recovery and for editing visible
            // rows. A portable copy carries no source for an excluded row.
            for (set, included) in plan.sets_mut().iter_mut().zip(&scope.included_sets) {
                for rom in &mut set.roms {
                    if !included {
                        // Only region-imposed exclusions may supply incidental
                        // boundary bytes. A deliberate skip stays deliberate.
                        rom.region_excluded |= !rom.skipped;
                        rom.skipped = true;
                        rom.source = None;
                        rom.evidence = None;
                    } else {
                        // Widening an imported, already projected plan does not
                        // restore an omitted source or automatically reselect it.
                        rom.region_excluded = false;
                    }
                }
            }
            let torrent_bytes = self.minerva_review.narrow_piece_review(&mut plan);
            plan.upgrade();
            let source_ids = plan
                .sets()
                .iter()
                .flat_map(|set| &set.roms)
                .filter_map(|rom| rom.source.as_ref().map(|source| source.source_id()))
                .collect();
            RegionalPlan {
                torrent_output_bytes: output_bytes(&plan),
                plan,
                source_ids,
                torrent_bytes,
            }
        }))
    }

    pub(super) fn effective_plan(&self) -> &Plan {
        self.regional_plan().map_or(&self.plan, |scope| &scope.plan)
    }
}

/// Saved run bytes must already contain the effective region projection.
pub(super) fn validate_frozen_region(plan: &Plan, label: &str) -> io::Result<()> {
    let region = available_regions(plan)
        .into_iter()
        .find(|region| region.label() == label)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "The saved region is not available in this catalog",
            )
        })?;
    for set in plan.sets() {
        let included = regions_in_name(&set.name).any(|tag| tag == region);
        if set.roms.iter().any(|rom| {
            if included {
                rom.region_excluded
            } else {
                !rom.skipped || rom.source.is_some() || rom.evidence.is_some()
            }
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The saved batch does not match its approved region scope",
            ));
        }
    }
    // Validate the same piece-member narrowing used by region selection without
    // changing either the imported definition or its exact-byte fingerprint.
    // Explicitly excluded members remain forbidden; region-only skips may
    // supply exact reviewed boundary pieces without becoming output targets.
    let mut projected = plan.clone();
    super::minerva_review::MinervaReview::opened(plan).narrow_piece_review(&mut projected);
    projected.upgrade();
    if projected != *plan {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The saved batch torrent review does not match its approved region scope",
        ));
    }
    Ok(())
}
