use std::{net::SocketAddr, time::Instant};

use tokio::{net::UdpSocket, sync::mpsc};
use tokio_util::sync::CancellationToken;

use crate::{
    error::ControllerError,
    peer::{Peer, PeerCoder, PeerDispatch, PeerMessage, PeerRx, PeerSender, PeerTx},
};

/// Answers client requests; runs in the server's socket task, so it should not block.
pub trait ServerHandler<T> {
    /// Allocates an empty response for the next request.
    fn new_message(&mut self) -> Box<T>;
    /// Fills `response` for `request`; returns `None` to send no reply.
    fn handle_message(&mut self, request: &T, response: Box<T>) -> Option<Box<T>>;
}

/// A control server bound to one UDP socket, serving requests and broadcasting events.
pub struct Server<T: PeerMessage> {
    peer_send: PeerSender<T>,
}

/// Runs the handler in the peer's task, avoiding a task switch per request.
struct HandlerDispatch<H>(H);

impl<T: PeerMessage, H: ServerHandler<T>> PeerDispatch<T> for HandlerDispatch<H> {
    fn dispatch(&mut self, rx: PeerRx<T>) -> Option<PeerTx<T>> {
        let message_id = rx.message.message_id();
        let response = self.0.new_message();
        let response = self.0.handle_message(&rx.message, response)?;

        log::trace!(
            "request {} done in {} usec",
            message_id,
            rx.time.elapsed().as_micros()
        );

        Some(PeerTx {
            time: rx.time,
            addr: Some(rx.addr),
            message: response,
        })
    }
}

impl<T: PeerMessage + Send + std::fmt::Debug + 'static> Server<T> {
    /// Binds `listen_addr` and starts serving in a background task until `cancel` fires.
    ///
    /// Messages from `client_recv` are broadcast to every client that wants events.
    pub async fn listen<
        const MTU: usize,
        const R: usize,
        C: PeerCoder<T, MTU, R> + Send + std::fmt::Debug + 'static,
        H: ServerHandler<T> + Send + 'static,
    >(
        listen_addr: SocketAddr,
        coder: C,
        handler: H,
        client_recv: mpsc::Receiver<Box<T>>,
        cancel: CancellationToken,
    ) -> Result<Self, ControllerError> {
        log::info!("listen server on {}", listen_addr);

        let socket = UdpSocket::bind(listen_addr).await?;
        socket.set_broadcast(true)?;

        let peer = Peer::new(socket, coder, None);
        let peer_send = peer.tx_send();

        tokio::spawn(peer.serve_with(HandlerDispatch(handler), Some(client_recv), cancel));

        Ok(Self { peer_send })
    }

    /// Sends `message` to every client that wants events.
    pub async fn broadcast(&mut self, message: T) {
        let tx = PeerTx { time: Instant::now(), addr: None, message: Box::new(message) };
        if self.peer_send.send(tx).await.is_err() {
            log::error!("server can't send broadcast");
        }
    }
}
