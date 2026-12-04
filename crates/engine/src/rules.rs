//! Per-executable overrides applied on top of the active profile.
//!
//! While a named executable runs, its rule's overrides are layered over the
//! active profile. Rules match on the file name only, case-insensitively, and
//! a trailing `.exe` is optional on both sides. There are no globs and no
//! paths: `"game.exe"` and `"Game"` describe the same process.
//!
//! When several rules match, they apply in declaration order and later rules
//! win. When the last matching rule exits, [`restore`] returns the values the
//! rules touched so the base profile can be reapplied. It never touches keys no
//! rule changed.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::device::TargetedChange;
use crate::profiles::diff_maps;

/// Device key -> setting key -> TOML value. Unknown keys survive because the
/// values are untyped [`toml::Value`]s.
pub type DiffMap = BTreeMap<String, BTreeMap<String, toml::Value>>;

/// One per-executable override rule.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    /// Executable file name, without directories. `.exe` is optional.
    pub exe: String,
    /// Overrides applied while the executable runs.
    pub overrides: DiffMap,
}

/// Rules whose executable is in `running`, in declaration order.
///
/// Matching is by file name only (a full path in `running` is reduced to its
/// final component), case-insensitive, and ignores a trailing `.exe` on either
/// side. An empty `exe` never matches.
#[must_use]
pub fn active<'a>(rules: &'a [Rule], running: &[String]) -> Vec<&'a Rule> {
    let running: Vec<String> = running
        .iter()
        .map(|name| normalize_exe(name))
        .filter(|name| !name.is_empty())
        .collect();

    rules
        .iter()
        .filter(|rule| {
            let want = normalize_exe(&rule.exe);
            !want.is_empty() && running.contains(&want)
        })
        .collect()
}

/// The effective profile while `active` rules apply.
///
/// Starts from `base`, then layers every rule in declaration order (later
/// rules win), and returns the whole result as targeted changes. Each change
/// names its device and keeps the plain module setting key. Applying the
/// returned list is idempotent, so it is safe to send more than the minimum.
#[must_use]
pub fn resolve(base: &DiffMap, active: &[&Rule]) -> Vec<TargetedChange> {
    let mut effective = base.clone();
    for rule in active {
        for (device, keys) in &rule.overrides {
            effective
                .entry(device.clone())
                .or_default()
                .extend(keys.iter().map(|(key, value)| (key.clone(), value.clone())));
        }
    }
    diff_maps(&DiffMap::new(), &effective)
}

/// Changes that return the profile to `base` after `active` rules ran.
///
/// Only keys some rule touched are considered, and only keys present in `base`
/// are emitted: a key a rule introduced that the base profile does not mention
/// is left alone, because absence means "leave alone".
#[must_use]
pub fn restore(base: &DiffMap, active: &[&Rule]) -> Vec<TargetedChange> {
    let mut touched: DiffMap = DiffMap::new();
    for rule in active {
        for (device, keys) in &rule.overrides {
            let base_keys = base.get(device);
            let target = touched.entry(device.clone()).or_default();
            for key in keys.keys() {
                if let Some(value) = base_keys.and_then(|map| map.get(key)) {
                    target.insert(key.clone(), value.clone());
                }
            }
        }
    }
    diff_maps(&DiffMap::new(), &touched)
}

/// Reduce a process name to its comparison form.
fn normalize_exe(name: &str) -> String {
    let file_name = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim()
        .to_owned();
    let stem = if file_name.len() >= 4
        && file_name.as_bytes()[file_name.len() - 4..].eq_ignore_ascii_case(b".exe")
    {
        &file_name[..file_name.len() - 4]
    } else {
        file_name.as_str()
    };
    stem.to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use charlotte_device_core::Value;
    use toml::Value as TomlValue;

    fn dm(pairs: &[(&str, &str, TomlValue)]) -> DiffMap {
        let mut map = DiffMap::new();
        for (device, key, value) in pairs {
            map.entry((*device).to_owned())
                .or_default()
                .insert((*key).to_owned(), value.clone());
        }
        map
    }

    fn rule(exe: &str, pairs: &[(&str, &str, TomlValue)]) -> Rule {
        Rule {
            exe: exe.to_owned(),
            overrides: dm(pairs),
        }
    }

    fn find<'a>(changes: &'a [TargetedChange], device: &str, key: &str) -> Option<&'a Value> {
        changes
            .iter()
            .find(|targeted| targeted.device.to_string() == device && targeted.change.key == key)
            .map(|targeted| &targeted.change.value)
    }

    #[test]
    fn matching_is_case_insensitive_and_exe_optional() {
        let rules = vec![rule("Game.EXE", &[])];
        for running in ["game.exe", "GAME", "C:\\Games\\Game.exe", "/opt/game/game"] {
            assert_eq!(
                active(&rules, &[running.to_owned()]).len(),
                1,
                "should match {running}"
            );
        }
        assert!(active(&rules, &["other.exe".to_owned()]).is_empty());
    }

    #[test]
    fn non_matching_process_is_ignored() {
        let rules = vec![rule("game.exe", &[])];
        assert!(active(&rules, &["shell".to_owned(), "browser.exe".to_owned()]).is_empty());
    }

    #[test]
    fn later_rule_wins_but_base_keys_are_kept() {
        let base = dm(&[
            ("logitech-hidpp:MOCK-MS", "dpi.x", TomlValue::Integer(1000)),
            (
                "logitech-hidpp:MOCK-MS",
                "light.brightness",
                TomlValue::Integer(70),
            ),
        ]);
        let first = rule(
            "game.exe",
            &[("logitech-hidpp:MOCK-MS", "dpi.x", TomlValue::Integer(800))],
        );
        let second = rule(
            "Game",
            &[("logitech-hidpp:MOCK-MS", "dpi.x", TomlValue::Integer(1600))],
        );

        let selected = vec![&first, &second];
        let changes = resolve(&base, &selected);

        assert_eq!(
            find(&changes, "logitech-hidpp:MOCK-MS", "dpi.x"),
            Some(&Value::Int(1600))
        );
        assert_eq!(
            find(&changes, "logitech-hidpp:MOCK-MS", "light.brightness"),
            Some(&Value::Int(70))
        );
        assert!(
            changes
                .iter()
                .all(|targeted| !targeted.change.key.contains(':'))
        );
    }

    #[test]
    fn resolve_can_add_a_key_the_base_lacks() {
        let first = rule(
            "game.exe",
            &[(
                "logitech-hidpp:MOCK-MS",
                "fan.guard",
                TomlValue::Boolean(true),
            )],
        );
        let changes = resolve(&DiffMap::new(), &[&first]);
        assert_eq!(
            find(&changes, "logitech-hidpp:MOCK-MS", "fan.guard"),
            Some(&Value::Bool(true))
        );
    }

    #[test]
    fn resolve_keeps_devices_grouped() {
        let applied = rule(
            "game.exe",
            &[
                ("logitech-hidpp:MOCK-MS", "dpi.x", TomlValue::Integer(800)),
                ("razer-laptop:SN-1", "fan.rpm", TomlValue::Integer(4000)),
            ],
        );

        let changes = resolve(&DiffMap::new(), &[&applied]);
        assert_eq!(changes.len(), 2);
        assert_eq!(
            find(&changes, "logitech-hidpp:MOCK-MS", "dpi.x"),
            Some(&Value::Int(800))
        );
        assert_eq!(
            find(&changes, "razer-laptop:SN-1", "fan.rpm"),
            Some(&Value::Int(4000))
        );
    }

    #[test]
    fn restore_only_touches_rule_keys_present_in_base() {
        let base = dm(&[
            ("logitech-hidpp:MOCK-MS", "dpi.x", TomlValue::Integer(1000)),
            (
                "logitech-hidpp:MOCK-MS",
                "light.brightness",
                TomlValue::Integer(70),
            ),
        ]);
        let applied = rule(
            "game.exe",
            &[
                ("logitech-hidpp:MOCK-MS", "dpi.x", TomlValue::Integer(800)),
                (
                    "logitech-hidpp:MOCK-MS",
                    "extra.key",
                    TomlValue::Boolean(true),
                ),
            ],
        );

        let changes = restore(&base, &[&applied]);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].device.to_string(), "logitech-hidpp:MOCK-MS");
        assert_eq!(changes[0].change.key, "dpi.x");
        assert_eq!(
            find(&changes, "logitech-hidpp:MOCK-MS", "dpi.x"),
            Some(&Value::Int(1000))
        );
        assert_eq!(
            find(&changes, "logitech-hidpp:MOCK-MS", "light.brightness"),
            None
        );
        assert_eq!(find(&changes, "logitech-hidpp:MOCK-MS", "extra.key"), None);
    }
}
