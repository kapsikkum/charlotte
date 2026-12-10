//! Versioned TOML configuration with atomic saves and quarantine.
//!
//! The engine never decides where the configuration lives: callers resolve a
//! path (see `charlotte-platform`) and pass it in. Saving writes a temporary
//! file next to the target and renames it into place, so a crash leaves either
//! the old complete file or the new complete file, never a half-written one.
//!
//! A file that cannot be parsed, or whose `schema` is not an older integer, is
//! **never** overwritten. It is renamed to `<path>.corrupt-<unix-ts>` and the
//! returned error carries the quarantine path, so the caller can tell the user
//! where their file went.
//!
//! Missing `schema` (or `schema = 0`) is migrated to [`CURRENT_SCHEMA`] in
//! memory: known keys get their defaults, unknown top-level tables are kept
//! verbatim, and the migrated result is written on the next save. A schema
//! newer than this build is a typed error; the file is left untouched so a
//! newer Charlotte can still read it.
//!
//! Unknown device keys and unknown rule values survive a round trip because
//! they are stored as [`toml::Value`]. Unknown *top-level* tables are kept in
//! [`Config::extra`].

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::ser::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use toml::{Table, Value};

use crate::profiles::ProfileSet;
use crate::rules::{DiffMap, Rule};

/// Schema version this build reads and writes.
pub const CURRENT_SCHEMA: u32 = 1;

/// Default file name, used by documentation and callers that need one.
pub const FILE_NAME: &str = "config.toml";

/// Keys the engine owns at the top level. Everything else goes in
/// [`Config::extra`].
const KNOWN_KEYS: [&str; 5] = ["schema", "app", "profiles", "rules", "rule_overrides"];

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Largest config file this build will read.
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

/// Application-level settings. Unknown keys under `[app]` are not preserved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// Poll interval while the window is open, milliseconds.
    pub poll_open_ms: u64,
    /// Poll interval while only the tray is present, milliseconds.
    pub poll_tray_ms: u64,
    /// Start with the window hidden.
    pub start_minimized: bool,
    /// Closing the window keeps the app running in the tray.
    pub close_to_tray: bool,
    /// Allow checking the module repository for updates.
    pub check_module_updates: bool,
    /// Apply module updates automatically instead of only notifying.
    pub module_auto_update: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            poll_open_ms: 1000,
            poll_tray_ms: 5000,
            start_minimized: true,
            close_to_tray: true,
            check_module_updates: true,
            module_auto_update: false,
        }
    }
}

/// The whole configuration file.
///
/// `schema`, `app`, `profiles`, `rules`, and `rule_overrides` are the stable
/// top-level keys. [`Config::extra`] holds anything else found on disk and is
/// written back unchanged.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Schema version. Loading always normalises this to [`CURRENT_SCHEMA`].
    pub schema: u32,
    /// Application settings.
    pub app: AppSettings,
    /// AC and battery profiles.
    pub profiles: ProfileSet,
    /// Per-executable rules in priority order.
    pub rules: Vec<Rule>,
    /// Device overrides that apply regardless of the active profile.
    pub rule_overrides: DiffMap,
    /// Unknown top-level tables, preserved verbatim.
    pub extra: Table,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema: CURRENT_SCHEMA,
            app: AppSettings::default(),
            profiles: ProfileSet::default(),
            rules: Vec::new(),
            rule_overrides: DiffMap::new(),
            extra: Table::new(),
        }
    }
}

/// Failure to load or save the configuration.
#[derive(Debug)]
pub enum ConfigError {
    /// Reading, writing, renaming, or creating a directory failed.
    Io {
        /// Path being operated on.
        path: PathBuf,
        /// Underlying error.
        source: io::Error,
    },
    /// The file was invalid and has been moved aside.
    Corrupt {
        /// Original path, now vacated.
        path: PathBuf,
        /// Where the invalid file was moved.
        quarantined: PathBuf,
        /// Why it was rejected.
        reason: String,
    },
    /// The file was written by a newer build.
    NewerSchema {
        /// File that was rejected.
        path: PathBuf,
        /// Schema found in the file.
        found: u32,
        /// Schema this build supports.
        supported: u32,
    },
    /// A known table had the wrong shape.
    Type {
        /// Top-level key that failed to deserialize.
        key: String,
        /// Underlying TOML error.
        source: toml::de::Error,
    },
    /// The configuration could not be serialized.
    Serialize {
        /// Path the value was being written to, empty when not yet known.
        path: PathBuf,
        /// Underlying TOML error.
        source: toml::ser::Error,
    },
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "config I/O error at {}: {source}", path.display())
            }
            Self::Corrupt {
                path,
                quarantined,
                reason,
            } => write!(
                f,
                "invalid config {} ({reason}); moved to {}",
                path.display(),
                quarantined.display()
            ),
            Self::NewerSchema {
                path,
                found,
                supported,
            } => write!(
                f,
                "config {} uses schema {found}, this build supports {supported}",
                path.display()
            ),
            Self::Type { key, source } => {
                write!(f, "config key `{key}` has the wrong shape: {source}")
            }
            Self::Serialize { path, source } => {
                write!(
                    f,
                    "cannot serialize config for {}: {source}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Type { source, .. } => Some(source),
            Self::Serialize { source, .. } => Some(source),
            Self::Corrupt { .. } | Self::NewerSchema { .. } => None,
        }
    }
}

impl Config {
    /// Load `path`, or return the defaults when the file does not exist.
    ///
    /// A corrupt file is quarantined and reported; a file with a newer schema
    /// is reported and left in place.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match fs::metadata(path) {
            Ok(metadata) if metadata.len() > MAX_CONFIG_BYTES => {
                return Err(ConfigError::Io {
                    path: path.to_owned(),
                    source: io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "config file is {} bytes, over the {MAX_CONFIG_BYTES} byte limit",
                            metadata.len()
                        ),
                    ),
                });
            }
            Ok(_) => {}
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(source) => {
                return Err(ConfigError::Io {
                    path: path.to_owned(),
                    source,
                });
            }
        }

        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(source) if source.kind() == io::ErrorKind::InvalidData => {
                return Err(quarantine(path, "file is not valid UTF-8"));
            }
            Err(source) => {
                return Err(ConfigError::Io {
                    path: path.to_owned(),
                    source,
                });
            }
        };

        let table: Table = match text.parse() {
            Ok(table) => table,
            Err(source) => return Err(quarantine(path, source.to_string())),
        };

        let schema = match table.get("schema") {
            None => 0,
            Some(Value::Integer(value)) => match u32::try_from(*value) {
                Ok(schema) => schema,
                Err(_) => {
                    return Err(quarantine(path, format!("schema is out of range: {value}")));
                }
            },
            Some(other) => {
                return Err(quarantine(
                    path,
                    format!("schema must be an integer, got {other}"),
                ));
            }
        };

        if schema > CURRENT_SCHEMA {
            return Err(ConfigError::NewerSchema {
                path: path.to_owned(),
                found: schema,
                supported: CURRENT_SCHEMA,
            });
        }

        match Self::from_table(table) {
            Ok(config) => Ok(config),
            Err(error @ ConfigError::Type { .. }) => Err(quarantine(path, error.to_string())),
            Err(error) => Err(error),
        }
    }

    /// Write the configuration atomically to `path`.
    ///
    /// A sibling temporary file is written, flushed, and renamed over the
    /// target. The temporary file is removed if anything fails, so the
    /// directory never keeps a stray `*.tmp`.
    pub fn save_atomic(&self, path: &Path) -> Result<(), ConfigError> {
        let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty());
        let dir = parent.unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(dir).map_err(|source| ConfigError::Io {
            path: dir.to_owned(),
            source,
        })?;

        let text = self.to_toml_string()?;

        let name = path
            .file_name()
            .map_or_else(|| FILE_NAME.into(), std::ffi::OsStr::to_owned);

        for _ in 0..10 {
            let mut temp_name = std::ffi::OsString::from(".");
            temp_name.push(&name);
            temp_name.push(format!(
                ".{}.{}.tmp",
                std::process::id(),
                TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let temp = dir.join(temp_name);

            let mut file = match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)
            {
                Ok(file) => file,
                Err(source) if source.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(source) => {
                    return Err(ConfigError::Io {
                        path: path.to_owned(),
                        source,
                    });
                }
            };

            let write_result = file
                .write_all(text.as_bytes())
                .and_then(|()| file.sync_all());
            drop(file);
            if let Err(source) = write_result {
                let _ = fs::remove_file(&temp);
                return Err(ConfigError::Io {
                    path: path.to_owned(),
                    source,
                });
            }
            if let Err(source) = fs::rename(&temp, path) {
                let _ = fs::remove_file(&temp);
                return Err(ConfigError::Io {
                    path: path.to_owned(),
                    source,
                });
            }

            #[cfg(unix)]
            {
                if let Ok(parent) = fs::File::open(dir) {
                    let _ = parent.sync_all();
                }
            }
            return Ok(());
        }

        Err(ConfigError::Io {
            path: path.to_owned(),
            source: io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not create a unique temporary config file",
            ),
        })
    }

    /// Serialize the configuration to a TOML document.
    pub fn to_toml_string(&self) -> Result<String, ConfigError> {
        toml::to_string_pretty(self).map_err(|source| ConfigError::Serialize {
            path: PathBuf::new(),
            source,
        })
    }

    /// Build a configuration from an already parsed TOML table.
    ///
    /// The schema is normalized to [`CURRENT_SCHEMA`]. Unknown top-level
    /// tables are collected into [`Config::extra`].
    fn from_table(mut table: Table) -> Result<Self, ConfigError> {
        if let Some(value) = table.remove("schema") {
            match value {
                Value::Integer(found) => {
                    let Ok(found) = u32::try_from(found) else {
                        return Err(ConfigError::Type {
                            key: "schema".to_owned(),
                            source: invalid_value(Value::Integer(found)),
                        });
                    };
                    if found > CURRENT_SCHEMA {
                        return Err(ConfigError::NewerSchema {
                            path: PathBuf::new(),
                            found,
                            supported: CURRENT_SCHEMA,
                        });
                    }
                }
                other => {
                    return Err(ConfigError::Type {
                        key: "schema".to_owned(),
                        source: invalid_value(other),
                    });
                }
            }
        }

        let app = take(&mut table, "app")?.unwrap_or_default();
        let profiles = take(&mut table, "profiles")?.unwrap_or_default();
        let rules = take(&mut table, "rules")?.unwrap_or_default();
        let rule_overrides = take(&mut table, "rule_overrides")?.unwrap_or_default();

        Ok(Self {
            schema: CURRENT_SCHEMA,
            app,
            profiles,
            rules,
            rule_overrides,
            extra: table,
        })
    }
}

impl Serialize for Config {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut table = Table::new();
        for (key, value) in &self.extra {
            if !KNOWN_KEYS.contains(&key.as_str()) {
                table.insert(key.clone(), value.clone());
            }
        }
        table.insert("schema".to_owned(), Value::Integer(i64::from(self.schema)));
        table.insert(
            "app".to_owned(),
            Value::try_from(&self.app).map_err(S::Error::custom)?,
        );
        table.insert(
            "profiles".to_owned(),
            Value::try_from(&self.profiles).map_err(S::Error::custom)?,
        );
        if !self.rules.is_empty() {
            table.insert(
                "rules".to_owned(),
                Value::try_from(&self.rules).map_err(S::Error::custom)?,
            );
        }
        if !self.rule_overrides.is_empty() {
            table.insert(
                "rule_overrides".to_owned(),
                Value::try_from(&self.rule_overrides).map_err(S::Error::custom)?,
            );
        }
        table.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Config {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let table = Table::deserialize(deserializer)?;
        Self::from_table(table).map_err(serde::de::Error::custom)
    }
}

fn take<T>(table: &mut Table, key: &str) -> Result<Option<T>, ConfigError>
where
    T: DeserializeOwned,
{
    match table.remove(key) {
        None => Ok(None),
        Some(value) => value
            .try_into()
            .map(Some)
            .map_err(|source| ConfigError::Type {
                key: key.to_owned(),
                source,
            }),
    }
}

/// Rename an invalid file aside and report where it went.
fn quarantine(path: &Path, reason: impl Into<String>) -> ConfigError {
    let reason = reason.into();
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());

    let base = path
        .file_name()
        .map_or_else(std::ffi::OsString::new, std::ffi::OsStr::to_owned);
    let mut quarantined = path.with_file_name({
        let mut name = base;
        name.push(format!(".corrupt-{timestamp}"));
        name
    });

    // Two bad loads in the same second must not clobber each other: claim
    // the destination with an exclusive placeholder before renaming onto it.
    let mut suffix = 0u32;
    loop {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&quarantined)
        {
            Ok(file) => {
                drop(file);
                break;
            }
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
            Err(source) => {
                return ConfigError::Io {
                    path: path.to_owned(),
                    source,
                };
            }
        }
        suffix += 1;
        let mut name = path
            .file_name()
            .map_or_else(std::ffi::OsString::new, std::ffi::OsStr::to_owned);
        name.push(format!(".corrupt-{timestamp}-{suffix}"));
        quarantined = path.with_file_name(name);
    }
    let _ = fs::remove_file(&quarantined);

    match fs::rename(path, &quarantined) {
        Ok(()) => ConfigError::Corrupt {
            path: path.to_owned(),
            quarantined,
            reason,
        },
        Err(source) => ConfigError::Io {
            path: path.to_owned(),
            source,
        },
    }
}

/// The `toml` crate cannot construct a deserialization error on its own, so a
/// type error is reported as a custom one through a tiny helper message.
fn invalid_value(value: Value) -> toml::de::Error {
    // `toml::de::Error: serde::de::Error`, so `custom` is available.
    <toml::de::Error as serde::de::Error>::custom(format!("expected an integer, got {value}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn write(path: &Path, text: &str) {
        fs::write(path, text).expect("write fixture");
    }

    #[test]
    fn missing_file_loads_defaults() {
        let dir = TempDir::new("config-missing");
        let config = Config::load(&dir.path().join("config.toml")).expect("defaults");
        assert_eq!(config, Config::default());
        assert_eq!(config.schema, CURRENT_SCHEMA);
        assert!(config.app.start_minimized);
        assert!(!config.app.module_auto_update);
    }

    #[test]
    fn round_trip_preserves_unknown_keys() {
        let dir = TempDir::new("config-roundtrip");
        let path = dir.path().join("config.toml");

        let mut config = Config::default();
        config.app.poll_open_ms = 250;
        config
            .profiles
            .battery
            .entry("logitech-hidpp:MOCK-MS".to_owned())
            .or_default()
            .insert("dpi.x".to_owned(), Value::Integer(1600));
        config.rules.push(Rule {
            exe: "game.exe".to_owned(),
            overrides: DiffMap::new(),
        });

        let mut future = Table::new();
        future.insert("enabled".to_owned(), Value::Boolean(true));
        let mut extra = Table::new();
        extra.insert("future".to_owned(), Value::Table(future));
        extra.insert(
            "device".to_owned(),
            Value::Table(
                [(
                    "razer-laptop:SN-1".to_owned(),
                    Value::Table(
                        [(
                            "future.key".to_owned(),
                            Value::Array(vec![Value::Integer(1)]),
                        )]
                        .into_iter()
                        .collect(),
                    ),
                )]
                .into_iter()
                .collect(),
            ),
        );
        config.extra = extra;

        config.save_atomic(&path).expect("save");
        let loaded = Config::load(&path).expect("load");
        assert_eq!(loaded, config);
        assert!(loaded.extra.contains_key("device"));
        assert!(loaded.extra.contains_key("future"));
    }

    #[test]
    fn atomic_save_leaves_no_temp_file() {
        let dir = TempDir::new("config-atomic");
        let path = dir.path().join("config.toml");
        Config::default().save_atomic(&path).expect("save");

        let names: Vec<_> = fs::read_dir(dir.path())
            .expect("read dir")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("config.toml")]);
    }

    #[test]
    fn oversized_file_is_rejected_and_left_in_place() {
        let dir = TempDir::new("config-oversized");
        let path = dir.path().join("config.toml");
        let body = vec![b'x'; (MAX_CONFIG_BYTES + 1) as usize];
        fs::write(&path, &body).expect("write fixture");

        let error = Config::load(&path).expect_err("must reject");
        assert!(
            matches!(error, ConfigError::Io { .. }),
            "expected Io, got {error:?}"
        );
        assert_eq!(
            fs::metadata(&path).expect("metadata").len(),
            body.len() as u64
        );
    }

    #[test]
    fn corrupt_file_is_quarantined_not_overwritten() {
        let dir = TempDir::new("config-corrupt");
        let path = dir.path().join("config.toml");
        write(&path, "schema = 1\n[app\nbroken");

        let error = Config::load(&path).expect_err("must reject");
        let quarantined = match error {
            ConfigError::Corrupt {
                path: reported,
                quarantined,
                ..
            } => {
                assert_eq!(reported, path);
                quarantined
            }
            other => panic!("expected Corrupt, got {other:?}"),
        };

        assert!(!path.exists());
        assert!(quarantined.exists());
        assert_eq!(
            fs::read_to_string(&quarantined).expect("quarantined body"),
            "schema = 1\n[app\nbroken"
        );
        assert!(
            quarantined
                .file_name()
                .expect("name")
                .to_string_lossy()
                .contains(".corrupt-")
        );
    }

    #[test]
    fn wrong_shape_is_quarantined() {
        let dir = TempDir::new("config-type");
        let path = dir.path().join("config.toml");
        write(&path, "schema = 1\n[app]\npoll_open_ms = \"soon\"\n");

        let error = Config::load(&path).expect_err("must reject");
        assert!(matches!(error, ConfigError::Corrupt { .. }));
        assert!(!path.exists());
    }

    #[test]
    fn migration_fills_defaults_and_keeps_unknown_tables() {
        let dir = TempDir::new("config-migrate");
        let path = dir.path().join("config.toml");
        write(
            &path,
            "[app]\npoll_open_ms = 123\nclose_to_tray = false\n\n[future]\nflag = true\n",
        );

        let loaded = Config::load(&path).expect("migrate");
        assert_eq!(loaded.schema, CURRENT_SCHEMA);
        assert_eq!(loaded.app.poll_open_ms, 123);
        assert!(!loaded.app.close_to_tray);
        assert_eq!(loaded.app.poll_tray_ms, 5000);
        assert_eq!(
            loaded.extra.get("future"),
            Some(&Value::Table(
                [("flag".to_owned(), Value::Boolean(true))]
                    .into_iter()
                    .collect()
            ))
        );

        loaded.save_atomic(&path).expect("save migrated");
        let text = fs::read_to_string(&path).expect("read migrated");
        assert!(text.contains("[future]"));
        assert!(text.contains("flag = true"));
        let again = Config::load(&path).expect("reload");
        assert_eq!(again.extra.get("future"), loaded.extra.get("future"));
    }

    #[test]
    fn newer_schema_is_rejected_and_left_in_place() {
        let dir = TempDir::new("config-newer");
        let path = dir.path().join("config.toml");
        let body = "schema = 99\n[app]\npoll_open_ms = 123\n";
        write(&path, body);

        let error = Config::load(&path).expect_err("must reject");
        match error {
            ConfigError::NewerSchema {
                found, supported, ..
            } => {
                assert_eq!(found, 99);
                assert_eq!(supported, CURRENT_SCHEMA);
            }
            other => panic!("expected NewerSchema, got {other:?}"),
        }
        assert_eq!(fs::read_to_string(&path).expect("untouched"), body);
    }

    #[test]
    fn example_shape_parses() {
        let text = r#"
schema = 1

[app]
poll_open_ms = 1000
poll_tray_ms = 5000
start_minimized = true
close_to_tray = true
check_module_updates = true
module_auto_update = false

[profiles.ac]
[profiles.ac."logitech-hidpp:MOCK-MS"]
"dpi.x" = 1600

[profiles.battery]
[[rules]]
exe = "game.exe"
[rule_overrides]
"logitech-hidpp:MOCK-MS"."report.rate" = 1000
"#;

        let config: Config = toml::from_str(text).expect("parse example");
        assert_eq!(
            config
                .profiles
                .ac
                .get("logitech-hidpp:MOCK-MS")
                .and_then(|keys| keys.get("dpi.x")),
            Some(&Value::Integer(1600))
        );
        assert_eq!(config.rules.len(), 1);
        assert_eq!(
            config
                .rule_overrides
                .get("logitech-hidpp:MOCK-MS")
                .and_then(|keys| keys.get("report.rate")),
            Some(&Value::Integer(1000))
        );
    }
}
