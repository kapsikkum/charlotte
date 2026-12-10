//! Device-layer tests against a scripted transport. No HID node is opened.

use charlotte_codecs::hidpp::Report;
use charlotte_hidpp::features::battery::{self, BatteryStatus};
use charlotte_hidpp::features::dpi;
use charlotte_hidpp::features::lighting::{self, LedEffect, Rgb};
use charlotte_hidpp::{Device, HidppError, HidppTransport};

type Script = Vec<(Vec<u8>, Result<Vec<u8>, HidppError>)>;

struct Fake {
    script: Script,
}

impl Fake {
    fn new(script: Script) -> Self {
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
            reply(0, 0xff, 0, 4, &[0x12, 0x01, 0x07]),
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
        reply(0, 0xff, 0, 0, &[0x01, 0x00, 0x06]),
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
        (
            request(0, 6, 3, 3, &[0x00, 0x06, 0x40]),
            reply(0, 6, 3, 3, &[]),
        ),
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
        reply(0, 0xff, 0, 0, &[0x01, 0x03, 0x00]),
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
    assert_eq!(battery::parse(&[90, 4, 1, 0]).unwrap().level, Some(90));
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
        (request(0, 9, 0, 3, &[]), reply(0, 9, 0, 3, &[0x0f])),
        (request(0, 9, 2, 4, &[1]), reply(0, 9, 2, 4, &[])),
        (request(0, 9, 1, 5, &[]), reply(0, 9, 1, 5, &[1])),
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
            request(0, 8, 1, 2, &[0]),
            reply(0, 8, 1, 2, &[0, 0, 1, 3, 1]),
        ),
        (request(0, 8, 3, 3, &params), reply(0, 8, 3, 3, &[])),
        (
            request(0, 8, 0x0e, 4, &[0]),
            reply(0, 8, 0x0e, 4, &[0, 1, 1, 2, 3, 0, 0, 0, 0, 0, 0, 0]),
        ),
    ]);
    let mut device = Device::at(fake, 0x00);
    assert_eq!(device.set_led_effect(0, &effect), Ok(effect));
}

// ---------------------------------------------------------------------------
// Replies must answer *this* request.
//
// A hidraw node delivers every report to every open handle, so the frame read
// after a write can belong to another program (a game under Wine, Solaar, a
// second Charlotte). The frames below were captured from a G502 HERO over
// `/dev/hidraw*`, device index 0xff, feature 0x2201 at index 0x0a.
// ---------------------------------------------------------------------------

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex"))
        .collect()
}

/// Real reply to somebody else's `IRoot.getFeature(0x0003)`, software id 0xE.
const FOREIGN_ROOT_REPLY: &str = "11ff000e03000200000000000000000000000000";
/// Real `getSensorDpi` reply (2400 current, 1000 default) for software id 5.
const STALE_DPI_REPLY_SWID5: &str = "11ff0a2500096003e80000000000000000000000";

/// One request, answered by a queue of frames the device layer may read.
struct Queued {
    script: Vec<(Vec<u8>, Vec<Vec<u8>>)>,
    pending: Vec<Vec<u8>>,
}

impl Queued {
    fn new(script: Vec<(Vec<u8>, Vec<Vec<u8>>)>) -> Self {
        Self {
            script,
            pending: Vec::new(),
        }
    }
}

impl HidppTransport for Queued {
    fn request(&mut self, report: &[u8], _timeout_ms: i32) -> Result<Vec<u8>, HidppError> {
        if self.script.is_empty() {
            return Err(HidppError::NoReply);
        }
        let (expected, mut frames) = self.script.remove(0);
        assert_eq!(report, expected.as_slice(), "unexpected request frame");
        let first = frames.remove(0);
        self.pending = frames;
        Ok(first)
    }

    fn next_report(&mut self, _device_index: u8, _timeout_ms: i32) -> Result<Vec<u8>, HidppError> {
        if self.pending.is_empty() {
            Err(HidppError::NoReply)
        } else {
            Ok(self.pending.remove(0))
        }
    }
}

#[test]
fn frames_from_other_programs_are_skipped_until_our_reply() {
    // Our request is software id 1; the foreign root reply and a stale reply
    // (software id 5) arrive first.
    let ours = hex("11ff0a2100096003e80000000000000000000000");
    let transport = Queued::new(vec![(
        request(0xff, 0x0a, 2, 1, &[0]),
        vec![
            hex(FOREIGN_ROOT_REPLY),
            hex(STALE_DPI_REPLY_SWID5),
            ours.clone(),
        ],
    )]);
    let mut device = Device::at(transport, 0xff);
    let params = device.call_index(0x0a, 2, &[0]).expect("our reply");
    let expected = Report::parse(&ours).expect("frame");
    assert_eq!(params, expected.params());
    assert_eq!(
        charlotte_hidpp::features::dpi::parse_dpi(&params),
        Ok((2400, 1000))
    );
}

#[test]
fn only_unrelated_frames_is_a_mismatch_not_a_wrong_answer() {
    let transport = Queued::new(vec![(
        request(0xff, 0x0a, 2, 1, &[0]),
        vec![hex(FOREIGN_ROOT_REPLY), hex(STALE_DPI_REPLY_SWID5)],
    )]);
    let mut device = Device::at(transport, 0xff);
    assert_eq!(
        device.call_index(0x0a, 2, &[0]),
        Err(HidppError::Short),
        "frames that do not answer us must never be returned as the answer"
    );
}

#[test]
fn another_programs_error_frame_is_skipped() {
    // Error frame for feature 0x07 / fn|swid 0x2e (not ours), then our reply.
    let foreign_error = hex("11ffff072e02000000000000000000000000000000")
        .into_iter()
        .take(20)
        .collect::<Vec<u8>>();
    let ours = hex("11ff0a2100096003e80000000000000000000000");
    let transport = Queued::new(vec![(
        request(0xff, 0x0a, 2, 1, &[0]),
        vec![foreign_error, ours],
    )]);
    let mut device = Device::at(transport, 0xff);
    assert!(device.call_index(0x0a, 2, &[0]).is_ok());
}

#[test]
fn our_own_error_frame_is_still_reported() {
    // [report, device, 0xff, feature 0x0a, fn|swid 0x21, code 0x05].
    let ours = hex("11ffff0a2105000000000000000000000000000000")
        .into_iter()
        .take(20)
        .collect::<Vec<u8>>();
    let transport = Queued::new(vec![(
        request(0xff, 0x0a, 2, 1, &[0]),
        vec![hex(FOREIGN_ROOT_REPLY), ours],
    )]);
    let mut device = Device::at(transport, 0xff);
    assert_eq!(
        device.call_index(0x0a, 2, &[0]),
        Err(HidppError::from_protocol_byte(0x05))
    );
}

#[test]
fn dpi_set_survives_another_program_talking_to_the_mouse() {
    // The full set path (getFeature, list, set, read-back) with a foreign
    // frame ahead of every reply, as when a second program shares the mouse.
    let foreign = || hex(FOREIGN_ROOT_REPLY);
    let transport = Queued::new(vec![
        (
            request(0xff, 0, 0, 1, &[0x22, 0x01]),
            vec![foreign(), hex("11ff00010a000100000000000000000000000000")],
        ),
        (
            request(0xff, 0x0a, 1, 2, &[0]),
            vec![foreign(), hex("11ff0a12000064e0326400000000000000000000")],
        ),
        (
            request(0xff, 0x0a, 3, 3, &[0x00, 0x09, 0x60]),
            vec![foreign(), hex("11ff0a3300000000000000000000000000000000")],
        ),
        (
            request(0xff, 0x0a, 2, 4, &[0]),
            vec![foreign(), hex("11ff0a2400096003e80000000000000000000000")],
        ),
    ]);
    let mut device = Device::at(transport, 0xff);
    assert_eq!(device.set_dpi(2400), Ok(2400));
}
