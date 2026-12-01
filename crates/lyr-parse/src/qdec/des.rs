//! QQ Music's DES, which is not standard DES.
//!
//! A port of `DESHelper.cs` from
//! [WXRIW/QQMusicDecoder](https://github.com/WXRIW/QQMusicDecoder) (MIT,
//! Copyright (c) 2023 WXRIW), which adapts Brad Conte's public-domain `des.c`
//! to QQ's own S-boxes and bit order. It is deliberately not the FIPS algorithm:
//! standard DES decrypts these payloads to noise.
//!
//! The permutations are written as tables and loops rather than expanded
//! expressions, because the pattern in the original is regular: the initial
//! permutation walks the odd and even input bits in steps of eight.

const SBOX1: [u8; 64] = [
    14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7, 0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12, 11,
    9, 5, 3, 8, 4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0, 15, 12, 8, 2, 4, 9, 1, 7, 5,
    11, 3, 14, 10, 0, 6, 13,
];

const SBOX2: [u8; 64] = [
    15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10, 3, 13, 4, 7, 15, 2, 8, 15, 12, 0, 1, 10, 6,
    9, 11, 5, 0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15, 13, 8, 10, 1, 3, 15, 4, 2, 11,
    6, 7, 12, 0, 5, 14, 9,
];

const SBOX3: [u8; 64] = [
    10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8, 13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5, 14, 12,
    11, 15, 1, 13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7, 1, 10, 13, 0, 6, 9, 8, 7, 4,
    15, 14, 3, 11, 5, 2, 12,
];

const SBOX4: [u8; 64] = [
    7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15, 13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2, 12, 1,
    10, 14, 9, 10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4, 3, 15, 0, 6, 10, 10, 13, 8, 9,
    4, 5, 11, 12, 7, 2, 14,
];

const SBOX5: [u8; 64] = [
    2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9, 14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15, 10,
    3, 9, 8, 6, 4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14, 11, 8, 12, 7, 1, 14, 2, 13, 6,
    15, 0, 9, 10, 4, 5, 3,
];

const SBOX6: [u8; 64] = [
    12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11, 10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13, 14, 0,
    11, 3, 8, 9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6, 4, 3, 2, 12, 9, 5, 15, 10, 11,
    14, 1, 7, 6, 0, 8, 13,
];

const SBOX7: [u8; 64] = [
    4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1, 13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5, 12, 2,
    15, 8, 6, 1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2, 6, 11, 13, 8, 1, 4, 10, 7, 9, 5,
    0, 15, 14, 2, 3, 12,
];

const SBOX8: [u8; 64] = [
    13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7, 1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6, 11, 0,
    14, 9, 2, 7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8, 2, 1, 14, 7, 4, 10, 8, 13, 15,
    12, 9, 0, 3, 5, 6, 11,
];

const KEY_RND_SHIFT: [u32; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];

const KEY_PERM_C: [usize; 28] = [
    56, 48, 40, 32, 24, 16, 8, 0, 57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59,
    51, 43, 35,
];

const KEY_PERM_D: [usize; 28] = [
    62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29, 21, 13, 5, 60, 52, 44, 36, 28, 20, 12, 4, 27,
    19, 11, 3,
];

const KEY_COMPRESSION: [usize; 48] = [
    13, 16, 10, 23, 0, 4, 2, 27, 14, 5, 20, 9, 22, 18, 11, 3, 25, 7, 15, 6, 26, 19, 12, 1, 40, 51, 30,
    36, 46, 54, 29, 39, 50, 44, 32, 47, 43, 48, 38, 55, 33, 52, 45, 41, 49, 35, 28, 31,
];

/// The output permutation inside F, as source bit positions.
const FEISTEL_P: [usize; 32] = [
    15, 6, 19, 20, 28, 11, 27, 16, 0, 14, 22, 25, 4, 17, 30, 9, 1, 7, 23, 13, 31, 26, 2, 8, 18, 12,
    29, 5, 21, 10, 3, 24,
];

/// Bit `b` of the eight-byte block, in QQ's numbering, placed at position `c`.
fn bitnum(a: &[u8], b: usize, c: u32) -> u32 {
    let byte = b / 32 * 4 + 3 - (b % 32) / 8;
    let shift = 7 - (b % 8);
    (((a[byte] >> shift) & 0x01) as u32) << c
}

fn bitnum_intr(a: u32, b: usize, c: u32) -> u8 {
    (((a >> (31 - b)) & 0x01) as u8) << c
}

fn bitnum_intl(a: u32, b: u32, c: u32) -> u32 {
    ((a << b) & 0x8000_0000) >> c
}

fn sbox_bit(a: u8) -> usize {
    ((a & 0x20) | ((a & 0x1f) >> 1) | ((a & 0x01) << 4)) as usize
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DesMode {
    Encrypt,
    Decrypt,
}

/// One 16-round key schedule, six bytes per round.
pub type Schedule = [[u8; 6]; 16];

/// The three schedules a triple application needs.
pub type TripleSchedule = [Schedule; 3];

fn key_schedule(key: &[u8], mode: DesMode) -> Schedule {
    let mut schedule = [[0u8; 6]; 16];

    let mut c = 0u32;
    let mut d = 0u32;
    for (index, (&from_c, &from_d)) in KEY_PERM_C.iter().zip(KEY_PERM_D.iter()).enumerate() {
        let target = 31 - index as u32;
        c |= bitnum(key, from_c, target);
        d |= bitnum(key, from_d, target);
    }

    for (round, &shift) in KEY_RND_SHIFT.iter().enumerate() {
        c = ((c << shift) | (c >> (28 - shift))) & 0xffff_fff0;
        d = ((d << shift) | (d >> (28 - shift))) & 0xffff_fff0;

        let generate = match mode {
            DesMode::Decrypt => 15 - round,
            DesMode::Encrypt => round,
        };
        let round_key = &mut schedule[generate];

        for (bit, &position) in KEY_COMPRESSION.iter().enumerate().take(24) {
            round_key[bit / 8] |= bitnum_intr(c, position, 7 - (bit % 8) as u32);
        }
        for (bit, &position) in KEY_COMPRESSION.iter().enumerate().skip(24) {
            round_key[bit / 8] |= bitnum_intr(d, position - 27, 7 - (bit % 8) as u32);
        }
    }

    schedule
}

/// Input bit positions for each half, in output order.
const IP_LEFT: [usize; 32] = [
    57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3, 61, 53, 45, 37, 29, 21, 13, 5, 63,
    55, 47, 39, 31, 23, 15, 7,
];

const IP_RIGHT: [usize; 32] = [
    56, 48, 40, 32, 24, 16, 8, 0, 58, 50, 42, 34, 26, 18, 10, 2, 60, 52, 44, 36, 28, 20, 12, 4, 62,
    54, 46, 38, 30, 22, 14, 6,
];

fn initial_permutation(input: &[u8]) -> [u32; 2] {
    let mut state = [0u32; 2];
    for index in 0..32 {
        let target = 31 - index as u32;
        state[0] |= bitnum(input, IP_LEFT[index], target);
        state[1] |= bitnum(input, IP_RIGHT[index], target);
    }
    state
}

fn inverse_permutation(state: [u32; 2], output: &mut [u8; 8]) {
    // The original writes the output bytes in this order, each bit taken from
    // one half and then the other, walking the halves in steps of eight.
    const ORDER: [usize; 8] = [3, 2, 1, 0, 7, 6, 5, 4];
    for (index, &slot) in ORDER.iter().enumerate() {
        let base = 7 - index;
        let mut byte = 0u8;
        for group in 0..4 {
            let position = base + 8 * group;
            let high = 7 - (2 * group) as u32;
            byte |= bitnum_intr(state[1], position, high);
            byte |= bitnum_intr(state[0], position, high - 1);
        }
        output[slot] = byte;
    }
}

fn feistel(state: u32, key: &[u8; 6]) -> u32 {
    let t1 = bitnum_intl(state, 31, 0)
        | ((state & 0xf000_0000) >> 1)
        | bitnum_intl(state, 4, 5)
        | bitnum_intl(state, 3, 6)
        | ((state & 0x0f00_0000) >> 3)
        | bitnum_intl(state, 8, 11)
        | bitnum_intl(state, 7, 12)
        | ((state & 0x00f0_0000) >> 5)
        | bitnum_intl(state, 12, 17)
        | bitnum_intl(state, 11, 18)
        | ((state & 0x000f_0000) >> 7)
        | bitnum_intl(state, 16, 23);

    let t2 = bitnum_intl(state, 15, 0)
        | ((state & 0x0000_f000) << 15)
        | bitnum_intl(state, 20, 5)
        | bitnum_intl(state, 19, 6)
        | ((state & 0x0000_0f00) << 13)
        | bitnum_intl(state, 24, 11)
        | bitnum_intl(state, 23, 12)
        | ((state & 0x0000_00f0) << 11)
        | bitnum_intl(state, 28, 17)
        | bitnum_intl(state, 27, 18)
        | ((state & 0x0000_000f) << 9)
        | bitnum_intl(state, 0, 23);

    let mut block = [0u8; 6];
    block[0] = ((t1 >> 24) & 0xff) as u8;
    block[1] = ((t1 >> 16) & 0xff) as u8;
    block[2] = ((t1 >> 8) & 0xff) as u8;
    block[3] = ((t2 >> 24) & 0xff) as u8;
    block[4] = ((t2 >> 16) & 0xff) as u8;
    block[5] = ((t2 >> 8) & 0xff) as u8;

    for (byte, mask) in block.iter_mut().zip(key.iter()) {
        *byte ^= *mask;
    }

    let substituted = (u32::from(SBOX1[sbox_bit(block[0] >> 2)]) << 28)
        | (u32::from(SBOX2[sbox_bit(((block[0] & 0x03) << 4) | (block[1] >> 4))]) << 24)
        | (u32::from(SBOX3[sbox_bit(((block[1] & 0x0f) << 2) | (block[2] >> 6))]) << 20)
        | (u32::from(SBOX4[sbox_bit(block[2] & 0x3f)]) << 16)
        | (u32::from(SBOX5[sbox_bit(block[3] >> 2)]) << 12)
        | (u32::from(SBOX6[sbox_bit(((block[3] & 0x03) << 4) | (block[4] >> 4))]) << 8)
        | (u32::from(SBOX7[sbox_bit(((block[4] & 0x0f) << 2) | (block[5] >> 6))]) << 4)
        | u32::from(SBOX8[sbox_bit(block[5] & 0x3f)]);

    let mut out = 0u32;
    for (target, &source) in FEISTEL_P.iter().enumerate() {
        out |= bitnum_intl(substituted, source as u32, target as u32);
    }
    out
}

/// One DES block, in place.
fn crypt(block: &mut [u8; 8], schedule: &Schedule) {
    let mut state = initial_permutation(block);

    for round_key in schedule.iter().take(15) {
        let previous = state[1];
        state[1] = feistel(state[1], round_key) ^ state[0];
        state[0] = previous;
    }
    state[0] ^= feistel(state[1], &schedule[15]);

    inverse_permutation(state, block);
}

/// Build the three schedules for one direction, the way QQ's client does.
///
/// Decrypting swaps the outer keys and reverses the middle one's direction,
/// which is what makes the three passes undo encryption.
pub fn three_des_key_setup(key: &[u8], mode: DesMode) -> TripleSchedule {
    let mut schedule: TripleSchedule = [[[0u8; 6]; 16]; 3];
    match mode {
        DesMode::Encrypt => {
            schedule[0] = key_schedule(&key[0..], mode);
            schedule[1] = key_schedule(&key[8..], DesMode::Decrypt);
            schedule[2] = key_schedule(&key[16..], mode);
        }
        DesMode::Decrypt => {
            schedule[2] = key_schedule(&key[0..], mode);
            schedule[1] = key_schedule(&key[8..], DesMode::Encrypt);
            schedule[0] = key_schedule(&key[16..], mode);
        }
    }
    schedule
}

/// Apply the three schedules in order, in place.
pub fn three_des_crypt(block: &mut [u8; 8], schedule: &TripleSchedule) {
    for stage in schedule {
        crypt(block, stage);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QQ_KEY: &[u8; 24] = b"!@#)(*$%123ZXC!@!@#)(NHL";

    #[test]
    fn encryption_and_decryption_undo_each_other() {
        let plain = *b"12345678";
        let mut block = plain;
        let encrypt = three_des_key_setup(QQ_KEY, DesMode::Encrypt);
        three_des_crypt(&mut block, &encrypt);
        assert_ne!(block, plain, "the block changed");
        let decrypt = three_des_key_setup(QQ_KEY, DesMode::Decrypt);
        three_des_crypt(&mut block, &decrypt);
        assert_eq!(block, plain);
    }

    #[test]
    fn a_changed_bit_changes_the_ciphertext() {
        let encrypt = three_des_key_setup(QQ_KEY, DesMode::Encrypt);
        let mut one = *b"12345678";
        let mut two = *b"12345679";
        three_des_crypt(&mut one, &encrypt);
        three_des_crypt(&mut two, &encrypt);
        assert_ne!(one, two);
    }

    #[test]
    fn matches_the_reference_implementation() {
        // Vectors from DESHelper.cs (WXRIW/QQMusicDecoder, MIT).
        let plain = *b"12345678";
        let encrypt = three_des_key_setup(QQ_KEY, DesMode::Encrypt);
        let mut block = plain;
        three_des_crypt(&mut block, &encrypt);
        println!("encrypt: {}", hex(&block));
        assert_eq!(block, [0x01, 0x5e, 0xa6, 0x9c, 0x23, 0x30, 0x3c, 0xee]);

        let decrypt = three_des_key_setup(QQ_KEY, DesMode::Decrypt);
        let mut block = plain;
        three_des_crypt(&mut block, &decrypt);
        println!("decrypt: {}", hex(&block));
        assert_eq!(block, [0xfa, 0x56, 0x07, 0x4a, 0x8b, 0x5c, 0xac, 0x66]);
    }

    fn hex(bytes: &[u8; 8]) -> String {
        bytes.iter().fold(String::new(), |mut out, byte| {
            use std::fmt::Write;
            let _ = write!(out, "{byte:02x}");
            out
        })
    }
    #[test]
    fn the_schedules_differ_per_pass() {
        let schedule = three_des_key_setup(QQ_KEY, DesMode::Encrypt);
        assert_ne!(schedule[0], schedule[2], "the outer keys are swapped");
    }
}
