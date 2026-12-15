#[cfg(feature = "machine-kaonic1s-us")]
use std::time::Instant;

#[cfg(feature = "machine-kaonic1s-us")]
use libgpiod::line::Bias;
use libgpiod::line::Offset;
use libgpiod::line::Value;

#[cfg(feature = "machine-kaonic1s-us")]
use linux_embedded_hal::SpidevDevice;

use crate::error::KaonicError;

#[derive(Debug)]
pub struct SharedBus<T> {
    pub(super) bus: std::sync::Arc<std::sync::Mutex<T>>,
}

impl<T> SharedBus<T> {
    /// Create a new `SharedDevice`.
    #[inline]
    pub fn new(bus: std::sync::Arc<std::sync::Mutex<T>>) -> Self {
        Self { bus }
    }
}

impl<T> Clone for SharedBus<T> {
    fn clone(&self) -> Self {
        Self {
            bus: self.bus.clone(),
        }
    }
}

#[derive(Debug)]
pub struct LinuxGpioConfig {
    pub line_name: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct LinuxGpioLineConfig {
    pub chip: &'static str,
    pub offset: u32,
    /// The line is active when low: driving it active sets the pin low.
    pub active_low: bool,
}

#[derive(Debug)]
pub struct LinuxSpiConfig {
    pub path: &'static str,
    pub max_speed: u32,
}

#[cfg(feature = "machine-kaonic1s-us")]
#[derive(Debug)]
pub struct LinuxGpioInterrupt {
    pub(super) buffer: libgpiod::request::Buffer,
    pub(super) request: libgpiod::request::Request,
}

#[cfg(feature = "machine-kaonic1s-us")]
pub type LinuxSpi = SpidevDevice;

#[cfg(feature = "machine-kaonic1s-us")]
impl LinuxGpioInterrupt {
    pub fn new(line_name: &str, name: &str) -> Result<Self, KaonicError> {
        let gpio = create_gpio_by_name(&format!("{}-rf215-irq", name), line_name, {
            let mut settings = libgpiod::line::Settings::new()?;
            settings.set_bias(Some(Bias::PullDown))?;
            settings.set_edge_detection(Some(libgpiod::line::Edge::Rising))?;
            settings.set_event_clock(libgpiod::line::EventClock::Realtime)?;
            settings
        })?;

        let buffer = libgpiod::request::Buffer::new(1)?;

        Ok(Self {
            request: gpio.1,
            buffer,
        })
    }
}

#[cfg(feature = "machine-kaonic1s-us")]
#[derive(Debug)]
pub struct LinuxGpioReset {
    pub(super) line: Offset,
    pub(super) request: libgpiod::request::Request,
}

#[cfg(feature = "machine-kaonic1s-us")]
impl LinuxGpioReset {
    pub fn new(line_name: &str, name: &str) -> Result<Self, KaonicError> {
        let gpio = create_gpio_by_name(&format!("{}-rf215-rst", name), line_name, {
            let mut settings = libgpiod::line::Settings::new()?;
            settings.set_direction(libgpiod::line::Direction::Output)?;
            settings.set_output_value(Value::InActive)?;
            settings.set_active_low(true);
            settings
        })?;

        Ok(Self {
            line: gpio.0,
            request: gpio.1,
        })
    }
}

#[derive(Debug)]
pub struct LinuxOutputPin {
    line: Offset,
    request: libgpiod::request::Request,
}

impl LinuxOutputPin {
    pub fn new(line_name: &str, name: &str) -> Result<Self, KaonicError> {
        let gpio = create_gpio_by_name(name, line_name, {
            let mut settings = libgpiod::line::Settings::new()?;
            settings.set_direction(libgpiod::line::Direction::Output)?;
            settings.set_output_value(Value::InActive)?;
            settings.set_active_low(false);
            settings
        })?;

        Ok(Self {
            line: gpio.0,
            request: gpio.1,
        })
    }

    pub fn new_from_line(chip: &'static str, offset: u32, name: &str) -> Result<Self, KaonicError> {
        Self::new_from_config(LinuxGpioLineConfig { chip, offset, active_low: false }, name, false)
    }

    /// The line `line` describes, with its polarity, starting `active` or inactive. On an
    /// active-low line [`set_high`](Self::set_high) drives the pin low.
    pub fn new_from_config(line: LinuxGpioLineConfig, name: &str, active: bool) -> Result<Self, KaonicError> {
        let gpio = create_gpio_by_line(name, line, {
            let mut settings = libgpiod::line::Settings::new()?;
            settings.set_direction(libgpiod::line::Direction::Output)?;
            settings.set_output_value(if active { Value::Active } else { Value::InActive })?;
            settings.set_active_low(line.active_low);
            settings
        })?;

        Ok(Self {
            line: gpio.0,
            request: gpio.1,
        })
    }

    pub fn set_high(&mut self) -> Result<(), KaonicError> {
        self.request
            .set_value(self.line, Value::Active)
            .map(|_| {})
            .map_err(|_| KaonicError::HardwareError)
    }

    pub fn set_low(&mut self) -> Result<(), KaonicError> {
        self.request
            .set_value(self.line, Value::InActive)
            .map(|_| {})
            .map_err(|_| KaonicError::HardwareError)
    }
}

#[cfg(feature = "machine-kaonic1s-us")]
#[derive(Debug)]
pub struct LinuxClock {
    pub(crate) start_time: Instant,
}

#[cfg(feature = "machine-kaonic1s-us")]
impl LinuxClock {
    pub fn new() -> Self {
        Self {
            start_time: Instant::now(),
        }
    }
}

fn create_gpio_by_line(
    name: &str,
    line: LinuxGpioLineConfig,
    line_settings: libgpiod::line::Settings,
) -> Result<(Offset, libgpiod::request::Request), KaonicError> {
    let chip = libgpiod::chip::Chip::open(&line.chip)?;

    let mut line_config = libgpiod::line::Config::new()?;
    line_config.add_line_settings(&[line.offset], line_settings)?;

    let mut req_config = libgpiod::request::Config::new()?;

    let request = chip
        .request_lines(Some(req_config.set_consumer(name)?), &line_config)
        .inspect_err(|_| log::error!("can't request gpio line for {}", name))?;

    return Ok((line.offset, request));
}

fn create_gpio_by_name(
    name: &str,
    line_name: &str,
    line_settings: libgpiod::line::Settings,
) -> Result<(Offset, libgpiod::request::Request), KaonicError> {
    for chip in libgpiod::gpiochip_devices(&"/dev")? {
        let offset = chip.line_offset_from_name(line_name);

        if let Ok(offset) = offset {
            let mut line_config = libgpiod::line::Config::new()?;
            line_config.add_line_settings(&[offset], line_settings)?;

            let mut req_config = libgpiod::request::Config::new()?;

            let request = chip
                .request_lines(Some(req_config.set_consumer(name)?), &line_config)
                .inspect_err(|_| log::error!("can't request gpio line for {}", name))?;

            return Ok((offset, request));
        }
    }

    log::error!(
        "gpio line with name '{}' not found (for {})",
        line_name,
        name
    );

    Err(KaonicError::HardwareError)
}

impl From<libgpiod::Error> for KaonicError {
    fn from(_value: libgpiod::Error) -> Self {
        Self::HardwareError
    }
}
