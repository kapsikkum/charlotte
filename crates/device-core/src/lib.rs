//! Module-facing data types for the Charlotte module protocol v1.
//!
//! This crate is deliberately data-only: it defines the values that cross the
//! module boundary and nothing that touches a process, a HID device, or a UI.
//! Wire framing lives in `charlotte-module-host`.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as JsonValue};

/// Extra, unrecognised fields preserved verbatim for forward compatibility.
pub type Extra = Map<String, JsonValue>;

/// A module value. Unknown JSON shapes are kept in [`Value::Other`] and
/// serialise back byte-for-byte equivalent, so an older core never corrupts a
/// newer module's state.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    /// Any JSON shape this version of the core does not understand.
    Other(JsonValue),
}

impl Value {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(v) => Some(*v),
            Value::Float(v) if v.fract() == 0.0 => Some(*v as i64),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(v) => Some(*v as f64),
            Value::Float(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(v) => Some(v),
            _ => None,
        }
    }
}

impl Default for Value {
    fn default() -> Self {
        Value::Other(JsonValue::Null)
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}

impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Value::Int(v)
    }
}

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Float(v)
    }
}

impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::String(v)
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::String(v.to_owned())
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = JsonValue::deserialize(deserializer)?;
        Ok(match raw {
            JsonValue::Bool(v) => Value::Bool(v),
            JsonValue::Number(number) => {
                if let Some(v) = number.as_i64() {
                    Value::Int(v)
                } else if let Some(v) = number.as_f64() {
                    Value::Float(v)
                } else {
                    Value::Other(JsonValue::Number(number))
                }
            }
            JsonValue::String(v) => Value::String(v),
            other => Value::Other(other),
        })
    }
}

/// Transport a device is reachable through. `Receiver` records the slot so
/// "device behind receiver, slot 2" survives from module to UI to config.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Usb,
    Receiver { slot: u8 },
}

impl fmt::Display for Transport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Transport::Usb => f.write_str("usb"),
            Transport::Receiver { slot } => write!(f, "receiver:{slot}"),
        }
    }
}

/// A module errors as seen by the core. These are the v1 wire codes; the
/// module may attach a human-readable message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModuleError {
    Unsupported(String),
    Busy(String),
    Rejected(String),
    Disabled(String),
    Disconnected(String),
    Protocol(String),
}

impl ModuleError {
    pub fn code(&self) -> &'static str {
        match self {
            ModuleError::Unsupported(_) => "unsupported",
            ModuleError::Busy(_) => "busy",
            ModuleError::Rejected(_) => "rejected",
            ModuleError::Disabled(_) => "disabled",
            ModuleError::Disconnected(_) => "disconnected",
            ModuleError::Protocol(_) => "protocol",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            ModuleError::Unsupported(m)
            | ModuleError::Busy(m)
            | ModuleError::Rejected(m)
            | ModuleError::Disabled(m)
            | ModuleError::Disconnected(m)
            | ModuleError::Protocol(m) => m,
        }
    }

    pub fn from_code(code: &str, message: impl Into<String>) -> Self {
        let message = message.into();
        match code {
            "unsupported" => ModuleError::Unsupported(message),
            "busy" => ModuleError::Busy(message),
            "rejected" => ModuleError::Rejected(message),
            "disabled" => ModuleError::Disabled(message),
            "disconnected" => ModuleError::Disconnected(message),
            _ => ModuleError::Protocol(format!("{code}: {message}")),
        }
    }

    pub fn to_wire(&self) -> ErrorObject {
        ErrorObject {
            code: self.code().to_owned(),
            message: self.message().to_owned(),
        }
    }
}

impl fmt::Display for ModuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code(), self.message())
    }
}

impl std::error::Error for ModuleError {}

/// Wire shape of an error response: `{"error":{"code":"rejected","message":"…"}}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorObject {
    pub code: String,
    pub message: String,
}

impl ErrorObject {
    pub fn into_module_error(self) -> ModuleError {
        ModuleError::from_code(&self.code, self.message)
    }
}

/// Setting widget kinds fixed by the core. Unknown kinds from a newer module
/// are preserved in [`SettingKind::Other`] so they can be listed and ignored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingKind {
    Slider,
    Enum,
    Toggle,
    Color,
    Matrix,
    Zones,
    Buttons,
    Readout,
    Chart,
    Action,
    Other(String),
}

impl SettingKind {
    pub fn as_str(&self) -> &str {
        match self {
            SettingKind::Slider => "slider",
            SettingKind::Enum => "enum",
            SettingKind::Toggle => "toggle",
            SettingKind::Color => "color",
            SettingKind::Matrix => "matrix",
            SettingKind::Zones => "zones",
            SettingKind::Buttons => "buttons",
            SettingKind::Readout => "readout",
            SettingKind::Chart => "chart",
            SettingKind::Action => "action",
            SettingKind::Other(v) => v,
        }
    }
}

impl Serialize for SettingKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for SettingKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(match raw.as_str() {
            "slider" => SettingKind::Slider,
            "enum" => SettingKind::Enum,
            "toggle" => SettingKind::Toggle,
            "color" => SettingKind::Color,
            "matrix" => SettingKind::Matrix,
            "zones" => SettingKind::Zones,
            "buttons" => SettingKind::Buttons,
            "readout" => SettingKind::Readout,
            "chart" => SettingKind::Chart,
            "action" => SettingKind::Action,
            _ => SettingKind::Other(raw),
        })
    }
}

/// Capability descriptor for one setting. Widget kinds share this shape; only
/// the fields relevant to a kind are populated. Unknown fields are preserved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SettingCaps {
    pub kind: SettingKind,
    #[serde(default)]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<EnumOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<LedLayout>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<Zone>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<ButtonCaps>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl SettingCaps {
    pub fn new(kind: SettingKind, label: impl Into<String>) -> Self {
        Self {
            kind,
            label: label.into(),
            unit: None,
            min: None,
            max: None,
            step: None,
            default: None,
            options: Vec::new(),
            layout: None,
            zones: Vec::new(),
            buttons: Vec::new(),
            action: None,
            extra: Extra::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnumOption {
    pub value: Value,
    #[serde(default)]
    pub label: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LedKey {
    pub row: u16,
    pub col: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LedLayout {
    pub rows: u16,
    pub cols: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<LedKey>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Zone {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ButtonCaps {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Panel {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub order: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Setting keys rendered in this panel, in display order.
    #[serde(default)]
    pub settings: Vec<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// One device as declared by a module.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// Module-scoped handle used by `read` / `apply` / `events`.
    pub id: String,
    pub vendor: String,
    pub model: String,
    pub pid: u16,
    /// Serial or HID++ unit id: identity, not PID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_id: Option<String>,
    pub transport: Transport,
    /// Module-shipped SVG path or inline markup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wireframe: Option<String>,
    /// Optional device class hint for icons: `laptop`, `keyboard`, `mouse`,
    /// `headset` or `microphone`. Unknown strings are preserved; the host falls
    /// back to its own guess.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    #[serde(default)]
    pub panels: Vec<Panel>,
    #[serde(default)]
    pub settings: BTreeMap<String, SettingCaps>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sensor {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default)]
    pub value: Value,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Current device state plus read-only sensor values.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub state: BTreeMap<String, Value>,
    #[serde(default)]
    pub sensors: Vec<Sensor>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub key: String,
    pub value: Value,
}

/// Result of an `apply`. `actual` may differ from `requested` when the device
/// quantises or clamps a value ("set 3500, runs 3800").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    pub requested: Value,
    pub actual: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<BTreeMap<String, Value>>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventKind {
    Battery,
    Connection,
    Warning,
    Other(String),
}

impl EventKind {
    pub fn as_str(&self) -> &str {
        match self {
            EventKind::Battery => "battery",
            EventKind::Connection => "connection",
            EventKind::Warning => "warning",
            EventKind::Other(v) => v,
        }
    }
}

impl Serialize for EventKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for EventKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(match raw.as_str() {
            "battery" => EventKind::Battery,
            "connection" => EventKind::Connection,
            "warning" => EventKind::Warning,
            _ => EventKind::Other(raw),
        })
    }
}

/// A device-pushed event returned from the `events` long-poll.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub device: String,
    pub kind: EventKind,
    #[serde(default)]
    pub data: Value,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Parsed `module.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModuleManifest {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub version: String,
    pub abi: u32,
    #[serde(default, deserialize_with = "string_list")]
    pub os: Vec<String>,
    #[serde(default, deserialize_with = "string_list")]
    pub arch: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(default)]
    pub data_only: bool,
    /// Developer-only module (tests, fixtures). Skipped unless
    /// `CHARLOTTE_DEV_MODULES` is set.
    #[serde(default)]
    pub dev_only: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

fn string_list<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }

    Ok(
        match OneOrMany::deserialize(deserializer).map_err(de::Error::custom)? {
            OneOrMany::One(v) => vec![v],
            OneOrMany::Many(v) => v,
        },
    )
}

/// Serialise a map of setting keys without touching their shape. Useful for
/// tests and for the core's config store.
pub fn state_to_json(state: &BTreeMap<String, Value>) -> serde_json::Result<JsonValue> {
    let mut map = Map::with_capacity(state.len());
    for (key, value) in state {
        map.insert(key.clone(), serde_json::to_value(value)?);
    }
    Ok(JsonValue::Object(map))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unknown_setting_key_round_trips() {
        let mut settings = BTreeMap::new();
        settings.insert(
            "future.rgb.effect".to_owned(),
            SettingCaps::new(SettingKind::Slider, "Future effect"),
        );
        let device = DeviceInfo {
            id: "dev-1".to_owned(),
            vendor: "Charlotte".to_owned(),
            model: "Mock".to_owned(),
            pid: 0x0c99,
            unit_id: Some("unit-1".to_owned()),
            transport: Transport::Receiver { slot: 2 },
            wireframe: None,
            class: None,
            panels: vec![Panel {
                id: "lighting".to_owned(),
                label: "Lighting".to_owned(),
                order: 1,
                icon: None,
                settings: vec!["future.rgb.effect".to_owned()],
                extra: Extra::new(),
            }],
            settings,
            extra: Extra::new(),
        };

        let encoded = serde_json::to_string(&device).unwrap();
        let decoded: DeviceInfo = serde_json::from_str(&encoded).unwrap();
        assert_eq!(device, decoded);
        assert!(decoded.settings.contains_key("future.rgb.effect"));
    }

    #[test]
    fn unknown_value_variant_round_trips() {
        let value = Value::Other(json!({"future": {"kind": "rgb", "levels": [1, 2, 3]}}));
        let encoded = serde_json::to_string(&value).unwrap();
        assert_eq!(encoded, r#"{"future":{"kind":"rgb","levels":[1,2,3]}}"#);
        let decoded: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(value, decoded);
    }

    #[test]
    fn unknown_setting_kind_round_trips() {
        let value = json!({"kind": "hologram", "label": "Hologram", "weird": true});
        let caps: SettingCaps = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(caps.kind, SettingKind::Other("hologram".to_owned()));
        assert_eq!(serde_json::to_value(&caps).unwrap(), value);
    }

    #[test]
    fn unknown_event_kind_round_trips() {
        let value = json!({"device": "d", "kind": "thermal", "data": 42});
        let event: Event = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(event.kind, EventKind::Other("thermal".to_owned()));
        assert_eq!(serde_json::to_value(&event).unwrap(), value);
    }

    #[test]
    fn transport_wire_shape() {
        assert_eq!(serde_json::to_value(Transport::Usb).unwrap(), json!("usb"));
        assert_eq!(
            serde_json::to_value(Transport::Receiver { slot: 2 }).unwrap(),
            json!({"receiver": {"slot": 2}})
        );
    }

    #[test]
    fn manifest_accepts_string_or_list_os() {
        let one: ModuleManifest =
            toml::from_str("id='m'\nname='M'\nversion='1'\nabi=1\nos='linux'\narch='x86_64'")
                .unwrap();
        assert_eq!(one.os, ["linux"]);
        let many: ModuleManifest = toml::from_str(
            "id='m'\nname='M'\nversion='1'\nabi=1\nos=['linux','windows']\narch=['x86_64']",
        )
        .unwrap();
        assert_eq!(many.os, ["linux", "windows"]);
    }
}
