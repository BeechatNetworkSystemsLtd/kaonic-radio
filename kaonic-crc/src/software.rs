//! Table-driven CRC-32.
//!
//! The classic byte-at-a-time table method, extended to process several bytes per step with
//! one lookup table per byte position. The step width is selected per architecture: wider
//! steps reduce the work per byte but enlarge the tables, which is counterproductive on cores
//! with small data caches.

const POLY: u32 = 0xEDB8_8320;

#[cfg(target_arch = "arm")]
const WIDTH: usize = 4;
#[cfg(not(target_arch = "arm"))]
const WIDTH: usize = 8;

/// Builds the lookup tables. Table `k` holds each byte value's contribution when `k` further
/// bytes of the same step follow it.
const fn tables<const N: usize>() -> [[u32; 256]; N] {
    let mut t = [[0u32; 256]; N];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { POLY ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut s = 1;
    while s < N {
        let mut i = 0;
        while i < 256 {
            let prev = t[s - 1][i];
            t[s][i] = (prev >> 8) ^ t[0][(prev & 0xff) as usize];
            i += 1;
        }
        s += 1;
    }
    t
}

static TABLES: [[u32; 256]; WIDTH] = tables::<WIDTH>();

/// Extends the finished CRC value `crc` (0 for a new message) over `data` using `N` tables,
/// where `N` is 1 or at least 4.
fn update_with<const N: usize>(t: &[[u32; 256]; N], crc: u32, data: &[u8]) -> u32 {
    let byte = |c: u32, b: u8| (c >> 8) ^ t[0][((c ^ b as u32) & 0xff) as usize];
    let mut c = !crc;
    let mut rest = data;
    if N >= 4 {
        // Bytes up to a 4-byte boundary go one at a time, so the word loads are aligned.
        let (head, body) = data.split_at(data.as_ptr().align_offset(4).min(data.len()));
        for &b in head {
            c = byte(c, b);
        }
        let mut chunks = body.chunks_exact(N);
        for chunk in &mut chunks {
            // The running CRC is folded into the first four bytes of the step.
            let x = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) ^ c;
            let mut next = t[N - 1][(x & 0xff) as usize]
                ^ t[N - 2][((x >> 8) & 0xff) as usize]
                ^ t[N - 3][((x >> 16) & 0xff) as usize]
                ^ t[N - 4][(x >> 24) as usize];
            for (k, &byte) in chunk.iter().enumerate().skip(4) {
                next ^= t[N - 1 - k][byte as usize];
            }
            c = next;
        }
        rest = chunks.remainder();
    }
    for &b in rest {
        c = byte(c, b);
    }
    !c
}

pub(crate) fn update(crc: u32, data: &[u8]) -> u32 {
    // The table address is hidden from the optimiser, which would otherwise fold each table's
    // constant offset into every lookup and, on some targets, add an instruction per byte.
    update_with(core::hint::black_box(&TABLES), crc, data)
}

/// The algorithm at an explicit width `N` (1 or at least 4), allowing every width to be
/// verified on any target.
pub struct Width<const N: usize> {
    tables: [[u32; 256]; N],
}

impl<const N: usize> Width<N> {
    /// Builds the lookup tables for this width.
    pub fn new() -> Self {
        assert!(N == 1 || N >= 4, "width must be 1 or at least 4");
        Self { tables: tables::<N>() }
    }

    /// Returns the single-byte lookup table.
    pub fn byte_table(&self) -> &[u32; 256] {
        &self.tables[0]
    }

    /// Computes the CRC-32 of `data` at this width.
    pub fn crc32(&self, data: &[u8]) -> u32 {
        update_with(&self.tables, 0, data)
    }
}

impl<const N: usize> Default for Width<N> {
    fn default() -> Self {
        Self::new()
    }
}
