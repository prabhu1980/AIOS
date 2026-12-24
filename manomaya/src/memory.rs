//! Four-class *Smṛti* memory store (`os-immutable`, `user-durable`,
//! `service-state`, `ephemeral-scratch`) plus checksummed append-only
//! [`MemoryJournal`] seam for crash-safe durability.
//!
//! Zero heap, zero `unsafe`, zero panics. `ephemeral-scratch` refuses journal
//! persistence and zero-scrubs bytes on `Nidrā`, entity exit, or pressure shed.

use aios_contracts::{EntityId, MemoryClass, RecordMeta, Vritti};

use crate::vritti::is_smrti_fresh;

/// Slots in `os-immutable`.
pub const OS_IMMUTABLE_SLOTS: usize = 8;
/// Slots in `user-durable`.
pub const USER_DURABLE_SLOTS: usize = 16;
/// Slots in `service-state`.
pub const SERVICE_STATE_SLOTS: usize = 12;
/// Slots in `ephemeral-scratch`.
pub const EPHEMERAL_SLOTS: usize = 8;

/// Payload bytes per durable/immutable/service record.
pub const RECORD_CAP: usize = 256;
/// Payload bytes per ephemeral scratch slot.
pub const SCRATCH_CAP: usize = 512;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Errors returned by [`SmrtiStore`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryError {
    /// Attempted mutation of sealed `os-immutable` memory.
    Immutable,
    /// `user-durable` write attempted without verified `Pramana` cognition.
    UnverifiedWrite,
    /// Payload exceeds slot capacity.
    TooLarge,
    /// Class table has no free slot.
    Full,
    /// Record key not found.
    Missing,
    /// Record failed generation, age, or checksum validation.
    StaleOrCorrupt,
    /// Attempted to persist `ephemeral-scratch` to durable journal.
    NotPersistable,
    /// Owner generation `0` (retired/uninitialized) rejected.
    InvalidGeneration,
}

#[derive(Clone, Copy)]
struct Slot<const N: usize> {
    key: u64,
    meta: RecordMeta,
    len: u16,
    bytes: [u8; N],
}

impl<const N: usize> Slot<N> {
    fn scrub(&mut self) {
        self.bytes.fill(0);
        self.len = 0;
        self.meta.generation = 0;
    }
}

/// One checksummed journal record emitted for durable persistence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JournalEntry {
    /// Record key.
    pub key: u64,
    /// Record metadata (contains `class`, `vritti`, `generation`, `digest`).
    pub meta: RecordMeta,
    /// Payload length.
    pub len: u16,
    /// Bounded payload copy.
    pub bytes: [u8; RECORD_CAP],
    /// Header+payload checksum covering truncation or bit flips.
    pub entry_crc: u64,
}

impl JournalEntry {
    /// Recomputes checksum over key, meta, length, and active payload bytes.
    pub fn verify(&self) -> bool {
        let len = self.len as usize;
        if len > RECORD_CAP || self.meta.class == MemoryClass::EphemeralScratch {
            return false;
        }
        let body_digest = fnv1a(&self.bytes[..len]);
        body_digest == self.meta.digest && self.entry_crc == compute_entry_crc(self)
    }
}

/// Append-only journal trait (in-memory for Cycle 3; VirtIO-blk/UEFI NVRAM later).
pub trait MemoryJournal {
    /// Check for one free entry without mutating the log.
    fn preflight(&self) -> Result<(), MemoryError>;
    /// Appends one checksummed entry; returns `Err(MemoryError::Full)` if bounded log fills.
    /// On error the committed prefix must remain unchanged.
    fn append(&mut self, entry: JournalEntry) -> Result<(), MemoryError>;
}

/// Only the contiguous prefix before the first bad entry is applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayReport {
    /// Number of applied records, also the first rejected index on failure.
    pub applied: usize,
    /// Integrity, generation or destination error at that index.
    pub error: Option<MemoryError>,
}

/// Bounded in-memory journal backend for host/QEMU testing and crash replay tests.
pub struct InMemoryJournal<const CAP: usize> {
    entries: [Option<JournalEntry>; CAP],
    len: usize,
}

impl<const CAP: usize> InMemoryJournal<CAP> {
    /// Empty journal.
    pub const fn new() -> Self {
        Self {
            entries: [None; CAP],
            len: 0,
        }
    }

    /// Number of entries currently recorded.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// True when empty.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Corrupts an entry checksum to simulate power-fail truncation in tests.
    #[cfg(test)]
    pub fn corrupt_last(&mut self) {
        if self.len > 0 {
            if let Some(entry) = self.entries[self.len - 1].as_mut() {
                entry.entry_crc ^= 0xDEAD_BEEF;
            }
        }
    }

    /// Replays valid entries into `store`, stopping cleanly at the first
    /// corrupt/truncated entry (rollback-safe tail recovery). Returns valid count.
    pub fn replay_into(&self, store: &mut SmrtiStore) -> usize {
        self.replay_checked(store).applied
    }

    /// Report both checksum failures and valid entries that could not be applied.
    pub fn replay_checked(&self, store: &mut SmrtiStore) -> ReplayReport {
        let mut report = ReplayReport {
            applied: 0,
            error: None,
        };
        for slot in &self.entries[..self.len] {
            let Some(entry) = slot.as_ref().filter(|e| e.verify()) else {
                report.error = Some(MemoryError::StaleOrCorrupt);
                break;
            };
            let len = entry.len as usize;
            let res = match entry.meta.class {
                MemoryClass::OsImmutable => store.seal_immutable(
                    entry.key,
                    entry.meta.entity,
                    entry.meta.generation,
                    entry.meta.tick,
                    &entry.bytes[..len],
                ),
                MemoryClass::UserDurable => store.write_user_durable(
                    entry.key,
                    entry.meta.entity,
                    entry.meta.generation,
                    entry.meta.tick,
                    entry.meta.vritti,
                    &entry.bytes[..len],
                    None,
                ),
                MemoryClass::ServiceState => store.write_service_state(
                    entry.key,
                    entry.meta.entity,
                    entry.meta.generation,
                    entry.meta.tick,
                    &entry.bytes[..len],
                ),
                MemoryClass::EphemeralScratch => Err(MemoryError::NotPersistable),
            };
            if let Err(error) = res {
                report.error = Some(error);
                break;
            }
            report.applied += 1;
        }
        report
    }
}

impl<const CAP: usize> Default for InMemoryJournal<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAP: usize> MemoryJournal for InMemoryJournal<CAP> {
    fn preflight(&self) -> Result<(), MemoryError> {
        if self.len < CAP {
            Ok(())
        } else {
            Err(MemoryError::Full)
        }
    }

    fn append(&mut self, entry: JournalEntry) -> Result<(), MemoryError> {
        if entry.meta.class == MemoryClass::EphemeralScratch {
            return Err(MemoryError::NotPersistable);
        }
        self.preflight()?;
        if !entry.verify() {
            return Err(MemoryError::StaleOrCorrupt);
        }
        self.entries[self.len] = Some(entry);
        self.len += 1;
        Ok(())
    }
}

/// Fixed zero-heap four-class *Smṛti* store owned by L3 `Manomaya`.
pub struct SmrtiStore {
    os_immutable: [Option<Slot<RECORD_CAP>>; OS_IMMUTABLE_SLOTS],
    user_durable: [Option<Slot<RECORD_CAP>>; USER_DURABLE_SLOTS],
    service_state: [Option<Slot<RECORD_CAP>>; SERVICE_STATE_SLOTS],
    scratch: [Option<Slot<SCRATCH_CAP>>; EPHEMERAL_SLOTS],
}

impl SmrtiStore {
    /// Empty store across all four durable state classes.
    pub const fn new() -> Self {
        Self {
            os_immutable: [None; OS_IMMUTABLE_SLOTS],
            user_durable: [None; USER_DURABLE_SLOTS],
            service_state: [None; SERVICE_STATE_SLOTS],
            scratch: [None; EPHEMERAL_SLOTS],
        }
    }

    /// Seals one `os-immutable` record once. Subsequent writes fail with `Immutable`.
    pub fn seal_immutable(
        &mut self,
        key: u64,
        entity: EntityId,
        generation: u64,
        tick: u64,
        data: &[u8],
    ) -> Result<RecordMeta, MemoryError> {
        if generation == 0 {
            return Err(MemoryError::InvalidGeneration);
        }
        if self
            .os_immutable
            .iter()
            .flatten()
            .any(|slot| slot.key == key)
        {
            return Err(MemoryError::Immutable);
        }
        let meta = build_meta(
            MemoryClass::OsImmutable,
            entity,
            generation,
            tick,
            Vritti::Pramana,
            data,
        );
        write_slot(&mut self.os_immutable, key, meta, data)?;
        Ok(meta)
    }

    /// Reads an `os-immutable` record after verifying its content digest.
    pub fn read_immutable(&self, key: u64) -> Result<(&[u8], RecordMeta), MemoryError> {
        read_slot(&self.os_immutable, key)
    }

    /// Writes a `user-durable` record. Rejects non-`Pramana` cognition and journals if provided.
    #[allow(clippy::too_many_arguments)]
    pub fn write_user_durable(
        &mut self,
        key: u64,
        entity: EntityId,
        generation: u64,
        tick: u64,
        vritti: Vritti,
        data: &[u8],
        journal: Option<&mut dyn MemoryJournal>,
    ) -> Result<RecordMeta, MemoryError> {
        if generation == 0 {
            return Err(MemoryError::InvalidGeneration);
        }
        if !vritti.is_verified() {
            return Err(MemoryError::UnverifiedWrite);
        }
        let meta = build_meta(
            MemoryClass::UserDurable,
            entity,
            generation,
            tick,
            vritti,
            data,
        );
        // Prepare the exact destination while the table is exclusively borrowed.
        // After the append no further validation or fallible allocation remains.
        let (idx, slot) = prepare_slot(&self.user_durable, key, meta, data)?;
        if let Some(j) = journal {
            j.preflight()?;
            let mut entry = JournalEntry {
                key,
                meta,
                len: slot.len,
                bytes: slot.bytes,
                entry_crc: 0,
            };
            entry.entry_crc = compute_entry_crc(&entry);
            j.append(entry)?;
        }
        self.user_durable[idx] = Some(slot);
        Ok(meta)
    }

    /// Reads a `user-durable` record after verifying its digest.
    pub fn read_user_durable(&self, key: u64) -> Result<(&[u8], RecordMeta), MemoryError> {
        read_slot(&self.user_durable, key)
    }

    /// Writes a bounded `service-state` checkpoint stamped with owner generation and tick.
    pub fn write_service_state(
        &mut self,
        key: u64,
        entity: EntityId,
        generation: u64,
        tick: u64,
        data: &[u8],
    ) -> Result<RecordMeta, MemoryError> {
        if generation == 0 {
            return Err(MemoryError::InvalidGeneration);
        }
        let meta = build_meta(
            MemoryClass::ServiceState,
            entity,
            generation,
            tick,
            Vritti::Pramana,
            data,
        );
        write_slot(&mut self.service_state, key, meta, data)?;
        Ok(meta)
    }

    /// Reads a `service-state` checkpoint only if live, uncorrupted, matching
    /// `expected_generation`, and within `MAX_SMRTI_AGE_TICKS` of `now`.
    pub fn read_service_state(
        &self,
        key: u64,
        expected_generation: u64,
        now: u64,
    ) -> Result<(&[u8], RecordMeta), MemoryError> {
        let (bytes, meta) = read_slot(&self.service_state, key)?;
        if !is_smrti_fresh(&meta, expected_generation, now) {
            return Err(MemoryError::StaleOrCorrupt);
        }
        Ok((bytes, meta))
    }

    /// Writes short-lived `ephemeral-scratch` (never persisted to any journal).
    pub fn write_scratch(
        &mut self,
        key: u64,
        entity: EntityId,
        generation: u64,
        tick: u64,
        vritti: Vritti,
        data: &[u8],
    ) -> Result<RecordMeta, MemoryError> {
        if generation == 0 {
            return Err(MemoryError::InvalidGeneration);
        }
        let meta = build_meta(
            MemoryClass::EphemeralScratch,
            entity,
            generation,
            tick,
            vritti,
            data,
        );
        write_slot(&mut self.scratch, key, meta, data)?;
        Ok(meta)
    }

    /// Reads `ephemeral-scratch` after verifying its digest.
    pub fn read_scratch(&self, key: u64) -> Result<(&[u8], RecordMeta), MemoryError> {
        read_slot(&self.scratch, key)
    }

    /// Zero-scrubs every `ephemeral-scratch` slot (called on `Nidrā` / `Tamas` / pressure shed).
    pub fn scrub_all_scratch(&mut self) -> usize {
        let mut cleared = 0usize;
        for entry in self.scratch.iter_mut() {
            if let Some(slot) = entry.as_mut() {
                slot.scrub();
                *entry = None;
                cleared += 1;
            }
        }
        cleared
    }

    /// Explicit effects are scoped to one target incarnation. Lifecycle cleanup
    /// below is intentionally broader and runs only on full retirement.
    pub(crate) fn purge_scoped(
        &mut self,
        entity: EntityId,
        generation: u64,
        include_service: bool,
    ) -> usize {
        fn clear<const N: usize>(
            table: &mut [Option<Slot<N>>],
            entity: EntityId,
            generation: u64,
        ) -> usize {
            let mut count = 0;
            for entry in table {
                if let Some(slot) = entry {
                    if slot.meta.entity == entity && slot.meta.generation == generation {
                        slot.scrub();
                        *entry = None;
                        count += 1;
                    }
                }
            }
            count
        }
        let mut count = clear(&mut self.scratch, entity, generation);
        if include_service {
            count += clear(&mut self.service_state, entity, generation);
        }
        count
    }

    /// Zero-scrubs all `ephemeral-scratch` and `service-state` owned by `entity`
    /// (called on `Vairāgya` quarantine / entity exit). Leaves `user-durable` intact.
    pub fn purge_entity(&mut self, entity: EntityId) {
        for entry in self.scratch.iter_mut() {
            if entry.as_ref().map(|s| s.meta.entity) == Some(entity) {
                if let Some(slot) = entry.as_mut() {
                    slot.scrub();
                }
                *entry = None;
            }
        }
        for entry in self.service_state.iter_mut() {
            if entry.as_ref().map(|s| s.meta.entity) == Some(entity) {
                if let Some(slot) = entry.as_mut() {
                    slot.scrub();
                }
                *entry = None;
            }
        }
    }

    /// Active record counts `(os_immutable, user_durable, service_state, ephemeral_scratch)`.
    pub fn counts(&self) -> (usize, usize, usize, usize) {
        (
            self.os_immutable.iter().filter(|s| s.is_some()).count(),
            self.user_durable.iter().filter(|s| s.is_some()).count(),
            self.service_state.iter().filter(|s| s.is_some()).count(),
            self.scratch.iter().filter(|s| s.is_some()).count(),
        )
    }
}

impl Default for SmrtiStore {
    fn default() -> Self {
        Self::new()
    }
}

fn build_meta(
    class: MemoryClass,
    entity: EntityId,
    generation: u64,
    tick: u64,
    vritti: Vritti,
    data: &[u8],
) -> RecordMeta {
    RecordMeta {
        class,
        entity,
        generation,
        tick,
        vritti,
        digest: fnv1a(data),
    }
}

fn write_slot<const N: usize>(
    table: &mut [Option<Slot<N>>],
    key: u64,
    meta: RecordMeta,
    data: &[u8],
) -> Result<(), MemoryError> {
    let (idx, slot) = prepare_slot(table, key, meta, data)?;
    table[idx] = Some(slot);
    Ok(())
}

fn prepare_slot<const N: usize>(
    table: &[Option<Slot<N>>],
    key: u64,
    meta: RecordMeta,
    data: &[u8],
) -> Result<(usize, Slot<N>), MemoryError> {
    if data.len() > N {
        return Err(MemoryError::TooLarge);
    }
    let idx = table
        .iter()
        .position(|s| s.as_ref().map(|item| item.key) == Some(key))
        .or_else(|| table.iter().position(Option::is_none))
        .ok_or(MemoryError::Full)?;
    if let Some(old) = &table[idx] {
        if old.meta.entity != meta.entity
            || meta.generation < old.meta.generation
            || (meta.generation == old.meta.generation && meta.tick < old.meta.tick)
        {
            return Err(MemoryError::StaleOrCorrupt);
        }
    }
    let mut bytes = [0u8; N];
    bytes[..data.len()].copy_from_slice(data);
    Ok((
        idx,
        Slot {
            key,
            meta,
            len: data.len() as u16,
            bytes,
        },
    ))
}

fn read_slot<const N: usize>(
    table: &[Option<Slot<N>>],
    key: u64,
) -> Result<(&[u8], RecordMeta), MemoryError> {
    let slot = table
        .iter()
        .flatten()
        .find(|item| item.key == key)
        .ok_or(MemoryError::Missing)?;
    let slice = &slot.bytes[..slot.len as usize];
    if fnv1a(slice) != slot.meta.digest {
        return Err(MemoryError::StaleOrCorrupt);
    }
    Ok((slice, slot.meta))
}

fn compute_entry_crc(entry: &JournalEntry) -> u64 {
    let mut h = FNV_OFFSET;
    h = mix_u64(h, entry.key);
    h = mix_byte(h, entry.meta.class as u8);
    h = mix_u64(h, entry.meta.entity.0);
    h = mix_u64(h, entry.meta.generation);
    h = mix_u64(h, entry.meta.tick);
    h = mix_byte(h, entry.meta.vritti as u8);
    h = mix_u64(h, entry.meta.digest);
    h = mix_u64(h, entry.len as u64);
    h
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h = FNV_OFFSET;
    for &b in bytes {
        h = mix_byte(h, b);
    }
    h
}

#[inline(always)]
const fn mix_byte(hash: u64, byte: u8) -> u64 {
    (hash ^ (byte as u64)).wrapping_mul(FNV_PRIME)
}

#[inline(always)]
const fn mix_u64(hash: u64, value: u64) -> u64 {
    let b = value.to_le_bytes();
    let h = mix_byte(hash, b[0]);
    let h = mix_byte(h, b[1]);
    let h = mix_byte(h, b[2]);
    let h = mix_byte(h, b[3]);
    let h = mix_byte(h, b[4]);
    let h = mix_byte(h, b[5]);
    let h = mix_byte(h, b[6]);
    mix_byte(h, b[7])
}

#[cfg(test)]
mod tests {
    use super::{InMemoryJournal, MemoryError, SmrtiStore, USER_DURABLE_SLOTS};
    use aios_contracts::{EntityId, Vritti};

    #[test]
    fn classes_enforce_immutability_pramana_writes_and_zero_scrub() {
        let mut s = SmrtiStore::new();
        s.seal_immutable(1, EntityId::CORE, 1, 1, b"dharma")
            .unwrap();
        assert_eq!(
            s.seal_immutable(1, EntityId::CORE, 1, 2, b"tamper"),
            Err(MemoryError::Immutable)
        );
        assert_eq!(s.read_immutable(1).unwrap().0, b"dharma");

        // Unverified Vikalpa cannot touch user-durable.
        assert_eq!(
            s.write_user_durable(2, EntityId::CORE, 1, 2, Vritti::Vikalpa, b"draft", None),
            Err(MemoryError::UnverifiedWrite)
        );
        // Verified Pramana succeeds.
        s.write_user_durable(2, EntityId::CORE, 1, 2, Vritti::Pramana, b"truth", None)
            .unwrap();
        assert_eq!(s.read_user_durable(2).unwrap().0, b"truth");

        // Scratch accepts Vikalpa and scrubs cleanly.
        s.write_scratch(3, EntityId::SAMPLE, 2, 2, Vritti::Vikalpa, b"secret")
            .unwrap();
        assert_eq!(s.read_scratch(3).unwrap().0, b"secret");
        assert_eq!(s.scrub_all_scratch(), 1);
        assert_eq!(s.read_scratch(3), Err(MemoryError::Missing));

        // Service state validates generation & freshness, and purges on entity exit.
        s.write_service_state(4, EntityId::SAMPLE, 2, 10, b"ckpt")
            .unwrap();
        assert_eq!(s.read_service_state(4, 2, 12).unwrap().0, b"ckpt");
        assert_eq!(
            s.read_service_state(4, 3, 12),
            Err(MemoryError::StaleOrCorrupt)
        );
        s.purge_entity(EntityId::SAMPLE);
        assert_eq!(s.read_service_state(4, 2, 12), Err(MemoryError::Missing));
        // User durable survives purge.
        assert_eq!(s.read_user_durable(2).unwrap().0, b"truth");
    }

    #[test]
    fn full_store_preserves_journal_capacity_for_an_existing_key_update() {
        let mut store = SmrtiStore::new();
        let mut journal = InMemoryJournal::<{ USER_DURABLE_SLOTS + 1 }>::new();
        for key in 1..=USER_DURABLE_SLOTS as u64 {
            store
                .write_user_durable(
                    key,
                    EntityId::CORE,
                    1,
                    1,
                    Vritti::Pramana,
                    &key.to_le_bytes(),
                    Some(&mut journal),
                )
                .unwrap();
        }
        let extra_key = USER_DURABLE_SLOTS as u64 + 1;
        assert_eq!(
            store.write_user_durable(
                extra_key,
                EntityId::CORE,
                1,
                2,
                Vritti::Pramana,
                b"rejected",
                Some(&mut journal),
            ),
            Err(MemoryError::Full)
        );
        assert_eq!(journal.len(), USER_DURABLE_SLOTS);
        assert_eq!(
            store.read_user_durable(extra_key),
            Err(MemoryError::Missing)
        );

        // The last log entry must remain available for a valid update.
        store
            .write_user_durable(
                1,
                EntityId::CORE,
                1,
                3,
                Vritti::Pramana,
                b"updated",
                Some(&mut journal),
            )
            .unwrap();
        let mut recovered = SmrtiStore::new();
        assert_eq!(journal.replay_into(&mut recovered), USER_DURABLE_SLOTS + 1);
        assert_eq!(recovered.read_user_durable(1).unwrap().0, b"updated");
        for key in 1..=extra_key {
            assert_eq!(
                recovered.read_user_durable(key),
                store.read_user_durable(key)
            );
        }
    }

    #[test]
    fn full_journal_leaves_existing_record_and_replay_unchanged() {
        let mut store = SmrtiStore::new();
        let mut journal = InMemoryJournal::<1>::new();
        let committed = store
            .write_user_durable(
                1,
                EntityId::CORE,
                1,
                1,
                Vritti::Pramana,
                b"first",
                Some(&mut journal),
            )
            .unwrap();
        assert_eq!(
            store.write_user_durable(
                1,
                EntityId::CORE,
                1,
                2,
                Vritti::Pramana,
                b"second",
                Some(&mut journal),
            ),
            Err(MemoryError::Full)
        );
        let mut recovered = SmrtiStore::new();
        assert_eq!(journal.replay_into(&mut recovered), 1);
        let expected = (b"first".as_slice(), committed);
        assert_eq!(store.read_user_durable(1).unwrap(), expected);
        assert_eq!(recovered.read_user_durable(1).unwrap(), expected);
    }

    #[test]
    fn replay_reports_apply_failure_and_never_skips_to_a_later_record() {
        let mut log = InMemoryJournal::<3>::new();
        let mut source = SmrtiStore::new();
        for key in 1..=3 {
            source
                .write_user_durable(
                    key,
                    EntityId::CORE,
                    1,
                    key,
                    Vritti::Pramana,
                    b"log",
                    Some(&mut log),
                )
                .unwrap();
        }
        let mut target = SmrtiStore::new();
        target
            .write_user_durable(2, EntityId::CORE, 2, 1, Vritti::Pramana, b"newer", None)
            .unwrap();
        let report = log.replay_checked(&mut target);
        assert_eq!(report.applied, 1);
        assert_eq!(report.error, Some(MemoryError::StaleOrCorrupt));
        assert_eq!(target.read_user_durable(1).unwrap().0, b"log");
        assert_eq!(target.read_user_durable(2).unwrap().0, b"newer");
        assert_eq!(target.read_user_durable(3), Err(MemoryError::Missing));
    }

    #[test]
    fn failed_append_after_preflight_does_not_publish() {
        struct FailedLog;
        impl super::MemoryJournal for FailedLog {
            fn preflight(&self) -> Result<(), MemoryError> {
                Ok(())
            }
            fn append(&mut self, _: super::JournalEntry) -> Result<(), MemoryError> {
                Err(MemoryError::Full)
            }
        }
        let mut store = SmrtiStore::new();
        assert_eq!(
            store.write_user_durable(
                1,
                EntityId::CORE,
                1,
                1,
                Vritti::Pramana,
                b"pending",
                Some(&mut FailedLog)
            ),
            Err(MemoryError::Full)
        );
        assert_eq!(store.read_user_durable(1), Err(MemoryError::Missing));
    }

    #[test]
    fn journal_replay_stops_cleanly_on_truncated_tail() {
        let mut s = SmrtiStore::new();
        let mut j = InMemoryJournal::<8>::new();
        s.write_user_durable(
            1,
            EntityId::CORE,
            1,
            1,
            Vritti::Pramana,
            b"good-1",
            Some(&mut j),
        )
        .unwrap();
        s.write_user_durable(
            2,
            EntityId::CORE,
            1,
            2,
            Vritti::Pramana,
            b"partial",
            Some(&mut j),
        )
        .unwrap();
        j.corrupt_last();

        let mut recovered = SmrtiStore::new();
        let report = j.replay_checked(&mut recovered);
        assert_eq!(report.applied, 1);
        assert_eq!(report.error, Some(MemoryError::StaleOrCorrupt));
        assert_eq!(recovered.read_user_durable(1).unwrap().0, b"good-1");
        assert_eq!(recovered.read_user_durable(2), Err(MemoryError::Missing));
    }
}
