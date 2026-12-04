//! Per-OS directory resolution.
//!
//! Every directory the application writes to goes through [`Paths`]. Resolution
//! is a pure function of the environment, so tests can supply their own lookup
//! closure and never touch the real environment.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// Environment variable that overrides [`Paths::config_dir`].
pub const CONFIG_DIR_ENV: &str = "CHARLOTTE_CONFIG_DIR";
/// Environment variable that overrides [`Paths::data_dir`].
pub const DATA_DIR_ENV: &str = "CHARLOTTE_DATA_DIR";
/// Environment variable that overrides [`Paths::cache_dir`].
pub const CACHE_DIR_ENV: &str = "CHARLOTTE_CACHE_DIR";
/// Environment variable that overrides [`Paths::state_dir`].
pub const STATE_DIR_ENV: &str = "CHARLOTTE_STATE_DIR";

const APP_DIR: &str = "charlotte";

/// The operating system family used to pick a directory layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Linux and other XDG style Unix systems.
    Linux,
    /// Windows.
    Windows,
    /// Anything else, treated like Linux when possible.
    Other,
}

impl Platform {
    /// The platform the crate was compiled for.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }
}

/// Resolved directories for one installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// User configuration, for example `~/.config/charlotte`.
    pub config_dir: PathBuf,
    /// Long lived user data, for example `~/.local/share/charlotte`.
    pub data_dir: PathBuf,
    /// Disposable cache, for example `~/.cache/charlotte`.
    pub cache_dir: PathBuf,
    /// Runtime state such as the single instance lock.
    pub state_dir: PathBuf,
    /// Where user supplied modules live, usually `data_dir/modules`.
    pub modules_dir: PathBuf,
}

/// Failure while resolving or creating directories.
#[derive(Debug)]
pub enum PathsError {
    /// A required environment variable was missing or empty.
    MissingEnv(&'static str),
    /// A directory could not be created.
    Io {
        /// Path that failed.
        path: PathBuf,
        /// Underlying error.
        source: io::Error,
    },
}

impl fmt::Display for PathsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingEnv(name) => write!(f, "required environment variable {name} is not set"),
            Self::Io { path, source } => write!(f, "cannot create {}: {source}", path.display()),
        }
    }
}

impl std::error::Error for PathsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::MissingEnv(_) => None,
            Self::Io { source, .. } => Some(source),
        }
    }
}

fn lookup_value(
    lookup: &impl Fn(&str) -> Option<String>,
    name: &'static str,
) -> Result<String, PathsError> {
    lookup(name)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or(PathsError::MissingEnv(name))
}

fn optional_value(lookup: &impl Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    lookup(name)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn override_or(lookup: &impl Fn(&str) -> Option<String>, name: &str, fallback: PathBuf) -> PathBuf {
    optional_value(lookup, name).map_or(fallback, PathBuf::from)
}

impl Paths {
    /// Resolve the directories for this process from the real environment.
    pub fn resolve() -> Result<Self, PathsError> {
        Self::resolve_with(|name| std::env::var(name).ok())
    }

    /// Resolve the directories using a caller supplied environment lookup.
    ///
    /// The closure receives a variable name and returns its value, if set.
    /// Tests use this so they never depend on the real environment.
    pub fn resolve_with(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, PathsError> {
        Self::resolve_for(Platform::current(), lookup)
    }

    /// Resolve the directories for a specific platform.
    ///
    /// This is the pure core of resolution: no real environment is read and no
    /// filesystem is touched. Windows layouts can therefore be tested on Linux.
    pub fn resolve_for(
        platform: Platform,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, PathsError> {
        match platform {
            Platform::Windows => Self::resolve_windows(&lookup),
            Platform::Linux | Platform::Other => Self::resolve_linux(&lookup),
        }
    }

    fn resolve_linux(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, PathsError> {
        let home = lookup_value(&lookup, "HOME")?;
        let config_home = optional_value(&lookup, "XDG_CONFIG_HOME")
            .map_or_else(|| PathBuf::from(&home).join(".config"), PathBuf::from);
        let data_home = optional_value(&lookup, "XDG_DATA_HOME")
            .map_or_else(|| PathBuf::from(&home).join(".local/share"), PathBuf::from);
        let cache_home = optional_value(&lookup, "XDG_CACHE_HOME")
            .map_or_else(|| PathBuf::from(&home).join(".cache"), PathBuf::from);
        let state_home = optional_value(&lookup, "XDG_STATE_HOME")
            .map_or_else(|| PathBuf::from(&home).join(".local/state"), PathBuf::from);

        let data_dir = override_or(&lookup, DATA_DIR_ENV, data_home.join(APP_DIR));
        Ok(Self {
            config_dir: override_or(&lookup, CONFIG_DIR_ENV, config_home.join(APP_DIR)),
            modules_dir: data_dir.join("modules"),
            data_dir,
            cache_dir: override_or(&lookup, CACHE_DIR_ENV, cache_home.join(APP_DIR)),
            state_dir: override_or(&lookup, STATE_DIR_ENV, state_home.join(APP_DIR)),
        })
    }

    fn resolve_windows(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, PathsError> {
        let roaming = PathBuf::from(lookup_value(&lookup, "APPDATA")?);
        let local = PathBuf::from(lookup_value(&lookup, "LOCALAPPDATA")?);

        let data_dir = override_or(&lookup, DATA_DIR_ENV, local.join(APP_DIR));
        Ok(Self {
            config_dir: override_or(&lookup, CONFIG_DIR_ENV, roaming.join(APP_DIR)),
            modules_dir: data_dir.join("modules"),
            data_dir,
            cache_dir: override_or(&lookup, CACHE_DIR_ENV, local.join(APP_DIR).join("cache")),
            state_dir: override_or(&lookup, STATE_DIR_ENV, local.join(APP_DIR).join("state")),
        })
    }

    /// Create every directory in this set, ignoring ones that already exist.
    ///
    /// Duplicate paths are created once. The first failure is returned.
    pub fn ensure(&self) -> Result<(), PathsError> {
        let mut created: Vec<&Path> = Vec::with_capacity(5);
        for path in [
            &self.config_dir,
            &self.data_dir,
            &self.cache_dir,
            &self.state_dir,
            &self.modules_dir,
        ] {
            if created.contains(&path.as_path()) {
                continue;
            }
            std::fs::create_dir_all(path).map_err(|source| PathsError::Io {
                path: path.clone(),
                source,
            })?;
            created.push(path.as_path());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn resolve(platform: Platform, pairs: &[(&str, &str)]) -> Result<Paths, PathsError> {
        let env = env(pairs);
        Paths::resolve_for(platform, |name| env.get(name).cloned())
    }

    #[test]
    fn xdg_variables_win_over_home() {
        let paths = resolve(
            Platform::Linux,
            &[
                ("HOME", "/home/u"),
                ("XDG_CONFIG_HOME", "/xdg/config"),
                ("XDG_DATA_HOME", "/xdg/data"),
                ("XDG_CACHE_HOME", "/xdg/cache"),
                ("XDG_STATE_HOME", "/xdg/state"),
            ],
        )
        .unwrap();

        assert_eq!(paths.config_dir, PathBuf::from("/xdg/config/charlotte"));
        assert_eq!(paths.data_dir, PathBuf::from("/xdg/data/charlotte"));
        assert_eq!(paths.cache_dir, PathBuf::from("/xdg/cache/charlotte"));
        assert_eq!(paths.state_dir, PathBuf::from("/xdg/state/charlotte"));
        assert_eq!(
            paths.modules_dir,
            PathBuf::from("/xdg/data/charlotte/modules")
        );
    }

    #[test]
    fn home_fallbacks_are_used_when_xdg_is_unset() {
        let paths = resolve(Platform::Linux, &[("HOME", "/home/u")]).unwrap();

        assert_eq!(paths.config_dir, PathBuf::from("/home/u/.config/charlotte"));
        assert_eq!(
            paths.data_dir,
            PathBuf::from("/home/u/.local/share/charlotte")
        );
        assert_eq!(paths.cache_dir, PathBuf::from("/home/u/.cache/charlotte"));
        assert_eq!(
            paths.state_dir,
            PathBuf::from("/home/u/.local/state/charlotte")
        );
    }

    #[test]
    fn explicit_override_wins_over_xdg() {
        let paths = resolve(
            Platform::Linux,
            &[
                ("HOME", "/home/u"),
                ("XDG_CONFIG_HOME", "/xdg/config"),
                ("XDG_DATA_HOME", "/xdg/data"),
                (CONFIG_DIR_ENV, "/override/config"),
                (DATA_DIR_ENV, "/override/data"),
                (CACHE_DIR_ENV, "/override/cache"),
                (STATE_DIR_ENV, "/override/state"),
            ],
        )
        .unwrap();

        assert_eq!(paths.config_dir, PathBuf::from("/override/config"));
        assert_eq!(paths.data_dir, PathBuf::from("/override/data"));
        assert_eq!(paths.cache_dir, PathBuf::from("/override/cache"));
        assert_eq!(paths.state_dir, PathBuf::from("/override/state"));
        assert_eq!(paths.modules_dir, PathBuf::from("/override/data/modules"));
    }

    #[test]
    fn empty_override_is_ignored() {
        let paths = resolve(
            Platform::Linux,
            &[("HOME", "/home/u"), (CONFIG_DIR_ENV, "   ")],
        )
        .unwrap();

        assert_eq!(paths.config_dir, PathBuf::from("/home/u/.config/charlotte"));
    }

    #[test]
    fn empty_xdg_variable_falls_back_to_home() {
        let paths = resolve(
            Platform::Linux,
            &[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "")],
        )
        .unwrap();

        assert_eq!(paths.config_dir, PathBuf::from("/home/u/.config/charlotte"));
    }

    #[test]
    fn windows_layout_uses_appdata_and_localappdata() {
        let paths = resolve(
            Platform::Windows,
            &[
                ("APPDATA", r"C:\Users\u\AppData\Roaming"),
                ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
            ],
        )
        .unwrap();

        let roaming = PathBuf::from(r"C:\Users\u\AppData\Roaming");
        let local = PathBuf::from(r"C:\Users\u\AppData\Local");
        assert_eq!(paths.config_dir, roaming.join("charlotte"));
        assert_eq!(paths.data_dir, local.join("charlotte"));
        assert_eq!(paths.cache_dir, local.join("charlotte").join("cache"));
        assert_eq!(paths.state_dir, local.join("charlotte").join("state"));
        assert_eq!(paths.modules_dir, local.join("charlotte").join("modules"));
    }

    #[test]
    fn windows_overrides_win() {
        let paths = resolve(
            Platform::Windows,
            &[
                ("APPDATA", r"C:\roaming"),
                ("LOCALAPPDATA", r"C:\local"),
                (CONFIG_DIR_ENV, r"D:\cfg"),
                (CACHE_DIR_ENV, r"D:\cache"),
            ],
        )
        .unwrap();

        assert_eq!(paths.config_dir, PathBuf::from(r"D:\cfg"));
        assert_eq!(paths.cache_dir, PathBuf::from(r"D:\cache"));
        assert_eq!(paths.data_dir, PathBuf::from(r"C:\local").join("charlotte"));
    }

    #[test]
    fn missing_home_is_an_error() {
        let result = resolve(Platform::Linux, &[]);
        assert!(matches!(result, Err(PathsError::MissingEnv("HOME"))));
    }

    #[test]
    fn missing_windows_appdata_is_an_error() {
        let result = resolve(Platform::Windows, &[("LOCALAPPDATA", r"C:\local")]);
        assert!(matches!(result, Err(PathsError::MissingEnv("APPDATA"))));
    }

    #[test]
    fn ensure_creates_all_directories() {
        let temp = TempDir::new("paths");
        let root = temp.path().join("nested");
        let expected = root.to_string_lossy().into_owned();
        let paths = resolve(
            Platform::Linux,
            &[
                ("HOME", &expected),
                (CONFIG_DIR_ENV, &format!("{expected}/config")),
                (DATA_DIR_ENV, &format!("{expected}/data")),
                (CACHE_DIR_ENV, &format!("{expected}/cache")),
                (STATE_DIR_ENV, &format!("{expected}/state")),
            ],
        )
        .unwrap();

        paths.ensure().unwrap();
        for dir in [
            &paths.config_dir,
            &paths.data_dir,
            &paths.cache_dir,
            &paths.state_dir,
            &paths.modules_dir,
        ] {
            assert!(dir.is_dir(), "{} should exist", dir.display());
        }

        // Calling ensure again must succeed.
        paths.ensure().unwrap();
    }
}
