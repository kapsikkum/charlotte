//! Mapping between the EC's registers and the module protocol's state/sensors,
//! plus `apply` validation and event diffs.

use std::collections::BTreeMap;

use charlotte_device_core::{Applied, Event, EventKind, Extra, Sensor, Value};
use librazer::state::{brightness_to_percent, percent_to_brightness};
use librazer::types::{
    BatteryCare, CpuBoost, FanMode, GpuBoost, KeyboardEffect, LogoMode, PerfMode,
};
use serde_json::json;

use crate::caps;
use crate::ec::{Ec, EcError};

/// One `read` result.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub state: BTreeMap<String, Value>,
    pub sensors: Vec<Sensor>,
}

/// Names used on the wire and in capability option lists.
pub fn perf_name(mode: PerfMode) -> &'static str {
    match mode {
        PerfMode::Balanced => "balanced",
        // Wire 1 and 2 both read as Performance (librazer decodes both; only 2 is
        // ever written).
        PerfMode::Performance => "performance",
        PerfMode::Custom => "custom",
        PerfMode::Silent => "silent",
        PerfMode::Battery => "battery",
        PerfMode::Hyperboost => "hyperboost",
    }
}

/// Parse a mode this module is willing to write. Values 6/7 (Battery, Hyperboost)
/// and wire 1 read back but are not offered: they have no Synapse name on this
/// PID (see `docs/FINDINGS.md` section 2.2).
pub fn parse_perf(name: &str) -> Option<PerfMode> {
    match name {
        "balanced" => Some(PerfMode::Balanced),
        "performance" => Some(PerfMode::Performance),
        "custom" => Some(PerfMode::Custom),
        "silent" => Some(PerfMode::Silent),
        _ => None,
    }
}

pub fn fan_name(mode: FanMode) -> &'static str {
    match mode {
        FanMode::Auto => "auto",
        FanMode::Manual => "manual",
    }
}

fn parse_fan(name: &str) -> Option<FanMode> {
    match name {
        "auto" => Some(FanMode::Auto),
        "manual" => Some(FanMode::Manual),
        _ => None,
    }
}

fn cpu_boost_name(boost: CpuBoost) -> &'static str {
    match boost {
        CpuBoost::Low => "low",
        CpuBoost::Medium => "medium",
        CpuBoost::High => "high",
        CpuBoost::Boost => "boost",
        CpuBoost::Overclock => "overclock",
    }
}

fn parse_cpu_boost(name: &str) -> Option<CpuBoost> {
    Some(match name {
        "low" => CpuBoost::Low,
        "medium" => CpuBoost::Medium,
        "high" => CpuBoost::High,
        "boost" => CpuBoost::Boost,
        "overclock" => CpuBoost::Overclock,
        _ => return None,
    })
}

fn gpu_boost_name(boost: GpuBoost) -> &'static str {
    match boost {
        GpuBoost::Low => "low",
        GpuBoost::Medium => "medium",
        GpuBoost::High => "high",
    }
}

fn parse_gpu_boost(name: &str) -> Option<GpuBoost> {
    Some(match name {
        "low" => GpuBoost::Low,
        "medium" => GpuBoost::Medium,
        "high" => GpuBoost::High,
        _ => return None,
    })
}

fn effect_name(effect: KeyboardEffect) -> &'static str {
    match effect {
        KeyboardEffect::Off => "off",
        KeyboardEffect::Spectrum => "spectrum",
        KeyboardEffect::Wave => "wave",
        KeyboardEffect::Breathing => "breathing",
    }
}

fn parse_effect(name: &str) -> Option<KeyboardEffect> {
    Some(match name {
        "off" => KeyboardEffect::Off,
        "spectrum" => KeyboardEffect::Spectrum,
        "wave" => KeyboardEffect::Wave,
        "breathing" => KeyboardEffect::Breathing,
        _ => return None,
    })
}

fn logo_name(mode: LogoMode) -> &'static str {
    match mode {
        LogoMode::Off => "off",
        LogoMode::Static => "static",
        LogoMode::Breathing => "breathing",
    }
}

fn parse_logo(name: &str) -> Option<LogoMode> {
    Some(match name {
        "off" => LogoMode::Off,
        "static" => LogoMode::Static,
        "breathing" => LogoMode::Breathing,
        _ => return None,
    })
}

fn int(value: &Value) -> Option<i64> {
    value.as_i64()
}

fn name(value: &Value) -> Option<&str> {
    value.as_str()
}

/// Read a setting, tolerating a missing optional feature.
///
/// `unsupported` is silent: the descriptor or the probe already decided the
/// feature is absent, and a stale firmware may answer 0x05 for it anyway. Other
/// errors are logged and the key is omitted, so one flaky optional read cannot
/// blank an entire snapshot.
fn optional<T>(result: Result<T, EcError>, what: &str) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(EcError::Unsupported(_)) => None,
        Err(error) => {
            eprintln!("razer-laptop: skipping {what}: {error}");
            None
        }
    }
}

fn sensor(id: &str, label: &str, unit: Option<&str>, value: Value) -> Sensor {
    Sensor {
        id: id.to_owned(),
        label: label.to_owned(),
        unit: unit.map(str::to_owned),
        value,
        extra: Extra::new(),
    }
}

/// Read the live state. `perf.mode` and `fan.mode` are required: without them
/// the device is not usable, so a read failure propagates. Everything else is
/// optional and omitted when the EC answers NotSupported.
pub fn read(ec: &dyn Ec) -> Result<Reading, EcError> {
    let profile = ec.profile();
    let probe = ec.probe();
    let (perf, fan) = ec.perf()?;

    let mut state = BTreeMap::new();
    let mut sensors = Vec::new();

    if profile.has("perf") {
        state.insert(caps::KEY_PERF_MODE.to_owned(), Value::from(perf_name(perf)));
        if perf == PerfMode::Custom {
            if let Some(boost) = optional(ec.cpu_boost(), "CPU boost") {
                state.insert(
                    caps::KEY_CPU_BOOST.to_owned(),
                    Value::from(cpu_boost_name(boost)),
                );
            }
            if let Some(boost) = optional(ec.gpu_boost(), "GPU boost") {
                state.insert(
                    caps::KEY_GPU_BOOST.to_owned(),
                    Value::from(gpu_boost_name(boost)),
                );
            }
        }
    }

    if profile.has("fan") {
        state.insert(caps::KEY_FAN_MODE.to_owned(), Value::from(fan_name(fan)));
        if fan == FanMode::Manual {
            if let Some(rpm) = optional(ec.fan_setpoint(), "fan set point") {
                state.insert(caps::KEY_FAN_RPM.to_owned(), Value::from(i64::from(rpm)));
            }
        }
        if probe.fan_actual[0] {
            if let Some(rpm) = optional(ec.fan_actual(1), "fan 1 speed") {
                state.insert(caps::KEY_FAN1_RPM.to_owned(), Value::from(i64::from(rpm)));
                sensors.push(sensor(
                    "fan1",
                    "Fan 1",
                    Some("RPM"),
                    Value::from(i64::from(rpm)),
                ));
            }
        }
        if probe.fan_actual[1] {
            if let Some(rpm) = optional(ec.fan_actual(2), "fan 2 speed") {
                state.insert(caps::KEY_FAN2_RPM.to_owned(), Value::from(i64::from(rpm)));
                sensors.push(sensor(
                    "fan2",
                    "Fan 2",
                    Some("RPM"),
                    Value::from(i64::from(rpm)),
                ));
            }
        }
        if probe.temperatures {
            if let Some(temps) = optional(ec.temperatures(), "EC temperatures") {
                if let Some(cpu) = temps.cpu_c {
                    state.insert(caps::KEY_CPU_TEMP.to_owned(), Value::from(i64::from(cpu)));
                    sensors.push(sensor(
                        "cpu_temp",
                        "CPU temperature",
                        Some("°C"),
                        Value::from(i64::from(cpu)),
                    ));
                }
                if let Some(gpu) = temps.gpu_c {
                    state.insert(caps::KEY_GPU_TEMP.to_owned(), Value::from(i64::from(gpu)));
                    sensors.push(sensor(
                        "gpu_temp",
                        "GPU temperature",
                        Some("°C"),
                        Value::from(i64::from(gpu)),
                    ));
                }
            }
        }
    }

    if profile.has("battery-care") {
        if let Some(care) = optional(ec.battery_care(), "charge limit") {
            state.insert(
                caps::KEY_BATTERY_LIMIT.to_owned(),
                Value::from(i64::from(care.to_percent())),
            );
        }
        if probe.power_source {
            if let Some(source) = optional(ec.power_source(), "power source") {
                state.insert(
                    caps::KEY_POWER_SOURCE.to_owned(),
                    Value::from(source.kind()),
                );
                if let Some(watts) = source.watts() {
                    state.insert(
                        caps::KEY_CHARGER_W.to_owned(),
                        Value::from(i64::from(watts)),
                    );
                    sensors.push(sensor(
                        "charger_w",
                        "Charger",
                        Some("W"),
                        Value::from(i64::from(watts)),
                    ));
                }
            }
        }
    }

    if profile.has("kbd-backlight") {
        if let Some(raw) = optional(ec.keyboard_brightness(), "keyboard brightness") {
            state.insert(
                caps::KEY_BRIGHTNESS.to_owned(),
                Value::from(i64::from(brightness_to_percent(raw))),
            );
        }
    }
    if profile.has("kbd-lighting") {
        if let Some(effect) = optional(ec.keyboard_effect(), "keyboard effect") {
            if let Some(effect) = effect {
                state.insert(
                    caps::KEY_EFFECT.to_owned(),
                    Value::from(effect_name(effect)),
                );
            }
        }
    }
    if profile.has("lid-logo") {
        if let Some(logo) = optional(ec.logo(), "logo") {
            state.insert(caps::KEY_LOGO.to_owned(), Value::from(logo_name(logo)));
        }
    }

    Ok(Reading { state, sensors })
}

fn rejected(key: &str, what: &str) -> EcError {
    EcError::Rejected(format!("{key} {what}"))
}

/// Apply one change, then read the whole state back and report what the device
/// actually holds — never the requested value.
pub fn apply(ec: &dyn Ec, key: &str, requested: &Value) -> Result<Applied, EcError> {
    let profile = ec.profile();

    match key {
        caps::KEY_PERF_MODE if profile.has("perf") => {
            let text = name(requested).ok_or_else(|| {
                rejected(key, "must be one of balanced, performance, custom, silent")
            })?;
            let mode = parse_perf(text).ok_or_else(|| {
                rejected(
                    key,
                    &format!("has unknown value {text:?}; expected balanced, performance, custom or silent"),
                )
            })?;
            let (_, fan) = ec.perf()?;
            ec.set_perf_fan(mode, fan)?;
        }
        caps::KEY_CPU_BOOST if profile.has("perf") => {
            let text = name(requested).ok_or_else(|| {
                rejected(key, "must be one of low, medium, high, boost, overclock")
            })?;
            let boost = parse_cpu_boost(text)
                .ok_or_else(|| rejected(key, &format!("has unknown value {text:?}")))?;
            require_custom(ec, key)?;
            ec.set_cpu_boost(boost)?;
        }
        caps::KEY_GPU_BOOST if profile.has("perf") => {
            let text = name(requested)
                .ok_or_else(|| rejected(key, "must be one of low, medium or high"))?;
            let boost = parse_gpu_boost(text)
                .ok_or_else(|| rejected(key, &format!("has unknown value {text:?}")))?;
            require_custom(ec, key)?;
            ec.set_gpu_boost(boost)?;
        }
        caps::KEY_FAN_MODE if profile.has("fan") => {
            let text = name(requested).ok_or_else(|| rejected(key, "must be auto or manual"))?;
            let mode = parse_fan(text).ok_or_else(|| {
                rejected(
                    key,
                    &format!("has unknown value {text:?}; expected auto or manual"),
                )
            })?;
            let (perf, _) = ec.perf()?;
            ec.set_perf_fan(perf, mode)?;
        }
        caps::KEY_FAN_RPM if profile.has("fan") => {
            let rpm = int(requested)
                .and_then(|v| u16::try_from(v).ok())
                .ok_or_else(|| rejected(key, "must be a whole RPM value"))?;
            let (min, max) = profile.fan_rpm;
            if !(min..=max).contains(&rpm) {
                return Err(rejected(
                    key,
                    &format!("must be within {min}-{max} RPM for this model"),
                ));
            }
            if rpm % 100 != 0 {
                return Err(rejected(key, "must be a multiple of 100 RPM"));
            }
            ec.set_fan_rpm(rpm)?;
        }
        caps::KEY_BATTERY_LIMIT if profile.has("battery-care") => {
            let percent = int(requested)
                .and_then(|v| u8::try_from(v).ok())
                .ok_or_else(|| rejected(key, "must be a whole percent"))?;
            let care =
                BatteryCare::from_percent(percent).map_err(|e| rejected(key, &e.to_string()))?;
            ec.set_battery_care(care)?;
        }
        caps::KEY_BRIGHTNESS if profile.has("kbd-backlight") => {
            let percent = int(requested).ok_or_else(|| rejected(key, "must be a percent"))?;
            if !(0..=100).contains(&percent) {
                return Err(rejected(key, "must be 0-100 percent"));
            }
            ec.set_keyboard_brightness(percent_to_brightness(percent as u8))?;
        }
        caps::KEY_EFFECT if profile.has("kbd-lighting") => {
            let text = name(requested)
                .ok_or_else(|| rejected(key, "must be one of off, spectrum, wave, breathing"))?;
            let effect = parse_effect(text)
                .ok_or_else(|| rejected(key, &format!("has unknown value {text:?}")))?;
            ec.set_keyboard_effect(effect)?;
        }
        caps::KEY_LOGO if profile.has("lid-logo") => {
            let text = name(requested)
                .ok_or_else(|| rejected(key, "must be one of off, static, breathing"))?;
            let mode = parse_logo(text)
                .ok_or_else(|| rejected(key, &format!("has unknown value {text:?}")))?;
            ec.set_logo(mode)?;
        }
        _ => {
            return Err(EcError::Unsupported(format!(
                "{key} is not a writable setting on {}",
                profile.name
            )));
        }
    }

    let reading = read(ec)?;
    let actual =
        reading.state.get(key).cloned().ok_or_else(|| {
            EcError::Rejected(format!("device did not report {key} after the write"))
        })?;
    Ok(Applied {
        requested: requested.clone(),
        actual,
        state: Some(reading.state),
        extra: Extra::new(),
    })
}

fn require_custom(ec: &dyn Ec, key: &str) -> Result<(), EcError> {
    let (perf, _) = ec.perf()?;
    if perf != PerfMode::Custom {
        return Err(rejected(
            key,
            "can only be changed while the performance mode is custom",
        ));
    }
    Ok(())
}

/// Keys whose changes are worth an event. Live readouts (RPM, temps, charger)
/// change constantly and are polled by the host instead.
fn event_kind(key: &str) -> Option<EventKind> {
    match key {
        caps::KEY_BATTERY_LIMIT => Some(EventKind::Battery),
        caps::KEY_PERF_MODE | caps::KEY_CPU_BOOST | caps::KEY_GPU_BOOST => {
            Some(EventKind::Other("performance".to_owned()))
        }
        caps::KEY_FAN_MODE | caps::KEY_FAN_RPM => Some(EventKind::Other("fan".to_owned())),
        caps::KEY_BRIGHTNESS | caps::KEY_EFFECT | caps::KEY_LOGO => {
            Some(EventKind::Other("lighting".to_owned()))
        }
        _ => None,
    }
}

/// Changes between two snapshots, as module events.
pub fn diff(
    device: &str,
    before: &BTreeMap<String, Value>,
    after: &BTreeMap<String, Value>,
) -> Vec<Event> {
    let keys: std::collections::BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let mut events = Vec::new();
    for (key, kind) in keys
        .into_iter()
        .filter_map(|key| event_kind(key).map(|kind| (key, kind)))
    {
        let old = before.get(key);
        let new = after.get(key);
        if old == new {
            continue;
        }
        let data = match new {
            Some(value) => json!({ "key": key, "value": value }),
            None => json!({ "key": key, "removed": true }),
        };
        events.push(Event {
            device: device.to_owned(),
            kind: kind.clone(),
            data: Value::Other(data),
            extra: Extra::new(),
        });
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ec::{Profile, RealEc};
    use crate::test_support::ScriptedTransport;

    fn canned_ec() -> RealEc<ScriptedTransport> {
        let descriptor = crate::ec::descriptor_for("RZ09-0421N").expect("catalogued");
        RealEc::new(
            ScriptedTransport::canned(),
            Profile::from_descriptor(&descriptor),
        )
    }

    #[test]
    fn canned_registers_read_as_protocol_values() {
        let reading = read(&canned_ec()).expect("read");
        assert_eq!(reading.state[caps::KEY_PERF_MODE].as_str(), Some("custom"));
        assert_eq!(reading.state[caps::KEY_CPU_BOOST].as_str(), Some("medium"));
        assert_eq!(reading.state[caps::KEY_GPU_BOOST].as_str(), Some("medium"));
        assert_eq!(reading.state[caps::KEY_FAN_MODE].as_str(), Some("auto"));
        assert_eq!(reading.state[caps::KEY_BATTERY_LIMIT].as_i64(), Some(80));
        assert_eq!(reading.state[caps::KEY_BRIGHTNESS].as_i64(), Some(50));
        assert_eq!(reading.state[caps::KEY_EFFECT].as_str(), Some("spectrum"));
        assert_eq!(reading.state[caps::KEY_LOGO].as_str(), Some("breathing"));
        assert_eq!(reading.state[caps::KEY_FAN1_RPM].as_i64(), Some(2800));
        assert_eq!(reading.state[caps::KEY_CPU_TEMP].as_i64(), Some(60));
        assert_eq!(reading.state[caps::KEY_POWER_SOURCE].as_str(), Some("main"));
        assert_eq!(reading.state[caps::KEY_CHARGER_W].as_i64(), Some(230));
        // Auto fan: no stale manual set point is reported.
        assert!(!reading.state.contains_key(caps::KEY_FAN_RPM));
    }

    #[test]
    fn read_only_keys_are_unsupported_not_rejected() {
        let ec = canned_ec();
        for key in [caps::KEY_FAN1_RPM, caps::KEY_CPU_TEMP, caps::KEY_CHARGER_W] {
            let error = apply(&ec, key, &Value::from(1i64)).unwrap_err();
            assert_eq!(error.code(), "unsupported", "{key}");
        }
    }

    #[test]
    fn bad_values_are_rejected_before_any_write() {
        let ec = canned_ec();
        for (key, value) in [
            (caps::KEY_FAN_RPM, Value::from(3400i64)),
            (caps::KEY_FAN_RPM, Value::from(3550i64)),
            (caps::KEY_BATTERY_LIMIT, Value::from(49i64)),
            (caps::KEY_BRIGHTNESS, Value::from(101i64)),
            (caps::KEY_PERF_MODE, Value::from("battery")),
            (caps::KEY_EFFECT, Value::from("fire")),
            (caps::KEY_CPU_BOOST, Value::from("ultra")),
        ] {
            let error = apply(&ec, key, &value).unwrap_err();
            assert_eq!(error.code(), "rejected", "{key} {value:?}");
        }
    }

    #[test]
    fn boost_writes_require_custom_mode() {
        let descriptor = crate::ec::descriptor_for("RZ09-0421N").expect("catalogued");
        // Same canned transport, but reporting Balanced.
        let transport = ScriptedTransport::new(|request| {
            use librazer::packet::Packet;
            let command = request.command();
            let zone = request.get_args().get(1).copied().unwrap_or(0);
            let args: Vec<u8> = match command {
                0x0d82 => vec![0, zone, 0, 0],
                _ => request.get_args()[..request.data_len()].to_vec(),
            };
            let mut reply = Packet::new(command, &[]);
            reply.set_args(&args);
            Ok(reply)
        });
        let ec = RealEc::new(transport, Profile::from_descriptor(&descriptor));
        let error = apply(&ec, caps::KEY_CPU_BOOST, &Value::from("high")).unwrap_err();
        assert_eq!(error.code(), "rejected");
        assert!(error.message().contains("custom"));
    }

    #[test]
    fn diffs_only_cover_settings_not_readouts() {
        let before = BTreeMap::from([
            (caps::KEY_PERF_MODE.to_owned(), Value::from("balanced")),
            (caps::KEY_BATTERY_LIMIT.to_owned(), Value::from(80i64)),
            (caps::KEY_FAN1_RPM.to_owned(), Value::from(2800i64)),
        ]);
        let after = BTreeMap::from([
            (caps::KEY_PERF_MODE.to_owned(), Value::from("performance")),
            (caps::KEY_BATTERY_LIMIT.to_owned(), Value::from(80i64)),
            (caps::KEY_FAN1_RPM.to_owned(), Value::from(3100i64)),
        ]);
        let events = diff("razer-028a", &before, &after);
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].kind, EventKind::Other("performance".into()));
        assert_eq!(events[0].device, "razer-028a");
    }
}
