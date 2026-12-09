//! Agreement with the reference implementation: identical encoded frames, and identical decode
//! results and frame contents, for every level, block count and error pattern.

#![allow(clippy::needless_range_loop)]

mod reference;

use kaonic_fec::testing::{parity, Strategy};
use kaonic_fec::{decode, encode, max_payload, LEVELS, LEVEL_NSYM};

fn rng(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn payload(seed: &mut u64, len: usize) -> Vec<u8> {
    (0..len).map(|_| rng(seed) as u8).collect()
}

/// Payload lengths covering every block count at `level`, plus the smallest ones.
fn lengths(level: usize) -> Vec<usize> {
    let max = max_payload(level, 2047);
    let mut v: Vec<usize> = (0..=40).collect();
    if level > 0 {
        let per_block = 255 - LEVEL_NSYM[level];
        for blocks in 1..=8 {
            for d in [-1i64, 0, 1] {
                let len = (blocks * per_block) as i64 - 6 + d;
                if len >= 0 && len as usize <= max {
                    v.push(len as usize);
                }
            }
        }
    }
    v.extend([200, 512, 867, 1316, max]);
    v.retain(|&l| l <= max);
    v
}

fn frame(level: usize, data: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 2048];
    let n = encode(level, data, &mut out).unwrap();
    out.truncate(n);
    out
}

/// Decodes a copy with each codec and compares results, and frames after a successful decode.
/// A failed decode may leave the frame partly corrected in either codec.
fn check(bad: &[u8], what: &str) -> bool {
    let (mut a, mut b) = (bad.to_vec(), bad.to_vec());
    let want = reference::decode(&mut a).map(|d| (d.payload, d.level, d.corrected)).map_err(|e| format!("{e:?}"));
    let got = decode(&mut b).map(|d| (d.payload, d.level, d.corrected)).map_err(|e| format!("{e:?}"));
    assert_eq!(got, want, "{what}");
    if want.is_ok() {
        assert_eq!(b, a, "frame after decode, {what}");
    }
    want.is_ok()
}

#[test]
fn encoded_frames_are_identical() {
    let mut seed = 0x1111_2222_3333_4444;
    for level in 0..LEVELS {
        for len in lengths(level) {
            let data = payload(&mut seed, len);
            let mut want = vec![0u8; 2048];
            let n = reference::encode(level, &data, &mut want).unwrap();
            assert_eq!(frame(level, &data), want[..n], "level {level} len {len}");
        }
    }
}

#[test]
fn every_parity_strategy_gives_the_frame_parity() {
    let mut seed = 0x5555_6666_7777_8888;
    for level in 1..LEVELS {
        let nsym = LEVEL_NSYM[level];
        for len in lengths(level) {
            let f = frame(level, &payload(&mut seed, len));
            let blocks = (f[0] & 7) as usize + 1;
            let kb = (f.len() - 3) / blocks - nsym;
            let data = &f[3..3 + kb * blocks];
            for strategy in Strategy::ALL {
                let mut p = vec![0u8; nsym * blocks];
                parity(level, strategy, data, blocks, kb, &mut p);
                assert_eq!(p, f[3 + kb * blocks..], "{strategy:?} level {level} len {len}");
            }
        }
    }
}

#[test]
fn targeted_error_patterns_decode_identically() {
    let mut seed = 0x9999_aaaa_bbbb_cccc;
    for level in 1..LEVELS {
        let nsym = LEVEL_NSYM[level];
        let t = nsym / 2;
        for len in lengths(level) {
            let clean = frame(level, &payload(&mut seed, len));
            let blocks = (clean[0] & 7) as usize + 1;
            let body = clean.len() - 3;
            let n = body / blocks;
            let at = |b: usize, i: usize| 3 + i * blocks + b; // codeword byte i of block b, data or parity
            let what = |case: &str| format!("level {level} len {len} blocks {blocks}: {case}");

            // First byte, last data byte, first and last parity byte of every block.
            let kb = n - nsym;
            for i in [0, kb - 1, kb, n - 1] {
                let mut bad = clean.clone();
                for b in 0..blocks {
                    bad[at(b, i)] ^= 0x5a;
                }
                assert!(check(&bad, &what(&format!("one error at byte {i} of every block"))));
            }
            // Only parity damaged, up to t per block.
            let mut bad = clean.clone();
            for b in 0..blocks {
                for j in 0..t {
                    bad[at(b, kb + j)] ^= 0x33;
                }
            }
            assert!(check(&bad, &what("t errors in the parity of every block")));
            // Exactly t and t + 1 errors in every block, spread over the codeword.
            for count in [t, t + 1] {
                let mut bad = clean.clone();
                for b in 0..blocks {
                    let mut hit = std::collections::BTreeSet::new();
                    while hit.len() < count.min(n) {
                        hit.insert(rng(&mut seed) as usize % n);
                    }
                    for &i in &hit {
                        bad[at(b, i)] ^= (rng(&mut seed) as u8) | 1;
                    }
                }
                let ok = check(&bad, &what(&format!("{count} errors in every block")));
                if count == t {
                    assert!(ok, "{}", what("t errors must be corrected"));
                }
            }
            // A burst across the interleave.
            let mut bad = clean.clone();
            let burst = (t * blocks).min(body);
            for p in 3..3 + burst {
                bad[p] ^= 0xa5;
            }
            check(&bad, &what("burst of t × blocks bytes"));
        }
    }
}

#[test]
fn random_error_patterns_decode_identically() {
    let mut seed = 0xdddd_eeee_ffff_0001;
    for level in 0..LEVELS {
        for len in lengths(level).into_iter().step_by(3) {
            let clean = frame(level, &payload(&mut seed, len));
            for trial in 0..60 {
                let mut bad = clean.clone();
                let errors = (rng(&mut seed) % 40) as usize;
                for _ in 0..errors {
                    let p = (rng(&mut seed) as usize) % bad.len();
                    bad[p] ^= (rng(&mut seed) as u8) | 1;
                }
                check(&bad, &format!("level {level} len {len} trial {trial} errors {errors}"));
            }
        }
    }
}
