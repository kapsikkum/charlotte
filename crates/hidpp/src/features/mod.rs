//! Feature wrappers for HID++ 2.0.
//!
//! Each module owns one feature id and its payload layout. Functions take a
//! [`crate::Device`] so they can resolve the feature and send requests, but the
//! parse/encode helpers are free functions that take plain byte slices. That
//! keeps every layout testable without hardware.

pub mod battery;
pub mod controls;
pub mod dpi;
pub mod firmware;
pub mod legacy_led;
pub mod lighting;
pub mod name;
pub mod onboard;
pub mod perkey;
pub mod report_rate;

/// `DEVICE_FW_VERSION`.
pub const FEATURE_FIRMWARE: u16 = 0x0003;
/// `DEVICE_NAME`.
pub const FEATURE_NAME: u16 = 0x0005;
/// `UNIFIED_BATTERY`.
pub const FEATURE_BATTERY: u16 = 0x1004;
/// `BATTERY_STATUS` (legacy battery source, event layout only here).
pub const FEATURE_BATTERY_LEGACY: u16 = 0x1000;
/// `WIRELESS_DEVICE_STATUS` (event-only reconnection broadcast).
pub const FEATURE_WIRELESS_STATUS: u16 = 0x1d4b;
/// `LED_CONTROL` (legacy, monochrome).
pub const FEATURE_LEGACY_LED: u16 = 0x1300;
/// `REPORT_RATE`.
pub const FEATURE_REPORT_RATE: u16 = 0x1814;
/// `REPROG_CONTROLS_V4`.
pub const FEATURE_CONTROLS: u16 = 0x1b04;
/// `ADJUSTABLE_DPI`.
pub const FEATURE_DPI: u16 = 0x2201;
/// `COLOR_LED_EFFECTS`.
pub const FEATURE_LED_EFFECTS: u16 = 0x8070;
/// `PER_KEY_LIGHTING` (legacy per-key RGB; addressable by HID usage).
pub const FEATURE_PER_KEY_LIGHTING: u16 = 0x8080;
/// Onboard profiles, button bindings and macros.
pub const FEATURE_ONBOARD: u16 = 0x8100;
