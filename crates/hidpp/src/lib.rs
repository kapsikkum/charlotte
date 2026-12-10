//! HID++ 2.0 device layer for Logitech receivers and directly attached devices.
//!
//! This crate owns framing policy and feature semantics, not HID I/O. A
//! [`HidppTransport`] supplies one request/response round trip; production code
//! uses [`charlotte_hid::Handle`], tests use a scripted fake.
//!
//! The layer is deliberately conservative. A feature is exposed only after
//! `IRoot.getFeature` answers and the wrapper's first read parses. A device with
//! no table entry in [`descriptor`] is described by its probed features alone,
//! with a generic wireframe and no invented DPI range or report-rate list.
//!
//! Framing lives in [`charlotte_codecs::hidpp`]. The only format this crate
//! adds is the per-feature payload layout, documented on each
//! [`features`] module.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod descriptor;
pub mod device;
mod error;
pub mod features;
pub mod notifications;
mod transport;

pub use device::{Device, FeatureInfo};
pub use error::HidppError;
pub use notifications::{Notification, WirelessStatus};
pub use transport::HidppTransport;

/// Feature id constants, re-exported for callers that log or match on them.
pub use features::{
    FEATURE_BATTERY, FEATURE_BATTERY_LEGACY, FEATURE_CONTROLS, FEATURE_DPI, FEATURE_FIRMWARE,
    FEATURE_LED_EFFECTS, FEATURE_LEGACY_LED, FEATURE_NAME, FEATURE_ONBOARD,
    FEATURE_PER_KEY_LIGHTING, FEATURE_REPORT_RATE, FEATURE_WIRELESS_STATUS,
};
