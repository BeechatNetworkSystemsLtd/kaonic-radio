//! Software implementation of CRC-32/ISO-HDLC.
//!
//! This is the standard CRC-32 (reflected polynomial `0xEDB88320`, initial value and final XOR
//! `0xFFFFFFFF`). Results are identical on every target; only throughput varies.
//!
//! Use [`crc32`] for data held in one buffer and [`Crc32Hasher`] for data that arrives in
//! pieces.
//!
//! # Examples
//!
//! ```
//! assert_eq!(kaonic_crc::crc32(b"123456789"), 0xCBF4_3926);
//! ```

#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod software;

/// Computes the CRC-32 of `data`.
///
/// # Examples
///
/// ```
/// assert_eq!(kaonic_crc::crc32(b""), 0);
/// assert_eq!(kaonic_crc::crc32(b"The quick brown fox jumps over the lazy dog"), 0x414F_A339);
/// ```
#[inline]
pub fn crc32(data: &[u8]) -> u32 {
    software::update(0, data)
}

/// Incremental CRC-32 computation.
///
/// Feeding data through [`update`](Self::update) in any number of pieces yields the same value
/// as [`crc32`] over the concatenated data.
///
/// # Examples
///
/// ```
/// let mut hasher = kaonic_crc::Crc32Hasher::new();
/// hasher.update(b"1234");
/// hasher.update(b"56789");
/// assert_eq!(hasher.finalize(), kaonic_crc::crc32(b"123456789"));
/// ```
#[derive(Clone, Debug, Default)]
pub struct Crc32Hasher {
    crc: u32,
}

impl Crc32Hasher {
    /// Creates a hasher with no data consumed. Finalizing it immediately returns 0, the CRC-32
    /// of an empty message.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends `data` to the message. Pieces may be of any length, including zero.
    pub fn update(&mut self, data: &[u8]) {
        self.crc = software::update(self.crc, data);
    }

    /// Returns the CRC-32 of all data appended so far.
    pub fn finalize(self) -> u32 {
        self.crc
    }
}

/// Implementation details exposed for this crate's tests and benchmarks. Not part of the
/// public API and subject to change.
#[doc(hidden)]
pub mod testing {
    pub use crate::software::Width;
}
