//! Control protocol messages between radio clients and kaonic-commd.
//!
//! Each message is a little-endian header (pattern, version, id, flags) followed by an
//! rmp-serde encoded [`Payload`](crate::protocol::Payload).

use kaonic_frame::frame::FrameSegment;
use radio_common::{Accelerator, Antenna, Modulation, RadioBand, RadioConfig};
use rand::{CryptoRng, RngCore};
use serde::{Deserialize, Serialize};

use crate::{
    client::ConnectOptions,
    error::ControllerError,
    peer::{MAX_DATAGRAM, PeerCoder, PeerMessage, PeerMessageId},
};

/// Magic number that starts every message; others are dropped.
pub const CTRL_PATTERN: u16 = 0xBACE;
/// Largest radio frame a message carries, in bytes.
pub const RADIO_FRAME_SIZE: usize = 2048;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// A radio frame in a fixed-size buffer.
pub struct RadioFrame {
    /// Frame bytes; only the first `len` are valid.
    #[serde(with = "serde_bytes")]
    pub data: [u8; RADIO_FRAME_SIZE],
    /// Frame length in bytes.
    pub len: u16,
}

impl RadioFrame {
    /// Creates an empty frame.
    pub fn new() -> Self {
        Self {
            data: [0u8; RADIO_FRAME_SIZE],
            len: 0,
        }
    }

    /// Copies a frame, truncated to `RADIO_FRAME_SIZE` bytes.
    pub fn new_from_frame<const S: usize, const R: usize>(frame: &FrameSegment<S, R>) -> Self {
        let mut radio_frame = Self::new();
        let len = core::cmp::min(frame.len(), radio_frame.data.len());

        radio_frame.data[..len].copy_from_slice(&frame.as_slice()[..len]);
        radio_frame.len = len as u16;

        radio_frame
    }

    /// The valid frame bytes.
    pub fn as_slice(&self) -> &[u8] {
        let len = core::cmp::min(usize::from(self.len), self.data.len());
        &self.data[..len]
    }

    /// Fails with `DecodeError` if `len` exceeds the buffer.
    pub fn validate(&self) -> Result<(), ControllerError> {
        if usize::from(self.len) > self.data.len() {
            return Err(ControllerError::DecodeError);
        }

        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// A frame to transmit on a radio module.
pub struct TransmitModule {
    /// Radio module index.
    pub module: usize,
    /// Frame to send.
    pub frame: RadioFrame,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// A frame received on a radio module, pushed by the server as an event.
pub struct ReceiveModule {
    /// Radio module index.
    pub module: usize,
    /// Received frame.
    pub frame: RadioFrame,
    /// Received signal strength in dBm.
    pub rssi: i8,
}

impl ReceiveModule {
    /// Creates an empty event for module 0.
    pub fn new() -> Self {
        Self {
            module: 0,
            frame: RadioFrame::new(),
            rssi: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
/// Server and board information.
pub struct GetInfoResponse {
    /// Number of radio modules.
    pub module_count: usize,
    /// Board serial number.
    pub serial: String,
    /// Largest radio frame the server transmits, in bytes.
    pub mtu: usize,
    /// Server version.
    pub version: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// Asks for a module's traffic counters.
pub struct GetStatisticsRequest {
    /// Radio module index.
    pub module: usize,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
/// A module's traffic counters since the server started.
pub struct GetStatisticsResponse {
    /// Radio module index.
    pub module: usize,
    /// Frames received.
    pub rx_packets: u64,
    /// Frames transmitted.
    pub tx_packets: u64,
    /// Bytes received.
    pub rx_bytes: u64,
    /// Bytes transmitted.
    pub tx_bytes: u64,
    /// Failed receives.
    pub rx_errors: u64,
    /// Failed transmits.
    pub tx_errors: u64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// Sets a module's modulation.
pub struct SetModulationRequest {
    /// Radio module index.
    pub module: usize,
    /// Modulation and its parameters.
    pub modulation: Modulation,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// Asks for a module's modulation.
pub struct GetModulationRequest {
    /// Radio module index.
    pub module: usize,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// A module's current modulation.
pub struct GetModulationResponse {
    /// Radio module index.
    pub module: usize,
    /// Modulation and its parameters.
    pub modulation: Modulation,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// Sets a module's radio configuration.
pub struct SetRadioConfigRequest {
    /// Radio module index.
    pub module: usize,
    /// Configuration to apply.
    pub config: RadioConfig,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// Asks for a module's radio configuration.
pub struct GetRadioConfigRequest {
    /// Radio module index.
    pub module: usize,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// A module's current radio configuration.
pub struct GetRadioConfigResponse {
    /// Radio module index.
    pub module: usize,
    /// Current configuration.
    pub config: RadioConfig,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// Sets a module's frame accelerator.
pub struct SetAccelerationRequest {
    /// Radio module index.
    pub module: usize,
    /// Accelerator to use.
    pub acceleration: Accelerator,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// Asks for a module's frame accelerator.
pub struct GetAccelerationRequest {
    /// Radio module index.
    pub module: usize,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// A module's current frame accelerator.
pub struct GetAccelerationResponse {
    /// Radio module index.
    pub module: usize,
    /// Accelerator in use.
    pub acceleration: Accelerator,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// Selects the antenna a module uses on a band.
pub struct SetAntennaRequest {
    /// Radio module index.
    pub module: usize,
    /// Band the antenna is set for.
    pub band: RadioBand,
    /// Antenna to use.
    pub antenna: Antenna,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// Asks which antenna a module uses on a band.
pub struct GetAntennaRequest {
    /// Radio module index.
    pub module: usize,
    /// Band to query.
    pub band: RadioBand,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// The antenna a module uses on a band.
pub struct GetAntennaResponse {
    /// Radio module index.
    pub module: usize,
    /// Band queried.
    pub band: RadioBand,
    /// Antenna in use.
    pub antenna: Antenna,
}

/// One sub-GHz filter of a radio's front end. A filter is known by its index
/// in `GetFiltersResponse::filters`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterInfo {
    /// Display name.
    pub label: String,
    /// Lower passband edge, in kHz.
    pub min_khz: u32,
    /// Upper passband edge, in kHz.
    pub max_khz: u32,
}

/// A frequency range a radio's front end is built for, per band.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BandRangeInfo {
    /// Radio band.
    pub band: RadioBand,
    /// Lowest frequency, in kHz.
    pub min_khz: u32,
    /// Highest frequency, in kHz.
    pub max_khz: u32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// Asks for a module's front-end filters.
pub struct GetFiltersRequest {
    /// Radio module index.
    pub module: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
/// A module's front-end filters and which one is in use.
pub struct GetFiltersResponse {
    /// Radio module index.
    pub module: usize,
    /// Empty when the radio has no filter control.
    pub filters: Vec<FilterInfo>,
    /// An index into `filters`; `None` is auto.
    pub selected: Option<u8>,
    /// The filter in use now; `None` without filters.
    pub active: Option<u8>,
    /// What the front end is built for, for display; empty when not known.
    pub ranges: Vec<BandRangeInfo>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// Selects a module's front-end filter.
pub struct SetFilterRequest {
    /// Radio module index.
    pub module: usize,
    /// An index into the module's filters; `None` is auto. Also re-applies
    /// the filter for the current frequency.
    pub filter: Option<u8>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
/// Asks for a module's transmit power limits.
pub struct GetRadioLimitsRequest {
    /// Radio module index.
    pub module: usize,
}

/// The highest transmit power (PAC.TXPWR, 0–31) the board's amplifier takes on this module,
/// per modulation and rate. commd caps every modulation it sets to these.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetRadioLimitsResponse {
    /// Radio module index.
    pub module: usize,
    /// MR-OFDM, by MCS (`OfdmMcs::COUNT` entries).
    pub ofdm_tx_power: Vec<u8>,
    /// MR-O-QPSK, by rate mode (`QpskRateMode::COUNT` entries).
    pub qpsk_tx_power: Vec<u8>,
    /// MR-FSK, by symbol rate (`FSK_SYMBOL_RATE_COUNT` entries).
    pub fsk_tx_power: Vec<u8>,
}

/// The first message a client sends. A server that does not answer is too old for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectRequest {
    /// Client name and version, e.g. `kaonic-hub/0.4.0`.
    pub version: String,
    /// Largest datagram the client takes, in bytes.
    pub mtu: u16,
    /// Whether the server pushes events (received frames) to this client.
    pub events: bool,
}

impl From<&ConnectOptions> for ConnectRequest {
    fn from(options: &ConnectOptions) -> Self {
        Self {
            version: options.version.clone(),
            mtu: options.mtu,
            events: options.events,
        }
    }
}

/// The server's answer to [`ConnectRequest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectResponse {
    /// Server name and version.
    pub version: String,
    /// Largest datagram the server sends this client, in bytes.
    pub mtu: u16,
}

impl ConnectResponse {
    /// Grants the requested size, clamped to `default_mtu..=MAX_DATAGRAM`.
    pub fn grant(request: &ConnectRequest, version: &str, default_mtu: usize) -> Self {
        let mtu = usize::from(request.mtu).clamp(default_mtu, MAX_DATAGRAM);

        Self {
            version: version.to_string(),
            mtu: mtu as u16,
        }
    }
}

//***********************************************************************************************//

/// Message body. The server answers each request with its response, or `Error` on failure;
/// requests it does not handle are echoed back.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Payload {
    /// Liveness check.
    Ping,
    /// Answer to `Ping`.
    Pong,
    /// Transmits a frame.
    TransmitModuleRequest(TransmitModule),
    /// The frame was transmitted.
    TransmitModuleResponse,
    /// A frame transmitted on a module, reported to event listeners.
    TransmitModuleEvent(TransmitModule),
    /// A received frame, pushed to clients that want events.
    ReceiveModule(ReceiveModule),
    /// Channel scan; not handled by the server.
    ScanRequest,
    /// Sets a module's radio configuration.
    SetRadioConfigRequest(SetRadioConfigRequest),
    /// The configuration was applied.
    SetRadioConfigResponse,
    /// Asks for a module's radio configuration.
    GetRadioConfigRequest(GetRadioConfigRequest),
    /// A module's radio configuration.
    GetRadioConfigResponse(GetRadioConfigResponse),
    /// Sets a module's modulation.
    SetModulationRequest(SetModulationRequest),
    /// The modulation was applied.
    SetModulationResponse,
    /// Asks for a module's modulation.
    GetModulationRequest(GetModulationRequest),
    /// A module's modulation.
    GetModulationResponse(GetModulationResponse),
    /// Asks for server and board information.
    GetInfoRequest,
    /// Server and board information.
    GetInfoResponse(GetInfoResponse),
    /// Asks for a module's traffic counters.
    GetStatisticsRequest(GetStatisticsRequest),
    /// A module's traffic counters.
    GetStatisticsResponse(GetStatisticsResponse),
    /// The request is not supported.
    NotImplemented,
    /// The request failed or named an unknown module.
    Error,
    // New variants appended at the end to keep rmp-serde's index-based variant encoding stable.
    /// Sets a module's frame accelerator.
    SetAccelerationRequest(SetAccelerationRequest),
    /// The accelerator was applied.
    SetAccelerationResponse,
    /// Asks for a module's frame accelerator.
    GetAccelerationRequest(GetAccelerationRequest),
    /// A module's frame accelerator.
    GetAccelerationResponse(GetAccelerationResponse),
    /// Selects a module's antenna for a band.
    SetAntennaRequest(SetAntennaRequest),
    /// The antenna was selected.
    SetAntennaResponse,
    /// Asks for a module's antenna on a band.
    GetAntennaRequest(GetAntennaRequest),
    /// A module's antenna on a band.
    GetAntennaResponse(GetAntennaResponse),
    /// Asks for a module's front-end filters.
    GetFiltersRequest(GetFiltersRequest),
    /// A module's front-end filters.
    GetFiltersResponse(GetFiltersResponse),
    /// Selects a module's front-end filter.
    SetFilterRequest(SetFilterRequest),
    /// The filter was selected.
    SetFilterResponse,
    /// Asks for a module's transmit power limits.
    GetRadioLimitsRequest(GetRadioLimitsRequest),
    /// A module's transmit power limits.
    GetRadioLimitsResponse(GetRadioLimitsResponse),
    /// Connect handshake from a client.
    ConnectRequest(ConnectRequest),
    /// The server's answer to a connect handshake.
    ConnectResponse(ConnectResponse),
}

/// A control message: header fields plus a payload.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    // should be equal to CTRL_PATTERN
    /// Magic number, `CTRL_PATTERN`.
    pub pattern: u16,
    /// Protocol version; echoed in the response.
    pub version: u16,
    /// Message id; a response carries its request's id.
    pub id: u32,
    /// Header flags; echoed in the response.
    pub flags: u32,
    /// Message body.
    pub payload: Payload,
}

impl Message {
    /// Creates a message with a zeroed header and a placeholder payload.
    pub fn new() -> Self {
        Self {
            pattern: CTRL_PATTERN,
            version: 0,
            id: 0,
            flags: 0,
            payload: Payload::ScanRequest,
        }
    }

    fn validate(&self) -> Result<(), ControllerError> {
        self.payload.validate()
    }
}

impl Payload {
    fn validate(&self) -> Result<(), ControllerError> {
        match self {
            Payload::TransmitModuleRequest(tx) => tx.frame.validate(),
            Payload::TransmitModuleEvent(tx) => tx.frame.validate(),
            Payload::ReceiveModule(rx) => rx.frame.validate(),
            _ => Ok(()),
        }
    }
}

impl PeerMessage for Message {
    fn message_id(&self) -> PeerMessageId {
        PeerMessageId(self.id)
    }

    fn granted_mtu(&self) -> Option<u16> {
        match &self.payload {
            Payload::ConnectResponse(response) => Some(response.mtu),
            _ => None,
        }
    }

    fn wants_events(&self) -> Option<bool> {
        match &self.payload {
            Payload::ConnectRequest(request) => Some(request.events),
            _ => None,
        }
    }

    fn connect_request(id: u32, options: &ConnectOptions) -> Option<Self> {
        Some(
            MessageBuilder::new()
                .with_id(id)
                .with_payload(Payload::ConnectRequest(ConnectRequest::from(options)))
                .build(),
        )
    }
}

impl PeerMessage for std::sync::Arc<Message> {
    fn message_id(&self) -> PeerMessageId {
        PeerMessageId(self.id)
    }
}

impl PeerMessage for Box<Message> {
    fn message_id(&self) -> PeerMessageId {
        PeerMessageId(self.id)
    }
}

/// Builds a [`Message`].
#[derive(Debug)]
pub struct MessageBuilder {
    message: Message,
}

impl MessageBuilder {
    /// Starts from a zeroed header and a placeholder payload.
    pub fn new() -> Self {
        Self {
            message: Message {
                pattern: CTRL_PATTERN,
                version: 0,
                flags: 0,
                id: 0,
                payload: Payload::ScanRequest,
            },
        }
    }

    /// Sets the payload.
    pub fn with_payload(mut self, payload: Payload) -> Self {
        self.message.payload = payload;
        self
    }

    /// Sets the message id.
    pub fn with_id(mut self, id: u32) -> Self {
        self.message.id = id;
        self
    }

    /// Sets a random message id.
    pub fn with_rnd_id<RNG: CryptoRng + RngCore + Copy>(mut self, mut rng: RNG) -> Self {
        self.message.id = rng.next_u32();
        self
    }

    /// Returns the message.
    pub fn build(self) -> Message {
        self.message
    }
}

/// Encodes and decodes messages to and from frame segments of `R` frames of `MTU` bytes.
#[derive(Debug)]
pub struct MessageCoder<const MTU: usize, const R: usize> {}

impl<const MTU: usize, const R: usize> MessageCoder<MTU, R> {
    /// Creates a coder.
    pub fn new() -> Self {
        Self {}
    }
}

impl<const MTU: usize, const R: usize> PeerCoder<Message, MTU, R> for MessageCoder<MTU, R> {
    fn serialize(
        &mut self,
        message: &Message,
        frame: &mut FrameSegment<MTU, R>,
    ) -> Result<(), ControllerError> {
        frame.clear();

        frame.push_data(&message.pattern.to_le_bytes()[..])?;
        frame.push_data(&message.version.to_le_bytes()[..])?;
        frame.push_data(&message.id.to_le_bytes()[..])?;
        frame.push_data(&message.flags.to_le_bytes()[..])?;

        let header_len = frame.len();
        let mut free = frame.alloc_max_buffer();
        let room = free.len();

        message
            .payload
            .serialize(&mut rmp_serde::Serializer::new(&mut free))
            .map_err(|_| ControllerError::OutOfMemory)?;

        let written = room - free.len();
        frame.truncate(header_len + written);

        Ok(())
    }

    fn deserialize<'a>(
        &mut self,
        packet: &kaonic_net::packet::AssembledPacket<'a, MTU, R>,
    ) -> Result<Message, ControllerError> {
        let mut message = Message::new();
        let input_data = packet.as_slice();
        let mut offset = 0usize;
        let header_size = core::mem::size_of_val(&message.pattern)
            + core::mem::size_of_val(&message.version)
            + core::mem::size_of_val(&message.id)
            + core::mem::size_of_val(&message.flags);

        if input_data.len() < header_size {
            return Err(ControllerError::DecodeError);
        }

        message.pattern = u16::from_le_bytes([input_data[offset + 0], input_data[offset + 1]]);

        // Check if message has pattern
        if message.pattern != CTRL_PATTERN {
            return Err(ControllerError::DecodeError);
        }

        offset += 2;

        message.version = u16::from_le_bytes([input_data[offset + 0], input_data[offset + 1]]);

        offset += 2;

        message.id = u32::from_le_bytes([
            input_data[offset + 0],
            input_data[offset + 1],
            input_data[offset + 2],
            input_data[offset + 3],
        ]);

        offset += 4;

        message.flags = u32::from_le_bytes([
            input_data[offset + 0],
            input_data[offset + 1],
            input_data[offset + 2],
            input_data[offset + 3],
        ]);

        offset += 4;

        let payload_data = &input_data[offset..];

        message.payload =
            rmp_serde::from_slice(payload_data).map_err(|_| ControllerError::DecodeError)?;
        message.validate()?;

        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(payload: &Payload) -> Vec<u8> {
        let mut out = Vec::new();
        payload
            .serialize(&mut rmp_serde::Serializer::new(&mut out))
            .unwrap();
        out
    }

    /// rmp-serde names a variant by its name and a struct by its fields in
    /// order; clients that do not link this crate (the hub) encode the same.
    #[test]
    fn filter_messages_have_a_fixed_encoding() {
        let get = Payload::GetFiltersRequest(GetFiltersRequest { module: 1 });
        let mut expected = vec![0x81, 0xb1];
        expected.extend_from_slice(b"GetFiltersRequest");
        expected.extend_from_slice(&[0x91, 0x01]);
        assert_eq!(encode(&get), expected);

        let set = Payload::SetFilterRequest(SetFilterRequest { module: 0, filter: None });
        let mut expected = vec![0x81, 0xb0];
        expected.extend_from_slice(b"SetFilterRequest");
        expected.extend_from_slice(&[0x92, 0x00, 0xc0]);
        assert_eq!(encode(&set), expected);

        let set = Payload::SetFilterRequest(SetFilterRequest { module: 1, filter: Some(2) });
        let mut expected = vec![0x81, 0xb0];
        expected.extend_from_slice(b"SetFilterRequest");
        expected.extend_from_slice(&[0x92, 0x01, 0x02]);
        assert_eq!(encode(&set), expected);

        let mut expected = vec![0xb1];
        expected.extend_from_slice(b"SetFilterResponse");
        assert_eq!(encode(&Payload::SetFilterResponse), expected);
    }

    #[test]
    fn radio_limit_messages_have_a_fixed_encoding() {
        let get = Payload::GetRadioLimitsRequest(GetRadioLimitsRequest { module: 1 });
        let mut expected = vec![0x81, 0xb5];
        expected.extend_from_slice(b"GetRadioLimitsRequest");
        expected.extend_from_slice(&[0x91, 0x01]);
        assert_eq!(encode(&get), expected);

        let response = Payload::GetRadioLimitsResponse(GetRadioLimitsResponse {
            module: 0,
            ofdm_tx_power: vec![25, 25, 25, 25, 23, 21, 19],
            qpsk_tx_power: vec![20; 5],
            fsk_tx_power: vec![20; 6],
        });
        let mut expected = vec![0x81, 0xb6];
        expected.extend_from_slice(b"GetRadioLimitsResponse");
        expected.extend_from_slice(&[0x94, 0x00, 0x97, 25, 25, 25, 25, 23, 21, 19]);
        expected.extend_from_slice(&[0x95, 20, 20, 20, 20, 20, 0x96, 20, 20, 20, 20, 20, 20]);
        assert_eq!(encode(&response), expected);
    }

    #[test]
    fn connect_messages_have_a_fixed_encoding() {
        let request = Payload::ConnectRequest(ConnectRequest {
            version: "hub/1".into(),
            mtu: 4096,
            events: false,
        });
        let mut expected = vec![0x81, 0xae];
        expected.extend_from_slice(b"ConnectRequest");
        expected.extend_from_slice(&[0x93, 0xa5]);
        expected.extend_from_slice(b"hub/1");
        expected.extend_from_slice(&[0xcd, 0x10, 0x00, 0xc2]);
        assert_eq!(encode(&request), expected);

        let response = Payload::ConnectResponse(ConnectResponse {
            version: "0.3".into(),
            mtu: 1400,
        });
        let mut expected = vec![0x81, 0xaf];
        expected.extend_from_slice(b"ConnectResponse");
        expected.extend_from_slice(&[0x92, 0xa3]);
        expected.extend_from_slice(b"0.3");
        expected.extend_from_slice(&[0xcd, 0x05, 0x78]);
        assert_eq!(encode(&response), expected);
    }

    #[test]
    fn a_grant_stays_between_the_default_and_the_largest_datagram() {
        let ask = |mtu| ConnectRequest { version: String::new(), mtu, events: true };
        assert_eq!(ConnectResponse::grant(&ask(576), "v", 1400).mtu, 1400);
        assert_eq!(ConnectResponse::grant(&ask(1500), "v", 1400).mtu, 1500);
        assert_eq!(ConnectResponse::grant(&ask(60000), "v", 1400).mtu as usize, MAX_DATAGRAM);
    }

    #[test]
    fn the_coder_writes_the_header_then_the_payload_encoding() {
        use kaonic_net::{coder::BinaryPacketCoder, network::Network};

        let mut rx = ReceiveModule::new();
        rx.module = 1;
        rx.rssi = -70;
        rx.frame.data[..3].copy_from_slice(&[1, 2, 3]);
        rx.frame.len = 3;
        let message = MessageBuilder::new()
            .with_id(0x0102_0304)
            .with_payload(Payload::ReceiveModule(rx))
            .build();

        let mut frame = FrameSegment::<1400, 5>::new();
        let mut coder = MessageCoder::<1400, 5>::new();
        coder.serialize(&message, &mut frame).unwrap();

        let mut expected = vec![0xce, 0xba, 0, 0, 4, 3, 2, 1, 0, 0, 0, 0];
        expected.extend_from_slice(&encode(&message.payload));
        assert_eq!(frame.as_slice(), &expected[..]);

        // And back through segmentation.
        let mut network = Network::<1400, 5, 4, _>::new(BinaryPacketCoder::new());
        let mut segments = [kaonic_frame::frame::Frame::<1400>::new(); 5];
        let sent = network.transmit(frame.as_slice(), &crate::IdGen::new(), &mut segments).unwrap().to_vec();
        assert_eq!(sent.len(), 2);
        let mut assembled = FrameSegment::<1400, 5>::new();
        for segment in &sent {
            network.receive(1, segment).unwrap();
        }
        let packet = network.process(1, &mut assembled).unwrap();
        let decoded = coder.deserialize(&packet).unwrap();
        assert_eq!(decoded.id, message.id);
        match decoded.payload {
            Payload::ReceiveModule(r) => {
                assert_eq!((r.module, r.rssi, r.frame.as_slice()), (1, -70, &[1u8, 2, 3][..]))
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_payload_larger_than_the_frame_is_refused() {
        let message = MessageBuilder::new()
            .with_payload(Payload::ReceiveModule(ReceiveModule::new()))
            .build();
        let mut frame = FrameSegment::<1400, 1>::new();
        assert!(MessageCoder::<1400, 1>::new().serialize(&message, &mut frame).is_err());
    }

    #[test]
    fn filter_response_round_trips() {
        let response = GetFiltersResponse {
            module: 1,
            filters: vec![FilterInfo {
                label: "Wide".into(),
                min_khz: 730_000,
                max_khz: 960_000,
            }],
            selected: None,
            active: Some(0),
            ranges: vec![BandRangeInfo {
                band: RadioBand::Band09,
                min_khz: 863_000,
                max_khz: 928_000,
            }],
        };
        let bytes = encode(&Payload::GetFiltersResponse(response.clone()));

        match rmp_serde::from_slice(&bytes).unwrap() {
            Payload::GetFiltersResponse(decoded) => assert_eq!(decoded, response),
            other => panic!("{other:?}"),
        }

        // What a client without this crate reads (the hub's commd client).
        let mut expected = vec![0x81, 0xb2];
        expected.extend_from_slice(b"GetFiltersResponse");
        expected.extend_from_slice(&[0x95, 0x01, 0x91, 0x93, 0xa4]);
        expected.extend_from_slice(b"Wide");
        expected.extend_from_slice(&[0xce, 0x00, 0x0b, 0x23, 0x90]);
        expected.extend_from_slice(&[0xce, 0x00, 0x0e, 0xa6, 0x00]);
        expected.extend_from_slice(&[0xc0, 0x00]);
        expected.extend_from_slice(&[0x91, 0x93, 0xa6]);
        expected.extend_from_slice(b"Band09");
        expected.extend_from_slice(&[0xce, 0x00, 0x0d, 0x2b, 0x18]);
        expected.extend_from_slice(&[0xce, 0x00, 0x0e, 0x29, 0x00]);
        assert_eq!(bytes, expected);
    }
}
