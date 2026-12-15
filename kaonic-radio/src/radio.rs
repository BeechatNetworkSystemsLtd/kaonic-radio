use radio_common::{Modulation, RadioConfig, TxPowerLimits};

pub use radio_common::Accelerator;
pub use radio_common::{Antenna, RadioBand};

use crate::error::KaonicError;
use crate::filter::{BandRanges, FilterState};

/// Result of a successful frame reception.
pub struct ReceiveResult {
    /// Received signal strength indicator in dBm.
    pub rssi: i8,
    /// Number of bytes in the received frame.
    pub len: usize,
}

/// Result of a channel energy scan.
pub struct ScanResult {
    /// Measured noise floor in dBm.
    pub rssi: i8,
    /// Signal-to-noise ratio in dB.
    pub snr: i8,
}

/// Trait representing a physical radio module.
///
/// Implementors are responsible for managing hardware state including
/// frequency configuration, modulation, frame transmission and reception.
pub trait Radio {
    /// Frame type used for transmission.
    type TxFrame;
    /// Frame type used for reception.
    type RxFrame;

    /// Processes pending hardware interrupt events (e.g. IRQ flags).
    fn update_event(&mut self) -> Result<(), KaonicError>;

    /// Applies a new frequency/channel configuration to the radio hardware.
    fn set_config(&mut self, config: &RadioConfig) -> Result<(), KaonicError>;

    /// Returns the last applied radio configuration.
    fn get_config(&self) -> RadioConfig;

    /// Sets the modulation scheme on the radio hardware.
    fn set_modulation(&mut self, modulation: &Modulation) -> Result<(), KaonicError>;

    /// Returns the current modulation scheme.
    fn get_modulation(&self) -> Modulation;

    fn set_accelerator(&mut self, accelerator: &Accelerator) -> Result<(), KaonicError>;

    fn get_accelerator(&self) -> Accelerator;

    /// Selects the antenna (internal or external) used for the given frequency band.
    fn set_antenna(&mut self, band: RadioBand, antenna: Antenna) -> Result<(), KaonicError>;

    /// Returns the currently selected antenna for the given frequency band.
    fn get_antenna(&self, band: RadioBand) -> Antenna;

    /// The sub-GHz filters of the front end, which one is asked for and
    /// which one is in use. Empty on a radio without filter control.
    fn get_filter(&self) -> FilterState {
        FilterState::default()
    }

    /// The highest transmit power the board's amplifier takes, per modulation; every
    /// modulation set is capped to it.
    fn tx_power_limits(&self) -> TxPowerLimits {
        TxPowerLimits::REGISTER_MAX
    }

    /// The frequency ranges the radio's front end is built for, for display:
    /// a frequency outside is still applied. Empty when not known.
    fn band_ranges(&self) -> BandRanges {
        BandRanges::default()
    }

    /// Selects a sub-GHz filter by its index in `get_filter().filters`, or
    /// `None` for auto: the narrowest filter that covers the frequency, else
    /// the wide one. Kept across config changes.
    fn set_filter(&mut self, filter: Option<u8>) -> Result<(), KaonicError> {
        let _ = filter;
        Err(KaonicError::NotSupported)
    }

    /// Transmits a frame over the air.
    fn transmit(&mut self, frame: &Self::TxFrame) -> Result<(), KaonicError>;

    /// Blocks until a frame is received or `timeout` elapses.
    ///
    /// Returns [`KaonicError::Timeout`] if no frame arrives within the timeout.
    fn receive<'a>(
        &mut self,
        frame: &'a mut Self::RxFrame,
        timeout: core::time::Duration,
    ) -> Result<ReceiveResult, KaonicError>;

    /// Performs a passive energy scan on the current channel for up to `timeout`.
    fn scan(&mut self, timeout: core::time::Duration) -> Result<ScanResult, KaonicError>;
}
