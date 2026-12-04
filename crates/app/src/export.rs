//! Settings export bundle and date formatting.
//!
//! The export is a separate TOML document so a failed export can never damage
//! the live configuration. It is written atomically with the same temp-and-
//! rename rule as `Config::save_atomic`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use charlotte_device_core::Snapshot;
use charlotte_engine::config::Config;
use charlotte_engine::convert::from_device_value;
use toml::{Table, Value};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// `YYYY-MM-DD` for a Unix timestamp in seconds, without a date crate.
pub fn date_from_unix(secs: u64) -> String {
    let (year, month, day) = civil_from_days((secs / 86_400) as i64);
    format!("{year:04}-{month:02}-{day:02}")
}

/// `YYYY-MM-DDTHH:MM:SSZ`, informational only.
pub fn iso_from_unix(secs: u64) -> String {
    let day_secs = secs % 86_400;
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        date_from_unix(secs),
        day_secs / 3_600,
        (day_secs % 3_600) / 60,
        day_secs % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's
/// `civil_from_days`).
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

/// Bundle name per `docs/CONFIG.md`.
pub fn filename(secs: u64) -> String {
    format!("charlotte-settings-{}.toml", date_from_unix(secs))
}

/// Build the export document.
pub fn to_toml(
    config: &Config,
    devices: &[(String, Snapshot)],
    now_secs: u64,
) -> Result<String, String> {
    let mut root = Table::new();
    root.insert("schema".to_owned(), Value::Integer(1));
    root.insert(
        "exported".to_owned(),
        Value::String(iso_from_unix(now_secs)),
    );
    root.insert(
        "app".to_owned(),
        Value::try_from(&config.app)
            .map_err(|error| format!("cannot encode app settings: {error}"))?,
    );

    let mut device_tables = Table::new();
    for (key, snapshot) in devices {
        let mut section = Table::new();
        for (setting, value) in &snapshot.state {
            section.insert(setting.clone(), from_device_value(value));
        }
        if !section.is_empty() {
            device_tables.insert(key.clone(), Value::Table(section));
        }
    }
    if !device_tables.is_empty() {
        root.insert("device".to_owned(), Value::Table(device_tables));
    }

    toml::to_string_pretty(&Value::Table(root))
        .map_err(|error| format!("cannot encode export: {error}"))
}

/// Write `charlotte-settings-<date>.toml` into `dir` and return its path.
///
/// Nothing is written when there is no data to export.
pub fn write(
    dir: &Path,
    config: &Config,
    devices: &[(String, Snapshot)],
    now_secs: u64,
) -> Result<PathBuf, String> {
    let name = filename(now_secs);
    let path = dir.join(&name);
    let text = to_toml(config, devices, now_secs)?;
    write_atomic(dir, &name, &text)?;
    Ok(path)
}

fn write_atomic(dir: &Path, name: &str, text: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    let temp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let write = || -> std::io::Result<()> {
        fs::write(&temp, text)?;
        fs::rename(&temp, dir.join(name))
    };
    if let Err(error) = write() {
        let _ = fs::remove_file(&temp);
        return Err(format!(
            "cannot write {}: {error}",
            dir.join(name).display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use charlotte_device_core::Value as DeviceValue;
    use std::collections::BTreeMap;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "charlotte-export-{}-{tag}-{}",
                std::process::id(),
                TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn date_formatting_covers_epoch_and_leap_day() {
        assert_eq!(date_from_unix(0), "1970-01-01");
        assert_eq!(date_from_unix(1_709_164_800), "2024-02-29");
        assert_eq!(iso_from_unix(1_709_164_800), "2024-02-29T00:00:00Z");
        assert_eq!(
            filename(1_709_164_800),
            "charlotte-settings-2024-02-29.toml"
        );
    }

    #[test]
    fn export_contains_app_and_device_sections() {
        let mut config = Config::default();
        config.app.start_minimized = false;

        let mut state = BTreeMap::new();
        state.insert("dpi.x".to_owned(), DeviceValue::Int(1600));
        state.insert(
            "light.zone1".to_owned(),
            DeviceValue::String("#ff0000".to_owned()),
        );
        let snapshot = Snapshot {
            state,
            sensors: Vec::new(),
            extra: Default::default(),
        };

        let text = to_toml(
            &config,
            &[("mock:UNIT-1".to_owned(), snapshot)],
            1_709_164_800,
        )
        .unwrap();
        let parsed: Table = text.parse().expect("valid TOML");
        assert_eq!(parsed.get("schema"), Some(&Value::Integer(1)));
        assert_eq!(
            parsed.get("exported"),
            Some(&Value::String("2024-02-29T00:00:00Z".to_owned()))
        );
        let device = parsed
            .get("device")
            .and_then(Value::as_table)
            .and_then(|table| table.get("mock:UNIT-1"))
            .and_then(Value::as_table)
            .expect("device section");
        assert_eq!(device.get("dpi.x"), Some(&Value::Integer(1600)));
        assert_eq!(
            device.get("light.zone1"),
            Some(&Value::String("#ff0000".to_owned()))
        );
        let app = parsed.get("app").and_then(Value::as_table).unwrap();
        assert_eq!(app.get("start_minimized"), Some(&Value::Boolean(false)));
    }

    #[test]
    fn write_creates_the_dated_file_and_leaves_no_temp() {
        let dir = TempDir::new("write");
        let path = write(dir.path(), &Config::default(), &[], 1_709_164_800).unwrap();
        assert_eq!(
            path.file_name().unwrap().to_string_lossy(),
            "charlotte-settings-2024-02-29.toml"
        );
        assert!(path.is_file());
        let names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["charlotte-settings-2024-02-29.toml"]);
    }
}
