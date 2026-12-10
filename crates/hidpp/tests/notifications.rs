//! Notification-reading tests against a scripted transport. No HID node.
//!
//! Frames are built from the public layouts: software ID 0 marks a
//! notification, the high nibble is the event function id.

use std::collections::VecDeque;

use charlotte_codecs::hidpp::Report;
use charlotte_hidpp::features::battery::{self, BatteryStatus};
use charlotte_hidpp::notifications::{self, Notification, WirelessStatus};
use charlotte_hidpp::{Device, HidppError, HidppTransport};

const DEV: u8 = 0xff;
// Feature indexes the scripted getFeature replies assign.
const IDX_BATTERY: u8 = 4;
const IDX_LEGACY_BATTERY: u8 = 5;
const IDX_WIRELESS: u8 = 6;
const IDX_CONTROLS: u8 = 7;

type ScriptedRequest = (Vec<u8>, Result<Vec<u8>, HidppError>);

struct Fake {
    requests: VecDeque<ScriptedRequest>,
    inbox: VecDeque<Vec<u8>>,
}

impl Fake {
    fn new(requests: Vec<ScriptedRequest>, inbox: Vec<Vec<u8>>) -> Self {
        Self {
            requests: requests.into(),
            inbox: inbox.into(),
        }
    }
}

impl HidppTransport for Fake {
    fn request(&mut self, report: &[u8], _timeout_ms: i32) -> Result<Vec<u8>, HidppError> {
        let (expected, reply) = self.requests.pop_front().expect("scripted request");
        assert_eq!(report, expected.as_slice(), "unexpected request frame");
        reply
    }

    fn next_report(&mut self, _device_index: u8, _timeout_ms: i32) -> Result<Vec<u8>, HidppError> {
        self.inbox.pop_front().ok_or(HidppError::NoReply)
    }
}

fn frame(device: u8, feature: u8, function: u8, software: u8, params: &[u8]) -> Vec<u8> {
    Report::new(device, feature, function, software, params)
        .expect("frame")
        .encode()
}

/// Script one `IRoot.getFeature` round trip (software ids run from 1 in
/// call order, so callers pass the id the device will use next).
fn resolve(sw: u8, feature_id: u16, index: u8) -> (Vec<u8>, Result<Vec<u8>, HidppError>) {
    let hi = (feature_id >> 8) as u8;
    let lo = feature_id as u8;
    (
        frame(DEV, 0, 0, sw, &[hi, lo]),
        Ok(frame(DEV, 0, 0, sw, &[index, 0, 1])),
    )
}

fn battery_notification() -> Vec<u8> {
    frame(DEV, IDX_BATTERY, 0, 0, &[87, 8, 3])
}

fn expected_battery() -> Notification {
    Notification::Battery(BatteryStatus {
        level: Some(87),
        level_flags: 8,
        status: 3,
        charging: false,
        external_power: true,
    })
}

#[test]
fn unified_battery_notification_decodes() {
    let fake = Fake::new(
        vec![resolve(1, 0x1004, IDX_BATTERY)],
        vec![battery_notification()],
    );
    let mut device = Device::at(fake, DEV);
    assert!(device.feature(0x1004).is_some());
    assert_eq!(
        device.next_notification(100).expect("read"),
        Some(expected_battery())
    );
}

#[test]
fn legacy_battery_notification_decodes() {
    let fake = Fake::new(
        vec![resolve(1, 0x1000, IDX_LEGACY_BATTERY)],
        vec![frame(DEV, IDX_LEGACY_BATTERY, 0, 0, &[54, 20, 1])],
    );
    let mut device = Device::at(fake, DEV);
    assert!(device.feature(0x1000).is_some());
    assert_eq!(
        device.next_notification(100).expect("read"),
        Some(Notification::LegacyBattery(BatteryStatus {
            level: Some(54),
            level_flags: 0,
            status: 1,
            charging: true,
            external_power: true,
        }))
    );
}

#[test]
fn legacy_battery_zero_readings_follow_the_documented_rules() {
    // Discharging at 0 is a real empty reading; full at 0 is 100 %; zero in
    // any other state is unknown. Out-of-range level/status fails closed.
    assert_eq!(battery::parse_legacy(&[0, 10, 0]).unwrap().level, Some(0));
    assert_eq!(battery::parse_legacy(&[0, 10, 3]).unwrap().level, Some(100));
    assert_eq!(battery::parse_legacy(&[0, 10, 1]).unwrap().level, None);
    assert_eq!(battery::parse_legacy(&[101, 10, 0]), Err(HidppError::Short));
    assert_eq!(battery::parse_legacy(&[50, 10, 8]), Err(HidppError::Short));
    assert_eq!(battery::parse_legacy(&[50, 10]), Err(HidppError::Short));
}

#[test]
fn wireless_notification_decodes() {
    let fake = Fake::new(
        vec![resolve(1, 0x1d4b, IDX_WIRELESS)],
        vec![frame(DEV, IDX_WIRELESS, 0, 0, &[1, 1, 1])],
    );
    let mut device = Device::at(fake, DEV);
    assert!(device.feature(0x1d4b).is_some());
    assert_eq!(
        device.next_notification(100).expect("read"),
        Some(Notification::Wireless(WirelessStatus {
            status: 1,
            request: 1,
            reason: 1,
        }))
    );
}

#[test]
fn diverted_buttons_notification_decodes() {
    let params = [0x00, 0x56, 0x00, 0x00, 0x00, 0x5a, 0x00, 0x00];
    let fake = Fake::new(
        vec![resolve(1, 0x1b04, IDX_CONTROLS)],
        vec![frame(DEV, IDX_CONTROLS, 0, 0, &params)],
    );
    let mut device = Device::at(fake, DEV);
    assert!(device.feature(0x1b04).is_some());
    assert_eq!(
        device.next_notification(100).expect("read"),
        Some(Notification::DivertedButtons([0x56, 0, 0x5a, 0]))
    );
}

#[test]
fn no_notification_is_a_timeout_not_an_error() {
    let fake = Fake::new(vec![resolve(1, 0x1004, IDX_BATTERY)], vec![]);
    let mut device = Device::at(fake, DEV);
    assert!(device.feature(0x1004).is_some());
    assert_eq!(device.next_notification(100).expect("read"), None);
    assert_eq!(device.next_notification(0).expect("poll"), None);
}

#[test]
fn replies_foreign_and_error_frames_are_skipped_until_a_notification() {
    let inbox = vec![
        // A reply shape (non-zero software id), not a notification.
        frame(DEV, IDX_BATTERY, 1, 9, &[50, 4, 0]),
        // Another device's notification.
        frame(0x01, IDX_BATTERY, 0, 0, &[10, 8, 0]),
        // Error-reply shape for this device.
        frame(DEV, 0xff, 0, 0, &[IDX_BATTERY, 0x00, 0x05]),
        battery_notification(),
    ];
    let fake = Fake::new(vec![resolve(1, 0x1004, IDX_BATTERY)], inbox);
    let mut device = Device::at(fake, DEV);
    assert!(device.feature(0x1004).is_some());
    assert_eq!(
        device.next_notification(100).expect("read"),
        Some(expected_battery())
    );
}

#[test]
fn unknown_feature_and_unmodelled_event_functions_are_ignored() {
    // An unknown feature index triggers resolution of every
    // notification-capable feature (software ids 1..=4 here).
    let requests = vec![
        resolve(1, 0x1004, IDX_BATTERY),
        resolve(2, 0x1000, IDX_LEGACY_BATTERY),
        resolve(3, 0x1d4b, IDX_WIRELESS),
        resolve(4, 0x1b04, IDX_CONTROLS),
    ];
    let inbox = vec![
        frame(DEV, 9, 0, 0, &[1, 2, 3]),
        // Event fn 3 on the battery feature has no decoded layout.
        frame(DEV, IDX_BATTERY, 3, 0, &[87, 8, 3]),
    ];
    let fake = Fake::new(requests, inbox);
    let mut device = Device::at(fake, DEV);
    assert_eq!(device.next_notification(100).expect("read"), None);
}

#[test]
fn malformed_battery_notification_fails_closed() {
    let fake = Fake::new(
        vec![resolve(1, 0x1004, IDX_BATTERY)],
        vec![
            frame(DEV, IDX_BATTERY, 0, 0, &[200, 8, 3]),
            frame(DEV, IDX_BATTERY, 0, 0, &[87, 8, 9]),
        ],
    );
    let mut device = Device::at(fake, DEV);
    assert!(device.feature(0x1004).is_some());
    assert_eq!(device.next_notification(100).expect("read"), None);
}

#[test]
fn notification_interleaved_with_a_reply_is_stashed_not_dropped() {
    // The transport hands us the battery notification as the first frame
    // after our getFeature write; the real reply follows via next_report.
    let get_feature_reply = frame(DEV, 0, 0, 1, &[IDX_BATTERY, 0, 1]);
    let (expected_request, _) = resolve(1, 0x1004, IDX_BATTERY);
    let fake = Fake::new(
        vec![(expected_request, Ok(battery_notification()))],
        vec![get_feature_reply],
    );
    let mut device = Device::at(fake, DEV);
    assert!(device.feature(0x1004).is_some(), "resolution must skip it");
    // Served from the stash: no transport read is needed, so even a
    // zero-timeout poll returns it.
    assert_eq!(
        device.next_notification(0).expect("stashed"),
        Some(expected_battery())
    );
}

#[test]
fn classify_rejects_undecoded_combinations() {
    assert_eq!(notifications::classify(0x1004, 1, &[87, 8, 3]), None);
    assert_eq!(notifications::classify(0x1d4b, 1, &[1, 1, 1]), None);
    assert_eq!(notifications::classify(0x1b04, 0, &[0, 1, 2]), None);
    assert_eq!(notifications::classify(0x2201, 0, &[87, 8, 3]), None);
    assert_eq!(
        notifications::classify(0x1004, 0, &[87, 8, 7]),
        Some(Notification::Battery(BatteryStatus {
            level: Some(87),
            level_flags: 8,
            status: 7,
            charging: false,
            external_power: false,
        }))
    );
}
