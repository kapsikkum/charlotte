//! Module tests against a simulated keyboard behind the real framing layer.
//! No hardware is touched.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use charlotte_codecs::razer::{HID_REPORT_LEN, Request};
use razer_keyboard::link::{Feature, Link, ReportLink};
use razer_keyboard::module::{
    Backend, Fault, Module, byte_to_percent, effect_packet, percent_to_byte,
};
use serde_json::{Value, json};

#[derive(Default)]
struct Sim {
    brightness: u8,
    /// Argument bytes of every 0x0f02 command received.
    effects: Vec<Vec<u8>>,
    reply: Option<[u8; HID_REPORT_LEN]>,
    /// Status byte to answer with (2 = success).
    status: u8,
    /// Force the next brightness getter to answer this byte.
    stuck_brightness: Option<u8>,
}

fn frame(status: u8, class: u8, id: u8, args: &[u8]) -> [u8; HID_REPORT_LEN] {
    let mut report = [0u8; HID_REPORT_LEN];
    let p = &mut report[1..];
    p[0] = status;
    p[1] = 0x1f;
    p[5] = args.len() as u8;
    p[6] = class;
    p[7] = id;
    p[8..8 + args.len()].copy_from_slice(args);
    p[88] = p[2..88].iter().fold(0, |c, b| c ^ b);
    report
}

struct SimFeature(Arc<Mutex<Sim>>);

impl Feature for SimFeature {
    fn set_report(&mut self, report: &[u8]) -> Result<(), String> {
        let request = Request::decode_report(report).map_err(|e| e.to_string())?;
        let mut sim = self.0.lock().unwrap();
        let args = request.args().to_vec();
        let reply_args: Vec<u8> = match (request.class(), request.id()) {
            (0x00, 0x81) => vec![1, 1, 0, 0],
            (0x00, 0x82) => b"SIM0001\0".to_vec(),
            (0x0f, 0x84) => vec![
                args[0],
                args[1],
                sim.stuck_brightness.unwrap_or(sim.brightness),
            ],
            (0x0f, 0x04) => {
                sim.brightness = args[2];
                args
            }
            (0x0f, 0x02) => {
                sim.effects.push(args.clone());
                args
            }
            _ => Vec::new(),
        };
        let status = sim.status;
        sim.reply = Some(frame(status, request.class(), request.id(), &reply_args));
        Ok(())
    }

    fn get_report(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        let reply = self.0.lock().unwrap().reply.ok_or("no reply queued")?;
        buf.copy_from_slice(&reply);
        Ok(buf.len())
    }
}

struct SimBackend(Arc<Mutex<Sim>>, bool);

impl Backend for SimBackend {
    fn open(&mut self) -> Result<Option<Box<dyn Link>>, Fault> {
        if !self.1 {
            return Ok(None);
        }
        Ok(Some(Box::new(ReportLink::new(
            SimFeature(self.0.clone()),
            Duration::ZERO,
        ))))
    }
}

fn module(present: bool) -> (Module, Arc<Mutex<Sim>>) {
    let sim = Arc::new(Mutex::new(Sim {
        brightness: 255,
        status: 2,
        ..Sim::default()
    }));
    (
        Module::with_backend(Box::new(SimBackend(sim.clone(), present))),
        sim,
    )
}

fn call(m: &mut Module, request: Value) -> Value {
    m.handle_line(&request.to_string()).0
}

fn apply(m: &mut Module, key: &str, value: Value) -> Value {
    call(
        m,
        json!({"op":"apply","id":"keyboard","key":key,"value":value}),
    )
}

#[test]
fn enumerate_describes_the_keyboard() {
    let (mut m, _) = module(true);
    let r = call(&mut m, json!({"op":"enumerate"}));
    let device = &r["devices"][0];
    assert_eq!(device["id"], "keyboard");
    assert_eq!(device["pid"], 0x0241);
    assert_eq!(device["unit_id"], "SIM0001");
    assert_eq!(device["settings"]["lighting.effect"]["kind"], "zones");
    assert_eq!(device["settings"]["lighting.brightness"]["max"], 100.0);
}

#[test]
fn enumerate_is_empty_without_a_keyboard() {
    let (mut m, _) = module(false);
    assert_eq!(
        call(&mut m, json!({"op":"enumerate"})),
        json!({"devices": []})
    );
    let r = call(&mut m, json!({"op":"open","id":"keyboard"}));
    assert_eq!(r["error"]["code"], "disconnected");
}

#[test]
fn read_reports_firmware_serial_and_brightness() {
    let (mut m, _) = module(true);
    let r = call(&mut m, json!({"op":"read","id":"keyboard"}));
    assert_eq!(r["state"]["device.firmware"], "1.1");
    assert_eq!(r["state"]["device.serial"], "SIM0001");
    assert_eq!(r["state"]["lighting.brightness"], 100);
    assert!(
        r["state"].get("lighting.effect").is_none(),
        "effect is unreadable"
    );
}

#[test]
fn brightness_is_written_then_read_back() {
    let (mut m, sim) = module(true);
    let r = apply(&mut m, "lighting.brightness", json!(57));
    assert_eq!(r["actual"], 57);
    assert_eq!(sim.lock().unwrap().brightness, 145);
}

#[test]
fn apply_returns_what_the_device_reports_not_what_was_asked() {
    let (mut m, sim) = module(true);
    sim.lock().unwrap().stuck_brightness = Some(51); // device ignores the write
    let r = apply(&mut m, "lighting.brightness", json!(80));
    assert_eq!(r["actual"], 20);
}

#[test]
fn brightness_percent_round_trips_for_every_step() {
    for pct in 0..=100 {
        assert_eq!(byte_to_percent(percent_to_byte(pct)), pct);
    }
}

#[test]
fn bad_values_are_rejected_and_unknown_keys_unsupported() {
    let (mut m, sim) = module(true);
    for bad in [json!(-1), json!(101), json!("50"), json!(1.5), json!(null)] {
        assert_eq!(
            apply(&mut m, "lighting.brightness", bad)["error"]["code"],
            "rejected"
        );
    }
    assert_eq!(
        apply(&mut m, "nope", json!(1))["error"]["code"],
        "unsupported"
    );
    assert_eq!(
        apply(&mut m, "device.firmware", json!("2"))["error"]["code"],
        "unsupported"
    );
    assert_eq!(sim.lock().unwrap().brightness, 255, "nothing was written");
}

#[test]
fn effects_encode_to_the_extended_matrix_layout() {
    let cases = [
        (json!({"effect":"off"}), vec![1, 5, 0, 0, 0, 0]),
        (json!({"effect":"cycle"}), vec![1, 5, 3, 0, 0, 0]),
        (
            json!({"effect":"fixed","color":"#102030"}),
            vec![1, 5, 1, 0, 0, 1, 0x10, 0x20, 0x30],
        ),
        (
            json!({"effect":"breathing","color":"#FFFFFF"}),
            vec![1, 5, 2, 1, 0, 1, 255, 255, 255],
        ),
        (
            json!({"effect":"wave","direction":"left"}),
            vec![1, 5, 4, 2, 0x28, 0],
        ),
        (json!({"effect":"wave"}), vec![1, 5, 4, 1, 0x28, 0]),
    ];
    for (spec, expected) in cases {
        let (args, _) = effect_packet(&json!({"keyboard": spec})).unwrap();
        assert_eq!(args, expected, "{spec}");
    }
}

#[test]
fn effect_apply_sends_one_packet_and_returns_the_normalised_value() {
    let (mut m, sim) = module(true);
    let r = apply(
        &mut m,
        "lighting.effect",
        json!({"keyboard":{"effect":"fixed","color":"#FF8000"}}),
    );
    assert_eq!(
        r["actual"],
        json!({"keyboard":{"effect":"fixed","color":"#ff8000"}})
    );
    assert_eq!(sim.lock().unwrap().effects.len(), 1);
    // The device cannot be asked, so the module reports what it last set.
    assert_eq!(r["state"]["lighting.effect"], r["actual"]);
}

#[test]
fn invalid_effects_never_reach_the_device() {
    let (mut m, sim) = module(true);
    for bad in [
        json!("fixed"),
        json!({"mouse":{"effect":"off"}}),
        json!({"keyboard":{"effect":"strobe"}}),
        json!({"keyboard":{"effect":"fixed"}}),
        json!({"keyboard":{"effect":"fixed","color":"ff0000"}}),
        json!({"keyboard":{"effect":"fixed","color":"#ff00"}}),
        json!({"keyboard":{"effect":"wave","direction":"up"}}),
        json!({"keyboard":{"effect":"off"},"extra":{}}),
    ] {
        assert_eq!(
            apply(&mut m, "lighting.effect", bad.clone())["error"]["code"],
            "rejected",
            "{bad}"
        );
    }
    assert!(sim.lock().unwrap().effects.is_empty());
}

#[test]
fn device_refusal_is_a_typed_error_not_success() {
    let (mut m, sim) = module(true);
    sim.lock().unwrap().status = 3;
    let r = apply(
        &mut m,
        "lighting.effect",
        json!({"keyboard":{"effect":"off"}}),
    );
    assert_eq!(r["error"]["code"], "rejected");
    sim.lock().unwrap().status = 5;
    let r = apply(&mut m, "lighting.brightness", json!(10));
    assert_eq!(r["error"]["code"], "unsupported");
}

#[test]
fn protocol_errors_and_shutdown() {
    let (mut m, _) = module(true);
    assert_eq!(m.handle_line("{").0["error"]["code"], "protocol");
    assert_eq!(m.handle_line("[]").0["error"]["code"], "protocol");
    assert_eq!(
        call(&mut m, json!({"op":"launch"}))["error"]["code"],
        "unsupported"
    );
    assert_eq!(
        call(&mut m, json!({"op":"read","id":"other"}))["error"]["code"],
        "disconnected"
    );
    assert_eq!(
        call(
            &mut m,
            json!({"op":"events","id":"keyboard","timeout_ms":1})
        ),
        json!({"timeout":true})
    );
    let (r, stop) = m.handle_line(r#"{"op":"shutdown"}"#);
    assert_eq!(r, json!({"ok":true}));
    assert!(stop);
}
