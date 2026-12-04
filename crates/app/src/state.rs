//! Host-side application state: modules, devices, configuration, export.
//!
//! The Slint window never talks to a module directly. Every callback goes
//! through this type, which owns the live child processes, the current
//! snapshots, and the persisted configuration.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use charlotte_core::Discovery;
use charlotte_device_core::{Change, DeviceInfo, SettingCaps, Snapshot};
use charlotte_engine::config::Config;
use charlotte_module_host::{
    HostError, HostedModule, LoadState, ModuleHandle, ProcessModule, default_paths,
};
use charlotte_platform::paths::Paths;

use crate::conflict::{self, RunningApp};
use crate::export;
use crate::model::{self, Bundle, DeviceInput, ModuleVm, change_for};

/// One enumerated device plus the state read from its module.
struct Record {
    module: usize,
    info: DeviceInfo,
    snapshot: Snapshot,
    read_error: Option<String>,
}

/// Everything the window needs, owned by the application shell.
pub struct State {
    /// Resolved directories, absent when the environment cannot supply them.
    pub paths: Option<Paths>,
    pub config_path: PathBuf,
    pub config: Config,
    /// Non-fatal load failure (corrupt file, missing HOME, …).
    pub config_error: Option<String>,
    search_paths: Vec<PathBuf>,
    /// Directories in the search list that exist but cannot be read.
    path_errors: Vec<String>,
    hosted: Vec<HostedModule>,
    records: Vec<Record>,
    running: Vec<RunningApp>,
    pub bundle: Bundle,
}

impl State {
    /// Resolve the real environment, load modules, enumerate and read devices.
    pub fn load(discovery: &Discovery) -> Self {
        match Paths::resolve() {
            Ok(paths) => Self::load_with(discovery, Some(paths)),
            Err(error) => {
                let mut state = Self::load_with(discovery, None);
                state.config_error = Some(error.to_string());
                state
            }
        }
    }

    /// Same as [`State::load`] with caller-supplied directories, for tests.
    pub fn load_with(discovery: &Discovery, paths: Option<Paths>) -> Self {
        let config_path = paths
            .as_ref()
            .map(|paths| paths.config_dir.join(charlotte_engine::config::FILE_NAME))
            .unwrap_or_else(|| PathBuf::from(charlotte_engine::config::FILE_NAME));

        let (config, config_error) = match Config::load(&config_path) {
            Ok(config) => (config, None),
            Err(error) => (Config::default(), Some(error.to_string())),
        };

        let search_paths = if discovery.paths.is_empty() {
            default_paths()
        } else {
            discovery.paths.clone()
        };
        let path_errors = unreadable_paths(&search_paths);
        let hosted = discovery.load();
        let running = conflict::running_apps();

        let mut state = Self {
            paths,
            config_path,
            config,
            config_error,
            search_paths,
            path_errors,
            hosted,
            records: Vec::new(),
            running,
            bundle: Bundle::build(Vec::new(), Vec::new()),
        };
        state.reload();
        state
    }

    /// Re-enumerate every loaded module, re-read every device, rebuild the view.
    pub fn reload(&mut self) {
        self.running = conflict::running_apps();
        let mut records = Vec::new();

        for (module_index, module) in self.hosted.iter_mut().enumerate() {
            if module.state != LoadState::Loaded {
                continue;
            }
            let outcome = match module.handle() {
                Some(process) => enumerate_records(module_index, process),
                None => Err(HostError::protocol("module has no live process")),
            };
            match outcome {
                Ok(mut found) => records.append(&mut found),
                Err(error) => module.state = LoadState::Failed(error.to_string()),
            }
        }

        self.records = records;
        self.rebuild();
    }

    /// Apply one setting for one device. Returns a short human note on success
    /// and an error string on failure; the caller shows either inline.
    pub fn apply(
        &mut self,
        device_index: usize,
        setting_index: usize,
        raw: &str,
    ) -> Result<String, String> {
        let device = self
            .bundle
            .device(device_index)
            .ok_or_else(|| format!("no device at index {device_index}"))?;
        let record_index = device.record;
        let key = device
            .settings
            .get(setting_index)
            .map(|setting| setting.key.clone())
            .ok_or_else(|| format!("no setting at index {setting_index}"))?;
        let label = device
            .settings
            .get(setting_index)
            .map(|setting| setting.label.clone())
            .unwrap_or_else(|| key.clone());

        let record = self
            .records
            .get(record_index)
            .ok_or_else(|| format!("device {device_index} is gone"))?;
        let module_index = record.module;
        let device_id = record.info.id.clone();
        let caps: SettingCaps = record
            .info
            .settings
            .get(&key)
            .cloned()
            .ok_or_else(|| format!("module does not declare `{key}`"))?;
        let current = record.snapshot.state.get(&key).cloned();

        let change = change_for(&caps, &key, raw, current.as_ref())?;
        let requested = change.value.clone();

        let (applied, reread) = {
            let module = self
                .hosted
                .get_mut(module_index)
                .ok_or_else(|| "module is no longer loaded".to_owned())?;
            let module_id = module.id().to_owned();
            let process = module
                .process
                .as_mut()
                .ok_or_else(|| format!("module `{module_id}` is not running"))?;
            process
                .open(&device_id)
                .map_err(|error| format!("{label}: {error}"))?;
            let applied = ModuleHandle::apply(
                process,
                &device_id,
                Change {
                    key: change.key.clone(),
                    value: change.value,
                },
            )
            .map_err(|error| format!("{label}: {error}"))?;
            let reread = process.read(&device_id);
            (applied, reread)
        };

        let record = self
            .records
            .get_mut(record_index)
            .ok_or_else(|| format!("device {device_index} is gone"))?;
        match reread {
            Ok(snapshot) => {
                record.snapshot = snapshot;
                record.read_error = None;
            }
            Err(error) => {
                if let Some(state) = &applied.state {
                    record.snapshot.state = state.clone();
                }
                record.snapshot.state.insert(key, applied.actual.clone());
                record.read_error = Some(error.to_string());
            }
        }

        let actual = model::value_text(&applied.actual);
        self.rebuild();
        if applied.actual != requested {
            Ok(format!(
                "{label}: asked for {}, device reports {actual}",
                model::value_text(&applied.requested)
            ))
        } else {
            Ok(format!("{label}: {actual}"))
        }
    }

    /// Device read error worth showing on the device page, if any.
    pub fn record_error(&self, device_index: usize) -> Option<String> {
        let record = self.bundle.device(device_index)?.record;
        self.records.get(record)?.read_error.clone()
    }

    /// Change one persisted application setting.
    pub fn set_app_toggle(&mut self, name: &str, value: bool) -> Result<(), String> {
        match name {
            "start_minimized" => self.config.app.start_minimized = value,
            "close_to_tray" => self.config.app.close_to_tray = value,
            "check_module_updates" => self.config.app.check_module_updates = value,
            "module_auto_update" => self.config.app.module_auto_update = value,
            other => return Err(format!("unknown application setting `{other}`")),
        }
        self.save_config()
    }

    /// Replace the whole configuration with `Config::default` and save it.
    pub fn reset_config(&mut self) -> Result<(), String> {
        self.config = Config::default();
        self.config_error = None;
        self.save_config()
    }

    /// Write the current configuration to `config.toml`.
    pub fn save_config(&self) -> Result<(), String> {
        self.config
            .save_atomic(&self.config_path)
            .map_err(|error| error.to_string())
    }

    /// Write `charlotte-settings-<date>.toml` into the config directory.
    pub fn export(&self) -> Result<PathBuf, String> {
        let dir = self
            .paths
            .as_ref()
            .map_or_else(|| PathBuf::from("."), |paths| paths.config_dir.clone());
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        let devices: Vec<(String, Snapshot)> = self
            .records
            .iter()
            .map(|record| {
                let module = self
                    .hosted
                    .get(record.module)
                    .map_or("unknown", |module| module.id());
                let unit = record
                    .info
                    .unit_id
                    .clone()
                    .unwrap_or_else(|| record.info.id.clone());
                (format!("{module}:{unit}"), record.snapshot.clone())
            })
            .collect();
        export::write(&dir, &self.config, &devices, now)
    }

    /// Honest hint for the empty device stage or module list.
    pub fn empty_hint(&self) -> String {
        if self.bundle.modules.is_empty() {
            let dir = self.paths.as_ref().map_or_else(
                || PathBuf::from("modules"),
                |paths| paths.modules_dir.clone(),
            );
            let searched = self
                .search_paths
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let mut hint = format!(
                "No modules found. Drop a module folder into {} and refresh. Searched: {searched}.",
                dir.display()
            );
            if !self.path_errors.is_empty() {
                hint.push_str(" Cannot read: ");
                hint.push_str(&self.path_errors.join("; "));
                hint.push('.');
            }
            hint
        } else if !self.bundle.modules.iter().any(|module| module.ok) {
            "No module loaded. Open Modules to see the load error, or fix the module folder and refresh."
                .to_owned()
        } else {
            "No supported devices connected. Connect a device, then refresh.".to_owned()
        }
    }

    pub fn modules_dir(&self) -> PathBuf {
        self.paths.as_ref().map_or_else(
            || PathBuf::from("modules"),
            |paths| paths.modules_dir.clone(),
        )
    }

    pub fn search_paths(&self) -> &[PathBuf] {
        &self.search_paths
    }

    fn rebuild(&mut self) {
        let mut inputs = Vec::with_capacity(self.records.len());
        for (index, record) in self.records.iter().enumerate() {
            let module_id = self
                .hosted
                .get(record.module)
                .map_or_else(|| "unknown".to_owned(), |module| module.id().to_owned());
            inputs.push(DeviceInput {
                record: index,
                module_id,
                info: record.info.clone(),
                snapshot: record.snapshot.clone(),
                conflict: conflict::conflict_for(&record.info.vendor, &self.running),
            });
        }

        let modules: Vec<ModuleVm> = self
            .hosted
            .iter()
            .enumerate()
            .map(|(index, module)| {
                let count = self
                    .records
                    .iter()
                    .filter(|record| record.module == index)
                    .count();
                let devices = (module.state == LoadState::Loaded).then_some(count);
                model::module_vm(
                    &module.module.manifest,
                    &module.module.dir,
                    &module.state_label(),
                    devices,
                )
            })
            .collect();

        self.bundle = Bundle::build(modules, inputs);
        if !self.path_errors.is_empty() {
            self.bundle.status.push_str(" · cannot read: ");
            self.bundle.status.push_str(&self.path_errors.join("; "));
        }
    }
}

fn enumerate_records(
    module_index: usize,
    process: &mut ProcessModule,
) -> Result<Vec<Record>, HostError> {
    let devices = process.enumerate()?;
    let mut records = Vec::with_capacity(devices.len());
    for info in devices {
        let id = info.id.clone();
        let (snapshot, read_error) = match process.open(&id).and_then(|()| process.read(&id)) {
            Ok(snapshot) => (snapshot, None),
            Err(error) => (Snapshot::default(), Some(error.to_string())),
        };
        records.push(Record {
            module: module_index,
            info,
            snapshot,
            read_error,
        });
    }
    Ok(records)
}

fn unreadable_paths(paths: &[PathBuf]) -> Vec<String> {
    let mut errors = Vec::new();
    for path in paths {
        if !path.is_dir() {
            continue;
        }
        if let Err(error) = std::fs::read_dir(path) {
            errors.push(format!("{}: {error}", path.display()));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use charlotte_platform::paths::Platform;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "charlotte-state-{}-{tag}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn paths_under(root: &std::path::Path) -> Paths {
        Paths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            state_dir: root.join("state"),
            modules_dir: root.join("data/modules"),
        }
    }

    fn empty_discovery(root: &std::path::Path) -> Discovery {
        let modules = root.join("modules");
        std::fs::create_dir_all(&modules).expect("modules dir");
        Discovery {
            paths: vec![modules],
        }
    }

    #[test]
    fn config_round_trips_through_the_ui_state() {
        let dir = TempDir::new("config");
        let paths = paths_under(dir.path());
        let discovery = empty_discovery(dir.path());

        let mut state = State::load_with(&discovery, Some(paths.clone()));
        assert!(state.bundle.is_empty());
        assert!(state.config_error.is_none());
        assert!(state.config.app.start_minimized);

        state.set_app_toggle("start_minimized", false).unwrap();
        state.set_app_toggle("close_to_tray", false).unwrap();

        let text = std::fs::read_to_string(&paths.config_dir.join("config.toml")).unwrap();
        assert!(text.contains("start_minimized = false"));
        assert!(text.contains("close_to_tray = false"));

        let reloaded = State::load_with(&discovery, Some(paths.clone()));
        assert!(!reloaded.config.app.start_minimized);
        assert!(!reloaded.config.app.close_to_tray);
        assert!(reloaded.config.app.check_module_updates);

        let mut reset = reloaded;
        reset.reset_config().unwrap();
        let text = std::fs::read_to_string(&paths.config_dir.join("config.toml")).unwrap();
        assert!(text.contains("start_minimized = true"));
        assert!(reset.config.app.start_minimized);
    }

    #[test]
    fn unknown_toggle_is_rejected_without_writing() {
        let dir = TempDir::new("toggle");
        let paths = paths_under(dir.path());
        let discovery = empty_discovery(dir.path());
        let mut state = State::load_with(&discovery, Some(paths.clone()));
        assert!(state.set_app_toggle("teleport", true).is_err());
        assert!(!paths.config_dir.join("config.toml").exists());
    }

    #[test]
    fn empty_state_hint_names_the_module_directory() {
        let dir = TempDir::new("hint");
        let paths = paths_under(dir.path());
        let discovery = empty_discovery(dir.path());
        let state = State::load_with(&discovery, Some(paths.clone()));
        assert!(state.bundle.modules.is_empty());
        let hint = state.empty_hint();
        assert!(hint.contains(&paths.modules_dir.display().to_string()));
        assert!(hint.contains("Searched"));
    }

    #[test]
    fn applying_without_devices_is_an_honest_error() {
        let dir = TempDir::new("apply");
        let paths = paths_under(dir.path());
        let discovery = empty_discovery(dir.path());
        let mut state = State::load_with(&discovery, Some(paths));
        let error = state.apply(0, 0, "50").unwrap_err();
        assert!(error.contains("no device"), "{error}");
    }

    #[test]
    fn export_lands_in_the_config_directory() {
        let dir = TempDir::new("export");
        let paths = paths_under(dir.path());
        let discovery = empty_discovery(dir.path());
        let state = State::load_with(&discovery, Some(paths.clone()));
        let path = state.export().unwrap();
        assert_eq!(path.parent(), Some(paths.config_dir.as_path()));
        assert!(path.is_file());
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("charlotte-settings-"), "{name}");
        assert!(name.ends_with(".toml"));
    }

    #[test]
    fn forged_paths_are_used_by_the_platform_crate() {
        let dir = TempDir::new("paths");
        let paths = paths_under(dir.path());
        assert_eq!(paths.config_dir, dir.path().join("config"));
        assert_eq!(
            Paths::resolve_for(Platform::Linux, |name| match name {
                "HOME" => Some(dir.path().display().to_string()),
                _ => None,
            })
            .unwrap()
            .config_dir,
            dir.path().join(".config/charlotte")
        );
    }
}
