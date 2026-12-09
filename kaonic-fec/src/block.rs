//! Block FEC across radio frames with the [`crate::grid`] XOR code: packets are grouped into
//! blocks, each packet is sent at once in its own frame, and repair frames follow each block.
//! These packet blocks are unrelated to the Reed-Solomon blocks interleaved inside one frame.
//!
//! ```text
//! packet = kind u8 | block u16 LE | index u8 | n u8 | cols u8 | body
//! kind   = 0xE0 source (body is the packet) | 0xE3 repair (body is a repair symbol)
//! symbol = len u16 LE | packet | zero padding to the block's longest packet
//! ```
//! Sources carry the encoder's block size; repairs carry the block's actual source count, which
//! is smaller after an early flush. Repair indices below `cols` are column repairs, the rest row
//! repairs.
//!
//! All state lives in fixed arrays of [`Frame`]s sized by const generics: frames of `S` bytes,
//! blocks of up to `N` sources, `K` blocks open at the receiver. Nothing is allocated. The
//! decoder delivers each source on arrival and each one it can rebuild as repairs arrive, never
//! twice while its block is still open. A block keeps repairs of one symbol length: those of
//! another length, or too short for a source already received, are dropped. Malformed packets
//! are dropped.
//!
//! # Examples
//!
//! Blocks of 8 packets in rows of 4, with column repairs only: a burst of up to 4 lost frames
//! per block is recovered.
//!
//! ```
//! use kaonic_fec::block::{BlockDecoder, BlockEncoder};
//!
//! let mut encoder = BlockEncoder::<2048, 8>::new(4, false).unwrap();
//! let mut air = Vec::new();
//! for i in 0..8u8 {
//!     encoder.send(&[i; 100], |frame| air.push(frame.as_slice().to_vec()));
//! }
//! assert_eq!(air.len(), 8 + 4);
//!
//! // The first three frames are lost.
//! let mut decoder = Box::new(BlockDecoder::<2048, 8, 2>::new());
//! let mut received = Vec::new();
//! for frame in &air[3..] {
//!     decoder.receive(frame, |packet| received.push(packet.to_vec()));
//! }
//! assert_eq!(received.len(), 8);
//! assert_eq!(decoder.stats().recovered, 3);
//! ```

use kaonic_frame::frame::Frame;

use crate::grid::{Grid, MAX_SOURCES};

const SOURCE: u8 = 0xE0;
/// Packet kind of repairs.
const REPAIR: u8 = 0xE3;
/// Header bytes added to every packet.
pub const HEADER: usize = 6;

fn header(kind: u8, block: u16, index: usize, n: usize, cols: usize) -> [u8; HEADER] {
    let b = block.to_le_bytes();
    [kind, b[0], b[1], index as u8, n as u8, cols as u8]
}

/// Largest packet a frame of `s` bytes carries: a repair holds the header, a length and the
/// packet.
const fn max_packet(s: usize) -> usize {
    s.saturating_sub(HEADER + 2)
}

/// Whether blocks of `n` sources in rows of `cols`, with or without row repairs, fit `n` repair
/// slots and frames of `s` bytes.
fn shape_fits(s: usize, n: usize, cols: usize, rows: bool) -> bool {
    let Some(grid) = Grid::new(n, cols) else { return false };
    n <= MAX_SOURCES && max_packet(s) >= 1 && max_packet(s) <= u16::MAX as usize && (!rows || grid.repairs() <= n)
}

/// Sender: groups packets into blocks of `N` and emits repairs, in frames of `S` bytes.
#[derive(Clone, Debug)]
pub struct BlockEncoder<const S: usize, const N: usize> {
    cols: usize,
    rows: bool,
    block: u16,
    count: usize,
    /// The block's sources as symbols: length, then the packet.
    symbols: [Frame<S>; N],
    wire: Frame<S>,
}

impl<const S: usize, const N: usize> BlockEncoder<S, N> {
    /// Largest packet [`send`](Self::send) takes.
    pub const MAX_PACKET: usize = max_packet(S);

    /// Encoder for rows of `cols`, sending column repairs and, with `rows`, row repairs too;
    /// `None` if the shape does not fit `N` sources, `N` repairs and `S`-byte frames.
    pub fn new(cols: usize, rows: bool) -> Option<Self> {
        shape_fits(S, N, cols, rows).then(|| Self { cols, rows, block: 0, count: 0, symbols: [Frame::new(); N], wire: Frame::new() })
    }

    /// Emits `packet` as a source frame, followed by the block's repairs once the block is
    /// full. Returns false for a packet longer than [`MAX_PACKET`](Self::MAX_PACKET).
    pub fn send(&mut self, packet: &[u8], mut emit: impl FnMut(&Frame<S>)) -> bool {
        if packet.len() > Self::MAX_PACKET {
            return false;
        }

        self.wire.clear();
        self.push(&header(SOURCE, self.block, self.count, N, self.cols), packet);
        emit(&self.wire);
        let symbol = self.symbols[self.count].clear();

        // Both fit: the packet is at most MAX_PACKET bytes.
        let _ = symbol.push_data(&(packet.len() as u16).to_le_bytes());
        let _ = symbol.push_data(packet);
        self.count += 1;

        if self.count == N {
            self.flush(emit);
        }

        true
    }

    fn push(&mut self, head: &[u8], body: &[u8]) {
        let _ = self.wire.push_data(head);
        let _ = self.wire.push_data(body);
    }

    /// Emits repairs for the partial block, if any, and starts a new one. Call when traffic
    /// pauses so the tail of a burst is protected.
    pub fn flush(&mut self, mut emit: impl FnMut(&Frame<S>)) {
        let n = self.count;

        if n == 0 {
            return;
        }

        // A partial block keeps the configured width unless it has fewer sources.
        let cols = self.cols.min(n);
        let grid = Grid::new(n, cols).expect("partial block within the configured shape");
        let len = self.symbols[..n].iter().map(Frame::len).max().unwrap_or(2);

        for symbol in &mut self.symbols[..n] {
            pad(symbol, len);
        }

        let mut sources: [&[u8]; N] = [&[]; N];

        for (source, symbol) in sources.iter_mut().zip(&self.symbols[..n]) {
            *source = symbol.as_slice();
        }

        let count = if self.rows { grid.repairs() } else { cols };

        for j in 0..count {
            self.wire.clear();
            let _ = self.wire.push_data(&header(REPAIR, self.block, j, n, cols));
            let out = self.wire.alloc_buffer(len).expect("a repair fits its frame");
            grid.repair(j, &sources[..n], out).expect("symbols of one length");
            emit(&self.wire);
        }

        self.count = 0;
        self.block = self.block.wrapping_add(1);
    }
}

/// Extends a symbol to `len` bytes with zeros.
fn pad<const S: usize>(symbol: &mut Frame<S>, len: usize) {
    let old = symbol.len();
    symbol.resize(len);

    if len > old {
        symbol.as_slice_mut()[old..].fill(0);
    }
}

/// Decoder counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockStats {
    /// Source packets received.
    pub sources: u64,
    /// Repair packets received and accepted.
    pub repairs: u64,
    /// Lost sources rebuilt from repairs and delivered.
    pub recovered: u64,
    /// Packets that were malformed or inconsistent with their block.
    pub malformed: u64,
}

#[derive(Clone, Debug)]
struct Slot<const S: usize, const N: usize> {
    open: bool,
    id: u16,
    /// Opening order, to reuse the oldest slot.
    age: u32,
    /// Grid from the first repair received.
    grid: Option<Grid>,
    present: u64,
    delivered: u64,
    /// Repairs held, by index; all of `repair_len` bytes.
    repairs_held: u64,
    repair_len: usize,
    done: bool,
    sources: [Frame<S>; N],
    repairs: [Frame<S>; N],
}

impl<const S: usize, const N: usize> Slot<S, N> {
    fn new() -> Self {
        Self { open: false, id: 0, age: 0, grid: None, present: 0, delivered: 0, repairs_held: 0, repair_len: 0, done: false, sources: [Frame::new(); N], repairs: [Frame::new(); N] }
    }

    /// Starts block `id` in this slot. The frames are left as they are: every frame is
    /// rewritten before it is read.
    fn reopen(&mut self, id: u16, age: u32) {
        self.open = true;
        self.id = id;
        self.age = age;
        self.grid = None;
        self.present = 0;
        self.delivered = 0;
        self.repairs_held = 0;
        self.repair_len = 0;
        self.done = false;
    }

    /// Longest source symbol received so far, length prefix included.
    fn longest_symbol(&self) -> usize {
        (0..N).filter(|&i| self.present >> i & 1 == 1).map(|i| self.sources[i].len()).max().unwrap_or(0)
    }
}

/// Receiver for blocks of up to `N` sources in frames of `S` bytes, keeping the `K` most recent
/// blocks open for late repairs. Its state is `2 × K × N` frames, so it is best kept in a box or
/// a static.
#[derive(Clone, Debug)]
pub struct BlockDecoder<const S: usize, const N: usize, const K: usize> {
    blocks: [Slot<S, N>; K],
    tick: u32,
    stats: BlockStats,
}

/// Same as [`BlockDecoder::new`].
impl<const S: usize, const N: usize, const K: usize> Default for BlockDecoder<S, N, K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const S: usize, const N: usize, const K: usize> BlockDecoder<S, N, K> {
    /// Decoder with every block slot closed. It holds `2 × K × N` frames, so it is best built
    /// in place in a box or a static rather than on a small stack.
    pub fn new() -> Self {
        Self { blocks: core::array::from_fn(|_| Slot::new()), tick: 0, stats: BlockStats::default() }
    }

    /// Closes every block and clears the counters, keeping the storage.
    pub fn reset(&mut self) {
        for block in &mut self.blocks {
            block.open = false;
        }

        self.stats = BlockStats::default();
    }

    /// Counters since the decoder was created or last reset.
    #[must_use]
    pub fn stats(&self) -> BlockStats {
        self.stats
    }

    /// Processes one received packet and passes any delivered packets to `deliver`. Returns
    /// false for a malformed packet.
    pub fn receive(&mut self, wire: &[u8], mut deliver: impl FnMut(&[u8])) -> bool {
        let ok = self.take(wire, &mut deliver);

        if !ok {
            self.stats.malformed += 1;
        }

        ok
    }

    fn take(&mut self, wire: &[u8], deliver: &mut impl FnMut(&[u8])) -> bool {
        if wire.len() < HEADER {
            return false;
        }

        let (kind, id, index, n, cols) = (wire[0], u16::from_le_bytes([wire[1], wire[2]]), wire[3] as usize, wire[4] as usize, wire[5] as usize);
        let body = &wire[HEADER..];
        let Some(grid) = Grid::new(n, cols).filter(|g| g.sources() <= N) else { return false };

        match kind {
            SOURCE if index < n && body.len() <= max_packet(S) => {
                let k = self.slot(id);
                let block = &mut self.blocks[k];

                if block.grid.is_some_and(|g| index >= g.sources()) {
                    return false;
                }

                self.stats.sources += 1;
                let bit = 1u64 << index;

                if block.present & bit == 0 {
                    let symbol = block.sources[index].clear();
                    let _ = symbol.push_data(&(body.len() as u16).to_le_bytes());
                    let _ = symbol.push_data(body);
                    block.present |= bit;

                    // Repairs too short for this source cannot be right.
                    if block.repairs_held != 0 && 2 + body.len() > block.repair_len {
                        block.repairs_held = 0;
                    }
                }

                if block.delivered & bit == 0 {
                    block.delivered |= bit;
                    deliver(body);
                }

                let recovered = Self::recover(block, deliver);
                self.stats.recovered += recovered;
            }
            REPAIR if index < grid.repairs() && index < N && body.len() >= 2 && body.len() <= max_packet(S) + 2 => {
                let k = self.slot(id);
                let block = &mut self.blocks[k];

                match block.grid {
                    None => block.grid = Some(grid),
                    Some(shape) if shape != grid => return false,
                    Some(_) => {}
                }

                if block.longest_symbol() > body.len() || block.repairs_held != 0 && block.repair_len != body.len() {
                    return false;
                }

                self.stats.repairs += 1;

                if block.repairs_held >> index & 1 == 0 {
                    block.repairs[index].copy_from_slice(body);
                    block.repairs_held |= 1 << index;
                    block.repair_len = body.len();
                }

                let recovered = Self::recover(block, deliver);
                self.stats.recovered += recovered;
            }
            _ => return false,
        }

        true
    }

    /// The slot holding block `id`, opening one if needed by reusing the oldest.
    fn slot(&mut self, id: u16) -> usize {
        if let Some(k) = self.blocks.iter().position(|b| b.open && b.id == id) {
            return k;
        }

        let k = self.blocks.iter().enumerate().min_by_key(|(_, b)| (b.open, b.age)).map_or(0, |(k, _)| k);
        self.tick = self.tick.wrapping_add(1);
        self.blocks[k].reopen(id, self.tick);
        k
    }

    /// Rebuilds what it can of the block's missing sources and delivers them; returns how many.
    fn recover(block: &mut Slot<S, N>, deliver: &mut impl FnMut(&[u8])) -> u64 {
        let Some(grid) = block.grid else { return 0 };
        let n = grid.sources();

        let all = if n == 64 { u64::MAX } else { (1u64 << n) - 1 };

        if block.done || block.repairs_held == 0 || block.present & all == all {
            block.done |= block.present & all == all;
            return 0;
        }

        let len = block.repair_len;
        let mut present = [false; N];

        for (i, p) in present.iter_mut().enumerate().take(n) {
            *p = block.present >> i & 1 == 1;
        }

        let mut sources: [&mut [u8]; N] = core::array::from_fn(|_| -> &mut [u8] { &mut [] });

        for (source, symbol) in sources.iter_mut().zip(block.sources.iter_mut()).take(n) {
            pad(symbol, len);
            *source = symbol.as_slice_mut();
        }

        let mut repairs: [(usize, &[u8]); N] = [(0, &[]); N];
        let mut held = 0;

        for (j, repair) in block.repairs.iter().enumerate().filter(|&(j, _)| block.repairs_held >> j & 1 == 1) {
            repairs[held] = (j, repair.as_slice());
            held += 1;
        }

        if grid.recover(&mut sources[..n], &mut present[..n], &repairs[..held]).is_err() {
            return 0;
        }

        let mut count = 0;

        for i in 0..n {
            let bit = 1u64 << i;

            if !present[i] || block.present & bit != 0 {
                continue;
            }

            let packet_len = u16::from_le_bytes([sources[i][0], sources[i][1]]) as usize;

            if 2 + packet_len > len {
                continue;
            }

            block.present |= bit;

            if block.delivered & bit == 0 {
                block.delivered |= bit;
                deliver(&sources[i][2..2 + packet_len]);
                count += 1;
            }
        }

        block.done = block.present & all == all;
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frame size used by the tests: a radio frame.
    const S: usize = 2048;

    fn rng(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    fn packets(seed: &mut u64, count: usize) -> Vec<Vec<u8>> {
        (0..count)
            .map(|i| {
                let len = rng(seed) as usize % 1900;
                let mut p: Vec<u8> = (0..len).map(|_| rng(seed) as u8).collect();
                p.splice(0..0, (i as u32).to_le_bytes());
                p
            })
            .collect()
    }

    /// Encodes `input` in blocks of `N` and returns the wire packets, block by block.
    fn encode<const N: usize>(cols: usize, rows: bool, input: &[Vec<u8>]) -> Vec<Vec<Vec<u8>>> {
        let mut encoder = BlockEncoder::<S, N>::new(cols, rows).unwrap();
        let mut wire = Vec::new();

        for p in input {
            assert!(encoder.send(p, |f| wire.push(f.as_slice().to_vec())));
        }

        encoder.flush(|f| wire.push(f.as_slice().to_vec()));
        let mut blocks: Vec<Vec<Vec<u8>>> = Vec::new();

        for w in wire {
            let id = u16::from_le_bytes([w[1], w[2]]) as usize;

            if blocks.len() <= id {
                blocks.resize(id + 1, Vec::new());
            }

            blocks[id].push(w);
        }

        blocks
    }

    /// Decodes `wire` and checks every packet of `input` came out once.
    fn decode_all<const N: usize>(wire: &[Vec<u8>], input: &[Vec<u8>]) -> BlockStats {
        let mut decoder = Box::new(BlockDecoder::<S, N, 4>::new());
        let mut output = Vec::new();

        for p in wire {
            assert!(decoder.receive(p, |d| output.push(d.to_vec())));
        }

        let mut got = output.clone();
        got.sort();
        got.dedup();
        assert_eq!(got.len(), output.len(), "duplicates delivered");
        let mut want = input.to_vec();
        want.sort();
        assert_eq!(got, want);
        decoder.stats()
    }

    /// Drops a burst of up to `cols` sources in every block, then swaps neighbours.
    fn burst_losses<const N: usize>(cols: usize, rows: bool) {
        let mut seed = 42 + N as u64 + cols as u64;
        let input = packets(&mut seed, 400);
        let mut kept = Vec::new();

        for block in encode::<N>(cols, rows, &input) {
            let sources = block.iter().filter(|p| p[0] == SOURCE).count();
            let burst = (rng(&mut seed) as usize % (cols + 1)).min(sources);
            let start = rng(&mut seed) as usize % (sources - burst + 1);
            kept.extend(block.into_iter().enumerate().filter(|(i, _)| !(start..start + burst).contains(i)).map(|(_, p)| p));
        }

        for i in (1..kept.len()).step_by(5) {
            kept.swap(i - 1, i);
        }

        decode_all::<N>(&kept, &input);
    }

    #[test]
    fn bursts_within_each_block_are_all_recovered_without_duplicates() {
        burst_losses::<1>(1, false);
        burst_losses::<4>(4, false);
        burst_losses::<8>(4, false);
        burst_losses::<16>(4, true);
        burst_losses::<12>(3, true);
        burst_losses::<64>(8, true);
    }

    /// With row repairs, any two lost packets of a block, sources or repairs, are recovered.
    #[test]
    fn row_repairs_recover_any_two_losses_per_block() {
        let mut seed = 77;
        let input = packets(&mut seed, 300);
        let mut kept = Vec::new();

        for block in encode::<12>(4, true, &input) {
            let a = rng(&mut seed) as usize % block.len();
            let b = (a + 1 + rng(&mut seed) as usize % (block.len() - 1)) % block.len();
            kept.extend(block.into_iter().enumerate().filter(|&(i, _)| i != a && i != b).map(|(_, p)| p));
        }

        let stats = decode_all::<12>(&kept, &input);
        assert!(stats.recovered > 0);
    }

    #[test]
    fn early_flush_protects_a_partial_block() {
        let input = [b"one".to_vec(), b"two two".to_vec(), b"three".to_vec()];
        let wire: Vec<Vec<u8>> = encode::<8>(4, false, &input).concat();

        // Three sources in one short row: three column repairs.
        assert_eq!(wire.len(), 6);
        let kept: Vec<Vec<u8>> = wire.iter().enumerate().filter(|&(i, _)| i != 0 && i != 2).map(|(_, p)| p.clone()).collect();
        assert_eq!(decode_all::<8>(&kept, &input).recovered, 2);
    }

    /// A repair set too short for a source that arrives later is discarded, and the block's real
    /// repairs then rebuild it.
    #[test]
    fn repairs_too_short_for_a_source_are_replaced() {
        let input = [b"alpha".to_vec(), b"bravo bravo".to_vec(), b"charlie".to_vec()];
        let wire: Vec<Vec<u8>> = encode::<8>(4, false, &input).concat();
        let first_repair = wire.iter().position(|w| w[0] == REPAIR).unwrap();
        let mut short = wire[first_repair].clone();
        short.truncate(HEADER + 3);
        let mut decoder = BlockDecoder::<S, 8, 2>::new();
        let mut out = Vec::new();
        assert!(decoder.receive(&short, |d| out.push(d.to_vec())));

        // Two sources lost; their column repairs must recover them.
        for (i, p) in wire.iter().enumerate() {
            if i != 0 && i != 1 {
                decoder.receive(p, |d| out.push(d.to_vec()));
            }
        }

        out.sort();
        assert_eq!(out, vec![b"alpha".to_vec(), b"bravo bravo".to_vec(), b"charlie".to_vec()]);
    }

    #[test]
    fn garbage_and_mutated_packets_never_panic() {
        let mut seed = 0xfeed;
        let input = packets(&mut seed, 200);
        let wire: Vec<Vec<u8>> = encode::<8>(4, true, &input).concat();
        let mut decoder = Box::new(BlockDecoder::<S, 8, 3>::new());

        for _ in 0..100_000 {
            let mut p = if rng(&mut seed) % 2 == 0 {
                wire[rng(&mut seed) as usize % wire.len()].clone()
            } else {
                (0..rng(&mut seed) as usize % 64).map(|_| rng(&mut seed) as u8).collect()
            };

            for _ in 0..rng(&mut seed) % 4 {
                if !p.is_empty() {
                    let at = rng(&mut seed) as usize % p.len();
                    p[at] = rng(&mut seed) as u8;
                }
            }

            decoder.receive(&p, |_| {});
        }

        assert!(decoder.stats().malformed > 0);
    }

    #[test]
    fn bad_settings_are_refused() {
        assert!(BlockEncoder::<S, 8>::new(0, false).is_none());
        assert!(BlockEncoder::<S, 8>::new(9, false).is_none());

        // One column with rows needs 1 + 8 repairs, more than the 8 slots.
        assert!(BlockEncoder::<S, 8>::new(1, true).is_none());
        assert!(BlockEncoder::<{ HEADER + 2 }, 8>::new(4, false).is_none());
        let mut encoder = BlockEncoder::<S, 2>::new(1, false).unwrap();
        assert!(!encoder.send(&vec![0u8; BlockEncoder::<S, 2>::MAX_PACKET + 1], |_| {}));
        assert!(encoder.send(&vec![0u8; BlockEncoder::<S, 2>::MAX_PACKET], |_| {}));
    }
}
