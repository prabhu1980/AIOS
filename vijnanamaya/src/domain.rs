// L2 scalar policy. Bits 63..32 bind one private generation, 31..30
// select protocol v1, 29..27 encode the operation and 26..0 its payload.
// Zero always means no valid decision. Resource consumption remains external.

pub const READY: u64 = 8;
pub const ADMIT: u64 = 9;
pub const DENY: u64 = 10;
pub const PAUSED: u64 = 11;
pub const UNAVAILABLE: u64 = 12;
pub const DEFER: u64 = 13;
pub const CONTAIN: u64 = 14;
pub const PROBE: u64 = 15;

pub const Q: u64 = b'Q' as u64;
pub const P: u64 = b'P' as u64;
pub const B: u64 = b'B' as u64;
pub const HB_CLIENT: u64 = 1;
pub const HB_Q: u64 = 2;
pub const HB_P: u64 = 4;

const V1: u64 = 1 << 30;
const KIND: u64 = 1 << 27;
const PAYLOAD: u64 = KIND - 1;
const LIMIT: u64 = 64;

#[inline(always)]
pub const fn init(gen: u32) -> u64 {
    ((gen as u64) << 32) | V1
}

/// A holder and its requested initial budget, never a kernel authority.
#[inline(always)]
pub const fn admit(gen: u32, id: u64, credits: u32) -> u64 {
    if id > 0xffff || credits > 0x7ff {
        return 0;
    }
    init(gen) | KIND | ((credits as u64) << 16) | id
}

/// Each readiness and permission fact refers to one lane's current incarnation.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
pub const fn request(
    gen: u32,
    lane: u8,
    paused: bool,
    q_ready: bool,
    p_ready: bool,
    q_permitted: bool,
    p_permitted: bool,
    busy: bool,
    client: u32,
    q: u32,
    p: u32,
) -> u64 {
    let tag = match lane {
        b'Q' => 5,
        b'P' => 6,
        b'B' => 7,
        _ => return 0,
    };
    if client > 127 || q > 127 || p > 127 {
        return 0;
    }
    init(gen)
        | (tag * KIND)
        | paused as u64
        | ((q_ready as u64) << 1)
        | ((p_ready as u64) << 2)
        | ((q_permitted as u64) << 3)
        | ((p_permitted as u64) << 4)
        | ((busy as u64) << 5)
        | ((client as u64) << 6)
        | ((q as u64) << 13)
        | ((p as u64) << 20)
}

#[inline(always)]
pub const fn recovery(gen: u32, witness: bool, peer_credits: u32) -> u64 {
    if peer_credits > 127 {
        return 0;
    }
    init(gen) | (2 * KIND) | ((peer_credits as u64) << 1) | witness as u64
}

#[inline(always)]
pub const fn heartbeat(gen: u32, q_ready: bool, p_ready: bool) -> u64 {
    init(gen) | (3 * KIND) | ((p_ready as u64) << 1) | q_ready as u64
}

/// A fresh private page accepts exactly one initialization. All later
/// evaluations are read-only. Only the mechanism can install a fresh page.
#[inline(always)]
pub fn invoke(op: u64, state: &mut [u64; 64]) -> u64 {
    let generation = (op >> 32) as u32;
    if generation == 0 || op & (3 << 30) != V1 {
        return 0;
    }
    let tag = (op >> 27) & 7;
    let body = op & PAYLOAD;
    if tag == 0 {
        if state[0] != 0 || body != 0 {
            return 0;
        }
        state[0] = op;
        return READY;
    }
    if state[0] != init(generation) {
        return 0;
    }
    if tag & 4 != 0 {
        // Bits 0 and 1 select Q and P. Both bits select the paired operation.
        let lanes = tag & 3;
        let client = (body >> 6) & 127;
        let q = (body >> 13) & 127;
        let p = body >> 20;
        if lanes == 0 || client > LIMIT || q > LIMIT || p > LIMIT {
            return 0;
        }
        if body & 1 != 0 {
            return PAUSED;
        }
        if (body >> 1) & lanes != lanes {
            return UNAVAILABLE;
        }
        if (body >> 3) & lanes != lanes
            || body & 32 != 0
            || client < 1 + (lanes == 3) as u64
            || (lanes & 1 != 0 && q == 0)
            || (lanes & 2 != 0 && p == 0)
        {
            return DEFER;
        }
        if lanes == 3 {
            return B;
        }
        return if lanes == 1 { Q } else { P };
    }
    if tag == 1 {
        let id = body & 0xffff;
        let budget = body >> 16;
        if (800..=802).contains(&id) && budget != 0 && budget <= LIMIT {
            return ADMIT;
        }
        return DENY;
    }
    if tag == 2 {
        let credit = body >> 1;
        if credit > LIMIT {
            return 0;
        }
        if body & 1 == 0 {
            return CONTAIN;
        }
        return if credit == 0 { DEFER } else { PROBE };
    }
    if body > 3 {
        return 0;
    }
    HB_CLIENT | (body << 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(gen: u32) -> [u64; 64] {
        let mut state = [0; 64];
        assert_eq!(invoke(init(gen), &mut state), READY);
        state
    }

    #[test]
    fn only_a_fresh_domain_accepts_a_nonzero_generation() {
        let mut page = [0; 64];
        assert_eq!(invoke(init(0), &mut page), 0);
        assert_eq!(invoke(init(1) | 1, &mut page), 0);
        assert_eq!(invoke(admit(1, 800, 64), &mut page), 0);
        assert_eq!(page, [0; 64]);
        assert_eq!(invoke(init(1), &mut page), READY);
        let first = page;
        let mut replacement = fresh(u32::MAX);
        for next in [1, 2, u32::MAX] {
            assert_eq!(invoke(init(next), &mut page), 0);
        }
        for stale in [
            admit(1, 800, 64),
            request(1, b'Q', false, true, false, true, false, false, 1, 1, 0),
            recovery(1, true, 1),
            heartbeat(1, true, true),
        ] {
            assert_ne!(invoke(stale, &mut page), 0);
            assert_eq!(invoke(stale, &mut replacement), 0);
        }
        assert_eq!(invoke(admit(u32::MAX, 801, 64), &mut replacement), ADMIT);
        assert_eq!(page, first);
        assert_eq!(replacement, fresh(u32::MAX));
        assert_eq!(first[0], init(1));
        assert_eq!(first[1..], [0; 63]);
    }

    #[test]
    fn startup_permissions_are_bounded_before_narrowing() {
        let mut state = fresh(9);
        for id in [0, 799, 800, 801, 802, 803, 65535] {
            for credit in [0, 1, 63, 64, 65, 2047] {
                let expected = if [800, 801, 802].contains(&id) && (1..=64).contains(&credit) {
                    ADMIT
                } else {
                    DENY
                };
                assert_eq!(invoke(admit(9, id, credit), &mut state), expected);
            }
        }
        assert_eq!(admit(9, 65536 + 800, 64), 0);
        assert_eq!(admit(9, u64::MAX, 64), 0);
        assert_eq!(admit(9, 800, 2048 + 64), 0);
        assert_eq!(state, fresh(9));
    }

    #[test]
    fn ordinary_verdict_matches_the_independent_service_table() {
        let mut state = fresh(3);
        for lane in [b'Q', b'P', b'B'] {
            let needs_q = lane != b'P';
            let needs_p = lane != b'Q';
            for flags in 0..64 {
                let paused = flags & 1 != 0;
                let qr = flags & 2 != 0;
                let pr = flags & 4 != 0;
                let qp = flags & 8 != 0;
                let pp = flags & 16 != 0;
                let busy = flags & 32 != 0;
                for c in [0, 1, 2, 63, 64] {
                    for q in [0, 1, 2, 63, 64] {
                        for p in [0, 1, 2, 63, 64] {
                            let expected = if paused {
                                PAUSED
                            } else if (needs_q && !qr) || (needs_p && !pr) {
                                UNAVAILABLE
                            } else if busy
                                || (needs_q && (!qp || q == 0))
                                || (needs_p && (!pp || p == 0))
                                || c < u32::from(needs_q) + u32::from(needs_p)
                            {
                                DEFER
                            } else {
                                u64::from(lane)
                            };
                            let word = request(3, lane, paused, qr, pr, qp, pp, busy, c, q, p);
                            assert_eq!(invoke(word, &mut state), expected);
                        }
                    }
                }
            }
        }
        assert_eq!(state, fresh(3));
    }

    #[test]
    fn witness_credits_and_live_heartbeats_are_independent() {
        let mut state = fresh(6);
        assert_eq!(invoke(recovery(6, true, 0), &mut state), DEFER);
        for n in 0..=64 {
            assert_eq!(invoke(recovery(6, false, n), &mut state), CONTAIN);
            if n > 0 {
                assert_eq!(invoke(recovery(6, true, n), &mut state), PROBE);
            }
        }
        for (q, p, mask) in [
            (true, true, HB_CLIENT | HB_P | HB_Q),
            (true, false, HB_CLIENT | HB_Q),
            (false, true, HB_CLIENT | HB_P),
            (false, false, HB_CLIENT),
        ] {
            assert_eq!(invoke(heartbeat(6, q, p), &mut state), mask);
        }
        assert_eq!(state, fresh(6));
    }

    #[test]
    fn malformed_and_overwide_messages_have_no_authority() {
        let mut state = fresh(1);
        let valid = request(1, b'B', false, true, true, true, true, false, 2, 1, 1);
        assert_eq!(invoke(valid, &mut state), B);
        for op in [
            0,
            u64::MAX,
            valid ^ V1,
            valid | (1 << 31),
            init(1) | (4 * KIND),
            heartbeat(1, true, true) | 4,
            recovery(1, true, 1) | 256,
            request(1, b'F', false, true, true, true, true, false, 2, 1, 1),
        ] {
            assert_eq!(invoke(op, &mut state), 0);
        }
        for bad in [65, 127, 128, 129, u32::MAX] {
            assert_eq!(invoke(recovery(1, true, bad), &mut state), 0);
            for (c, q, p) in [(bad, 1, 1), (2, bad, 1), (2, 1, bad)] {
                let op = request(1, b'B', false, true, true, true, true, false, c, q, p);
                assert_eq!(invoke(op, &mut state), 0);
            }
        }
        assert_eq!(state, fresh(1));
    }
}
