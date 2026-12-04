//! Pure cross-device safety guards.
//!
//! Guards are core policy because they combine a sensor reading with the state
//! of a control, but the keys and values they write are module-defined. Each
//! function is a pure decision: it either returns the change to apply or
//! `None` when no action is needed.
//!
//! The returned [`TargetedChange`] names the device and keeps the module
//! setting key plain, so it can be passed straight to
//! `ModuleHandle::apply(device, change)`.

use charlotte_device_core::{Change, Value};

use crate::device::{DeviceKey, TargetedChange};

/// Setting key for manual fan speed, in RPM.
pub const FAN_RPM_KEY: &str = "fan.rpm";

/// Setting key for the performance mode.
pub const PERF_MODE_KEY: &str = "perf.mode";

/// Performance mode the weak-charger guard falls back to.
pub const SAFE_PERF_MODE: &str = "balanced";

/// Full fan speed when the device is hot and the fan is manual.
///
/// Triggers only when `manual_rpm` is `Some` (the fan is not in firmware Auto)
/// and `temp_c >= threshold_c` (the threshold is inclusive). Returns `None`
/// when the fan is automatic, when the temperature is below the threshold, or
/// when it is already running at or above `max_rpm`.
#[must_use]
pub fn fan_guard(
    temp_c: f64,
    threshold_c: f64,
    manual_rpm: Option<i64>,
    max_rpm: i64,
    device: &DeviceKey,
) -> Option<TargetedChange> {
    let current = manual_rpm?;
    if temp_c < threshold_c || current >= max_rpm {
        return None;
    }
    Some(TargetedChange {
        device: device.clone(),
        change: Change {
            key: FAN_RPM_KEY.to_owned(),
            value: Value::Int(max_rpm),
        },
    })
}

/// Cap the performance mode while running on USB-C power.
///
/// USB-C chargers on the laptop deliver less power than the barrel adapter, so
/// an aggressive mode can drain the battery or trip the charger. The guard
/// triggers only when `on_usb_c` is true and the mode is not already one of the
/// safe modes (`balanced`, `quiet`, or `silent`, case-insensitive).
#[must_use]
pub fn weak_charger_guard(
    profile_perf_mode: &str,
    on_usb_c: bool,
    device: &DeviceKey,
) -> Option<TargetedChange> {
    if !on_usb_c || is_safe_mode(profile_perf_mode) {
        return None;
    }
    Some(TargetedChange {
        device: device.clone(),
        change: Change {
            key: PERF_MODE_KEY.to_owned(),
            value: Value::from(SAFE_PERF_MODE),
        },
    })
}

fn is_safe_mode(mode: &str) -> bool {
    ["balanced", "quiet", "silent"]
        .iter()
        .any(|safe| mode.eq_ignore_ascii_case(safe))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device() -> DeviceKey {
        DeviceKey::new("razer-laptop", "SN-1").expect("device")
    }

    #[test]
    fn fan_guard_triggers_on_manual_hot() {
        let change = fan_guard(90.0, 85.0, Some(3500), 5000, &device()).expect("trigger");
        assert_eq!(change.device, device());
        assert_eq!(change.change.key, FAN_RPM_KEY);
        assert_eq!(change.change.value, Value::Int(5000));
    }

    #[test]
    fn fan_guard_uses_inclusive_threshold() {
        assert!(fan_guard(85.0, 85.0, Some(3500), 5000, &device()).is_some());
        assert!(fan_guard(84.9, 85.0, Some(3500), 5000, &device()).is_none());
    }

    #[test]
    fn fan_guard_noop_when_auto_below_threshold_or_full() {
        assert!(fan_guard(90.0, 85.0, None, 5000, &device()).is_none());
        assert!(fan_guard(70.0, 85.0, Some(3500), 5000, &device()).is_none());
        assert!(fan_guard(90.0, 85.0, Some(5000), 5000, &device()).is_none());
    }

    #[test]
    fn weak_charger_guard_caps_aggressive_mode() {
        let change = weak_charger_guard("performance", true, &device()).expect("trigger");
        assert_eq!(change.device, device());
        assert_eq!(change.change.key, PERF_MODE_KEY);
        assert_eq!(change.change.value, Value::from(SAFE_PERF_MODE));
    }

    #[test]
    fn weak_charger_guard_noop_when_not_on_usb_c_or_already_safe() {
        assert!(weak_charger_guard("performance", false, &device()).is_none());
        assert!(weak_charger_guard("Balanced", true, &device()).is_none());
        assert!(weak_charger_guard("quiet", true, &device()).is_none());
        assert!(weak_charger_guard("SILENT", true, &device()).is_none());
    }
}
