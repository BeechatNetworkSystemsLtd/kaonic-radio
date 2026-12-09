//! Systematic Reed-Solomon codes over GF(2^8) with generator roots α^0..α^(nsym−1), shortened to
//! any block length up to 255.
//!
//! Encoding is a byte-wise LFSR with the register in u32 words: each data byte XORs in one
//! precomputed row instead of `nsym` field multiplications. [`Strategy`] selects how interleaved
//! blocks are traversed. All tables are built at compile time.
//!
//! A block is decoded only when its recomputed parity differs from the received parity. The
//! syndromes are taken from that difference; a single error is located directly, otherwise
//! Berlekamp-Massey, a Chien search and Forney's formula find the errors.

use crate::gf;

/// Parity bytes per block supported by the encoders.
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

/// Row f = f × generator[1..] as `N` bytes, built at compile time.
const fn byte_rows<const N: usize>() -> [[u8; N]; 256] {
    let generator = generator_poly(N);
    let mut rows = [[0u8; N]; 256];
    let mut f = 0;

    while f < 256 {
        let mut i = 0;

        while i < N {
            rows[f][i] = gf::mul_const(f as u8, generator[i + 1]);
            i += 1;
        }

        f += 1;
    }

    rows
}

/// The same rows packed into `L` u32 words; register byte 0 is the top byte of word 0.
const fn word_rows<const N: usize, const L: usize>() -> [[u32; L]; 256] {
    let bytes = byte_rows::<N>();
    let mut rows = [[0u32; L]; 256];
    let mut f = 0;

    while f < 256 {
        let mut i = 0;

        while i < N {
            rows[f][i / 4] |= (bytes[f][i] as u32) << (24 - 8 * (i % 4));
            i += 1;
        }

        f += 1;
    }

    rows
}

static WORDS4: [[u32; 1]; 256] = word_rows::<4, 1>();
static WORDS8: [[u32; 2]; 256] = word_rows::<8, 2>();
static WORDS16: [[u32; 4]; 256] = word_rows::<16, 4>();
static WORDS32: [[u32; 8]; 256] = word_rows::<32, 8>();

/// Traversal used to compute interleaved parity; all strategies give identical results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    /// One block at a time, register in u32 words.
    Words,
    /// Four blocks advanced together, then the remainder one at a time.
    Interleaved,
    /// All blocks in a single sequential pass over the data.
    OnePass,
}

impl Strategy {
    /// Every strategy, for tests and benchmarks.
    pub const ALL: [Strategy; 3] = [Strategy::Words, Strategy::Interleaved, Strategy::OnePass];
}

/// A code with `nsym` parity bytes per block; its tables are static.
#[derive(Clone, Copy)]
pub struct Rs {
    nsym: usize,
}

impl Rs {
    /// # Panics
    /// Unless `nsym` is 4, 8, 16 or 32; in constant evaluation this fails the build.
    pub const fn new(nsym: usize) -> Self {
        assert!(matches!(nsym, 4 | 8 | 16 | 32), "nsym must be 4, 8, 16 or 32");
        Self { nsym }
    }

    #[cfg(test)]
    pub const fn nsym(&self) -> usize {
        self.nsym
    }

    /// The generator polynomial, highest degree first, in its first `nsym + 1` entries.
    #[cfg(test)]
    pub fn generator(&self) -> [u8; MAX_NSYM + 1] {
        generator_poly(self.nsym)
    }

    /// Fastest strategy for whole frames on this target, chosen by measurement.
    fn frame_strategy(&self) -> Strategy {
        if !cfg!(target_arch = "arm") {
            Strategy::OnePass
        } else if self.nsym == 4 {
            Strategy::Interleaved
        } else {
            Strategy::Words
        }
    }

    /// Computes the parity of `blocks` interleaved blocks of `kb` bytes (byte `i` of block `b` at
    /// `i × blocks + b`) into `parity`, interleaved the same way.
    ///
    /// # Panics
    /// If `data` or `parity` is shorter than the layout.
    #[inline]
    pub fn encode_frame(&self, data: &[u8], blocks: usize, kb: usize, parity: &mut [u8]) {
        self.encode_frame_with(self.frame_strategy(), data, blocks, kb, parity);
    }

    /// Computes the parity of block `b` of an interleaved region into `parity[..nsym]`.
    ///
    /// # Panics
    /// As [`Rs::encode_frame`], or if `b >= blocks`.
    pub fn encode_block(&self, data: &[u8], blocks: usize, b: usize, kb: usize, parity: &mut [u8]) {
        assert!(b < blocks && kb <= 255 && data.len() >= blocks * kb && parity.len() >= self.nsym, "layout");
        let column = data[..blocks * kb].chunks_exact(blocks).map(|c| c[b]);
        let parity = &mut parity[..self.nsym];

        match self.nsym {
            4 => store(&words(&WORDS4, column), parity),
            8 => store(&words(&WORDS8, column), parity),
            16 => store(&words(&WORDS16, column), parity),
            _ => store(&words(&WORDS32, column), parity),
        }
    }

    /// [`Rs::encode_frame`] with an explicit strategy.
    pub fn encode_frame_with(&self, strategy: Strategy, data: &[u8], blocks: usize, kb: usize, parity: &mut [u8]) {
        assert!(blocks > 0 && blocks <= crate::MAX_BLOCKS, "block count");
        assert!(data.len() >= blocks * kb && parity.len() >= blocks * self.nsym, "layout");
        let data = &data[..blocks * kb];
        let parity = &mut parity[..blocks * self.nsym];

        match (strategy, self.nsym) {
            (Strategy::OnePass, 4) => one_pass(&WORDS4, data, blocks, parity),
            (Strategy::OnePass, 8) => one_pass(&WORDS8, data, blocks, parity),
            (Strategy::OnePass, 16) => one_pass(&WORDS16, data, blocks, parity),
            (Strategy::OnePass, _) => one_pass(&WORDS32, data, blocks, parity),
            (Strategy::Interleaved, 4) => interleaved(&WORDS4, data, blocks, parity),
            (Strategy::Interleaved, 8) => interleaved(&WORDS8, data, blocks, parity),
            (Strategy::Interleaved, 16) => interleaved(&WORDS16, data, blocks, parity),
            (Strategy::Interleaved, _) => interleaved(&WORDS32, data, blocks, parity),
            _ => {
                let mut block = [0u8; MAX_NSYM];

                for b in 0..blocks {
                    self.encode_block(data, blocks, b, kb, &mut block);

                    for (j, &p) in block[..self.nsym].iter().enumerate() {
                        parity[j * blocks + b] = p;
                    }
                }
            }
        }
    }

    /// Locates the errors in an `n`-byte block from `remainder`, the received parity XOR the
    /// parity recomputed from the received data. On success calls `fix(i, e)` for each error
    /// (XOR `e` into codeword byte `i`, the coefficient of x^(n−1−i)) and returns the error count;
    /// on failure `fix` is not called.
    ///
    /// A correction is accepted only if it reproduces every syndrome, that is, if the corrected
    /// block is a codeword.
    #[inline(never)]
    pub fn correct(&self, n: usize, remainder: &[u8], mut fix: impl FnMut(usize, u8)) -> Result<usize, ()> {
        let nsym = self.nsym;

        if n > 255 || n <= nsym || remainder.len() != nsym {
            return Err(());
        }

        let synd = syndromes(remainder);
        let synd = &synd[..nsym];

        if synd.iter().all(|&s| s == 0) {
            return Ok(0);
        }

        // One error e at power p gives S_j = e·α^(p·j): a geometric sequence with S_0 = e.
        if let Some(p) = single_error(synd) {
            if p >= n {
                return Err(());
            }

            fix(n - 1 - p, synd[0]);
            return Ok(1);
        }

        let (locator, l) = berlekamp_massey(synd);

        // A single error was handled above, so a valid locator here has two or more roots.
        if l < 2 || 2 * l > nsym {
            return Err(());
        }

        let locator = &locator[..=l];
        let powers = chien(locator, n).ok_or(())?;
        let values = forney(synd, locator, &powers[..l]).ok_or(())?;

        // Accept only if the errors reproduce every syndrome: Σ_k e_k·X_k^j = S_j.
        let mut exps = [0u8; MAX_NSYM / 2];

        for &s in synd {
            let mut acc = 0u8;

            for ((&value, exp), &p) in values[..l].iter().zip(&mut exps[..l]).zip(&powers[..l]) {
                acc ^= gf::mul_exp(value, *exp);
                *exp = add_mod255(*exp, p);
            }

            if acc != s {
                return Err(());
            }
        }

        for (&p, &value) in powers[..l].iter().zip(&values[..l]) {
            fix(n - 1 - p as usize, value);
        }

        Ok(l)
    }

    /// Corrects a codeword (data then parity) in place; returns the number of bytes fixed.
    #[cfg(test)]
    pub fn correct_codeword(&self, codeword: &mut [u8]) -> Result<usize, ()> {
        let nsym = self.nsym;
        let n = codeword.len();

        if n > 255 || n <= nsym {
            return Err(());
        }

        let mut expected = [0u8; MAX_NSYM];
        self.encode_block(codeword, 1, 0, n - nsym, &mut expected);
        let mut remainder = [0u8; MAX_NSYM];

        for j in 0..nsym {
            remainder[j] = codeword[n - nsym + j] ^ expected[j];
        }

        // `correct` calls the fix only once the whole correction is verified.
        self.correct(n, &remainder[..nsym], |i, e| codeword[i] ^= e)
    }
}

/// Syndromes S_j = Σ_i r_i·α^(j·(nsym−1−i)) of a parity remainder.
fn syndromes(remainder: &[u8]) -> [u8; MAX_NSYM] {
    let nsym = remainder.len();
    let mut synd = [0u8; MAX_NSYM];

    for (i, &r) in remainder.iter().enumerate() {
        if r == 0 {
            continue;
        }

        let log_r = gf::LOG[r as usize];
        let step = (nsym - 1 - i) as u8;
        let mut e = 0u8;

        for s in &mut synd[..nsym] {
            *s ^= gf::EXP[usize::from(add_mod255(log_r, e))];
            e = add_mod255(e, step);
        }
    }

    synd
}

/// Berlekamp-Massey: the error locator Λ (lowest degree first) and its degree `l`.
///
/// `b` is Λ at the last length change and has degree at most `lb`; `m` counts the steps since
/// that change and `last_d` is the discrepancy there.
fn berlekamp_massey(synd: &[u8]) -> ([u8; MAX_NSYM + 1], usize) {
    let nsym = synd.len();
    let mut c = [0u8; MAX_NSYM + 1];
    let mut b = [0u8; MAX_NSYM + 1];
    c[0] = 1;
    b[0] = 1;
    let (mut l, mut lb, mut m, mut last_d) = (0usize, 0usize, 1usize, 1u8);

    for k in 0..nsym {
        let mut d = synd[k];

        for (&ci, &s) in c[1..=l.min(k)].iter().zip(synd[..k].iter().rev()) {
            d ^= gf::mul(ci, s);
        }

        if d == 0 {
            m += 1;
            continue;
        }

        let scale = gf::div(d, last_d);
        let previous = c;

        // c(x) -= scale · x^m · b(x), within nsym + 1 terms; b has at most lb + 1 of them.
        if m <= nsym {
            let terms = (lb + 1).min(nsym + 1 - m);

            for (ci, &bi) in c[m..m + terms].iter_mut().zip(&b[..terms]) {
                *ci ^= gf::mul(scale, bi);
            }
        }

        if 2 * l <= k {
            lb = l;
            l = k + 1 - l;
            b = previous;
            last_d = d;
            m = 1;
        } else {
            m += 1;
        }
    }

    (c, l)
}

/// Chien search: the powers p < n with Λ(α^−p) = 0, which must number exactly deg Λ. Term j of
/// Λ(α^−p) is Λ_j·α^(−p·j), kept as a logarithm that each step in p lowers by j.
fn chien(locator: &[u8], n: usize) -> Option<[u8; MAX_NSYM / 2]> {
    let l = locator.len() - 1;
    let mut logs = [0u8; MAX_NSYM / 2];
    let mut steps = [0u8; MAX_NSYM / 2];
    let mut terms = 0;

    for (j, &lj) in locator.iter().enumerate().skip(1) {
        if lj != 0 {
            logs[terms] = gf::LOG[lj as usize];
            steps[terms] = (255 - j) as u8;
            terms += 1;
        }
    }

    let (logs, steps) = (&mut logs[..terms], &steps[..terms]);
    let mut powers = [0u8; MAX_NSYM / 2];
    let mut found = 0;

    for p in 0..n {
        let mut sum = 1u8;

        for (log, &step) in logs.iter_mut().zip(steps) {
            sum ^= gf::EXP[usize::from(*log)];
            *log = add_mod255(*log, step);
        }

        if sum == 0 {
            powers[found] = p as u8;
            found += 1;

            if found == l {
                return Some(powers);
            }
        }
    }

    None
}

/// Forney: e = X·Ω(X⁻¹) / Λ'(X⁻¹) for each error power, with Ω(x) = S(x)·Λ(x) mod x^nsym; Λ'
/// keeps the odd terms (characteristic 2).
fn forney(synd: &[u8], locator: &[u8], powers: &[u8]) -> Option<[u8; MAX_NSYM / 2]> {
    let nsym = synd.len();
    let mut omega = [0u8; MAX_NSYM];

    for (i, &li) in locator.iter().enumerate() {
        for (o, &s) in omega[i..nsym].iter_mut().zip(synd) {
            *o ^= gf::mul(li, s);
        }
    }

    let mut values = [0u8; MAX_NSYM / 2];

    for (&p, value) in powers.iter().zip(&mut values) {
        let x_inv = if p == 0 { 0 } else { 255 - p };
        let (mut num, mut e) = (0u8, 0u8);

        for &o in &omega[..nsym] {
            num ^= gf::mul_exp(o, e);
            e = add_mod255(e, x_inv);
        }

        let (mut den, mut e) = (0u8, 0u8);
        let twice = add_mod255(x_inv, x_inv);

        for &lj in locator.iter().skip(1).step_by(2) {
            den ^= gf::mul_exp(lj, e);
            e = add_mod255(e, twice);
        }

        if num == 0 || den == 0 {
            return None;
        }

        let log = (u16::from(gf::LOG[num as usize]) + u16::from(p) + 255 - u16::from(gf::LOG[den as usize])) % 255;
        *value = gf::EXP[usize::from(log)];
    }

    Some(values)
}

/// (a + b) mod 255 for a, b < 255, in a byte so the result indexes a table without a bounds check.
#[inline(always)]
fn add_mod255(a: u8, b: u8) -> u8 {
    let s = u16::from(a) + u16::from(b);
    (if s >= 255 { s - 255 } else { s }) as u8
}

/// Position power `p` of a single error, if the syndromes satisfy S_j = S_0·α^(p·j).
fn single_error(synd: &[u8]) -> Option<usize> {
    if synd.contains(&0) {
        return None;
    }

    let ratio = |a: u8, b: u8| (gf::LOG[b as usize] as usize + 255 - gf::LOG[a as usize] as usize) % 255;
    let p = ratio(synd[0], synd[1]);
    synd.windows(2).all(|w| ratio(w[0], w[1]) == p).then_some(p)
}

/// One LFSR step: shift in `byte` and XOR in the feedback row.
#[inline(always)]
fn step<const L: usize>(rows: &[[u32; L]; 256], reg: &mut [u32; L], byte: u8) {
    let row = &rows[(byte ^ (reg[0] >> 24) as u8) as usize];

    for k in 0..L {
        let carry = if k + 1 < L { reg[k + 1] >> 24 } else { 0 };
        reg[k] = ((reg[k] << 8) | carry) ^ row[k];
    }
}

#[inline(always)]
fn words<const L: usize>(rows: &[[u32; L]; 256], bytes: impl Iterator<Item = u8>) -> [u32; L] {
    let mut reg = [0u32; L];

    for byte in bytes {
        step(rows, &mut reg, byte);
    }

    reg
}

#[inline(always)]
fn store<const L: usize>(reg: &[u32; L], parity: &mut [u8]) {
    for (i, out) in parity.iter_mut().enumerate() {
        *out = (reg[i / 4] >> (24 - 8 * (i % 4))) as u8;
    }
}

/// Writes the register of block `b` into interleaved parity.
#[inline(always)]
fn scatter<const L: usize>(reg: &[u32; L], parity: &mut [u8], blocks: usize, b: usize) {
    for (j, out) in parity.iter_mut().skip(b).step_by(blocks).enumerate() {
        *out = (reg[j / 4] >> (24 - 8 * (j % 4))) as u8;
    }
}

/// [`Strategy::Interleaved`].
fn interleaved<const L: usize>(rows: &[[u32; L]; 256], data: &[u8], blocks: usize, parity: &mut [u8]) {
    let mut b = 0;

    while b + 4 <= blocks {
        let mut regs = [[0u32; L]; 4];

        for c in data.chunks_exact(blocks) {
            let lane: &[u8; 4] = c[b..b + 4].try_into().expect("four blocks");

            for (reg, &byte) in regs.iter_mut().zip(lane) {
                step(rows, reg, byte);
            }
        }

        for (x, reg) in regs.iter().enumerate() {
            scatter(reg, parity, blocks, b + x);
        }

        b += 4;
    }

    for b in b..blocks {
        let reg = words(rows, data.chunks_exact(blocks).map(|c| c[b]));
        scatter(&reg, parity, blocks, b);
    }
}

/// [`Strategy::OnePass`].
fn one_pass<const L: usize>(rows: &[[u32; L]; 256], data: &[u8], blocks: usize, parity: &mut [u8]) {
    let mut regs = [[0u32; L]; crate::MAX_BLOCKS];
    let regs = &mut regs[..blocks];

    for c in data.chunks_exact(blocks) {
        for (reg, &byte) in regs.iter_mut().zip(c) {
            step(rows, reg, byte);
        }
    }

    for (b, reg) in regs.iter().enumerate() {
        scatter(reg, parity, blocks, b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Evaluates a polynomial (highest degree first) at `x`.
    fn eval(poly: &[u8], x: u8) -> u8 {
        poly.iter().fold(0, |y, &c| gf::mul(y, x) ^ c)
    }

    fn rng(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    /// Table-free reference encoder: long division of data × x^nsym by the generator.
    fn parity_reference(rs: &Rs, data: &[u8]) -> Vec<u8> {
        let generator = rs.generator();
        let generator = &generator[..rs.nsym() + 1];
        let mut msg = data.to_vec();
        msg.extend(std::iter::repeat_n(0, rs.nsym()));

        for i in 0..data.len() {
            let coef = msg[i];

            if coef != 0 {
                for (j, &g) in generator.iter().enumerate().skip(1) {
                    msg[i + j] ^= gf::mul(g, coef);
                }
            }
        }

        msg[data.len()..].to_vec()
    }

    #[test]
    fn generators_have_their_roots_at_the_first_powers_of_alpha() {
        for nsym in [4, 8, 16, 32] {
            let rs = Rs::new(nsym);
            assert_eq!(rs.generator()[0], 1);

            for i in 0..nsym {
                assert_eq!(eval(&rs.generator()[..nsym + 1], gf::EXP[i]), 0, "nsym {nsym} root {i}");
            }
        }
    }

    #[test]
    fn every_strategy_matches_the_reference_and_codewords_check() {
        let mut seed = 0x1234_5678_9abc_def1;

        for nsym in [4, 8, 16, 32] {
            let rs = Rs::new(nsym);

            for len in [0usize, 1, 7, 100, 255 - nsym] {
                let data: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();
                let want = parity_reference(&rs, &data);
                let mut parity = vec![0u8; nsym];
                rs.encode_block(&data, 1, 0, len, &mut parity);
                assert_eq!(parity, want, "block nsym {nsym} len {len}");

                for strategy in Strategy::ALL {
                    rs.encode_frame_with(strategy, &data, 1, len, &mut parity);
                    assert_eq!(parity, want, "{strategy:?} frame nsym {nsym} len {len}");
                }

                if len > 0 {
                    let mut cw = data.clone();
                    cw.extend(&want);
                    assert_eq!(rs.correct_codeword(&mut cw), Ok(0));
                }
            }
        }
    }

    #[test]
    fn every_strategy_agrees_for_every_block_count() {
        let mut seed = 0x0bad_cafe_1234_5678;

        for nsym in [4, 8, 16, 32] {
            let rs = Rs::new(nsym);

            for blocks in 1..=8 {
                for kb in [1usize, 3, 50, 255 - nsym] {
                    let data: Vec<u8> = (0..blocks * kb).map(|_| rng(&mut seed) as u8).collect();
                    let mut want = vec![0u8; blocks * nsym];

                    for b in 0..blocks {
                        let column: Vec<u8> = (0..kb).map(|i| data[i * blocks + b]).collect();

                        for (j, p) in parity_reference(&rs, &column).into_iter().enumerate() {
                            want[j * blocks + b] = p;
                        }
                    }

                    for strategy in Strategy::ALL {
                        let mut parity = vec![0u8; blocks * nsym];
                        rs.encode_frame_with(strategy, &data, blocks, kb, &mut parity);
                        assert_eq!(parity, want, "{strategy:?} nsym {nsym} blocks {blocks} kb {kb}");
                    }

                    let mut parity = vec![0u8; blocks * nsym];
                    rs.encode_frame(&data, blocks, kb, &mut parity);
                    assert_eq!(parity, want, "default nsym {nsym} blocks {blocks} kb {kb}");
                }
            }
        }
    }

    #[test]
    fn corrects_up_to_half_the_parity_and_refuses_more() {
        let mut seed = 0xdead_beef_cafe_f00d;

        for nsym in [4, 8, 16, 32] {
            let rs = Rs::new(nsym);
            let t = nsym / 2;

            for trial in 0..300 {
                let len = 20 + (rng(&mut seed) as usize % (255 - nsym - 20));
                let data: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();
                let mut parity = vec![0u8; nsym];
                rs.encode_block(&data, 1, 0, len, &mut parity);
                let mut cw = data.clone();
                cw.extend(&parity);
                let good = cw.clone();
                let errors = 1 + trial % t;
                let mut hit = std::collections::BTreeSet::new();

                while hit.len() < errors {
                    hit.insert(rng(&mut seed) as usize % cw.len());
                }

                for &p in &hit {
                    cw[p] ^= 1 + (rng(&mut seed) % 255) as u8;
                }

                assert_eq!(rs.correct_codeword(&mut cw), Ok(errors), "nsym {nsym} trial {trial}");
                assert_eq!(cw, good);
            }
        }
    }

    #[test]
    fn single_error_shortcut_needs_a_full_geometric_sequence() {
        // A zero anywhere, or a ratio that changes, is not a single error.
        assert_eq!(single_error(&[0, 1, 2, 4]), None);
        assert_eq!(single_error(&[1, 0, 2, 4]), None);
        assert_eq!(single_error(&[1, 2, 4, 9]), None);
        assert_eq!(single_error(&[5, 5, 5, 5]), Some(0));
        let (e, p) = (0x37u8, 200);
        let synd: Vec<u8> = (0..8).map(|j| gf::mul(e, gf::EXP[(p * j) % 255])).collect();
        assert_eq!(single_error(&synd), Some(p));
    }

    #[test]
    fn a_single_error_beyond_a_short_block_is_refused() {
        // The parity of a word whose only nonzero byte is at power 100 is the remainder of one
        // error there; a 40-byte block has no such position.
        let rs = Rs::new(8);
        let mut data = vec![0u8; 93];
        data[0] = 0x42;
        let mut remainder = [0u8; 8];
        rs.encode_block(&data, 1, 0, 93, &mut remainder);
        let mut called = false;
        assert_eq!(rs.correct(40, &remainder, |_, _| called = true), Err(()));
        assert!(!called);
        assert_eq!(rs.correct(101, &remainder, |i, e| assert_eq!((i, e), (0, 0x42))), Ok(1));
    }
}
