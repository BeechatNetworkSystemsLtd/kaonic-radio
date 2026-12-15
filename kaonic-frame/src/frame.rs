//! The frame buffer types.

use core::cmp::min;
use core::fmt;

use crate::error::FrameError;

/// A buffer of `R` rows of `S` bytes, used as one contiguous buffer of `S × R` bytes, and the
/// length in use. The bytes live inline: a frame can be copied, and placed on the stack or in a
/// static.
#[derive(Clone, Copy, Debug)]
pub struct FrameSegment<const S: usize, const R: usize> {
    data: [[u8; S]; R],
    len: usize,
}

/// A single frame of up to `S` bytes.
pub type Frame<const S: usize> = FrameSegment<S, 1>;

impl<const S: usize, const R: usize> FrameSegment<S, R> {
    /// Total bytes the buffer holds: `S × R`.
    pub const CAPACITY: usize = S * R;

    /// An empty buffer, all bytes zero.
    pub const fn new() -> Self {
        Self {
            data: [[0u8; S]; R],
            len: 0,
        }
    }

    /// A buffer holding a copy of `slice`, truncated to [`CAPACITY`](Self::CAPACITY) bytes.
    pub fn new_from_slice(slice: &[u8]) -> Self {
        let mut frame = Self::new();
        frame.copy_from_slice(slice);
        frame
    }

    /// Total bytes the buffer holds; see [`CAPACITY`](Self::CAPACITY).
    pub fn capacity(&self) -> usize {
        Self::CAPACITY
    }

    /// Appends `data` and returns the new length.
    ///
    /// # Errors
    /// [`FrameError::OutOfMemory`] if `data` does not fit the remaining capacity; the frame is
    /// then unchanged.
    pub fn push_data(&mut self, data: &[u8]) -> Result<usize, FrameError> {
        self.alloc_buffer(data.len())?.copy_from_slice(data);

        Ok(self.len)
    }

    /// Replaces the contents with `data`, silently truncated to [`CAPACITY`](Self::CAPACITY)
    /// bytes.
    pub fn copy_from_slice(&mut self, data: &[u8]) {
        let len = min(data.len(), Self::CAPACITY);

        self.as_flat_mut()[..len].copy_from_slice(&data[..len]);
        self.len = len
    }

    /// The bytes in use.
    pub fn as_slice(&self) -> &[u8] {
        let end = self.len;
        &self.as_flat()[..end]
    }

    /// The bytes in use, mutably.
    pub fn as_slice_mut(&mut self) -> &mut [u8] {
        let end = self.len;
        &mut self.as_flat_mut()[..end]
    }

    /// Drops the first `count` bytes in use, moving the rest to the front; the frame becomes
    /// empty if `count` is at least its length.
    pub fn move_left(&mut self, count: usize) {
        if count >= self.len {
            self.len = 0;
            return;
        }

        let len = self.len;
        self.as_flat_mut().copy_within(count..len, 0);
        self.len = len - count;
    }

    /// Sets the length to 0, leaving the bytes as they are, and returns the frame for chaining.
    pub fn clear(&mut self) -> &mut Self {
        self.len = 0;
        self
    }

    /// Bytes in use.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Sets the length to `len`, capped at `S` (one row, not the whole capacity). Bytes that
    /// come into use keep their previous contents; they are not zeroed.
    pub fn resize(&mut self, len: usize) {
        self.len = min(len, S);
    }

    /// Shortens the length to `len`; a longer `len` leaves the frame as it is.
    pub fn truncate(&mut self, len: usize) {
        self.len = min(len, self.len);
    }

    /// Extends the length by `len` and returns those bytes to be written. They keep their
    /// previous contents; they are not zeroed.
    ///
    /// # Errors
    /// [`FrameError::OutOfMemory`] if `len` bytes do not fit the remaining capacity; the frame
    /// is then unchanged.
    pub fn alloc_buffer(&mut self, len: usize) -> Result<&mut [u8], FrameError> {
        // Compared against the room left, so a huge `len` cannot overflow the sum.
        if len > Self::CAPACITY - self.len {
            return Err(FrameError::OutOfMemory);
        }

        let start = self.len;
        self.len += len;
        let end = self.len;

        Ok(&mut self.as_flat_mut()[start..end])
    }

    /// Extends the length to the full capacity and returns the added bytes, for example to
    /// receive into. They keep their previous contents.
    pub fn alloc_max_buffer(&mut self) -> &mut [u8] {
        let start = self.len;
        self.len = Self::CAPACITY;

        &mut self.as_flat_mut()[start..]
    }

    #[inline]
    fn as_flat(&self) -> &[u8] {
        self.data.as_flattened()
    }

    #[inline]
    fn as_flat_mut(&mut self) -> &mut [u8] {
        self.data.as_flattened_mut()
    }
}

/// A hex dump of the bytes in use: the length, then 16 bytes per line with their offset and an
/// ASCII column.
impl<const S: usize, const R: usize> fmt::Display for FrameSegment<S, R> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        const BYTES_PER_LINE: usize = 16;

        writeln!(f, "FRAME[{} Bytes]:", self.len)?;

        let data = self.as_flat();
        for (i, chunk) in data[..self.len].chunks(BYTES_PER_LINE).enumerate() {
            // Hex part
            write!(f, "{:08x}  ", i * BYTES_PER_LINE)?;
            for j in 0..BYTES_PER_LINE {
                if j < chunk.len() {
                    write!(f, "{:02x} ", chunk[j])?;
                } else {
                    write!(f, "   ")?; // pad for missing bytes
                }

                // extra space every 8 bytes for readability
                if j == 7 {
                    write!(f, " ")?;
                }
            }

            // ASCII part
            write!(f, " |")?;
            for &b in chunk {
                let c = if (0x20..=0x7e).contains(&b) {
                    b as char
                } else {
                    '.'
                };
                write!(f, "{}", c)?;
            }
            writeln!(f, "|")?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::ToString;

    #[test]
    fn a_new_frame_is_empty_with_the_full_capacity() {
        let frame = Frame::<16>::new();
        assert_eq!(frame.len(), 0);
        assert!(frame.as_slice().is_empty());
        assert_eq!(FrameSegment::<16, 3>::CAPACITY, 48);
        assert_eq!(FrameSegment::<16, 3>::new().capacity(), 48);
    }

    #[test]
    fn push_data_appends_up_to_capacity_and_leaves_the_frame_on_overflow() {
        let mut frame = Frame::<8>::new();
        assert_eq!(frame.push_data(b"abc"), Ok(3));
        assert_eq!(frame.push_data(b"defgh"), Ok(8));
        assert_eq!(frame.as_slice(), b"abcdefgh");
        assert_eq!(frame.push_data(b"x"), Err(FrameError::OutOfMemory));
        assert_eq!(frame.as_slice(), b"abcdefgh");
        assert_eq!(frame.push_data(b""), Ok(8));
    }

    #[test]
    fn alloc_buffer_fits_exactly_and_refuses_more_without_overflow() {
        let mut frame = Frame::<8>::new();
        frame.push_data(b"ab").unwrap();
        assert_eq!(frame.alloc_buffer(6).map(|b| b.len()), Ok(6));
        assert_eq!(frame.len(), 8);
        assert!(frame.alloc_buffer(1).is_err());
        let mut frame = Frame::<8>::new();
        frame.push_data(b"ab").unwrap();
        assert!(frame.alloc_buffer(usize::MAX).is_err());
        assert!(frame.alloc_buffer(usize::MAX - 1).is_err());
        assert_eq!(frame.as_slice(), b"ab");
    }

    #[test]
    fn alloc_max_buffer_takes_the_rest() {
        let mut frame = Frame::<8>::new();
        assert_eq!(frame.alloc_max_buffer().len(), 8);
        assert_eq!(frame.len(), 8);
        assert!(frame.alloc_max_buffer().is_empty());
        frame.clear().push_data(b"abc").unwrap();
        frame.alloc_max_buffer().copy_from_slice(b"defgh");
        assert_eq!(frame.as_slice(), b"abcdefgh");
    }

    #[test]
    fn copy_from_slice_replaces_and_truncates_to_capacity() {
        let mut frame = Frame::<4>::new();
        frame.push_data(b"zz").unwrap();
        frame.copy_from_slice(b"ab");
        assert_eq!(frame.as_slice(), b"ab");
        frame.copy_from_slice(b"abcdef");
        assert_eq!(frame.as_slice(), b"abcd");
        assert_eq!(Frame::<4>::new_from_slice(b"abcdef").as_slice(), b"abcd");
    }

    #[test]
    fn resize_caps_at_one_row_and_keeps_old_bytes() {
        let mut frame = FrameSegment::<4, 2>::new();
        frame.push_data(b"abcdefgh").unwrap();
        frame.resize(2);
        assert_eq!(frame.as_slice(), b"ab");
        frame.resize(3);
        assert_eq!(frame.as_slice(), b"abc");
        frame.resize(100);
        assert_eq!(frame.len(), 4);
    }

    #[test]
    fn truncate_shortens_across_rows_and_never_grows() {
        let mut frame = FrameSegment::<4, 3>::new();
        frame.alloc_max_buffer().copy_from_slice(&[7u8; 12]);
        frame.truncate(9);
        assert_eq!(frame.len(), 9);
        frame.truncate(11);
        assert_eq!(frame.len(), 9);
        frame.truncate(0);
        assert!(frame.as_slice().is_empty());
    }

    #[test]
    fn move_left_drops_the_first_bytes_and_shortens_the_frame() {
        let mut frame = Frame::<8>::new();
        frame.push_data(b"abcdef").unwrap();
        frame.move_left(0);
        assert_eq!(frame.as_slice(), b"abcdef");
        frame.move_left(2);
        assert_eq!(frame.as_slice(), b"cdef");
        frame.move_left(4);
        assert!(frame.as_slice().is_empty());
        frame.push_data(b"xy").unwrap();
        frame.move_left(5);
        assert_eq!(frame.len(), 0);
    }

    #[test]
    fn rows_read_back_as_one_contiguous_buffer() {
        let mut frame = FrameSegment::<3, 3>::new();
        frame.push_data(b"abcd").unwrap();
        frame.push_data(b"efghi").unwrap();
        assert_eq!(frame.as_slice(), b"abcdefghi");
        frame.as_slice_mut()[3] = b'D';
        assert_eq!(frame.as_slice(), b"abcDefghi");
    }

    #[test]
    fn clear_empties_and_chains() {
        let mut frame = Frame::<8>::new();
        frame.push_data(b"abc").unwrap();
        assert_eq!(frame.clear().push_data(b"z"), Ok(1));
        assert_eq!(frame.as_slice(), b"z");
    }

    #[test]
    fn display_dumps_sixteen_bytes_per_line() {
        let dump = |n: usize| {
            let mut frame = Frame::<32>::new();
            frame.push_data(&[b'A'; 32][..n]).unwrap();
            frame.to_string()
        };
        assert_eq!(dump(0), "FRAME[0 Bytes]:\n");
        assert_eq!(dump(16).lines().count(), 2);
        assert_eq!(dump(17).lines().count(), 3);
        assert!(dump(17).contains("|AAAAAAAAAAAAAAAA|"));
    }

    #[test]
    fn zero_sized_frames_are_always_empty() {
        let mut no_bytes = Frame::<0>::new();
        assert_eq!(no_bytes.push_data(b""), Ok(0));
        assert!(no_bytes.push_data(b"a").is_err());
        assert!(no_bytes.alloc_max_buffer().is_empty());
        let mut no_rows = FrameSegment::<8, 0>::new();
        assert!(no_rows.push_data(b"a").is_err());
        no_rows.move_left(1);
        assert!(no_rows.as_slice().is_empty());
    }

    #[test]
    fn errors_compare_and_describe_themselves() {
        assert_eq!(FrameError::OutOfMemory, FrameError::OutOfMemory);
        assert_ne!(FrameError::OutOfMemory, FrameError::InvalidLength);
        assert_eq!(FrameError::OutOfMemory.to_string(), "frame capacity exceeded");
    }
}
