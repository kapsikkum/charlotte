//! `0x1004` UNIFIED_BATTERY.
//!
//! The normal status function is function 1; its reply is
//! `[level, level_flags, status, ...]`. Some firmware only answers the same
//! layout on function 0, so that is tried as a fallback. The status byte is the
//! HID++ charge state: 0 discharging, 1 recharging, 2 almost full, 3 full,
//! 4 slow recharge; 5 and 6 are fault states.

use crate::device::Device;
use crate::{HidppError, HidppTransport};

/// Feature id.
pub const FEATURE_ID: u16 = 0x1004;

/// Status byte values from the unified battery feature.
pub mod status {
    /// Running from the battery.
    pub const DISCHARGING: u8 = 0x00;
    /// Charging normally.
    pub const RECHARGING: u8 = 0x01;
    /// On external power, nearly full.
    pub const ALMOST_FULL: u8 = 0x02;
    /// On external power, full.
    pub const FULL: u8 = 0x03;
    /// Trickle charging.
    pub const SLOW_RECHARGE: u8 = 0x04;
    /// The battery is not usable.
    pub const INVALID: u8 = 0x05;
    /// Charging stopped because of temperature.
    pub const THERMAL_ERROR: u8 = 0x06;
}

/// One unified-battery reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryStatus {
    /// Charge percentage, or `None` when the device reports 0 ("unknown").
    pub level: Option<u8>,
    /// Coarse-level bit flags from the reply.
    pub level_flags: u8,
    /// Raw status byte, see [`status`].
    pub status: u8,
    /// Recharging or trickle charging right now.
    pub charging: bool,
    /// Connected to external power, including the almost-full and full states.
    pub external_power: bool,
}

impl BatteryStatus {
    /// Whether the device reports a charge fault.
    pub const fn faulty(self) -> bool {
        self.status == status::INVALID || self.status == status::THERMAL_ERROR
    }
}

/// Read the battery, preferring function 1 and falling back to function 0.
pub fn read<T: HidppTransport>(device: &mut Device<T>) -> Result<BatteryStatus, HidppError> {
    let reply = match device.call(FEATURE_ID, 0x01, &[]) {
        Ok(reply) if reply.len() >= 3 => reply,
        _ => device.call(FEATURE_ID, 0x00, &[])?,
    };
    parse(&reply)
}

/// Decode a legacy `0x1000` BATTERY_STATUS payload:
/// `[discharge_level, next_level, status]`.
///
/// The status byte shares the unified-battery values `0..=7`. Byte 1 is the
/// next lower charge step the firmware will report; [`BatteryStatus`] has no
/// field for it, so `level_flags` is `0` here rather than the threshold.
/// A zero reading while discharging is a real empty battery, zero while full
/// is 100 %, and zero in any other state means unknown.
pub fn parse_legacy(reply: &[u8]) -> Result<BatteryStatus, HidppError> {
    if reply.len() < 3 {
        return Err(HidppError::Short);
    }
    let level = reply[0];
    let status_byte = reply[2];
    if level > 100 || status_byte > 7 {
        return Err(HidppError::Short);
    }
    let level = match (level, status_byte) {
        (0, status::DISCHARGING) => Some(0),
        (0, status::FULL) => Some(100),
        (0, _) => None,
        (level, _) => Some(level),
    };
    Ok(BatteryStatus {
        level,
        level_flags: 0,
        status: status_byte,
        charging: matches!(status_byte, status::RECHARGING | status::SLOW_RECHARGE),
        external_power: matches!(
            status_byte,
            status::RECHARGING | status::ALMOST_FULL | status::FULL | status::SLOW_RECHARGE
        ),
    })
}

/// Decode a `[level, level_flags, status, ...]` payload.
pub fn parse(reply: &[u8]) -> Result<BatteryStatus, HidppError> {
    if reply.len() < 3 {
        return Err(HidppError::Short);
    }
    let level = reply[0];
    if level > 100 {
        return Err(HidppError::Short);
    }
    let status_byte = reply[2];
    Ok(BatteryStatus {
        level: (level > 0).then_some(level),
        level_flags: reply[1],
        status: status_byte,
        charging: matches!(status_byte, status::RECHARGING | status::SLOW_RECHARGE),
        external_power: matches!(
            status_byte,
            status::RECHARGING | status::ALMOST_FULL | status::FULL | status::SLOW_RECHARGE
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_on_external_power_is_not_charging() {
        let battery = parse(&[100, 8, status::FULL, 0]).unwrap();
        assert_eq!(battery.level, Some(100));
        assert!(!battery.charging);
        assert!(battery.external_power);
    }

    #[test]
    fn recharging_is_charging_and_on_power() {
        let battery = parse(&[42, 4, status::RECHARGING, 0]).unwrap();
        assert_eq!(battery.level, Some(42));
        assert!(battery.charging);
        assert!(battery.external_power);
    }

    #[test]
    fn discharging_is_neither() {
        let battery = parse(&[77, 8, status::DISCHARGING, 0]).unwrap();
        assert!(!battery.charging);
        assert!(!battery.external_power);
    }

    #[test]
    fn zero_level_is_unknown_and_reported_as_none() {
        assert_eq!(parse(&[0, 0, 0, 0]).unwrap().level, None);
    }

    #[test]
    fn out_of_range_level_and_short_reply_are_rejected() {
        assert_eq!(parse(&[101, 8, 0, 0]), Err(HidppError::Short));
        assert_eq!(parse(&[50, 8]), Err(HidppError::Short));
    }

    #[test]
    fn fault_states_are_flagged() {
        assert!(parse(&[50, 8, status::INVALID, 0]).unwrap().faulty());
        assert!(parse(&[50, 8, status::THERMAL_ERROR, 0]).unwrap().faulty());
    }
}
