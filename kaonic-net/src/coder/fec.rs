use kaonic_frame::frame::Frame;

use super::PacketCoder;
use crate::{
    error::NetworkError,
    packet::{Packet, HEADER_SIZE},
};

/// Frames coded with `kaonic-fec`: CRC32 and byte-interleaved shortened Reed-Solomon at
/// `LEVEL` (0 CRC only; 1, 2, 3 with 8, 16, 32 parity bytes per block; 4 with 4).
///
/// A clean frame decodes with one CRC check and no Reed-Solomon work. `MAX_PAYLOAD_SIZE` is the
/// largest segment that fits one radio frame (at most 2047 bytes) at this level.
#[derive(Clone, Debug)]
pub struct FecPacketCoder<const S: usize, const LEVEL: usize> {
    data: [u8; S],
    coded: [u8; S],
    stats: FecStats,
}

/// What a [`FecPacketCoder`] has seen on receive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FecStats {
    pub frames: u64,
    /// Frames that needed correction, and the bytes corrected in them.
    pub corrected_frames: u64,
    pub corrected_bytes: u64,
    /// Frames beyond the code's reach (or with a bad layout).
    pub failed: u64,
}

impl<const S: usize, const LEVEL: usize> FecPacketCoder<S, LEVEL> {
    /// A radio frame holds at most 2047 bytes, whatever the buffer size.
    const MAX_FRAME: usize = if S < 2047 { S } else { 2047 };

    pub fn new() -> Self {
        assert!(LEVEL < kaonic_fec::LEVELS, "no such FEC level");
        Self { data: [0u8; S], coded: [0u8; S], stats: FecStats::default() }
    }

    pub fn stats(&self) -> FecStats {
        self.stats
    }
}

/// Same as [`FecPacketCoder::new`].
impl<const S: usize, const LEVEL: usize> Default for FecPacketCoder<S, LEVEL> {
    fn default() -> Self {
        Self::new()
    }
}

/// Frames carry the packet header and payload protected at `LEVEL`. Decoding takes the level
/// from each frame, so it accepts frames of any level; a clean frame is read in place, and only
/// a damaged one is copied and corrected. Decode results are counted in [`FecStats`].
impl<const S: usize, const LEVEL: usize> PacketCoder<S> for FecPacketCoder<S, LEVEL> {
    /// The largest payload whose frame fits `min(S, 2047)` bytes at `LEVEL`.
    const MAX_PAYLOAD_SIZE: usize = kaonic_fec::max_payload(LEVEL, Self::MAX_FRAME) - HEADER_SIZE;

    /// # Errors
    /// [`NetworkError::PayloadTooBig`] if the packet does not fit a frame at `LEVEL`;
    /// [`NetworkError::OutOfMemory`] if `output` cannot hold the frame.
    fn encode(&mut self, input: &Packet<S>, output: &mut Frame<S>) -> Result<(), NetworkError> {
        let header = input.header().pack();
        let payload = input.frame().as_slice();
        let length = HEADER_SIZE + payload.len();

        if length > self.data.len() {
            return Err(NetworkError::PayloadTooBig);
        }

        self.data[..HEADER_SIZE].copy_from_slice(&header);
        self.data[HEADER_SIZE..length].copy_from_slice(payload);

        let coded = kaonic_fec::encode(LEVEL, &self.data[..length], &mut self.coded[..Self::MAX_FRAME])
            .map_err(|_| NetworkError::PayloadTooBig)?;

        output.clear();
        output.push_data(&self.coded[..coded]).map_err(|_| NetworkError::OutOfMemory)?;

        Ok(())
    }

    /// # Errors
    /// [`NetworkError::CorruptedData`] if the frame cannot be corrected, is not an FEC frame, is
    /// longer than `S`, or its packet header is invalid or disagrees with the payload length.
    fn decode(&mut self, input: &Frame<S>, output: &mut Packet<S>) -> Result<(), NetworkError> {
        let frame = input.as_slice();

        self.stats.frames += 1;

        // A clean frame is read in place; only one that needs correction is copied.
        let data = match kaonic_fec::check(frame) {
            Ok(decoded) => &frame[decoded.payload],
            Err(kaonic_fec::Error::Uncorrectable) if frame.len() <= self.coded.len() => {
                let work = &mut self.coded[..frame.len()];

                work.copy_from_slice(frame);

                let Ok(decoded) = kaonic_fec::decode(work) else {
                    self.stats.failed += 1;
                    return Err(NetworkError::CorruptedData);
                };

                self.stats.corrected_frames += 1;
                self.stats.corrected_bytes += decoded.corrected as u64;
                &self.coded[decoded.payload]
            }
            Err(_) => {
                self.stats.failed += 1;
                return Err(NetworkError::CorruptedData);
            }
        };

        // The frame carries exactly the packet: its header, then as many bytes as it claims.
        output.reset();

        let header = data.get(..HEADER_SIZE).map(|header| output.header_mut().unpack(header));

        if !matches!(header, Some(Ok(_))) || output.header().len() as usize != data.len() - HEADER_SIZE {
            self.stats.failed += 1;
            return Err(NetworkError::CorruptedData);
        }

        output.frame_mut().clear();
        output.frame_mut().push_data(&data[HEADER_SIZE..]).map_err(|_| NetworkError::OutOfMemory)?;

        Ok(())
    }
}
