//! Packet coders: how a kaonic-net packet becomes a radio frame and back.

mod binary;
mod fec;
mod ldpc;

pub use binary::BinaryPacketCoder;
pub use fec::{FecPacketCoder, FecStats};
pub use ldpc::{
    LdpcPacketCoder, HEADER_LDPC_CODE, PAYLOAD_LDPC_CODE, PAYLOAD_LDPC_OUTPUT_BUFFER_SIZE,
    PAYLOAD_LDPC_WORKING_BUFFER_SIZE,
};

use kaonic_frame::frame::Frame;

use crate::{error::NetworkError, packet::Packet};

/// Turns a network packet into one radio frame of at most `S` bytes and back.
///
/// The network splits larger messages into packets of at most
/// [`MAX_PAYLOAD_SIZE`](Self::MAX_PAYLOAD_SIZE) bytes, so every packet given to
/// [`encode`](Self::encode) fits one frame.
pub trait PacketCoder<const S: usize> {
    /// Largest packet payload, header excluded, that [`encode`](Self::encode) fits in one frame.
    const MAX_PAYLOAD_SIZE: usize;

    /// Encodes `input`, header and payload, into `output`, replacing its contents.
    ///
    /// # Errors
    /// [`NetworkError::PayloadTooBig`] if the packet does not fit a frame, or another error if
    /// the frame cannot hold the encoding.
    fn encode(&mut self, input: &Packet<S>, output: &mut Frame<S>) -> Result<(), NetworkError>;

    /// Decodes a received frame into `output`, replacing its contents.
    ///
    /// # Errors
    /// [`NetworkError::CorruptedData`] if the frame is damaged beyond repair or is not a frame
    /// of this coder; the packet header's own errors if its header is invalid.
    fn decode(&mut self, input: &Frame<S>, output: &mut Packet<S>) -> Result<(), NetworkError>;
}
