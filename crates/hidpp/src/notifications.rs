//! HID++ 2.0 unsolicited notifications.
//!
//! A notification is a report whose software-ID nibble is `0`: replies echo
//! the request's software ID (`1..=0xf`), so `0` marks device-initiated
//! frames. The high nibble is then the event function id for the feature at
//! byte 2. Only layouts certain enough to act on are decoded here; anything
//! else classifies as `None` and the caller keeps waiting:
//!
//! - `0x1004` UNIFIED_BATTERY, event fn 0: same
//!   `[level, level_flags, status]` layout as the fn-1 status read.
//! - `0x1000` BATTERY_STATUS, event fn 0: `[level, next_level, status]`.
//! - `0x1d4b` WIRELESS_DEVICE_STATUS, event fn 0: `[status, request, reason]`
//!   status broadcast (value `1` means the device is reconnecting).
//! - `0x1b04` REPROG_CONTROLS_V4, event fn 0: up to four currently pressed
//!   diverted control ids, big-endian, `0` = empty slot.
//!
//! Raw-X/Y (fn 1), analytics-key (fn 2) and raw-wheel (fn 4) events on
//! `0x1b04` exist only while a control is diverted, which this stack never
//! enables, so they are deliberately not decoded yet.

use crate::features::battery::{self, BatteryStatus};
use crate::features::{
    FEATURE_BATTERY, FEATURE_BATTERY_LEGACY, FEATURE_CONTROLS, FEATURE_WIRELESS_STATUS,
};

/// Features that can send a notification this crate decodes. [`crate::Device`]
/// resolves these lazily so a notification frame can be mapped back to a
/// feature id.
pub const NOTIFICATION_FEATURES: [u16; 4] = [
    FEATURE_BATTERY,
    FEATURE_BATTERY_LEGACY,
    FEATURE_WIRELESS_STATUS,
    FEATURE_CONTROLS,
];

/// One decoded unsolicited notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notification {
    /// `0x1004` UNIFIED_BATTERY status update (event fn 0).
    Battery(BatteryStatus),
    /// `0x1000` BATTERY_STATUS broadcast (event fn 0).
    LegacyBattery(BatteryStatus),
    /// `0x1d4b` WIRELESS_DEVICE_STATUS broadcast (event fn 0).
    Wireless(WirelessStatus),
    /// `0x1b04` diverted-buttons event (event fn 0): the control ids
    /// currently held down, `0` in unused slots.
    DivertedButtons([u16; 4]),
}

/// `0x1d4b` event-fn-0 payload bytes 0..3, kept raw: only `status` `1`
/// (reconnection) is named by public references, the rest are device-defined
/// codes carried through uninterpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WirelessStatus {
    /// Byte 0: `1` = reconnecting; other values are unmodelled.
    pub status: u8,
    /// Byte 1: host action the device requests, device-defined.
    pub request: u8,
    /// Byte 2: broadcast reason, device-defined.
    pub reason: u8,
}

/// Decode one notification payload, or return `None` when the
/// `(feature_id, function_id)` pair is not a decoded event or the payload
/// does not validate. Fail-closed: an unparseable frame is dropped, never
/// surfaced as a guessed value.
pub fn classify(feature_id: u16, function_id: u8, params: &[u8]) -> Option<Notification> {
    match (feature_id, function_id) {
        (FEATURE_BATTERY, 0) => battery::parse(params)
            .ok()
            .filter(|status| status.status <= 7)
            .map(Notification::Battery),
        (FEATURE_BATTERY_LEGACY, 0) => battery::parse_legacy(params)
            .ok()
            .map(Notification::LegacyBattery),
        (FEATURE_WIRELESS_STATUS, 0) => parse_wireless(params).map(Notification::Wireless),
        (FEATURE_CONTROLS, 0) => parse_diverted_buttons(params).map(Notification::DivertedButtons),
        _ => None,
    }
}

fn parse_wireless(params: &[u8]) -> Option<WirelessStatus> {
    let bytes = params.get(..3)?;
    Some(WirelessStatus {
        status: bytes[0],
        request: bytes[1],
        reason: bytes[2],
    })
}

fn parse_diverted_buttons(params: &[u8]) -> Option<[u16; 4]> {
    let bytes = params.get(..8)?;
    let mut slots = [0u16; 4];
    for (index, slot) in slots.iter_mut().enumerate() {
        *slot = u16::from_be_bytes([bytes[index * 2], bytes[index * 2 + 1]]);
    }
    Some(slots)
}
