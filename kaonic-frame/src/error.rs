//! Errors of frame operations.

/// Frame errors, also used by the crates that build on frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameError {
    /// The data does not fit the frame's remaining capacity.
    OutOfMemory,
    /// The frame's contents are not valid for the operation.
    CorruptedData,
    /// A length is out of range for the frame.
    InvalidLength,
}

/// A short lowercase description, without trailing punctuation.
impl core::fmt::Display for FrameError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            FrameError::OutOfMemory => "frame capacity exceeded",
            FrameError::CorruptedData => "corrupted frame data",
            FrameError::InvalidLength => "invalid frame length",
        })
    }
}

/// A leaf error: it has no underlying source.
impl core::error::Error for FrameError {}
