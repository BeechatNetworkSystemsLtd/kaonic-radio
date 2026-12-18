use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use kaonic_frame::frame::Frame;
use radio_common::{Accelerator, Antenna, Modulation, RadioBand, RadioConfig};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::{
    IdGen,
    client::{Client, ConnectOptions},
    error::ControllerError,
    peer::{PeerSender, PeerTx},
    protocol::{
        ConnectRequest, Message, MessageBuilder, Payload, RADIO_FRAME_SIZE, RadioFrame,
        ReceiveModule, TransmitModule,
    },
};

pub use crate::protocol::GetInfoResponse;

/// Default timeout for all request/response operations.
pub const DEFAULT_TIMEOUT: core::time::Duration = core::time::Duration::from_secs(6);
const KEEPALIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
fn millis_since(epoch: Instant) -> u64 {
    u64::try_from(crate::millis_since(epoch)).unwrap_or(u64::MAX)
}

const MODULE_EVENT_CHANNEL_CAPACITY: usize = 300;

/// High-level client for interacting with a remote radio device over the kaonic-ctrl protocol.
///
/// Wraps a [`Client`] and provides typed async methods for transmitting frames,
/// querying/configuring radio modules, and receiving incoming frames via a broadcast channel.
pub struct RadioClient {
    module_rx_send: broadcast::Sender<Box<ReceiveModule>>,
    module_tx_send: broadcast::Sender<Box<TransmitModule>>,
    /// Time of the last request, in ms since `epoch`.
    last_activity: Arc<AtomicU64>,
    epoch: Instant,
    cancel: CancellationToken,
    client: Client<Message>,
    timeout: core::time::Duration,
}

impl RadioClient {
    /// Creates a new `RadioClient` from an established [`Client`] connection.
    ///
    /// Spawns a background task that forwards incoming [`ReceiveModule`] payloads
    /// to subscribers via a broadcast channel. The task is cancelled when `cancel` is triggered.
    pub async fn new(
        client: Client<Message>,
        cancel: CancellationToken,
    ) -> Result<Self, ControllerError> {
        Self::new_with_keepalive_timeout(client, cancel, KEEPALIVE_IDLE_TIMEOUT).await
    }

    async fn new_with_keepalive_timeout(
        client: Client<Message>,
        cancel: CancellationToken,
        keepalive_timeout: Duration,
    ) -> Result<Self, ControllerError> {
        let rx_recv = client.receive();
        let keepalive_send = client.tx_sender();
        let server_addr = client.server_addr();
        let connect = client.connect_options().clone();
        let ids = client.ids();
        let epoch = Instant::now();

        let (module_rx_send, _) = broadcast::channel(MODULE_EVENT_CHANNEL_CAPACITY);
        let (module_tx_send, _) = broadcast::channel(MODULE_EVENT_CHANNEL_CAPACITY);
        let last_activity = Arc::new(AtomicU64::new(millis_since(epoch)));

        tokio::spawn(Self::listen_events(
            rx_recv,
            module_rx_send.clone(),
            module_tx_send.clone(),
            cancel.clone(),
        ));

        tokio::spawn(Self::keepalive_task(
            keepalive_send,
            server_addr,
            connect,
            ids,
            epoch,
            last_activity.clone(),
            cancel.clone(),
            keepalive_timeout,
        ));

        Ok(Self {
            module_rx_send,
            module_tx_send,
            last_activity,
            epoch,
            client,
            cancel,
            timeout: DEFAULT_TIMEOUT,
        })
    }

    /// The server's version from its connect response.
    pub fn server_version(&self) -> Option<&str> {
        match &self.client.connect_response()?.payload {
            Payload::ConnectResponse(response) => Some(&response.version),
            _ => None,
        }
    }

    /// Sets the timeout used for all request/response operations.
    pub fn set_timeout(&mut self, timeout: core::time::Duration) {
        self.timeout = timeout;
    }

    /// Returns a broadcast receiver that yields incoming [`ReceiveModule`] frames
    /// from all radio modules. Multiple callers can each subscribe independently.
    pub fn module_receive(&self) -> broadcast::Receiver<Box<ReceiveModule>> {
        self.module_rx_send.subscribe()
    }

    /// Returns a broadcast receiver that yields outgoing [`TransmitModule`] frames
    /// from all radio modules. Multiple callers can each subscribe independently.
    pub fn module_transmit(&self) -> broadcast::Receiver<Box<TransmitModule>> {
        self.module_tx_send.subscribe()
    }

    /// Sends a ping to the device and waits for a pong response.
    ///
    /// Useful for verifying that the connection is alive.
    pub async fn ping(&mut self) -> Result<(), ControllerError> {
        let response = self.request(Payload::Ping).await?;

        match response.payload {
            Payload::Pong => Ok(()),
            _ => Err(ControllerError::DecodeError),
        }
    }

    /// Transmits a frame through the specified radio module.
    pub async fn transmit(
        &mut self,
        module: usize,
        frame: &Frame<RADIO_FRAME_SIZE>,
    ) -> Result<(), ControllerError> {
        let response = self
            .request(Payload::TransmitModuleRequest(crate::protocol::TransmitModule {
                module,
                frame: RadioFrame::new_from_frame(frame),
            }))
            .await?;

        match response.payload {
            Payload::Error => Err(ControllerError::MethodError),
            Payload::TransmitModuleResponse => Ok(()),
            _ => Err(ControllerError::DecodeError),
        }
    }

    /// Sets the modulation scheme for the specified radio module.
    pub async fn set_modulation(
        &mut self,
        module: usize,
        modulation: Modulation,
    ) -> Result<(), ControllerError> {
        self.request(Payload::SetModulationRequest(
            crate::protocol::SetModulationRequest { module, modulation },
        ))
        .await?;

        Ok(())
    }

    /// Retrieves the current modulation scheme of the specified radio module.
    pub async fn get_modulation(&mut self, module: usize) -> Result<Modulation, ControllerError> {
        let response = self
            .request(Payload::GetModulationRequest(
                crate::protocol::GetModulationRequest { module },
            ))
            .await?;

        match response.payload {
            Payload::Error => Err(ControllerError::MethodError),
            Payload::GetModulationResponse(r) => Ok(r.modulation),
            _ => Err(ControllerError::DecodeError),
        }
    }

    /// Retrieves the current radio configuration of the specified module.
    pub async fn get_radio_config(
        &mut self,
        module: usize,
    ) -> Result<RadioConfig, ControllerError> {
        let response = self
            .request(Payload::GetRadioConfigRequest(
                crate::protocol::GetRadioConfigRequest { module },
            ))
            .await?;

        match response.payload {
            Payload::Error => Err(ControllerError::MethodError),
            Payload::GetRadioConfigResponse(r) => Ok(r.config),
            _ => Err(ControllerError::DecodeError),
        }
    }

    /// Applies a new radio configuration to the specified module.
    pub async fn set_radio_config(
        &mut self,
        module: usize,
        config: RadioConfig,
    ) -> Result<(), ControllerError> {
        self.request(Payload::SetRadioConfigRequest(
            crate::protocol::SetRadioConfigRequest { module, config },
        ))
        .await?;

        Ok(())
    }

    /// Sets the acceleration mode (native baseband vs FPGA hardware) for the specified module.
    pub async fn set_accelerator(
        &mut self,
        module: usize,
        acceleration: Accelerator,
    ) -> Result<(), ControllerError> {
        let response = self
            .request(Payload::SetAccelerationRequest(
                crate::protocol::SetAccelerationRequest {
                    module,
                    acceleration,
                },
            ))
            .await?;

        match response.payload {
            Payload::Error => Err(ControllerError::MethodError),
            Payload::SetAccelerationResponse => Ok(()),
            _ => Err(ControllerError::DecodeError),
        }
    }

    /// Retrieves the current acceleration mode of the specified radio module.
    pub async fn get_accelerator(&mut self, module: usize) -> Result<Accelerator, ControllerError> {
        let response = self
            .request(Payload::GetAccelerationRequest(
                crate::protocol::GetAccelerationRequest { module },
            ))
            .await?;

        match response.payload {
            Payload::Error => Err(ControllerError::MethodError),
            Payload::GetAccelerationResponse(r) => Ok(r.acceleration),
            _ => Err(ControllerError::DecodeError),
        }
    }

    /// Selects the antenna (internal or external) for the given band of the specified module.
    pub async fn set_antenna(
        &mut self,
        module: usize,
        band: RadioBand,
        antenna: Antenna,
    ) -> Result<(), ControllerError> {
        let response = self
            .request(Payload::SetAntennaRequest(
                crate::protocol::SetAntennaRequest {
                    module,
                    band,
                    antenna,
                },
            ))
            .await?;

        match response.payload {
            Payload::Error => Err(ControllerError::MethodError),
            Payload::SetAntennaResponse => Ok(()),
            _ => Err(ControllerError::DecodeError),
        }
    }

    /// The module's sub-GHz filters, the selection (`None` is auto) and the
    /// filter in use.
    pub async fn get_filters(
        &mut self,
        module: usize,
    ) -> Result<crate::protocol::GetFiltersResponse, ControllerError> {
        let response = self
            .request(Payload::GetFiltersRequest(
                crate::protocol::GetFiltersRequest { module },
            ))
            .await?;

        match response.payload {
            Payload::Error => Err(ControllerError::MethodError),
            Payload::GetFiltersResponse(filters) => Ok(filters),
            _ => Err(ControllerError::DecodeError),
        }
    }

    /// The highest transmit power the module's board takes, per modulation.
    pub async fn get_radio_limits(
        &mut self,
        module: usize,
    ) -> Result<crate::protocol::GetRadioLimitsResponse, ControllerError> {
        let response = self
            .request(Payload::GetRadioLimitsRequest(
                crate::protocol::GetRadioLimitsRequest { module },
            ))
            .await?;

        match response.payload {
            Payload::Error => Err(ControllerError::MethodError),
            Payload::GetRadioLimitsResponse(limits) => Ok(limits),
            _ => Err(ControllerError::DecodeError),
        }
    }

    /// Selects a sub-GHz filter by index, or `None` for auto.
    pub async fn set_filter(
        &mut self,
        module: usize,
        filter: Option<u8>,
    ) -> Result<(), ControllerError> {
        let response = self
            .request(Payload::SetFilterRequest(crate::protocol::SetFilterRequest {
                module,
                filter,
            }))
            .await?;

        match response.payload {
            Payload::Error => Err(ControllerError::MethodError),
            Payload::SetFilterResponse => Ok(()),
            _ => Err(ControllerError::DecodeError),
        }
    }

    /// Retrieves the currently selected antenna for the given band of the specified module.
    pub async fn get_antenna(
        &mut self,
        module: usize,
        band: RadioBand,
    ) -> Result<Antenna, ControllerError> {
        let response = self
            .request(Payload::GetAntennaRequest(
                crate::protocol::GetAntennaRequest { module, band },
            ))
            .await?;

        match response.payload {
            Payload::Error => Err(ControllerError::MethodError),
            Payload::GetAntennaResponse(r) => Ok(r.antenna),
            _ => Err(ControllerError::DecodeError),
        }
    }

    /// Queries the device for general info (e.g. number of radio modules).
    pub async fn get_info(&mut self) -> Result<GetInfoResponse, ControllerError> {
        let response = self.request(Payload::GetInfoRequest).await?;

        match response.payload {
            Payload::Error => Err(ControllerError::MethodError),
            Payload::GetInfoResponse(info) => Ok(info),
            _ => Err(ControllerError::DecodeError),
        }
    }

    /// Cancels the background receive task and shuts down the underlying client.
    pub fn cancel(&mut self) {
        self.client.cancel();
        self.cancel.cancel();
    }

    async fn request(&mut self, payload: Payload) -> Result<Message, ControllerError> {
        self.touch_activity();

        self.client
            .request(
                MessageBuilder::new()
                    .with_id(self.client.gen_id())
                    .with_payload(payload)
                    .build(),
                self.timeout,
            )
            .await
    }

    fn touch_activity(&self) {
        self.last_activity
            .store(millis_since(self.epoch), Ordering::Relaxed);
    }

    async fn listen_events(
        mut rx_recv: broadcast::Receiver<Box<Message>>,
        module_rx_send: broadcast::Sender<Box<ReceiveModule>>,
        module_tx_send: broadcast::Sender<Box<TransmitModule>>,
        cancel: CancellationToken,
    ) {
        loop {
            tokio::select! {
                recv = rx_recv.recv() => match recv {
                    Ok(message) => {
                        match message.payload {
                            Payload::ReceiveModule(rx) if module_rx_send.receiver_count() > 0 => {
                                let _ = module_rx_send.send(Box::new(rx));
                            },
                            Payload::TransmitModuleEvent(tx) if module_tx_send.receiver_count() > 0 => {
                                let _ = module_tx_send.send(Box::new(tx));
                            },
                            _ => {}
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        log::warn!("radio client event stream lagged by {skipped} messages");
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                _ = cancel.cancelled() => {
                    break;
                }
            }
        }
    }

    /// Resends the connect request after `keepalive_timeout` without requests, so the server
    /// keeps (or, after a restart, restores) this client's settings.
    async fn keepalive_task(
        keepalive_send: PeerSender<Message>,
        server_addr: SocketAddr,
        connect: ConnectOptions,
        ids: Arc<IdGen>,
        epoch: Instant,
        last_activity: Arc<AtomicU64>,
        cancel: CancellationToken,
        keepalive_timeout: Duration,
    ) {
        let timeout_ms = keepalive_timeout.as_millis() as u64;

        loop {
            let idle_ms = millis_since(epoch).saturating_sub(last_activity.load(Ordering::Relaxed));

            if idle_ms < timeout_ms {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_millis(timeout_ms - idle_ms)) => continue,
                }
            }

            last_activity.store(millis_since(epoch), Ordering::Relaxed);

            let ping = MessageBuilder::new()
                .with_id(ids.next_id())
                .with_payload(Payload::ConnectRequest(ConnectRequest::from(&connect)))
                .build();

            let ping = PeerTx { time: std::time::Instant::now(), addr: Some(server_addr), message: Box::new(ping) };
            if keepalive_send.send(ping).await.is_err() {
                log::warn!("radio client keepalive send failed");
                break;
            }
        }
    }
}
