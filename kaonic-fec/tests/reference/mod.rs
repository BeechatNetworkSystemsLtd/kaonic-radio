//! Earlier, simpler version of the frame codec, kept as a regression oracle: one block at a
//! time, with every correction verified by re-encoding. It shares the field and CRC definitions;
//! `tests/known_answer.rs` pins the format independently.
#![allow(dead_code, clippy::all)]

mod gf {
    const fn tables() -> ([u8; 512], [u8; 256]) {
        let mut exp = [0u8; 512];
        let mut log = [0u8; 256];
        let mut x: u16 = 1;
        let mut i = 0;
        while i < 255 {
            exp[i] = x as u8;
            log[x as usize] = i as u8;
            x <<= 1;
            if x & 0x100 != 0 {
                x ^= 0x11d;
            }
            i += 1;
        }
        while i < 512 {
            exp[i] = exp[i - 255];
            i += 1;
        }
        (exp, log)
    }

    const TABLES: ([u8; 512], [u8; 256]) = tables();
    /// α^i for i in 0..512 (doubled, so a sum of two logs needs no reduction).
    pub static EXP: [u8; 512] = TABLES.0;
    /// log_α(x) for x != 0.
    pub static LOG: [u8; 256] = TABLES.1;

    /// α^e for constant evaluation, e in 0..512.
    pub(crate) const fn pow_alpha_const(e: usize) -> u8 {
        TABLES.0[e % 255]
    }

    /// `mul` for constant evaluation (reads the tables through a const, not the statics).
    pub(crate) const fn mul_const(a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 { 0 } else { TABLES.0[TABLES.1[a as usize] as usize + TABLES.1[b as usize] as usize] }
    }

    #[inline]
    pub fn mul(a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 { 0 } else { EXP[LOG[a as usize] as usize + LOG[b as usize] as usize] }
    }

    #[inline]
    pub fn div(a: u8, b: u8) -> u8 {
        debug_assert!(b != 0);
        if a == 0 { 0 } else { EXP[(LOG[a as usize] as usize + 255 - LOG[b as usize] as usize) % 255] }
    }

    #[inline]
    pub fn inv(a: u8) -> u8 {
        div(1, a)
    }

    /// Evaluates a polynomial (highest degree first) at x.
    pub fn eval(poly: &[u8], x: u8) -> u8 {
        let mut y = 0u8;
        if x == 0 {
            return poly.last().copied().unwrap_or(0);
        }
        let lx = LOG[x as usize] as usize;
        for &c in poly {
            y = if y == 0 { c } else { EXP[LOG[y as usize] as usize + lx] ^ c };
        }
        y
    }

}

mod rs {
    use super::gf;

    /// Parity bytes per block supported by the word-wide encoder.
    pub const MAX_NSYM: usize = 32;

    /// Generator polynomial for `nsym` parity bytes, highest degree first (monic, `nsym + 1` terms).
    const fn generator_poly(nsym: usize) -> [u8; MAX_NSYM + 1] {
        let mut g = [0u8; MAX_NSYM + 1];
        g[0] = 1;
        let mut len = 1;
        let mut i = 0;
        while i < nsym {
            // g × (x + α^i): each coefficient gains α^i times its left neighbour.
            let root = gf::pow_alpha_const(i);
            let mut j = len;
            while j > 0 {
                g[j] ^= gf::mul_const(g[j - 1], root);
                j -= 1;
            }
            len += 1;
            i += 1;
        }
        g
    }

    /// Row f = f × generator[1..], packed into `L` words (register byte 0 is the top byte of word 0).
    const fn rows<const L: usize>(nsym: usize) -> [[u64; L]; 256] {
        let generator = generator_poly(nsym);
        let mut rows = [[0u64; L]; 256];
        let mut f = 0;
        while f < 256 {
            let mut i = 0;
            while i < nsym {
                let byte = gf::mul_const(f as u8, generator[i + 1]) as u64;
                rows[f][i / 8] |= byte << (56 - 8 * (i % 8));
                i += 1;
            }
            f += 1;
        }
        rows
    }

    static GEN4: [u8; MAX_NSYM + 1] = generator_poly(4);
    static GEN8: [u8; MAX_NSYM + 1] = generator_poly(8);
    static GEN16: [u8; MAX_NSYM + 1] = generator_poly(16);
    static GEN32: [u8; MAX_NSYM + 1] = generator_poly(32);
    static ROWS4: [[u64; 1]; 256] = rows::<1>(4);
    static ROWS8: [[u64; 1]; 256] = rows::<1>(8);
    static ROWS16: [[u64; 2]; 256] = rows::<2>(16);
    static ROWS32: [[u64; 4]; 256] = rows::<4>(32);

    #[derive(Clone, Copy)]
    enum Rows {
        One(&'static [[u64; 1]; 256]),
        Two(&'static [[u64; 2]; 256]),
        Four(&'static [[u64; 4]; 256]),
    }

    /// A code with `nsym` parity bytes per block; tables are static, so this is a few words.
    #[derive(Clone, Copy)]
    pub struct Rs {
        nsym: usize,
        #[cfg_attr(not(test), allow(dead_code))]
        generator: &'static [u8; MAX_NSYM + 1],
        rows: Rows,
    }

    impl Rs {
        /// `nsym` must be 4, 8, 16 or 32 (the levels' sizes); anything else is a programming error.
        pub const fn new(nsym: usize) -> Self {
            match nsym {
                4 => Self { nsym, generator: &GEN4, rows: Rows::One(&ROWS4) },
                8 => Self { nsym, generator: &GEN8, rows: Rows::One(&ROWS8) },
                16 => Self { nsym, generator: &GEN16, rows: Rows::Two(&ROWS16) },
                32 => Self { nsym, generator: &GEN32, rows: Rows::Four(&ROWS32) },
                _ => panic!("nsym must be 4, 8, 16 or 32"),
            }
        }

        pub const fn nsym(&self) -> usize {
            self.nsym
        }

        /// The generator polynomial, highest degree first.
        #[cfg(test)]
        pub fn generator(&self) -> &[u8] {
            &self.generator[..self.nsym + 1]
        }

        /// Parity of the `count` data bytes `stream[start], stream[start + step], …` into `parity`.
        ///
        /// # Panics
        /// If `stream` does not hold all `count` bytes (callers derive both from one layout).
        #[inline]
        pub fn encode_strided(&self, stream: &[u8], start: usize, step: usize, count: usize, parity: &mut [u8]) {
            assert!(count == 0 || start + (count - 1) * step < stream.len(), "stream too short");
            let bytes = stream[start..].iter().step_by(step).take(count).copied();
            match self.rows {
                Rows::One(rows) => lfsr(rows, bytes, &mut parity[..self.nsym]),
                Rows::Two(rows) => lfsr(rows, bytes, &mut parity[..self.nsym]),
                Rows::Four(rows) => lfsr(rows, bytes, &mut parity[..self.nsym]),
            }
        }

        /// Corrects a codeword (data then parity) in place; returns the number of bytes fixed.
        #[cfg(test)]
        pub fn correct(&self, codeword: &mut [u8]) -> Result<usize, ()> {
            let nsym = self.nsym;
            let n = codeword.len();
            if n > 255 || n <= nsym {
                return Err(());
            }
            let mut expected = [0u8; MAX_NSYM];
            self.encode_strided(codeword, 0, 1, n - nsym, &mut expected);
            let mut remainder = [0u8; MAX_NSYM];
            for j in 0..nsym {
                remainder[j] = codeword[n - nsym + j] ^ expected[j];
            }
            self.correct_with_remainder(codeword, &remainder[..nsym])
        }

        /// Like [`Rs::correct`], given the received parity XOR the parity recomputed from the
        /// received data. That difference is r(x) mod g(x), so the syndromes cost nsym² multiplies
        /// instead of n × nsym.
        ///
        /// Codeword byte `i` is the coefficient of x^(n-1-i). With the generator's roots at
        /// α^0..α^(nsym-1), the syndromes are S_j = r(α^j); Massey's shift-register synthesis gives
        /// the error locator Λ(x) = Π(1 - X_k·x) with X_k = α^p for an error at power p; the roots
        /// of Λ give the positions, and Forney's formula with the formal derivative Λ'(x) gives each
        /// magnitude e_k = X_k·Ω(X_k⁻¹) / Λ'(X_k⁻¹), where Ω(x) = S(x)·Λ(x) mod x^nsym.
        pub fn correct_with_remainder(&self, codeword: &mut [u8], remainder: &[u8]) -> Result<usize, ()> {
            let nsym = self.nsym;
            let n = codeword.len();
            if n > 255 || n <= nsym || remainder.len() != nsym {
                return Err(());
            }

            // Syndromes, S_j = R(α^j); all zero means the block is a codeword.
            let mut synd = [0u8; MAX_NSYM];
            let mut clean = true;
            for (j, s) in synd[..nsym].iter_mut().enumerate() {
                *s = gf::eval(remainder, gf::EXP[j]);
                clean &= *s == 0;
            }
            if clean {
                return Ok(0);
            }

            // Massey's synthesis of the shortest LFSR generating the syndromes. Polynomials are
            // lowest degree first: c is the connection polynomial (the locator Λ), b the copy from
            // the last length change, l the register length, m the steps since then, last_d the
            // discrepancy at that change.
            let mut c = [0u8; MAX_NSYM + 1];
            let mut b = [0u8; MAX_NSYM + 1];
            c[0] = 1;
            b[0] = 1;
            let (mut l, mut m, mut last_d) = (0usize, 1usize, 1u8);
            for k in 0..nsym {
                let mut d = synd[k];
                for i in 1..=l.min(k) {
                    d ^= gf::mul(c[i], synd[k - i]);
                }
                if d == 0 {
                    m += 1;
                    continue;
                }
                let scale = gf::div(d, last_d);
                let previous = c;
                // c(x) -= scale · x^m · b(x), kept within nsym + 1 terms.
                for i in 0..=nsym {
                    if i + m > nsym {
                        break;
                    }
                    c[i + m] ^= gf::mul(scale, b[i]);
                }
                if 2 * l <= k {
                    l = k + 1 - l;
                    b = previous;
                    last_d = d;
                    m = 1;
                } else {
                    m += 1;
                }
            }
            if l == 0 || 2 * l > nsym {
                return Err(());
            }
            let locator = &c[..=l];

            // Positions: power p is in error when Λ(α^-p) = 0. Term j of Λ(α^-p) is Λ_j·α^(-p·j);
            // each step in p multiplies term j by α^-j.
            let mut terms = [0u8; MAX_NSYM / 2 + 1];
            terms[..=l].copy_from_slice(locator);
            let mut powers = [0usize; MAX_NSYM / 2];
            let mut found = 0;
            for p in 0..n {
                let sum = terms[..=l].iter().fold(0u8, |acc, &t| acc ^ t);
                if sum == 0 {
                    if found == l {
                        return Err(());
                    }
                    powers[found] = p;
                    found += 1;
                }
                for (j, term) in terms[1..=l].iter_mut().enumerate() {
                    if *term != 0 {
                        // × α^-(j+1): add 255 - (j+1) to the log (EXP is doubled, so no reduction).
                        *term = gf::EXP[gf::LOG[*term as usize] as usize + 254 - j];
                    }
                }
            }
            if found != l {
                return Err(());
            }

            // Error evaluator Ω(x) = S(x)·Λ(x) mod x^nsym.
            let mut omega = [0u8; MAX_NSYM];
            for (i, &li) in locator.iter().enumerate() {
                if li == 0 {
                    continue;
                }
                for j in 0..nsym - i {
                    omega[i + j] ^= gf::mul(li, synd[j]);
                }
            }

            // Forney: e = X·Ω(X⁻¹) / Λ'(X⁻¹); Λ' keeps the odd terms (characteristic 2).
            for &p in &powers[..found] {
                let x = gf::EXP[p];
                let x_inv = gf::EXP[(255 - p) % 255];
                let mut num = 0u8;
                let mut xi = 1u8;
                for &o in &omega[..nsym] {
                    num ^= gf::mul(o, xi);
                    xi = gf::mul(xi, x_inv);
                }
                let mut den = 0u8;
                let mut xi = 1u8;
                for (j, &lj) in locator.iter().enumerate().skip(1) {
                    if j % 2 == 1 {
                        den ^= gf::mul(lj, xi);
                    }
                    xi = gf::mul(xi, x_inv);
                }
                if den == 0 {
                    return Err(());
                }
                codeword[n - 1 - p] ^= gf::div(gf::mul(x, num), den);
            }

            // Verify with the fast encoder: the corrected data must give the corrected parity.
            let mut check = [0u8; MAX_NSYM];
            self.encode_strided(codeword, 0, 1, n - nsym, &mut check);
            if check[..nsym] != codeword[n - nsym..] {
                return Err(());
            }
            Ok(found)
        }
    }

    #[inline(always)]
    fn lfsr<const L: usize>(rows: &[[u64; L]; 256], bytes: impl Iterator<Item = u8>, parity: &mut [u8]) {
        let mut reg = [0u64; L];
        for byte in bytes {
            let row = &rows[(byte ^ (reg[0] >> 56) as u8) as usize];
            for k in 0..L {
                let carry = if k + 1 < L { reg[k + 1] >> 56 } else { 0 };
                reg[k] = ((reg[k] << 8) | carry) ^ row[k];
            }
        }
        for (i, out) in parity.iter_mut().enumerate() {
            *out = (reg[i / 8] >> (56 - 8 * (i % 8))) as u8;
        }
    }

}



/// Parity bytes per block, by level. Level 4 is the light one: 2 byte errors per block.
pub const LEVEL_NSYM: [usize; 5] = [0, 8, 16, 32, 4];
pub const LEVELS: usize = LEVEL_NSYM.len();
pub const MAX_BLOCKS: usize = 8;
const HEADER: usize = 3;
const PREFIX: usize = 6;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Error {
    /// The payload does not fit the frame at this level.
    TooLarge,
    /// The frame's header or layout makes no sense.
    Layout,
    /// More errors than the code corrects, or the CRC still fails after correction.
    Uncorrectable,
}

/// The code for a level; its tables are static, built at compile time.
#[inline]
const fn codec(level: usize) -> rs::Rs {
    rs::Rs::new(LEVEL_NSYM[level])
}

/// Blocks and data bytes per block for `payload` bytes at `level` (a valid level).
const fn layout(level: usize, payload: usize) -> (usize, usize) {
    let total = PREFIX + payload;
    if level == 0 {
        return (1, total);
    }
    let per_block = 255 - LEVEL_NSYM[level];
    let mut blocks = total.div_ceil(per_block);
    if blocks == 0 {
        blocks = 1;
    }
    (blocks, total.div_ceil(blocks))
}

/// Frame length for `payload` bytes at `level`, or None if it needs more than 8 blocks or the
/// length does not fit the 16-bit length field.
pub const fn encoded_len(level: usize, payload: usize) -> Option<usize> {
    if level >= LEVELS || payload > u16::MAX as usize {
        return None;
    }
    let (blocks, kb) = layout(level, payload);
    if blocks > MAX_BLOCKS || payload > u16::MAX as usize {
        return None;
    }
    Some(HEADER + blocks * (kb + LEVEL_NSYM[level]))
}

/// The largest payload whose frame fits `max_frame` bytes at `level`.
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

/// Encodes `payload` at `level` into `out`; returns the frame length. Never panics: a bad level,
/// a payload too large for the level, or a short `out` is an error.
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
    data[2..6].copy_from_slice(&frame_crc(payload).to_le_bytes());
    data[PREFIX..PREFIX + payload.len()].copy_from_slice(payload);
    data[PREFIX + payload.len()..].fill(0);
    if level > 0 {
        let rs = codec(level);
        let nsym = rs.nsym();
        let (data, parity) = out[HEADER..len].split_at_mut(data_len);
        let mut block_parity = [0u8; rs::MAX_NSYM];
        for b in 0..blocks {
            rs.encode_strided(data, b, blocks, kb, &mut block_parity[..nsym]);
            for (j, &p) in block_parity[..nsym].iter().enumerate() {
                parity[j * blocks + b] = p;
            }
        }
    }
    Ok(len)
}

/// What [`decode`] found.
#[derive(Debug, PartialEq, Eq)]
pub struct Decoded {
    /// Where the payload is in the frame.
    pub payload: std::ops::Range<usize>,
    pub level: usize,
    /// Bytes corrected (0 for a clean frame).
    pub corrected: usize,
}

fn header(frame: &[u8]) -> u8 {
    let (a, b, c) = (frame[0], frame[1], frame[2]);
    (a & b) | (a & c) | (b & c)
}

/// CRC-32 over the length field and the payload, so a frame of zeros (length 0, CRC 0) is not
/// a valid empty payload.
fn frame_crc(payload: &[u8]) -> u32 {
    let mut hasher = kaonic_crc::Crc32Hasher::new();
    hasher.update(&(payload.len() as u16).to_le_bytes());
    hasher.update(payload);
    hasher.finalize()
}

fn crc_ok(frame: &[u8], data_len: usize) -> Option<std::ops::Range<usize>> {
    let data = &frame[HEADER..HEADER + data_len];
    let len = u16::from_le_bytes([data[0], data[1]]) as usize;
    if PREFIX + len > data_len {
        return None;
    }
    let crc = u32::from_le_bytes([data[2], data[3], data[4], data[5]]);
    (frame_crc(&data[PREFIX..PREFIX + len]) == crc).then_some(HEADER + PREFIX..HEADER + PREFIX + len)
}

/// Decodes a frame in place, correcting it if needed. Safe on any input: a frame off the air
/// that is not a valid FEC frame is an error, never a panic, and a payload is only returned
/// when its CRC matches.
pub fn decode(frame: &mut [u8]) -> Result<Decoded, Error> {
    if frame.len() < HEADER + PREFIX {
        return Err(Error::Layout);
    }
    let hdr = header(frame);
    let level = ((hdr >> 4) & 7) as usize;
    let blocks = (hdr & 7) as usize + 1;
    if level >= LEVELS {
        return Err(Error::Layout);
    }
    // Level 0 has no blocks to interleave: exactly one header reading is valid.
    if level == 0 && blocks != 1 {
        return Err(Error::Layout);
    }
    let nsym = LEVEL_NSYM[level];
    let body = frame.len() - HEADER;
    if body % blocks != 0 || body / blocks <= nsym || body / blocks > 255 && level > 0 {
        return Err(Error::Layout);
    }
    let kb = body / blocks - nsym;
    let data_len = kb * blocks;
    if data_len < PREFIX {
        return Err(Error::Layout);
    }
    if let Some(payload) = crc_ok(frame, data_len) {
        return Ok(Decoded { payload, level, corrected: 0 });
    }
    if level == 0 {
        return Err(Error::Uncorrectable);
    }
    let rs = codec(level);
    let mut corrected = 0;
    let mut expected = [0u8; rs::MAX_NSYM];
    let mut codeword = [0u8; 255];
    for b in 0..blocks {
        let (data, parity) = frame[HEADER..].split_at(data_len);
        rs.encode_strided(data, b, blocks, kb, &mut expected[..nsym]);
        if (0..nsym).all(|j| parity[j * blocks + b] == expected[j]) {
            continue;
        }
        let n = kb + nsym;
        for i in 0..kb {
            codeword[i] = data[i * blocks + b];
        }
        let mut remainder = [0u8; rs::MAX_NSYM];
        for j in 0..nsym {
            codeword[kb + j] = parity[j * blocks + b];
            remainder[j] = parity[j * blocks + b] ^ expected[j];
        }
        corrected += rs.correct_with_remainder(&mut codeword[..n], &remainder[..nsym]).map_err(|_| Error::Uncorrectable)?;
        for i in 0..kb {
            frame[HEADER + i * blocks + b] = codeword[i];
        }
    }
    let payload = crc_ok(frame, data_len).ok_or(Error::Uncorrectable)?;
    Ok(Decoded { payload, level, corrected })
}
