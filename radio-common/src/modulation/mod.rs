mod ofdm;
mod qpsk;

use core::fmt;

use serde::{Deserialize, Serialize};

pub use ofdm::*;
pub use qpsk::*;

/// The MR-FSK symbol rates the transceiver offers (FSKC0.SRATE 0 to 5: 50, 100, 150, 200, 300
/// and 400 ksymbol/s).
pub const FSK_SYMBOL_RATE_COUNT: usize = 6;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum Modulation {
    Off,
    Ofdm(OfdmModulation),
    Qpsk(QpskModulation),
    Fsk,
}

/// The highest PAC.TXPWR (0–31) a radio may transmit with, per modulation and rate. Each
/// board sets its own for its amplifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxPowerLimits {
    /// MR-OFDM, by MCS.
    pub ofdm: [u8; OfdmMcs::COUNT],
    /// MR-O-QPSK, by rate mode.
    pub qpsk: [u8; QpskRateMode::COUNT],
    /// MR-FSK, by symbol rate.
    pub fsk: [u8; FSK_SYMBOL_RATE_COUNT],
}

impl TxPowerLimits {
    /// The register's whole range: no limit beyond the chip's.
    pub const REGISTER_MAX: Self = Self {
        ofdm: [31; OfdmMcs::COUNT],
        qpsk: [31; QpskRateMode::COUNT],
        fsk: [31; FSK_SYMBOL_RATE_COUNT],
    };

    /// The ceiling for `modulation`.
    pub fn limit(&self, modulation: &Modulation) -> u8 {
        match modulation {
            Modulation::Off => 0,
            Modulation::Ofdm(ofdm) => self.ofdm[ofdm.mcs as usize],
            Modulation::Qpsk(qpsk) => self.qpsk[qpsk.mode as usize],
            // This modulation does not say its symbol rate: the lowest limit of any.
            Modulation::Fsk => self.fsk.iter().copied().min().unwrap_or(0),
        }
    }
}

impl Modulation {
    pub fn tx_power(&self) -> u8 {
        match self {
            Modulation::Off => 0,
            Modulation::Ofdm(ofdm) => ofdm.tx_power,
            Modulation::Qpsk(qpsk) => qpsk.tx_power,
            Modulation::Fsk => 0,
        }
    }

    /// The same modulation with its transmit power capped to `limits`.
    pub fn capped(&self, limits: &TxPowerLimits) -> Modulation {
        let limit = limits.limit(self);
        match *self {
            Modulation::Ofdm(ofdm) => Modulation::Ofdm(OfdmModulation { tx_power: ofdm.tx_power.min(limit), ..ofdm }),
            Modulation::Qpsk(qpsk) => Modulation::Qpsk(QpskModulation { tx_power: qpsk.tx_power.min(limit), ..qpsk }),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transmit_power_is_capped_by_modulation_and_mcs() {
        let limits = TxPowerLimits { ofdm: [25, 25, 25, 25, 23, 21, 19], qpsk: [20, 20, 20, 18, 18], fsk: [20; FSK_SYMBOL_RATE_COUNT] };
        let ofdm = |mcs, tx_power| Modulation::Ofdm(OfdmModulation { mcs, opt: OfdmBandwidthOption::Option1, tx_power });
        assert_eq!(ofdm(OfdmMcs::QpskC1_2, 31).capped(&limits).tx_power(), 25);
        assert_eq!(ofdm(OfdmMcs::QpskC3_4, 31).capped(&limits).tx_power(), 23);
        assert_eq!(ofdm(OfdmMcs::QamC1_2, 31).capped(&limits).tx_power(), 21);
        assert_eq!(ofdm(OfdmMcs::QamC3_4, 31).capped(&limits).tx_power(), 19);
        assert_eq!(ofdm(OfdmMcs::QamC3_4, 10).capped(&limits).tx_power(), 10);
        let qpsk = Modulation::Qpsk(QpskModulation { tx_power: 31, ..Default::default() });
        assert_eq!(qpsk.capped(&limits).tx_power(), 20);
        let fast = Modulation::Qpsk(QpskModulation { tx_power: 31, mode: QpskRateMode::RateMode4, ..Default::default() });
        assert_eq!(fast.capped(&limits).tx_power(), 18);
    }
}

impl fmt::Display for Modulation {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "[mod] ({} dBm) -> ", self.tx_power())?;

        match self {
            Modulation::Ofdm(ofdm) => {
                write!(f, "OFDM (mcs:{} opt:{})", ofdm.mcs as u8, ofdm.opt as u8)?;
            }
            Modulation::Qpsk(qpsk) => {
                write!(
                    f,
                    "QPSK (freq:{} mode:{}]",
                    qpsk.fchip as u8, qpsk.mode as u8,
                )?;
            }
            Modulation::Off => {
                write!(f, "OFF")?;
            }
            Modulation::Fsk => {
                write!(f, "FSK (...")?;
            }
        }

        Ok(())
    }
}
