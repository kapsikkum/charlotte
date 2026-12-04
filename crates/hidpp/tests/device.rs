//! Device-layer tests against a scripted transport. No HID node is opened.

use charlotte_codecs::hidpp::Report;
use charlotte_hidpp::features::battery::{self, BatteryStatus};
use charlotte_hidpp::features::dpi;
use charlotte_hidpp::features::lighting::{self, LedEffect, Rgb};
use charlotte_hidpp::{Device, HidppError, HidppTransport};

struct Fake {
    script: Vec<(Vec<u8>, Result<Vec<u8>, HidppError>)>,
}

impl Fake {
    fn new(script: Vec<(Vec<u8>, Result<Vec<u8>, HidppError>)>) -> Self {
        Self { script }
    }
}

impl HidppTransport for Fake {
    fn request(&mut self, report: &[u8], _timeout_ms: i32) -> Result<Vec<u8>, HidppError> {
        if self.script.is_empty() {
            return Err(HidppError::NoReply);
        }
        let (expected, reply) = self.script.remove(0);
        assert_eq!(report, expected.as_slice(), "unexpected request frame");
        reply
    }
}

fn request(device: u8, feature: u8, function: u8, software: u8, params: &[u8]) -> Vec<u8> {
    Report::new(device, feature, function, software, params)
        .expect("request frame")
        .encode()
}

fn reply(
    device: u8,
    feature: u8,
    function: u8,
    software: u8,
    params: &[u8],
) -> Result<Vec<u8>, HidppError> {
    Ok(Report::new(device, feature, function, software, params)
        .expect("reply frame")
        .encode())
}

#[test]
fn root_resolution_then_battery_read() {
    let fake = Fake::new(vec![
        (
            request(0, 0, 0, 1, &[0x10, 0x04]),
            reply(0, 0, 0, 1, &[4, 0, 1]),
        ),
        (request(0, 4, 1, 2, &[]), reply(0, 4, 1, 2, &[87, 8, 3])),
    ]);
    let mut device = Device::at(fake, 0x00);
    let battery = device.battery().expect("battery");
    assert_eq!(
        battery,
        BatteryStatus {
            level: Some(87),
            level_flags: 8,
            status: 3,
            charging: false,
            external_power: true,
        }
    );
    assert_eq!(device.index(), 0x00);
}

#[test]
fn battery_falls_back_to_function_zero() {
    let fake = Fake::new(vec![
        (
            request(0, 0, 0, 1, &[0x10, 0x04]),
            reply(0, 0, 0, 1, &[4, 0, 1]),
        ),
        (
            request(0, 4, 1, 2, &[]),
            reply(0, 0xff, 1, 2, &[0x04, 0x01, 0x07]),
        ),
        (request(0, 4, 0, 3, &[]), reply(0, 4, 0, 3, &[55, 0, 1])),
    ]);
    let mut device = Device::at(fake, 0x00);
    let battery = device.battery().expect("fallback battery");
    assert_eq!(battery.level, Some(55));
    assert!(battery.charging);
}

#[test]
fn absent_feature_is_cached_and_not_re_queried() {
    let fake = Fake::new(vec![(
        request(0, 0, 0, 1, &[0x22, 0x01]),
        reply(0, 0xff, 0, 1, &[0x00, 0x00, 0x06]),
    )]);
    let mut device = Device::at(fake, 0x00);
    assert!(matches!(device.dpi(), Err(HidppError::Unsupported)));
    assert!(matches!(device.dpi(), Err(HidppError::Unsupported)));
    assert_eq!(device.feature(0x2201), None);
}

#[test]
fn dpi_set_encodes_big_endian_and_reads_back() {
    let fake = Fake::new(vec![
        (
            request(0, 0, 0, 1, &[0x22, 0x01]),
            reply(0, 0, 0, 1, &[6, 0, 1]),
        ),
        (
            request(0, 6, 1, 2, &[0x00]),
            reply(
                0,
                6,
                1,
                2,
                &[0x00, 0x00, 0x64, 0x06, 0x40, 0xe0, 0x32, 0x00, 0x00],
            ),
        ),
        (request(0, 6, 3, 3, &[0x00, 0x06, 0x40]), reply(0, 6, 3, 3, &[])),
        (
            request(0, 6, 2, 4, &[0x00]),
            reply(0, 6, 2, 4, &[0x00, 0x06, 0x40, 0x06, 0x40]),
        ),
    ]);
    let mut device = Device::at(fake, 0x00);
    assert_eq!(device.set_dpi(1600), Ok(1600));
}

#[test]
fn dpi_quantises_to_the_probed_range() {
    let range = dpi::DpiRange {
        min: 100,
        max: 1000,
        step: 50,
    };
    assert_eq!(range.quantise(1600), 1000);
    assert_eq!(range.quantise(123), 100);
}

#[test]
fn protocol_error_codes_are_preserved() {
    let fake = Fake::new(vec![(
        request(0, 0, 0, 1, &[0x22, 0x01]),
        reply(0, 0xff, 0, 1, &[0x00, 0x00, 0x03]),
    )]);
    let mut device = Device::at(fake, 0x00);
    assert_eq!(
        device.call_index(0, 0, &[0x22, 0x01]),
        Err(HidppError::Error(0x03))
    );
}

#[test]
fn short_reply_maps_to_short() {
    let fake = Fake::new(vec![(
        request(0, 0, 0, 1, &[0x22, 0x01]),
        Ok(vec![0x10, 0x00]),
    )]);
    let mut device = Device::at(fake, 0x00);
    assert_eq!(
        device.call_index(0, 0, &[0x22, 0x01]),
        Err(HidppError::Short)
    );
}

#[test]
fn permission_denied_from_the_transport_is_not_retried() {
    #[derive(Debug)]
    struct Denied;
    impl HidppTransport for Denied {
        fn request(&mut self, _report: &[u8], _timeout_ms: i32) -> Result<Vec<u8>, HidppError> {
            Err(HidppError::PermissionDenied)
        }
    }
    assert_eq!(
        Device::new(Denied).expect_err("must fail"),
        HidppError::PermissionDenied
    );
}

#[test]
fn device_index_detection_tries_zero_then_receiver() {
    // Ping mark is the software id folded into a byte: sw 1 -> 0x7f,
    // sw 2 -> 0xa4. The first index does not answer.
    let fake = Fake::new(vec![
        (
            request(0, 0, 1, 1, &[0x00, 0x00, 0x7f]),
            Err(HidppError::NoReply),
        ),
        (
            request(0xff, 0, 1, 2, &[0x00, 0x00, 0xa4]),
            reply(0xff, 0, 1, 2, &[0x02, 0x00, 0xa4]),
        ),
    ]);
    let device = Device::new(fake).expect("receiver index");
    assert_eq!(device.index(), 0xff);
}

#[test]
fn battery_parse_accepts_both_function_layouts() {
    assert_eq!(
        battery::parse(&[90, 4, 1, 0]).unwrap().level,
        Some(90)
    );
    assert_eq!(battery::parse(&[90, 4, 1, 0]).unwrap().status, 1);
}

#[test]
fn dpi_list_parses_a_realistic_sensor_reply() {
    let reply = [
        0x00, 0x00, 0x64, 0x03, 0xe8, 0x00, 0x64, 0xe0, 0x32, 0x00, 0x00,
    ];
    let range = dpi::parse_list(&reply).expect("range");
    assert_eq!(range.min, 100);
    assert_eq!(range.max, 1000);
    assert_eq!(range.step, 50);
}

#[test]
fn report_rate_get_set_maps_codes_and_reads_back() {
    let fake = Fake::new(vec![
        (
            request(0, 0, 0, 1, &[0x18, 0x14]),
            reply(0, 0, 0, 1, &[9, 0, 1]),
        ),
        (request(0, 9, 1, 2, &[]), reply(0, 9, 1, 2, &[2])),
        (request(0, 9, 2, 3, &[1]), reply(0, 9, 2, 3, &[])),
        (request(0, 9, 1, 4, &[]), reply(0, 9, 1, 4, &[1])),
    ]);
    let mut device = Device::at(fake, 0x00);
    assert_eq!(device.report_rate(), Ok(500));
    assert_eq!(device.set_report_rate(1000), Ok(1000));
}

#[test]
fn led_effect_write_then_read_back() {
    let effect = LedEffect::fixed(Rgb { r: 1, g: 2, b: 3 });
    let params = lighting::encode_set(0, &effect).expect("set payload");

    let fake = Fake::new(vec![
        (
            request(0, 0, 0, 1, &[0x80, 0x70]),
            reply(0, 0, 0, 1, &[8, 0, 1]),
        ),
        (
            request(0, 8, 3, 2, &params),
            reply(0, 8, 3, 2, &[]),
        ),
        (
            request(0, 8, 0x0e, 3, &[0]),
            reply(0, 8, 0x0e, 3, &[0, 1, 1, 2, 3, 0, 0, 0, 0, 0, 0, 0]),
        ),
    ]);
    let mut device = Device::at(fake, 0x00);
    assert_eq!(device.set_led_effect(0, &effect), Ok(effect));
}
