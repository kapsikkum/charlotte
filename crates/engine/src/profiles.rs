//! AC and battery profile sets and the diff between them.
//!
//! A profile is a map of device key (`"<module>:<unit>"`) to a map of module
//! setting key to TOML value. Values are kept as [`toml::Value`] so unknown
//! keys written by a newer module survive a load/save round trip.
//!
//! Diffs are deliberately one-directional: a key present in the *source*
//! profile but absent from the target is **not** emitted. Absence means "leave
//! the device alone", so a sparse profile never resets settings it does not
//! mention.

use charlotte_device_core::Change;
use serde::{Deserialize, Serialize};

use crate::convert::to_device_value;
use crate::device::{DeviceKey, TargetedChange};
use crate::rules::DiffMap;

/// The power source a profile is selected for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerSource {
    /// Mains power.
    Ac,
    /// Battery.
    Battery,
}

impl PowerSource {
    /// Stable lowercase name used in diagnostics.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ac => "ac",
            Self::Battery => "battery",
        }
    }
}

/// A pair of profiles, one per power source.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileSet {
    /// Settings applied while on mains power.
    pub ac: DiffMap,
    /// Settings applied while on battery.
    pub battery: DiffMap,
}

impl ProfileSet {
    /// The profile for one power source.
    #[must_use]
    pub fn for_source(&self, source: PowerSource) -> &DiffMap {
        match source {
            PowerSource::Ac => &self.ac,
            PowerSource::Battery => &self.battery,
        }
    }

    /// Changes needed to move the devices from `from` to `to`.
    ///
    /// Only keys that actually differ are emitted. Keys only in the source
    /// profile are ignored: absence means "leave alone". Each change carries
    /// the parsed [`DeviceKey`] and the plain module setting key.
    ///
    /// A device key on disk that is not `"<module>:<unit>"` cannot be targeted
    /// and is skipped.
    #[must_use]
    pub fn diff(&self, from: PowerSource, to: PowerSource) -> Vec<TargetedChange> {
        diff_maps(self.for_source(from), self.for_source(to))
    }
}

/// Diff two profile maps. See [`ProfileSet::diff`].
pub(crate) fn diff_maps(source: &DiffMap, target: &DiffMap) -> Vec<TargetedChange> {
    let mut changes = Vec::new();
    for (device_key, keys) in target {
        let Ok(device) = device_key.parse::<DeviceKey>() else {
            continue;
        };
        let source_keys = source.get(device_key);
        for (key, value) in keys {
            let unchanged = source_keys.and_then(|map| map.get(key)) == Some(value);
            if !unchanged {
                changes.push(TargetedChange {
                    device: device.clone(),
                    change: Change {
                        key: key.clone(),
                        value: to_device_value(value),
                    },
                });
            }
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use charlotte_device_core::Value;
    use toml::Value as TomlValue;

    fn device_map(pairs: &[(&str, &str, TomlValue)]) -> DiffMap {
        let mut map = DiffMap::new();
        for (device, key, value) in pairs {
            map.entry((*device).to_owned())
                .or_default()
                .insert((*key).to_owned(), value.clone());
        }
        map
    }

    #[test]
    fn identical_profiles_produce_empty_diff() {
        let set = ProfileSet {
            ac: device_map(&[("logitech-hidpp:MOCK-MS", "dpi.x", TomlValue::Integer(1600))]),
            battery: device_map(&[("logitech-hidpp:MOCK-MS", "dpi.x", TomlValue::Integer(1600))]),
        };
        assert!(set.diff(PowerSource::Ac, PowerSource::Battery).is_empty());
        assert!(set.diff(PowerSource::Ac, PowerSource::Ac).is_empty());
    }

    #[test]
    fn changed_key_emits_targeted_change_with_plain_key() {
        let set = ProfileSet {
            ac: device_map(&[("logitech-hidpp:MOCK-MS", "dpi.x", TomlValue::Integer(1600))]),
            battery: device_map(&[("logitech-hidpp:MOCK-MS", "dpi.x", TomlValue::Integer(800))]),
        };
        let changes = set.diff(PowerSource::Ac, PowerSource::Battery);
        assert_eq!(changes.len(), 1);
        assert_eq!(
            changes[0].device,
            DeviceKey::new("logitech-hidpp", "MOCK-MS").expect("device")
        );
        assert_eq!(changes[0].change.key, "dpi.x");
        assert_eq!(changes[0].change.value, Value::Int(800));
    }

    #[test]
    fn key_only_in_target_emits_one_change() {
        let set = ProfileSet {
            ac: DiffMap::new(),
            battery: device_map(&[(
                "logitech-hidpp:MOCK-MS",
                "report.rate",
                TomlValue::Integer(500),
            )]),
        };
        let changes = set.diff(PowerSource::Ac, PowerSource::Battery);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].change.key, "report.rate");
    }

    #[test]
    fn key_only_in_source_is_ignored() {
        let set = ProfileSet {
            ac: device_map(&[("logitech-hidpp:MOCK-MS", "dpi.x", TomlValue::Integer(1600))]),
            battery: DiffMap::new(),
        };
        assert!(set.diff(PowerSource::Ac, PowerSource::Battery).is_empty());
    }

    #[test]
    fn devices_stay_separate() {
        let set = ProfileSet {
            ac: DiffMap::new(),
            battery: device_map(&[
                ("a:1", "dpi.x", TomlValue::Integer(1)),
                ("b:2", "dpi.x", TomlValue::Integer(2)),
            ]),
        };
        let changes = set.diff(PowerSource::Ac, PowerSource::Battery);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].device.to_string(), "a:1");
        assert_eq!(changes[1].device.to_string(), "b:2");
    }

    #[test]
    fn malformed_device_key_is_skipped() {
        let set = ProfileSet {
            ac: DiffMap::new(),
            battery: device_map(&[("not-a-device", "dpi.x", TomlValue::Integer(800))]),
        };
        assert!(set.diff(PowerSource::Ac, PowerSource::Battery).is_empty());
    }
}
