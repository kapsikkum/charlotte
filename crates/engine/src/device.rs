//! Device identity and changes that name the device they apply to.
//!
//! [`DeviceKey`] is the engine's typed form of the on-disk `"<module>:<unit>"`
//! device key. It deliberately cannot contain a `:` in either part, so its
//! [`Display`] form is unambiguous and round-trips through [`FromStr`].
//!
//! [`TargetedChange`] pairs that identity with a plain
//! [`charlotte_device_core::Change`], whose `key` is always the module's setting
//! key with no device encoded into it.

use std::fmt;
use std::str::FromStr;

use charlotte_device_core::Change;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A device identity: module id plus unit id (serial / HID++ unit id).
///
/// On disk this is one string, `"<module>:<unit>"`. In the engine it stays
/// split so the module and unit can never be confused.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceKey {
    /// Module that owns the device, for example `logitech-hidpp`.
    pub module: String,
    /// Per-device identity within the module, for example a serial number.
    pub unit: String,
}

impl DeviceKey {
    /// Build a key, rejecting empty parts and any `:` inside a part.
    pub fn new(module: impl Into<String>, unit: impl Into<String>) -> Result<Self, DeviceKeyError> {
        let module = module.into();
        let unit = unit.into();
        if module.is_empty() {
            return Err(DeviceKeyError::EmptyModule);
        }
        if unit.is_empty() {
            return Err(DeviceKeyError::EmptyUnit);
        }
        if module.contains(':') {
            return Err(DeviceKeyError::SeparatorInModule);
        }
        if unit.contains(':') {
            return Err(DeviceKeyError::SeparatorInUnit);
        }
        Ok(Self { module, unit })
    }

    /// The on-disk `"<module>:<unit>"` form.
    #[must_use]
    pub fn as_string(&self) -> String {
        format!("{}:{}", self.module, self.unit)
    }
}

impl fmt::Display for DeviceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.module, self.unit)
    }
}

impl FromStr for DeviceKey {
    type Err = DeviceKeyError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let Some((module, unit)) = value.split_once(':') else {
            return Err(DeviceKeyError::MissingSeparator);
        };
        Self::new(module, unit)
    }
}

impl Serialize for DeviceKey {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.as_string())
    }
}

impl<'de> Deserialize<'de> for DeviceKey {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(D::Error::custom)
    }
}

/// Why a string is not a valid [`DeviceKey`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceKeyError {
    /// There is no `:` separating the module and the unit.
    MissingSeparator,
    /// The module part is empty.
    EmptyModule,
    /// The unit part is empty.
    EmptyUnit,
    /// The module part contains `:`.
    SeparatorInModule,
    /// The unit part contains `:`.
    SeparatorInUnit,
}

impl fmt::Display for DeviceKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MissingSeparator => "device key must be \"<module>:<unit>\"",
            Self::EmptyModule => "device key module must not be empty",
            Self::EmptyUnit => "device key unit must not be empty",
            Self::SeparatorInModule => "device key module must not contain ':'",
            Self::SeparatorInUnit => "device key unit must not contain ':'",
        })
    }
}

impl std::error::Error for DeviceKeyError {}

/// A change that names the device it applies to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TargetedChange {
    /// Device the change belongs to.
    pub device: DeviceKey,
    /// Module setting key and value, with no device encoded into `key`.
    pub change: Change,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(module: &str, unit: &str) -> DeviceKey {
        DeviceKey::new(module, unit).expect("valid key")
    }

    #[test]
    fn display_and_parse_round_trip() {
        let original = key("logitech-hidpp", "MOCK-MS");
        assert_eq!(original.to_string(), "logitech-hidpp:MOCK-MS");
        assert_eq!(
            "logitech-hidpp:MOCK-MS".parse::<DeviceKey>(),
            Ok(original.clone())
        );
        assert_eq!(original.as_string(), original.to_string());
    }

    #[test]
    fn serde_uses_the_string_form() {
        let original = key("razer-laptop", "SN-1");
        let encoded = serde_json::to_string(&original).expect("serialize");
        assert_eq!(encoded, r#""razer-laptop:SN-1""#);
        assert_eq!(
            serde_json::from_str::<DeviceKey>(&encoded).expect("deserialize"),
            original
        );
    }

    #[test]
    fn rejects_empty_and_ambiguous_parts() {
        assert_eq!(DeviceKey::new("", "unit"), Err(DeviceKeyError::EmptyModule));
        assert_eq!(DeviceKey::new("module", ""), Err(DeviceKeyError::EmptyUnit));
        assert_eq!(
            DeviceKey::new("a:b", "unit"),
            Err(DeviceKeyError::SeparatorInModule)
        );
        assert_eq!(
            DeviceKey::new("module", "u:v"),
            Err(DeviceKeyError::SeparatorInUnit)
        );
        assert_eq!(
            "".parse::<DeviceKey>(),
            Err(DeviceKeyError::MissingSeparator)
        );
        assert_eq!(
            "module".parse::<DeviceKey>(),
            Err(DeviceKeyError::MissingSeparator)
        );
        assert_eq!(
            ":unit".parse::<DeviceKey>(),
            Err(DeviceKeyError::EmptyModule)
        );
        assert_eq!(
            "module:".parse::<DeviceKey>(),
            Err(DeviceKeyError::EmptyUnit)
        );
        assert_eq!(
            "module:u:v".parse::<DeviceKey>(),
            Err(DeviceKeyError::SeparatorInUnit)
        );
    }

    #[test]
    fn ordering_is_module_then_unit() {
        let mut keys = [key("b", "1"), key("a", "2"), key("a", "1")];
        keys.sort();
        let rendered: Vec<String> = keys.iter().map(ToString::to_string).collect();
        assert_eq!(rendered, ["a:1", "a:2", "b:1"]);
    }
}
