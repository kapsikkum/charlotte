//! Module protocol v1 handler for a Razer keyboard.

use std::collections::BTreeMap;
use std::thread::sleep;
use std::time::Duration;

use charlotte_codecs::razer::Request;
use charlotte_device_core::{DeviceInfo, Extra, Panel, SettingCaps, SettingKind, Transport, Zone};
use charlotte_hid::Filter;
use serde_json::{Value, json};

use crate::link::{HidFeature, Link, LinkError, ReportLink};

pub const VENDOR_ID: u16 = 0x1532;
/// BlackWidow (2019).
pub const PRODUCT_ID: u16 = 0x0241;
pub const DEVICE_ID: &str = "keyboard";
pub const ZONE: &str = "keyboard";

/// Backlight LED id and "persist" variable-storage byte used by the
/// extended-matrix class.
const LED_BACKLIGHT: u8 = 0x05;
const VARSTORE: u8 = 0x01;
/// Wave speed byte; the one value verified to be accepted.
const WAVE_SPEED: u8 = 0x28;

/// A module-level error that maps onto a protocol error code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    pub code: &'static str,
    pub message: String,
}

impl Fault {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<LinkError> for Fault {
    fn from(error: LinkError) -> Self {
        match error {
            LinkError::Io(m) => Fault::new("disconnected", format!("keyboard I/O failed: {m}")),
            LinkError::Protocol(m) => Fault::new("protocol", m),
            LinkError::Busy => Fault::new("busy", "keyboard stayed busy"),
            LinkError::NotSupported => Fault::new("unsupported", "keyboard rejected the command"),
            LinkError::Failed => Fault::new("rejected", "keyboard refused the value"),
        }
    }
}

/// Finds and opens the keyboard. Replaced by a simulator in tests.
pub trait Backend: Send {
    fn open(&mut self) -> Result<Option<Box<dyn Link>>, Fault>;
}

/// Real hardware via hidraw. Opens the lowest-numbered interface.
pub struct HidBackend;

impl Backend for HidBackend {
    fn open(&mut self) -> Result<Option<Box<dyn Link>>, Fault> {
        let mut nodes = charlotte_hid::enumerate(&Filter {
            vid: Some(VENDOR_ID),
            pid: Some(PRODUCT_ID),
            ..Filter::default()
        })
        .map_err(|e| Fault::new("busy", format!("HID enumeration failed: {e}")))?;
        nodes.sort_by_key(|n| n.interface.unwrap_or(i32::MAX));
        let Some(node) = nodes.first() else {
            return Ok(None);
        };
        let handle = charlotte_hid::open(&node.path)
            .map_err(|e| Fault::new("busy", format!("cannot open {}: {e}", node.path)))?;
        Ok(Some(Box::new(ReportLink::new(
            HidFeature(handle),
            Duration::from_millis(20),
        ))))
    }
}

pub struct Module {
    backend: Box<dyn Backend>,
    link: Option<Box<dyn Link>>,
    /// The device has no effect getter, so the last accepted effect is kept
    /// here. `None` until something is applied in this session.
    effect: Option<Value>,
}

impl Module {
    pub fn hardware() -> Self {
        Self::with_backend(Box::new(HidBackend))
    }

    pub fn with_backend(backend: Box<dyn Backend>) -> Self {
        Self {
            backend,
            link: None,
            effect: None,
        }
    }

    /// Handle one stdin line; returns the response and whether to shut down.
    pub fn handle_line(&mut self, line: &str) -> (Value, bool) {
        let request: Value = match serde_json::from_str(line) {
            Ok(v @ Value::Object(_)) => v,
            _ => {
                return (
                    error_json(&Fault::new("protocol", "malformed request")),
                    false,
                );
            }
        };
        let op = request["op"].as_str().unwrap_or("");
        let shutdown = op == "shutdown";
        let response = match self.dispatch(op, &request) {
            Ok(v) => v,
            Err(fault) => error_json(&fault),
        };
        (response, shutdown)
    }

    fn dispatch(&mut self, op: &str, req: &Value) -> Result<Value, Fault> {
        match op {
            "hello" => Ok(json!({
                "ok": true, "name": "Razer Keyboard", "version": env!("CARGO_PKG_VERSION"),
                "os": ["linux", "windows"], "arch": ["x86_64"], "requires": {"abi": 1}
            })),
            "enumerate" => self.enumerate(),
            "open" => {
                self.check_id(req)?;
                self.link()?;
                Ok(json!({"ok": true, "id": DEVICE_ID}))
            }
            "read" => {
                self.check_id(req)?;
                Ok(json!({"state": self.state()?, "sensors": []}))
            }
            "apply" => {
                self.check_id(req)?;
                self.apply(req["key"].as_str().unwrap_or(""), &req["value"])
            }
            "events" => {
                self.check_id(req)?;
                let ms = req["timeout_ms"].as_u64().unwrap_or(0).min(1000);
                sleep(Duration::from_millis(ms));
                Ok(json!({"timeout": true}))
            }
            "shutdown" => Ok(json!({"ok": true})),
            other => Err(Fault::new("unsupported", format!("unknown op `{other}`"))),
        }
    }

    fn check_id(&self, req: &Value) -> Result<(), Fault> {
        match req["id"].as_str() {
            Some(DEVICE_ID) => Ok(()),
            other => Err(Fault::new(
                "disconnected",
                format!("unknown device {other:?}"),
            )),
        }
    }

    fn link(&mut self) -> Result<&mut Box<dyn Link>, Fault> {
        if self.link.is_none() {
            match self.backend.open()? {
                Some(link) => self.link = Some(link),
                None => return Err(Fault::new("disconnected", "keyboard not found")),
            }
        }
        Ok(self.link.as_mut().expect("link was just set"))
    }

    fn query(&mut self, class: u8, id: u8, args: &[u8]) -> Result<Vec<u8>, Fault> {
        let request =
            Request::new(class, id, args).map_err(|e| Fault::new("protocol", e.to_string()))?;
        let result = self.link()?.exchange(&request);
        if matches!(result, Err(LinkError::Io(_))) {
            self.link = None; // reopen next time (unplug / re-plug)
        }
        Ok(result?.args().to_vec())
    }

    fn enumerate(&mut self) -> Result<Value, Fault> {
        match self.link() {
            Err(f) if f.code == "disconnected" => return Ok(json!({"devices": []})),
            Err(f) => return Err(f),
            Ok(_) => {}
        }
        let serial = ascii(&self.query(0x00, 0x82, &[])?);
        let info = DeviceInfo {
            id: DEVICE_ID.to_owned(),
            vendor: "Razer".to_owned(),
            model: "BlackWidow (2019)".to_owned(),
            pid: PRODUCT_ID,
            unit_id: (!serial.is_empty()).then_some(serial),
            transport: Transport::Usb,
            wireframe: None,
            class: Some("keyboard".to_owned()),
            panels: panels(),
            settings: settings(),
            extra: Extra::new(),
        };
        Ok(json!({"devices": [info]}))
    }

    fn brightness(&mut self) -> Result<i64, Fault> {
        let reply = self.query(0x0f, 0x84, &[VARSTORE, LED_BACKLIGHT])?;
        let byte = *reply
            .get(2)
            .ok_or_else(|| Fault::new("protocol", "short brightness reply"))?;
        Ok(byte_to_percent(byte))
    }

    fn state(&mut self) -> Result<Value, Fault> {
        let fw = self.query(0x00, 0x81, &[])?;
        let serial = ascii(&self.query(0x00, 0x82, &[])?);
        let mut state = serde_json::Map::new();
        state.insert("lighting.brightness".into(), json!(self.brightness()?));
        if let Some(effect) = &self.effect {
            state.insert("lighting.effect".into(), effect.clone());
        }
        state.insert("device.name".into(), json!("BlackWidow (2019)"));
        if fw.len() >= 2 {
            state.insert(
                "device.firmware".into(),
                json!(format!("{}.{}", fw[0], fw[1])),
            );
        }
        state.insert("device.serial".into(), json!(serial));
        Ok(Value::Object(state))
    }

    fn apply(&mut self, key: &str, value: &Value) -> Result<Value, Fault> {
        let actual = match key {
            "lighting.brightness" => {
                let pct = value
                    .as_i64()
                    .filter(|p| (0..=100).contains(p))
                    .ok_or_else(|| Fault::new("rejected", "brightness must be an integer 0-100"))?;
                self.query(0x0f, 0x04, &[VARSTORE, LED_BACKLIGHT, percent_to_byte(pct)])?;
                json!(self.brightness()?)
            }
            "lighting.effect" => {
                let (packet, normalised) = effect_packet(value)?;
                self.query(0x0f, 0x02, &packet)?;
                self.effect = Some(normalised.clone());
                normalised
            }
            "device.name" | "device.firmware" | "device.serial" => {
                return Err(Fault::new("unsupported", format!("`{key}` is read-only")));
            }
            other => {
                return Err(Fault::new(
                    "unsupported",
                    format!("unknown setting `{other}`"),
                ));
            }
        };
        Ok(json!({"actual": actual, "state": self.state()?}))
    }
}

fn error_json(fault: &Fault) -> Value {
    json!({"error": {"code": fault.code, "message": fault.message}})
}

fn ascii(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_owned()
}

pub fn percent_to_byte(pct: i64) -> u8 {
    ((pct * 255 + 50) / 100) as u8
}

pub fn byte_to_percent(byte: u8) -> i64 {
    (i64::from(byte) * 100 + 127) / 255
}

fn parse_color(text: &str) -> Result<[u8; 3], Fault> {
    let bad = || Fault::new("rejected", "colour must be #RRGGBB");
    let hex = text.strip_prefix('#').ok_or_else(bad)?;
    if hex.len() != 6 || !hex.is_ascii() {
        return Err(bad());
    }
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| bad());
    Ok([channel(0)?, channel(2)?, channel(4)?])
}

/// Turn a `lighting.effect` value into the 0x0f02 argument bytes plus the
/// normalised value that is stored and returned as `actual`.
pub fn effect_packet(value: &Value) -> Result<(Vec<u8>, Value), Fault> {
    let zones = value
        .as_object()
        .ok_or_else(|| Fault::new("rejected", "effect must be {\"keyboard\":{\"effect\":…}}"))?;
    if zones.len() != 1 {
        return Err(Fault::new("rejected", "only the `keyboard` zone exists"));
    }
    let spec = zones
        .get(ZONE)
        .and_then(Value::as_object)
        .ok_or_else(|| Fault::new("rejected", "only the `keyboard` zone exists"))?;
    let name = spec
        .get("effect")
        .and_then(Value::as_str)
        .ok_or_else(|| Fault::new("rejected", "missing `effect`"))?;
    let head = [VARSTORE, LED_BACKLIGHT];
    let color_of = || -> Result<(String, [u8; 3]), Fault> {
        let text = spec
            .get("color")
            .and_then(Value::as_str)
            .ok_or_else(|| Fault::new("rejected", format!("`{name}` needs a #RRGGBB colour")))?;
        Ok((text.to_ascii_lowercase(), parse_color(text)?))
    };
    let (args, normal) = match name {
        "off" => (
            vec![head[0], head[1], 0x00, 0, 0, 0],
            json!({"effect": "off"}),
        ),
        "cycle" => (
            vec![head[0], head[1], 0x03, 0, 0, 0],
            json!({"effect": "cycle"}),
        ),
        "fixed" => {
            let (text, [r, g, b]) = color_of()?;
            (
                vec![head[0], head[1], 0x01, 0, 0, 1, r, g, b],
                json!({"effect": "fixed", "color": text}),
            )
        }
        "breathing" => {
            let (text, [r, g, b]) = color_of()?;
            (
                vec![head[0], head[1], 0x02, 1, 0, 1, r, g, b],
                json!({"effect": "breathing", "color": text}),
            )
        }
        "wave" => {
            let direction = spec
                .get("direction")
                .and_then(Value::as_str)
                .unwrap_or("right");
            let byte = match direction {
                "right" => 1,
                "left" => 2,
                _ => {
                    return Err(Fault::new(
                        "rejected",
                        "direction must be `left` or `right`",
                    ));
                }
            };
            (
                vec![head[0], head[1], 0x04, byte, WAVE_SPEED, 0],
                json!({"effect": "wave", "direction": direction}),
            )
        }
        other => {
            return Err(Fault::new(
                "rejected",
                format!("unsupported effect `{other}`"),
            ));
        }
    };
    Ok((args, json!({ ZONE: normal })))
}

fn settings() -> BTreeMap<String, SettingCaps> {
    let mut map = BTreeMap::new();
    let mut zones = SettingCaps::new(SettingKind::Zones, "Backlight effect");
    zones.zones = vec![Zone {
        id: ZONE.to_owned(),
        label: "Backlight".to_owned(),
        extra: Extra::new(),
    }];
    map.insert("lighting.effect".to_owned(), zones);
    let mut brightness = SettingCaps::new(SettingKind::Slider, "Brightness");
    brightness.min = Some(0.0);
    brightness.max = Some(100.0);
    brightness.step = Some(1.0);
    brightness.unit = Some("%".to_owned());
    map.insert("lighting.brightness".to_owned(), brightness);
    for (key, label) in [
        ("device.name", "Device name"),
        ("device.firmware", "Firmware"),
        ("device.serial", "Serial"),
    ] {
        map.insert(
            key.to_owned(),
            SettingCaps::new(SettingKind::Readout, label),
        );
    }
    map
}

fn panels() -> Vec<Panel> {
    let panel = |id: &str, label: &str, order: i32, keys: &[&str]| Panel {
        id: id.to_owned(),
        label: label.to_owned(),
        order,
        icon: None,
        settings: keys.iter().map(|k| (*k).to_owned()).collect(),
        extra: Extra::new(),
    };
    vec![
        panel(
            "lighting",
            "Lighting",
            0,
            &["lighting.effect", "lighting.brightness"],
        ),
        panel(
            "device",
            "Device",
            1,
            &["device.name", "device.firmware", "device.serial"],
        ),
    ]
}
