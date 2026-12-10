//! Capability descriptors: what this chassis has, as data.
//!
//! Every key here is either justified by librazer's descriptor (`features`) or by a
//! successful read-only probe of the EC. A descriptor that lacks a feature yields
//! no key and therefore no panel entry; nothing is filled in with a placeholder.

use std::collections::BTreeMap;

use charlotte_device_core::{
    DeviceInfo, EnumOption, Extra, Panel, SettingCaps, SettingKind, Transport, Value,
};

use crate::ec::Ec;

pub const KEY_PERF_MODE: &str = "perf.mode";
pub const KEY_CPU_BOOST: &str = "perf.cpu_boost";
pub const KEY_GPU_BOOST: &str = "perf.gpu_boost";
pub const KEY_FAN_MODE: &str = "fan.mode";
pub const KEY_FAN_RPM: &str = "fan.rpm";
pub const KEY_FAN1_RPM: &str = "fan1.rpm";
pub const KEY_FAN2_RPM: &str = "fan2.rpm";
pub const KEY_CPU_TEMP: &str = "temp.cpu";
pub const KEY_GPU_TEMP: &str = "temp.gpu";
pub const KEY_BATTERY_LIMIT: &str = "battery.limit";
pub const KEY_POWER_SOURCE: &str = "power.source";
pub const KEY_CHARGER_W: &str = "power.charger_w";
pub const KEY_BRIGHTNESS: &str = "light.brightness";
pub const KEY_EFFECT: &str = "light.effect";
pub const KEY_LOGO: &str = "light.logo";

/// Writable keys, in no particular order. Anything else is a readout.
pub const WRITABLE: &[&str] = &[
    KEY_PERF_MODE,
    KEY_CPU_BOOST,
    KEY_GPU_BOOST,
    KEY_FAN_MODE,
    KEY_FAN_RPM,
    KEY_BATTERY_LIMIT,
    KEY_BRIGHTNESS,
    KEY_EFFECT,
    KEY_LOGO,
];

/// Perf modes offered for this PID. Only wire values 0/2/4/5 are offered: they
/// are the modes librazer reads and writes and the ones Synapse names on a Blade
/// 15 2022. Values 6 and 7 exist in librazer's enum but have no Synapse name on
/// this PID, so they are read (and named) but never offered or written.
pub const PERF_MODE_OPTIONS: &[(&str, &str)] = &[
    ("balanced", "Balanced"),
    ("performance", "Performance"),
    ("custom", "Custom"),
    ("silent", "Silent"),
];

pub const CPU_BOOST_OPTIONS: &[(&str, &str)] = &[
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("boost", "Boost"),
    ("overclock", "Overclock"),
];

pub const GPU_BOOST_OPTIONS: &[(&str, &str)] =
    &[("low", "Low"), ("medium", "Medium"), ("high", "High")];

pub const FAN_MODE_OPTIONS: &[(&str, &str)] = &[("auto", "Auto"), ("manual", "Manual")];

pub const EFFECT_OPTIONS: &[(&str, &str)] = &[
    ("off", "Off"),
    ("spectrum", "Spectrum"),
    ("wave", "Wave"),
    ("breathing", "Breathing"),
];

pub const LOGO_OPTIONS: &[(&str, &str)] = &[
    ("off", "Off"),
    ("static", "Static"),
    ("breathing", "Breathing"),
];

/// `Some` only when the descriptor lists `feature`.
fn gate(profile: &crate::ec::Profile, feature: &str) -> bool {
    profile.has(feature)
}

fn enum_caps(label: &str, options: &[(&str, &str)]) -> SettingCaps {
    let mut caps = SettingCaps::new(SettingKind::Enum, label);
    caps.options = options
        .iter()
        .map(|(value, label)| EnumOption {
            value: Value::from(*value),
            label: (*label).to_owned(),
            extra: Extra::new(),
        })
        .collect();
    caps
}

fn slider(
    label: &str,
    min: f64,
    max: f64,
    step: f64,
    unit: &str,
    default: Option<Value>,
) -> SettingCaps {
    let mut caps = SettingCaps::new(SettingKind::Slider, label);
    caps.min = Some(min);
    caps.max = Some(max);
    caps.step = Some(step);
    caps.unit = Some(unit.to_owned());
    caps.default = default;
    caps
}

fn readout(label: &str, unit: Option<&str>) -> SettingCaps {
    let mut caps = SettingCaps::new(SettingKind::Readout, label);
    caps.unit = unit.map(str::to_owned);
    caps
}

/// Every setting this device exposes, keyed by module-scoped key.
pub fn settings(ec: &dyn Ec) -> BTreeMap<String, SettingCaps> {
    let profile = ec.profile();
    let probe = ec.probe();
    let mut map = BTreeMap::new();

    if gate(profile, "perf") {
        map.insert(
            KEY_PERF_MODE.to_owned(),
            enum_caps("Performance mode", PERF_MODE_OPTIONS),
        );
        map.insert(
            KEY_CPU_BOOST.to_owned(),
            enum_caps("CPU boost", CPU_BOOST_OPTIONS),
        );
        map.insert(
            KEY_GPU_BOOST.to_owned(),
            enum_caps("GPU boost", GPU_BOOST_OPTIONS),
        );
    }

    if gate(profile, "fan") {
        let (min, max) = profile.fan_rpm;
        map.insert(
            KEY_FAN_MODE.to_owned(),
            enum_caps("Fan control", FAN_MODE_OPTIONS),
        );
        map.insert(
            KEY_FAN_RPM.to_owned(),
            slider(
                "Manual fan speed",
                f64::from(min),
                f64::from(max),
                100.0,
                "RPM",
                None,
            ),
        );
        if probe.fan_actual[0] {
            map.insert(KEY_FAN1_RPM.to_owned(), readout("Fan 1", Some("RPM")));
        }
        if probe.fan_actual[1] {
            map.insert(KEY_FAN2_RPM.to_owned(), readout("Fan 2", Some("RPM")));
        }
        if probe.temperatures {
            map.insert(
                KEY_CPU_TEMP.to_owned(),
                readout("CPU temperature", Some("°C")),
            );
            map.insert(
                KEY_GPU_TEMP.to_owned(),
                readout("GPU temperature", Some("°C")),
            );
        }
    }

    if gate(profile, "battery-care") {
        map.insert(
            KEY_BATTERY_LIMIT.to_owned(),
            slider("Charge limit", 50.0, 100.0, 1.0, "%", Some(Value::Int(80))),
        );
        if probe.power_source {
            map.insert(KEY_POWER_SOURCE.to_owned(), readout("Power source", None));
            map.insert(KEY_CHARGER_W.to_owned(), readout("Charger", Some("W")));
        }
    }

    if gate(profile, "kbd-backlight") {
        map.insert(
            KEY_BRIGHTNESS.to_owned(),
            slider(
                "Keyboard brightness",
                0.0,
                100.0,
                10.0,
                "%",
                Some(Value::Int(100)),
            ),
        );
    }
    if gate(profile, "kbd-lighting") {
        map.insert(
            KEY_EFFECT.to_owned(),
            enum_caps("Keyboard effect", EFFECT_OPTIONS),
        );
    }
    if gate(profile, "lid-logo") {
        map.insert(KEY_LOGO.to_owned(), enum_caps("Logo", LOGO_OPTIONS));
    }

    map
}

/// Panels are ordered groups of keys; an empty panel is not emitted, so a
/// descriptor without lighting never produces an empty Lighting tab.
pub fn panels(settings: &BTreeMap<String, SettingCaps>) -> Vec<Panel> {
    fn panel(
        id: &str,
        label: &str,
        order: i32,
        settings: &BTreeMap<String, SettingCaps>,
        keys: &[&str],
    ) -> Option<Panel> {
        let present: Vec<String> = keys
            .iter()
            .filter(|key| settings.contains_key(**key))
            .map(|key| (*key).to_owned())
            .collect();
        if present.is_empty() {
            return None;
        }
        Some(Panel {
            id: id.to_owned(),
            label: label.to_owned(),
            order,
            icon: None,
            settings: present,
            extra: Extra::new(),
        })
    }

    [
        panel(
            "performance",
            "Performance",
            0,
            settings,
            &[KEY_PERF_MODE, KEY_CPU_BOOST, KEY_GPU_BOOST],
        ),
        panel(
            "fans",
            "Fans",
            1,
            settings,
            &[
                KEY_FAN_MODE,
                KEY_FAN_RPM,
                KEY_FAN1_RPM,
                KEY_FAN2_RPM,
                KEY_CPU_TEMP,
                KEY_GPU_TEMP,
            ],
        ),
        panel(
            "lighting",
            "Lighting",
            2,
            settings,
            &[KEY_BRIGHTNESS, KEY_EFFECT, KEY_LOGO],
        ),
        panel(
            "battery",
            "Battery",
            3,
            settings,
            &[KEY_BATTERY_LIMIT, KEY_POWER_SOURCE, KEY_CHARGER_W],
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The wireframe shipped with this module for a given PID.
pub fn wireframe(pid: u16) -> Option<String> {
    let path = match pid {
        0x028a => "wireframes/blade-15-2022.svg",
        _ => "wireframes/generic/laptop.svg",
    };
    Some(path.to_owned())
}

/// The `enumerate` entry for one detected device.
pub fn device_info(ec: &dyn Ec, id: &str) -> DeviceInfo {
    let profile = ec.profile();
    let settings = settings(ec);
    let panels = panels(&settings);
    DeviceInfo {
        id: id.to_owned(),
        vendor: "Razer".to_owned(),
        model: profile.name.clone(),
        pid: profile.pid,
        unit_id: unit_id(profile),
        transport: Transport::Usb,
        wireframe: wireframe(profile.pid),
        class: Some("laptop".to_owned()),
        panels,
        settings,
        extra: Extra::new(),
    }
}

/// Identity for config/history. A serial is used when the platform exposes one;
/// a catalogued model falls back to its model number, and an uncatalogued
/// fallback descriptor (whose prefix is only `RZ09-`) gets no identity rather
/// than a misleading shared one.
fn unit_id(profile: &crate::ec::Profile) -> Option<String> {
    #[cfg(target_os = "linux")]
    if let Ok(serial) = std::fs::read_to_string("/sys/devices/virtual/dmi/id/product_serial") {
        let serial = serial.trim();
        if !serial.is_empty() {
            return Some(serial.to_owned());
        }
    }
    if profile.model_number == "RZ09-" {
        None
    } else {
        Some(profile.model_number.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ec::{Profile, RealEc};
    use crate::test_support::ScriptedTransport;
    use librazer::descriptor::Descriptor;

    fn blade_2022() -> Descriptor {
        crate::ec::descriptor_for("RZ09-0421N").expect("catalogued")
    }

    fn ec_of(descriptor: Descriptor) -> RealEc<ScriptedTransport> {
        RealEc::new(
            ScriptedTransport::canned(),
            Profile::from_descriptor(&descriptor),
        )
    }

    #[test]
    fn blade_2022_declares_every_panel_its_descriptor_supports() {
        let ec = ec_of(blade_2022());
        let info = device_info(&ec, "razer-028a");
        assert_eq!(info.pid, 0x028a);
        assert_eq!(info.model, "Razer Blade 15 (2022)");
        let ids: Vec<&str> = info.panels.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["performance", "fans", "lighting", "battery"]);
        assert!(
            !ids.contains(&"display"),
            "the EC exposes no display control"
        );

        let rpm = &info.settings[KEY_FAN_RPM];
        assert_eq!(rpm.min, Some(3500.0));
        assert_eq!(rpm.max, Some(5000.0));
        assert_eq!(rpm.step, Some(100.0));
        assert_eq!(rpm.unit.as_deref(), Some("RPM"));

        let charge = &info.settings[KEY_BATTERY_LIMIT];
        assert_eq!(charge.min, Some(50.0));
        assert_eq!(charge.max, Some(100.0));

        let modes: Vec<&str> = info.settings[KEY_PERF_MODE]
            .options
            .iter()
            .filter_map(|o| o.value.as_str())
            .collect();
        assert_eq!(modes, ["balanced", "performance", "custom", "silent"]);
        assert_eq!(
            info.wireframe.as_deref(),
            Some("wireframes/blade-15-2022.svg")
        );
    }

    #[test]
    fn absent_features_produce_no_keys_and_no_empty_panels() {
        let descriptor = Descriptor {
            model_number_prefix: "RZ09-0421N",
            name: "Razer Blade 15 (2022)",
            pid: 0x028a,
            features: &["perf", "fan"],
            init_cmds: &[],
            fan_rpm_range: (3500, 5000),
        };
        let ec = ec_of(descriptor);
        let info = device_info(&ec, "razer-028a");
        assert!(!info.settings.contains_key(KEY_BATTERY_LIMIT));
        assert!(!info.settings.contains_key(KEY_BRIGHTNESS));
        assert!(!info.settings.contains_key(KEY_EFFECT));
        assert!(!info.settings.contains_key(KEY_LOGO));
        let ids: Vec<&str> = info.panels.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["performance", "fans"]);
    }

    #[test]
    fn absent_probe_hides_readouts() {
        // A transport that answers NotSupported to everything: the descriptor
        // still declares perf/fan, but no temperature or power readout appears.
        use librazer::packet::ResponseError;
        let ec = RealEc::new(
            ScriptedTransport::always_err(ResponseError::NotSupported),
            Profile::from_descriptor(&blade_2022()),
        );
        let info = device_info(&ec, "razer-028a");
        for key in [KEY_CPU_TEMP, KEY_GPU_TEMP, KEY_POWER_SOURCE, KEY_CHARGER_W] {
            assert!(!info.settings.contains_key(key), "{key} must be hidden");
        }
        assert!(info.settings.contains_key(KEY_FAN_MODE));
        assert!(info.settings.contains_key(KEY_PERF_MODE));
    }
}
