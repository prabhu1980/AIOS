//! Scalar framing and command selection. Private state is local to one
//! console generation. A zero result always denotes a broken transaction.

const V1: u64 = 1 << 30;
const BEGIN: u64 = 1 << 27;
const CLEAR: u64 = 2 << 27;
const COMMIT: u64 = 3 << 27;
const FIRST: u64 = 71;
pub const MORE: u64 = 149;
pub const STAGED: u64 = 353;
pub const TIME: u64 = 677;
pub const READY: u64 = 1103;
pub const RAW: u64 = 5;
pub const NONE: u64 = 1;
pub const REQUEST: u64 = 2;
pub const REJECT: u64 = 3;
pub const PAUSED: u64 = 4;
pub const PAUSE_BIT: u64 = 1 << 48;
pub const MAX_AGE: u64 = 64;

#[inline(always)]
pub const fn init(generation: u32, diagnostics: bool, paused: bool) -> u64 {
    ((generation as u64) << 32) | V1 | ((paused as u64) << 1) | diagnostics as u64
}

#[inline(always)]
pub const fn stage(generation: u32, len: usize) -> u64 {
    if len == 0 || len > 16 {
        return 0;
    }
    init(generation, false, false) | BEGIN | len as u64
}

#[inline(always)]
pub const fn clear(generation: u32) -> u64 {
    init(generation, false, false) | CLEAR
}

#[inline(always)]
pub const fn commit(worker: u32) -> u64 {
    ((worker as u64) << 32) | V1 | COMMIT
}

// Frame state: 6 worker, 7 first tick, 8 length, 9 discard, 10 after-stop,
// 11 lane, 12 integer payload. The first byte of a line is never a digit.
#[inline(always)]
fn push(s: &mut [u64; 64], b: u64, tick: u64, worker: u64) -> u64 {
    if b == b'!' as u64 {
        s[1] |= 2;
        s[8] = 0;
        s[9] = 0;
        s[10] = 1;
        return b;
    }
    let end = b == 10 || b == 13;
    if s[10] != 0 {
        s[10] = (!end) as u64;
        return NONE;
    }
    let len = s[8];
    if len == 0 {
        if end {
            return NONE;
        }
        s[6] = worker;
        s[7] = tick;
        s[8] = 1;
        s[11] = b;
        s[12] = 0;
        return NONE;
    }
    if s[6] != worker || tick.saturating_sub(s[7]) > MAX_AGE {
        s[9] = 1;
    }
    if !end {
        let dec = b.wrapping_sub(48);
        let hex = (b | 32).wrapping_sub(97);
        if len == 9 || (dec > 9 && hex > 5) {
            s[9] = 1;
        } else {
            let digit = if dec <= 9 { dec } else { hex.wrapping_add(10) };
            s[12] = (s[12] << 4) | digit;
            s[8] = len.wrapping_add(1);
        }
        return NONE;
    }
    s[8] = 0;
    if s[9] != 0 {
        s[9] = 0;
        return REJECT;
    }
    let lane = s[11];
    let diag = s[1] & 1 != 0;
    let fault = lane == b'F' as u64 || lane == b'X' as u64;
    if len == 1 {
        if lane == b'R' as u64 {
            s[1] &= !2;
            return lane;
        }
        if lane == b'?' as u64 || lane == b'C' as u64 || (diag && fault) {
            return lane;
        }
        return REJECT;
    }
    let ordinary = lane == b'Q' as u64 || lane == b'P' as u64 || lane == b'B' as u64;
    if len != 9 || !(ordinary || (diag && (fault || lane == b'T' as u64))) {
        return REJECT;
    }
    if s[1] & 2 != 0 {
        return PAUSED;
    }
    REQUEST | (lane << 8) | (s[12] << 16)
}

/// Stage the bounded input before heartbeat processing. Commit only after
/// recovery can supply the correct worker incarnation for this tick.
#[inline(always)]
pub fn invoke(word: u64, s: &mut [u64; 64]) -> u64 {
    if s[0] == 0 {
        if word >> 32 == 0 || word as u32 & !3 != V1 as u32 {
            return 0;
        }
        s[0] = word & !3;
        s[1] = word & 3;
        s[2] = READY;
        return READY;
    }
    let phase = s[2];
    let n = s[3];
    if phase == FIRST || phase == MORE {
        let count = if phase == FIRST { n } else { n.wrapping_sub(8) };
        if count < 8 && word.wrapping_shr((count * 8) as u32) != 0 {
            return 0;
        }
        if phase == FIRST {
            s[4] = word;
            if n > 8 {
                s[2] = MORE;
                return MORE;
            }
            if n == 1 && s[1] & 1 != 0 && ((106..=118).contains(&word) || word == 126) {
                s[2] = READY;
                return RAW | (word << 8);
            }
        } else {
            s[5] = word;
        }
        s[2] = STAGED;
        return STAGED;
    }
    if phase == TIME {
        s[2] = READY;
        let mut i: u64 = 0;
        let mut event = NONE;
        let worker = s[13];
        while i < n {
            if event != NONE {
                return 0;
            }
            let chunk = if i < 8 { s[4] } else { s[5] };
            let b = chunk.wrapping_shr((i as u32).wrapping_mul(8)) & 255;
            event = push(s, b, word, worker);
            i = i.wrapping_add(1);
        }
        return event | ((s[1] & 2) << 47);
    }
    if word == s[0] | CLEAR {
        s[2] = READY;
        s[8] = 0;
        s[9] = 0;
        s[10] = 0;
        return READY;
    }
    if phase == STAGED && word as u32 == (V1 | COMMIT) as u32 && word >> 32 != 0 {
        s[13] = word >> 32;
        s[2] = TIME;
        return TIME;
    }
    let len = word & 31;
    if phase != READY || word & !31 != s[0] | BEGIN || len == 0 || len > 16 {
        return 0;
    }
    s[3] = len;
    s[2] = FIRST;
    MORE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(diag: bool) -> [u64; 64] {
        let mut s = [0; 64];
        assert_eq!(invoke(init(41, diag, false), &mut s), READY);
        s
    }

    fn feed(s: &mut [u64; 64], bytes: &[u8], now: u64, worker: u32) -> u64 {
        assert_eq!(invoke(stage(41, bytes.len()), s), MORE);
        let mut answer = MORE;
        for bytes in bytes.chunks(8) {
            assert_eq!(answer, MORE);
            let mut raw = [0; 8];
            raw[..bytes.len()].copy_from_slice(bytes);
            answer = invoke(u64::from_le_bytes(raw), s);
        }
        if answer != STAGED {
            return answer;
        }
        assert_eq!(invoke(commit(worker), s), TIME);
        invoke(now, s)
    }

    fn request(lane: u8, number: u32) -> u64 {
        REQUEST | (u64::from(lane) << 8) | (u64::from(number) << 16)
    }

    #[test]
    fn state_tracks_full_time_and_worker_generation_with_inclusive_age() {
        for (elapsed, worker, expected) in [
            (64, 8, request(b'Q', 0xabcdef01)),
            (65, 8, REJECT),
            (1 << 32, 8, REJECT),
            (0, 9, REJECT),
        ] {
            let mut s = start(false);
            let now = 1 << 43;
            assert_eq!(feed(&mut s, b"QABCDef01", now, 8), NONE);
            assert_eq!(feed(&mut s, b"\r", now + elapsed, worker), expected);
            assert_eq!(feed(&mut s, b"\n", now + elapsed, worker), NONE);
        }
    }

    #[test]
    fn pause_overrides_partial_and_invalid_data_until_explicit_resume() {
        let mut s = start(false);
        assert_eq!(feed(&mut s, b"abcdefghijklmnop", 9, 4), NONE);
        assert_eq!(feed(&mut s, b"!", 83, 5), PAUSE_BIT | 33);
        assert_eq!(feed(&mut s, b"!", 83, 5), PAUSE_BIT | 33);
        assert_eq!(feed(&mut s, b"R\n", 83, 5), PAUSE_BIT | NONE);
        assert_eq!(feed(&mut s, b"Q12345678\r", 84, 5), PAUSE_BIT | PAUSED);
        assert_eq!(feed(&mut s, b"?\n", 85, 5), PAUSE_BIT | 63);
        assert_eq!(feed(&mut s, b"Q1\n", 86, 5), PAUSE_BIT | REJECT);
        assert_eq!(feed(&mut s, b"C\n", 87, 5), PAUSE_BIT | 67);
        assert_eq!(feed(&mut s, b"R\n", 88, 5), 82);
        assert_eq!(feed(&mut s, b"Bffffffff\n", 89, 5), request(b'B', u32::MAX));
    }

    #[test]
    fn only_singleton_diagnostic_polls_can_trigger_an_interruption() {
        for b in 0..=255u8 {
            let mut diag = start(true);
            let triggered = feed(&mut diag, &[b], 1, 1) & 255 == RAW;
            assert_eq!(triggered, matches!(b, b'j'..=b'v' | b'~'));
            let mut normal = start(false);
            assert_ne!(feed(&mut normal, &[b], 1, 1) & 255, RAW);
        }
        let mut diag = start(true);
        assert_eq!(feed(&mut diag, b"j\n", 1, 1), REJECT);
        assert_eq!(feed(&mut diag, b"X\n", 1, 1), 88);
        for lane in [b'F', b'X', b'T'] {
            let mut bytes = *b"X7f000040\n";
            bytes[0] = lane;
            assert_eq!(feed(&mut diag, &bytes, 1, 1), request(lane, 0x7f000040));
            let mut normal = start(false);
            assert_eq!(feed(&mut normal, &bytes, 1, 1), REJECT);
        }
    }

    #[test]
    fn stale_or_malformed_transactions_never_authorize_a_command() {
        let mut s = start(false);
        assert_eq!(invoke(init(41, true, false), &mut s), 0);
        assert_eq!(invoke(stage(40, 5), &mut s), 0);
        assert_eq!(invoke(stage(41, 17), &mut s), 0);
        assert_eq!(invoke(commit(1), &mut s), 0);
        assert_eq!(invoke(stage(41, 1), &mut s), MORE);
        assert_eq!(invoke(256, &mut s), 0);
        let mut s = start(false);
        assert_eq!(feed(&mut s, b"P0000", 1, 1), NONE);
        assert_eq!(invoke(clear(41), &mut s), READY);
        assert_eq!(feed(&mut s, b"0000\n", 2, 1), REJECT);
        assert_eq!(feed(&mut s, b"R\nC", 3, 1), 0);
    }
}
