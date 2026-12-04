//! Charlotte command surface: module discovery, tree dump, one-off setting
//! writes, and a read-only HID probe.
//!
//! This crate is the CLI half of the single `charlotte` executable. It has no
//! Slint dependency; `charlotte-app` owns the window and forwards CLI arguments
//! to [`run`].
//!
//! Exit codes: 0 ok, 1 usage, 2 module or protocol failure.

mod probe;

use std::collections::HashSet;
use std::path::PathBuf;

use charlotte_device_core::{Change, DeviceInfo, Panel, SettingCaps, Snapshot, Value};
use charlotte_module_host::{HostedModule, LoadState, load, load_in};
use serde_json::json;

/// Exit code for success.
pub const EXIT_OK: i32 = 0;
/// Exit code for a usage error.
pub const EXIT_USAGE: i32 = 1;
/// Exit code for a module, device, or protocol failure.
pub const EXIT_FAILURE: i32 = 2;

/// Module discovery options shared by the UI shell and the CLI.
///
/// `--modules <dir>` is repeatable and replaces the host defaults. It also
/// accepts the `--modules=<dir>` form. There is no demo mode: an empty module
/// set is a real empty state, not sample data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Discovery {
    pub paths: Vec<PathBuf>,
}

impl Discovery {
    /// Remove discovery flags from `args` wherever they appear, returning the
    /// parsed options and the arguments that remain for the command itself.
    pub fn extract(args: &[String]) -> Result<(Self, Vec<String>), String> {
        let mut discovery = Self::default();
        let mut rest = Vec::with_capacity(args.len());
        let mut index = 0;

        while index < args.len() {
            let arg = args[index].as_str();
            match arg {
                "--modules" => {
                    index += 1;
                    let dir = args
                        .get(index)
                        .ok_or_else(|| "--modules needs a directory".to_owned())?;
                    discovery.paths.push(PathBuf::from(dir));
                }
                _ if arg.starts_with("--modules=") => {
                    let dir = &arg["--modules=".len()..];
                    if dir.is_empty() {
                        return Err("--modules needs a directory".to_owned());
                    }
                    discovery.paths.push(PathBuf::from(dir));
                }
                _ => rest.push(arg.to_owned()),
            }
            index += 1;
        }

        Ok((discovery, rest))
    }

    /// Load every module these options select. Keeps the child processes alive
    /// for as long as the returned list is held.
    pub fn load(&self) -> Vec<HostedModule> {
        if self.paths.is_empty() {
            load()
        } else {
            load_in(&self.paths)
        }
    }
}

/// The merged help text for the single binary: UI by default, CLI otherwise.
pub fn usage() -> String {
    format!(
        "\
charlotte {version}

USAGE:
  charlotte [--modules <dir>]...                 start the UI (default)
  charlotte ui                                    same as no arguments
  charlotte --list-modules
  charlotte --dump [--json]
  charlotte --dump-vm                            print the UI view model
  charlotte --set <module-id>/<device-id> <key>=<value>
  charlotte --probe [--path /dev/hidrawN] [--json] [--feature 0x1004]
  charlotte --help

Discovery: system, user data, ./modules, then CHARLOTTE_MODULE_PATH (highest).
  --modules <dir>  discover modules in <dir> (repeatable, replaces the defaults)

EXIT CODES:
  0  ok
  1  usage
  2  module or protocol failure",
        version = env!("CARGO_PKG_VERSION")
    )
}

/// Run the CLI with arguments that exclude the program name. Returns the exit
/// code instead of terminating the process so the UI shell can reuse it.
pub fn run(args: impl IntoIterator<Item = String>) -> i32 {
    let args: Vec<String> = args.into_iter().collect();
    let (discovery, rest) = match Discovery::extract(&args) {
        Ok(parts) => parts,
        Err(message) => return usage_error(&message),
    };

    match rest.first().map(String::as_str) {
        None | Some("--help") | Some("-h") => {
            println!("{}", usage());
            EXIT_OK
        }
        Some("--list-modules") => {
            if rest.len() != 1 {
                return usage_error("--list-modules takes no arguments");
            }
            list_modules(&discovery)
        }
        Some("--dump") => {
            let tail = &rest[1..];
            if !tail.iter().all(|arg| arg == "--json") {
                return usage_error("--dump only accepts --json");
            }
            dump(&discovery, tail.iter().any(|arg| arg == "--json"))
        }
        Some("--set") => {
            if rest.len() != 3 {
                return usage_error("--set needs <module-id>/<device-id> <key>=<value>");
            }
            set(&discovery, &rest[1], &rest[2])
        }
        Some("--probe") => probe::run(&rest[1..]),
        Some(other) => usage_error(&format!("unknown option {other}")),
    }
}

fn usage_error(message: &str) -> i32 {
    eprintln!("charlotte: {message}");
    eprintln!("try `charlotte --help`");
    EXIT_USAGE
}

fn list_modules(discovery: &Discovery) -> i32 {
    let hosted = discovery.load();
    if hosted.is_empty() {
        println!(
            "no modules found (searched system, user data, ./modules and CHARLOTTE_MODULE_PATH)"
        );
        return EXIT_OK;
    }

    for module in &hosted {
        println!(
            "{:<12} {:<26} {:<8} abi {:<2} {:<24} {}",
            module.id(),
            module.name(),
            module.module.manifest.version,
            module.module.manifest.abi,
            module.state_label(),
            module.module.dir.display()
        );
    }
    if hosted
        .iter()
        .any(|module| matches!(module.state, LoadState::Failed(_)))
    {
        return EXIT_FAILURE;
    }
    EXIT_OK
}

fn dump(discovery: &Discovery, as_json: bool) -> i32 {
    let mut hosted = discovery.load();
    let mut failures = false;
    let mut rendered: Vec<serde_json::Value> = Vec::new();

    for module in &mut hosted {
        let id = module.id().to_owned();
        let name = module.name().to_owned();
        let version = module.module.manifest.version.clone();
        let path = module.module.dir.display().to_string();
        let state = module.state_label();
        if matches!(module.state, LoadState::Failed(_)) {
            failures = true;
        }

        let process = match module.process.as_mut() {
            Some(process) => process,
            None => {
                if as_json {
                    rendered.push(json!({
                        "module": id,
                        "name": name,
                        "version": version,
                        "path": path,
                        "state": state,
                    }));
                } else {
                    println!("{id} {version}  {state}  {path}");
                }
                continue;
            }
        };

        let devices = match process.enumerate() {
            Ok(devices) => devices,
            Err(error) => {
                failures = true;
                if as_json {
                    rendered.push(json!({
                        "module": id,
                        "name": name,
                        "version": version,
                        "path": path,
                        "state": state,
                        "error": error.to_string(),
                    }));
                } else {
                    println!("{id} {version}  error: {error}  {path}");
                }
                continue;
            }
        };

        if as_json {
            let mut device_rows = Vec::new();
            for device in devices {
                let snapshot = match process.read(&device.id) {
                    Ok(snapshot) => Some(snapshot),
                    Err(error) => {
                        failures = true;
                        eprintln!("{id}/{}: {error}", device.id);
                        None
                    }
                };
                device_rows.push(json!({"device": device, "snapshot": snapshot}));
            }
            rendered.push(json!({
                "module": id,
                "name": name,
                "version": version,
                "path": path,
                "state": state,
                "devices": device_rows,
            }));
        } else {
            println!("{id} {version}  {path}");
            for device in devices {
                let snapshot = match process.read(&device.id) {
                    Ok(snapshot) => Some(snapshot),
                    Err(error) => {
                        failures = true;
                        eprintln!("{id}/{}: {error}", device.id);
                        None
                    }
                };
                print_device(&device, snapshot.as_ref());
            }
            println!();
        }
    }

    if as_json {
        match serde_json::to_string_pretty(&rendered) {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("cannot encode dump: {error}");
                return EXIT_FAILURE;
            }
        }
    }

    if failures { EXIT_FAILURE } else { EXIT_OK }
}

fn print_device(device: &DeviceInfo, snapshot: Option<&Snapshot>) {
    println!(
        "  {}  {}  pid 0x{:04x}  {}  unit {}",
        device.model,
        device.vendor,
        device.pid,
        device.transport,
        device.unit_id.as_deref().unwrap_or("-")
    );

    let listed: HashSet<&str> = device
        .panels
        .iter()
        .flat_map(|panel| panel.settings.iter().map(String::as_str))
        .collect();

    let mut panels: Vec<&Panel> = device.panels.iter().collect();
    panels.sort_by_key(|panel| panel.order);
    for panel in panels {
        println!("    [{}]", panel.label);
        print_settings(&panel.settings, device, snapshot);
    }

    let unlisted: Vec<String> = device
        .settings
        .keys()
        .filter(|key| !listed.contains(key.as_str()))
        .cloned()
        .collect();
    if !unlisted.is_empty() {
        println!("    [other]");
        print_settings(&unlisted, device, snapshot);
    }

    if let Some(snapshot) = snapshot {
        for sensor in &snapshot.sensors {
            println!(
                "    sensor {:<18} = {}{}",
                sensor.id,
                value_text(&sensor.value),
                sensor
                    .unit
                    .as_ref()
                    .map(|unit| format!(" {unit}"))
                    .unwrap_or_default()
            );
        }
    }
}

fn print_settings(keys: &[String], device: &DeviceInfo, snapshot: Option<&Snapshot>) {
    for key in keys {
        let Some(caps) = device.settings.get(key) else {
            println!("      {key:<20} (unknown setting)");
            continue;
        };
        let current = snapshot
            .and_then(|snapshot| snapshot.state.get(key))
            .map(value_text)
            .unwrap_or_else(|| "-".to_owned());
        println!(
            "      {:<20} {:<8} {:<18} {:<32} = {}",
            key,
            caps.kind.as_str(),
            caps.label,
            caps_detail(caps),
            current
        );
    }
}

fn caps_detail(caps: &SettingCaps) -> String {
    let mut parts = Vec::new();

    if let (Some(min), Some(max)) = (caps.min, caps.max) {
        let mut range = format!("[{min}..{max}");
        if let Some(step) = caps.step {
            range.push_str(&format!(" step {step}"));
        }
        if let Some(unit) = &caps.unit {
            range.push(' ');
            range.push_str(unit);
        }
        range.push(']');
        parts.push(range);
    } else if let Some(unit) = &caps.unit {
        parts.push(unit.clone());
    }

    if !caps.options.is_empty() {
        let options: Vec<String> = caps
            .options
            .iter()
            .map(|option| {
                if option.label.is_empty() {
                    value_text(&option.value)
                } else {
                    option.label.clone()
                }
            })
            .collect();
        parts.push(format!("({})", options.join(" / ")));
    }

    if let Some(layout) = &caps.layout {
        parts.push(format!("{}x{}", layout.rows, layout.cols));
    }

    if !caps.zones.is_empty() {
        parts.push(format!(
            "zones: {}",
            caps.zones
                .iter()
                .map(|zone| zone.label.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    if !caps.buttons.is_empty() {
        parts.push(format!(
            "buttons: {}",
            caps.buttons
                .iter()
                .map(|button| button.label.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    if let Some(action) = &caps.action {
        parts.push(format!("action {action}"));
    }

    parts.join(" ")
}

fn value_text(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "?".to_owned())
}

fn set(discovery: &Discovery, target: &str, assignment: &str) -> i32 {
    let Some((module_id, device_id)) = target.split_once('/') else {
        return usage_error("target must be <module-id>/<device-id>");
    };
    let Some((key, raw)) = assignment.split_once('=') else {
        return usage_error("change must be <key>=<value>");
    };
    if module_id.is_empty() || device_id.is_empty() || key.is_empty() {
        return usage_error("module id, device id and key must not be empty");
    }

    let value: Value = serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_owned()));

    let mut hosted = discovery.load();
    let Some(module) = hosted.iter_mut().find(|module| module.id() == module_id) else {
        eprintln!(
            "no module {module_id:?} (searched system, user data, ./modules and CHARLOTTE_MODULE_PATH)"
        );
        return EXIT_FAILURE;
    };

    let state = module.state_label();
    let Some(process) = module.process.as_mut() else {
        eprintln!("module {module_id:?} is not loaded: {state}");
        return EXIT_FAILURE;
    };

    if let Err(error) = process.open(device_id) {
        eprintln!("{module_id}/{device_id}: {error}");
        return EXIT_FAILURE;
    }

    let change = Change {
        key: key.to_owned(),
        value,
    };
    match process.apply(device_id, change) {
        Ok(applied) => match serde_json::to_string_pretty(&applied) {
            Ok(text) => {
                println!("{text}");
                EXIT_OK
            }
            Err(error) => {
                eprintln!("cannot encode result: {error}");
                EXIT_FAILURE
            }
        },
        Err(error) => {
            eprintln!("{module_id}/{device_id}: {error}");
            EXIT_FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_args(items: &[&str]) -> i32 {
        run(items.iter().map(|item| (*item).to_owned()))
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn help_is_ok() {
        assert_eq!(run_args(&["--help"]), EXIT_OK);
        assert_eq!(run_args(&["-h"]), EXIT_OK);
    }

    #[test]
    fn no_arguments_prints_help() {
        assert_eq!(run_args(&[]), EXIT_OK);
    }

    #[test]
    fn unknown_option_is_a_usage_error() {
        assert_eq!(run_args(&["--bogus"]), EXIT_USAGE);
    }

    #[test]
    fn commands_validate_their_arguments() {
        assert_eq!(run_args(&["--list-modules", "extra"]), EXIT_USAGE);
        assert_eq!(run_args(&["--dump", "--text"]), EXIT_USAGE);
        assert_eq!(run_args(&["--set", "only-one"]), EXIT_USAGE);
    }

    #[test]
    fn discovery_flags_are_extracted_anywhere() {
        let (discovery, rest) = Discovery::extract(&strings(&[
            "--dump",
            "--modules",
            "a",
            "--modules=b",
            "--json",
        ]))
        .unwrap();
        assert_eq!(
            discovery.paths,
            vec![PathBuf::from("a"), PathBuf::from("b")]
        );
        assert_eq!(rest, strings(&["--dump", "--json"]));
    }

    #[test]
    fn modules_flag_needs_a_directory() {
        assert!(Discovery::extract(&strings(&["--modules"])).is_err());
        assert!(Discovery::extract(&strings(&["--modules="])).is_err());
    }

    #[test]
    fn explicit_empty_directory_discovers_nothing() {
        let dir = std::env::temp_dir().join(format!(
            "charlotte-core-empty-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let discovery = Discovery {
            paths: vec![dir.clone()],
        };
        assert!(discovery.load().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
