//! Throughput benchmarks for `kaonic-fec`: frame encoding and decoding at every level against
//! the reference implementation, each parity strategy, and the XOR grid code and block FEC, with
//! warm and evicted caches.
//!
//! Prints one JSON object per line. An argument selects a group: `encode`, `strategy`, `decode`,
//! `level` or `erasure`. For another target, build with `cargo bench --no-run` and run the binary
//! there.

use std::hint::black_box;
use std::time::{Duration, Instant};

#[path = "../tests/reference/mod.rs"]
mod reference;

use kaonic_fec::testing::Strategy;
use kaonic_fec::{decode, encode, max_payload, LEVEL_NSYM};

/// Payload sizes, from small control packets to full frames.
const SIZES: &[usize] = &[64, 200, 512, 1316, 1890];

fn warm(mut f: impl FnMut()) -> f64 {
    let mut batch = 1u64;
    loop {
        let start = Instant::now();
        for _ in 0..batch {
            f();
        }
        if start.elapsed() >= Duration::from_millis(25) {
            break;
        }
        batch *= 2;
    }
    let mut ns: Vec<f64> = (0..9)
        .map(|_| {
            let start = Instant::now();
            for _ in 0..batch {
                f();
            }
            start.elapsed().as_nanos() as f64 / batch as f64
        })
        .collect();
    ns.sort_by(|a, b| a.partial_cmp(b).unwrap());
    ns[4]
}

fn cold(scratch: &mut [u8], mut f: impl FnMut()) -> f64 {
    let mut ns: Vec<f64> = (0..61)
        .map(|_| {
            for (i, b) in scratch.iter_mut().enumerate().step_by(32) {
                *b = b.wrapping_add(i as u8);
            }
            black_box(&scratch[0]);
            let start = Instant::now();
            f();
            start.elapsed().as_nanos() as f64
        })
        .collect();
    ns.sort_by(|a, b| a.partial_cmp(b).unwrap());
    ns[30]
}

fn report(group: &str, variant: &str, case: &str, warm_ns: f64, cold_ns: f64) {
    println!("{{\"group\":\"{group}\",\"variant\":\"{variant}\",\"case\":\"{case}\",\"warm_us\":{:.2},\"cold_us\":{:.2}}}", warm_ns / 1000.0, cold_ns / 1000.0);
}

/// As [`report`], with the payload throughput of the warm time.
fn report_rate(group: &str, variant: &str, case: &str, payload: usize, warm_ns: f64, cold_ns: f64) {
    let mbps = payload as f64 * 8.0 * 1000.0 / warm_ns;
    println!("{{\"group\":\"{group}\",\"variant\":\"{variant}\",\"case\":\"{case}\",\"payload\":{payload},\"warm_us\":{:.2},\"cold_us\":{:.2},\"mbps\":{mbps:.1}}}", warm_ns / 1000.0, cold_ns / 1000.0);
}

/// Corrupts `per_block` bytes in every block of an encoded frame, spread over data and parity.
fn corrupt(frame: &mut [u8], level: usize, per_block: usize) {
    let blocks = (frame[0] & 7) as usize + 1;
    let n = (frame.len() - 3) / blocks;
    debug_assert!(per_block <= LEVEL_NSYM[level] / 2 + 1);
    for k in 0..per_block {
        for b in 0..blocks {
            // Codeword byte 1 + k·(n − 2)/per_block, clear of the first byte of the length field.
            frame[3 + (1 + k * (n - 2) / per_block) * blocks + b] ^= 0x5a ^ k as u8;
        }
    }
}

type EncodeFn = fn(usize, &[u8], &mut [u8]) -> bool;
type DecodeFn = fn(&mut [u8]) -> bool;
const CODECS: [(&str, EncodeFn, DecodeFn); 2] = [
    ("crate", |l, p, o| encode(l, p, o).is_ok(), |f| decode(f).is_ok()),
    ("reference", |l, p, o| reference::encode(l, p, o).is_ok(), |f| reference::decode(f).is_ok()),
];

fn rng(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn main() {
    // Skip harness flags such as `--bench`.
    let only = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    let want = |g: &str| only.as_deref().is_none_or(|o| o == g);
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let data: Vec<u8> = (0..4096).map(|_| rng(&mut seed) as u8).collect();
    let mut scratch = vec![0u8; 1 << 20];
    let mut frame = vec![0u8; 2048];

    if want("encode") {
        for level in [0usize, 4, 1, 2, 3] {
            for &size in SIZES {
                let size = size.min(max_payload(level, 2047));
                let payload = &data[..size];
                for (name, enc, _) in CODECS {
                    let w = warm(|| assert!(enc(level, black_box(payload), &mut frame)));
                    let c = cold(&mut scratch, || assert!(enc(level, black_box(payload), &mut frame)));
                    report("encode", name, &format!("L{level}_{size}B"), w, c);
                }
            }
        }
    }

    if want("strategy") {
        for level in [4usize, 1, 2, 3] {
            let size = 1890.min(max_payload(level, 2047));
            let n = encode(level, &data[..size], &mut frame).unwrap();
            let nsym = LEVEL_NSYM[level];
            let blocks = (frame[0] & 7) as usize + 1;
            let kb = (n - 3) / blocks - nsym;
            let region = frame[3..3 + kb * blocks].to_vec();
            let mut parity = vec![0u8; nsym * blocks];
            for strategy in Strategy::ALL {
                let w = warm(|| kaonic_fec::testing::parity(level, strategy, black_box(&region), blocks, kb, &mut parity));
                let c = cold(&mut scratch, || kaonic_fec::testing::parity(level, strategy, black_box(&region), blocks, kb, &mut parity));
                report("strategy", &format!("{strategy:?}"), &format!("L{level}_{size}B"), w, c);
            }
        }
    }

    if want("decode") {
        for level in [0usize, 4, 1, 2, 3] {
            let size = 1890.min(max_payload(level, 2047));
            let n = encode(level, &data[..size], &mut frame).unwrap();
            let clean = frame[..n].to_vec();
            let blocks = (clean[0] & 7) as usize + 1;
            let t = LEVEL_NSYM[level] / 2;
            let mut cases = vec![("clean".to_string(), clean.clone())];
            if level > 0 {
                let mut bad = clean.clone();
                bad[3 + 37 * blocks] ^= 0x5a;
                cases.push(("1err_1block".into(), bad));
                for per in [1, 2, t, t + 1] {
                    let mut bad = clean.clone();
                    corrupt(&mut bad, level, per);
                    cases.push((format!("{per}err_per_block"), bad));
                }
            }
            let mut work = clean.clone();
            for (case, bad) in &cases {
                for (name, _, dec) in CODECS {
                    let w = warm(|| {
                        work.copy_from_slice(bad);
                        black_box(dec(black_box(&mut work)));
                    });
                    let c = cold(&mut scratch, || {
                        work.copy_from_slice(bad);
                        black_box(dec(black_box(&mut work)));
                    });
                    report("decode", name, &format!("L{level}_{case}"), w, c);
                }
            }
        }
    }

    if want("level") {
        // Encode and decode at every level and size: clean, one error, half and the whole budget.
        for (level, &nsym) in LEVEL_NSYM.iter().enumerate() {
            let t = nsym / 2;
            for &size in SIZES {
                let size = size.min(max_payload(level, 2047));
                let payload = &data[..size];
                let w = warm(|| assert!(encode(level, black_box(payload), &mut frame).is_ok()));
                let c = cold(&mut scratch, || assert!(encode(level, black_box(payload), &mut frame).is_ok()));
                report_rate("level", "encode", &format!("L{level}_{size}B"), size, w, c);
                let n = encode(level, payload, &mut frame).unwrap();
                let clean = frame[..n].to_vec();
                let mut states = vec![("clean", clean.clone())];
                if level > 0 {
                    let mut one = clean.clone();
                    one[3 + 7 * ((clean[0] & 7) as usize + 1)] ^= 0x5a;
                    states.push(("1err", one));
                    for (name, per) in [("half_budget", t.div_ceil(2)), ("full_budget", t)] {
                        let mut bad = clean.clone();
                        corrupt(&mut bad, level, per);
                        states.push((name, bad));
                    }
                }
                let mut work = clean.clone();
                for (state, bad) in &states {
                    let mut run = || {
                        work.copy_from_slice(bad);
                        assert!(decode(black_box(&mut work)).is_ok());
                    };
                    let w = warm(&mut run);
                    let c = cold(&mut scratch, &mut run);
                    report_rate("level", "decode", &format!("L{level}_{size}B_{state}"), size, w, c);
                }
            }
        }
    }

    if want("erasure") {
        // XOR grid: all repairs, then recovery of a burst of `cols` sources (with row repairs,
        // also two scattered sources in one column).
        for (n, cols, rows) in [(16usize, 4usize, false), (16, 4, true), (32, 4, true)] {
            let grid = kaonic_fec::grid::Grid::new(n, cols).unwrap();
            let count = if rows { grid.repairs() } else { cols };
            let len = 1892;
            let sources: Vec<Vec<u8>> = (0..n).map(|i| data[(i * 7) % 100..(i * 7) % 100 + len].to_vec()).collect();
            let refs: Vec<&[u8]> = sources.iter().map(Vec::as_slice).collect();
            let mut repairs = vec![vec![0u8; len]; count];
            let mut run = || {
                for (j, out) in repairs.iter_mut().enumerate() {
                    grid.repair(j, black_box(&refs), out).unwrap();
                }
            };
            let w = warm(&mut run);
            let c = cold(&mut scratch, &mut run);
            report("erasure", "grid_encode", &format!("{n}_{cols}cols{}_{len}B", if rows { "+rows" } else { "" }), w, c);
            let given: Vec<(usize, &[u8])> = repairs.iter().enumerate().map(|(j, s)| (j, s.as_slice())).collect();
            let mut losses = vec![("burst", (0..cols).collect::<Vec<_>>())];
            if rows {
                losses.push(("column_pair", vec![1, 1 + cols]));
            }
            for (name, lost) in losses {
                let mut work = sources.clone();
                let w = warm(|| {
                    let mut present: Vec<bool> = (0..n).map(|i| !lost.contains(&i)).collect();
                    let mut out: Vec<&mut [u8]> = work.iter_mut().map(Vec::as_mut_slice).collect();
                    assert_eq!(grid.recover(&mut out, &mut present, black_box(&given)).unwrap(), lost.len());
                });
                assert_eq!(work, sources);
                report("erasure", "grid_recover", &format!("{name}_{n}_{cols}cols{}_{len}B", if rows { "+rows" } else { "" }), w, 0.0);
            }
        }
        bench_block::<16>(&data, 4, false);
        bench_block::<16>(&data, 4, true);
        bench_block::<32>(&data, 4, true);
    }
}

/// Block FEC with blocks of `N` 1890-byte packets in 2048-byte frames: sending a block, then
/// receiving it with a burst of `cols` packets lost. Encoder and decoder are created once.
fn bench_block<const N: usize>(data: &[u8], cols: usize, rows: bool) {
    use kaonic_fec::block::{BlockDecoder, BlockEncoder};
    let packets: Vec<&[u8]> = (0..N).map(|i| &data[(i * 7) % 100..(i * 7) % 100 + 1890]).collect();
    let shape = format!("{N}_{cols}cols{}_1890B", if rows { "+rows" } else { "" });
    let mut encoder = BlockEncoder::<2048, N>::new(cols, rows).unwrap();
    let w = warm(|| {
        let mut bytes = 0;
        for p in &packets {
            encoder.send(black_box(p), |f| bytes += f.len());
        }
        black_box(bytes);
    });
    report("block", "encode", &shape, w, 0.0);
    let mut wire: Vec<Vec<u8>> = Vec::new();
    for p in &packets {
        encoder.send(p, |f| wire.push(f.as_slice().to_vec()));
    }
    let kept: Vec<&Vec<u8>> = wire.iter().skip(cols).collect();
    let mut decoder = Box::new(BlockDecoder::<2048, N, 2>::new());
    let w = warm(|| {
        decoder.reset();
        let mut delivered = 0;
        for p in &kept {
            decoder.receive(black_box(p), |_| delivered += 1);
        }
        assert_eq!(delivered, N);
    });
    report("block", "recover", &format!("burst_{shape}"), w, 0.0);
}
