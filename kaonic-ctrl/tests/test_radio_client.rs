use std::time::Duration;

use kaonic_ctrl::{
    IdGen,
    client::{Client, ConnectOptions},
    network::ControllerNetwork,
    peer::{MAX_DATAGRAM, NETWORK_MTU, PeerCoder},
    protocol::{
        ConnectRequest, ConnectResponse, Message, MessageBuilder, MessageCoder, Payload,
        ReceiveModule,
    },
    radio::RadioClient,
    server::{Server, ServerHandler},
};
use kaonic_frame::frame::{Frame, FrameSegment};
use tokio::{net::UdpSocket, sync::mpsc};
use tokio_util::sync::CancellationToken;

const SEGMENTS_COUNT: usize = 5;

/// Answers connects, transmits and pings. Without `connects` it acts as an older server.
struct EchoHandler {
    connects: bool,
}

impl ServerHandler<Message> for EchoHandler {
    fn new_message(&mut self) -> Box<Message> {
        Box::new(Message::new())
    }

    fn handle_message(&mut self, request: &Message, mut response: Box<Message>) -> Option<Box<Message>> {
        response.id = request.id;
        response.payload = match &request.payload {
            Payload::TransmitModuleRequest(_) => Payload::TransmitModuleResponse,
            Payload::Ping => Payload::Pong,
            Payload::ConnectRequest(connect) if self.connects => {
                Payload::ConnectResponse(ConnectResponse::grant(connect, "test-server/1", NETWORK_MTU))
            }
            _ => return None,
        };
        Some(response)
    }
}

async fn listen(port: u16, connects: bool, cancel: &CancellationToken) -> mpsc::Sender<Box<Message>> {
    let (client_send, client_recv) = mpsc::channel(16);

    let _server = Server::listen(
        format!("127.0.0.1:{port}").parse().unwrap(),
        MessageCoder::<NETWORK_MTU, SEGMENTS_COUNT>::new(),
        EchoHandler { connects },
        client_recv,
        cancel.clone(),
    )
    .await
    .expect("server");

    client_send
}

async fn start(port: u16) -> (RadioClient, mpsc::Sender<Box<Message>>, CancellationToken) {
    let cancel = CancellationToken::new();
    let client_send = listen(port, true, &cancel).await;

    let client = Client::connect(
        "127.0.0.1:0".parse().unwrap(),
        format!("127.0.0.1:{port}").parse().unwrap(),
        MessageCoder::<NETWORK_MTU, SEGMENTS_COUNT>::new(),
        cancel.clone(),
    )
    .await
    .expect("client");

    let mut radio = RadioClient::new(client, cancel.clone()).await.expect("radio client");
    radio.set_timeout(Duration::from_millis(500));

    (radio, client_send, cancel)
}

#[tokio::test]
async fn transmits_are_answered() {
    let (mut radio, _events, cancel) = start(19090).await;

    let mut frame = Frame::<2048>::new();
    frame.alloc_buffer(2047).unwrap().fill(0xa5);
    for _ in 0..50 {
        radio.transmit(0, &frame).await.expect("transmit");
    }
    radio.ping().await.expect("ping");

    cancel.cancel();
}

#[tokio::test]
async fn events_reach_subscribers_in_order() {
    let (mut radio, events, cancel) = start(19091).await;
    let mut received = radio.module_receive();

    // The server sends events only to clients it has heard from.
    radio.ping().await.expect("ping");

    for i in 0..20u8 {
        let mut rx = ReceiveModule::new();
        rx.frame.data[0] = i;
        rx.frame.len = 1;
        let message = MessageBuilder::new().with_payload(Payload::ReceiveModule(rx)).build();
        events.send(Box::new(message)).await.unwrap();
    }

    for i in 0..20u8 {
        let rx = tokio::time::timeout(Duration::from_secs(2), received.recv())
            .await
            .expect("event in time")
            .expect("event");
        assert_eq!(rx.frame.as_slice(), &[i]);
    }

    cancel.cancel();
}

#[tokio::test]
async fn unanswered_requests_time_out_and_free_their_slot() {
    let (mut radio, _events, cancel) = start(19092).await;
    radio.set_timeout(Duration::from_millis(50));

    // More than the 16 request slots: each must be freed when it gives up.
    for _ in 0..20 {
        assert!(radio.get_info().await.is_err());
    }
    radio.set_timeout(Duration::from_millis(500));
    radio.ping().await.expect("ping after timeouts");

    cancel.cancel();
}

#[tokio::test]
async fn the_client_learns_the_server_version() {
    let (radio, _events, cancel) = start(19093).await;
    assert_eq!(radio.server_version(), Some("test-server/1"));
    cancel.cancel();
}

#[tokio::test]
async fn a_server_without_the_connect_is_refused() {
    let cancel = CancellationToken::new();
    let _events = listen(19094, false, &cancel).await;

    let options = ConnectOptions { timeout: Duration::from_millis(200), ..ConnectOptions::default() };
    let client = Client::<Message>::connect_with(
        "127.0.0.1:0".parse().unwrap(),
        "127.0.0.1:19094".parse().unwrap(),
        MessageCoder::<NETWORK_MTU, SEGMENTS_COUNT>::new(),
        cancel.clone(),
        options,
    )
    .await;

    assert!(client.is_err());
    cancel.cancel();
}

/// A client built on the wire format only, like the hub's.
struct RawClient {
    socket: UdpSocket,
    network: Box<ControllerNetwork<NETWORK_MTU, SEGMENTS_COUNT>>,
    coder: MessageCoder<NETWORK_MTU, SEGMENTS_COUNT>,
    packet_ids: IdGen,
}

impl RawClient {
    async fn new(port: u16) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        socket.connect(format!("127.0.0.1:{port}")).await.unwrap();
        Self { socket, network: Box::new(ControllerNetwork::new()), coder: MessageCoder::new(), packet_ids: IdGen::new() }
    }

    async fn send(&mut self, payload: Payload) {
        let message = MessageBuilder::new().with_id(7).with_payload(payload).build();
        let mut frame = Box::new(FrameSegment::<NETWORK_MTU, SEGMENTS_COUNT>::new());
        self.coder.serialize(&message, &mut frame).unwrap();
        let mut frames = Box::new([Frame::<NETWORK_MTU>::new(); SEGMENTS_COUNT]);
        for segment in self.network.transmit(frame.as_slice(), &self.packet_ids, &mut frames[..]).unwrap() {
            self.socket.send(segment.as_slice()).await.unwrap();
        }
    }

    /// The next datagram's length.
    async fn datagram(&self) -> usize {
        self.datagram_within(Duration::from_secs(2)).await.expect("datagram in time")
    }

    async fn datagram_within(&self, wait: Duration) -> Option<usize> {
        let mut buffer = vec![0u8; 65536];
        tokio::time::timeout(wait, self.socket.recv(&mut buffer)).await.ok().map(|r| r.unwrap())
    }
}

fn event(len: u16) -> Box<Message> {
    let mut rx = ReceiveModule::new();
    rx.frame.len = len;
    Box::new(MessageBuilder::new().with_payload(Payload::ReceiveModule(rx)).build())
}

#[tokio::test]
async fn each_client_gets_frames_in_the_datagrams_it_takes() {
    let cancel = CancellationToken::new();
    let events = listen(19095, true, &cancel).await;

    // An old client never connects.
    let mut old = RawClient::new(19095).await;
    old.send(Payload::Ping).await;
    assert!(old.datagram().await <= NETWORK_MTU);

    let mut local = RawClient::new(19095).await;
    local
        .send(Payload::ConnectRequest(ConnectRequest { version: "raw/1".into(), mtu: MAX_DATAGRAM as u16, events: true }))
        .await;
    assert!(local.datagram().await <= NETWORK_MTU);

    events.send(event(1500)).await.unwrap();

    // Two default segments for the old client, one datagram for the local one.
    let (first, second) = (old.datagram().await, old.datagram().await);
    assert!(first <= NETWORK_MTU && second <= NETWORK_MTU);
    let whole = local.datagram().await;
    assert!(whole > NETWORK_MTU && whole <= MAX_DATAGRAM);
    assert_eq!(whole + 16, first + second);

    cancel.cancel();
}

#[tokio::test]
async fn a_client_taking_whole_datagrams_still_gets_events() {
    let cancel = CancellationToken::new();
    let events = listen(19096, true, &cancel).await;

    let options = ConnectOptions { mtu: MAX_DATAGRAM as u16, ..ConnectOptions::default() };
    let client = Client::<Message>::connect_with(
        "127.0.0.1:0".parse().unwrap(),
        "127.0.0.1:19096".parse().unwrap(),
        MessageCoder::<NETWORK_MTU, SEGMENTS_COUNT>::new(),
        cancel.clone(),
        options,
    )
    .await
    .expect("client");
    let mut radio = RadioClient::new(client, cancel.clone()).await.unwrap();
    let mut received = radio.module_receive();

    events.send(event(2047)).await.unwrap();
    let rx = tokio::time::timeout(Duration::from_secs(2), received.recv()).await.unwrap().unwrap();
    assert_eq!(rx.frame.as_slice().len(), 2047);

    // Requests too go whole now.
    let mut frame = Frame::<2048>::new();
    frame.alloc_buffer(2047).unwrap();
    radio.transmit(0, &frame).await.expect("transmit");

    cancel.cancel();
}

#[tokio::test]
async fn a_client_without_events_is_answered_but_sent_no_frames() {
    let cancel = CancellationToken::new();
    let events = listen(19097, true, &cancel).await;

    let mut config = RawClient::new(19097).await;
    config
        .send(Payload::ConnectRequest(ConnectRequest { version: "raw/1".into(), mtu: MAX_DATAGRAM as u16, events: false }))
        .await;
    config.datagram().await;

    // A listener proves the frame was sent.
    let mut listener = RawClient::new(19097).await;
    listener.send(Payload::Ping).await;
    listener.datagram().await;

    events.send(event(100)).await.unwrap();
    listener.datagram().await;
    assert_eq!(config.datagram_within(Duration::from_millis(300)).await, None);

    // Its requests are still answered.
    config.send(Payload::Ping).await;
    assert!(config.datagram().await > 0);

    cancel.cancel();
}
