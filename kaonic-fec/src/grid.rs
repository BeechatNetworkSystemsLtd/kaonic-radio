//! Packet erasure coding with XOR parity over a grid: no field arithmetic and no allocation.
//!
//! The `n` source symbols of a block fill a grid row by row, `cols` per row; the last row may be
//! short. Repair `c < cols` is the XOR of column `c`, and repair `cols + r` the XOR of row `r`.
//! Recovery repeatedly rebuilds the one missing member of any row or column whose repair is
//! present ("peeling").
//!
//! Column repairs alone recover any loss pattern with at most one missing source per column,
//! which includes every burst of up to `cols` consecutive sources. With row repairs as well, any
//! two lost symbols (sources or repairs) are recovered, and most larger patterns that do not
//! leave two or more losses in every row and column they touch.
//!
//! # Examples
//!
//! ```
//! use kaonic_fec::grid::Grid;
//!
//! let grid = Grid::new(4, 2).unwrap(); // two rows of two
//! let sources = [[1u8; 8], [2; 8], [3; 8], [4; 8]];
//! let refs: Vec<&[u8]> = sources.iter().map(|s| &s[..]).collect();
//! let mut column0 = [0u8; 8];
//! grid.repair(0, &refs, &mut column0).unwrap(); // sources 0 and 2
//!
//! // Source 2 is lost; column 0's repair rebuilds it.
//! let mut work = sources;
//! work[2] = [0; 8];
//! let mut present = [true, true, false, true];
//! let mut slices: Vec<&mut [u8]> = work.iter_mut().map(|s| &mut s[..]).collect();
//! assert_eq!(grid.recover(&mut slices, &mut present, &[(0, &column0)]), Ok(1));
//! assert_eq!(work, sources);
//! ```

/// Maximum source symbols per block.
pub const MAX_SOURCES: usize = 64;

/// Grid coding errors.
#[derive(Debug, PartialEq, Eq, Clone, Copy, Hash)]
#[non_exhaustive]
pub enum Error {
    /// Block shape, repair index or symbol lengths are invalid.
    Shape,
}

/// A short lowercase description, without trailing punctuation.
impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("invalid grid shape, repair index or symbol length")
    }
}

/// A leaf error: it has no underlying source.
impl core::error::Error for Error {}

/// Shape of a block: source count and columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    n: usize,
    cols: usize,
}

impl Grid {
    /// Grid of `n` sources in rows of `cols`, or `None` unless `1 ≤ cols ≤ n ≤ MAX_SOURCES`.
    #[must_use]
    pub fn new(n: usize, cols: usize) -> Option<Self> {
        ((1..=MAX_SOURCES).contains(&n) && (1..=n).contains(&cols)).then_some(Self { n, cols })
    }

    /// Source symbols in a block.
    #[must_use]
    pub fn sources(&self) -> usize {
        self.n
    }

    /// Sources per row, and the number of column repairs.
    #[must_use]
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// Rows, the last possibly short, and the number of row repairs.
    #[must_use]
    pub fn rows(&self) -> usize {
        self.n.div_ceil(self.cols)
    }

    /// Number of distinct repairs: one per column and one per row.
    #[must_use]
    pub fn repairs(&self) -> usize {
        self.cols + self.rows()
    }

    /// Sources covered by repair `j`, or an empty range for an invalid index.
    fn members(&self, j: usize) -> Members {
        if j < self.cols {
            Members { next: j, end: self.n, step: self.cols }
        } else if j < self.repairs() {
            let row = j - self.cols;
            Members { next: row * self.cols, end: ((row + 1) * self.cols).min(self.n), step: 1 }
        } else {
            Members { next: 0, end: 0, step: 1 }
        }
    }

    /// Computes repair `j` of the `n` sources into `out`.
    ///
    /// # Errors
    /// [`Error::Shape`] if `j` or the source count is out of range, or lengths differ.
    pub fn repair(&self, j: usize, sources: &[&[u8]], out: &mut [u8]) -> Result<(), Error> {
        if j >= self.repairs() || sources.len() != self.n || sources.iter().any(|s| s.len() != out.len()) {
            return Err(Error::Shape);
        }

        out.fill(0);

        for i in self.members(j) {
            xor(out, sources[i]);
        }

        Ok(())
    }

    /// Recovers what it can of the missing sources in place and returns how many it rebuilt.
    /// `sources[i]` holds source `i` when `present[i]` and a buffer of the symbol length
    /// otherwise; rebuilt sources are marked present. `repairs` are `(index, symbol)` pairs.
    ///
    /// # Errors
    /// [`Error::Shape`] for inconsistent counts, indices or lengths.
    pub fn recover(&self, sources: &mut [&mut [u8]], present: &mut [bool], repairs: &[(usize, &[u8])]) -> Result<usize, Error> {
        let len = sources.first().map_or(0, |s| s.len());

        if sources.len() != self.n
            || present.len() != self.n
            || sources.iter().any(|s| s.len() != len)
            || repairs.iter().any(|&(j, s)| j >= self.repairs() || s.len() != len)
        {
            return Err(Error::Shape);
        }

        let mut rebuilt = 0;

        loop {
            let mut progress = false;

            for &(j, repair) in repairs {
                let mut missing = self.members(j).filter(|&i| !present[i]);
                let (Some(lost), None) = (missing.next(), missing.next()) else { continue };

                // The lost source is the repair minus the members that are present, built in its
                // own buffer.
                sources[lost].copy_from_slice(repair);

                for i in self.members(j).filter(|&i| i != lost) {
                    xor_into(sources, lost, i);
                }

                present[lost] = true;
                rebuilt += 1;
                progress = true;
            }

            if !progress || present.iter().all(|&p| p) {
                return Ok(rebuilt);
            }
        }
    }
}

/// Source indices of one row or column.
struct Members {
    next: usize,
    end: usize,
    step: usize,
}

/// Yields the member indices in increasing order.
impl Iterator for Members {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        (self.next < self.end).then(|| {
            let i = self.next;
            self.next += self.step;
            i
        })
    }
}

/// `sources[dst] ^= sources[src]` for two different indices.
fn xor_into(sources: &mut [&mut [u8]], dst: usize, src: usize) {
    if src < dst {
        let (head, tail) = sources.split_at_mut(dst);
        xor(tail[0], head[src]);
    } else {
        let (head, tail) = sources.split_at_mut(src);
        xor(head[dst], tail[0]);
    }
}

/// dst ^= src, eight bytes at a time.
fn xor(dst: &mut [u8], src: &[u8]) {
    let mut d = dst.chunks_exact_mut(8);
    let mut s = src.chunks_exact(8);

    for (a, b) in (&mut d).zip(&mut s) {
        let x = u64::from_ne_bytes(a.try_into().unwrap()) ^ u64::from_ne_bytes(b.try_into().unwrap());
        a.copy_from_slice(&x.to_ne_bytes());
    }

    for (a, b) in d.into_remainder().iter_mut().zip(s.remainder()) {
        *a ^= b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rng(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    fn block(seed: &mut u64, n: usize, len: usize) -> Vec<Vec<u8>> {
        (0..n).map(|_| (0..len).map(|_| rng(seed) as u8).collect()).collect()
    }

    fn all_repairs(grid: &Grid, sources: &[Vec<u8>]) -> Vec<Vec<u8>> {
        let refs: Vec<&[u8]> = sources.iter().map(Vec::as_slice).collect();
        (0..grid.repairs())
            .map(|j| {
                let mut out = vec![0u8; sources[0].len()];
                grid.repair(j, &refs, &mut out).unwrap();
                out
            })
            .collect()
    }

    /// Whether any decoder could rebuild the lost sources from the given repairs: the repair
    /// equations restricted to the lost sources must have full rank over GF(2). Independent of
    /// the peeling decoder.
    fn solvable(grid: &Grid, lost: &[usize], repairs: &[usize]) -> bool {
        let mut rows: Vec<u64> = repairs
            .iter()
            .map(|&j| lost.iter().enumerate().filter(|&(_, &i)| grid.members(j).any(|m| m == i)).fold(0u64, |acc, (k, _)| acc | 1 << k))
            .collect();
        let mut rank = 0;

        for bit in 0..lost.len() {
            let Some(pivot) = (rank..rows.len()).find(|&r| rows[r] >> bit & 1 == 1) else { continue };
            rows.swap(rank, pivot);

            for r in 0..rows.len() {
                if r != rank && rows[r] >> bit & 1 == 1 {
                    rows[r] ^= rows[rank];
                }
            }

            rank += 1;
        }

        rank == lost.len()
    }

    /// Every pattern of lost sources and lost repairs on every small grid: peeling rebuilds the
    /// data exactly when the rank oracle says it is possible, and never rebuilds wrong data.
    #[test]
    fn peeling_recovers_exactly_the_solvable_patterns() {
        let mut seed = 0x1234_5678_9abc_def0;

        for n in 1..=9 {
            for cols in 1..=n {
                let grid = Grid::new(n, cols).unwrap();
                let sources = block(&mut seed, n, 13);
                let repairs = all_repairs(&grid, &sources);
                let symbols = n + grid.repairs();

                for lost_mask in 0u32..1 << symbols {
                    let lost: Vec<usize> = (0..n).filter(|&i| lost_mask >> i & 1 == 1).collect();
                    let kept: Vec<usize> = (0..grid.repairs()).filter(|&j| lost_mask >> (n + j) & 1 == 0).collect();
                    let mut work: Vec<Vec<u8>> = sources.iter().enumerate().map(|(i, s)| if lost.contains(&i) { vec![0xEE; 13] } else { s.clone() }).collect();
                    let mut present: Vec<bool> = (0..n).map(|i| !lost.contains(&i)).collect();
                    let given: Vec<(usize, &[u8])> = kept.iter().map(|&j| (j, repairs[j].as_slice())).collect();
                    let mut refs: Vec<&mut [u8]> = work.iter_mut().map(Vec::as_mut_slice).collect();
                    let rebuilt = grid.recover(&mut refs, &mut present, &given).unwrap();
                    let what = format!("n {n} cols {cols} lost {lost_mask:b}");
                    assert_eq!(present.iter().all(|&p| p), solvable(&grid, &lost, &kept), "{what}");
                    assert!(rebuilt <= lost.len(), "{what}");

                    for i in 0..n {
                        if present[i] {
                            assert_eq!(work[i], sources[i], "{what} source {i}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn column_repairs_recover_any_burst_up_to_the_column_count() {
        let mut seed = 7;

        for n in [8, 16, 30, 64] {
            for cols in [2, 4, 5, 8] {
                let grid = Grid::new(n, cols).unwrap();
                let sources = block(&mut seed, n, 100);
                let repairs = all_repairs(&grid, &sources);
                let given: Vec<(usize, &[u8])> = (0..cols).map(|j| (j, repairs[j].as_slice())).collect();

                for start in 0..n {
                    for burst in 1..=cols.min(n - start) {
                        let mut work = sources.clone();
                        let mut present = vec![true; n];

                        for i in start..start + burst {
                            work[i].fill(0);
                            present[i] = false;
                        }

                        let mut refs: Vec<&mut [u8]> = work.iter_mut().map(Vec::as_mut_slice).collect();
                        assert_eq!(grid.recover(&mut refs, &mut present, &given).unwrap(), burst);
                        assert_eq!(work, sources, "n {n} cols {cols} burst {burst} at {start}");
                    }
                }
            }
        }
    }

    #[test]
    fn rows_and_columns_recover_any_two_lost_symbols() {
        let mut seed = 9;

        for (n, cols) in [(16, 4), (20, 5), (64, 8), (13, 4)] {
            let grid = Grid::new(n, cols).unwrap();
            let sources = block(&mut seed, n, 40);
            let repairs = all_repairs(&grid, &sources);
            let symbols = n + grid.repairs();

            for a in 0..symbols {
                for b in a + 1..symbols {
                    let lost = |k: usize| k == a || k == b;
                    let mut work = sources.clone();
                    let mut present: Vec<bool> = (0..n).map(|i| !lost(i)).collect();

                    for (i, w) in work.iter_mut().enumerate() {
                        if lost(i) {
                            w.fill(0);
                        }
                    }

                    let given: Vec<(usize, &[u8])> = (0..grid.repairs()).filter(|&j| !lost(n + j)).map(|j| (j, repairs[j].as_slice())).collect();
                    let mut refs: Vec<&mut [u8]> = work.iter_mut().map(Vec::as_mut_slice).collect();
                    grid.recover(&mut refs, &mut present, &given).unwrap();
                    assert_eq!(work, sources, "n {n} cols {cols} lost {a} and {b}");
                }
            }
        }
    }

    #[test]
    fn bad_shapes_are_errors() {
        assert!(Grid::new(0, 1).is_none());
        assert!(Grid::new(4, 5).is_none());
        assert!(Grid::new(MAX_SOURCES + 1, 4).is_none());
        let grid = Grid::new(4, 2).unwrap();
        let (a, b) = (vec![0u8; 8], vec![0u8; 7]);
        let mut out = vec![0u8; 8];
        assert_eq!(grid.repair(9, &[&a, &a, &a, &a], &mut out), Err(Error::Shape));
        assert_eq!(grid.repair(0, &[&a, &b, &a, &a], &mut out), Err(Error::Shape));
        let mut work = [vec![0u8; 8], vec![0u8; 8], vec![0u8; 8], vec![0u8; 8]];
        let mut refs: Vec<&mut [u8]> = work.iter_mut().map(Vec::as_mut_slice).collect();
        let mut present = [true, false, true, true];
        assert_eq!(grid.recover(&mut refs, &mut present, &[(9, &a)]), Err(Error::Shape));
        assert_eq!(grid.recover(&mut refs, &mut present, &[(0, &b)]), Err(Error::Shape));
    }
}
