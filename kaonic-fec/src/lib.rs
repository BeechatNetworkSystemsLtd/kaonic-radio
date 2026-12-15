//! Forward error correction for radio frames: CRC-32 and byte-interleaved, shortened
//! Reed-Solomon codes over GF(2^8).
//!
//! ```text
//! frame  = hdr hdr hdr | data | parity
//! hdr    = flag A (bit 7) | level (bits 6-4) | flag B (bit 3) | blocks - 1 (bits 2-0)
//! data   = len u16 LE | crc32 LE | payload | zero padding      kb × m bytes
//! parity = nsym × m bytes                                        none at level 0
//! ```
//! The header is repeated three times and read by bitwise majority; the CRC covers the length
//! field and the payload. Data byte `s` belongs to block `s % m` and parity byte `j` of block `b`
//! follows the data at offset `j × m + b`, so the payload stays contiguous while a burst is
//! spread over all blocks.
//!
//! ```
//! let mut frame = [0u8; 64];
//! let len = kaonic_fec::encode(1, b"hello", &mut frame).unwrap();
//! frame[10] ^= 0xff; // a corrupted byte on air
//! let decoded = kaonic_fec::decode(&mut frame[..len]).unwrap();
//! assert_eq!(&frame[decoded.payload], b"hello");
//! assert_eq!(decoded.corrected, 1);
//! ```

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod block;
mod gf;
pub mod grid;
mod rs;

/// Parity bytes per block for each level; a block corrects half as many byte errors.
pub const LEVEL_NSYM: [usize; 5] = [0, 8, 16, 32, 4];
/// Number of protection levels.
pub const LEVELS: usize = LEVEL_NSYM.len();
/// Maximum number of interleaved blocks per frame.
pub const MAX_BLOCKS: usize = 8;
/// Link-layer header flag. Flags are not covered by the CRC and are ignored by [`decode`].
pub const FLAG_A: u8 = 0x80;
/// Link-layer header flag; see [`FLAG_A`].
pub const FLAG_B: u8 = 0x08;
const FLAGS: u8 = FLAG_A | FLAG_B;
const HEADER: usize = 3;
/// Length field and CRC in front of the payload.
const PREFIX: usize = 6;
/// Longest Reed-Solomon codeword over GF(2^8).
const CODEWORD_MAX: usize = 255;

// The level and block count each have three bits in the header, and every level's code must
// build.
const _: () = {
    assert!(LEVELS <= 8 && MAX_BLOCKS <= 8);
    let mut level = 1;

    while level < LEVELS {
        codec(level);
        level += 1;
    }
};

/// Frame encoding and decoding errors.
#[derive(Debug, PartialEq, Eq, Clone, Copy, Hash)]
#[non_exhaustive]
pub enum Error {
    /// The payload does not fit a frame at this level, or the output buffer is too short.
    TooLarge,
    /// The level, header or frame length is invalid.
    Layout,
    /// The errors exceed the code's capacity, or the CRC fails after correction.
    Uncorrectable,
}

/// A short lowercase description, without trailing punctuation.
impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Error::TooLarge => "payload too large for the frame",
            Error::Layout => "invalid frame layout",
            Error::Uncorrectable => "uncorrectable frame",
        })
    }
}

/// A leaf error: it has no underlying source.
impl core::error::Error for Error {}

/// Reed-Solomon code for `level`; its tables are built at compile time.
#[inline]
const fn codec(level: usize) -> rs::Rs {
    rs::Rs::new(LEVEL_NSYM[level])
}

/// Block count and data bytes per block for a payload of `payload` bytes.
const fn layout(level: usize, payload: usize) -> (usize, usize) {
    let total = PREFIX + payload;

    if level == 0 {
        return (1, total);
    }

    let blocks = total.div_ceil(CODEWORD_MAX - LEVEL_NSYM[level]);
    (blocks, total.div_ceil(blocks))
}

/// Frame length for a payload of `payload` bytes at `level`, or `None` if the level is invalid,
/// the payload exceeds the 16-bit length field or the frame needs more than [`MAX_BLOCKS`].
#[must_use]
pub const fn encoded_len(level: usize, payload: usize) -> Option<usize> {
    if level >= LEVELS || payload > u16::MAX as usize {
        return None;
    }

    let (blocks, kb) = layout(level, payload);

    if blocks > MAX_BLOCKS {
        return None;
    }

    Some(HEADER + blocks * (kb + LEVEL_NSYM[level]))
}

/// Largest payload whose frame fits in `max_frame` bytes at `level`; 0 if the level is invalid
/// or no payload fits.
#[must_use]
pub const fn max_payload(level: usize, max_frame: usize) -> usize {
    let mut best = 0;
    let (mut lo, mut hi) = (0usize, max_frame);

    while lo <= hi {
        let mid = (lo + hi) / 2;
        let fits = match encoded_len(level, mid) {
            Some(len) => len <= max_frame,
            None => false,
        };

        if fits {
            best = mid;
            lo = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }

    best
}

/// Encodes `payload` at `level` into `out` and returns the frame length.
///
/// # Errors
/// [`Error::Layout`] for an invalid level; [`Error::TooLarge`] if the payload does not fit a
/// frame or `out` is too short.
pub fn encode(level: usize, payload: &[u8], out: &mut [u8]) -> Result<usize, Error> {
    if level >= LEVELS {
        return Err(Error::Layout);
    }

    let len = encoded_len(level, payload.len()).ok_or(Error::TooLarge)?;

    if len > out.len() {
        return Err(Error::TooLarge);
    }

    let (blocks, kb) = layout(level, payload.len());
    let hdr = ((level as u8) << 4) | (blocks as u8 - 1);
    out[..HEADER].fill(hdr);
    let data_len = blocks * kb;
    let data = &mut out[HEADER..HEADER + data_len];
    data[..2].copy_from_slice(&(payload.len() as u16).to_le_bytes());
    data[2..PREFIX].copy_from_slice(&frame_crc(payload).to_le_bytes());
    data[PREFIX..PREFIX + payload.len()].copy_from_slice(payload);
    data[PREFIX + payload.len()..].fill(0);

    if level > 0 {
        let (data, parity) = out[HEADER..len].split_at_mut(data_len);
        codec(level).encode_frame(data, blocks, kb, parity);
    }

    Ok(len)
}

/// Result of [`decode`] and [`check`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    /// Payload position within the frame.
    pub payload: core::ops::Range<usize>,
    /// Protection level of the frame.
    pub level: usize,
    /// Byte errors corrected, including any found in parity bytes of the blocks examined; 0 for
    /// a clean frame.
    pub corrected: usize,
}

/// Link-layer flags of an encoded frame; 0 if the frame is shorter than its header.
#[must_use]
pub fn flags(frame: &[u8]) -> u8 {
    if frame.len() < HEADER {
        return 0;
    }

    header(frame) & FLAGS
}

/// Replaces the link-layer flags of an encoded frame; does nothing to a frame shorter than its
/// header.
pub fn set_flags(frame: &mut [u8], flags: u8) {
    if frame.len() < HEADER {
        return;
    }

    for byte in &mut frame[..HEADER] {
        *byte = (*byte & !FLAGS) | (flags & FLAGS);
    }
}

/// Bitwise majority of the three header copies.
fn header(frame: &[u8]) -> u8 {
    let (a, b, c) = (frame[0], frame[1], frame[2]);
    (a & b) | (a & c) | (b & c)
}

/// CRC-32 over the length field and the payload; covering the length rejects all-zero frames.
fn frame_crc(payload: &[u8]) -> u32 {
    let mut hasher = kaonic_crc::Crc32Hasher::new();
    hasher.update(&(payload.len() as u16).to_le_bytes());
    hasher.update(payload);
    hasher.finalize()
}

/// Payload range if the length field and CRC are valid.
fn crc_ok(frame: &[u8], data_len: usize) -> Option<core::ops::Range<usize>> {
    let data = &frame[HEADER..HEADER + data_len];
    let len = u16::from_le_bytes([data[0], data[1]]) as usize;

    if PREFIX + len > data_len {
        return None;
    }

    let crc = u32::from_le_bytes([data[2], data[3], data[4], data[5]]);
    (frame_crc(&data[PREFIX..PREFIX + len]) == crc).then_some(HEADER + PREFIX..HEADER + PREFIX + len)
}

/// Quotient and remainder by a block count, with constant divisors: the core has no divider.
#[inline(always)]
fn div_blocks(x: usize, blocks: usize) -> (usize, usize) {
    match blocks {
        1 => (x, 0),
        2 => (x / 2, x % 2),
        3 => (x / 3, x % 3),
        4 => (x / 4, x % 4),
        5 => (x / 5, x % 5),
        6 => (x / 6, x % 6),
        7 => (x / 7, x % 7),
        _ => (x / 8, x % 8),
    }
}

/// XOR of each block's codeword bytes (data and parity), i.e. its syndrome S_0: α^0 is a root of
/// the generator, so a block whose value is not 0 is damaged.
fn block_sums(body: &[u8], blocks: usize) -> [u8; MAX_BLOCKS] {
    // Words of `4 × blocks` bytes put byte k of word w in block (4w + k) mod blocks.
    let mut words = [0u32; MAX_BLOCKS];
    let mut chunks = body.chunks_exact(4 * blocks);

    for chunk in &mut chunks {
        for (word, bytes) in words[..blocks].iter_mut().zip(chunk.chunks_exact(4)) {
            *word ^= u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
    }

    let mut sums = [0u8; MAX_BLOCKS];

    for (w, word) in words[..blocks].iter().enumerate() {
        for (k, byte) in word.to_le_bytes().into_iter().enumerate() {
            sums[(4 * w + k) % blocks] ^= byte;
        }
    }

    let done = body.len() - chunks.remainder().len();

    for (i, &byte) in chunks.remainder().iter().enumerate() {
        sums[(done + i) % blocks] ^= byte;
    }

    sums
}

/// Frame geometry read from a header and the frame length.
struct Geometry {
    level: usize,
    blocks: usize,
    nsym: usize,
    /// Data bytes per block.
    kb: usize,
    data_len: usize,
}

fn geometry(frame: &[u8]) -> Result<Geometry, Error> {
    if frame.len() < HEADER + PREFIX {
        return Err(Error::Layout);
    }

    // The shifts and masks skip the flag bits.
    let hdr = header(frame);
    let level = ((hdr >> 4) & 7) as usize;
    let blocks = (hdr & 7) as usize + 1;

    // Level 0 has a single block.
    if level >= LEVELS || level == 0 && blocks != 1 {
        return Err(Error::Layout);
    }

    let nsym = LEVEL_NSYM[level];
    let (n, rem) = div_blocks(frame.len() - HEADER, blocks);

    if rem != 0 || n <= nsym || n > CODEWORD_MAX && level > 0 {
        return Err(Error::Layout);
    }

    let kb = n - nsym;
    let data_len = kb * blocks;

    if data_len < PREFIX {
        return Err(Error::Layout);
    }

    Ok(Geometry { level, blocks, nsym, kb, data_len })
}

/// Verifies `frame` without modifying it: the fast path for clean frames, which need no copy.
///
/// # Errors
/// [`Error::Layout`] for an invalid header or length; [`Error::Uncorrectable`] if the CRC fails,
/// in which case [`decode`] may still correct the frame.
pub fn check(frame: &[u8]) -> Result<Decoded, Error> {
    let g = geometry(frame)?;
    let payload = crc_ok(frame, g.data_len).ok_or(Error::Uncorrectable)?;
    Ok(Decoded { payload, level: g.level, corrected: 0 })
}

/// Decodes `frame` in place, correcting errors where possible.
///
/// Any input is accepted: invalid frames return an error, and a payload is returned only when
/// its CRC matches.
///
/// # Errors
/// [`Error::Layout`] for an invalid header or length; [`Error::Uncorrectable`] if the frame
/// cannot be corrected. After [`Error::Uncorrectable`] the data may be partly modified.
pub fn decode(frame: &mut [u8]) -> Result<Decoded, Error> {
    let Geometry { level, blocks, nsym, kb, data_len } = geometry(frame)?;

    if let Some(payload) = crc_ok(frame, data_len) {
        return Ok(Decoded { payload, level, corrected: 0 });
    }

    if level == 0 {
        return Err(Error::Uncorrectable);
    }

    // Blocks whose bytes do not XOR to zero are corrected first. Errors that cancel out in that
    // sum leave the CRC failing, and then the remaining blocks are checked as well.
    let rs = codec(level);
    let sums = block_sums(&frame[HEADER..], blocks);
    let mut corrected = 0;

    for second_pass in [false, true] {
        for b in (0..blocks).filter(|&b| (sums[b] == 0) == second_pass) {
            let mut remainder = [0u8; rs::MAX_NSYM];
            let (data, parity) = frame[HEADER..].split_at_mut(data_len);
            rs.encode_block(data, blocks, b, kb, &mut remainder);
            let mut dirty = 0;

            for (j, r) in remainder[..nsym].iter_mut().enumerate() {
                *r ^= parity[j * blocks + b];
                dirty |= *r;
            }

            if dirty == 0 {
                continue;
            }

            corrected += rs
                .correct(kb + nsym, &remainder[..nsym], |i, e| {
                    if i < kb {
                        data[i * blocks + b] ^= e;
                    }
                })
                .map_err(|()| Error::Uncorrectable)?;
        }

        if let Some(payload) = crc_ok(frame, data_len) {
            return Ok(Decoded { payload, level, corrected });
        }
    }

    Err(Error::Uncorrectable)
}

/// Internals exposed for tests and benchmarks; not a stable API.
#[doc(hidden)]
pub mod testing {
    pub use crate::rs::Strategy;

    /// Interleaved parity at `level` (1 to 4) using `strategy`.
    pub fn parity(level: usize, strategy: Strategy, data: &[u8], blocks: usize, kb: usize, parity: &mut [u8]) {
        crate::codec(level).encode_frame_with(strategy, data, blocks, kb, parity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rng(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    #[test]
    fn capacities_fit_a_2047_byte_frame() {
        for level in 0..LEVELS {
            let max = max_payload(level, 2047);
            assert!(encoded_len(level, max).unwrap() <= 2047);
            assert!(encoded_len(level, max + 1).is_none_or(|l| l > 2047));
        }

        assert!(max_payload(2, 2047) >= 1890);

        // Level 4 fits ten 188-byte transport-stream packets plus transport overhead.
        assert!(max_payload(4, 2047) >= 1880 + 28 + 13 + 52 + 16);
    }

    #[test]
    fn clean_frames_round_trip_at_every_level_and_size() {
        let mut seed = 7;

        for level in 0..LEVELS {
            for len in [0usize, 1, 100, 867, 1500, max_payload(level, 2047)] {
                let payload: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();
                let mut frame = vec![0u8; 2048];
                let n = encode(level, &payload, &mut frame).unwrap();
                let decoded = decode(&mut frame[..n]).unwrap();
                assert_eq!(&frame[decoded.payload.clone()], &payload[..]);
                assert_eq!((decoded.level, decoded.corrected), (level, 0));
            }
        }
    }

    #[test]
    fn corrects_bursts_and_scattered_errors_within_the_budget() {
        let mut seed = 99;

        for (level, &nsym) in LEVEL_NSYM.iter().enumerate().skip(1) {
            let t = nsym / 2;

            for trial in 0..200 {
                let len = 200 + rng(&mut seed) as usize % (max_payload(level, 2047) - 200);
                let payload: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();
                let mut frame = vec![0u8; 2048];
                let n = encode(level, &payload, &mut frame).unwrap();
                let blocks = (frame[0] & 7) as usize + 1;

                // A burst of t × blocks bytes hits each block at most t times, plus one header copy.
                let burst = t * blocks;
                let start = HEADER + rng(&mut seed) as usize % (n - HEADER - burst);

                for byte in &mut frame[start..start + burst] {
                    *byte ^= 1 + (rng(&mut seed) % 255) as u8;
                }

                frame[trial % 3] ^= 0xff;
                let decoded = decode(&mut frame[..n]).unwrap_or_else(|e| panic!("level {level} trial {trial}: {e:?}"));
                assert_eq!(&frame[decoded.payload.clone()], &payload[..]);
            }
        }
    }

    #[test]
    fn too_many_errors_are_refused_not_miscorrected() {
        let mut seed = 5;
        let mut refused = 0;

        for trial in 0..500 {
            let payload: Vec<u8> = (0..1500).map(|_| rng(&mut seed) as u8).collect();
            let mut frame = vec![0u8; 2048];
            let n = encode(1, &payload, &mut frame).unwrap();

            for _ in 0..(60 + trial % 40) {
                let p = HEADER + rng(&mut seed) as usize % (n - HEADER);
                frame[p] ^= 1 + (rng(&mut seed) % 255) as u8;
            }

            match decode(&mut frame[..n]) {
                Ok(decoded) => assert_eq!(&frame[decoded.payload], &payload[..], "trial {trial}: wrong payload accepted"),
                Err(_) => refused += 1,
            }
        }

        assert!(refused > 400);
    }

    #[test]
    fn bad_levels_are_errors_not_panics() {
        let mut out = [0u8; 64];

        for level in [LEVELS, LEVELS + 1, 7, usize::MAX] {
            assert_eq!(encode(level, b"x", &mut out), Err(Error::Layout));
            assert_eq!(encoded_len(level, 1), None);
            assert_eq!(max_payload(level, 2047), 0);
        }

        assert_eq!(encode(1, &[0u8; 100], &mut out), Err(Error::TooLarge));
        assert_eq!(encode(0, &vec![0u8; u16::MAX as usize + 1], &mut vec![0u8; 70_000]), Err(Error::TooLarge));
    }

    #[test]
    fn flags_ride_along_without_changing_the_payload() {
        let payload: Vec<u8> = (0..700u32).map(|i| (i * 7) as u8).collect();

        for level in 0..LEVELS {
            let mut frame = vec![0u8; 2047];
            let len = encode(level, &payload, &mut frame).unwrap();
            let frame = &mut frame[..len];
            assert_eq!(flags(frame), 0);

            for set in [FLAG_A, FLAG_B, FLAG_A | FLAG_B, 0] {
                set_flags(frame, set);
                assert_eq!(flags(frame), set);
                let mut copy = frame.to_vec();
                let decoded = decode(&mut copy).unwrap();
                assert_eq!(&copy[decoded.payload], &payload[..], "level {level} flags {set:#x}");
            }

            // One corrupted header copy is outvoted.
            set_flags(frame, FLAG_A);
            frame[1] ^= FLAG_A | FLAG_B;
            assert_eq!(flags(frame), FLAG_A);
        }

        assert_eq!(flags(&[0x80, 0x80]), 0);
    }

    #[test]
    fn check_agrees_with_decode_and_leaves_the_frame_untouched() {
        let payload: Vec<u8> = (0..900u32).map(|i| (i * 13) as u8).collect();

        for level in 0..LEVELS {
            let mut frame = vec![0u8; 2047];
            let len = encode(level, &payload, &mut frame).unwrap();
            frame.truncate(len);
            assert_eq!(check(&frame), decode(&mut frame.clone()));
            frame[HEADER + PREFIX + 5] ^= 0x40;
            let before = frame.clone();
            assert_eq!(check(&frame), Err(Error::Uncorrectable));
            assert_eq!(frame, before);

            if level > 0 {
                set_flags(&mut frame, FLAG_A);
                let decoded = decode(&mut frame).unwrap();
                assert_eq!(decoded.corrected, 1);
                assert_eq!(&frame[decoded.payload], &payload[..]);
                assert_eq!(flags(&frame), FLAG_A);
            }
        }

        assert_eq!(check(&[0u8; 4]), Err(Error::Layout));
    }

    #[test]
    fn every_header_byte_and_frame_length_is_handled() {
        let mut seed = 0x51ed_270b_93a4_c6f1;
        let lengths = [0usize, 1, 2, 3, 8, 9, 10, 11, 12, 40, 255, 256, 257, 258, 259, 263, 512, 1000, 1875, 2043, 2047, 2048, 4100];

        for hdr in 0..=255u8 {
            for &len in &lengths {
                for fill in 0..3 {
                    let mut frame: Vec<u8> = (0..len).map(|_| match fill { 0 => 0, 1 => 0xff, _ => rng(&mut seed) as u8 }).collect();
                    frame.iter_mut().take(3).for_each(|b| *b = hdr);

                    if let Ok(decoded) = decode(&mut frame) {
                        assert!(decoded.payload.end <= frame.len());
                    }
                }
            }
        }
    }

    #[test]
    fn frames_of_zeros_are_never_accepted() {
        for len in 0..=2047 {
            let mut frame = vec![0u8; len];
            assert!(decode(&mut frame).is_err(), "{len} zero bytes");
        }
    }

    #[test]
    fn random_frames_never_panic() {
        let mut seed = 0x2545_f491_4f6c_dd1d;

        for _ in 0..200_000 {
            let len = rng(&mut seed) as usize % 2100;
            let mut frame: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();

            if len >= 3 && rng(&mut seed) % 2 == 0 {
                // A plausible header reaches past the layout check more often.
                let hdr = ((rng(&mut seed) % LEVELS as u64) as u8) << 4 | (rng(&mut seed) % 8) as u8;
                frame[..3].fill(hdr);
            }

            if let Ok(decoded) = decode(&mut frame) {
                assert!(decoded.payload.end <= frame.len());
            }
        }
    }

    #[test]
    fn mutated_frames_decode_to_the_original_or_fail() {
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        let mut refused = 0;

        for trial in 0..20_000 {
            let level = trial % LEVELS;
            let len = rng(&mut seed) as usize % (max_payload(level, 2047) + 1);
            let payload: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();
            let mut frame = vec![0u8; 2048];
            let n = encode(level, &payload, &mut frame).unwrap();
            frame.truncate(n);

            match rng(&mut seed) % 6 {
                0 => {
                    for _ in 0..1 + rng(&mut seed) % 300 {
                        let p = rng(&mut seed) as usize % n;
                        frame[p] ^= 1 << (rng(&mut seed) % 8);
                    }
                }
                1 => {
                    let start = rng(&mut seed) as usize % n;
                    let end = (start + 1 + rng(&mut seed) as usize % 200).min(n);
                    let value = rng(&mut seed) as u8;
                    frame[start..end].fill(value);
                }
                2 => {
                    let cut = 1 + rng(&mut seed) as usize % 40;
                    frame.truncate(n.saturating_sub(cut));
                }
                3 => {
                    for _ in 0..1 + rng(&mut seed) % 40 {
                        frame.push(rng(&mut seed) as u8);
                    }
                }
                4 => {
                    let copy = rng(&mut seed) as usize % 3;
                    frame[copy] = rng(&mut seed) as u8;
                    let other = (copy + 1 + rng(&mut seed) as usize % 2) % 3;
                    frame[other] = rng(&mut seed) as u8;
                }
                _ => {
                    for _ in 0..1 + rng(&mut seed) % 4 {
                        let p = rng(&mut seed) as usize % n;
                        frame[p] = rng(&mut seed) as u8;
                    }
                }
            }

            match decode(&mut frame) {
                Ok(decoded) => assert_eq!(&frame[decoded.payload], &payload[..], "trial {trial}: wrong payload accepted"),
                Err(_) => refused += 1,
            }
        }

        assert!(refused > 0);
    }

    #[test]
    fn every_payload_length_round_trips_with_one_error_per_block() {
        let mut seed = 0xd1b5_4a32_d192_ed03;

        for level in 0..LEVELS {
            for len in 0..=max_payload(level, 2047) {
                let payload: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();
                let mut frame = vec![0u8; 2048];
                let n = encode(level, &payload, &mut frame).unwrap();
                let frame = &mut frame[..n];

                if level > 0 {
                    // Each byte belongs to one block, and one error per block is always correctable.
                    let blocks = (frame[0] & 7) as usize + 1;
                    let start = 3 + rng(&mut seed) as usize % (n - 3 - blocks + 1);

                    for byte in &mut frame[start..start + blocks] {
                        *byte ^= 1 + (rng(&mut seed) % 255) as u8;
                    }
                }

                let decoded = decode(frame).unwrap_or_else(|e| panic!("level {level} len {len}: {e:?}"));
                assert_eq!(&frame[decoded.payload], &payload[..], "level {level} len {len}");
            }
        }
    }
}
