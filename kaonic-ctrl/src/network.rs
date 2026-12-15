use std::time::Instant;

use kaonic_frame::frame::{Frame, FrameSegment};
use kaonic_net::{coder::BinaryPacketCoder, network::Network, packet::AssembledPacket};
use rand::{CryptoRng, RngCore};

use crate::error::ControllerError;

const CONTROLLER_NETWORK_QUEUE_SIZE: usize = 24;

/// Packet coder used for control datagrams of `MTU` bytes.
pub type ControllerCoder<const MTU: usize> = BinaryPacketCoder<MTU>;

/// Splits messages into up to `R` datagrams of `MTU` bytes and reassembles up to `Q` at once.
#[derive(Debug)]
pub struct SegmentNetwork<const MTU: usize, const R: usize, const Q: usize> {
    network: Network<MTU, R, Q, ControllerCoder<MTU>>,
    /// Start of the clock that expires half-received messages.
    epoch: Instant,
}

/// [`SegmentNetwork`] with the default reassembly queue size.
pub type ControllerNetwork<const MTU: usize, const R: usize> =
    SegmentNetwork<MTU, R, CONTROLLER_NETWORK_QUEUE_SIZE>;

impl<const MTU: usize, const R: usize, const Q: usize> SegmentNetwork<MTU, R, Q> {
    /// An empty network with no messages in flight.
    pub fn new() -> Self {
        Self {
            network: Network::new(ControllerCoder::new()),
            epoch: Instant::now(),
        }
    }

    /// Takes one received datagram and returns a message once all its segments have arrived.
    ///
    /// Returns an error while the message is incomplete or if the datagram is invalid.
    pub fn receive<'a>(
        &mut self,
        rx_frame: &Frame<MTU>,
        output_frame: &'a mut FrameSegment<MTU, R>,
    ) -> Result<AssembledPacket<'a, MTU, R>, ControllerError> {
        let current_time = crate::millis_since(self.epoch);

        self.network.receive(current_time, &rx_frame)?;

        let packet = self.network.process(current_time, output_frame)?;

        Ok(packet)
    }

    /// Splits `data` into datagrams written to `output_frames`, with a packet id drawn from `rng`.
    pub fn transmit<'a, RNG: CryptoRng + RngCore + Copy>(
        &mut self,
        data: &[u8],
        rng: RNG,
        output_frames: &'a mut [Frame<MTU>],
    ) -> Result<&'a [Frame<MTU>], ControllerError> {
        let frames = self.network.transmit(data, rng, output_frames)?;

        Ok(frames)
    }
}
