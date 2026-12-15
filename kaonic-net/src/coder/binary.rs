//! No coding: the header and payload as they are.

use kaonic_frame::frame::Frame;

use super::PacketCoder;
use crate::{
    error::NetworkError,
    packet::{Packet, HEADER_SIZE},
};

#[derive(Copy, Clone, Debug)]
pub struct BinaryPacketCoder<const S: usize> {}

impl<const S: usize> BinaryPacketCoder<S> {
    pub fn new() -> Self {
        Self {}
    }
}

impl<const S: usize> PacketCoder<S> for BinaryPacketCoder<S> {
    const MAX_PAYLOAD_SIZE: usize = S - HEADER_SIZE;

    fn encode(&mut self, input: &Packet<S>, output: &mut Frame<S>) -> Result<(), NetworkError> {
        // Reset output frame
        output.clear();

        // Encode header
        {
            let header_data = input.header().pack();
            output.push_data(&header_data)?;
        }

        // Encode payload
        {
            let payload_data = input.frame().as_slice();
            output.push_data(&payload_data)?;
        }

        Ok(())
    }

    fn decode(&mut self, input: &Frame<S>, output: &mut Packet<S>) -> Result<(), NetworkError> {
        output.reset();

        let input = input.as_slice();

        if input.len() < HEADER_SIZE {
            return Err(NetworkError::CorruptedData);
        }

        // Decode header
        {
            output.header_mut().unpack(&input[..HEADER_SIZE])?;
        }

        output.frame_mut().clear();

        // Decode payload
        {
            output.frame_mut().push_data(&input[HEADER_SIZE..])?;
        }

        // Trim to the payload length; a header claiming more than the frame holds is refused.
        let len = output.header().len() as usize;

        if len > output.frame().len() {
            return Err(NetworkError::CorruptedData);
        }

        output.frame_mut().resize(len);

        Ok(())
    }
}
