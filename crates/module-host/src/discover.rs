//! Module discovery: search paths, `module.toml` parsing, OS/arch filtering,
//! and entry-point resolution.

use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use charlotte_device_core::{Extra, ModuleManifest};
use charlotte_platform::paths::{DATA_DIR_ENV, Paths, PathsError};

use crate::PROTOCOL_ABI;

/// Discovery result for one module directory, before it is spawned.
#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveredModule {
    pub manifest: ModuleManifest,
    /// The module directory (the one containing `module.toml`).
    pub dir: PathBuf,
    /// Resolved entry point; `None` for data-only or invalid modules.
    pub entry: Option<PathBuf>,
    pub state: LoadState,
}

/// Where a module is in its lifecycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadState {
    /// Manifest is valid and the module can be spawned.
    Ready,
    /// Valid data-only module. v1 lists it but does not run it.
    DataOnly,
    /// Valid module that cannot run on this OS/arch.
    Incompatible(String),
    /// Broken directory or manifest.
    Invalid(String),
    /// Spawned and answered `hello`.
    Loaded,
    /// Spawn or handshake failed.
    Failed(String),
}

impl LoadState {
    pub fn label(&self) -> String {
        match self {
            LoadState::Ready => "ready".to_owned(),
            LoadState::DataOnly => "data-only".to_owned(),
            LoadState::Incompatible(reason) => format!("wrong OS/arch: {reason}"),
            LoadState::Invalid(reason) => format!("invalid: {reason}"),
            LoadState::Loaded => "loaded".to_owned(),
            LoadState::Failed(reason) => format!("failed: {reason}"),
        }
    }
}

/// `CHARLOTTE_DEV_MODULES` counts only as "1" or "true" (case-insensitive);
/// "0", "false", "" and anything else leave dev modules disabled.
fn dev_modules_enabled() -> bool {
    env::var("CHARLOTTE_DEV_MODULES")
        .map(|value| {
            let value = value.trim();
            value.eq_ignore_ascii_case("1") || value.eq_ignore_ascii_case("true")
        })
        .unwrap_or(false)
}

/// Default search order for v1, lowest precedence to highest:
///
/// 1. system module directories;
/// 2. the user data directory resolved by `charlotte-platform`;
/// 3. the dev fallback `./modules`;
/// 4. explicit `CHARLOTTE_MODULE_PATH` entries.
///
/// Later paths win when two directories declare the same module id. Missing
/// directories are ignored by discovery.
pub fn default_paths() -> Vec<PathBuf> {
    let system = system_module_dirs();
    let user = resolve_paths()
        .ok()
        .map(|paths| paths.data_dir.join("modules"));
    let dev = (dev_modules_enabled() || cfg!(debug_assertions)).then(|| PathBuf::from("modules"));
    let explicit = env::var_os("CHARLOTTE_MODULE_PATH")
        .map(|raw| {
            env::split_paths(&raw)
                .filter(|path| !path.as_os_str().is_empty())
                .collect()
        })
        .unwrap_or_default();
    ordered_paths(system, user, dev, explicit)
}

/// Resolve data dirs through `charlotte-platform`, which owns the XDG/APPDATA
/// rules. `CHARLOTTE_DATA_HOME` is accepted as a legacy alias for the platform
/// crate's `CHARLOTTE_DATA_DIR`.
fn resolve_paths() -> Result<Paths, PathsError> {
    paths_from(|name| env::var(name).ok())
}

fn paths_from(lookup: impl Fn(&str) -> Option<String>) -> Result<Paths, PathsError> {
    Paths::resolve_with(|name| {
        if name == DATA_DIR_ENV {
            lookup("CHARLOTTE_DATA_HOME")
                .filter(|value| !value.trim().is_empty())
                .or_else(|| lookup(name))
        } else {
            lookup(name)
        }
    })
}

/// Build the ordered search list. Pure so precedence can be tested without
/// touching the host environment.
fn ordered_paths(
    system: Vec<PathBuf>,
    user: Option<PathBuf>,
    dev: Option<PathBuf>,
    explicit: Vec<PathBuf>,
) -> Vec<PathBuf> {
    let mut paths = system;
    paths.extend(user);
    paths.extend(dev);
    paths.extend(explicit);
    paths
}

#[cfg(windows)]
fn system_module_dirs() -> Vec<PathBuf> {
    env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .map(|dir| vec![dir.join("modules")])
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn system_module_dirs() -> Vec<PathBuf> {
    [
        "/usr/lib/charlotte/modules",
        "/usr/local/lib/charlotte/modules",
    ]
    .into_iter()
    .map(PathBuf::from)
    .filter(|path| path.is_dir())
    .collect()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn system_module_dirs() -> Vec<PathBuf> {
    Vec::new()
}

/// Discover modules under `paths`. Later paths win when the same module id is
/// declared more than once; within one directory the first `module.toml` id
/// wins. Results are sorted by id for stable output.
pub fn discover_in(paths: &[PathBuf]) -> Vec<DiscoveredModule> {
    let dev_modules = dev_modules_enabled();
    let mut found: BTreeMap<String, DiscoveredModule> = BTreeMap::new();

    for path in paths {
        let Ok(entries) = fs::read_dir(path) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|candidate| candidate.is_dir())
            .collect();
        dirs.sort();

        let mut seen_in_dir: HashSet<String> = HashSet::new();
        for dir in dirs {
            if !dir.join("module.toml").is_file() {
                continue;
            }
            let module = read_module(&dir);
            if module.manifest.dev_only && !dev_modules {
                continue;
            }
            if !seen_in_dir.insert(module.manifest.id.clone()) {
                continue;
            }
            // A later search path replaces the earlier copy of this id.
            found.insert(module.manifest.id.clone(), module);
        }
    }

    found.into_values().collect()
}

/// Discover using [`default_paths`].
pub fn discover() -> Vec<DiscoveredModule> {
    discover_in(&default_paths())
}

fn read_module(dir: &Path) -> DiscoveredModule {
    let manifest_path = dir.join("module.toml");
    let text = match fs::read_to_string(&manifest_path) {
        Ok(text) => text,
        Err(error) => {
            return invalid(
                dir,
                dir_name(dir),
                format!("cannot read {}: {error}", manifest_path.display()),
            );
        }
    };
    let manifest: ModuleManifest = match toml::from_str(&text) {
        Ok(manifest) => manifest,
        Err(error) => {
            return invalid(dir, dir_name(dir), format!("bad module.toml: {error}"));
        }
    };
    let id = manifest.id.clone();

    if manifest.abi != PROTOCOL_ABI {
        let abi = manifest.abi;
        return DiscoveredModule {
            manifest,
            dir: dir.to_path_buf(),
            entry: None,
            state: LoadState::Incompatible(format!("module abi {abi}, core abi {PROTOCOL_ABI}")),
        };
    }

    let os = env::consts::OS;
    if !manifest.os.is_empty() && !manifest.os.iter().any(|value| value == os) {
        let module_os = manifest.os.clone();
        return DiscoveredModule {
            manifest,
            dir: dir.to_path_buf(),
            entry: None,
            state: LoadState::Incompatible(format!("module os {module_os:?}, host os {os}")),
        };
    }

    let arch = env::consts::ARCH;
    if !manifest.arch.is_empty() && !manifest.arch.iter().any(|value| value == arch) {
        let module_arch = manifest.arch.clone();
        return DiscoveredModule {
            manifest,
            dir: dir.to_path_buf(),
            entry: None,
            state: LoadState::Incompatible(format!(
                "module arch {module_arch:?}, host arch {arch}"
            )),
        };
    }

    if manifest.data_only {
        return DiscoveredModule {
            manifest,
            dir: dir.to_path_buf(),
            entry: None,
            state: LoadState::DataOnly,
        };
    }

    let entry = match resolve_entry(dir, &manifest) {
        Some(entry) => entry,
        None => {
            return DiscoveredModule {
                manifest,
                dir: dir.to_path_buf(),
                entry: None,
                state: LoadState::Invalid(format!(
                    "entry not found (looked for module.py and bin/{id})"
                )),
            };
        }
    };

    DiscoveredModule {
        manifest,
        dir: dir.to_path_buf(),
        entry: Some(entry),
        state: LoadState::Ready,
    }
}

fn resolve_entry(dir: &Path, manifest: &ModuleManifest) -> Option<PathBuf> {
    if let Some(entry) = &manifest.entry {
        let path = dir.join(entry);
        if path.is_file() {
            return Some(path);
        }
        // A manifest is written once for every OS, so `entry = "bin/thing"` must
        // still resolve to `bin/thing.exe` on Windows.
        if cfg!(windows) {
            let exe = dir.join(format!("{entry}.exe"));
            return exe.is_file().then_some(exe);
        }
        return None;
    }
    let python = dir.join("module.py");
    if python.is_file() {
        return Some(python);
    }
    let name = if cfg!(windows) {
        format!("{}.exe", manifest.id)
    } else {
        manifest.id.clone()
    };
    let binary = dir.join("bin").join(name);
    binary.is_file().then_some(binary)
}

fn dir_name(dir: &Path) -> String {
    dir.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "?".to_owned())
}

fn invalid(dir: &Path, id: String, reason: String) -> DiscoveredModule {
    DiscoveredModule {
        manifest: ModuleManifest {
            id,
            name: "(invalid)".to_owned(),
            version: "0.0.0".to_owned(),
            abi: 0,
            os: Vec::new(),
            arch: Vec::new(),
            entry: None,
            data_only: false,
            dev_only: false,
            extra: Extra::new(),
        },
        dir: dir.to_path_buf(),
        entry: None,
        state: LoadState::Invalid(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!(
                "charlotte-discovery-{}-{tag}-{counter}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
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

    fn write_module(root: &Path, dir_name: &str, id: &str, name: &str) {
        let dir = root.join(dir_name);
        fs::create_dir_all(&dir).expect("create module dir");
        fs::write(
            dir.join("module.toml"),
            format!(
                "id = \"{id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\nabi = 1\nos = []\narch = []\nentry = \"module.py\"\n"
            ),
        )
        .expect("write manifest");
        fs::write(dir.join("module.py"), "").expect("write entry");
    }

    #[cfg(windows)]
    #[test]
    fn explicit_entry_finds_the_exe_on_windows() {
        let root = TempDir::new("entry-exe");
        let dir = root.path().join("tool");
        fs::create_dir_all(dir.join("bin")).expect("create bin");
        fs::write(
            dir.join("module.toml"),
            "id = \"tool\"\nname = \"Tool\"\nversion = \"0.1.0\"\nabi = 1\nos = []\narch = []\nentry = \"bin/tool\"\n",
        )
        .expect("write manifest");
        fs::write(dir.join("bin").join("tool.exe"), "").expect("write exe");

        let found = discover_in(&[root.path().to_path_buf()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].state, LoadState::Ready);
        assert_eq!(
            found[0].entry.as_deref(),
            Some(dir.join("bin").join("tool.exe").as_path())
        );
    }

    #[test]
    fn path_precedence_is_lowest_to_highest() {
        let paths = ordered_paths(
            vec![PathBuf::from("system")],
            Some(PathBuf::from("user")),
            Some(PathBuf::from("dev")),
            vec![PathBuf::from("explicit-a"), PathBuf::from("explicit-b")],
        );
        assert_eq!(
            paths,
            vec![
                PathBuf::from("system"),
                PathBuf::from("user"),
                PathBuf::from("dev"),
                PathBuf::from("explicit-a"),
                PathBuf::from("explicit-b"),
            ]
        );
    }

    #[test]
    fn explicit_entries_override_user_and_system() {
        let root = TempDir::new("precedence");
        let system = root.path().join("system");
        let user = root.path().join("user");
        let explicit_a = root.path().join("explicit-a");
        let explicit_b = root.path().join("explicit-b");
        write_module(&system, "dup", "dup", "system-copy");
        write_module(&user, "dup", "dup", "user-copy");
        write_module(&explicit_a, "dup", "dup", "explicit-a-copy");
        write_module(&explicit_b, "dup", "dup", "explicit-b-copy");

        let user_wins = discover_in(&[system.clone(), user.clone()]);
        assert_eq!(user_wins.len(), 1);
        assert_eq!(user_wins[0].manifest.name, "user-copy");

        let found = discover_in(&[system, user, explicit_a, explicit_b]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest.id, "dup");
        assert_eq!(found[0].manifest.name, "explicit-b-copy");
    }

    #[test]
    fn first_id_wins_within_one_directory() {
        let root = TempDir::new("within");
        write_module(root.path(), "a-first", "dup", "first-copy");
        write_module(root.path(), "b-second", "dup", "second-copy");

        let found = discover_in(&[root.path().to_path_buf()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest.name, "first-copy");
    }

    #[test]
    fn charlotte_data_home_is_honored_through_paths() {
        let root = TempDir::new("data-home");
        let home = root.path().join("home");
        let xdg = root.path().join("xdg");
        let data = root.path().join("data");
        fs::create_dir_all(&home).expect("create home");
        fs::create_dir_all(&xdg).expect("create xdg");
        write_module(&data.join("modules"), "data-mod", "data-mod", "data-copy");

        let env_map = HashMap::from([
            ("HOME", home.display().to_string()),
            ("XDG_DATA_HOME", xdg.display().to_string()),
            ("CHARLOTTE_DATA_HOME", data.display().to_string()),
        ]);
        let paths = paths_from(|name| env_map.get(name).cloned()).expect("resolve paths");

        assert_eq!(paths.data_dir, data);
        assert_eq!(paths.modules_dir, data.join("modules"));

        let search = ordered_paths(
            Vec::new(),
            Some(paths.data_dir.join("modules")),
            None,
            Vec::new(),
        );
        let found = discover_in(&search);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest.id, "data-mod");
    }
}
