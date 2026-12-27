//! End-to-end protocol tests against librazer's simulated EC (`sim` feature).
//!
//! The fixture is synthetic: it is assembled from librazer's catalogue entry for
//! RZ09-0421N (PID 0x028a, fan envelope 3500-5000) and the command ids recorded in
//! `docs/FINDINGS.md`. No Razer laptop was attached, so this proves the mapping,
//! not the hardware.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use librazer::packet::Packet;
use librazer::sim::{Model, SimTransport, Support};
use librazer::transport::HidTransport;
use librazer::types::BatteryCare;
use razer_laptop::ec::{Profile, RealEc};
use razer_laptop::module::Module;
use razer_laptop::protocol;
use serde_json::json;

const FIXTURE: &str = include_str!("fixtures/blade15-2022-ec.json");

/// Lets the test keep a handle to the simulated EC after moving a transport
/// into the module.
struct Shared(Arc<SimTransport>);

impl HidTransport for Shared {
    fn send(&self, packet: Packet) -> Result<Packet> {
        self.0.send(packet)
    }

    fn send_once(&self, packet: Packet) -> Result<Packet> {
        self.0.send_once(packet)
    }

    fn pause(&self, duration: Duration) {
        self.0.pause(duration)
    }
}

fn module_and_sim() -> (Module, Arc<SimTransport>) {
    module_and_sim_from(Model::from_json(FIXTURE).expect("fixture parses"))
}

/// Same wiring over a mutated copy of the fixture model. The mutations are
/// still synthetic: they model an EC that answers 0x05 for an optional
/// command, or holds a wire perf mode this module reads but never offers.
fn module_and_sim_from(model: Model) -> (Module, Arc<SimTransport>) {
    let descriptor = librazer::sim::catalogued(&model).expect("RZ09-0421N is catalogued");
    let profile = Profile::from_descriptor(descriptor);
    let sim = Arc::new(SimTransport::new(model));
    let ec = RealEc::new(Shared(sim.clone()), profile);
    let mut module = Module::with_ec(Box::new(ec));
    module.set_min_poll_interval(Duration::from_millis(1));
    (module, sim)
}

fn fixture_model() -> Model {
    Model::from_json(FIXTURE).expect("fixture parses")
}

fn set_support(model: &mut Model, command: u16, support: Support) {
    for rule in &mut model.rules {
        if rule.command == command {
            rule.support = support;
        }
    }
}

fn handle(module: &mut Module, request: &str) -> serde_json::Value {
    module.handle(protocol::parse(request).expect("request parses"))
}

#[test]
fn enumerate_declares_the_blade_15_2022_and_its_panels() {
    let (mut module, _) = module_and_sim();
    let response = handle(&mut module, r#"{"op":"enumerate"}"#);
    let devices = response["devices"].as_array().expect("devices array");
    assert_eq!(devices.len(), 1);
    let device = &devices[0];
    assert_eq!(device["id"], json!("razer-028a"));
    assert_eq!(device["vendor"], json!("Razer"));
    assert_eq!(device["model"], json!("Razer Blade 15 (2022)"));
    assert_eq!(device["pid"], json!(0x028a));
    assert_eq!(device["transport"], json!("usb"));
    assert_eq!(device["wireframe"], json!("wireframes/blade-15-2022.svg"));

    let panels: Vec<&str> = device["panels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(panels, ["performance", "fans", "lighting", "battery"]);

    assert_eq!(device["settings"]["fan.rpm"]["min"], json!(3500.0));
    assert_eq!(device["settings"]["fan.rpm"]["max"], json!(5000.0));
    assert_eq!(device["settings"]["battery.limit"]["min"], json!(50.0));
    assert_eq!(device["settings"]["battery.limit"]["max"], json!(100.0));

    let modes: Vec<&str> = device["settings"]["perf.mode"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["value"].as_str().unwrap())
        .collect();
    assert_eq!(modes, ["balanced", "performance", "custom", "silent"]);
    // No invented display control: the EC exposes none.
    assert!(!panels.contains(&"display"));
}

#[test]
fn read_maps_simulated_registers_to_state_and_sensors() {
    let (mut module, _) = module_and_sim();
    let response = handle(&mut module, r#"{"op":"read","id":"razer-028a"}"#);
    assert_eq!(response["state"]["perf.mode"], json!("performance"));
    assert_eq!(response["state"]["fan.mode"], json!("auto"));
    assert_eq!(response["state"]["battery.limit"], json!(80));
    assert_eq!(response["state"]["light.brightness"], json!(50));
    assert_eq!(response["state"]["light.effect"], json!("spectrum"));
    assert_eq!(response["state"]["light.logo"], json!("static"));
    assert_eq!(response["state"]["fan1.rpm"], json!(2800));
    assert_eq!(response["state"]["fan2.rpm"], json!(3000));
    assert_eq!(response["state"]["temp.cpu"], json!(62));
    assert_eq!(response["state"]["temp.gpu"], json!(48));
    assert_eq!(response["state"]["power.source"], json!("main"));
    assert_eq!(response["state"]["power.charger_w"], json!(230));
    // Performance (not Custom) hides boost; Auto hides the manual set point.
    for key in ["perf.cpu_boost", "perf.gpu_boost", "fan.rpm"] {
        assert!(response["state"].get(key).is_none(), "{key} must be absent");
    }

    let sensors = response["sensors"].as_array().unwrap();
    let ids: Vec<&str> = sensors.iter().map(|s| s["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["fan1", "fan2", "cpu_temp", "gpu_temp", "charger_w"]);
}

#[test]
fn apply_writes_then_reports_the_read_back_value() {
    let (mut module, _) = module_and_sim();

    let custom = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"perf.mode","value":"custom"}"#,
    );
    assert_eq!(custom["actual"], json!("custom"));
    assert_eq!(custom["requested"], json!("custom"));
    assert_eq!(custom["state"]["perf.mode"], json!("custom"));
    assert_eq!(custom["state"]["perf.cpu_boost"], json!("medium"));
    assert_eq!(custom["state"]["perf.gpu_boost"], json!("high"));

    let cpu = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"perf.cpu_boost","value":"high"}"#,
    );
    assert_eq!(cpu["actual"], json!("high"));

    let gpu = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"perf.gpu_boost","value":"low"}"#,
    );
    assert_eq!(gpu["actual"], json!("low"));

    let manual = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"fan.mode","value":"manual"}"#,
    );
    assert_eq!(manual["actual"], json!("manual"));

    let rpm = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"fan.rpm","value":3800}"#,
    );
    assert_eq!(rpm["actual"], json!(3800));
    assert_eq!(rpm["state"]["fan.mode"], json!("manual"));

    let charge = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"battery.limit","value":70}"#,
    );
    assert_eq!(charge["actual"], json!(70));

    let brightness = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"light.brightness","value":60}"#,
    );
    assert_eq!(brightness["actual"], json!(60));

    let effect = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"light.effect","value":"wave"}"#,
    );
    assert_eq!(effect["actual"], json!("wave"));

    let logo = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"light.logo","value":"breathing"}"#,
    );
    assert_eq!(logo["actual"], json!("breathing"));

    let effect_off = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"light.effect","value":"off"}"#,
    );
    assert_eq!(effect_off["actual"], json!("off"));

    // Logo Off is a power write only (no mode write); the read-back must
    // still name it rather than the stale static/breathing mode register.
    let logo_off = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"light.logo","value":"off"}"#,
    );
    assert_eq!(logo_off["actual"], json!("off"));
}

#[test]
fn invalid_requests_are_rejected_or_unsupported_as_the_protocol_says() {
    let (mut module, _) = module_and_sim();

    let out_of_range = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"fan.rpm","value":3400}"#,
    );
    assert_eq!(out_of_range["error"]["code"], json!("rejected"));

    let not_stepped = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"fan.rpm","value":3550}"#,
    );
    assert_eq!(not_stepped["error"]["code"], json!("rejected"));

    let low_charge = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"battery.limit","value":40}"#,
    );
    assert_eq!(low_charge["error"]["code"], json!("rejected"));

    let read_only = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"temp.cpu","value":1}"#,
    );
    assert_eq!(read_only["error"]["code"], json!("unsupported"));

    let unknown = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"dpi","value":1600}"#,
    );
    assert_eq!(unknown["error"]["code"], json!("unsupported"));

    let boost_outside_custom = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"perf.cpu_boost","value":"high"}"#,
    );
    assert_eq!(boost_outside_custom["error"]["code"], json!("rejected"));

    // The fixture starts in Auto: a legal RPM is still rejected until
    // manual fan mode is on.
    let rpm_in_auto = handle(
        &mut module,
        r#"{"op":"apply","id":"razer-028a","key":"fan.rpm","value":3800}"#,
    );
    assert_eq!(rpm_in_auto["error"]["code"], json!("rejected"));
}

#[test]
fn events_report_a_change_and_otherwise_time_out() {
    let (mut module, sim) = module_and_sim();
    handle(&mut module, r#"{"op":"read","id":"razer-028a"}"#);

    let quiet = handle(
        &mut module,
        r#"{"op":"events","id":"razer-028a","timeout_ms":50}"#,
    );
    assert_eq!(quiet, json!({"timeout": true}));

    // Change the charge limit behind the module's back, as another tool or the
    // Fn keys would.
    librazer::command::set_battery_care(&*sim, BatteryCare::from_percent(65).unwrap())
        .expect("simulated write");

    let response = handle(
        &mut module,
        r#"{"op":"events","id":"razer-028a","timeout_ms":500}"#,
    );
    let events = response["events"].as_array().expect("events array");
    assert_eq!(events.len(), 1, "{response}");
    assert_eq!(events[0]["device"], json!("razer-028a"));
    assert_eq!(events[0]["kind"], json!("battery"));
    assert_eq!(events[0]["data"]["key"], json!("battery.limit"));
    assert_eq!(events[0]["data"]["value"], json!(65));
}

#[test]
fn not_supported_optional_probes_hide_their_readouts() {
    let mut model = fixture_model();
    // Temperatures (0x0d85), power source (0x078c) and fan tachometers
    // (0x0d88) exist in the fixture; model an EC that lacks all three.
    for command in [0x0d85, 0x078c, 0x0d88] {
        set_support(&mut model, command, Support::NotSupported);
    }
    let (mut module, sim) = module_and_sim_from(model);

    let enumerated = handle(&mut module, r#"{"op":"enumerate"}"#);
    let device = &enumerated["devices"][0];
    for key in [
        "temp.cpu",
        "temp.gpu",
        "power.source",
        "power.charger_w",
        "fan1.rpm",
        "fan2.rpm",
    ] {
        assert!(
            device["settings"].get(key).is_none(),
            "{key} must be hidden"
        );
    }
    // Panels survive on their remaining keys; no empty panel is emitted.
    let panels: Vec<&str> = device["panels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(panels, ["performance", "fans", "lighting", "battery"]);

    let response = handle(&mut module, r#"{"op":"read","id":"razer-028a"}"#);
    assert_eq!(response["state"]["perf.mode"], json!("performance"));
    assert_eq!(response["state"]["battery.limit"], json!(80));
    assert!(response["sensors"].as_array().unwrap().is_empty());
    assert!(
        sim.gaps().is_empty(),
        "unmodeled commands: {:?}",
        sim.gaps()
    );
}

#[test]
fn not_supported_required_read_is_unsupported_not_a_snapshot() {
    let mut model = fixture_model();
    set_support(&mut model, 0x0d82, Support::NotSupported);
    let (mut module, _) = module_and_sim_from(model);

    let response = handle(&mut module, r#"{"op":"read","id":"razer-028a"}"#);
    assert_eq!(response["error"]["code"], json!("unsupported"));
}

#[test]
fn wire_perf_modes_6_and_7_are_named_on_read_but_never_offered() {
    for (wire, name) in [(6u8, "battery"), (7u8, "hyperboost")] {
        let mut model = fixture_model();
        model.state.perf_mode = [wire, wire];
        let (mut module, _) = module_and_sim_from(model);

        let enumerated = handle(&mut module, r#"{"op":"enumerate"}"#);
        let options: Vec<&str> = enumerated["devices"][0]["settings"]["perf.mode"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["value"].as_str().unwrap())
            .collect();
        assert_eq!(options, ["balanced", "performance", "custom", "silent"]);

        let read = handle(&mut module, r#"{"op":"read","id":"razer-028a"}"#);
        assert_eq!(read["state"]["perf.mode"], json!(name));

        let write = handle(
            &mut module,
            &format!(r#"{{"op":"apply","id":"razer-028a","key":"perf.mode","value":"{name}"}}"#),
        );
        assert_eq!(write["error"]["code"], json!("rejected"));
    }
}

#[test]
fn the_simulator_had_no_unmodeled_commands() {
    let (mut module, sim) = module_and_sim();
    handle(&mut module, r#"{"op":"read","id":"razer-028a"}"#);
    let gaps = sim.gaps();
    assert!(gaps.is_empty(), "unmodeled commands: {gaps:?}");
}
