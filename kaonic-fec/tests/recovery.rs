//! Recovery across every level, payload size, data pattern and error pattern.
//!
//! Within the budget (at most `nsym / 2` byte errors per block) the payload must come back
//! exactly. `corrected` counts every corrupted byte when the data is damaged, and is 0 when only
//! parity is: the CRC then passes and no correction runs. Beyond the budget, decoding may fail
//! but must never return a wrong payload.

use kaonic_fec::{decode, encode, max_payload, Error, LEVELS, LEVEL_NSYM};

const HEADER: usize = 3;
const MAX_FRAME: usize = 2047;

fn rng(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

/// Payload contents that stress different parts of the code: all-zero and all-one symbols,
/// repeating patterns and random data.
fn patterns(len: usize, seed: &mut u64) -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("zeros", vec![0x00; len]),
        ("ones", vec![0xff; len]),
        ("alternating", (0..len).map(|i| if i % 2 == 0 { 0x55 } else { 0xaa }).collect()),
        ("counting", (0..len).map(|i| i as u8).collect()),
        ("random", (0..len).map(|_| rng(seed) as u8).collect()),
    ]
}

/// Payload sizes per level: empty, tiny, around block boundaries and the largest frame.
fn sizes(level: usize) -> Vec<usize> {
    let max = max_payload(level, MAX_FRAME);
    let per_block = 255 - LEVEL_NSYM[level] - 6;
    let mut sizes = vec![0, 1, 2, 31, per_block, per_block + 1, 3 * per_block, max / 2, max];
    sizes.retain(|&s| s <= max);
    sizes.dedup();
    sizes
}

/// Frame geometry: block count, data bytes per block and parity bytes per block.
struct Shape {
    blocks: usize,
    kb: usize,
    nsym: usize,
}

impl Shape {
    fn of(frame: &[u8], level: usize) -> Self {
        let blocks = (frame[0] & 7) as usize + 1;
        let nsym = LEVEL_NSYM[level];
        Shape { blocks, kb: (frame.len() - HEADER) / blocks - nsym, nsym }
    }

    /// Frame offset of codeword byte `i` (data, then parity) of block `b`.
    fn at(&self, b: usize, i: usize) -> usize {
        if i < self.kb {
            HEADER + i * self.blocks + b
        } else {
            HEADER + self.kb * self.blocks + (i - self.kb) * self.blocks + b
        }
    }
}

/// Where errors land within each block.
#[derive(Clone, Copy, Debug)]
enum Region {
    Data,
    Parity,
    Anywhere,
}

/// `count` distinct codeword positions of one block, in `region`.
fn positions(shape: &Shape, region: Region, count: usize, seed: &mut u64) -> Vec<usize> {
    let (lo, hi) = match region {
        Region::Data => (0, shape.kb),
        Region::Parity => (shape.kb, shape.kb + shape.nsym),
        Region::Anywhere => (0, shape.kb + shape.nsym),
    };
    let count = count.min(hi - lo);
    let mut chosen = Vec::with_capacity(count);
    while chosen.len() < count {
        let i = lo + rng(seed) as usize % (hi - lo);
        if !chosen.contains(&i) {
            chosen.push(i);
        }
    }
    chosen
}

/// Corrections `decode` reports for `changed` corrupted bytes, `in_data` of them in the data.
fn expected(changed: usize, in_data: usize) -> usize {
    if in_data > 0 { changed } else { 0 }
}

/// Corrupts `per_block` bytes of every block in `region`; returns the corrections expected.
fn corrupt(frame: &mut [u8], shape: &Shape, region: Region, per_block: usize, seed: &mut u64) -> usize {
    let (mut changed, mut in_data) = (0, 0);
    for b in 0..shape.blocks {
        for i in positions(shape, region, per_block, seed) {
            frame[shape.at(b, i)] ^= 1 + (rng(seed) % 255) as u8;
            changed += 1;
            in_data += usize::from(i < shape.kb);
        }
    }
    expected(changed, in_data)
}

fn encoded(level: usize, payload: &[u8]) -> Vec<u8> {
    let mut frame = vec![0u8; MAX_FRAME];
    let len = encode(level, payload, &mut frame).unwrap();
    frame.truncate(len);
    frame
}

/// Decodes and requires the exact payload with `expected` corrections.
fn assert_recovers(frame: &mut [u8], payload: &[u8], expected: usize, what: &str) {
    let decoded = decode(frame).unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(&frame[decoded.payload], payload, "{what}");
    assert_eq!(decoded.corrected, expected, "{what}");
}

#[test]
fn clean_frames_decode_without_corrections() {
    let mut seed = 1;
    for level in 0..LEVELS {
        for len in sizes(level) {
            for (name, payload) in patterns(len, &mut seed) {
                let mut frame = encoded(level, &payload);
                assert_recovers(&mut frame, &payload, 0, &format!("L{level} {len} B {name}"));
            }
        }
    }
}

#[test]
fn every_error_count_within_the_budget_is_corrected_in_every_region() {
    let mut seed = 2;
    for (level, &nsym) in LEVEL_NSYM.iter().enumerate().skip(1) {
        let t = nsym / 2;
        for len in sizes(level) {
            for (name, payload) in patterns(len, &mut seed) {
                let clean = encoded(level, &payload);
                let shape = Shape::of(&clean, level);
                for region in [Region::Data, Region::Parity, Region::Anywhere] {
                    for per_block in 1..=t {
                        let mut frame = clean.clone();
                        let expect = corrupt(&mut frame, &shape, region, per_block, &mut seed);
                        let what = format!("L{level} {len} B {name} {region:?} {per_block}/block");
                        assert_recovers(&mut frame, &payload, expect, &what);
                    }
                }
            }
        }
    }
}

#[test]
fn errors_in_only_some_blocks_are_corrected() {
    let mut seed = 3;
    for (level, &nsym) in LEVEL_NSYM.iter().enumerate().skip(1) {
        let t = nsym / 2;
        let payload: Vec<u8> = (0..max_payload(level, MAX_FRAME)).map(|_| rng(&mut seed) as u8).collect();
        let clean = encoded(level, &payload);
        let shape = Shape::of(&clean, level);
        for hit in 0..shape.blocks {
            let mut frame = clean.clone();
            for i in positions(&shape, Region::Anywhere, t, &mut seed) {
                frame[shape.at(hit, i)] ^= 0xa5;
            }
            assert_recovers(&mut frame, &payload, t, &format!("L{level} block {hit} of {}", shape.blocks));
        }
    }
}

#[test]
fn bursts_spread_by_the_interleave_are_corrected() {
    let mut seed = 4;
    for (level, &nsym) in LEVEL_NSYM.iter().enumerate().skip(1) {
        let t = nsym / 2;
        for len in sizes(level).into_iter().filter(|&l| l > 0) {
            let payload: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();
            let clean = encoded(level, &payload);
            let shape = Shape::of(&clean, level);
            // A run of t × blocks bytes puts at most t errors in each block.
            let burst = t * shape.blocks;
            for _ in 0..8 {
                let mut frame = clean.clone();
                let start = HEADER + rng(&mut seed) as usize % (frame.len() - HEADER - burst + 1);
                for byte in &mut frame[start..start + burst] {
                    *byte ^= 1 + (rng(&mut seed) % 255) as u8;
                }
                let data_end = HEADER + shape.kb * shape.blocks;
                let in_data = data_end.saturating_sub(start).min(burst);
                let what = format!("L{level} {len} B burst {burst} at {start}");
                assert_recovers(&mut frame, &payload, expected(burst, in_data), &what);
            }
        }
    }
}

#[test]
fn one_damaged_header_copy_is_outvoted() {
    let mut seed = 5;
    for (level, &nsym) in LEVEL_NSYM.iter().enumerate() {
        let payload: Vec<u8> = (0..300).map(|_| rng(&mut seed) as u8).collect();
        let clean = encoded(level, &payload);
        for copy in 0..HEADER {
            let mut frame = clean.clone();
            frame[copy] ^= 0x77;
            assert_recovers(&mut frame, &payload, 0, &format!("L{level} header copy {copy}"));
            if level > 0 {
                let shape = Shape::of(&clean, level);
                let expect = corrupt(&mut frame, &shape, Region::Anywhere, nsym / 2, &mut seed);
                assert_recovers(&mut frame, &payload, expect, &format!("L{level} header copy {copy} + full budget"));
            }
        }
    }
}

#[test]
fn errors_beyond_the_budget_never_return_a_wrong_payload() {
    let mut seed = 6;
    for (level, &nsym) in LEVEL_NSYM.iter().enumerate() {
        let t = nsym / 2;
        for len in sizes(level).into_iter().filter(|&l| l > 0) {
            let payload: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();
            let clean = encoded(level, &payload);
            let shape = Shape::of(&clean, level);
            for extra in [1, 2, t.max(1)] {
                for _ in 0..4 {
                    let mut frame = clean.clone();
                    corrupt(&mut frame, &shape, Region::Anywhere, t + extra, &mut seed);
                    match decode(&mut frame) {
                        Ok(decoded) => assert_eq!(&frame[decoded.payload], &payload[..], "L{level} {len} B t+{extra}"),
                        Err(error) => assert_eq!(error, Error::Uncorrectable, "L{level} {len} B t+{extra}"),
                    }
                }
            }
        }
    }
}

#[test]
fn truncated_and_extended_frames_are_rejected() {
    let mut seed = 7;
    for level in 0..LEVELS {
        let payload: Vec<u8> = (0..700).map(|_| rng(&mut seed) as u8).collect();
        let clean = encoded(level, &payload);
        for cut in [1, 2, clean.len() / 2] {
            let mut frame = clean[..clean.len() - cut].to_vec();
            assert!(decode(&mut frame).is_err(), "L{level} cut {cut}");
        }
        let mut longer = clean.clone();
        longer.push(0);
        if let Ok(decoded) = decode(&mut longer) {
            assert_eq!(&longer[decoded.payload], &payload[..], "L{level} one byte longer");
        }
    }
}

#[test]
fn errors_that_cancel_in_the_block_sum_are_still_corrected() {
    let mut seed = 8;
    for (level, &nsym) in LEVEL_NSYM.iter().enumerate().skip(1) {
        let payload: Vec<u8> = (0..max_payload(level, MAX_FRAME)).map(|_| rng(&mut seed) as u8).collect();
        let clean = encoded(level, &payload);
        let shape = Shape::of(&clean, level);
        // Two equal errors in one block XOR to zero, so that block looks clean at first; with and
        // without another damaged block.
        for other in [None, Some(shape.blocks - 1)] {
            let mut frame = clean.clone();
            frame[shape.at(0, 3)] ^= 0x3c;
            frame[shape.at(0, 9)] ^= 0x3c;
            let mut changed = 2;
            if let Some(b) = other.filter(|&b| b != 0) {
                frame[shape.at(b, 5)] ^= 0x81;
                changed += 1;
            }
            assert!(nsym / 2 >= 2);
            assert_recovers(&mut frame, &payload, changed, &format!("L{level} cancelling pair, other {other:?}"));
        }
    }
}
