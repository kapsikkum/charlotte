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
  charlotte --repo-check <url> [--repo-pin <fingerprint>]  fetch + verify a module repo index
  charlotte --install-module <url> <module-id> [--repo-pin <fingerprint>]  install a module from a repo
  charlotte --permissions                           show HID access per device
  charlotte --install-udev [--dry-run]              install the Linux hidraw rule
  charlotte --help

Discovery: system, user data, ./modules, then CHARLOTTE_MODULE_PATH (highest).
  --modules <dir>  discover modules in <dir> (repeatable, replaces the defaults)

EXIT CODES:
  0  ok
  1  usage
  2  module or protocol failure
  3  a permission step is needed",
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
        Some("ui") => {
            if rest.len() != 1 {
                return usage_error(&format!("unexpected argument after `ui`: {}", rest[1]));
            }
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
        Some("--repo-check") => repo_check(&rest[1..]),
        Some("--install-module") => install_module_command(&rest[1..]),
        Some("--permissions") => {
            if rest.len() != 1 {
                return usage_error("--permissions takes no arguments");
            }
            permissions_report()
        }
        Some("--install-udev") => install_udev(&rest[1..]),
        Some(other) => usage_error(&format!("unknown option {other}")),
    }
}

/// Exit code for "the user must grant a permission".
pub const EXIT_NEEDS_ROOT: i32 = 3;

/// Linux udev rule installed by [`install_udev`].
pub const UDEV_RULE_PATH: &str = "/etc/udev/rules.d/60-charlotte.rules";

fn permissions_report() -> i32 {
    let nodes = match charlotte_platform::permissions::scan() {
        Ok(nodes) => nodes,
        Err(error) => {
            eprintln!("charlotte: cannot inspect hidraw permissions: {error}");
            return EXIT_FAILURE;
        }
    };
    if nodes.is_empty() {
        println!("no hidraw nodes found (are the devices plugged in?)");
        return EXIT_OK;
    }
    let mut relevant = 0usize;
    let mut blocked = 0usize;
    for node in &nodes {
        if node.vendor != charlotte_platform::permissions::LOGITECH_VENDOR
            && node.vendor != charlotte_platform::permissions::RAZER_VENDOR
        {
            continue;
        }
        relevant += 1;
        if !node.accessible {
            blocked += 1;
        }
        println!(
            "{:<16} {:04x}:{:04x}  {:<40} {}",
            node.node,
            node.vendor,
            node.product,
            node.name,
            if node.accessible {
                "ok"
            } else {
                "permission denied"
            }
        );
    }
    if relevant == 0 {
        println!("no Logitech or Razer hidraw nodes found");
        return EXIT_OK;
    }
    if blocked == 0 {
        return EXIT_OK;
    }
    eprintln!(
        "\n{blocked} device(s) need access. Run `charlotte --install-udev` (asks once via polkit)\n\
         or install {} manually and re-plug the device.",
        UDEV_RULE_PATH
    );
    EXIT_NEEDS_ROOT
}

fn install_udev(args: &[String]) -> i32 {
    let dry_run = args.iter().any(|arg| arg == "--dry-run");
    let apply = args.iter().any(|arg| arg == "--apply");
    if args
        .iter()
        .any(|arg| arg != "--dry-run" && arg != "--apply")
    {
        return usage_error("--install-udev only accepts --dry-run");
    }
    let rule = charlotte_platform::permissions::udev_rule_snippet(&[
        charlotte_platform::permissions::LOGITECH_VENDOR,
        charlotte_platform::permissions::RAZER_VENDOR,
    ]);
    if dry_run {
        print!("{rule}");
        return EXIT_OK;
    }

    let root = std::process::Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim() == "0")
        .unwrap_or(false);

    if root || apply {
        if !root {
            eprintln!("charlotte: --apply must run as root");
            return EXIT_NEEDS_ROOT;
        }
        if let Err(error) = std::fs::write(UDEV_RULE_PATH, rule) {
            eprintln!("charlotte: cannot write {UDEV_RULE_PATH}: {error}");
            return EXIT_FAILURE;
        }
        for args in [
            ["control", "--reload-rules"].as_slice(),
            ["trigger", "--subsystem-match=hidraw"].as_slice(),
        ] {
            match std::process::Command::new("udevadm").args(args).status() {
                Ok(status) if status.success() => {}
                Ok(status) => {
                    eprintln!("charlotte: udevadm exited with {status}");
                    return EXIT_FAILURE;
                }
                Err(error) => {
                    eprintln!("charlotte: cannot run udevadm: {error}");
                    return EXIT_FAILURE;
                }
            }
        }
        println!("installed {UDEV_RULE_PATH}");
        println!("re-plug the device, then run `charlotte --permissions`");
        return EXIT_OK;
    }

    if command_exists("pkexec") {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                eprintln!("charlotte: cannot locate this executable: {error}");
                return EXIT_FAILURE;
            }
        };
        match std::process::Command::new("pkexec")
            .arg(exe)
            .arg("--install-udev")
            .arg("--apply")
            .status()
        {
            Ok(status) if status.success() => {
                println!("installed {UDEV_RULE_PATH}");
                return EXIT_OK;
            }
            Ok(status) => {
                eprintln!("charlotte: polkit helper exited with {status}");
                return EXIT_NEEDS_ROOT;
            }
            Err(error) => eprintln!("charlotte: cannot run pkexec: {error}"),
        }
    }

    eprintln!("charlotte: this needs root once. Run:");
    eprintln!("  sudo install -Dm644 /dev/stdin {UDEV_RULE_PATH} <<'EOF'");
    eprint!("{rule}");
    eprintln!("EOF");
    eprintln!("  sudo udevadm control --reload-rules");
    eprintln!("  sudo udevadm trigger --subsystem-match=hidraw");
    EXIT_NEEDS_ROOT
}

fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join(name))
                .any(|candidate| candidate.is_file())
        })
        .unwrap_or(false)
}

/// Arguments shared by `--repo-check` and `--install-module`.
struct RepoArgs {
    url: String,
    module_id: Option<String>,
    /// Normalised (lowercase hex, separators removed) fingerprint to pin.
    pin: Option<String>,
}

fn parse_repo_args(args: &[String], need_module: bool) -> Result<RepoArgs, String> {
    let flag = if need_module {
        "--install-module"
    } else {
        "--repo-check"
    };
    let mut positional: Vec<String> = Vec::new();
    let mut pin: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if arg == "--repo-pin" {
            index += 1;
            let value = args
                .get(index)
                .ok_or_else(|| format!("{flag} --repo-pin needs a fingerprint"))?;
            pin = Some(normalise_fingerprint(value));
        } else if let Some(value) = arg.strip_prefix("--repo-pin=") {
            pin = Some(normalise_fingerprint(value));
        } else if arg.starts_with("--") {
            return Err(format!("{flag} does not accept {arg}"));
        } else {
            positional.push(arg.to_owned());
        }
        index += 1;
    }
    if pin.as_deref() == Some("") {
        return Err(format!("{flag} --repo-pin needs a fingerprint"));
    }
    let expected = if need_module { 2 } else { 1 };
    if positional.len() != expected {
        return Err(if need_module {
            format!("{flag} needs <url> <module-id> [--repo-pin <fingerprint>]")
        } else {
            format!("{flag} needs <url> [--repo-pin <fingerprint>]")
        });
    }
    let mut positional = positional.into_iter();
    let url = positional.next().unwrap_or_default();
    let module_id = positional.next();
    Ok(RepoArgs {
        url,
        module_id,
        pin,
    })
}

fn normalise_fingerprint(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// Loaded pin store + repo cache rooted at the standard user directories.
struct RepoSession {
    client: charlotte_repo::RepoClient<charlotte_repo::UreqTransport>,
    pins: charlotte_repo::PinStore,
    pins_path: PathBuf,
    cache: charlotte_repo::RepoCacheStore,
    modules_dir: PathBuf,
}

fn repo_session() -> Result<RepoSession, i32> {
    let paths = match charlotte_platform::paths::Paths::resolve() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("charlotte: cannot resolve data directories: {error}");
            return Err(EXIT_FAILURE);
        }
    };
    let pins_path = paths.config_dir.join("pins.json");
    let pins = match charlotte_repo::PinStore::load(&pins_path) {
        Ok(pins) => pins,
        Err(error) => {
            eprintln!(
                "charlotte: cannot load pins from {}: {error}",
                pins_path.display()
            );
            return Err(EXIT_FAILURE);
        }
    };
    Ok(RepoSession {
        client: charlotte_repo::RepoClient::new(charlotte_repo::UreqTransport::new()),
        pins,
        pins_path,
        cache: charlotte_repo::RepoCacheStore::new(paths.modules_dir.clone()),
        modules_dir: paths.modules_dir,
    })
}

fn repo_session_or_report(url: &str) -> Result<RepoSession, i32> {
    // Reject non-https URLs before touching the pin store or the network.
    if let Err(error) = charlotte_repo::https_host(url) {
        eprintln!("charlotte: {url}: {error}");
        return Err(EXIT_FAILURE);
    }
    repo_session()
}

/// Run a repo operation, handling the fingerprint-confirmation flow: when
/// the repo is unpinned (or its keys changed) and `--repo-pin` matches a
/// signing-key fingerprint, pin the candidate keys, persist them, and retry
/// once. Otherwise print the fingerprints and fail without trusting anything.
fn repo_with_pin_retry<T>(
    session: &mut RepoSession,
    pin: Option<&str>,
    mut op: impl FnMut(
        &charlotte_repo::RepoClient<charlotte_repo::UreqTransport>,
        &charlotte_repo::PinStore,
        &charlotte_repo::RepoCacheStore,
    ) -> Result<T, charlotte_repo::ClientError>,
) -> Result<T, i32> {
    match op(&session.client, &session.pins, &session.cache) {
        Ok(value) => Ok(value),
        Err(
            error @ (charlotte_repo::ClientError::ConfirmationRequired { .. }
            | charlotte_repo::ClientError::KeyChanged { .. }),
        ) => {
            let (repo_id, candidates, signing_fingerprints) = match &error {
                charlotte_repo::ClientError::ConfirmationRequired {
                    repo_id,
                    candidates,
                    signing_fingerprints,
                }
                | charlotte_repo::ClientError::KeyChanged {
                    repo_id,
                    candidates,
                    signing_fingerprints,
                } => (
                    repo_id.clone(),
                    candidates.clone(),
                    signing_fingerprints.clone(),
                ),
                _ => unreachable!(),
            };
            let confirmed =
                pin.filter(|wanted| signing_fingerprints.iter().any(|known| known == wanted));
            if confirmed.is_none() {
                eprintln!(
                    "charlotte: repo {repo_id} is not trusted yet. Confirm a signing-key \
                     fingerprint out of band, then re-run with --repo-pin <fingerprint>:"
                );
                for fingerprint in &signing_fingerprints {
                    eprintln!("  {fingerprint}");
                }
                return Err(EXIT_FAILURE);
            }
            session.pins.pin(repo_id, candidates);
            if let Err(error) = session.pins.save(&session.pins_path) {
                eprintln!(
                    "charlotte: cannot save pins to {}: {error}",
                    session.pins_path.display()
                );
                return Err(EXIT_FAILURE);
            }
            match op(&session.client, &session.pins, &session.cache) {
                Ok(value) => Ok(value),
                Err(error) => {
                    eprintln!("charlotte: {error}");
                    Err(EXIT_FAILURE)
                }
            }
        }
        Err(error) => {
            eprintln!("charlotte: {error}");
            Err(EXIT_FAILURE)
        }
    }
}

fn repo_check(args: &[String]) -> i32 {
    let parsed = match parse_repo_args(args, false) {
        Ok(parsed) => parsed,
        Err(message) => return usage_error(&message),
    };
    let mut session = match repo_session_or_report(&parsed.url) {
        Ok(session) => session,
        Err(code) => return code,
    };
    let url = parsed.url.clone();
    let outcome = match repo_with_pin_retry(
        &mut session,
        parsed.pin.as_deref(),
        |client, pins, cache| client.fetch_index(&url, pins, cache, now_unix()),
    ) {
        Ok(outcome) => outcome,
        Err(code) => return code,
    };
    if outcome.updated {
        println!(
            "repo {} sequence {}",
            outcome.index.repo.id, outcome.index.sequence
        );
    } else {
        println!(
            "repo {} sequence {} (not modified; cached index reused)",
            outcome.index.repo.id, outcome.index.sequence
        );
    }
    for module in &outcome.index.modules {
        println!("  {} {}", module.id, module.version);
    }
    EXIT_OK
}

fn install_module_command(args: &[String]) -> i32 {
    let parsed = match parse_repo_args(args, true) {
        Ok(parsed) => parsed,
        Err(message) => return usage_error(&message),
    };
    let mut session = match repo_session_or_report(&parsed.url) {
        Ok(session) => session,
        Err(code) => return code,
    };
    let url = parsed.url.clone();
    let module_id = parsed.module_id.clone().unwrap_or_default();
    let dest_root = session.modules_dir.clone();
    let installed = match repo_with_pin_retry(
        &mut session,
        parsed.pin.as_deref(),
        |client, pins, cache| {
            client.fetch_and_install(&url, &module_id, pins, cache, &dest_root, now_unix())
        },
    ) {
        Ok(installed) => installed,
        Err(code) => return code,
    };
    println!(
        "installed {} {} -> {}",
        installed.id,
        installed.version,
        installed.path.display()
    );
    EXIT_OK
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
        .any(|module| matches!(module.state, LoadState::Failed(_) | LoadState::Invalid(_)))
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
        if matches!(module.state, LoadState::Failed(_) | LoadState::Invalid(_)) {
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
                let snapshot = match process.open(&device.id) {
                    Err(error) => {
                        failures = true;
                        eprintln!("{id}/{}: {error}", device.id);
                        None
                    }
                    Ok(()) => match process.read(&device.id) {
                        Ok(snapshot) => Some(snapshot),
                        Err(error) => {
                            failures = true;
                            eprintln!("{id}/{}: {error}", device.id);
                            None
                        }
                    },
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
                let snapshot = match process.open(&device.id) {
                    Err(error) => {
                        failures = true;
                        eprintln!("{id}/{}: {error}", device.id);
                        None
                    }
                    Ok(()) => match process.read(&device.id) {
                        Ok(snapshot) => Some(snapshot),
                        Err(error) => {
                            failures = true;
                            eprintln!("{id}/{}: {error}", device.id);
                            None
                        }
                    },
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
    if module_id.is_empty() || device_id.is_empty() || key.is_empty() || raw.is_empty() {
        return usage_error("module id, device id, key and value must not be empty");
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
    fn repo_commands_validate_arguments_without_network() {
        assert_eq!(run_args(&["--repo-check"]), EXIT_USAGE);
        assert_eq!(
            run_args(&["--repo-check", "https://example.com", "extra"]),
            EXIT_USAGE
        );
        assert_eq!(
            run_args(&["--repo-check", "https://example.com", "--bogus"]),
            EXIT_USAGE
        );
        assert_eq!(
            run_args(&["--install-module", "https://example.com"]),
            EXIT_USAGE
        );
        // Non-https URLs are refused before any pin-store or network access.
        assert_eq!(
            run_args(&["--repo-check", "http://example.com"]),
            EXIT_FAILURE
        );
        assert_eq!(
            run_args(&["--install-module", "file:///tmp/repo", "demo"]),
            EXIT_FAILURE
        );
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
        let dir = std::env::temp_dir().join(format!("charlotte-core-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let discovery = Discovery {
            paths: vec![dir.clone()],
        };
        assert!(discovery.load().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
