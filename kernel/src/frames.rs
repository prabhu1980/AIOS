//! Scoped 4 KiB frames. UEFI requires a one-time transfer of physical pages
//! from the final memory map. Only host fixtures have inline storage.
#![forbid(unsafe_code)]

use crate::{CallerContext, Kernel, VitalityAuthority};
use aios_contracts::EntityId;
use core::ops::Range;

mod staging;
pub use staging::{StageBuffer, StagingPort, StagingRight};

pub const PAGE_SIZE: usize = 4096;
pub const ORDINARY: usize = 4;
const STAGING_SLOT: usize = ORDINARY - 1;
pub const TOTAL: usize = ORDINARY + 1;
const READERS: usize = 3;

#[cfg(not(target_os = "uefi"))]
#[repr(align(4096))]
struct Page([u8; PAGE_SIZE]);

/// Startup delegates allocation, never a frame or the right to use another
/// caller's memory. Repeated grants to one owner share the same live charge.
#[derive(Debug, PartialEq, Eq)]
pub struct Allocation {
    owner: CallerContext,
    limit: usize,
    reserved: bool,
}

type Physical = [&'static mut [u8; PAGE_SIZE]; TOTAL];

struct Backing {
    physical: Option<Physical>,
    #[cfg(not(target_os = "uefi"))]
    local: [Page; TOTAL],
}

impl Backing {
    const fn new() -> Self {
        Self {
            physical: None,
            #[cfg(not(target_os = "uefi"))]
            local: [const { Page([0; PAGE_SIZE]) }; TOTAL],
        }
    }

    fn read(&self, slot: usize) -> Result<&[u8; PAGE_SIZE], Failure> {
        if let Some(pages) = &self.physical {
            return Ok(pages[slot]);
        }
        #[cfg(not(target_os = "uefi"))]
        return Ok(&self.local[slot].0);
        #[cfg(target_os = "uefi")]
        Err(Failure::Exhausted)
    }

    fn write(&mut self, slot: usize) -> Result<&mut [u8; PAGE_SIZE], Failure> {
        if let Some(pages) = &mut self.physical {
            return Ok(pages[slot]);
        }
        #[cfg(not(target_os = "uefi"))]
        return Ok(&mut self.local[slot].0);
        #[cfg(target_os = "uefi")]
        Err(Failure::Exhausted)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Frame {
    owner: CallerContext,
    slot: usize,
    generation: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Ticket {
    frame: Frame,
    transfer: u64,
    length: usize,
    direction: Direction,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    ToDevice,
    FromDevice,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Failure {
    Exhausted,
    Stale,
    Denied,
    Busy,
    Bounds,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Settlement {
    /// The trusted transport attested this exact number of bytes.
    Delivered(usize),
    /// Owner retired before completion. All data was discarded.
    Retired,
    /// No buffer was issued and the transport withdrew its reservation.
    Cancelled,
    /// A transfer failed or the reported completion was invalid.
    Aborted,
}

#[derive(Clone, Copy)]
struct State {
    generation: u64,
    owner: Option<CallerContext>,
    readers: [Option<CallerContext>; READERS],
    active: Option<Ticket>,
    issued: bool,
}

impl State {
    fn matches(&self, frame: Frame) -> bool {
        // A retiring pin retains the owner after revocation. A handle from
        // another instance cannot name this slot even at equal generations.
        self.generation == frame.generation
            && self.owner.or_else(|| self.active.map(|t| t.frame.owner)) == Some(frame.owner)
    }
}

pub(crate) struct Pool {
    slots: [State; TOTAL],
    staging: Option<CallerContext>,
    next: u64,
    bytes: Backing,
}

impl Pool {
    pub(crate) const fn new() -> Self {
        Self {
            slots: [State {
                generation: 0,
                owner: None,
                readers: [None; READERS],
                active: None,
                issued: false,
            }; TOTAL],
            staging: None,
            next: 1,
            bytes: Backing::new(),
        }
    }
    fn allocate(&mut self, owner: CallerContext, range: Range<usize>) -> Result<Frame, Failure> {
        #[cfg(target_os = "uefi")]
        if self.bytes.physical.is_none() {
            return Err(Failure::Exhausted);
        }
        for slot in range {
            let s = &mut self.slots[slot];
            if s.owner.is_none() && s.active.is_none() && s.generation < u64::MAX {
                s.generation += 1;
                s.owner = Some(owner);
                return Ok(Frame {
                    owner,
                    slot,
                    generation: s.generation,
                });
            }
        }
        Err(Failure::Exhausted)
    }

    fn get(&mut self, frame: Frame) -> Result<&mut State, Failure> {
        self.slots
            .get_mut(frame.slot)
            .filter(|s| s.matches(frame))
            .ok_or(Failure::Stale)
    }

    fn retire_slot(&mut self, index: usize) {
        let s = &mut self.slots[index];
        s.owner = None;
        s.readers.fill(None);
        if s.active.is_none() {
            if let Ok(bytes) = self.bytes.write(index) {
                bytes.fill(0);
            }
        }
    }

    pub(crate) fn retire(&mut self, id: EntityId) {
        if self.staging.is_some_and(|owner| owner.entity() == id) {
            self.staging = None;
        }
        for slot in 0..TOTAL {
            let s = &mut self.slots[slot];
            if s.owner.is_some_and(|o| o.entity() == id) {
                self.retire_slot(slot);
            } else {
                for r in &mut s.readers {
                    if r.is_some_and(|c| c.entity() == id) {
                        *r = None;
                    }
                }
            }
        }
    }
}

impl Kernel {
    /// Boot supplies initialized, disjoint page borrows in slot order. No
    /// replacement is allowed after installation or first use of this pool.
    #[cfg(any(target_os = "uefi", test))]
    pub fn install_frame_pages(&mut self, mut pages: Physical) -> Result<(), Failure> {
        if self.pages.bytes.physical.is_some() || self.pages.slots.iter().any(|s| s.generation != 0)
        {
            return Err(Failure::Busy);
        }
        if pages
            .iter()
            .any(|page| page.as_ptr() as usize % PAGE_SIZE != 0)
        {
            return Err(Failure::Bounds);
        }
        for page in pages.iter_mut() {
            page.fill(0);
        }
        self.pages.bytes.physical = Some(pages);
        Ok(())
    }

    pub fn frames_in_use(&self) -> usize {
        self.pages
            .slots
            .iter()
            .filter(|s| s.owner.is_some() || s.active.is_some())
            .count()
    }
    pub fn pinned(&self) -> usize {
        self.pages
            .slots
            .iter()
            .filter(|s| s.active.is_some())
            .count()
    }

    /// Issue an ordinary page allowance to one live incarnation.
    pub fn delegate_allocation(
        &self,
        authority: VitalityAuthority,
        owner: CallerContext,
        limit: usize,
    ) -> Result<Allocation, Failure> {
        if !self.authorize_creator(authority) || !self.caller_is_live(owner) {
            return Err(Failure::Denied);
        }
        if !(1..=ORDINARY).contains(&limit) {
            return Err(Failure::Bounds);
        }
        Ok(Allocation {
            owner,
            limit,
            reserved: false,
        })
    }

    /// Startup alone can delegate the independent reserve.
    pub fn delegate_reserve(
        &self,
        authority: VitalityAuthority,
        owner: CallerContext,
    ) -> Result<Allocation, Failure> {
        if !self.authorize_creator(authority) || !self.caller_is_live(owner) {
            return Err(Failure::Denied);
        }
        Ok(Allocation {
            owner,
            limit: 1,
            reserved: true,
        })
    }

    /// Allocate only within a delegated bank. A retired page with a pending
    /// ticket remains charged until settlement, even after frame_release.
    pub fn frame_allocate(&mut self, right: &Allocation) -> Result<Frame, Failure> {
        if !self.caller_is_live(right.owner) {
            return Err(Failure::Stale);
        }
        let range = if right.reserved {
            ORDINARY..TOTAL
        } else if self.pages.staging.is_some() {
            0..STAGING_SLOT
        } else {
            0..ORDINARY
        };
        let used = self.pages.slots[range.clone()]
            .iter()
            .filter(|s| {
                s.owner == Some(right.owner)
                    || s.active.is_some_and(|t| t.frame.owner == right.owner)
            })
            .count();
        if used >= right.limit {
            return Err(Failure::Exhausted);
        }
        self.pages.allocate(right.owner, range)
    }

    fn owned(&mut self, caller: CallerContext, frame: Frame) -> Result<&mut State, Failure> {
        if !self.caller_is_live(caller) {
            return Err(Failure::Stale);
        }
        let s = self.pages.get(frame)?;
        if s.owner != Some(caller) {
            return Err(Failure::Denied);
        }
        Ok(s)
    }

    pub fn frame_share(
        &mut self,
        owner: CallerContext,
        frame: Frame,
        reader: CallerContext,
    ) -> Result<(), Failure> {
        if !self.caller_is_live(reader) || owner == reader {
            return Err(Failure::Denied);
        }
        let s = self.owned(owner, frame)?;
        if s.active.is_some() {
            return Err(Failure::Busy);
        }
        if !s.readers.contains(&Some(reader)) {
            *s.readers
                .iter_mut()
                .find(|x| x.is_none())
                .ok_or(Failure::Exhausted)? = Some(reader);
        }
        Ok(())
    }

    pub fn frame_unshare(
        &mut self,
        owner: CallerContext,
        frame: Frame,
        reader: CallerContext,
    ) -> Result<(), Failure> {
        let s = self.owned(owner, frame)?;
        *s.readers
            .iter_mut()
            .find(|x| **x == Some(reader))
            .ok_or(Failure::Denied)? = None;
        Ok(())
    }

    pub fn frame_read(&self, who: CallerContext, frame: Frame) -> Result<&[u8], Failure> {
        if !self.caller_is_live(who) {
            return Err(Failure::Stale);
        }
        let s = &self.pages.slots[frame.slot];
        if !s.matches(frame) {
            return Err(Failure::Stale);
        }
        if s.active.is_some() {
            return Err(Failure::Busy);
        }
        if s.owner == Some(who) || s.readers.contains(&Some(who)) {
            Ok(self.pages.bytes.read(frame.slot)?)
        } else {
            Err(Failure::Denied)
        }
    }

    pub fn frame_write(
        &mut self,
        owner: CallerContext,
        frame: Frame,
    ) -> Result<&mut [u8], Failure> {
        let s = self.owned(owner, frame)?;
        if s.active.is_some() || s.readers.iter().any(Option::is_some) {
            return Err(Failure::Busy);
        }
        Ok(self.pages.bytes.write(frame.slot)?)
    }

    pub fn frame_release(&mut self, owner: CallerContext, frame: Frame) -> Result<(), Failure> {
        self.owned(owner, frame)?;
        self.pages.retire_slot(frame.slot);
        Ok(())
    }

    pub fn pin(
        &mut self,
        owner: CallerContext,
        frame: Frame,
        length: usize,
        direction: Direction,
    ) -> Result<Ticket, Failure> {
        if self.gate.closed() {
            return Err(Failure::Denied);
        }
        if !(1..=PAGE_SIZE).contains(&length) {
            return Err(Failure::Bounds);
        }
        self.frame_write(owner, frame)?;
        let transfer = self.pages.next;
        self.pages.next = transfer.checked_add(1).ok_or(Failure::Exhausted)?;
        let ticket = Ticket {
            frame,
            transfer,
            length,
            direction,
        };
        let s = self.pages.get(frame)?;
        s.active = Some(ticket);
        s.issued = false;
        Ok(ticket)
    }

    fn claim(&mut self, ticket: Ticket, direction: Direction) -> Result<usize, Failure> {
        let s = self.pages.get(ticket.frame)?;
        if s.owner.is_none() || s.active != Some(ticket) || s.issued {
            return Err(Failure::Stale);
        }
        if ticket.direction != direction {
            return Err(Failure::Denied);
        }
        s.issued = true;
        Ok(ticket.frame.slot)
    }

    pub fn transfer_out(&mut self, ticket: Ticket) -> Result<&[u8], Failure> {
        let slot = self.claim(ticket, Direction::ToDevice)?;
        Ok(&self.pages.bytes.read(slot)?[..ticket.length])
    }

    pub fn transfer_in(&mut self, ticket: Ticket) -> Result<&mut [u8], Failure> {
        let slot = self.claim(ticket, Direction::FromDevice)?;
        let buffer = &mut self.pages.bytes.write(slot)?[..ticket.length];
        // Never mix an earlier payload with a new inbound receipt.
        buffer.fill(0);
        Ok(buffer)
    }

    /// Settle once, after the borrow ends and the endpoint is quiescent.
    /// No bus master is granted a page. The trusted transport reports None
    /// on cancellation or failure. Some(n) explicitly accepts an inbound
    /// prefix (including an empty poll) or confirms a complete outbound send.
    /// A transport requiring an exact read must report None for a short read.
    /// A rejected receipt still ends the pin. A stale ticket changes nothing.
    pub fn settle(
        &mut self,
        ticket: Ticket,
        completed: Option<usize>,
    ) -> Result<Settlement, Failure> {
        let s = self.pages.get(ticket.frame)?;
        if s.active != Some(ticket) {
            return Err(Failure::Stale);
        }
        s.active = None;
        let issued = core::mem::take(&mut s.issued);
        if s.owner.is_none() {
            self.pages.bytes.write(ticket.frame.slot)?.fill(0);
            return Ok(Settlement::Retired);
        }
        if !issued && completed.is_none() {
            return Ok(Settlement::Cancelled);
        }
        let accepted = completed.filter(|&n| {
            issued
                && match ticket.direction {
                    Direction::FromDevice => n <= ticket.length,
                    Direction::ToDevice => n == ticket.length,
                }
        });
        if ticket.direction == Direction::FromDevice {
            // Discard any unconfirmed suffix, including bytes outside the pin.
            self.pages.bytes.write(ticket.frame.slot)?[accepted.unwrap_or(0)..].fill(0);
        }
        Ok(accepted.map_or(Settlement::Aborted, Settlement::Delivered))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn backing() -> Physical {
        core::array::from_fn(|_| &mut Box::leak(Box::new(Page([0xab; PAGE_SIZE]))).0)
    }

    #[test]
    fn lifecycle_only_right_cannot_delegate_boot_resources() {
        let mut k = Kernel::new();
        let creator = k.mint_vitality().unwrap();
        let life = creator.lifecycle_only().lifecycle_only();
        let (actor, cap) = k.admit(life, EntityId(42)).unwrap();
        assert_eq!(k.delegate_allocation(life, actor, 1), Err(Failure::Denied));
        assert_eq!(k.delegate_reserve(life, actor), Err(Failure::Denied));
        assert_eq!(
            k.delegate_staging(life, actor, cap, 1, 8),
            Err(Failure::Denied)
        );
        let grant = k.delegate_allocation(creator, actor, 1).unwrap();
        k.frame_allocate(&grant).unwrap();
        assert!(k.revoke_entity(life, actor.entity()));
        assert_eq!(k.frames_in_use(), 0);
        assert_eq!(k.frame_allocate(&grant), Err(Failure::Stale));
    }

    #[test]
    fn equal_first_slots_in_two_kernels_have_separate_ownership() {
        let id = EntityId(42);
        let (mut a, mut b) = (Kernel::new(), Kernel::new());
        let ka = a.mint_vitality().unwrap();
        let kb = b.mint_vitality().unwrap();
        assert!(b.admit(ka, id).is_none());
        let (x, _) = a.admit(ka, id).unwrap();
        let (y, _) = b.admit(kb, id).unwrap();
        assert!(!b.caller_is_live(x));
        let ax = a.delegate_allocation(ka, x, 1).unwrap();
        let by = b.delegate_allocation(kb, y, 1).unwrap();
        assert_eq!(b.frame_allocate(&ax), Err(Failure::Stale));
        let f = a.frame_allocate(&ax).unwrap();
        let g = b.frame_allocate(&by).unwrap();
        assert_eq!((f.slot, f.generation), (g.slot, g.generation));
        assert_eq!(b.frame_write(y, f), Err(Failure::Stale));
        let tx = a.pin(x, f, 1, Direction::ToDevice).unwrap();
        let ty = b.pin(y, g, 1, Direction::ToDevice).unwrap();
        assert_eq!(b.settle(tx, None), Err(Failure::Stale));
        assert_eq!(b.pinned(), 1);
        assert_eq!(b.settle(ty, None), Ok(Settlement::Cancelled));
        assert_eq!(a.settle(tx, None), Ok(Settlement::Cancelled));
    }

    #[test]
    fn installed_pages_supply_each_slot_once_and_stay_in_their_class() {
        let mut k = Kernel::new();
        let a = k.mint_vitality().unwrap();
        let (owner, _) = k.admit(a, EntityId(100)).unwrap();
        let ordinary = k.delegate_allocation(a, owner, ORDINARY).unwrap();
        let reserve = k.delegate_reserve(a, owner).unwrap();
        let pages = backing();
        let expected = pages.each_ref().map(|p| p.as_ptr() as usize);
        k.install_frame_pages(pages).unwrap();
        assert_eq!(k.install_frame_pages(backing()), Err(Failure::Busy));
        for (index, expected) in expected.into_iter().enumerate() {
            let f = if index < ORDINARY {
                k.frame_allocate(&ordinary).unwrap()
            } else {
                assert_eq!(k.frame_allocate(&ordinary), Err(Failure::Exhausted));
                k.frame_allocate(&reserve).unwrap()
            };
            let page = k.frame_write(owner, f).unwrap();
            assert_eq!(page.as_ptr() as usize, expected);
            assert!(page.iter().all(|b| *b == 0));
            page[0] = 77;
        }
        assert!(k.revoke_entity(a, owner.entity()));
        assert_eq!(k.frames_in_use(), 0);
        for i in 0..TOTAL {
            assert!(k.pages.bytes.read(i).unwrap().iter().all(|b| *b == 0));
        }
    }

    #[test]
    fn reject_misalignment_before_installing_or_mutating_any_slot() {
        #[repr(align(4096))]
        struct Odd([u8; PAGE_SIZE + 1]);
        let mut pages = backing();
        let block = Box::leak(Box::new(Odd([0x33; PAGE_SIZE + 1])));
        pages[ORDINARY] = (&mut block.0[1..]).try_into().unwrap();
        let mut k = Kernel::new();
        assert_eq!(k.install_frame_pages(pages), Err(Failure::Bounds));
        assert!(k.pages.bytes.physical.is_none());
        k.install_frame_pages(backing()).unwrap();
    }

    #[test]
    fn allocation_budget_survives_regrant_and_late_completion_but_not_retirement() {
        let mut k = Kernel::new();
        let creator = k.mint_vitality().unwrap();
        let (owner, _) = k.admit(creator, EntityId(100)).unwrap();
        let (peer, _) = k.admit(creator, EntityId(101)).unwrap();
        for invalid in [0, ORDINARY + 1, usize::MAX] {
            assert_eq!(
                k.delegate_allocation(creator, owner, invalid),
                Err(Failure::Bounds)
            );
        }
        let wrong = VitalityAuthority::mint(0);
        assert_eq!(k.delegate_allocation(wrong, owner, 1), Err(Failure::Denied));
        assert_eq!(k.delegate_reserve(wrong, owner), Err(Failure::Denied));

        let pages = k.delegate_allocation(creator, owner, 1).unwrap();
        let again = k.delegate_allocation(creator, owner, 1).unwrap();
        let spare = k.delegate_reserve(creator, peer).unwrap();
        let f = k.frame_allocate(&pages).unwrap();
        assert!(f.slot < ORDINARY);
        assert_eq!(k.frame_allocate(&again), Err(Failure::Exhausted));
        let reserved = k.frame_allocate(&spare).unwrap();
        assert_eq!(reserved.slot, ORDINARY);
        assert_eq!(k.frame_write(owner, reserved), Err(Failure::Denied));
        assert_eq!(k.frame_write(peer, f), Err(Failure::Denied));
        let t = k.pin(owner, f, 1, Direction::ToDevice).unwrap();
        k.frame_release(owner, f).unwrap();
        assert_eq!(k.frame_allocate(&pages), Err(Failure::Exhausted));
        assert_eq!(k.settle(t, None), Ok(Settlement::Retired));
        let fresh = k.frame_allocate(&pages).unwrap();
        assert_ne!(fresh, f);
        assert!(k.revoke_entity(creator, owner.entity()));
        assert!(k.revoke_entity(creator, peer.entity()));
        k.admit(creator, owner.entity()).unwrap();
        k.admit(creator, peer.entity()).unwrap();
        assert_eq!(k.frame_allocate(&pages), Err(Failure::Stale));
        assert_eq!(k.frame_allocate(&spare), Err(Failure::Stale));
        assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
    }

    #[test]
    fn reader_grants_end_before_write_and_cannot_follow_reused_identity() {
        let mut k = Kernel::new();
        let a = k.mint_vitality().unwrap();
        let (owner, _) = k.admit(a, EntityId(100)).unwrap();
        let (r, _) = k.admit(a, EntityId(101)).unwrap();
        let pages = k.delegate_allocation(a, owner, 1).unwrap();
        let f = k.frame_allocate(&pages).unwrap();
        let bytes = k.frame_write(owner, f).unwrap();
        assert_eq!(bytes.as_ptr() as usize % PAGE_SIZE, 0);
        bytes[0] = 42;
        k.frame_share(owner, f, r).unwrap();
        assert_eq!(k.frame_read(r, f).unwrap()[0], 42);
        assert_eq!(k.frame_write(r, f), Err(Failure::Denied));
        assert_eq!(k.frame_write(owner, f), Err(Failure::Busy));
        assert_eq!(
            k.pin(owner, f, 1, Direction::FromDevice),
            Err(Failure::Busy)
        );
        k.frame_unshare(owner, f, r).unwrap();
        assert_eq!(k.frame_read(r, f), Err(Failure::Denied));
        k.frame_share(owner, f, r).unwrap();
        let (new, _) = k.admit(a, r.entity()).unwrap();
        assert_eq!(k.frame_read(new, f), Err(Failure::Denied));
        assert_eq!(k.frame_read(r, f), Err(Failure::Stale));
        k.frame_write(owner, f).unwrap()[0] = 3;
        k.frame_release(owner, f).unwrap();
        assert_eq!(k.frames_in_use(), 0);
    }

    #[test]
    fn exhaustion_preserves_reserve_and_a_retiring_transfer_never_aliases() {
        let mut k = Kernel::new();
        let a = k.mint_vitality().unwrap();
        let (mut peer, _) = k.admit(a, EntityId(200)).unwrap();
        for _ in 0..256 {
            let (o, _) = k.admit(a, EntityId(201)).unwrap();
            let pages = k.delegate_allocation(a, o, ORDINARY).unwrap();
            let other = k.delegate_allocation(a, peer, ORDINARY).unwrap();
            let protected = k.delegate_reserve(a, peer).unwrap();
            let f = k.frame_allocate(&pages).unwrap();
            for _ in 1..ORDINARY {
                k.frame_allocate(&other).unwrap();
            }
            assert_eq!(k.frame_allocate(&pages), Err(Failure::Exhausted));
            let reserve = k.frame_allocate(&protected).unwrap();
            assert_eq!(k.frame_allocate(&protected), Err(Failure::Exhausted));
            let ticket = k.pin(o, f, 16, Direction::FromDevice).unwrap();
            assert_eq!(k.transfer_out(ticket), Err(Failure::Denied));
            k.transfer_in(ticket).unwrap().fill(0xA5);
            assert_eq!(k.transfer_in(ticket), Err(Failure::Stale));
            assert_eq!(k.frame_read(o, f), Err(Failure::Busy));
            assert!(k.revoke_entity(a, o.entity()));
            assert_eq!(k.pinned(), 1);
            assert_eq!(k.frames_in_use(), TOTAL);
            assert_eq!(k.frame_allocate(&other), Err(Failure::Exhausted));
            assert_eq!(k.settle(ticket, Some(16)), Ok(Settlement::Retired));
            let g = k.frame_allocate(&other).unwrap();
            assert_eq!(g.slot, f.slot);
            assert_ne!(g.generation, f.generation);
            assert!(k.frame_read(peer, g).unwrap().iter().all(|x| *x == 0));
            let newer = k.pin(peer, g, 8, Direction::ToDevice).unwrap();
            assert_eq!(k.settle(ticket, Some(16)), Err(Failure::Stale));
            assert_eq!(k.transfer_out(newer).unwrap().len(), 8);
            assert_eq!(k.settle(newer, Some(8)), Ok(Settlement::Delivered(8)));
            k.frame_release(peer, reserve).unwrap();
            assert_eq!(k.pinned(), 0);
            assert!(k.revoke_entity(a, peer.entity()));
            assert_eq!(
                (
                    k.frames_in_use(),
                    k.holder_slots_in_use(),
                    k.capability_slots_in_use()
                ),
                (0, 0, 0)
            );
            let (next, _) = k.admit(a, EntityId(200)).unwrap();
            assert_ne!(next, peer);
            peer = next;
        }
    }

    #[test]
    fn inbound_commits_only_the_confirmed_prefix_and_scrubs_the_entire_tail() {
        let mut k = Kernel::new();
        let a = k.mint_vitality().unwrap();
        let (o, _) = k.admit(a, EntityId(13)).unwrap();
        let pages = k.delegate_allocation(a, o, 1).unwrap();
        let f = k.frame_allocate(&pages).unwrap();
        for (bound, n) in [(8, 3), (8, 0), (8, 8), (PAGE_SIZE, PAGE_SIZE)] {
            k.frame_write(o, f).unwrap().fill(0xA5);
            let t = k.pin(o, f, bound, Direction::FromDevice).unwrap();
            let buffer = k.transfer_in(t).unwrap();
            assert_eq!(buffer.len(), bound);
            assert!(buffer.iter().all(|&x| x == 0));
            buffer.fill(0x5A);
            assert_eq!(k.settle(t, Some(n)), Ok(Settlement::Delivered(n)));
            assert_eq!(k.settle(t, None), Err(Failure::Stale));
            assert_eq!(k.pinned(), 0);
            let page = k.frame_read(o, f).unwrap();
            assert!(page[..n].iter().all(|&x| x == 0x5A));
            assert!(page[n..].iter().all(|&x| x == 0));
        }
    }

    #[test]
    fn failed_or_invalid_receipts_release_once_without_publishing_inbound_bytes() {
        let mut k = Kernel::new();
        let a = k.mint_vitality().unwrap();
        let (o, _) = k.admit(a, EntityId(13)).unwrap();
        let pages = k.delegate_allocation(a, o, 1).unwrap();
        let f = k.frame_allocate(&pages).unwrap();
        for completed in [None, Some(9), Some(usize::MAX)] {
            k.frame_write(o, f).unwrap().fill(0xA5);
            let t = k.pin(o, f, 8, Direction::FromDevice).unwrap();
            k.transfer_in(t).unwrap()[..3].fill(0x5A);
            assert_eq!(k.settle(t, completed), Ok(Settlement::Aborted));
            assert_eq!(k.pinned(), 0);
            assert_eq!(k.settle(t, Some(3)), Err(Failure::Stale));
            assert!(k.frame_read(o, f).unwrap().iter().all(|&x| x == 0));
        }
        let t = k.pin(o, f, 8, Direction::FromDevice).unwrap();
        assert_eq!(k.settle(t, Some(0)), Ok(Settlement::Aborted));
        assert_eq!(k.pinned(), 0);
        let t = k.pin(o, f, 8, Direction::FromDevice).unwrap();
        k.transfer_in(t).unwrap().fill(0xA5);
        k.frame_release(o, f).unwrap();
        assert_eq!(k.settle(t, None), Ok(Settlement::Retired));
        let next = k.frame_allocate(&pages).unwrap();
        assert_eq!(next.slot, f.slot);
        assert_ne!(next.generation, f.generation);
        assert!(k.frame_read(o, next).unwrap().iter().all(|&x| x == 0));
    }

    #[test]
    fn outbound_requires_a_claim_and_full_confirmation_while_preserving_source() {
        let mut k = Kernel::new();
        let a = k.mint_vitality().unwrap();
        let (o, _) = k.admit(a, EntityId(13)).unwrap();
        let pages = k.delegate_allocation(a, o, 1).unwrap();
        let f = k.frame_allocate(&pages).unwrap();
        k.frame_write(o, f).unwrap().fill(0xA5);
        let unissued = k.pin(o, f, 8, Direction::ToDevice).unwrap();
        assert_eq!(k.settle(unissued, Some(8)), Ok(Settlement::Aborted));
        for completed in [None, Some(0), Some(7), Some(9)] {
            let t = k.pin(o, f, 8, Direction::ToDevice).unwrap();
            assert_eq!(k.transfer_out(t).unwrap(), &[0xA5; 8]);
            assert_eq!(k.settle(t, completed), Ok(Settlement::Aborted));
            assert_eq!(k.pinned(), 0);
            assert!(k.frame_read(o, f).unwrap().iter().all(|&x| x == 0xA5));
        }
    }

    #[test]
    fn invalid_bounds_and_late_cancellation_have_no_effect() {
        let mut k = Kernel::new();
        let a = k.mint_vitality().unwrap();
        let (o, _) = k.admit(a, EntityId(13)).unwrap();
        let pages = k.delegate_allocation(a, o, 1).unwrap();
        let f = k.frame_allocate(&pages).unwrap();
        for n in [0, PAGE_SIZE + 1, usize::MAX] {
            assert_eq!(k.pin(o, f, n, Direction::ToDevice), Err(Failure::Bounds));
        }
        let t = k.pin(o, f, 1, Direction::ToDevice).unwrap();
        assert_eq!(k.settle(t, None), Ok(Settlement::Cancelled));
        let t2 = k.pin(o, f, 1, Direction::ToDevice).unwrap();
        assert_eq!(k.settle(t, None), Err(Failure::Stale));
        k.frame_release(o, f).unwrap();
        assert_eq!(k.transfer_out(t2), Err(Failure::Stale));
        assert_eq!(k.settle(t2, None), Ok(Settlement::Retired));
        assert_eq!(k.frames_in_use(), 0);
    }
}
