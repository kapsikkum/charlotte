//! Charlotte module: Logitech HID++ 2.0.
//!
//! Implements the v1 module protocol over line-delimited JSON on stdin/stdout.
//! All hardware access is through `charlotte-hid`; all HID++ framing and feature
//! semantics are in `charlotte-hidpp`. Diagnostics go to stderr only.
//!
//! Settings are emitted only for features that answered during enumeration.
//! Read-only values (`battery.*`, `device.*`, `buttons.count`) reject
//! `apply` with `unsupported`; no setting is backed by a placeholder value.
//! `buttons.map` (the generic `0x1b04` control map) is writable only when
//! the PID's remap write was verified on hardware and the probed table
//! offers a real target; see `Caps::controls_writable`.

mod macro_model;
mod perkey;
mod profiles;
mod script;

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, Write};
use std::thread;
use std::time::{Duration, Instant};

use charlotte_device_core::{
    ButtonCaps, DeviceInfo, EnumOption, Event, EventKind, Extra, ModuleError, Panel, SettingCaps,
    SettingKind, Snapshot, Transport, Value, Zone,
};
use charlotte_hid::{Filter, Handle};
use charlotte_hidpp::descriptor::{self, DeviceClass, DeviceDescriptor};
use charlotte_hidpp::features::battery::BatteryStatus;
use charlotte_hidpp::features::controls::{self, Control, Reporting};
use charlotte_hidpp::features::dpi::DpiRange;
use charlotte_hidpp::features::firmware;
use charlotte_hidpp::features::lighting::{LedEffect, LedState, Rgb};
use charlotte_hidpp::features::perkey::PerKeyState;
use charlotte_hidpp::notifications::{Notification, WirelessStatus};
use charlotte_hidpp::{Device, HidppError};
use serde_json::{Map, Value as JsonValue, json};

/// Protocol version implemented by this module.
const PROTOCOL_VERSION: u64 = 1;

/// ABI this module speaks.
const MODULE_ABI: u64 = 1;

/// Minimum interval between battery polls in `events`, in seconds.
const BATTERY_POLL_SECONDS: u64 = 5;

/// Time reserved inside `events` for the fallback battery poll when one is
/// due, so the reply stays within the host's requested timeout plus its
/// 2 s grace even if the poll's own request times out.
const POLL_RESERVE_MS: u64 = 1500;

/// Logitech USB vendor id.
const LOGITECH_VID: u16 = 0x046d;

fn main() {
    let stdin = io::stdin();
    let mut service = Service::default();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                eprintln!("logitech-hidpp: stdin error: {error}");
                break;
            }
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        let request: JsonValue = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(error) => {
                emit(&error_response(ModuleError::Protocol(format!(
                    "malformed JSON: {error}"
                ))));
                continue;
            }
        };
        let Some(object) = request.as_object() else {
            emit(&error_response(ModuleError::Protocol(
                "request must be a JSON object".to_owned(),
            )));
            continue;
        };

        let op = object.get("op").and_then(JsonValue::as_str).unwrap_or("");
        let (response, shutdown) = match op {
            "hello" => (hello(object), false),
            "enumerate" => match service.enumerate() {
                Ok(devices) => (json!({"devices": devices}), false),
                Err(error) => (error_response(error), false),
            },
            "open" => {
                let id = string_field(object, "id");
                match id {
                    Some(id) => match service.open(id) {
                        Ok(()) => (json!({"ok": true, "id": id}), false),
                        Err(error) => (error_response(error), false),
                    },
                    None => (
                        error_response(ModuleError::Rejected("open needs an id".to_owned())),
                        false,
                    ),
                }
            }
            "read" => {
                let id = string_field(object, "id");
                match id {
                    Some(id) => match service.read(id) {
                        Ok(snapshot) => (
                            serde_json::to_value(snapshot).unwrap_or(JsonValue::Null),
                            false,
                        ),
                        Err(error) => (error_response(error), false),
                    },
                    None => (
                        error_response(ModuleError::Rejected("read needs an id".to_owned())),
                        false,
                    ),
                }
            }
            "apply" => (apply(&mut service, object), false),
            "events" => (events(&mut service, object), false),
            "shutdown" => (json!({"ok": true}), true),
            other => (
                error_response(ModuleError::Protocol(format!("unknown op {other:?}"))),
                false,
            ),
        };

        emit(&response);
        if shutdown {
            break;
        }
    }
}

fn emit(value: &JsonValue) {
    let stdout = io::stdout();
    let mut out = stdout.lock();
    if serde_json::to_writer(&mut out, value).is_err() {
        return;
    }
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn string_field<'a>(object: &'a Map<String, JsonValue>, key: &str) -> Option<&'a str> {
    object.get(key).and_then(JsonValue::as_str)
}

fn hello(object: &Map<String, JsonValue>) -> JsonValue {
    if object.get("v").and_then(JsonValue::as_u64) != Some(PROTOCOL_VERSION) {
        return error_response(ModuleError::Protocol(format!(
            "unsupported protocol version {:?}",
            object.get("v")
        )));
    }
    if object.get("abi").and_then(JsonValue::as_u64) != Some(MODULE_ABI) {
        return error_response(ModuleError::Unsupported(format!(
            "module requires abi {MODULE_ABI}"
        )));
    }
    json!({
        "ok": true,
        "name": "Logitech HID++",
        "version": env!("CARGO_PKG_VERSION"),
        "os": ["linux", "windows"],
        "arch": ["x86_64"],
        "requires": {"abi": MODULE_ABI},
    })
}

fn error_response(error: ModuleError) -> JsonValue {
    json!({"error": {"code": error.code(), "message": error.message()}})
}

fn apply(service: &mut Service, object: &Map<String, JsonValue>) -> JsonValue {
    let Some(id) = string_field(object, "id") else {
        return error_response(ModuleError::Rejected("apply needs an id".to_owned()));
    };
    let Some(key) = string_field(object, "key") else {
        return error_response(ModuleError::Rejected("apply needs a key".to_owned()));
    };
    let Some(raw) = object.get("value") else {
        return error_response(ModuleError::Rejected("apply needs a value".to_owned()));
    };
    let value: Value = match serde_json::from_value(raw.clone()) {
        Ok(value) => value,
        Err(error) => {
            return error_response(ModuleError::Rejected(format!("bad value: {error}")));
        }
    };

    match service.apply(id, key, &value) {
        Ok((actual, state)) => match state {
            Some(state) => json!({"actual": actual, "state": state}),
            None => json!({"actual": actual}),
        },
        Err(error) => error_response(error),
    }
}

fn events(service: &mut Service, object: &Map<String, JsonValue>) -> JsonValue {
    let Some(id) = string_field(object, "id") else {
        return error_response(ModuleError::Rejected("events needs an id".to_owned()));
    };
    let timeout = object
        .get("timeout_ms")
        .and_then(JsonValue::as_u64)
        .unwrap_or(0)
        .min(10_000);

    match service.events(id, timeout) {
        Ok(found) if found.is_empty() => json!({"timeout": true}),
        Ok(found) => json!({"events": found}),
        Err(error) => error_response(error),
    }
}

#[derive(Debug, Default)]
struct Service {
    entries: Vec<Entry>,
    by_id: HashMap<String, usize>,
}

#[derive(Debug)]
struct Entry {
    info: DeviceInfo,
    live: Option<Live>,
}

#[derive(Debug)]
struct Live {
    device: Device<Handle>,
    caps: Caps,
    last_battery: Option<(Option<u8>, bool)>,
    last_battery_at: Option<Instant>,
    /// Decoded onboard memory, read once and refreshed after each onboard write.
    onboard_state: Option<profiles::State>,
}

/// What enumeration actually proved about a device.
#[derive(Debug, Clone, Default)]
struct Caps {
    name: Option<String>,
    firmware: Option<String>,
    battery: bool,
    dpi: Option<DpiRange>,
    rates: Option<Vec<u16>>,
    rate_settable: bool,
    led: Option<LedState>,
    perkey: Option<PerKeyState>,
    legacy_led: bool,
    controls: Option<Vec<Control>>,
    /// True only when this PID's `0x1b04` remap write was verified on real
    /// hardware (descriptor table) *and* the probed control table offers
    /// at least one reprogrammable control with a non-self target. The
    /// second condition keeps a table like the G512's (group masks all
    /// zero: nothing to remap to) from presenting a dead editor.
    controls_writable: bool,
    onboard: Option<profiles::Caps>,
}

#[derive(Debug, Clone)]
struct Discovered {
    pid: u16,
    serial: Option<String>,
    product: Option<String>,
    paths: Vec<String>,
}

impl Service {
    fn enumerate(&mut self) -> Result<Vec<DeviceInfo>, ModuleError> {
        let discovered = discover();
        let mut entries: Vec<Entry> = Vec::new();
        let mut ids: HashMap<String, u32> = HashMap::new();

        for item in discovered {
            let mut device = match open_device(&item) {
                Ok(device) => device,
                Err(HidppError::PermissionDenied) => {
                    eprintln!(
                        "logitech-hidpp: permission denied for {:04x} on {:?}",
                        item.pid, item.paths
                    );
                    continue;
                }
                Err(error) => {
                    // A nearby USB product (e.g. an audio interface) can share a
                    // vendor id without speaking HID++; only surface this when
                    // the operator asked for diagnostics.
                    if std::env::var_os("CHARLOTTE_DEBUG").is_some() {
                        eprintln!(
                            "logitech-hidpp: {:04x} did not answer ({error}) on {:?}",
                            item.pid, item.paths
                        );
                    }
                    continue;
                }
            };

            let index = device.index();
            let table = descriptor::descriptor(item.pid);
            let initial_battery = device.battery().ok();
            let caps = probe(&mut device, table, initial_battery);
            let class = class_for(table, &caps);
            let id = unique_id(&item, &mut ids);
            let info = build_info(&item, &caps, table, class, index, id);
            let last_battery = initial_battery.map(|battery| (battery.level, battery.charging));
            entries.push(Entry {
                info,
                live: Some(Live {
                    device,
                    caps,
                    last_battery,
                    last_battery_at: Some(Instant::now()),
                    onboard_state: None,
                }),
            });
        }

        self.by_id = entries
            .iter()
            .enumerate()
            .map(|(position, entry)| (entry.info.id.clone(), position))
            .collect();
        self.entries = entries;
        Ok(self
            .entries
            .iter()
            .map(|entry| entry.info.clone())
            .collect())
    }

    fn open(&mut self, id: &str) -> Result<(), ModuleError> {
        // One-shot CLI calls open before enumerate; discover lazily.
        if !self.by_id.contains_key(id) {
            self.enumerate()?;
        }
        if self.by_id.contains_key(id) {
            Ok(())
        } else {
            Err(ModuleError::Disconnected(format!("unknown device {id:?}")))
        }
    }

    fn read(&mut self, id: &str) -> Result<Snapshot, ModuleError> {
        let position = self
            .by_id
            .get(id)
            .copied()
            .ok_or_else(|| ModuleError::Disconnected(format!("unknown device {id:?}")))?;
        read_entry(&mut self.entries[position])
    }

    fn apply(
        &mut self,
        id: &str,
        key: &str,
        value: &Value,
    ) -> Result<(Value, Option<BTreeMap<String, Value>>), ModuleError> {
        let position = self
            .by_id
            .get(id)
            .copied()
            .ok_or_else(|| ModuleError::Disconnected(format!("unknown device {id:?}")))?;
        let entry = &mut self.entries[position];
        let actual = apply_entry(entry, key, value)?;
        let state = read_entry(entry).ok().map(|snapshot| snapshot.state);
        Ok((actual, state))
    }

    fn events(&mut self, id: &str, timeout_ms: u64) -> Result<Vec<Event>, ModuleError> {
        let position = self
            .by_id
            .get(id)
            .copied()
            .ok_or_else(|| ModuleError::Disconnected(format!("unknown device {id:?}")))?;
        let entry = &mut self.entries[position];
        let device_id = entry.info.id.clone();
        let Some(live) = entry.live.as_mut() else {
            if timeout_ms > 0 {
                thread::sleep(Duration::from_millis(timeout_ms));
            }
            return Ok(Vec::new());
        };

        // Real notifications first: wait out the requested timeout for one,
        // reserving time for the fallback poll when one is due so the whole
        // reply stays inside the host's timeout plus its grace period.
        let due_at_entry = battery_poll_due(live);
        let wait_ms = if due_at_entry {
            timeout_ms.saturating_sub(POLL_RESERVE_MS)
        } else {
            timeout_ms
        };
        let wait_deadline = Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let remaining = wait_deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(i32::MAX as u128) as i32;
            match live.device.next_notification(remaining) {
                Ok(Some(Notification::Battery(battery) | Notification::LegacyBattery(battery))) => {
                    let current = (battery.level, battery.charging);
                    let changed = live.last_battery != Some(current);
                    live.last_battery = Some(current);
                    live.last_battery_at = Some(Instant::now());
                    if changed {
                        return Ok(vec![battery_event(&device_id, &battery, "notification")]);
                    }
                    // The device re-announced the state we already have;
                    // keep waiting out the remaining budget.
                }
                Ok(Some(Notification::Wireless(status))) => {
                    return Ok(vec![wireless_event(&device_id, &status)]);
                }
                Ok(Some(Notification::DivertedButtons(slots))) => {
                    return Ok(vec![buttons_event(&device_id, slots)]);
                }
                Ok(None) => break,
                Err(HidppError::PermissionDenied) => {
                    return Err(ModuleError::Busy(
                        "permission denied opening the device".to_owned(),
                    ));
                }
                Err(_) => break,
            }
            if Instant::now() >= wait_deadline {
                break;
            }
        }

        // Fallback: poll the battery only when no notification arrived and
        // the poll interval has elapsed.
        if battery_poll_due(live)
            && let Ok(battery) = live.device.battery()
        {
            let now = Instant::now();
            let current = (battery.level, battery.charging);
            let changed = live.last_battery.is_some() && live.last_battery != Some(current);
            live.last_battery = Some(current);
            live.last_battery_at = Some(now);
            if changed {
                return Ok(vec![battery_event(&device_id, &battery, "poll")]);
            }
        } else if battery_poll_due(live) {
            live.last_battery_at = Some(Instant::now());
        }
        Ok(Vec::new())
    }
}

/// Whether the fallback battery poll is due for this device.
fn battery_poll_due(live: &Live) -> bool {
    live.caps.battery
        && live
            .last_battery_at
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(BATTERY_POLL_SECONDS))
}

fn battery_event(device: &str, battery: &BatteryStatus, source: &str) -> Event {
    let mut data = Map::new();
    if let Some(percent) = battery.level {
        data.insert("percent".to_owned(), json!(percent));
    }
    data.insert("charging".to_owned(), json!(battery.charging));
    data.insert("source".to_owned(), json!(source));
    Event {
        device: device.to_owned(),
        kind: EventKind::Battery,
        data: Value::Other(JsonValue::Object(data)),
        extra: Extra::new(),
    }
}

fn wireless_event(device: &str, status: &WirelessStatus) -> Event {
    Event {
        device: device.to_owned(),
        kind: EventKind::Connection,
        data: Value::Other(json!({
            "status": status.status,
            "request": status.request,
            "reason": status.reason,
            "source": "notification",
        })),
        extra: Extra::new(),
    }
}

fn buttons_event(device: &str, slots: [u16; 4]) -> Event {
    let controls: Vec<u16> = slots.into_iter().filter(|cid| *cid != 0).collect();
    Event {
        device: device.to_owned(),
        kind: EventKind::Other("buttons".to_owned()),
        data: Value::Other(json!({
            "controls": controls,
            "source": "notification",
        })),
        extra: Extra::new(),
    }
}

fn discover() -> Vec<Discovered> {
    let nodes = match charlotte_hid::enumerate(&Filter {
        vid: Some(LOGITECH_VID),
        ..Filter::default()
    }) {
        Ok(nodes) => nodes,
        Err(error) => {
            eprintln!("logitech-hidpp: HID enumeration failed: {error}");
            return Vec::new();
        }
    };

    let mut devices: Vec<Discovered> = Vec::new();
    for node in nodes {
        let page = node.usage_page.unwrap_or(0);
        if page != 0xff00 && page != 0xff43 {
            continue;
        }

        let existing = devices.iter().position(|device| {
            device.pid == node.pid
                && match (&device.serial, &node.serial) {
                    (Some(left), Some(right)) => left == right,
                    (None, None) => device.product == node.product,
                    _ => false,
                }
        });

        match existing {
            Some(position) => {
                if !devices[position].paths.contains(&node.path) {
                    devices[position].paths.push(node.path);
                }
            }
            None => devices.push(Discovered {
                pid: node.pid,
                serial: node.serial,
                product: node.product,
                paths: vec![node.path],
            }),
        }
    }
    devices
}

fn open_device(item: &Discovered) -> Result<Device<Handle>, HidppError> {
    let mut last = HidppError::NoReply;
    for path in &item.paths {
        match charlotte_hid::open(path) {
            Ok(handle) => match Device::new(handle) {
                Ok(device) => return Ok(device),
                Err(HidppError::PermissionDenied) => return Err(HidppError::PermissionDenied),
                Err(error) => last = error,
            },
            Err(error) => {
                let mapped = HidppError::from(error);
                if mapped == HidppError::PermissionDenied || last != HidppError::PermissionDenied {
                    last = mapped;
                }
            }
        }
    }
    Err(last)
}

fn probe(
    device: &mut Device<Handle>,
    table: Option<&DeviceDescriptor>,
    initial_battery: Option<BatteryStatus>,
) -> Caps {
    let name = device.name().ok();
    let firmware = device
        .firmware()
        .ok()
        .map(|entities| firmware::display(&entities));

    // Probed range only: with no probed range the DPI setting is omitted.
    let dpi = device.dpi().ok().and_then(|state| state.range);

    let rate_settable = device.feature(0x1814).is_some() || device.feature(0x8060).is_some();
    let current_rate = device.report_rate().ok();
    let rates = current_rate.map(|current| {
        let mut list = device.report_rates().unwrap_or_default();
        list.push(current);
        list.retain(|rate| *rate > 0);
        list.sort_unstable_by(|left, right| right.cmp(left));
        list.dedup();
        list
    });

    let led = device.led_effects().ok();
    let perkey = device.per_key().ok();
    let legacy_led = led.is_none() && device.legacy_led().ok().is_some();
    let controls = device.controls().ok();
    let controls_writable = table.is_some_and(|entry| entry.remap_verified)
        && controls
            .as_ref()
            .is_some_and(|table| controls::any_remappable(table));
    let onboard = profiles::probe(device);

    Caps {
        name,
        firmware,
        battery: initial_battery.is_some(),
        dpi,
        rates,
        rate_settable,
        led,
        perkey,
        legacy_led,
        controls,
        controls_writable,
        onboard,
    }
}

fn class_for(table: Option<&DeviceDescriptor>, caps: &Caps) -> DeviceClass {
    if let Some(table) = table {
        return table.class;
    }
    if caps.dpi.is_some() {
        DeviceClass::Mouse
    } else if caps.controls.is_some() && caps.rates.is_some() {
        DeviceClass::Keyboard
    } else if caps.led.is_some() {
        DeviceClass::Headset
    } else {
        DeviceClass::Mouse
    }
}

fn unique_id(item: &Discovered, seen: &mut HashMap<String, u32>) -> String {
    let key = item
        .serial
        .as_deref()
        .map(slug)
        .filter(|key| !key.is_empty())
        .or_else(|| {
            item.product
                .as_deref()
                .map(slug)
                .filter(|key| !key.is_empty())
        })
        .unwrap_or_else(|| "device".to_owned());
    let base = format!("{:04x}-{key}", item.pid);
    let count = seen.entry(base.clone()).or_insert(0);
    *count += 1;
    if *count == 1 {
        base
    } else {
        format!("{base}-{count}")
    }
}

fn slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_owned()
}

fn build_info(
    item: &Discovered,
    caps: &Caps,
    table: Option<&DeviceDescriptor>,
    class: DeviceClass,
    index: u8,
    id: String,
) -> DeviceInfo {
    let model = caps
        .name
        .clone()
        .or_else(|| table.map(|entry| entry.name.to_owned()))
        .or_else(|| item.product.clone())
        .unwrap_or_else(|| "Logitech device".to_owned());
    let wireframe = table
        .map(|entry| entry.wireframe.to_owned())
        .unwrap_or_else(|| class.generic_wireframe().to_owned());
    let transport = if index == 0xff {
        // HID++ 0xff is the direct/wired device index, not a receiver slot.
        Transport::Usb
    } else {
        Transport::Receiver { slot: index }
    };
    let settings = build_settings(caps, item.pid);
    let panels = build_panels(&settings);

    DeviceInfo {
        id,
        vendor: "Logitech".to_owned(),
        model,
        pid: item.pid,
        unit_id: item.serial.clone(),
        transport,
        wireframe: Some(wireframe),
        class: Some(class.as_str().to_owned()),
        panels,
        settings,
        extra: Extra::new(),
    }
}

fn readout(label: &str, unit: Option<&str>) -> SettingCaps {
    let mut caps = SettingCaps::new(SettingKind::Readout, label);
    caps.unit = unit.map(str::to_owned);
    caps
}

fn build_settings(caps: &Caps, pid: u16) -> BTreeMap<String, SettingCaps> {
    let mut settings = BTreeMap::new();

    if caps.battery {
        settings.insert("battery.level".to_owned(), readout("Battery", Some("%")));
        settings.insert("battery.charging".to_owned(), readout("Charging", None));
    }
    if caps.name.is_some() {
        settings.insert("device.name".to_owned(), readout("Device name", None));
    }
    if caps.firmware.is_some() {
        settings.insert("device.firmware".to_owned(), readout("Firmware", None));
    }
    if let Some(range) = caps.dpi {
        let mut dpi = SettingCaps::new(SettingKind::Slider, "DPI");
        dpi.min = Some(f64::from(range.min));
        dpi.max = Some(f64::from(range.max));
        dpi.step = Some(f64::from(range.step.max(1)));
        dpi.unit = Some("dpi".to_owned());
        settings.insert("pointer.dpi".to_owned(), dpi);
    }
    if let Some(rates) = &caps.rates {
        if caps.rate_settable {
            let mut rate = SettingCaps::new(SettingKind::Enum, "Report rate");
            rate.options = rates
                .iter()
                .map(|hz| EnumOption {
                    value: Value::Int(i64::from(*hz)),
                    label: format!("{hz} Hz"),
                    extra: Extra::new(),
                })
                .collect();
            settings.insert("pointer.report_rate".to_owned(), rate);
        } else {
            settings.insert(
                "pointer.report_rate".to_owned(),
                readout("Report rate", None),
            );
        }
    }
    if let Some(state) = &caps.perkey
        && let Some(layout) = perkey::layout_for(pid, state)
    {
        let mut keys = SettingCaps::new(SettingKind::Matrix, "Per-key lighting");
        keys.layout = Some(layout);
        settings.insert(perkey::SETTING_KEY.to_owned(), keys);
    }
    if let Some(led) = &caps.led {
        let mut effect = SettingCaps::new(SettingKind::Zones, "Lighting effect");
        effect.zones = led
            .zones
            .iter()
            .map(|state| Zone {
                id: state.zone.id(),
                label: state.zone.label(),
                extra: Extra::new(),
            })
            .collect();
        settings.insert("lighting.effect".to_owned(), effect);
    } else if caps.legacy_led {
        let mut brightness = SettingCaps::new(SettingKind::Slider, "Brightness");
        brightness.min = Some(0.0);
        brightness.max = Some(100.0);
        brightness.step = Some(100.0);
        brightness.unit = Some("%".to_owned());
        settings.insert("lighting.brightness".to_owned(), brightness);
    }
    if let Some(controls) = &caps.controls {
        settings.insert("buttons.count".to_owned(), readout("Buttons", None));
        let mut map = SettingCaps::new(SettingKind::Buttons, "Button actions");
        map.buttons = controls
            .iter()
            .map(|control| ButtonCaps {
                id: format!("c{}", control.index),
                label: format!("Button 0x{:04x}", control.control_id),
                extra: Extra::new(),
            })
            .collect();
        // Writable only where probing + the descriptor table proved a real
        // remap target exists; otherwise the shell shows it as a table.
        map.extra.insert(
            "writable".to_owned(),
            JsonValue::Bool(caps.controls_writable),
        );
        if caps.controls_writable {
            map.extra.insert(
                "action_format".to_owned(),
                json!("0x<task id> of the target action, or default"),
            );
        }
        settings.insert("buttons.map".to_owned(), map);
    }
    if let Some(onboard) = &caps.onboard {
        settings.extend(profiles::settings(onboard, pid));
    }
    settings
}

fn build_panels(settings: &BTreeMap<String, SettingCaps>) -> Vec<Panel> {
    let mut panels = Vec::new();
    let mut order = 0;

    let lighting: Vec<String> = ["lighting.effect", "lighting.brightness", "lighting.keys"]
        .into_iter()
        .filter(|key| settings.contains_key(*key))
        .map(str::to_owned)
        .collect();
    push_panel(&mut panels, &mut order, "lighting", "Lighting", lighting);

    let performance: Vec<String> = ["pointer.dpi", "pointer.report_rate"]
        .into_iter()
        .filter(|key| settings.contains_key(*key))
        .map(str::to_owned)
        .collect();
    push_panel(
        &mut panels,
        &mut order,
        "performance",
        "Performance",
        performance,
    );

    let buttons: Vec<String> = [
        "buttons.count",
        "buttons.map",
        profiles::BUTTONS_KEY,
        profiles::MACROS_KEY,
    ]
    .into_iter()
    .filter(|key| settings.contains_key(*key))
    .map(str::to_owned)
    .collect();
    push_panel(&mut panels, &mut order, "buttons", "Buttons", buttons);

    let device: Vec<String> = [
        "battery.level",
        "battery.charging",
        "device.name",
        "device.firmware",
    ]
    .into_iter()
    .filter(|key| settings.contains_key(*key))
    .map(str::to_owned)
    .collect();
    push_panel(&mut panels, &mut order, "device", "Device", device);

    panels
}

fn push_panel(
    panels: &mut Vec<Panel>,
    order: &mut i32,
    id: &str,
    label: &str,
    settings: Vec<String>,
) {
    if settings.is_empty() {
        return;
    }
    panels.push(Panel {
        id: id.to_owned(),
        label: label.to_owned(),
        order: *order,
        icon: None,
        settings,
        extra: Extra::new(),
    });
    *order += 1;
}

fn read_entry(entry: &mut Entry) -> Result<Snapshot, ModuleError> {
    let pid = entry.info.pid;
    let caps = entry
        .live
        .as_ref()
        .ok_or_else(|| ModuleError::Disconnected("device is not open".to_owned()))?
        .caps
        .clone();
    let live = entry
        .live
        .as_mut()
        .ok_or_else(|| ModuleError::Disconnected("device is not open".to_owned()))?;

    let mut state: BTreeMap<String, Value> = BTreeMap::new();
    if let Some(name) = &caps.name {
        state.insert("device.name".to_owned(), Value::from(name.as_str()));
    }
    if let Some(firmware) = &caps.firmware {
        state.insert("device.firmware".to_owned(), Value::from(firmware.as_str()));
    }

    let battery = if caps.battery {
        live.device.battery().ok()
    } else {
        None
    };
    if let Some(battery) = battery {
        if let Some(level) = battery.level {
            state.insert("battery.level".to_owned(), Value::Int(i64::from(level)));
        }
        state.insert("battery.charging".to_owned(), Value::Bool(battery.charging));
    }

    if caps.dpi.is_some()
        && let Ok(dpi) = live.device.dpi()
    {
        state.insert("pointer.dpi".to_owned(), Value::Int(i64::from(dpi.current)));
    }
    if caps.rates.is_some()
        && let Ok(rate) = live.device.report_rate()
    {
        state.insert(
            "pointer.report_rate".to_owned(),
            Value::Int(i64::from(rate)),
        );
    }

    if caps.led.is_some() {
        if let Ok(led) = live.device.led_effects() {
            state.insert("lighting.effect".to_owned(), Value::Other(led_json(&led)));
        }
    } else if caps.legacy_led
        && let Ok(on) = live.device.legacy_led()
    {
        state.insert(
            "lighting.brightness".to_owned(),
            Value::Int(if on { 100 } else { 0 }),
        );
    }

    if let Some(probed) = &caps.perkey
        && perkey::layout_for(pid, probed).is_some()
    {
        let fresh = live.device.per_key().ok().unwrap_or_else(|| probed.clone());
        state.insert(
            perkey::SETTING_KEY.to_owned(),
            Value::Other(perkey::state_json(pid, &fresh)),
        );
    }

    if caps.controls.is_some()
        && let Ok(controls) = live.device.controls()
    {
        state.insert(
            "buttons.count".to_owned(),
            Value::Int(controls.len() as i64),
        );
        let reportings: Vec<Option<Reporting>> = controls
            .iter()
            .map(|control| live.device.control_reporting(control.control_id).ok())
            .collect();
        state.insert(
            "buttons.map".to_owned(),
            Value::Other(controls_json(&controls, &reportings)),
        );
    }

    if let Some(onboard) = &caps.onboard {
        if live.onboard_state.is_none() {
            live.onboard_state = profiles::read_state(&mut live.device, onboard).ok();
        }
        if let Some(decoded) = &live.onboard_state {
            state.insert(
                profiles::BUTTONS_KEY.to_owned(),
                Value::Other(decoded.buttons.clone()),
            );
            state.insert(
                profiles::MACROS_KEY.to_owned(),
                Value::Other(decoded.macros.clone()),
            );
        }
    }

    if let Some(battery) = battery {
        live.last_battery = Some((battery.level, battery.charging));
        live.last_battery_at = Some(Instant::now());
    }

    Ok(Snapshot {
        state,
        sensors: Vec::new(),
        extra: Extra::new(),
    })
}

fn apply_entry(entry: &mut Entry, key: &str, value: &Value) -> Result<Value, ModuleError> {
    if !entry.info.settings.contains_key(key) {
        return Err(ModuleError::Unsupported(format!("unknown setting {key:?}")));
    }
    if key.starts_with("battery.")
        || key.starts_with("device.")
        || (key.starts_with("buttons.") && key != "buttons.map")
    {
        return Err(ModuleError::Unsupported(format!("{key} is read-only")));
    }

    let pid = entry.info.pid;
    let caps = entry
        .live
        .as_ref()
        .ok_or_else(|| ModuleError::Disconnected("device is not open".to_owned()))?
        .caps
        .clone();
    let live = entry
        .live
        .as_mut()
        .ok_or_else(|| ModuleError::Disconnected("device is not open".to_owned()))?;

    match key {
        "pointer.dpi" => {
            let requested = value
                .as_i64()
                .ok_or_else(|| ModuleError::Rejected("dpi must be a number".to_owned()))?;
            if requested < 0 {
                return Err(ModuleError::Rejected("dpi must be positive".to_owned()));
            }
            let range = caps
                .dpi
                .ok_or_else(|| ModuleError::Unsupported("dpi is not supported".to_owned()))?;
            let wanted = range.quantise(requested.min(i64::from(u16::MAX)) as u16);
            let actual = live
                .device
                .set_dpi(wanted)
                .map_err(|error| apply_error(error, "set dpi"))?;
            Ok(Value::Int(i64::from(actual)))
        }
        "pointer.report_rate" => {
            let requested = value
                .as_i64()
                .ok_or_else(|| ModuleError::Rejected("report rate must be a number".to_owned()))?;
            if requested <= 0 {
                return Err(ModuleError::Rejected(
                    "report rate must be positive".to_owned(),
                ));
            }
            if !caps.rate_settable {
                return Err(ModuleError::Unsupported(
                    "report rate is not settable on this device".to_owned(),
                ));
            }
            let rates = caps.rates.as_ref().ok_or_else(|| {
                ModuleError::Unsupported("report rate is not supported".to_owned())
            })?;
            let wanted = u16::try_from(requested)
                .ok()
                .filter(|hz| rates.contains(hz))
                .ok_or_else(|| {
                    ModuleError::Rejected(format!("report rate {requested} Hz is not offered"))
                })?;
            let actual = live
                .device
                .set_report_rate(wanted)
                .map_err(|error| apply_error(error, "set report rate"))?;
            Ok(Value::Int(i64::from(actual)))
        }
        "lighting.brightness" => {
            let requested = value
                .as_i64()
                .ok_or_else(|| ModuleError::Rejected("brightness must be a number".to_owned()))?;
            if !(0..=100).contains(&requested) {
                return Err(ModuleError::Rejected(
                    "brightness must be 0..=100".to_owned(),
                ));
            }
            let actual = live
                .device
                .set_legacy_led(requested > 0)
                .map_err(|error| apply_error(error, "set brightness"))?;
            Ok(Value::Int(if actual { 100 } else { 0 }))
        }
        "lighting.effect" => {
            let led = caps.led.as_ref().ok_or_else(|| {
                ModuleError::Unsupported("lighting effects are not supported".to_owned())
            })?;
            let raw = serde_json::to_value(value).unwrap_or(JsonValue::Null);
            let object = raw.as_object().ok_or_else(|| {
                ModuleError::Rejected("effect value must be an object".to_owned())
            })?;
            if object.is_empty() {
                return Err(ModuleError::Rejected(
                    "effect value must name at least one zone".to_owned(),
                ));
            }
            // Validate every zone before writing any of them.
            let mut planned: Vec<(u8, LedEffect)> = Vec::with_capacity(object.len());
            for (zone_id, zone_value) in object {
                let zone = led
                    .zones
                    .iter()
                    .find(|state| state.zone.id() == *zone_id)
                    .ok_or_else(|| ModuleError::Rejected(format!("unknown zone {zone_id:?}")))?;
                let effect = parse_effect(zone_value)?;
                planned.push((zone.zone.index, effect));
            }
            for (index, effect) in &planned {
                live.device
                    .set_led_effect(*index, effect)
                    .map_err(|error| apply_error(error, "set lighting effect"))?;
            }
            let state = live
                .device
                .led_effects()
                .map_err(|error| apply_error(error, "read lighting effect"))?;
            Ok(Value::Other(led_json(&state)))
        }
        "buttons.map" => {
            if !caps.controls_writable {
                return Err(ModuleError::Unsupported(
                    "buttons.map is read-only on this device".to_owned(),
                ));
            }
            let controls = caps.controls.as_ref().ok_or_else(|| {
                ModuleError::Unsupported("button controls are not available".to_owned())
            })?;
            let raw = serde_json::to_value(value).unwrap_or(JsonValue::Null);
            apply_buttons_map(&mut live.device, controls, &raw)
        }
        perkey::SETTING_KEY => {
            let state = caps.perkey.as_ref().ok_or_else(|| {
                ModuleError::Unsupported("per-key lighting is not supported".to_owned())
            })?;
            if perkey::layout_for(pid, state).is_none() {
                return Err(ModuleError::Unsupported(
                    "per-key lighting is not available on this device".to_owned(),
                ));
            }
            let raw = serde_json::to_value(value).unwrap_or(JsonValue::Null);
            let updates = perkey::plan_apply(pid, state, &raw)?;
            live.device
                .set_per_key(&updates)
                .map_err(|error| apply_error(error, "set per-key lighting"))?;
            let fresh = live
                .device
                .per_key()
                .map_err(|error| apply_error(error, "read per-key lighting"))?;
            Ok(Value::Other(perkey::state_json(pid, &fresh)))
        }
        profiles::BUTTONS_KEY | profiles::MACROS_KEY => {
            let onboard = caps.onboard.as_ref().ok_or_else(|| {
                ModuleError::Unsupported("onboard profiles are not available".to_owned())
            })?;
            let raw = serde_json::to_value(value).unwrap_or(JsonValue::Null);
            // Whatever happens, re-read next time rather than trust the cache.
            live.onboard_state = None;
            let decoded = if key == profiles::BUTTONS_KEY {
                profiles::apply_buttons(&mut live.device, onboard, &raw)?
            } else {
                profiles::apply_macros(&mut live.device, onboard, &raw)?
            };
            let actual = if key == profiles::BUTTONS_KEY {
                decoded.buttons.clone()
            } else {
                decoded.macros.clone()
            };
            live.onboard_state = Some(decoded);
            Ok(Value::Other(actual))
        }
        other => Err(ModuleError::Unsupported(format!(
            "setting {other:?} is not writable"
        ))),
    }
}

fn apply_error(error: HidppError, action: &str) -> ModuleError {
    match error {
        HidppError::Unsupported => {
            ModuleError::Unsupported(format!("device does not support {action}"))
        }
        HidppError::PermissionDenied => {
            ModuleError::Busy("permission denied opening the device".to_owned())
        }
        HidppError::NoReply | HidppError::Io(_) => {
            ModuleError::Busy(format!("device did not answer while trying to {action}"))
        }
        HidppError::Error(code) => {
            ModuleError::Rejected(format!("device rejected {action} with error {code:#04x}"))
        }
        HidppError::Short => {
            ModuleError::Rejected(format!("device sent a malformed reply for {action}"))
        }
        HidppError::Verify(message) => ModuleError::Rejected(format!("{action}: {message}")),
    }
}

fn parse_effect(value: &JsonValue) -> Result<LedEffect, ModuleError> {
    let object = value
        .as_object()
        .ok_or_else(|| ModuleError::Rejected("effect must be an object".to_owned()))?;
    let kind = object
        .get("effect")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| ModuleError::Rejected("effect needs an effect name".to_owned()))?;

    let color = match object.get("color").and_then(JsonValue::as_str) {
        Some(text) => Some(
            Rgb::parse(text)
                .ok_or_else(|| ModuleError::Rejected(format!("bad colour {text:?}")))?,
        ),
        None => None,
    };
    let intensity = object
        .get("intensity")
        .and_then(JsonValue::as_i64)
        .unwrap_or(100)
        .clamp(0, 100) as u8;
    let period = object
        .get("period")
        .and_then(JsonValue::as_i64)
        .unwrap_or(3000)
        .clamp(0, i64::from(u16::MAX)) as u16;

    match kind {
        "off" => Ok(LedEffect::off()),
        "fixed" => {
            let color =
                color.ok_or_else(|| ModuleError::Rejected("fixed needs a colour".to_owned()))?;
            Ok(LedEffect::fixed(color))
        }
        "breathing" => {
            let color = color
                .ok_or_else(|| ModuleError::Rejected("breathing needs a colour".to_owned()))?;
            Ok(LedEffect::breathing(color, intensity, period))
        }
        "cycle" => Ok(LedEffect::cycle(intensity, period)),
        other => Err(ModuleError::Rejected(format!(
            "unsupported effect {other:?}"
        ))),
    }
}

fn led_json(state: &LedState) -> JsonValue {
    let mut object = Map::new();
    for state in &state.zones {
        object.insert(state.zone.id(), effect_json(&state.effect));
    }
    JsonValue::Object(object)
}

fn effect_json(effect: &LedEffect) -> JsonValue {
    json!({
        "effect": effect.name(),
        "color": effect.color.map(Rgb::to_hex),
        "intensity": effect.intensity,
        "period": effect.period,
        "mode": effect.mode,
    })
}

/// Serialise the control table with each control's *effective* action:
/// `task` is the default task of the control it is currently mapped to
/// (`mapped_to`, itself when unmapped), `default_task` its own default.
/// A control whose reporting state could not be read shows as unmapped.
fn controls_json(controls: &[Control], reportings: &[Option<Reporting>]) -> JsonValue {
    JsonValue::Array(
        controls
            .iter()
            .enumerate()
            .map(|(position, control)| {
                let mapped_to = reportings
                    .get(position)
                    .copied()
                    .flatten()
                    .map(|reporting| reporting.effective_mapped_to())
                    .unwrap_or(control.control_id);
                let task = controls
                    .iter()
                    .find(|candidate| candidate.control_id == mapped_to)
                    .map(|candidate| candidate.task_id)
                    .unwrap_or(control.task_id);
                json!({
                    "id": format!("c{}", control.index),
                    "index": control.index,
                    "control": control.control_id,
                    "mapped_to": mapped_to,
                    "task": task,
                    "default_task": control.task_id,
                    "flags": control.flags,
                })
            })
            .collect(),
    )
}

/// Parse a `buttons.map` apply value into validated `(control_id,
/// target_control_id)` pairs.
///
/// Accepted shapes: an object `{"c3": "0x0056"}` (what the app sends; the
/// action is the target action's task id as shown in the state, or
/// `"default"`), or the array form of [`controls_json`] fed back. A numeric
/// action is read as a task id first, then as a control id. Every entry is
/// validated against the probed table — reprogrammable flag and group-mask
/// targets — before the caller writes anything.
fn parse_buttons_map(
    raw: &JsonValue,
    controls: &[Control],
) -> Result<BTreeMap<u16, u16>, ModuleError> {
    let rejected = |message: String| ModuleError::Rejected(message);
    let mut planned: BTreeMap<u16, u16> = BTreeMap::new();

    fn plan_one(
        planned: &mut BTreeMap<u16, u16>,
        controls: &[Control],
        cid: u16,
        action: &JsonValue,
    ) -> Result<(), ModuleError> {
        let rejected = |message: String| ModuleError::Rejected(message);
        let source = controls
            .iter()
            .find(|control| control.control_id == cid)
            .ok_or_else(|| rejected(format!("unknown button control {cid:#06x}")))?;
        let target = resolve_button_action(action, cid, controls)?;
        // Restoring a control to its own action is always allowed through
        // (it is a no-op unless the control was somehow mapped elsewhere);
        // the app merges the full current map into every edit, so
        // unchanged entries for non-reprogrammable controls must not fail
        // the whole apply. Real changes are checked again in `set_mapped`.
        if target != cid && source.flags & controls::FLAG_REPROGRAMMABLE == 0 {
            return Err(rejected(format!("button {cid:#06x} is not reprogrammable")));
        }
        if !controls::remappable_targets(controls, cid).contains(&target) {
            return Err(rejected(format!(
                "action {target:#06x} is not available for button {cid:#06x}"
            )));
        }
        planned.insert(cid, target);
        Ok(())
    }

    match raw {
        JsonValue::Object(map) => {
            for (id, action) in map {
                let cid = button_cid(id, controls)?;
                plan_one(&mut planned, controls, cid, action)?;
            }
        }
        JsonValue::Array(items) => {
            for item in items {
                let object = item
                    .as_object()
                    .ok_or_else(|| rejected("buttons.map entries must be objects".to_owned()))?;
                let cid = match object.get("id").and_then(JsonValue::as_str) {
                    Some(id) => button_cid(id, controls)?,
                    None => {
                        let index = object
                            .get("index")
                            .and_then(JsonValue::as_u64)
                            .ok_or_else(|| rejected("buttons.map entry needs an id".to_owned()))?;
                        controls
                            .iter()
                            .find(|control| u64::from(control.index) == index)
                            .map(|control| control.control_id)
                            .ok_or_else(|| rejected(format!("unknown button index {index}")))?
                    }
                };
                let action = object
                    .get("mapped_to")
                    .filter(|_| object.get("task").is_none())
                    .or_else(|| object.get("task"))
                    .or_else(|| object.get("mapped_to"))
                    .ok_or_else(|| rejected("buttons.map entry needs a task".to_owned()))?;
                // A bare `mapped_to` number names a control id directly;
                // anything else goes through the task-id vocabulary.
                if object.get("task").is_none()
                    && let Some(target) = action.as_u64().and_then(|v| u16::try_from(v).ok())
                {
                    let source = controls
                        .iter()
                        .find(|control| control.control_id == cid)
                        .expect("cid resolved above");
                    if target != cid && source.flags & controls::FLAG_REPROGRAMMABLE == 0 {
                        return Err(rejected(format!("button {cid:#06x} is not reprogrammable")));
                    }
                    if !controls::remappable_targets(controls, cid).contains(&target) {
                        return Err(rejected(format!(
                            "action {target:#06x} is not available for button {cid:#06x}"
                        )));
                    }
                    planned.insert(cid, target);
                } else {
                    plan_one(&mut planned, controls, cid, action)?;
                }
            }
        }
        _ => {
            return Err(rejected(
                "buttons.map value must be an object of button id to action".to_owned(),
            ));
        }
    }
    if planned.is_empty() {
        return Err(rejected("buttons.map value names no buttons".to_owned()));
    }
    Ok(planned)
}

fn button_cid(id: &str, controls: &[Control]) -> Result<u16, ModuleError> {
    let index: usize = id
        .strip_prefix('c')
        .and_then(|digits| digits.parse().ok())
        .ok_or_else(|| ModuleError::Rejected(format!("unknown button id {id:?}")))?;
    controls
        .iter()
        .find(|control| usize::from(control.index) == index)
        .map(|control| control.control_id)
        .ok_or_else(|| ModuleError::Rejected(format!("unknown button id {id:?}")))
}

/// Resolve one action value to a target control id. Strings are `"default"`
/// (the button's own action), a `0x…` hex task id, or a decimal task id —
/// the vocabulary the state display shows. Numbers are task ids, falling
/// back to control ids when no control carries that task.
fn resolve_button_action(
    action: &JsonValue,
    source_cid: u16,
    controls: &[Control],
) -> Result<u16, ModuleError> {
    let rejected = |message: String| ModuleError::Rejected(message);
    let value: u32 = match action {
        JsonValue::String(text) => {
            let text = text.trim();
            if text == "default" || text == "self" {
                return Ok(source_cid);
            }
            let parsed = text
                .strip_prefix("0x")
                .or_else(|| text.strip_prefix("0X"))
                .map(|hex| u32::from_str_radix(hex, 16))
                .unwrap_or_else(|| text.parse::<u32>());
            parsed.map_err(|_| rejected(format!("bad button action {text:?}")))?
        }
        JsonValue::Number(number) => u32::try_from(number.as_u64().unwrap_or(u64::MAX))
            .map_err(|_| rejected("button action is out of range".to_owned()))?,
        _ => {
            return Err(rejected(
                "button action must be a string or number".to_owned(),
            ));
        }
    };
    let wanted =
        u16::try_from(value).map_err(|_| rejected("button action is out of range".to_owned()))?;

    let by_task: Vec<u16> = controls
        .iter()
        .filter(|control| control.task_id == wanted)
        .map(|control| control.control_id)
        .collect();
    match by_task.len() {
        1 => return Ok(by_task[0]),
        0 => {}
        _ => {
            return Err(rejected(format!(
                "button action {wanted:#06x} is ambiguous on this device"
            )));
        }
    }
    if controls.iter().any(|control| control.control_id == wanted) {
        return Ok(wanted);
    }
    Err(rejected(format!("unknown button action {wanted:#06x}")))
}

/// Apply a validated `buttons.map` value: write only the buttons whose
/// effective mapping changes, verify each by read-back (inside
/// `controls::set_mapped`), and roll earlier writes back if a later one
/// fails. Returns the full map read back from the device.
fn apply_buttons_map<T: charlotte_hidpp::HidppTransport>(
    device: &mut Device<T>,
    controls: &[Control],
    raw: &JsonValue,
) -> Result<Value, ModuleError> {
    let planned = parse_buttons_map(raw, controls)?;

    let mut reportings: Vec<Option<Reporting>> = Vec::with_capacity(controls.len());
    for control in controls {
        reportings.push(device.control_reporting(control.control_id).ok());
    }
    if reportings.iter().any(Option::is_none) {
        return Err(ModuleError::Busy(
            "could not read the current button mapping".to_owned(),
        ));
    }

    let mut writes: Vec<(u16, u16, u16)> = Vec::new(); // (cid, target, previous)
    for (cid, target) in &planned {
        let current = reportings
            .iter()
            .flatten()
            .find(|reporting| reporting.control_id == *cid)
            .expect("every control was read above");
        let previous = current.effective_mapped_to();
        if previous != *target {
            writes.push((*cid, *target, previous));
        }
    }

    let mut applied: Vec<(u16, u16)> = Vec::new(); // (cid, previous)
    for (cid, target, previous) in &writes {
        match controls::set_mapped(device, controls, *cid, *target) {
            Ok(_) => applied.push((*cid, *previous)),
            Err(error) => {
                for (done_cid, done_previous) in applied.iter().rev() {
                    if let Err(rollback) =
                        controls::set_mapped(device, controls, *done_cid, *done_previous)
                    {
                        eprintln!(
                            "logitech-hidpp: rollback of button {done_cid:#06x} failed: {rollback}"
                        );
                    }
                }
                return Err(apply_error(error, "remap button"));
            }
        }
    }

    let after: Vec<Option<Reporting>> = controls
        .iter()
        .map(|control| device.control_reporting(control.control_id).ok())
        .collect();
    Ok(Value::Other(controls_json(controls, &after)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_is_lowercase_and_dash_separated() {
        assert_eq!(slug("207334724E46"), "207334724e46");
        assert_eq!(slug("G502 X Plus"), "g502-x-plus");
        assert_eq!(slug("---"), "");
    }

    #[test]
    fn fixed_effect_requires_a_colour_and_parses() {
        assert!(parse_effect(&json!({"effect": "fixed"})).is_err());
        let effect = parse_effect(&json!({"effect": "fixed", "color": "#00FF00"})).unwrap();
        assert_eq!(effect, LedEffect::fixed(Rgb { r: 0, g: 255, b: 0 }));
    }

    #[test]
    fn breathing_and_cycle_effects_parse() {
        let breathing = parse_effect(&json!({
            "effect": "breathing",
            "color": "#102030",
            "intensity": 40,
            "period": 2500
        }))
        .unwrap();
        assert_eq!(breathing.period, 2500);
        assert_eq!(breathing.intensity, 40);

        let cycle =
            parse_effect(&json!({"effect": "cycle", "intensity": 70, "period": 1000})).unwrap();
        assert_eq!(cycle.period, 1000);
        assert!(cycle.color.is_none());
    }

    #[test]
    fn off_effect_needs_nothing_else() {
        assert_eq!(
            parse_effect(&json!({"effect": "off"})).unwrap(),
            LedEffect::off()
        );
    }

    #[test]
    fn unknown_effect_is_rejected() {
        assert!(parse_effect(&json!({"effect": "sparkle"})).is_err());
    }

    #[test]
    fn led_state_serialises_zone_ids() {
        let zone = charlotte_hidpp::features::lighting::LedZone {
            index: 0,
            location: 2,
            effect_count: 2,
            persistency: 0,
        };
        let state = LedState {
            zones: vec![charlotte_hidpp::features::lighting::LedZoneState {
                zone,
                effect: LedEffect::fixed(Rgb { r: 1, g: 2, b: 3 }),
            }],
        };
        let value = led_json(&state);
        assert_eq!(value["logo"]["effect"], "fixed");
        assert_eq!(value["logo"]["color"], "#010203");
    }

    #[test]
    fn battery_event_carries_percent_charging_and_source() {
        let battery = BatteryStatus {
            level: Some(87),
            level_flags: 8,
            status: 1,
            charging: true,
            external_power: true,
        };
        let event = battery_event("dev-1", &battery, "notification");
        assert_eq!(event.device, "dev-1");
        assert_eq!(event.kind, EventKind::Battery);
        let data = serde_json::to_value(&event.data).unwrap();
        assert_eq!(data["percent"], 87);
        assert_eq!(data["charging"], true);
        assert_eq!(data["source"], "notification");

        let unknown = BatteryStatus {
            level: None,
            ..battery
        };
        let data = serde_json::to_value(&battery_event("dev-1", &unknown, "poll").data).unwrap();
        assert!(data.get("percent").is_none(), "unknown level stays absent");
        assert_eq!(data["source"], "poll");
    }

    #[test]
    fn wireless_and_buttons_events_keep_their_raw_facts() {
        let wireless = wireless_event(
            "dev-1",
            &WirelessStatus {
                status: 1,
                request: 1,
                reason: 1,
            },
        );
        assert_eq!(wireless.kind, EventKind::Connection);
        let data = serde_json::to_value(&wireless.data).unwrap();
        assert_eq!(data["status"], 1);
        assert_eq!(data["request"], 1);
        assert_eq!(data["reason"], 1);

        let buttons = buttons_event("dev-1", [0x56, 0, 0x5a, 0]);
        assert_eq!(buttons.kind, EventKind::Other("buttons".to_owned()));
        let data = serde_json::to_value(&buttons.data).unwrap();
        assert_eq!(data["controls"], json!([86, 90]));

        let released = buttons_event("dev-1", [0, 0, 0, 0]);
        let data = serde_json::to_value(&released.data).unwrap();
        assert_eq!(data["controls"], json!([]));
    }

    #[test]
    fn read_only_keys_are_rejected_by_apply() {
        let mut info = DeviceInfo {
            id: "d".to_owned(),
            vendor: "Logitech".to_owned(),
            model: "M".to_owned(),
            pid: 1,
            unit_id: None,
            transport: Transport::Usb,
            wireframe: None,
            class: None,
            panels: Vec::new(),
            settings: BTreeMap::new(),
            extra: Extra::new(),
        };
        info.settings
            .insert("device.firmware".to_owned(), readout("Firmware", None));
        let mut entry = Entry { info, live: None };
        assert!(matches!(
            apply_entry(&mut entry, "device.firmware", &Value::from("x")),
            Err(ModuleError::Unsupported(_))
        ));
    }

    fn fake_controls() -> Vec<Control> {
        let mk = |index, cid, task, flags, group, group_mask| Control {
            index,
            control_id: cid,
            task_id: task,
            flags,
            position: 0,
            group,
            group_mask,
        };
        use charlotte_hidpp::features::controls::{FLAG_MOUSE, FLAG_REPROGRAMMABLE};
        vec![
            mk(0, 0x53, 0x53, FLAG_REPROGRAMMABLE | FLAG_MOUSE, 1, 0b110),
            mk(1, 0x56, 0x56, FLAG_REPROGRAMMABLE | FLAG_MOUSE, 2, 0),
            mk(2, 0x57, 0x57, FLAG_MOUSE, 3, 0),
        ]
    }

    #[test]
    fn buttons_map_object_form_resolves_task_ids_and_default() {
        let controls = fake_controls();
        let planned = parse_buttons_map(&json!({"c0": "0x0056"}), &controls).unwrap();
        assert_eq!(planned, BTreeMap::from([(0x53, 0x56)]));
        let planned = parse_buttons_map(&json!({"c0": "default"}), &controls).unwrap();
        assert_eq!(planned, BTreeMap::from([(0x53, 0x53)]));
    }

    #[test]
    fn buttons_map_rejects_unavailable_and_unknown_actions() {
        let controls = fake_controls();
        // 0x56 has an empty group mask: only itself is a valid target.
        assert!(parse_buttons_map(&json!({"c1": "0x0057"}), &controls).is_err());
        // 0x57 is not reprogrammable.
        assert!(parse_buttons_map(&json!({"c2": "0x0053"}), &controls).is_err());
        // Unknown task/control and unknown button id.
        assert!(parse_buttons_map(&json!({"c0": "0x9999"}), &controls).is_err());
        assert!(parse_buttons_map(&json!({"c9": "0x0056"}), &controls).is_err());
        assert!(parse_buttons_map(&json!({}), &controls).is_err());
    }

    #[test]
    fn buttons_map_array_form_round_trips_state() {
        let controls = fake_controls();
        let state = controls_json(&controls, &[None, None, None]);
        let planned = parse_buttons_map(&state, &controls).unwrap();
        assert_eq!(
            planned,
            BTreeMap::from([(0x53, 0x53), (0x56, 0x56), (0x57, 0x57)])
        );
    }

    #[test]
    fn buttons_map_caps_follow_the_verified_writable_flag() {
        let mut caps = Caps {
            controls: Some(fake_controls()),
            ..Caps::default()
        };
        let settings = build_settings(&caps, 0xc33c);
        let map = &settings["buttons.map"];
        assert_eq!(map.extra.get("writable"), Some(&JsonValue::Bool(false)));
        assert!(map.extra.get("action_format").is_none());

        caps.controls_writable = true;
        let settings = build_settings(&caps, 0xc33c);
        let map = &settings["buttons.map"];
        assert_eq!(map.extra.get("writable"), Some(&JsonValue::Bool(true)));
        assert!(map.extra.get("action_format").is_some());
    }

    #[test]
    fn controls_json_shows_effective_task_and_default() {
        let controls = fake_controls();
        let reportings = vec![
            Some(Reporting {
                control_id: 0x53,
                flags: 0,
                mapped_to: 0x56,
            }),
            Some(Reporting {
                control_id: 0x56,
                flags: 0,
                mapped_to: 0,
            }),
            None,
        ];
        let value = controls_json(&controls, &reportings);
        let first = &value[0];
        assert_eq!(first["mapped_to"], 0x56);
        assert_eq!(first["task"], 0x56);
        assert_eq!(first["default_task"], 0x53);
        // Unreadable reporting state falls back to the default action.
        assert_eq!(value[2]["mapped_to"], 0x57);
        assert_eq!(value[2]["task"], 0x57);
    }
}
