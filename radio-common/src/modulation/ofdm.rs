use serde::{Deserialize, Serialize};

///  Modulation and Coding Scheme
#[derive(Debug, PartialEq, Eq, Clone, Copy, Serialize, Deserialize)]
#[repr(u8)]
pub enum OfdmMcs {
    BpskC1_2_4x = 0x00, // BPSK, coding rate 1/2, 4 x frequency repetition
    BpskC1_2_2x = 0x01, // BPSK, coding rate 1/2, 2 x frequency repetition
    QpskC1_2_2x = 0x02, // QPSK, coding rate 1/2, 2 x frequency repetition
    QpskC1_2 = 0x03,    // QPSK, coding rate 1/2
    QpskC3_4 = 0x04,    // QPSK, coding rate 3/4
    QamC1_2 = 0x05,     // 16-QAM, coding rate 1/2
    QamC3_4 = 0x06,     // 16-QAM, coding rate 3/4
}

impl OfdmMcs {
    /// MCS 0 to 6.
    pub const COUNT: usize = 7;
}

#[derive(Debug, PartialEq, Eq, Clone, Copy, Serialize, Deserialize)]
#[repr(u8)]
pub enum OfdmBandwidthOption {
    Option1 = 0x00,
    Option2 = 0x01,
    Option3 = 0x02,
    Option4 = 0x03,
}

impl OfdmBandwidthOption {
    /// Recommended preamble detection threshold (OFDMSW.PDT) for this bandwidth option,
    /// per AT86RF215 datasheet Table 6-93.
    pub const fn recommended_pdt(&self) -> u8 {
        match self {
            OfdmBandwidthOption::Option1 => 5,
            OfdmBandwidthOption::Option2 => 5,
            OfdmBandwidthOption::Option3 => 4,
            OfdmBandwidthOption::Option4 => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct OfdmModulation {
    pub mcs: OfdmMcs,
    pub opt: OfdmBandwidthOption,
    pub tx_power: u8,
}

impl Default for OfdmModulation {
    fn default() -> Self {
        Self {
            // QPSK 1/2: the board's full transmit power, with no back-off for 16-QAM.
            mcs: OfdmMcs::QpskC1_2,
            opt: OfdmBandwidthOption::Option1,
            tx_power: 10,
        }
    }
}
