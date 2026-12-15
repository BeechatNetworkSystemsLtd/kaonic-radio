//! GF(2^8) with the primitive polynomial x^8 + x^4 + x^3 + x^2 + 1 (0x11d), generator α = 2.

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

/// α^e for constant evaluation.
pub(crate) const fn pow_alpha_const(e: usize) -> u8 {
    TABLES.0[e % 255]
}

/// [`mul`] for constant evaluation.
pub(crate) const fn mul_const(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 { 0 } else { TABLES.0[TABLES.1[a as usize] as usize + TABLES.1[b as usize] as usize] }
}

/// Logarithm assigned to 0: any sum containing it indexes the zero tail of [`EXP_Z`], so [`mul`]
/// needs no branch.
const LOG_ZERO: u16 = 511;

const fn zero_safe() -> ([u8; 1024], [u16; 256]) {
    let mut exp = [0u8; 1024];
    let mut log = [LOG_ZERO; 256];
    let mut i = 0;

    while i < 510 {
        exp[i] = TABLES.0[i % 255];
        i += 1;
    }

    let mut v = 1;

    while v < 256 {
        log[v] = TABLES.1[v] as u16;
        v += 1;
    }

    (exp, log)
}

const ZERO_SAFE: ([u8; 1024], [u16; 256]) = zero_safe();
/// α^i for i < 510, then zeros.
static EXP_Z: [u8; 1024] = ZERO_SAFE.0;
/// log_α(x), or [`LOG_ZERO`] for 0.
static LOG_Z: [u16; 256] = ZERO_SAFE.1;

/// Product in GF(2^8), without branches.
#[inline]
pub fn mul(a: u8, b: u8) -> u8 {
    EXP_Z[(LOG_Z[a as usize] + LOG_Z[b as usize]) as usize & 1023]
}

/// a · α^e in GF(2^8) for e < 255, without branches.
#[inline]
pub fn mul_exp(a: u8, e: u8) -> u8 {
    EXP_Z[(LOG_Z[a as usize] + u16::from(e)) as usize & 1023]
}

/// Quotient in GF(2^8); `b` must be nonzero.
#[inline]
pub fn div(a: u8, b: u8) -> u8 {
    debug_assert!(b != 0);

    if a == 0 { 0 } else { EXP[(LOG[a as usize] as usize + 255 - LOG[b as usize] as usize) % 255] }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inv(a: u8) -> u8 {
        div(1, a)
    }

    #[test]
    fn field_axioms_hold() {
        for a in 1..=255u8 {
            assert_eq!(mul(a, inv(a)), 1);

            for b in [1u8, 2, 3, 0x53, 0xca, 0xff] {
                assert_eq!(div(mul(a, b), b), a);
                assert_eq!(mul(a, b), mul(b, a));
            }
        }

        assert_eq!(mul(0, 7), 0);
        assert_eq!(mul(7, 0), 0);
        assert_eq!(mul(0, 0), 0);

        for a in 0..=255u8 {
            for b in 0..=255u8 {
                let slow = if a == 0 || b == 0 { 0 } else { EXP[LOG[a as usize] as usize + LOG[b as usize] as usize] };
                assert_eq!(mul(a, b), slow);
            }
        }

        assert_eq!(pow_alpha_const(255), 1);
    }
}
