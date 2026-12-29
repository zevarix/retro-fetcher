//! Local accounting for one approved torrent. The transport must verify request
//! geometry and payload eligibility before reserving, and report only bytes
//! accepted by its writer when settling.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::num::{NonZeroU32, NonZeroU64};
use std::ops::Range;
use std::path::{Path, absolute};
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

use crate::directory::{DirectoryAnchor, is_link};

const LEDGER_FILE: &str = "upload.json";
const LOCK_FILE: &str = "upload.lock";
const LEGACY_SCHEMA_VERSION: u8 = 2;
const SCHEMA_VERSION: u8 = 3;
const RATIO_SCALE: u128 = 1_000;
const MAX_BLOCK_BYTES: u32 = 16 * 1_024;

/// Cleanup may retain an existing upload lock while it removes a proven
/// duplicate. This never creates or changes accounting or sharing intent.
pub(crate) fn open_cache_reader_lock(directory: &Path) -> io::Result<File> {
    let directory = DirectoryAnchor::open(directory)?;
    require_private_directory(directory.path())?;
    let path = directory.path().join(LOCK_FILE);
    require_private_file(&fs::symlink_metadata(&path)?)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(
            (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options
            .share_mode(3)
            .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(&path)?;
    require_private_file(&file.metadata()?)?;
    file.try_lock().map_err(|error| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            format!("A standalone torrent reader still owns this cache. Cache retained. {error}"),
        )
    })?;
    if same_file::Handle::from_file(file.try_clone()?)? != same_file::Handle::from_path(&path)? {
        return Err(io::Error::other(
            "The upload lock changed during cleanup review",
        ));
    }
    directory.verify_current()?;
    Ok(file)
}
const MAX_APPROVED_MEMBERS: usize = crate::torrent::MAX_SEED_MEMBERS;
// The legacy bound covers all contributor words and fixed fields. Each saved
// index adds at most 20 decimal digits and a separator, plus the field itself.
const MAX_LEGACY_RECORD_BYTES: u64 = 4_096;
const MAX_RECORD_BYTES: u64 = MAX_LEGACY_RECORD_BYTES + 21 * MAX_APPROVED_MEMBERS as u64 + 32;
const MEMBERS_PER_WORD: usize = u64::BITS as usize;

/// A positive stop ratio in exact thousandths, such as 500 for 0.500.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct RatioLimit(NonZeroU64);

impl RatioLimit {
    pub fn from_thousandths(thousandths: NonZeroU64) -> Self {
        Self(thousandths)
    }

    pub fn thousandths(self) -> NonZeroU64 {
        self.0
    }

    fn maximum_payload_bytes(self, verified_bytes: NonZeroU64) -> u128 {
        u128::from(self.0.get()) * u128::from(verified_bytes.get()) / RATIO_SCALE
    }
}

/// One approved, freshly verified torrent file in torrent-global byte order.
/// Empty files may be omitted because they cannot provide payload bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VerifiedMemberRange {
    file_index: u64,
    offset: u64,
    end: u64,
}

impl VerifiedMemberRange {
    pub fn new(file_index: u64, offset: u64, byte_count: NonZeroU64) -> io::Result<Self> {
        let end = offset
            .checked_add(byte_count.get())
            .ok_or_else(|| invalid_input("Verified torrent member range overflows"))?;
        Ok(Self {
            file_index,
            offset,
            end,
        })
    }
}

/// The exact approved torrent members, validated once before opening a ledger.
/// The caller must independently verify the actual files and torrent pieces.
pub struct ApprovedMembers {
    ranges: Vec<VerifiedMemberRange>,
    payload_bytes: NonZeroU64,
    minimum_request_bytes: NonZeroU32,
    identity: [u8; 32],
}

impl ApprovedMembers {
    /// The caller derives the minimum from the actual eligible engine requests.
    pub fn new(
        mut ranges: Vec<VerifiedMemberRange>,
        minimum_request_bytes: NonZeroU32,
    ) -> io::Result<Self> {
        if ranges.is_empty() || ranges.len() > MAX_APPROVED_MEMBERS {
            return Err(invalid_input("Expected 1 to 8192 approved torrent members"));
        }
        ranges.sort_unstable_by_key(|member| member.offset);
        if ranges
            .windows(2)
            .any(|pair| pair[0].end > pair[1].offset || pair[0].file_index >= pair[1].file_index)
        {
            return Err(invalid_input(
                "Approved torrent members overlap or disagree with torrent file order",
            ));
        }
        let mut total = 0_u64;
        let mut contiguous_start = ranges[0].offset;
        let mut previous_end = contiguous_start;
        let mut largest_contiguous_bytes = 0;
        let mut identity = Sha256::new();
        identity.update(b"retro-fetcher approved torrent members v1\0");
        for member in &ranges {
            total = total
                .checked_add(member.end - member.offset)
                .ok_or_else(|| invalid_input("Verified torrent member total overflows"))?;
            if member.offset != previous_end {
                contiguous_start = member.offset;
            }
            largest_contiguous_bytes = largest_contiguous_bytes.max(member.end - contiguous_start);
            previous_end = member.end;
            identity.update(member.file_index.to_be_bytes());
            identity.update(member.offset.to_be_bytes());
            identity.update(member.end.to_be_bytes());
        }
        if minimum_request_bytes.get() > MAX_BLOCK_BYTES
            || u64::from(minimum_request_bytes.get()) > largest_contiguous_bytes
        {
            return Err(invalid_input(
                "Minimum upload request exceeds approved payload bounds",
            ));
        }
        let payload_bytes = NonZeroU64::new(total)
            .ok_or_else(|| invalid_input("Approved torrent members contain no payload"))?;
        Ok(Self {
            ranges,
            payload_bytes,
            minimum_request_bytes,
            identity: identity.finalize().into(),
        })
    }

    pub fn payload_bytes(&self) -> NonZeroU64 {
        self.payload_bytes
    }

    fn member_indices(&self) -> Arc<[u64]> {
        self.ranges.iter().map(|member| member.file_index).collect()
    }

    fn contributor_word_count(&self) -> usize {
        self.ranges.len().div_ceil(MEMBERS_PER_WORD)
    }

    fn covered_slots(&self, offset: u64, byte_count: NonZeroU32) -> Option<Range<usize>> {
        let end = offset.checked_add(u64::from(byte_count.get()))?;
        let first = self.ranges.partition_point(|member| member.end <= offset);
        let mut cursor = offset;
        for (slot, member) in self.ranges.iter().enumerate().skip(first) {
            if member.offset > cursor {
                return None;
            }
            if member.end >= end {
                return Some(first..slot + 1);
            }
            cursor = member.end;
        }
        None
    }
}

/// A request the caller has checked against the verified and approved torrent
/// piece ranges. Offsets are torrent-global and may be past the denominator
/// when the user approved a subset of the torrent.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedBlock {
    offset: u64,
    byte_count: NonZeroU32,
}

impl VerifiedBlock {
    pub fn new(offset: u64, byte_count: u32) -> io::Result<Self> {
        let byte_count = NonZeroU32::new(byte_count)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Empty upload block"))?;
        let block = Self { offset, byte_count };
        if !block.has_valid_bounds() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Upload block exceeds its byte bounds",
            ));
        }
        Ok(block)
    }

    pub fn offset(self) -> u64 {
        self.offset
    }

    pub fn byte_count(self) -> NonZeroU32 {
        self.byte_count
    }

    fn has_valid_bounds(self) -> bool {
        self.byte_count.get() <= MAX_BLOCK_BYTES
            && self
                .offset
                .checked_add(u64::from(self.byte_count.get()))
                .is_some()
    }
}

/// The saved user intent or the latched whole-block ratio stop.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SeedIntent {
    Active,
    Paused,
    Stopped,
    RatioStopped,
}

impl SeedIntent {
    fn can_pause(self) -> bool {
        matches!(self, Self::Active | Self::RatioStopped)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SeedHold {
    /// The old process might have written part or all of the pending block.
    InterruptedUpload,
    /// The current process cannot establish which ledger update is durable.
    PersistenceFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SeedSnapshot {
    pub intent: SeedIntent,
    pub hold: Option<SeedHold>,
    pub confirmed_payload_bytes: u64,
    pub confirmed_distinct_members: u32,
    pub verified_payload_bytes: NonZeroU64,
    pub ratio_limit: Option<RatioLimit>,
    pub unsettled_payload_bytes: Option<NonZeroU32>,
    pub can_resume: bool,
}

impl SeedSnapshot {
    /// The confirmed ratio for display, rounded down to thousandths.
    pub fn confirmed_ratio_thousandths(self) -> u128 {
        u128::from(self.confirmed_payload_bytes) * RATIO_SCALE
            / u128::from(self.verified_payload_bytes.get())
    }
}

/// Proof of a successful durable reservation from this exact ledger instance.
#[derive(Debug)]
#[must_use = "an issued upload reservation must be settled with its accepted payload prefix"]
pub struct Reservation {
    block: VerifiedBlock,
    identity: Arc<()>,
}

impl Reservation {
    pub fn block(&self) -> VerifiedBlock {
        self.block
    }
}

#[derive(Debug)]
pub enum ReserveOutcome {
    Reserved(Reservation),
    Inactive(SeedIntent),
    /// This request cannot fit under the ratio cap. A smaller request may fit.
    BeyondBudget,
    Busy,
    Held(SeedHold),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
struct InfoHash(String);

impl InfoHash {
    fn parse(text: &str) -> io::Result<Self> {
        if text.len() != 40
            || !text
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected a 40-character lowercase torrent info hash",
            ));
        }
        Ok(Self(text.to_owned()))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    info_hash: InfoHash,
    approved_members: [u8; 32],
    // Canonical slot order. Shared across per-block record clones.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "Record::serialize_member_indices",
        deserialize_with = "Record::deserialize_member_indices"
    )]
    member_indices: Option<Arc<[u64]>>,
    minimum_request_bytes: NonZeroU32,
    verified_payload_bytes: NonZeroU64,
    confirmed_payload_bytes: u64,
    contributed_members: Vec<u64>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    ratio_limit: Option<RatioLimit>,
    intent: SeedIntent,
    // Require the field itself. An omitted pending reservation is ambiguous.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pending: Option<VerifiedBlock>,
}

/// Historical display metadata only. Never authorizes a sharing session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoppedShareLabel {
    pub first_path: String,
    pub file_count: usize,
}

pub(in crate::torrent) struct SavedHistory(Record);

impl SavedHistory {
    pub(in crate::torrent) fn snapshot(&self) -> SeedSnapshot {
        self.0.saved_snapshot()
    }

    /// Match the exact file ranges recorded before Stop. Later registrations
    /// can include additional files, so the current plan is not a substitute.
    pub(in crate::torrent) fn stopped_label(&self, metainfo: &[u8]) -> Option<StoppedShareLabel> {
        let record = &self.0;
        let indices = record.member_indices.as_deref()?;
        let torrent = librqbit::torrent_from_bytes(metainfo).ok()?;
        let hash = torrent.info_hash.as_string();
        let info = torrent.info.data;
        if hash != record.info_hash.0
            || !(1..=crate::torrent::MAX_PIECE_BYTES).contains(&info.piece_length)
        {
            return None;
        }
        // The decoder's geometry uses unchecked sums and a 32-bit piece count.
        // Bound both before validating a retained, potentially damaged record.
        let total = match (&info.files, info.length) {
            (None, Some(bytes)) => bytes,
            (Some(files), None) if files.len() <= crate::torrent::MAX_TORRENT_FILES => files
                .iter()
                .try_fold(0_u64, |sum, file| sum.checked_add(file.length))?,
            _ => return None,
        };
        let pieces = usize::try_from(total.div_ceil(u64::from(info.piece_length))).ok()?;
        if pieces.checked_mul(20)? != info.pieces.as_ref().len() {
            return None;
        }
        let info = info.validate().ok()?;
        let mut offset = 0_u64;
        let mut first_path = None;
        let mut ranges = Vec::with_capacity(indices.len());
        for (index, details) in info.iter_file_details().enumerate() {
            let end = offset.checked_add(details.len)?;
            let id = u64::try_from(index).ok()?;
            if indices.get(ranges.len()) == Some(&id) {
                let file = crate::torrent::torrent_member(hash.clone(), index, details).ok()?;
                first_path.get_or_insert(file.path);
                ranges
                    .push(VerifiedMemberRange::new(id, offset, NonZeroU64::new(file.size)?).ok()?);
            }
            offset = end;
        }
        let members = ApprovedMembers::new(ranges, record.minimum_request_bytes).ok()?;
        record.validate(&record.info_hash, &members).ok()?;
        Some(StoppedShareLabel {
            first_path: first_path?,
            file_count: indices.len(),
        })
    }
}

impl Record {
    fn serialize_member_indices<S: Serializer>(
        indices: &Option<Arc<[u64]>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        indices.as_deref().serialize(serializer)
    }

    fn deserialize_member_indices<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Arc<[u64]>>, D::Error> {
        // The field may be absent only in version 2. An explicit null is invalid.
        Vec::<u64>::deserialize(deserializer).map(|indices| Some(indices.into()))
    }

    fn validate_identity(&self, info_hash: &InfoHash) -> io::Result<()> {
        if &self.info_hash != info_hash
            || !matches!(
                (self.version, self.member_indices.as_deref()),
                (LEGACY_SCHEMA_VERSION, None) | (SCHEMA_VERSION, Some(_))
            )
        {
            return Err(invalid("Seed ledger version or torrent identity disagrees"));
        }
        Ok(())
    }

    fn matches_members(&self, members: &ApprovedMembers) -> bool {
        self.approved_members == members.identity
            && self.minimum_request_bytes == members.minimum_request_bytes
            && self.verified_payload_bytes == members.payload_bytes()
    }

    fn validate(&self, info_hash: &InfoHash, members: &ApprovedMembers) -> io::Result<()> {
        self.validate_identity(info_hash)?;
        if !self.matches_members(members)
            || self.member_indices.as_deref().is_some_and(|indices| {
                !indices
                    .iter()
                    .copied()
                    .eq(members.ranges.iter().map(|member| member.file_index))
            })
        {
            return Err(invalid("Seed ledger verified torrent members disagree"));
        }
        self.validate_contributors(members.ranges.len())?;
        self.validate_accounting()?;
        if let Some(block) = self.pending
            && members
                .covered_slots(block.offset(), block.byte_count())
                .is_none()
        {
            return Err(invalid("Pending block exceeds verified payload bounds"));
        }
        Ok(())
    }

    fn validate_accounting(&self) -> io::Result<()> {
        self.validate_confirmed_tallies()?;
        if self.minimum_request_bytes.get() > MAX_BLOCK_BYTES {
            return Err(invalid("Invalid seed ledger minimum upload request"));
        }
        if self.intent == SeedIntent::RatioStopped
            && (self.pending.is_some() || !self.no_full_request_fits())
        {
            return Err(invalid("Inconsistent seed ledger ratio stop"));
        }
        if let Some(block) = self.pending {
            let length = u64::from(block.byte_count.get());
            if !block.has_valid_bounds() || block.byte_count() < self.minimum_request_bytes {
                return Err(invalid("Pending block exceeds verified payload bounds"));
            }
            let largest_possible_total = self
                .confirmed_payload_bytes
                .checked_add(length)
                .ok_or_else(|| invalid("Pending block exceeds upload counter capacity"))?;
            if self
                .maximum_payload_bytes()
                .is_some_and(|maximum| u128::from(largest_possible_total) > maximum)
            {
                return Err(invalid(
                    "A persisted upload reservation exceeds the ratio limit",
                ));
            }
        }
        if self.intent == SeedIntent::Active
            && self.pending.is_none()
            && self.no_full_request_fits()
        {
            return Err(invalid("Seed ledger is active with no upload budget"));
        }
        Ok(())
    }

    fn expanded(
        &self,
        info_hash: &InfoHash,
        members: &ApprovedMembers,
        legacy_member_indices: &[u64],
    ) -> io::Result<Self> {
        self.validate_identity(info_hash)?;
        let previous_indices = self
            .member_indices
            .as_deref()
            .unwrap_or(legacy_member_indices);
        if previous_indices.is_empty() || previous_indices.len() >= members.ranges.len() {
            return Err(invalid("Seed ledger requires an additive approval"));
        }
        let mut previous_slots = previous_indices
            .iter()
            .map(|index| {
                members
                    .ranges
                    .binary_search_by_key(index, |member| member.file_index)
                    .map_err(|_| invalid("Expanded approval omits a previously approved member"))
            })
            .collect::<io::Result<Vec<_>>>()?;
        previous_slots.sort_unstable();
        // Validate the old exact geometry and accounting before changing the
        // denominator, including when an older record has no saved index list.
        let previous_members = ApprovedMembers::new(
            previous_slots
                .iter()
                .map(|&slot| members.ranges[slot])
                .collect(),
            self.minimum_request_bytes,
        )
        .map_err(|_| invalid("Expanded approval cannot reconstruct the previous members"))?;
        self.validate(info_hash, &previous_members)?;
        if self.pending.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Reconcile the pending upload before expanding seed approval",
            ));
        }
        let mut next = self.clone();
        next.version = SCHEMA_VERSION;
        next.approved_members = members.identity;
        next.member_indices = Some(members.member_indices());
        next.minimum_request_bytes = members.minimum_request_bytes;
        next.verified_payload_bytes = members.payload_bytes();
        next.contributed_members = vec![0; members.contributor_word_count()];
        for (previous_slot, new_slot) in previous_slots.into_iter().enumerate() {
            let previous_word = self.contributed_members[previous_slot / MEMBERS_PER_WORD];
            if previous_word & (1 << (previous_slot % MEMBERS_PER_WORD)) != 0 {
                next.mark_contributors(new_slot..new_slot + 1);
            }
        }
        match (next.intent, next.no_full_request_fits()) {
            (SeedIntent::Active, true) => next.intent = SeedIntent::RatioStopped,
            (SeedIntent::RatioStopped, false) => next.intent = SeedIntent::Active,
            _ => {}
        }
        next.validate(info_hash, members)?;
        Ok(next)
    }

    fn validate_contributors(&self, member_count: usize) -> io::Result<()> {
        let tail = member_count % MEMBERS_PER_WORD;
        if self.contributed_members.len() != member_count.div_ceil(MEMBERS_PER_WORD)
            || (tail != 0
                && self
                    .contributed_members
                    .last()
                    .is_some_and(|word| word >> tail != 0))
        {
            return Err(invalid(
                "Seed ledger contributors exceed the approved ranges",
            ));
        }
        Ok(())
    }

    fn validate_confirmed_tallies(&self) -> io::Result<()> {
        if self.contributed_members.is_empty()
            || self.contributed_members.len() > MAX_APPROVED_MEMBERS.div_ceil(MEMBERS_PER_WORD)
        {
            return Err(invalid("The saved contributor count exceeds its bounds"));
        }
        let distinct = u64::from(self.confirmed_distinct_members());
        if distinct > self.confirmed_payload_bytes
            || (distinct == 0) != (self.confirmed_payload_bytes == 0)
        {
            return Err(invalid(
                "Inconsistent confirmed upload and contributor totals",
            ));
        }
        Ok(())
    }

    fn snapshot(&self, hold: Option<SeedHold>) -> SeedSnapshot {
        SeedSnapshot {
            intent: self.intent,
            hold,
            confirmed_payload_bytes: self.confirmed_payload_bytes,
            confirmed_distinct_members: self.confirmed_distinct_members(),
            verified_payload_bytes: self.verified_payload_bytes,
            ratio_limit: self.ratio_limit,
            unsettled_payload_bytes: self.pending.map(VerifiedBlock::byte_count),
            can_resume: hold.is_none()
                && self.pending.is_none()
                && matches!(self.intent, SeedIntent::Paused | SeedIntent::RatioStopped)
                && !self.no_full_request_fits(),
        }
    }

    fn saved_snapshot(&self) -> SeedSnapshot {
        let hold = self
            .pending
            .is_some()
            .then_some(SeedHold::InterruptedUpload);
        self.snapshot(hold)
    }

    fn confirmed_distinct_members(&self) -> u32 {
        self.contributed_members
            .iter()
            .map(|word| word.count_ones())
            .sum()
    }

    fn mark_contributors(&mut self, slots: Range<usize>) {
        for slot in slots {
            self.contributed_members[slot / MEMBERS_PER_WORD] |= 1 << (slot % MEMBERS_PER_WORD);
        }
    }

    fn maximum_payload_bytes(&self) -> Option<u128> {
        self.ratio_limit
            .map(|limit| limit.maximum_payload_bytes(self.verified_payload_bytes))
    }

    fn no_full_request_fits(&self) -> bool {
        let minimum_total =
            u128::from(self.confirmed_payload_bytes) + u128::from(self.minimum_request_bytes.get());
        self.maximum_payload_bytes()
            .is_some_and(|maximum| minimum_total > maximum)
    }
}

/// A single writer for one torrent ledger. Hold this instance for the life of
/// the seed and serialize access to it across the transport and UI.
pub struct SeedLedger {
    store: Store,
    members: ApprovedMembers,
    record: Record,
    active_reservation: Option<Arc<()>>,
    write_failed: bool,
}

impl SeedLedger {
    pub(crate) fn cache_reader_lease(&self) -> Arc<UploadReaderLease> {
        self.store.lock.clone()
    }
    /// Create a new dedicated directory beneath an existing private app-state
    /// directory. Call only for a newly approved seed after checking the payload.
    pub fn initialize(
        directory: &Path,
        info_hash: &str,
        members: ApprovedMembers,
        ratio_limit: Option<RatioLimit>,
    ) -> io::Result<Self> {
        let mut record = Record {
            version: SCHEMA_VERSION,
            info_hash: InfoHash::parse(info_hash)?,
            approved_members: members.identity,
            member_indices: Some(members.member_indices()),
            minimum_request_bytes: members.minimum_request_bytes,
            verified_payload_bytes: members.payload_bytes(),
            confirmed_payload_bytes: 0,
            contributed_members: vec![0; members.contributor_word_count()],
            ratio_limit,
            intent: SeedIntent::Active,
            pending: None,
        };
        if record.no_full_request_fits() {
            record.intent = SeedIntent::RatioStopped;
        }
        let directory = absolute(directory)?;
        let parent = directory.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "Missing app-state parent")
        })?;
        let parent = DirectoryAnchor::open(parent)?;
        require_private_directory(parent.path())?;
        parent.verify_current()?;
        create_private_directory(&directory)?;

        let store = Store::acquire(&directory, true)?;
        store.write(&record, false)?;
        #[cfg(unix)]
        sync_directory(&parent)?;
        Ok(Self {
            store,
            members,
            record,
            active_reservation: None,
            write_failed: false,
        })
    }

    /// Open existing accounting after independently rechecking the approved
    /// payload. Missing or corrupt state must be reconciled by the caller.
    pub fn open(directory: &Path, info_hash: &str, members: ApprovedMembers) -> io::Result<Self> {
        Self::open_existing(directory, info_hash, members, None)
    }

    /// Reopen or durably extend approval after the caller verifies the full
    /// new set. Legacy indices describe the prior approval only for a version
    /// 2 ledger. A changed approval requires a quiescent ledger.
    pub fn open_expanding(
        directory: &Path,
        info_hash: &str,
        members: ApprovedMembers,
        legacy_member_indices: &[u64],
    ) -> io::Result<Self> {
        Self::open_existing(directory, info_hash, members, Some(legacy_member_indices))
    }

    fn open_existing(
        directory: &Path,
        info_hash: &str,
        members: ApprovedMembers,
        legacy_member_indices: Option<&[u64]>,
    ) -> io::Result<Self> {
        let info_hash = InfoHash::parse(info_hash)?;
        let directory = absolute(directory)?;
        let store = Store::acquire(&directory, false)?;
        let mut record = store.read()?;
        if let Some(legacy_indices) = legacy_member_indices
            && !record.matches_members(&members)
        {
            record = record.expanded(&info_hash, &members, legacy_indices)?;
            store.write(&record, true)?;
        } else {
            record.validate(&info_hash, &members)?;
        }
        Ok(Self {
            store,
            members,
            record,
            active_reservation: None,
            write_failed: false,
        })
    }

    pub fn snapshot(&self) -> SeedSnapshot {
        self.record.snapshot(self.hold())
    }

    /// Read historical accounting without reopening the approved payload.
    /// Opening a transport still checks exact member identity and piece coverage.
    pub(super) fn saved_history(directory: &Path, hash: &str) -> io::Result<SavedHistory> {
        let (_store, record) = Self::read_saved_record(directory, hash)?;
        Ok(SavedHistory(record))
    }

    /// Persist a manual pause while no transport owns the ledger. Any
    /// interrupted upload stays held with its original reservation.
    pub(super) fn pause_saved(directory: &Path, hash: &str) -> io::Result<SeedSnapshot> {
        let (store, mut record) = Self::read_saved_record(directory, hash)?;
        if record.intent.can_pause() {
            record.intent = SeedIntent::Paused;
            store.write(&record, true)?;
        }
        Ok(record.saved_snapshot())
    }

    fn read_saved_record(directory: &Path, hash: &str) -> io::Result<(Store, Record)> {
        let hash = InfoHash::parse(hash)?;
        let store = Store::acquire(directory, false)?;
        let record = store.read()?;
        record.validate_identity(&hash)?;
        if let Some(indices) = record.member_indices.as_deref() {
            if indices.is_empty()
                || indices.len() > MAX_APPROVED_MEMBERS
                || indices.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return Err(invalid("Invalid saved seed ledger member indices"));
            }
            record.validate_contributors(indices.len())?;
        }
        record.validate_accounting()?;
        Ok((store, record))
    }

    /// Reserve the entire verified block before sending any frame bytes.
    /// Requests that exceed the remaining cap receive no reservation.
    pub fn reserve(&mut self, block: VerifiedBlock) -> io::Result<ReserveOutcome> {
        if let Some(hold) = self.hold() {
            return Ok(ReserveOutcome::Held(hold));
        }
        if self.record.intent != SeedIntent::Active {
            return Ok(ReserveOutcome::Inactive(self.record.intent));
        }
        if self.record.pending.is_some() {
            return Ok(ReserveOutcome::Busy);
        }
        if !block.has_valid_bounds()
            || block.byte_count() < self.record.minimum_request_bytes
            || self
                .members
                .covered_slots(block.offset(), block.byte_count())
                .is_none()
        {
            return Err(invalid_input(
                "Upload block exceeds verified payload bounds",
            ));
        }
        let length = u64::from(block.byte_count().get());
        let next_total = u128::from(self.record.confirmed_payload_bytes) + u128::from(length);
        if self
            .record
            .maximum_payload_bytes()
            .is_some_and(|maximum| next_total > maximum)
        {
            return Ok(ReserveOutcome::BeyondBudget);
        }
        u64::try_from(next_total).map_err(|_| invalid("Upload counter capacity exhausted"))?;
        let mut next = self.record.clone();
        next.pending = Some(block);
        self.commit(next)?;
        let identity = Arc::new(());
        self.active_reservation = Some(Arc::clone(&identity));
        Ok(ReserveOutcome::Reserved(Reservation { block, identity }))
    }

    /// Count the exact accepted payload prefix, excluding the frame header.
    /// An inactive seed still settles a previously issued reservation.
    pub fn settle(
        &mut self,
        reservation: &Reservation,
        accepted_payload_bytes: u32,
    ) -> io::Result<SeedSnapshot> {
        let block = reservation.block();
        if !self
            .active_reservation
            .as_ref()
            .is_some_and(|identity| Arc::ptr_eq(identity, &reservation.identity))
            || self.record.pending != Some(block)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Stale or foreign upload reservation",
            ));
        }
        if accepted_payload_bytes > block.byte_count().get() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Accepted payload prefix exceeds the reservation",
            ));
        }
        let mut next = self.record.clone();
        next.confirmed_payload_bytes = next
            .confirmed_payload_bytes
            .checked_add(u64::from(accepted_payload_bytes))
            .ok_or_else(|| invalid("Upload counter capacity exhausted"))?;
        if let Some(accepted) = NonZeroU32::new(accepted_payload_bytes) {
            let contributors = self
                .members
                .covered_slots(block.offset(), accepted)
                .ok_or_else(|| invalid("Reserved prefix no longer matches approved members"))?;
            next.mark_contributors(contributors);
        }
        next.pending = None;
        if next.intent == SeedIntent::Active && next.no_full_request_fits() {
            next.intent = SeedIntent::RatioStopped;
        }
        self.commit(next)?;
        self.active_reservation = None;
        Ok(self.snapshot())
    }

    /// Persist the pause intent immediately. The transport must drain any
    /// pending writer and settle its prefix before acknowledging it has paused.
    pub fn pause(&mut self) -> io::Result<SeedSnapshot> {
        if self.record.intent.can_pause() {
            self.set_intent(SeedIntent::Paused)
        } else {
            Ok(self.snapshot())
        }
    }

    /// Resume a paused seed after rechecking its approved payload, provided no
    /// writer or recovery hold still needs reconciliation.
    pub fn resume(&mut self) -> io::Result<SeedSnapshot> {
        if self.hold().is_some() || self.record.pending.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Prior upload must be reconciled before resuming",
            ));
        }
        if !matches!(
            self.record.intent,
            SeedIntent::Paused | SeedIntent::RatioStopped
        ) {
            return Ok(self.snapshot());
        }
        let intent = if self.record.no_full_request_fits() {
            SeedIntent::RatioStopped
        } else {
            SeedIntent::Active
        };
        self.set_intent(intent)
    }

    /// Apply the current saved Settings at a quiescent transport boundary.
    pub(super) fn set_ratio_limit(&mut self, limit: Option<RatioLimit>) -> io::Result<()> {
        if self.record.ratio_limit == limit {
            return Ok(());
        }
        if self.hold().is_some() || self.record.pending.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Settle the prior upload before changing its ratio limit",
            ));
        }
        let mut next = self.record.clone();
        next.ratio_limit = limit;
        match (next.intent, next.no_full_request_fits()) {
            (SeedIntent::Active, true) => next.intent = SeedIntent::RatioStopped,
            (SeedIntent::RatioStopped, false) => next.intent = SeedIntent::Paused,
            _ => {}
        }
        self.commit(next)
    }

    /// Persist terminal stop intent. The transport must drain any pending
    /// writer and settle its prefix before acknowledging it has stopped.
    pub fn stop(&mut self) -> io::Result<SeedSnapshot> {
        self.set_intent(SeedIntent::Stopped)
    }

    fn set_intent(&mut self, intent: SeedIntent) -> io::Result<SeedSnapshot> {
        if self.record.intent != intent {
            let mut next = self.record.clone();
            next.intent = intent;
            self.commit(next)?;
        }
        Ok(self.snapshot())
    }

    fn hold(&self) -> Option<SeedHold> {
        if self.write_failed {
            Some(SeedHold::PersistenceFailed)
        } else if self.record.pending.is_some() && self.active_reservation.is_none() {
            Some(SeedHold::InterruptedUpload)
        } else {
            None
        }
    }

    fn commit(&mut self, next: Record) -> io::Result<()> {
        if self.write_failed {
            return Err(io::Error::other(
                "Seed ledger held after a persistence failure",
            ));
        }
        if let Err(error) = self.store.write(&next, true) {
            self.write_failed = true;
            return Err(error);
        }
        self.record = next;
        Ok(())
    }
}

struct Store {
    directory: DirectoryAnchor,
    // This file is never removed or replaced during normal ledger operation.
    lock: Arc<UploadReaderLease>,
}

pub(crate) struct UploadReaderLease {
    directory: DirectoryAnchor,
    file: File,
}

impl UploadReaderLease {
    pub(crate) fn verify_path(&self, directory: &Path) -> io::Result<()> {
        self.directory.verify_path(directory)?;
        self.directory.verify_current()?;
        if same_file::Handle::from_file(self.file.try_clone()?)?
            != same_file::Handle::from_path(self.directory.path().join(LOCK_FILE))?
        {
            return Err(io::Error::other(
                "The current upload reader lock changed; cache retained",
            ));
        }
        Ok(())
    }
}

impl Drop for UploadReaderLease {
    fn drop(&mut self) {
        // A child between fork and exec can briefly inherit an open descriptor
        // even with close-on-exec. Release the lock before closing our handle.
        let _ = self.file.unlock();
    }
}

impl Store {
    fn acquire(directory: &Path, initialize: bool) -> io::Result<Self> {
        let directory = DirectoryAnchor::open(directory)?;
        require_private_directory(directory.path())?;
        let lock_path = directory.path().join(LOCK_FILE);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(initialize);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(
                (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
            );
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Keep other seed instances able to open for the lock check while
            // preventing replacement of the file holding the active lock.
            const FILE_SHARE_READ_WRITE: u32 = 0x3;
            options.share_mode(FILE_SHARE_READ_WRITE).custom_flags(
                windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
            );
        }
        if !initialize {
            require_private_file(&fs::symlink_metadata(&lock_path)?)?;
        }
        directory.verify_current()?;
        let lock = options.open(lock_path)?;
        require_private_file(&lock.metadata()?)?;
        lock.try_lock().map_err(io::Error::from)?;
        directory.verify_current()?;
        let held = Arc::new(UploadReaderLease {
            directory: DirectoryAnchor::open(directory.path())?,
            file: lock,
        });
        held.verify_path(directory.path())?;
        Ok(Self {
            directory,
            lock: held,
        })
    }

    fn read(&self) -> io::Result<Record> {
        self.directory.verify_current()?;
        let path = self.directory.path().join(LEDGER_FILE);
        require_private_file(&fs::symlink_metadata(&path)?)?;
        let file = File::open(path)?;
        require_private_file(&file.metadata()?)?;
        let mut contents = Vec::new();
        file.take(MAX_RECORD_BYTES + 1).read_to_end(&mut contents)?;
        if contents.len() as u64 > MAX_RECORD_BYTES {
            return Err(invalid("Seed ledger exceeds its size bound"));
        }
        let record: Record = serde_json::from_slice(&contents)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if record.version == LEGACY_SCHEMA_VERSION
            && contents.len() as u64 > MAX_LEGACY_RECORD_BYTES
        {
            return Err(invalid("Legacy seed ledger exceeds its size bound"));
        }
        Ok(record)
    }

    fn write(&self, record: &Record, replace: bool) -> io::Result<()> {
        self.directory.verify_current()?;
        let mut temporary = tempfile::NamedTempFile::new_in(self.directory.path())?;
        {
            let mut writer = BufWriter::new(&mut temporary);
            serde_json::to_writer(&mut writer, record).map_err(io::Error::other)?;
            writer.flush()?;
        }
        self.directory.verify_current()?;
        let target = self.directory.path().join(LEDGER_FILE);
        if replace {
            require_private_file(&fs::symlink_metadata(&target)?)?;
        }
        publish(&self.directory, temporary, replace)
    }
}

#[cfg(unix)]
fn publish(
    directory: &DirectoryAnchor,
    temporary: tempfile::NamedTempFile,
    replace: bool,
) -> io::Result<()> {
    temporary.as_file().sync_all()?;
    directory.verify_current()?;
    let target = directory.path().join(LEDGER_FILE);
    if replace {
        temporary.persist(target)
    } else {
        temporary.persist_noclobber(target)
    }
    .map_err(|error| error.error)?;
    sync_directory(directory)
}

#[cfg(windows)]
fn publish(
    directory: &DirectoryAnchor,
    temporary: tempfile::NamedTempFile,
    replace: bool,
) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_NORMAL, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        SetFileAttributesW,
    };

    let path = directory.extended_path()?;
    let temp_name = temporary
        .path()
        .file_name()
        .ok_or_else(|| invalid("Missing seed ledger temporary filename"))?;
    let source: Vec<u16> = path
        .join(temp_name)
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let target: Vec<u16> = path
        .join(LEDGER_FILE)
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let mut flags = MOVEFILE_WRITE_THROUGH;
    if replace {
        flags |= MOVEFILE_REPLACE_EXISTING;
    }
    // NamedTempFile uses FILE_ATTRIBUTE_TEMPORARY on Windows. Clear it before
    // flushing and publishing the file as durable state.
    // SAFETY: source is an initialized, NUL-terminated UTF-16 path.
    if unsafe { SetFileAttributesW(source.as_ptr(), FILE_ATTRIBUTE_NORMAL) } == 0 {
        return Err(io::Error::last_os_error());
    }
    temporary.as_file().sync_all()?;
    directory.verify_current()?;
    // SAFETY: Both buffers hold initialized, NUL-terminated UTF-16 paths and
    // remain live for the call. The rename stays within the anchored directory.
    let renamed = unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), flags) };
    if renamed == 0 {
        return Err(io::Error::last_os_error());
    }
    // The old temporary path no longer exists. Disarm its path cleanup.
    temporary.into_temp_path().disable_cleanup(true);
    Ok(())
}

#[cfg(unix)]
fn sync_directory(directory: &DirectoryAnchor) -> io::Result<()> {
    directory.verify_current()?;
    File::open(directory.path())?.sync_all()
}

fn create_private_directory(path: &Path) -> io::Result<()> {
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(path)
}

fn require_private_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || is_link(&metadata) || has_shared_permissions(&metadata) {
        return Err(invalid(
            "Seed ledger requires a private app-state directory",
        ));
    }
    Ok(())
}

fn require_private_file(metadata: &fs::Metadata) -> io::Result<()> {
    if !metadata.is_file() || is_link(metadata) || has_shared_permissions(metadata) {
        return Err(invalid("Seed ledger requires a private regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(invalid("Seed ledger file has unexpected hard links"));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn has_shared_permissions(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o077 != 0
}

#[cfg(windows)]
fn has_shared_permissions(_metadata: &fs::Metadata) -> bool {
    // Windows inherits its ACL from the caller's private app-state parent.
    false
}

fn invalid_input(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
#[path = "seed_ledger_tests.rs"]
mod tests;
