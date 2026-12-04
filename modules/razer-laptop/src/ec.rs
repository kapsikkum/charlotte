//! The librazer seam, narrowed to the operations this module exposes.
//!
//! [`Ec`] is object-safe so [`module::Module`] can hold a detected device without
//! being generic, while tests drive the *whole* module through
//! `RealEc<SimTransport>` (librazer's simulator) or a scripted transport.

use anyhow::Error as AnyhowError;
use librazer::command;
use librazer::descriptor::Descriptor;
use librazer::error;
use librazer::packet::ResponseError;
use librazer::transport::HidTransport;
use librazer::types::{
    BatteryCare, CpuBoost, EcTemperatures, FanMode, FanZone, GpuBoost, KeyboardEffect, LogoMode,
    PerfMode, PowerSource,
};

/// A module error in module-protocol terms. The wire codes are fixed by v1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EcError {
    Unsupported(String),
    Busy(String),
    Rejected(String),
    Disconnected(String),
    Protocol(String),
}

impl EcError {
    pub fn code(&self) -> &'static str {
        match self {
            EcError::Unsupported(_) => "unsupported",
            EcError::Busy(_) => "busy",
            EcError::Rejected(_) => "rejected",
            EcError::Disconnected(_) => "disconnected",
            EcError::Protocol(_) => "protocol",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            EcError::Unsupported(m)
            | EcError::Busy(m)
            | EcError::Rejected(m)
            | EcError::Disconnected(m)
            | EcError::Protocol(m) => m,
        }
    }

    /// Map a librazer `anyhow` error onto the protocol's error vocabulary.
    ///
    /// - status 0x05 (`NotSupported`) -> `unsupported`
    /// - status 0x01 (`Busy`), 0x04 (`Timeout`), a bus mismatch or a transport
    ///   failure -> `busy` (retryable)
    /// - status 0x03 (`Failure`, the EC rejected the command) -> `rejected`
    /// - anything else -> `protocol`
    pub fn from_anyhow(err: &AnyhowError) -> Self {
        if error::is_not_supported(err) {
            return EcError::Unsupported(err.to_string());
        }
        if error::is_retryable(err) {
            return EcError::Busy(err.to_string());
        }
        for cause in err.chain() {
            if let Some(response) = cause.downcast_ref::<ResponseError>() {
                return match response {
                    ResponseError::Failure => EcError::Rejected(err.to_string()),
                    ResponseError::NotSupported => EcError::Unsupported(err.to_string()),
                    ResponseError::Busy | ResponseError::Timeout | ResponseError::Mismatch => {
                        EcError::Busy(err.to_string())
                    }
                };
            }
        }
        EcError::Protocol(err.to_string())
    }
}

impl std::fmt::Display for EcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code(), self.message())
    }
}

impl std::error::Error for EcError {}

fn map<T>(result: anyhow::Result<T>) -> Result<T, EcError> {
    result.map_err(|e| EcError::from_anyhow(&e))
}

/// What librazer's descriptor table says this chassis has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub model_number: String,
    pub pid: u16,
    pub features: Vec<String>,
    /// Manual-fan envelope from the descriptor; nothing here guesses a range.
    pub fan_rpm: (u16, u16),
}

impl Profile {
    pub fn from_descriptor(descriptor: &Descriptor) -> Self {
        Self {
            name: descriptor.name.to_owned(),
            model_number: descriptor.model_number_prefix.to_owned(),
            pid: descriptor.pid,
            features: descriptor
                .features
                .iter()
                .map(|f| (*f).to_owned())
                .collect(),
            fan_rpm: descriptor.fan_rpm_range,
        }
    }

    pub fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }
}

/// Optional EC features probed once, read-only, when the device is opened.
///
/// A command that answers `NotSupported` is simply absent from the UI; a command
/// that answers for this chassis is declared. Nothing is assumed from the PID.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Probe {
    pub temperatures: bool,
    pub power_source: bool,
    pub fan_actual: [bool; 2],
}

pub trait Ec {
    fn profile(&self) -> &Profile;
    fn probe(&self) -> Probe;

    fn perf(&self) -> Result<(PerfMode, FanMode), EcError>;
    fn set_perf_fan(&self, perf: PerfMode, fan: FanMode) -> Result<(), EcError>;

    fn cpu_boost(&self) -> Result<CpuBoost, EcError>;
    fn set_cpu_boost(&self, boost: CpuBoost) -> Result<(), EcError>;
    fn gpu_boost(&self) -> Result<GpuBoost, EcError>;
    fn set_gpu_boost(&self, boost: GpuBoost) -> Result<(), EcError>;

    fn fan_setpoint(&self) -> Result<u16, EcError>;
    fn set_fan_rpm(&self, rpm: u16) -> Result<(), EcError>;
    fn fan_actual(&self, zone: u8) -> Result<u16, EcError>;

    fn battery_care(&self) -> Result<BatteryCare, EcError>;
    fn set_battery_care(&self, care: BatteryCare) -> Result<(), EcError>;

    fn keyboard_brightness(&self) -> Result<u8, EcError>;
    fn set_keyboard_brightness(&self, raw: u8) -> Result<(), EcError>;
    fn keyboard_effect(&self) -> Result<Option<KeyboardEffect>, EcError>;
    fn set_keyboard_effect(&self, effect: KeyboardEffect) -> Result<(), EcError>;

    fn logo(&self) -> Result<LogoMode, EcError>;
    fn set_logo(&self, mode: LogoMode) -> Result<(), EcError>;

    fn temperatures(&self) -> Result<EcTemperatures, EcError>;
    fn power_source(&self) -> Result<PowerSource, EcError>;
}

/// An [`Ec`] backed by any librazer [`HidTransport`]: the real HID device in
/// production, the simulator or a scripted transport in tests.
pub struct RealEc<T: HidTransport> {
    transport: T,
    profile: Profile,
    probe: Probe,
}

impl<T: HidTransport> RealEc<T> {
    pub fn new(transport: T, profile: Profile) -> Self {
        let probe = Probe {
            temperatures: command::get_ec_temperatures(&transport).is_ok(),
            power_source: command::get_power_source(&transport).is_ok(),
            fan_actual: [
                command::get_fan_actual_rpm(&transport, FanZone::Zone1).is_ok(),
                command::get_fan_actual_rpm(&transport, FanZone::Zone2).is_ok(),
            ],
        };
        Self {
            transport,
            profile,
            probe,
        }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }
}

fn zone(zone: u8) -> Result<FanZone, EcError> {
    match zone {
        1 => Ok(FanZone::Zone1),
        2 => Ok(FanZone::Zone2),
        other => Err(EcError::Rejected(format!(
            "fan zone {other} does not exist (1 or 2)"
        ))),
    }
}

impl<T: HidTransport> Ec for RealEc<T> {
    fn profile(&self) -> &Profile {
        &self.profile
    }

    fn probe(&self) -> Probe {
        self.probe
    }

    fn perf(&self) -> Result<(PerfMode, FanMode), EcError> {
        map(command::get_perf_mode(&self.transport))
    }

    fn set_perf_fan(&self, perf: PerfMode, fan: FanMode) -> Result<(), EcError> {
        // The EC answers a write it ignored (measured on another Blade), so this
        // confirms by reading back instead of trusting the echo.
        map(command::set_perf_and_fan_mode(&self.transport, perf, fan))
            .and_then(|()| map(command::confirm_perf_mode(&self.transport, perf, fan)))
    }

    fn cpu_boost(&self) -> Result<CpuBoost, EcError> {
        map(command::get_cpu_boost(&self.transport))
    }

    fn set_cpu_boost(&self, boost: CpuBoost) -> Result<(), EcError> {
        map(command::set_cpu_boost(&self.transport, boost))
    }

    fn gpu_boost(&self) -> Result<GpuBoost, EcError> {
        map(command::get_gpu_boost(&self.transport))
    }

    fn set_gpu_boost(&self, boost: GpuBoost) -> Result<(), EcError> {
        map(command::set_gpu_boost(&self.transport, boost))
    }

    fn fan_setpoint(&self) -> Result<u16, EcError> {
        map(command::get_fan_setpoint(&self.transport))
    }

    fn set_fan_rpm(&self, rpm: u16) -> Result<(), EcError> {
        map(command::set_fan_rpm(&self.transport, rpm, true))
    }

    fn fan_actual(&self, fan_zone: u8) -> Result<u16, EcError> {
        map(command::get_fan_actual_rpm(
            &self.transport,
            zone(fan_zone)?,
        ))
    }

    fn battery_care(&self) -> Result<BatteryCare, EcError> {
        map(command::get_battery_care(&self.transport))
    }

    fn set_battery_care(&self, care: BatteryCare) -> Result<(), EcError> {
        // A Blade can answer the old limit for 1-2 s after the write; librazer
        // reads back up to nine times (about 2 s). That is inside v1's 5 s apply
        // budget.
        map(command::set_battery_care(&self.transport, care))
    }

    fn keyboard_brightness(&self) -> Result<u8, EcError> {
        map(command::get_keyboard_brightness(&self.transport))
    }

    fn set_keyboard_brightness(&self, raw: u8) -> Result<(), EcError> {
        map(command::set_keyboard_brightness(&self.transport, raw))
    }

    fn keyboard_effect(&self) -> Result<Option<KeyboardEffect>, EcError> {
        map(command::get_keyboard_effect(&self.transport))
    }

    fn set_keyboard_effect(&self, effect: KeyboardEffect) -> Result<(), EcError> {
        map(command::set_keyboard_effect(&self.transport, effect))
    }

    fn logo(&self) -> Result<LogoMode, EcError> {
        map(command::get_logo_mode(&self.transport))
    }

    fn set_logo(&self, mode: LogoMode) -> Result<(), EcError> {
        map(command::set_logo_mode(&self.transport, mode))
    }

    fn temperatures(&self) -> Result<EcTemperatures, EcError> {
        map(command::get_ec_temperatures(&self.transport))
    }

    fn power_source(&self) -> Result<PowerSource, EcError> {
        map(command::get_power_source(&self.transport))
    }
}

/// Detect the Razer laptop that librazer's descriptor table matches.
///
/// Opens the control interface (the same thing `read`/`apply` need), so a machine
/// with no Razer laptop, no Razer control interface, or a non-`RZ09-` SKU yields
/// `None` rather than a fake device.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub fn detect() -> Option<Box<dyn Ec>> {
    match librazer::device::Device::detect() {
        Ok(device) => {
            let profile = Profile::from_descriptor(device.info());
            eprintln!(
                "razer-laptop: detected {} (PID {:#06x}, model {})",
                profile.name, profile.pid, profile.model_number
            );
            Some(Box::new(RealEc::new(device, profile)))
        }
        Err(err) => {
            eprintln!("razer-laptop: no usable Razer laptop: {err}");
            None
        }
    }
}

/// Build a profile from librazer's descriptor table, for tests and for a caller
/// that already knows which chassis it has.
pub fn descriptor_for(model_number: &str) -> Option<Descriptor> {
    librazer::matching::find_descriptor(model_number, librazer::descriptor::SUPPORTED).cloned()
}

/// No Razer laptop support on this host: librazer's HID backend is
/// Windows/Linux-only, and the manifest restricts the module to those anyway.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn detect() -> Option<Box<dyn Ec>> {
    eprintln!("razer-laptop: this platform has no librazer HID backend");
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ScriptedTransport;

    #[test]
    fn detects_the_blade_15_2022_descriptor_without_guessing_a_range() {
        let descriptor = descriptor_for("RZ09-0421N").expect("Blade 15 2022 is catalogued");
        let profile = Profile::from_descriptor(&descriptor);
        assert_eq!(profile.pid, 0x028a);
        assert_eq!(profile.name, "Razer Blade 15 (2022)");
        assert_eq!(profile.fan_rpm, (3500, 5000));
        for feature in [
            "battery-care",
            "fan",
            "kbd-backlight",
            "kbd-lighting",
            "lid-logo",
            "perf",
        ] {
            assert!(profile.has(feature), "missing {feature}");
        }
    }

    #[test]
    fn not_supported_busy_and_rejected_map_to_protocol_codes() {
        let not_supported = ScriptedTransport::always_err(ResponseError::NotSupported);
        let ec = RealEc::new(not_supported, test_profile());
        assert_eq!(ec.perf().unwrap_err().code(), "unsupported");

        let busy = ScriptedTransport::always_err(ResponseError::Busy);
        let ec = RealEc::new(busy, test_profile());
        assert_eq!(ec.perf().unwrap_err().code(), "busy");

        let rejected = ScriptedTransport::always_err(ResponseError::Failure);
        let ec = RealEc::new(rejected, test_profile());
        assert_eq!(ec.perf().unwrap_err().code(), "rejected");

        let timeout = ScriptedTransport::always_err(ResponseError::Timeout);
        let ec = RealEc::new(timeout, test_profile());
        assert_eq!(ec.perf().unwrap_err().code(), "busy");
    }

    fn test_profile() -> Profile {
        Profile {
            name: "test".into(),
            model_number: "RZ09-0421N".into(),
            pid: 0x028a,
            features: vec!["perf".into(), "fan".into()],
            fan_rpm: (3500, 5000),
        }
    }
}
