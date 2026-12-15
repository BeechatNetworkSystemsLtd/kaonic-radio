//! UDP control protocol between radio clients and the radio server on a Kaonic board.
//!
//! Messages are segmented into datagrams that fit a 1500-byte link, or sent whole to local
//! clients that ask for larger datagrams when they connect. [`radio::RadioClient`] is the
//! typed client; [`server::Server`] answers requests and broadcasts events.

use std::{
    sync::atomic::{AtomicU32, Ordering},
    time::Instant,
};

use kaonic_net::NetworkTime;
use rand::{CryptoRng, RngCore, rngs::OsRng};

/// Generic request/response client over a [`peer::Peer`].
pub mod client;
/// Errors returned by this crate.
pub mod error;
/// Segmentation and reassembly of messages into datagrams.
pub mod network;
/// The UDP socket task shared by clients and servers.
pub mod peer;
/// Radio control messages and their wire encoding.
pub mod protocol;
/// Typed client for the radio server.
pub mod radio;
/// Server that answers requests and broadcasts events to connected clients.
pub mod server;

/// Returns current system time
pub fn system_time() -> NetworkTime {
    use std::time::{SystemTime, UNIX_EPOCH};

    let duration_since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();

    duration_since_epoch.as_millis()
}

/// Milliseconds since `epoch`, plus one (0 means "no time"). Monotonic, unlike the wall clock.
pub(crate) fn millis_since(epoch: Instant) -> NetworkTime {
    epoch.elapsed().as_millis() + 1
}

/// Message and packet ids: a counter spread over the id space from a random start, so ids
/// never repeat within 2^32 and no system call is needed per id.
#[derive(Debug)]
pub struct IdGen {
    seed: u32,
    count: AtomicU32,
}

impl IdGen {
    /// A generator with a random start.
    pub fn new() -> Self {
        Self { seed: OsRng.next_u32(), count: AtomicU32::new(0) }
    }

    /// Returns the next id; it repeats only after 2^32 calls.
    pub fn next_id(&self) -> u32 {
        let count = self.count.fetch_add(1, Ordering::Relaxed);

        // Multiplying by an odd constant is a bijection on u32.
        count.wrapping_mul(0x9E37_79B1).wrapping_add(self.seed)
    }
}

impl Default for IdGen {
    fn default() -> Self {
        Self::new()
    }
}

/// For APIs that take a copyable RNG. Not cryptographic: `CryptoRng` only meets their bound,
/// and they use the value as an id, never as a secret.
impl RngCore for &IdGen {
    fn next_u32(&mut self) -> u32 {
        self.next_id()
    }

    fn next_u64(&mut self) -> u64 {
        (u64::from(self.next_id()) << 32) | u64::from(self.next_id())
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        for chunk in dest.chunks_mut(4) {
            chunk.copy_from_slice(&self.next_id().to_le_bytes()[..chunk.len()]);
        }
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl CryptoRng for &IdGen {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_do_not_repeat_in_a_run() {
        let ids = IdGen::new();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..100_000 {
            assert!(seen.insert(ids.next_id()));
        }
    }

    #[test]
    fn time_since_an_epoch_is_never_zero_and_never_goes_back() {
        let epoch = Instant::now();
        let a = millis_since(epoch);
        let b = millis_since(epoch);
        assert!(a >= 1 && b >= a);
    }
}
