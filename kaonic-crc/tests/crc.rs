//! Integration tests for `kaonic-crc`.
//!
//! Covers reference vectors, agreement across table widths and with an independent
//! implementation, incremental hashing, and the error-detection guarantees of CRC-32. Expected
//! values are fixed constants, so passing on any target confirms identical results across
//! targets.

use kaonic_crc::testing::Width;
use kaonic_crc::{crc32, Crc32Hasher};

/// xorshift32 bytes from seed 0x9E3779B9 (the stream the expected prefix values come from).
fn stream(len: usize) -> Vec<u8> {
    let mut s = 0x9E37_79B9u32;
    (0..len)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s as u8
        })
        .collect()
}

#[test]
fn known_vectors() {
    let vectors: &[(&[u8], u32)] = &[
        (b"", 0x0000_0000),
        (b"a", 0xE8B7_BE43),
        (b"abc", 0x3524_41C2),
        (b"123456789", 0xCBF4_3926),
        (b"The quick brown fox jumps over the lazy dog", 0x414F_A339),
        (&[0x00], 0xD202_EF8D),
        (&[0xFF], 0xFF00_0000),
        (&[0x00; 32], 0x190A_55AD),
        (&[0xFF; 32], 0xFF6C_AB0B),
    ];
    for &(data, expected) in vectors {
        assert_eq!(crc32(data), expected, "crc32 of {data:?}");
    }
    let ramp: Vec<u8> = (0..=255u8).collect();
    assert_eq!(crc32(&ramp), 0x2905_8C73);
}

/// Lengths around every step boundary (1, 4, 8, 16 bytes) and a 64 KB fingerprint.
#[test]
fn known_prefixes_and_fingerprint() {
    let data = stream(65536);
    let prefixes: &[(usize, u32)] = &[
        (1, 0xB669_474D),
        (2, 0x1BB8_A64C),
        (3, 0x6B7F_8322),
        (4, 0xBC02_96E9),
        (5, 0x8660_BA32),
        (7, 0x91C9_E89C),
        (8, 0x70F4_5717),
        (9, 0x0EA4_1615),
        (15, 0x0F05_0BB2),
        (16, 0x0CB6_7443),
        (17, 0x30B6_23ED),
        (31, 0xD175_B8BB),
        (32, 0x9EBA_8A6B),
        (33, 0xD29C_5507),
        (1023, 0xE4E5_DFAA),
        (1024, 0x6B80_DE5B),
        (1025, 0x9400_D12A),
        (2047, 0xAE29_279F),
        (2048, 0x39A2_F095),
    ];
    for &(len, expected) in prefixes {
        assert_eq!(crc32(&data[..len]), expected, "prefix of {len} bytes");
    }
    assert_eq!(crc32(&data), 0x40C2_D76F, "64 KB fingerprint");
}

#[test]
fn byte_table_matches_the_published_crc32_table() {
    let width = Width::<1>::new();
    let t = width.byte_table();
    assert_eq!(t[0], 0x0000_0000);
    assert_eq!(t[1], 0x7707_3096);
    assert_eq!(t[2], 0xEE0E_612C);
    assert_eq!(t[128], 0xEDB8_8320);
    assert_eq!(t[255], 0x2D02_EF8D);
}

/// Every width the crate can be built with gives the same CRC, checked on whichever machine
/// runs the test.
#[test]
fn all_widths_agree_on_every_length_and_alignment() {
    let (w1, w4, w8, w16) = (Width::<1>::new(), Width::<4>::new(), Width::<8>::new(), Width::<16>::new());
    let buf = stream(6000);
    for start in 0..8 {
        for len in 0..=700 {
            let d = &buf[start..start + len];
            let want = w1.crc32(d);
            assert_eq!(w4.crc32(d), want, "width 4, start {start} len {len}");
            assert_eq!(w8.crc32(d), want, "width 8, start {start} len {len}");
            assert_eq!(w16.crc32(d), want, "width 16, start {start} len {len}");
            assert_eq!(crc32(d), want, "built width, start {start} len {len}");
        }
    }
    for len in [1023, 1024, 1025, 2047, 2048, 4095, 4096, 5999] {
        let d = &buf[1..1 + len];
        let want = w1.crc32(d);
        assert_eq!(w4.crc32(d), want, "width 4, len {len}");
        assert_eq!(w8.crc32(d), want, "width 8, len {len}");
        assert_eq!(w16.crc32(d), want, "width 16, len {len}");
    }
}

/// Agreement with an independent implementation on every length up to 4 KB at eight
/// alignments, and on 1 MB.
#[test]
fn matches_crc32fast() {
    let data = stream(1 << 20);
    for start in 0..8 {
        for len in 0..=4096 - start {
            let slice = &data[start..start + len];
            assert_eq!(crc32(slice), crc32fast::hash(slice), "start {start} len {len}");
        }
    }
    assert_eq!(crc32(&data), crc32fast::hash(&data), "1 MB");
}

#[test]
fn streaming_matches_one_pass_at_every_split() {
    let data = stream(300);
    let expected = crc32(&data);
    for split in 0..=data.len() {
        let mut hasher = Crc32Hasher::new();
        hasher.update(&data[..split]);
        hasher.update(&data[split..]);
        assert_eq!(hasher.finalize(), expected, "split at {split}");
    }
    for a in (0..=data.len()).step_by(7) {
        for b in (a..=data.len()).step_by(11) {
            let mut hasher = Crc32Hasher::new();
            hasher.update(&data[..a]);
            hasher.update(&data[a..b]);
            hasher.update(&data[b..]);
            assert_eq!(hasher.finalize(), expected, "splits at {a} and {b}");
        }
    }
}

#[test]
fn streaming_edge_cases() {
    // Nothing added is the empty message.
    assert_eq!(Crc32Hasher::new().finalize(), 0);
    assert_eq!(Crc32Hasher::default().finalize(), crc32(b""));

    // Empty pieces change nothing, wherever they come.
    let mut hasher = Crc32Hasher::new();
    hasher.update(&[]);
    hasher.update(b"1234");
    hasher.update(&[]);
    hasher.update(b"56789");
    hasher.update(&[]);
    assert_eq!(hasher.finalize(), 0xCBF4_3926);

    // One byte at a time.
    let data = stream(2048);
    let mut hasher = Crc32Hasher::new();
    for byte in &data {
        hasher.update(std::slice::from_ref(byte));
    }
    assert_eq!(hasher.finalize(), crc32(&data));

    // A clone continues on its own.
    let mut first = Crc32Hasher::new();
    first.update(&data[..1000]);
    let mut second = first.clone();
    first.update(&data[1000..]);
    second.update(&data[1000..1500]);
    assert_eq!(first.finalize(), crc32(&data));
    assert_eq!(second.finalize(), crc32(&data[..1500]));
}

#[test]
fn streaming_in_any_piece_size_matches_crc32fast() {
    let data = stream(20 * 1024);
    let expected = crc32fast::hash(&data);
    for piece in [1usize, 2, 3, 4, 5, 7, 8, 9, 64, 512, 4096] {
        let mut hasher = Crc32Hasher::new();
        for part in data.chunks(piece) {
            hasher.update(part);
        }
        assert_eq!(hasher.finalize(), expected, "pieces of {piece}");
    }
}

/// CRC-32 detects every single-bit error.
#[test]
fn every_single_bit_flip_is_detected() {
    let data = stream(256);
    let original = crc32(&data);
    for bit in 0..data.len() * 8 {
        let mut damaged = data.clone();
        damaged[bit / 8] ^= 1 << (bit % 8);
        assert_ne!(crc32(&damaged), original, "bit {bit}");
    }
}

/// CRC-32 detects every burst error of 32 bits or less.
#[test]
fn every_burst_up_to_32_bits_is_detected() {
    let data = stream(64);
    let original = crc32(&data);
    let mut pattern = 0x9E37_79B9u32;
    for burst in 1..=32usize {
        for start in 0..data.len() * 8 - burst {
            pattern ^= pattern << 13;
            pattern ^= pattern >> 17;
            pattern ^= pattern << 5;
            // First and last bits set, random bits between.
            let middle = if burst > 2 { pattern & ((1u32 << (burst - 2)) - 1) } else { 0 };
            let bits = if burst == 1 { 1u64 } else { 1 | (u64::from(middle) << 1) | (1u64 << (burst - 1)) };
            let mut damaged = data.clone();
            for i in 0..burst {
                if bits & (1 << i) != 0 {
                    let at = start + i;
                    damaged[at / 8] ^= 1 << (at % 8);
                }
            }
            assert_ne!(crc32(&damaged), original, "burst of {burst} bits at bit {start}");
        }
    }
}
