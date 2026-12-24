//! Private serial state. Header, then exactly the continuations it requests.
//! A zero result is never a valid reply, including an empty receive.

// Sparse phase values keep the one-page body independent of jump tables.
pub const FLOOR: u64 = 1;
pub const READY: u64 = 67;
pub const ID: u64 = 179;
pub const POLL: u64 = 373;
pub const PLANE: u64 = 659;
pub const SEND: u64 = 1039;
pub const FAULT: u64 = 7;
pub const STALE: u64 = 8;
pub const DONE: u64 = 1 << 16;
const TX: u64 = 1 << 10;
const V1: u64 = 1 << 30;

#[inline(always)]
pub const fn init(generation: u32) -> u64 {
    ((generation as u64) << 32) | V1
}

#[inline(always)]
pub const fn open(generation: u32, write: bool, len: usize) -> u64 {
    if len == 0 || len > if write { 768 } else { 16 } {
        return 0;
    }
    init(generation) | ((write as u64) * TX) | (len as u64)
}

/// Project only bit 7, in wire order. No write decision is made here.
#[inline(always)]
pub fn plane(bytes: &[u8]) -> u64 {
    let mut mask = 0;
    for &byte in bytes {
        mask = (mask << 1) | u64::from(byte >> 7);
    }
    mask
}

/// Private words: generation token, phase, consumed ID, direction and length,
/// progress. A single caller supplies the exact continuation requested.
#[inline(always)]
pub fn invoke(word: u64, state: &mut [u64; 64]) -> u64 {
    if state[0] == 0 {
        let generation = (word >> 32) as u32;
        if generation == 0 || word != init(generation) {
            return 0;
        }
        state[0] = word;
        state[1] = FLOOR;
        return FLOOR;
    }
    let phase = state[1];
    if phase == FLOOR {
        state[2] = word;
        state[1] = READY;
        return READY;
    }
    if phase == READY {
        let len = word & (TX - 1);
        let limit = if word & TX == 0 { 16 } else { 768 };
        if word & !(2 * TX - 1) != state[0] || len == 0 || len > limit {
            return 0;
        }
        state[3] = word & (2 * TX - 1);
        state[4] = 0;
        state[1] = ID;
        return ID;
    }
    let len = state[3] & (TX - 1);
    if phase == ID {
        if word <= state[2] {
            state[1] = READY;
            return STALE;
        }
        // Consume before any register access, including a failed transmission.
        state[2] = word;
        let next = if state[3] & TX == 0 { POLL } else { PLANE };
        state[1] = next;
        return next;
    }
    if phase == POLL {
        // Zero means empty, 1..=256 carry byte + 1.
        if word > 256 || state[4] >= len {
            return 0;
        }
        if word != 0 {
            state[4] = state[4].wrapping_add(1);
            let b = word.wrapping_sub(1);
            if state[4] < len && b != 33 && b != 10 && b != 13 {
                return POLL;
            }
        }
        state[1] = READY;
        return DONE | state[4];
    }
    if phase == PLANE {
        if word != 0 {
            state[1] = READY;
            return FAULT;
        }
        state[4] = state[4].wrapping_add(64);
        if state[4] < len {
            return PLANE;
        }
        state[1] = SEND;
        return SEND;
    }
    if phase != SEND || word > 1 {
        return 0;
    }
    state[1] = READY;
    if word == 1 {
        DONE | len
    } else {
        FAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(generation: u32, floor: u64) -> [u64; 64] {
        let mut state = [0; 64];
        assert_eq!(invoke(init(generation), &mut state), FLOOR);
        assert_eq!(invoke(floor, &mut state), READY);
        state
    }

    #[test]
    fn bounds_and_consumption_survive_replacement_and_failure() {
        let mut s = start(7, u64::MAX - 2);
        for bad in [
            init(7),
            open(6, true, 2),
            open(7, false, 17),
            open(7, true, 769),
            0,
        ] {
            assert_eq!(invoke(bad, &mut s), 0);
        }
        assert_eq!(invoke(open(7, true, 1), &mut s), ID);
        assert_eq!(invoke(u64::MAX - 1, &mut s), PLANE);
        assert_eq!(invoke(0, &mut s), SEND);
        assert_eq!(invoke(0, &mut s), FAULT);
        assert_eq!(invoke(open(7, true, 1), &mut s), ID);
        assert_eq!(invoke(u64::MAX - 1, &mut s), STALE);
        let mut fresh = start(8, u64::MAX - 1);
        assert_eq!(invoke(open(7, true, 1), &mut fresh), 0);
        assert_eq!(invoke(open(8, true, 1), &mut fresh), ID);
        assert_eq!(invoke(u64::MAX - 1, &mut fresh), STALE);
        assert_eq!(invoke(open(8, false, 16), &mut fresh), ID);
        assert_eq!(invoke(u64::MAX, &mut fresh), POLL);
        assert_eq!(invoke(0, &mut fresh), DONE);
    }

    #[test]
    fn private_poll_stops_at_exact_wire_boundary_or_empty() {
        for b in 0..=255u8 {
            let mut s = start(1, 0);
            assert_eq!(invoke(open(1, false, 16), &mut s), ID);
            assert_eq!(invoke(1, &mut s), POLL);
            let first = invoke(u64::from(b) + 1, &mut s);
            if matches!(b, b'!' | b'\n' | b'\r') {
                assert_eq!(first, DONE | 1);
            } else {
                assert_eq!(first, POLL);
                assert_eq!(invoke(0, &mut s), DONE | 1);
            }
        }
        let mut s = start(1, 0);
        assert_eq!(invoke(open(1, false, 16), &mut s), ID);
        assert_eq!(invoke(1, &mut s), POLL);
        for _ in 0..15 {
            assert_eq!(invoke(1, &mut s), POLL);
        }
        assert_eq!(invoke(1, &mut s), DONE | 16);
        assert_eq!(invoke(1, &mut s), 0);
    }

    #[test]
    fn every_byte_and_plane_position_precedes_a_single_transmit() {
        let mut data = [b'a'; 64];
        for i in 0..64 {
            for byte in 0..=255u8 {
                data[i] = byte;
                assert_eq!(plane(&data) == 0, byte.is_ascii());
            }
            data[i] = b'a';
        }
        for n in [1, 63, 64, 65, 767, 768] {
            let mut s = start(1, 0);
            assert_eq!(invoke(open(1, true, n), &mut s), ID);
            assert_eq!(invoke(1, &mut s), PLANE);
            for _ in 1..n.div_ceil(64) {
                assert_eq!(invoke(0, &mut s), PLANE);
            }
            let mut invalid = s;
            assert_eq!(invoke(1, &mut invalid), FAULT);
            assert_eq!(invoke(open(1, true, n), &mut invalid), ID);
            assert_eq!(invoke(1, &mut invalid), STALE);
            assert_eq!(invoke(0, &mut s), SEND);
            assert_eq!(invoke(1, &mut s), DONE | n as u64);
            assert_eq!(invoke(1, &mut s), 0);
        }
    }
}
