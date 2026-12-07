//! Throughput benchmark for `kaonic-crc`.
//!
//! Measures this crate against alternative strategies and implementations across typical
//! packet sizes, with warm caches and with caches evicted before each call. Every variant is
//! validated against an independent implementation before timing. Results are printed as one
//! JSON object per line.
//!
//! To benchmark another target, build with `cargo bench --no-run` and run the resulting binary
//! on that target.

use std::hint::black_box;
use std::time::{Duration, Instant};

use kaonic_crc::testing::Width;

/// Payload sizes, from small control packets to full frames.
const SIZES: &[usize] = &[16, 64, 128, 200, 512, 867, 1316, 1692, 1894, 2040];

type Variant = (&'static str, Box<dyn Fn(&[u8]) -> u32>);

fn bitwise(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// Other implementations, for comparison.
static CRC_TABLE1: crc::Crc<u32> = crc::Crc::<u32>::new(&crc::CRC_32_ISO_HDLC);
static CRC_SLICE16: crc::Crc<u32, crc::Table<16>> = crc::Crc::<u32, crc::Table<16>>::new(&crc::CRC_32_ISO_HDLC);

/// A C implementation, for comparison.
fn zlib(data: &[u8]) -> u32 {
    // SAFETY: the function reads exactly `len` bytes from `buf`; the slice is valid for that long.
    unsafe { libz_sys::crc32(0, data.as_ptr(), data.len() as libz_sys::uInt) as u32 }
}

fn warm(data: &[u8], f: &dyn Fn(&[u8]) -> u32) -> f64 {
    let mut sink = f(data);
    let mut batch = 1u64;
    loop {
        let start = Instant::now();
        for _ in 0..batch {
            sink ^= f(black_box(data));
        }
        if start.elapsed() >= Duration::from_millis(30) {
            break;
        }
        batch *= 2;
    }
    let mut samples: Vec<f64> = (0..9)
        .map(|_| {
            let start = Instant::now();
            for _ in 0..batch {
                sink ^= f(black_box(data));
            }
            start.elapsed().as_nanos() as f64 / batch as f64
        })
        .collect();
    black_box(sink);
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    samples[4]
}

fn cold(data: &[u8], f: &dyn Fn(&[u8]) -> u32, scratch: &mut [u8]) -> f64 {
    let mut samples: Vec<f64> = (0..101)
        .map(|_| {
            for (i, b) in scratch.iter_mut().enumerate().step_by(32) {
                *b = b.wrapping_add(i as u8);
            }
            black_box(&scratch[0]);
            let start = Instant::now();
            black_box(f(black_box(data)));
            start.elapsed().as_nanos() as f64
        })
        .collect();
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    samples[50]
}

fn main() {
    // `cargo bench` passes harness flags such as --bench; nothing to parse.
    let mut seed = 0x1234_5678u32;
    let data: Vec<u8> = (0..4200)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();

    let (w1, w4, w8, w16) = (Width::<1>::new(), Width::<4>::new(), Width::<8>::new(), Width::<16>::new());
    let variants: Vec<Variant> = vec![
        ("kaonic_crc", Box::new(kaonic_crc::crc32)),
        ("bitwise", Box::new(bitwise)),
        ("byte_table_1KB", Box::new(move |d| w1.crc32(d))),
        ("width4_4KB", Box::new(move |d| w4.crc32(d))),
        ("width8_8KB", Box::new(move |d| w8.crc32(d))),
        ("width16_16KB", Box::new(move |d| w16.crc32(d))),
        ("crc32fast", Box::new(crc32fast::hash)),
        ("crc_crate_table", Box::new(|d| CRC_TABLE1.checksum(d))),
        ("crc_crate_slice16", Box::new(|d| CRC_SLICE16.checksum(d))),
        ("zlib", Box::new(zlib)),
    ];

    for len in 0..3000 {
        let slice = &data[len % 7..len % 7 + len];
        let want = crc32fast::hash(slice);
        for (name, f) in &variants {
            assert_eq!(f(slice), want, "{name} len {len}");
        }
    }

    let mut scratch = vec![0u8; 1 << 20];
    for &size in SIZES {
        let d = &data[1..1 + size];
        for (name, f) in &variants {
            let w = warm(d, f.as_ref());
            let c = cold(d, f.as_ref(), &mut scratch);
            println!("{{\"variant\":\"{name}\",\"bytes\":{size},\"warm_ns\":{w:.0},\"cold_ns\":{c:.0},\"warm_mb_s\":{:.1}}}", size as f64 / w * 1000.0);
        }
    }
}
