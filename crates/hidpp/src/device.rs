//! Device handle, index detection, and feature resolution.
//!
//! A [`Device`] owns one transport and one HID++ device index. Every feature
//! access goes through `IRoot.getFeature` (feature `0x0000`, function `0`) once;
//! the resulting feature index is cached for the life of the handle.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use charlotte_codecs::hidpp::{DEVICE_INDEX_RECEIVER, Report};

use crate::HidppError;
use crate::HidppTransport;
use crate::features;

/// Feature id of `IRoot`.
pub const FEATURE_ROOT: u16 = 0x0000;

/// Default timeout for one feature request, in milliseconds.
pub const FEATURE_TIMEOUT_MS: i32 = 1000;

/// Timeout used for the root ping during index detection, in milliseconds.
pub const PING_TIMEOUT_MS: i32 = 250;

/// Most unrelated frames one request skips before giving up, so a flood of
/// traffic from another program cannot keep a call spinning.
const MAX_SKIPPED_FRAMES: usize = 64;

/// One resolved HID++ 2.0 feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureInfo {
    /// Feature index on this device, used in byte 2 of every report.
    pub index: u8,
    /// Feature type/flags byte from `getFeature`.
    pub kind: u8,
    /// Feature version byte from `getFeature`.
    pub version: u8,
}

/// An open HID++ 2.0 device.
#[derive(Debug)]
pub struct Device<T: HidppTransport> {
    transport: T,
    index: u8,
    features: BTreeMap<u16, Option<FeatureInfo>>,
    software_id: u8,
    timeout_ms: i32,
}

impl<T: HidppTransport> Device<T> {
    /// Detect the device index with a root ping and wrap `transport`.
    ///
    /// Directly attached devices answer at `0x00`; receiver-routed devices
    /// answer at `0xff`. The first index that answers wins.
    pub fn new(transport: T) -> Result<Self, HidppError> {
        let mut device = Self::at(transport, 0x00);
        let mut first_error = None;
        for index in [0x00u8, DEVICE_INDEX_RECEIVER] {
            device.index = index;
            device.features.clear();
            match device.ping() {
                Ok(_) => return Ok(device),
                Err(HidppError::PermissionDenied) => return Err(HidppError::PermissionDenied),
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }

        Err(first_error.unwrap_or(HidppError::NoReply))
    }

    /// Wrap a transport with a known device index, skipping detection.
    ///
    /// Used by tests and by callers that already know the index from a receiver
    /// enumeration.
    pub fn at(transport: T, index: u8) -> Self {
        Self {
            transport,
            index,
            features: BTreeMap::new(),
            software_id: 1,
            timeout_ms: FEATURE_TIMEOUT_MS,
        }
    }

    /// The device index used in byte 1 of every report.
    pub const fn index(&self) -> u8 {
        self.index
    }

    /// Override the per-request timeout.
    pub fn set_timeout_ms(&mut self, timeout_ms: i32) {
        self.timeout_ms = timeout_ms;
    }

    /// Root ping (`IRoot` feature 0, function 1).
    ///
    /// Returns the protocol version as `(major, minor)`.
    pub fn ping(&mut self) -> Result<(u8, u8), HidppError> {
        let software_id = self.next_software_id();
        let mark = software_id.wrapping_mul(37).wrapping_add(0x5a);
        let report = Report::new(
            self.index,
            FEATURE_ROOT as u8,
            0x01,
            software_id,
            [0x00, 0x00, mark],
        )
        .map_err(|_| HidppError::Short)?;
        let sent_id = report.id_byte();
        let reply = self.exchange(&report, PING_TIMEOUT_MS, HidppError::NoReply, |reply| {
            reply.feature_index() == 0
                && reply.id_byte() == sent_id
                && reply.params().len() >= 3
                && reply.params()[2] == mark
        })?;
        Ok((reply.params()[0], reply.params()[1]))
    }

    /// Resolve a feature id through `IRoot.getFeature`, caching the answer.
    ///
    /// A feature that answers with index `0`, an error reply, or no reply is
    /// absent. Absence is cached too: HID++ feature maps are static for a
    /// connected device.
    pub fn feature(&mut self, feature_id: u16) -> Option<FeatureInfo> {
        if let Some(cached) = self.features.get(&feature_id) {
            return *cached;
        }
        let resolved = self.resolve_uncached(feature_id);
        self.features.insert(feature_id, resolved);
        resolved
    }

    fn resolve_uncached(&mut self, feature_id: u16) -> Option<FeatureInfo> {
        let params = [(feature_id >> 8) as u8, feature_id as u8];
        let reply = self.call_index(FEATURE_ROOT as u8, 0, &params).ok()?;
        if reply.len() < 3 {
            return None;
        }
        if reply[0] == 0 {
            return None;
        }
        Some(FeatureInfo {
            index: reply[0],
            kind: reply[1],
            version: reply[2],
        })
    }

    /// Call a function on an already-resolved feature index.
    ///
    /// Most callers use [`Device::call`]. This variant is public for diagnostics
    /// and tests that need to see the raw error code without feature resolution
    /// hiding it as `Unsupported`.
    pub fn call_index(
        &mut self,
        feature_index: u8,
        function: u8,
        params: &[u8],
    ) -> Result<Vec<u8>, HidppError> {
        let software_id = self.next_software_id();
        let report = Report::new(self.index, feature_index, function, software_id, params)
            .map_err(|_| HidppError::Short)?;
        let sent_id = report.id_byte();
        let reply = self.exchange(&report, self.timeout_ms, HidppError::Short, |reply| {
            if reply.is_error_reply() {
                // 2.0 error frame: [report, device, 0xff, feature, fn|swid, code].
                // It answers us when it names our feature and our fn|swid.
                reply.id_byte() == feature_index && reply.param(0) == Some(sent_id)
            } else {
                reply.feature_index() == feature_index && reply.id_byte() == sent_id
            }
        })?;
        if reply.is_error_reply() {
            // `params()` starts at the fn|swid byte, so the code is index 1.
            let code = reply.params().get(1).copied().ok_or(HidppError::Short)?;
            return Err(HidppError::from_protocol_byte(code));
        }
        Ok(reply.params().to_vec())
    }

    /// Send `report` and return the frame that answers it.
    ///
    /// A hidraw node hands every report to every open handle, so the frame read
    /// after a write can be a notification, a late reply to an earlier request,
    /// or another program's answer. A frame only counts when `is_reply`
    /// accepts it; everything else is skipped and reading continues until the
    /// timeout. If nothing matching arrives, the error is `mismatch` when some
    /// frame for this device was skipped, [`HidppError::Short`] when one did not
    /// parse, and [`HidppError::NoReply`] otherwise.
    fn exchange(
        &mut self,
        report: &Report,
        timeout_ms: i32,
        mismatch: HidppError,
        is_reply: impl Fn(&Report) -> bool,
    ) -> Result<Report, HidppError> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
        let mut raw = self.transport.request(&report.encode(), timeout_ms)?;
        let mut fallback = HidppError::NoReply;
        for _ in 0..MAX_SKIPPED_FRAMES {
            match Report::parse(&raw) {
                Err(_) => fallback = HidppError::Short,
                Ok(frame) if frame.device_index() != self.index => {}
                Ok(frame) if is_reply(&frame) => return Ok(frame),
                Ok(_) => fallback = mismatch.clone(),
            }
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(i32::MAX as u128) as i32;
            raw = match self.transport.next_report(self.index, remaining) {
                Ok(next) => next,
                Err(HidppError::NoReply) => return Err(fallback),
                Err(error) => return Err(error),
            };
        }
        Err(fallback)
    }

    /// Call a function on a feature id, resolving it first.
    ///
    /// Returns [`HidppError::Unsupported`] when the feature does not exist.
    pub fn call(
        &mut self,
        feature_id: u16,
        function: u8,
        params: &[u8],
    ) -> Result<Vec<u8>, HidppError> {
        let feature = self.feature(feature_id).ok_or(HidppError::Unsupported)?;
        self.call_index(feature.index, function, params)
    }

    fn next_software_id(&mut self) -> u8 {
        let id = self.software_id;
        self.software_id = if self.software_id >= 0x0f {
            1
        } else {
            self.software_id + 1
        };
        id
    }

    // Typed feature accessors. Each one resolves its feature on first use and
    // returns `Unsupported` when the device does not have it.

    /// Firmware entities (`0x0003`).
    pub fn firmware(&mut self) -> Result<Vec<features::firmware::FirmwareEntity>, HidppError> {
        features::firmware::read(self)
    }

    /// Device name (`0x0005`), empty when the device reports none.
    pub fn name(&mut self) -> Result<String, HidppError> {
        features::name::read(self)
    }

    /// Unified battery state (`0x1004`).
    pub fn battery(&mut self) -> Result<features::battery::BatteryStatus, HidppError> {
        features::battery::read(self)
    }

    /// Current report rate in Hz (`0x1814`, function 1).
    pub fn report_rate(&mut self) -> Result<u16, HidppError> {
        features::report_rate::get(self)
    }

    /// Supported report rates in Hz, from the get-list function when available.
    pub fn report_rates(&mut self) -> Result<Vec<u16>, HidppError> {
        features::report_rate::options(self)
    }

    /// Set the report rate in Hz and return what the device reads back.
    pub fn set_report_rate(&mut self, hz: u16) -> Result<u16, HidppError> {
        features::report_rate::set(self, hz)
    }

    /// Current sensor DPI and the range this device reports (`0x2201`).
    pub fn dpi(&mut self) -> Result<features::dpi::DpiState, HidppError> {
        features::dpi::read(self)
    }

    /// Set sensor 0 DPI and return what the device reads back.
    pub fn set_dpi(&mut self, dpi: u16) -> Result<u16, HidppError> {
        features::dpi::set(self, dpi)
    }

    /// Discovered colour-LED zones and their current effects (`0x8070`).
    pub fn led_effects(&mut self) -> Result<features::lighting::LedState, HidppError> {
        features::lighting::read(self)
    }

    /// Write one zone's effect and return the effect the device reads back.
    pub fn set_led_effect(
        &mut self,
        zone: u8,
        effect: &features::lighting::LedEffect,
    ) -> Result<features::lighting::LedEffect, HidppError> {
        features::lighting::set(self, zone, effect)
    }

    /// Probed per-key colours (`0x8080`).
    pub fn per_key(&mut self) -> Result<features::perkey::PerKeyState, HidppError> {
        features::perkey::read(self)
    }

    /// Stage per-key colours, flush, and return the colours read back.
    pub fn set_per_key(
        &mut self,
        updates: &[features::perkey::KeyColor],
    ) -> Result<Vec<features::perkey::KeyColor>, HidppError> {
        features::perkey::set(self, updates)
    }

    /// Legacy LED on/off state (`0x1300`).
    pub fn legacy_led(&mut self) -> Result<bool, HidppError> {
        features::legacy_led::get(self)
    }

    /// Set the legacy LED on/off state and return what the device reads back.
    pub fn set_legacy_led(&mut self, on: bool) -> Result<bool, HidppError> {
        features::legacy_led::set(self, on)
    }

    /// Reprogrammable controls (`0x1b04`).
    pub fn controls(&mut self) -> Result<Vec<features::controls::Control>, HidppError> {
        features::controls::read(self)
    }

    /// Current reporting state of one control (`0x1b04` fn 2).
    pub fn control_reporting(
        &mut self,
        cid: u16,
    ) -> Result<features::controls::Reporting, HidppError> {
        features::controls::reporting(self, cid)
    }

    /// Remap one control to another control's native action (`0x1b04` fn 3)
    /// and return the reporting state read back from the device. Pass the
    /// control's own id (or 0) to restore its default action.
    pub fn set_control_mapping(
        &mut self,
        cid: u16,
        mapped_to: u16,
    ) -> Result<features::controls::Reporting, HidppError> {
        let controls = features::controls::read(self)?;
        features::controls::set_mapped(self, &controls, cid, mapped_to)
    }
}
