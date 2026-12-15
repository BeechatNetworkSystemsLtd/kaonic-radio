use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use kaonic_net::request::{RequestQueue, Responder};
use tokio::{
    net::UdpSocket,
    sync::{broadcast, oneshot},
};
use tokio_util::sync::CancellationToken;

use crate::{
    IdGen,
    error::ControllerError,
    peer::{
        AsyncRequest, AsyncResponder, NETWORK_MTU, Peer, PeerCoder, PeerDispatch, PeerMessage,
        PeerRx, PeerSender, PeerTx,
    },
};

/// Requests waiting for a response, up to 16 at once.
pub type ClientRequestQueue<T> = RequestQueue<16, Box<T>, AsyncResponder<T>>;

const CLIENT_EVENT_CAPACITY: usize = 128;

/// How a client introduces itself to the server.
#[derive(Clone, Debug)]
pub struct ConnectOptions {
    /// Client name and version, e.g. `kaonic-hub/0.4.0`.
    pub version: String,
    /// Largest datagram the client takes. The default fits a 1500-byte link; local clients
    /// can ask for [`crate::peer::MAX_DATAGRAM`] to get each frame in one datagram.
    pub mtu: u16,
    /// Whether the server pushes events (received frames) to this client.
    pub events: bool,
    /// How long to wait for the connect response.
    pub timeout: Duration,
}

impl Default for ConnectOptions {
    fn default() -> Self {
        Self {
            version: concat!("kaonic-ctrl/", env!("CARGO_PKG_VERSION")).to_string(),
            mtu: NETWORK_MTU as u16,
            events: true,
            timeout: Duration::from_secs(2),
        }
    }
}

/// Hands responses to their waiting requests and everything else to subscribers.
struct ResponseDispatch<T: PeerMessage> {
    request_queue: Arc<Mutex<ClientRequestQueue<T>>>,
    rx_send: broadcast::Sender<Box<T>>,
}

impl<T: PeerMessage> PeerDispatch<T> for ResponseDispatch<T> {
    fn dispatch(&mut self, rx: PeerRx<T>) -> Option<PeerTx<T>> {
        let id = rx.message.message_id().0;

        let responder = self
            .request_queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take(id);

        match responder {
            Some(responder) => responder.respond(id, rx.message),
            None => {
                if self.rx_send.receiver_count() > 0 && self.rx_send.send(rx.message).is_err() {
                    log::error!("client receive error");
                }
            }
        }

        None
    }
}

/// A connection to one server: matches responses to requests and passes other messages to
/// subscribers.
pub struct Client<T: PeerMessage> {
    tx_send: PeerSender<T>,
    rx_send: broadcast::Sender<Box<T>>,
    server_addr: SocketAddr,
    cancel: CancellationToken,
    request_queue: Arc<Mutex<ClientRequestQueue<T>>>,
    options: ConnectOptions,
    connect_response: Option<T>,
    /// Message ids, shared with the keepalive task.
    ids: Arc<IdGen>,
    /// Start of the request queue's clock.
    epoch: Instant,
}

impl<T: PeerMessage + Send + std::fmt::Debug + 'static> Client<T> {
    /// Connects with the default [`ConnectOptions`]; see [`Self::connect_with`].
    pub async fn connect<
        const MTU: usize,
        const R: usize,
        C: PeerCoder<T, MTU, R> + Send + std::fmt::Debug + 'static,
    >(
        listen_addr: SocketAddr,
        server_addr: SocketAddr,
        coder: C,
        cancel: CancellationToken,
    ) -> Result<Self, ControllerError> {
        Self::connect_with(listen_addr, server_addr, coder, cancel, ConnectOptions::default()).await
    }

    /// Binds `listen_addr` and sends a connect request to `server_addr`.
    ///
    /// # Errors
    /// [`ControllerError::Timeout`] if the server is down or too old to answer the connect.
    pub async fn connect_with<
        const MTU: usize,
        const R: usize,
        C: PeerCoder<T, MTU, R> + Send + std::fmt::Debug + 'static,
    >(
        listen_addr: SocketAddr,
        server_addr: SocketAddr,
        coder: C,
        cancel: CancellationToken,
        options: ConnectOptions,
    ) -> Result<Self, ControllerError> {
        let request_queue = Arc::new(Mutex::new(RequestQueue::new()));

        log::debug!(
            "client connect to {} and listen {}",
            server_addr,
            listen_addr
        );

        let socket = UdpSocket::bind(listen_addr).await?;

        let peer = Peer::new(socket, coder, Some(server_addr));
        let peer_send = peer.tx_send();

        let (rx_send, _) = broadcast::channel(CLIENT_EVENT_CAPACITY);

        let dispatch = ResponseDispatch {
            request_queue: request_queue.clone(),
            rx_send: rx_send.clone(),
        };
        // A failed connect stops only this client's task.
        let peer_cancel = cancel.child_token();
        tokio::spawn(peer.serve_with(dispatch, None, peer_cancel.clone()));

        let mut client = Self {
            tx_send: peer_send,
            rx_send,
            server_addr,
            cancel,
            request_queue,
            options,
            connect_response: None,
            ids: Arc::new(IdGen::new()),
            epoch: Instant::now(),
        };

        if let Err(e) = client.introduce().await {
            log::error!("server {server_addr} did not accept the connect: {e:?}");
            peer_cancel.cancel();
            return Err(e);
        }

        Ok(client)
    }

    /// Sends the connect request and keeps the server's answer.
    async fn introduce(&mut self) -> Result<(), ControllerError> {
        let Some(request) = T::connect_request(self.ids.next_id(), &self.options)
        else {
            return Ok(());
        };

        let response = self.request(request, self.options.timeout).await?;
        if response.granted_mtu().is_none() {
            return Err(ControllerError::DecodeError);
        }

        self.connect_response = Some(response);
        Ok(())
    }

    /// The options this client connected with.
    pub fn connect_options(&self) -> &ConnectOptions {
        &self.options
    }

    /// The server's connect response.
    pub fn connect_response(&self) -> Option<&T> {
        self.connect_response.as_ref()
    }

    /// Messages from the server that are not answers to this client's requests.
    pub fn receive(&self) -> broadcast::Receiver<Box<T>> {
        self.rx_send.subscribe()
    }

    /// A sender for messages to the socket task, bypassing request matching.
    pub fn tx_sender(&self) -> PeerSender<T> {
        self.tx_send.clone()
    }

    /// The address of the server.
    pub fn server_addr(&self) -> SocketAddr {
        self.server_addr
    }

    async fn send_to_server(&self, message: Box<T>) -> Result<(), ControllerError> {
        let tx = PeerTx { time: Instant::now(), addr: Some(self.server_addr), message };
        self.tx_send.send(tx).await.map_err(|_| {
            log::error!("can't send message");
            ControllerError::SocketError
        })
    }

    /// Sends `message` and waits up to `timeout` for the response with the same message id.
    ///
    /// # Errors
    /// [`ControllerError::Timeout`] if no response arrives in time; `Busy` if too many requests
    /// are pending.
    pub async fn request(
        &mut self,
        message: T,
        timeout: core::time::Duration,
    ) -> Result<T, ControllerError> {
        let id = message.message_id().0;
        let (res_send, res_recv) = oneshot::channel();

        self.queue().request(
            id,
            crate::millis_since(self.epoch),
            timeout,
            AsyncResponder::new(res_send),
        )?;

        let start_time = Instant::now();

        let result = match self.send_to_server(Box::new(message)).await {
            Ok(()) => AsyncRequest::new(res_recv, timeout).response().await,
            Err(e) => Err(e),
        };

        match result {
            Ok(message) => {
                log::trace!("request done in {} usec", start_time.elapsed().as_micros());
                Ok(*message)
            }
            Err(e) => {
                // Free the slot now rather than when it expires.
                self.queue().cancel(id);
                Err(e)
            }
        }
    }

    /// Stops the client's socket task.
    pub fn cancel(&mut self) {
        self.cancel.cancel();
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, ClientRequestQueue<T>> {
        self.request_queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A fresh message id.
    pub fn gen_id(&self) -> u32 {
        self.ids.next_id()
    }

    pub(crate) fn ids(&self) -> Arc<IdGen> {
        self.ids.clone()
    }
}
