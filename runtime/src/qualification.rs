//! Replay the three concrete snapshots in proofs/k7/K7.lean.
//! Runs before service admission, only in diagnostics and host tests.
//! Resetting counters or bypassing platform storage would invalidate this test.
#![forbid(unsafe_code)]

use aios_contracts::EntityId;
use aios_kernel::{
    frames::{Direction, Failure, Settlement, ORDINARY, TOTAL},
    Kernel, VitalityAuthority,
};

pub(crate) fn retirement(k: &mut Kernel, creator: VitalityAuthority) -> Result<(), Failure> {
    // Hold the other slots fixed to make allocation of A the only possible choice.
    let check = |ok: bool| if ok { Ok(()) } else { Err(Failure::Denied) };
    let q = EntityId(804);
    let p = EntityId(805);
    let (q1, _) = k.admit(creator, q).ok_or(Failure::Denied)?;
    let (peer, _) = k.admit(creator, p).ok_or(Failure::Denied)?;
    let active = k.delegate_allocation(creator, q1, 1)?;
    let f1 = k.frame_allocate(&active)?;
    let others = k.delegate_allocation(creator, peer, ORDINARY - 1)?;
    for _ in 1..ORDINARY {
        k.frame_allocate(&others)?;
    }
    let spare = k.delegate_reserve(creator, peer)?;
    let reserve = k.frame_allocate(&spare)?;
    k.frame_write(peer, reserve)?[0] = 0x5a;
    k.frame_write(q1, f1)?[0] = 0xc3;
    let t1 = k.pin(q1, f1, 1, Direction::ToDevice)?;
    check(k.transfer_out(t1)? == [0xc3] && k.frames_in_use() == TOTAL && k.pinned() == 1)?;

    check(k.revoke_entity(creator, q))?;
    let (q2, _) = k.admit(creator, q).ok_or(Failure::Denied)?;
    let fresh = k.delegate_allocation(creator, q2, 1)?;
    check(!k.caller_is_live(q1) && k.caller_is_live(q2))?;
    check(k.frame_allocate(&fresh) == Err(Failure::Exhausted))?;
    check(k.frames_in_use() == TOTAL && k.pinned() == 1)?;
    check(k.settle(t1, Some(1))? == Settlement::Retired)?;
    check(k.frames_in_use() == TOTAL - 1 && k.pinned() == 0)?;
    check(k.frame_allocate(&active) == Err(Failure::Stale))?;

    let f2 = k.frame_allocate(&fresh)?;
    check(f1 != f2 && k.frame_read(q2, f2)?.iter().all(|byte| *byte == 0))?;
    check(k.frame_read(q2, f1) == Err(Failure::Stale))?;
    let t2 = k.pin(q2, f2, 1, Direction::ToDevice)?;
    check(k.settle(t1, Some(1)) == Err(Failure::Stale))?;
    check(k.pinned() == 1 && k.frames_in_use() == TOTAL && k.transfer_out(t2)? == [0])?;
    check(k.settle(t2, Some(1))? == Settlement::Delivered(1))?;
    check(k.frame_read(peer, reserve)?[0] == 0x5a)?;
    check(k.revoke_entity(creator, q) && k.revoke_entity(creator, p))?;
    check(k.frames_in_use() == 0 && k.pinned() == 0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn k7_revoke_pin_readmit_settle_reuse_and_reject_duplicate() {
        let mut k = super::Kernel::new();
        let a = k.mint_vitality().unwrap();
        super::retirement(&mut k, a).unwrap();
        super::retirement(&mut k, a).unwrap();
    }
}
