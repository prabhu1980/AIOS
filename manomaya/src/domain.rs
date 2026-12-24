// Private L3 console role. A generation-bound caller supplies one scalar
// at a time. Bits 63..62 specify request v1, success or refusal. The next
// four bits are the verb, then lane (P=1), 25-bit attempt and 32-bit datum.
// The kernel owns actual receipts. Nothing in this page can issue an effect.

pub const INIT: u64 = 0;
pub const OPEN: u64 = 1;
pub const TARGET: u64 = 2;
pub const POLICY: u64 = 3;
pub const EPOCH: u64 = 4;
pub const TIME_HI: u64 = 5;
pub const TIME_LO: u64 = 6;
pub const TRACE_HI: u64 = 7;
pub const TRACE_LO: u64 = 8;
pub const FOCUS: u64 = 9;
pub const GRANT: u64 = 10;
pub const TAKE: u64 = 11;
pub const CANCEL: u64 = 12;
pub const CLOSE: u64 = 13;
pub const INSPECT: u64 = 14;
pub const FORGET: u64 = 15;

pub const MAX_ATTEMPT: u32 = (1 << 25) - 1;
pub const PEER_BIT: u32 = 1 << 25;
pub const DIRECT: u32 = 15; // well formed, direct, live ingress, fresh
pub const VERIFIED: u32 = 1;
pub const FAILED: u32 = 2;
pub const UNSENT: u32 = 3;
pub const CANCELLED: u32 = 4;

const REQUEST: u64 = 1 << 62;
const HIGH: u64 = 1 << 63;
const HEADER: u64 = 0xffff_ffff_0000_0000;

#[inline(always)]
pub const fn message(verb: u64, peer: bool, attempt: u32, data: u32) -> u64 {
    if verb > FORGET || attempt > MAX_ATTEMPT {
        return 0;
    }
    REQUEST | (verb << 58) | ((peer as u64) << 57) | ((attempt as u64) << 32) | data as u64
}

#[inline(always)]
pub const fn success(op: u64, data: u32) -> u64 {
    ((op & HEADER) ^ (REQUEST | HIGH)) | data as u64
}

#[inline(always)]
pub const fn refused(op: u64) -> u64 {
    (op & HEADER) | HIGH
}

#[inline(always)]
fn clear(s: &mut [u64; 64]) {
    s[3] = 0;
    s[4] = 0;
    s[5] = 0;
    s[6] = 0;
    s[8] = 0;
    s[9] = 0;
    s[10] = 0;
    s[11] = 0;
    s[13] = 0;
    s[14] = 0;
}

// s[0], s[7] and s[12] hold generation, last attempt and highest trace.
// s[3] is the next phase. The remaining active fields are cleared in
// separate scalar groups. Spent Q/P records start at 16/24,
// last terminal episodes at 32/40. No index is derived from the payload.
#[inline(always)]
pub fn invoke(op: u64, s: &mut [u64; 64]) -> u64 {
    if op >> 62 != 1 {
        return 0;
    }
    let verb = (op >> 58) & 15;
    let id = (op >> 32) & 0x03ff_ffff;
    let attempt = id & MAX_ATTEMPT as u64;
    let data = op as u32;
    let x = data as u64;
    let no = refused(op);
    let ack = success(op, data);
    if verb == INIT {
        if id != 0 || x == 0 || s[0] != 0 {
            return 0;
        }
        s[0] = x;
        return ack;
    }
    if s[0] == 0 {
        return 0;
    }
    let bank = ((op >> 57) as usize & 1) * 8;
    let spent = 16 + bank;
    let episode = 32 + bank;
    if verb == INSPECT {
        if attempt == 0 {
            return if id == 0 && x == 0 {
                success(op, s[4] as u32)
            } else {
                0
            };
        }
        if s[episode] != id {
            return no;
        }
        let value = if x == 0 {
            s[episode + 4]
        } else if x == 1 {
            s[episode + 1]
        } else if x == 64 {
            s[episode + 3] >> 32
        } else if x == 32 {
            s[episode + 3]
        } else {
            return 0;
        };
        return success(op, value as u32);
    }
    if verb == FORGET {
        if attempt != 0 || x == 0 {
            return 0;
        }
        if s[spent] != 0 && s[spent + 2] == x {
            return no;
        }
        if s[6] == x && s[4] & PEER_BIT as u64 == id {
            clear(s);
        }
        if s[episode + 2] == x {
            s[episode] = 0;
            s[episode + 1] = 0;
            s[episode + 2] = 0;
            s[episode + 3] = 0;
            s[episode + 4] = 0;
        }
        return ack;
    }
    if attempt == 0 {
        return 0;
    }
    if verb == CLOSE {
        if s[spent] != id || x == 0 || x > UNSENT as u64 {
            return no;
        }
        s[episode] = id;
        s[episode + 1] = s[spent + 1];
        s[episode + 2] = s[spent + 2];
        s[episode + 3] = s[spent + 3];
        s[episode + 4] = x;
        s[spent] = 0;
        s[spent + 1] = 0;
        s[spent + 2] = 0;
        s[spent + 3] = 0;
        return ack;
    }
    if verb == OPEN {
        if attempt <= s[7] || s[3] != 0 || s[spent] != 0 {
            return no;
        }
        s[7] = attempt;
        s[3] = TARGET;
        s[4] = id;
        s[5] = x;
        return ack;
    }
    if s[4] != id {
        return no;
    }
    if verb == CANCEL {
        if x != 0 {
            return 0;
        }
        s[episode] = id;
        s[episode + 1] = s[5];
        s[episode + 2] = s[6];
        s[episode + 3] = (s[13] << 32) | s[14];
        s[episode + 4] = CANCELLED as u64;
        clear(s);
        return ack;
    }
    let phase = s[3];
    if phase & 15 != verb {
        return no;
    }
    if verb <= TRACE_LO {
        // Skip the two persistent high-water marks.
        let i = 4 + verb as usize + usize::from(verb >= POLICY) + usize::from(verb >= TRACE_HI);
        if phase > 15 {
            // The caller supplies the current scope again immediately before
            // consumption. Equality implements the exclusive tick+1 deadline.
            if s[i] != x {
                clear(s);
                return no;
            }
            s[3] = if verb == TIME_LO { TAKE } else { phase + 1 };
            return ack;
        }
        if (verb <= EPOCH && x == 0)
            || (verb == TIME_LO && s[10] == u32::MAX as u64 && data == u32::MAX)
        {
            clear(s);
            return no;
        }
        if verb == TRACE_LO {
            let trace = (s[13] << 32) | x;
            if trace <= s[12] {
                clear(s);
                return no;
            }
            s[12] = trace;
        }
        s[i] = x;
        s[3] = verb + 1;
        return ack;
    }
    if verb == FOCUS {
        // Version one represents only the witnessed Tvak / Reflex / Vak path.
        if data != DIRECT {
            clear(s);
            return no;
        }
        s[3] = GRANT;
        return success(op, s[5] as u32);
    }
    if verb == GRANT {
        if x != 1 {
            clear(s);
            return no;
        }
        s[3] = 16 + TARGET;
        return success(op, s[5] as u32);
    }
    if verb != TAKE || s[5] != x || s[spent] != 0 {
        clear(s);
        return no;
    }
    // Consume once, before the privileged send can be attempted. A spent
    // identity is retained for reconciliation only, including definite refusal.
    s[spent] = id;
    s[spent + 1] = x;
    s[spent + 2] = s[6];
    s[spent + 3] = (s[13] << 32) | s[14];
    clear(s);
    ack
}

#[cfg(test)]
mod tests {
    use super::*;

    type Page = [u64; 64];
    const SCOPE: [(u64, u32); 5] = [
        (TARGET, 7),
        (POLICY, 9),
        (EPOCH, 11),
        (TIME_HI, 12),
        (TIME_LO, 13),
    ];

    #[derive(Clone, Copy)]
    struct Child(bool, u32);

    const Q: Child = Child(false, 1);
    const P: Child = Child(true, 2);

    fn fresh() -> Page {
        let mut s = [0; 64];
        let init = message(INIT, false, 0, 5);
        assert_eq!(invoke(init, &mut s), success(init, 5));
        s
    }

    impl Child {
        fn op(self, verb: u64, data: u32) -> u64 {
            message(verb, self.0, self.1, data)
        }

        fn check(self, s: &mut Page, verb: u64, data: u32, expected: u32) {
            let op = self.op(verb, data);
            assert_eq!(invoke(op, s), success(op, expected));
        }

        fn reject(self, s: &mut Page, verb: u64, data: u32) {
            let op = self.op(verb, data);
            assert_eq!(invoke(op, s), refused(op));
        }

        fn scope(self, s: &mut Page) {
            for (verb, data) in SCOPE {
                self.check(s, verb, data, data);
            }
        }

        fn observe(self, s: &mut Page, word: u32) {
            self.check(s, OPEN, word, word);
            self.scope(s);
            self.check(s, TRACE_HI, 8, 8);
            self.check(s, TRACE_LO, self.1, self.1);
        }

        fn approved(self, s: &mut Page, word: u32) {
            self.observe(s, word);
            self.check(s, FOCUS, DIRECT, word);
            self.check(s, GRANT, 1, word);
        }

        fn spend(self, s: &mut Page, word: u32) {
            self.approved(s, word);
            self.scope(s);
            self.check(s, TAKE, word, word);
            self.reject(s, TAKE, word);
        }
    }

    #[test]
    fn equal_payloads_settle_in_reverse_order_only_once() {
        for word in [0, 0xabcde, u32::MAX] {
            let mut s = fresh();
            Q.spend(&mut s, word);
            P.spend(&mut s, word);
            Q.reject(&mut s, CANCEL, 0);
            Child(true, 1).reject(&mut s, CLOSE, VERIFIED);
            Child(false, 3).reject(&mut s, OPEN, word);
            P.check(&mut s, CLOSE, VERIFIED, VERIFIED);
            P.reject(&mut s, CLOSE, VERIFIED);
            Q.check(&mut s, CLOSE, FAILED, FAILED);
            Q.reject(&mut s, CLOSE, VERIFIED);
            for (child, result) in [(Q, FAILED), (P, VERIFIED)] {
                child.check(&mut s, INSPECT, 0, result);
                child.check(&mut s, INSPECT, 1, word);
                child.check(&mut s, INSPECT, 64, 8);
                child.check(&mut s, INSPECT, 32, child.1);
            }
            assert_eq!(s[16..32], [0; 16]);
        }
    }

    #[test]
    fn mismatched_scope_or_word_consumes_no_authority() {
        for change in 0..=SCOPE.len() {
            let mut s = fresh();
            Q.approved(&mut s, 33);
            for (i, (verb, data)) in SCOPE.into_iter().enumerate() {
                if change == i {
                    Q.reject(&mut s, verb, data + 1);
                    break;
                }
                Q.check(&mut s, verb, data, data);
            }
            if change == SCOPE.len() {
                Q.reject(&mut s, TAKE, 34);
            }
            Q.reject(&mut s, TAKE, 33);
            Q.reject(&mut s, OPEN, 33);
            Q.reject(&mut s, CLOSE, VERIFIED);
            assert_eq!((s[0], s[7], s[12]), (5, 1, (8 << 32) | 1));
            for index in [3, 4, 5, 6, 8, 9, 10, 11, 13, 14] {
                assert_eq!(s[index], 0);
            }
        }
    }

    #[test]
    fn fragments_and_cancellation_cannot_cross_lane_or_generation() {
        let mut s = fresh();
        Q.check(&mut s, OPEN, 17, 17);
        let before = s;
        Q.reject(&mut s, POLICY, 9);
        P.reject(&mut s, TARGET, 7);
        P.reject(&mut s, CANCEL, 0);
        P.reject(&mut s, OPEN, 17);
        assert_eq!(s, before);
        Q.check(&mut s, CANCEL, 0, 0);
        Q.reject(&mut s, CANCEL, 0);
        P.approved(&mut s, 17);
        P.check(&mut s, CANCEL, 0, 0);
        P.check(&mut s, INSPECT, 0, CANCELLED);
        let mut replacement = [0; 64];
        let init = message(INIT, false, 0, 6);
        assert_eq!(invoke(init, &mut replacement), success(init, 6));
        P.reject(&mut replacement, TAKE, 17);
        P.reject(&mut replacement, INSPECT, 0);
        assert_eq!(replacement[1..], [0; 63]);
    }

    #[test]
    fn retirement_keeps_issued_and_peer_episodes_distinct() {
        let mut s = fresh();
        Q.spend(&mut s, 42);
        P.spend(&mut s, 42);
        let maintenance = Child(false, 0);
        maintenance.reject(&mut s, FORGET, 7);
        Q.check(&mut s, CLOSE, UNSENT, UNSENT);
        P.check(&mut s, CLOSE, VERIFIED, VERIFIED);
        maintenance.check(&mut s, FORGET, 8, 8);
        Q.check(&mut s, INSPECT, 0, UNSENT);
        maintenance.check(&mut s, FORGET, 7, 7);
        Q.reject(&mut s, INSPECT, 0);
        P.check(&mut s, INSPECT, 0, VERIFIED);
        let next = Child(false, 3);
        next.approved(&mut s, 42);
        maintenance.check(&mut s, FORGET, 7, 7);
        next.reject(&mut s, TAKE, 42);
        next.reject(&mut s, OPEN, 42);
    }

    #[test]
    fn malformed_evidence_expired_ticks_and_repeated_traces_fail_closed() {
        let mut s = fresh();
        Q.observe(&mut s, 4);
        Q.reject(&mut s, FOCUS, DIRECT - 1);
        Q.reject(&mut s, GRANT, 1);
        P.check(&mut s, OPEN, 4, 4);
        P.scope(&mut s);
        P.check(&mut s, TRACE_HI, 8, 8);
        P.reject(&mut s, TRACE_LO, 1);
        let late = Child(false, 3);
        late.check(&mut s, OPEN, 4, 4);
        for (verb, data) in SCOPE[..3].iter().copied() {
            late.check(&mut s, verb, data, data);
        }
        late.check(&mut s, TIME_HI, u32::MAX, u32::MAX);
        late.reject(&mut s, TIME_LO, u32::MAX);
        let veto = Child(false, 4);
        veto.observe(&mut s, 4);
        veto.check(&mut s, FOCUS, DIRECT, 4);
        veto.reject(&mut s, GRANT, 0);
        veto.reject(&mut s, TAKE, 4);
    }

    #[test]
    fn wire_boundaries_never_alias_another_operation() {
        let mut s = [0; 64];
        for bad in [
            0,
            u64::MAX,
            Q.op(OPEN, 1),
            message(INIT, true, 0, 9),
            message(INIT, false, 0, 0),
            message(INIT, false, 1, 9),
        ] {
            assert_eq!(invoke(bad, &mut s), 0);
        }
        assert_eq!(s, [0; 64]);
        assert_eq!(message(INIT, false, PEER_BIT, 5), 0);
        assert_eq!(message(16, false, 0, 5), 0);
        let mut s = fresh();
        assert_eq!(invoke(message(INIT, false, 0, 6), &mut s), 0);
        let last = Child(true, MAX_ATTEMPT);
        last.spend(&mut s, u32::MAX);
        last.check(&mut s, CLOSE, VERIFIED, VERIFIED);
        last.reject(&mut s, OPEN, 0);
        Q.reject(&mut s, OPEN, 0);
        let op = last.op(TAKE, 0);
        assert_eq!(invoke(success(op, 0), &mut s), 0);
        assert_eq!(invoke(refused(op), &mut s), 0);
    }
}
