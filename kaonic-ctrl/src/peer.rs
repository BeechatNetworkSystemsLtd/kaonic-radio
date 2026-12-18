use core::fmt;
use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    time::{Duration, Instant},
};

use kaonic_frame::frame::{Frame, FrameSegment};
use kaonic_net::{packet::AssembledPacket, request::Responder};
use tokio::{
    net::UdpSocket,
    sync::{mpsc, oneshot},
};
use tokio_util::sync::CancellationToken;

use crate::{
    IdGen,
    error::ControllerError,
    network::{ControllerNetwork, SegmentNetwork},
};

/// Default datagram size: with IPv4/IPv6 and UDP headers it fits a 1500-byte link.
pub const NETWORK_MTU: usize = 1400;
const _: () = assert!(NETWORK_MTU + 40 + 8 <= 1500);

/// Largest datagram a peer reads or a connect grants; fits a whole frame message (~2.1 KB).
/// Only local clients such as the hub should ask for it.
pub const MAX_DATAGRAM: usize = 4096;

/// Whole messages in one datagram, for peers that asked for large datagrams.
type DatagramNetwork = SegmentNetwork<MAX_DATAGRAM, 1, 4>;

const PEER_CHANNEL_CAPACITY: usize = 128;

/// Datagrams read per wakeup before the loop serves its other branches.
const RX_BATCH: usize = 16;

/// A client silent this long gets no more broadcasts. Event subscribers reconnect at least
/// every 30 s, so one lost keepalive is tolerated.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(75);
const CLIENT_CLEANUP_PERIOD: Duration = Duration::from_secs(15);

async fn recv_broadcast<T>(broadcasts: &mut Option<mpsc::Receiver<Box<T>>>) -> Option<Box<T>> {
    match broadcasts {
        Some(broadcasts) => broadcasts.recv().await,
        None => std::future::pending().await,
    }
}

/// Waits for the answer to one request.
pub struct AsyncRequest<T> {
    response: oneshot::Receiver<Box<T>>,
    timeout: core::time::Duration,
}

impl<T> AsyncRequest<T> {
    /// Waits on `response` for at most `timeout`.
    pub fn new(response: oneshot::Receiver<Box<T>>, timeout: core::time::Duration) -> Self {
        Self { response, timeout }
    }

    /// The response, or [`ControllerError::Timeout`] if it does not arrive in time or the
    /// responder is dropped.
    pub async fn response(self) -> Result<Box<T>, ControllerError> {
        match tokio::time::timeout(self.timeout, self.response).await {
            Ok(Ok(message)) => Ok(message),
            Ok(Err(_)) | Err(_) => Err(ControllerError::Timeout),
        }
    }
}

/// Completes an [`AsyncRequest`].
pub struct AsyncResponder<T> {
    response: oneshot::Sender<Box<T>>,
}

impl<T> AsyncResponder<T> {
    /// Completes the request waiting on the other end of `response`.
    pub fn new(response: oneshot::Sender<Box<T>>) -> Self {
        Self { response }
    }
}

impl<T> Responder<Box<T>> for AsyncResponder<T> {
    fn respond(self, _id: kaonic_net::packet::PacketId, response: Box<T>) {
        let _ = self.response.send(response);
    }
}

/// Id that pairs a response with its request; displayed as eight hex digits.
pub struct PeerMessageId(pub u32);

impl fmt::Display for PeerMessageId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "/{:0>8x}/", self.0)
    }
}

/// A message type carried by a [`Peer`].
pub trait PeerMessage: Clone {
    /// The id a response shares with its request.
    fn message_id(&self) -> PeerMessageId;

    /// The datagram size granted by a connect response; `None` for other messages.
    fn granted_mtu(&self) -> Option<u16> {
        None
    }

    /// Whether a connect request asks for events; `None` for other messages. Peers that never
    /// connect get events.
    fn wants_events(&self) -> Option<bool> {
        None
    }

    /// Builds a connect request, or `None` if the message type has none.
    fn connect_request(_id: u32, _options: &crate::client::ConnectOptions) -> Option<Self>
    where
        Self: Sized,
    {
        None
    }
}

/// Converts messages to and from bytes; a message spans up to `R` segments of `MTU` bytes.
pub trait PeerCoder<T: PeerMessage, const MTU: usize, const R: usize> {
    /// Encodes `message` into `frame`.
    fn serialize(
        &mut self,
        message: &T,
        frame: &mut FrameSegment<MTU, R>,
    ) -> Result<(), ControllerError>;

    /// Decodes a message from a reassembled packet.
    fn deserialize<'a>(
        &mut self,
        packet: &AssembledPacket<'a, MTU, R>,
    ) -> Result<T, ControllerError>;
}

/// A message to send.
#[derive(Clone)]
pub struct PeerTx<T: PeerMessage + Clone> {
    /// When the message was created, for latency logs.
    pub time: Instant,
    /// Destination; `None` broadcasts to every peer that wants events.
    pub addr: Option<SocketAddr>,
    /// Message to send.
    pub message: Box<T>,
}

/// A received message.
#[derive(Clone)]
pub struct PeerRx<T: PeerMessage + Clone> {
    /// When the message was received.
    pub time: Instant,
    /// Sender.
    pub addr: SocketAddr,
    /// Decoded message.
    pub message: Box<T>,
}

/// Queues messages for a peer's socket task to send.
pub type PeerSender<T> = mpsc::Sender<PeerTx<T>>;
/// Messages received by a peer's socket task.
pub type PeerReceiver<T> = mpsc::Receiver<PeerRx<T>>;

/// Handles each decoded message in the peer's task and may return a reply to send.
pub trait PeerDispatch<T: PeerMessage> {
    /// Handles `rx` and returns a reply to send, if any.
    fn dispatch(&mut self, rx: PeerRx<T>) -> Option<PeerTx<T>>;
}

/// Forwards received messages to the peer's receiver.
struct ChannelDispatch<T: PeerMessage>(mpsc::Sender<PeerRx<T>>);

impl<T: PeerMessage> PeerDispatch<T> for ChannelDispatch<T> {
    fn dispatch(&mut self, rx: PeerRx<T>) -> Option<PeerTx<T>> {
        // Drop instead of awaiting: blocking here would stall the transmit branch the
        // consumer may be waiting on.
        if let Err(mpsc::error::TrySendError::Full(_)) = self.0.try_send(rx) {
            log::warn!("peer receive queue full, message dropped");
        }
        None
    }
}

/// Segmentation state and frame buffers, boxed so the peer's future stays small.
#[derive(Debug)]
struct PeerBuffers<const MTU: usize, const R: usize> {
    network: ControllerNetwork<MTU, R>,
    frames: [Frame<MTU>; R],
    tx_frame: FrameSegment<MTU, R>,
    rx_frame: FrameSegment<MTU, R>,
    segment: Frame<MTU>,

    datagrams: DatagramNetwork,
    datagram_frames: [Frame<MAX_DATAGRAM>; 1],
    datagram_rx: FrameSegment<MAX_DATAGRAM, 1>,

    recv_frame: Frame<MAX_DATAGRAM>,
}

/// A recently heard peer.
#[derive(Clone, Copy, Debug)]
struct Remote {
    last_seen: Instant,
    mtu: usize,
    events: bool,
}

type Remotes = HashMap<SocketAddr, Remote>;

/// One UDP socket that sends and receives messages of type `T`, run as a single task.
///
/// Messages are split into up to `R` datagrams of `MTU` bytes, or sent whole up to
/// [`MAX_DATAGRAM`] to peers granted that size. `C` encodes and decodes the messages.
#[derive(Debug)]
pub struct Peer<
    T: PeerMessage + std::fmt::Debug,
    const MTU: usize,
    const R: usize,
    C: PeerCoder<T, MTU, R> + std::fmt::Debug,
> {
    socket: UdpSocket,
    coder: C,

    filter_rx_addr: Option<SocketAddr>,
    buffers: Box<PeerBuffers<MTU, R>>,
    packet_ids: IdGen,

    tx_send: PeerSender<T>,
    tx_recv: mpsc::Receiver<PeerTx<T>>,
    rx_send: mpsc::Sender<PeerRx<T>>,
    rx_recv: Option<PeerReceiver<T>>,
}

impl<
    T: PeerMessage + std::fmt::Debug,
    const MTU: usize,
    const R: usize,
    C: PeerCoder<T, MTU, R> + std::fmt::Debug,
> Peer<T, MTU, R, C>
{
    /// Wraps `socket`; with `filter_rx_addr` set, datagrams from other addresses are ignored.
    pub fn new(socket: UdpSocket, coder: C, filter_rx_addr: Option<SocketAddr>) -> Self {
        let (tx_send, tx_recv) = mpsc::channel(PEER_CHANNEL_CAPACITY);
        let (rx_send, rx_recv) = mpsc::channel(PEER_CHANNEL_CAPACITY);

        log::debug!("create new peer (mtu={},pay={})", MTU, MTU * R);

        Self {
            socket,
            coder,
            buffers: Box::new(PeerBuffers {
                network: ControllerNetwork::new(),
                frames: [Frame::new(); R],
                tx_frame: FrameSegment::new(),
                rx_frame: FrameSegment::new(),
                segment: Frame::new(),
                datagrams: DatagramNetwork::new(),
                datagram_frames: [Frame::new()],
                datagram_rx: FrameSegment::new(),
                recv_frame: Frame::new(),
            }),
            packet_ids: IdGen::new(),
            tx_send,
            tx_recv,
            rx_send,
            rx_recv: Some(rx_recv),
            filter_rx_addr,
        }
    }

    /// A sender for messages to transmit.
    pub fn tx_send(&self) -> PeerSender<T> {
        self.tx_send.clone()
    }

    /// The receiver of incoming messages; returns `None` after the first call.
    pub fn rx_recv(&mut self) -> Option<PeerReceiver<T>> {
        self.rx_recv.take()
    }

    /// Serves the socket, forwarding messages to [`Self::rx_recv`].
    pub async fn serve(self, cancel: CancellationToken) -> Result<(), ControllerError> {
        let dispatch = ChannelDispatch(self.rx_send.clone());
        self.serve_with(dispatch, None, cancel).await
    }

    /// Serves the socket, handing messages to `dispatch` and sending `broadcasts` to every
    /// client that wants events.
    pub async fn serve_with<D: PeerDispatch<T>>(
        mut self,
        mut dispatch: D,
        mut broadcasts: Option<mpsc::Receiver<Box<T>>>,
        cancel: CancellationToken,
    ) -> Result<(), ControllerError> {
        let local_addr = self.socket.local_addr()?;

        let mut clients = Remotes::new();
        let mut cleanup_tick = tokio::time::interval(CLIENT_CLEANUP_PERIOD);
        cleanup_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            self.buffers.recv_frame.clear();

            tokio::select! {
                // Receive branch
                result = self.socket.recv_from(self.buffers.recv_frame.alloc_max_buffer()) => {
                    let mut next = result.inspect_err(|e| log::error!("socket error: {e}")).ok();

                    // Drain what is already queued without returning to the runtime.
                    let mut batch = 0;
                    while let Some((len, addr)) = next.take() {
                        if let Some(rx) = self.receive(len, addr, local_addr, &mut clients)
                            && let Some(tx) = dispatch.dispatch(rx)
                        {
                            self.transmit(tx, &mut clients).await;
                        }

                        batch += 1;
                        if batch == RX_BATCH {
                            break;
                        }

                        self.buffers.recv_frame.clear();
                        match self.socket.try_recv_from(self.buffers.recv_frame.alloc_max_buffer()) {
                            Ok(received) => next = Some(received),
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                            Err(e) => log::error!("socket error: {e}"),
                        }
                    }
                }

                // Transmit branch
                Some(tx) = self.tx_recv.recv() => {
                    self.transmit(tx, &mut clients).await;
                },

                Some(message) = recv_broadcast(&mut broadcasts) => {
                    let tx = PeerTx { time: Instant::now(), addr: None, message };
                    self.transmit(tx, &mut clients).await;
                },

                // Periodic client cleanup
                _ = cleanup_tick.tick() => {
                    let before = clients.len();
                    clients.retain(|_, remote| remote.last_seen.elapsed() < CLIENT_TIMEOUT);
                    let removed = before - clients.len();
                    if removed > 0 {
                        log::info!("removed {removed} stale client(s), {} active", clients.len());
                    }
                },

                _ = cancel.cancelled() => {
                    break;
                }
            }
        }

        log::warn!("stop serving peer");

        Ok(())
    }

    /// Processes the datagram in `recv_frame` and returns the message it completes, if any.
    fn receive(
        &mut self,
        len: usize,
        addr: SocketAddr,
        local_addr: SocketAddr,
        clients: &mut Remotes,
    ) -> Option<PeerRx<T>> {
        if addr == local_addr || self.filter_rx_addr.is_some_and(|a| a != addr) {
            return None;
        }

        let buffers = &mut *self.buffers;
        buffers.recv_frame.truncate(len);

        let packet = if len <= MTU {
            buffers.segment.copy_from_slice(buffers.recv_frame.as_slice());
            buffers.network.receive(&buffers.segment, &mut buffers.rx_frame).ok()?
        } else {
            let packet = buffers
                .datagrams
                .receive(&buffers.recv_frame, &mut buffers.datagram_rx)
                .ok()?;
            let id = packet.id();
            if packet.as_slice().len() > buffers.rx_frame.capacity() {
                return None;
            }
            buffers.rx_frame.copy_from_slice(packet.as_slice());
            AssembledPacket::new(id, &buffers.rx_frame)
        };

        let message = self.coder.deserialize(&packet).inspect_err(|_| log::error!("can't decode packet")).ok()?;

        // Only peers that sent a valid message are registered.
        let now = Instant::now();
        let remote = clients.entry(addr).or_insert(Remote { last_seen: now, mtu: MTU, events: true });
        remote.last_seen = now;

        if let Some(events) = message.wants_events() {
            remote.events = events;
        }

        // Client side: the server's grant.
        if let Some(mtu) = message.granted_mtu() {
            remote.mtu = Self::datagram_size(mtu);
        }

        Some(PeerRx { time: now, addr, message: Box::new(message) })
    }

    fn datagram_size(granted: u16) -> usize {
        usize::from(granted).clamp(MTU, MAX_DATAGRAM)
    }

    async fn transmit(&mut self, tx: PeerTx<T>, clients: &mut Remotes) {
        if tx.addr.is_none() && !clients.values().any(|remote| remote.events) {
            return;
        }

        let buffers = &mut *self.buffers;

        if self.coder.serialize(&tx.message, &mut buffers.tx_frame).is_err() {
            log::error!("can't serialize message");
            return;
        }

        let data = buffers.tx_frame.as_slice();

        // Messages too big for one default datagram go whole to peers granted a larger size.
        let whole_len = data.len() + kaonic_net::packet::HEADER_SIZE;
        let whole_to = |mtu: usize| whole_len > MTU && whole_len <= mtu;
        let mtu_of = |addr: &SocketAddr| clients.get(addr).map_or(MTU, |remote| remote.mtu);

        let (want_whole, want_segments) = match tx.addr {
            Some(addr) => {
                let whole = whole_to(mtu_of(&addr));
                (whole, !whole)
            }
            None => (
                clients.values().any(|remote| remote.events && whole_to(remote.mtu)),
                clients.values().any(|remote| remote.events && !whole_to(remote.mtu)),
            ),
        };

        let whole: &[Frame<MAX_DATAGRAM>] = if want_whole {
            let Ok(frames) = buffers.datagrams.transmit(data, &self.packet_ids, &mut buffers.datagram_frames) else {
                log::error!("datagram was not created");
                return;
            };
            frames
        } else {
            &[]
        };

        let segments: &[Frame<MTU>] = if want_segments {
            let Ok(segments) = buffers.network.transmit(data, &self.packet_ids, &mut buffers.frames) else {
                log::error!("segments were not created");
                return;
            };
            segments
        } else {
            &[]
        };

        let broadcast = tx.addr.is_none();
        let listeners = clients.iter().filter(move |(_, remote)| broadcast && remote.events);
        for addr in tx.addr.into_iter().chain(listeners.map(|(addr, _)| *addr)) {
            let sent = if whole_to(mtu_of(&addr)) {
                send_all(&self.socket, whole, &addr).await
            } else {
                send_all(&self.socket, segments, &addr).await
            };
            if sent.is_err() {
                log::error!("socket send error");
            }
        }

        // Server side: use the granted size once the grant is sent.
        if let Some(addr) = tx.addr
            && let Some(mtu) = tx.message.granted_mtu()
            && let Some(remote) = clients.get_mut(&addr)
        {
            remote.mtu = Self::datagram_size(mtu);
        }
    }
}

async fn send_all<const S: usize>(
    socket: &UdpSocket,
    frames: &[Frame<S>],
    addr: &SocketAddr,
) -> io::Result<()> {
    for frame in frames {
        socket.send_to(frame.as_slice(), addr).await?;
    }
    Ok(())
}
