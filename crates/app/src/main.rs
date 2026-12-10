//! Charlotte UI shell: the single `charlotte` executable.
//!
//! No arguments (or `ui`) starts the Slint window. CLI flags are forwarded to
//! `charlotte_core::run`, so the command surface is owned by the library and not
//! duplicated here. This shell owns discovery, the module processes, applying
//! settings, configuration persistence, and rendering.

slint::include_modules!();

mod conflict;
mod editor;
mod export;
mod macros;
mod model;
mod state;
mod ui;

use std::cell::RefCell;
use std::rc::Rc;

use charlotte_core::Discovery;
use slint::ComponentHandle;

use crate::model::BlockVm;
use crate::state::State;

/// What the merged command line asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    /// Start the window with these discovery options.
    Ui(Discovery),
    /// Print the view model and exit (headless smoke test).
    DumpVm(Discovery),
    /// Delegate these raw arguments to the core CLI.
    Cli(Vec<String>),
    /// Print the merged help surface.
    Help,
}

/// Classify arguments that exclude the program name. Discovery flags are parsed
/// by the core library and apply to both the UI and the CLI.
fn parse_args(args: &[String]) -> Result<Command, String> {
    let (discovery, rest) = Discovery::extract(args)?;

    match rest.first().map(String::as_str) {
        None => Ok(Command::Ui(discovery)),
        Some("ui") => {
            if rest.len() > 1 {
                return Err(format!("unexpected argument after `ui`: {}", rest[1]));
            }
            Ok(Command::Ui(discovery))
        }
        Some("-h" | "--help") => Ok(Command::Help),
        Some("--dump-vm") => {
            if rest.len() > 1 {
                return Err(format!(
                    "unexpected argument after `--dump-vm`: {}",
                    rest[1]
                ));
            }
            Ok(Command::DumpVm(discovery))
        }
        Some(
            "--dump" | "--list-modules" | "--set" | "--probe" | "--permissions" | "--install-udev",
        ) => Ok(Command::Cli(args.to_vec())),
        Some(other) => Err(format!("unknown command {other}")),
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match parse_args(&args) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("charlotte: {error}\n\n{}", charlotte_core::usage());
            std::process::exit(1);
        }
    };

    match command {
        Command::Help => {
            println!("{}", charlotte_core::usage());
            Ok(())
        }
        Command::Cli(args) => std::process::exit(charlotte_core::run(args)),
        Command::DumpVm(discovery) => {
            dump_vm(&discovery);
            Ok(())
        }
        Command::Ui(discovery) => run_ui(&discovery),
    }
}

fn dump_vm(discovery: &Discovery) {
    let state = State::load(discovery);
    println!("{}", state.bundle.status);
    for module in &state.bundle.modules {
        println!(
            "module {} {} abi {} {} {} {}",
            module.id, module.version, module.abi, module.devices, module.status, module.path
        );
    }
    for device in &state.bundle.devices {
        let battery = device
            .battery
            .map_or_else(|| "—".to_owned(), |percent| format!("{percent}%"));
        let firmware = if device.firmware.is_empty() {
            "—".to_owned()
        } else {
            device.firmware.clone()
        };
        println!(
            "device {} {} {} pid 0x{:04X} {} fw {} battery {} conflict {}",
            device.index,
            device.vendor,
            device.name,
            device.pid,
            device.connection,
            firmware,
            battery,
            device.conflict.as_deref().unwrap_or("—")
        );
        for panel in &device.panels {
            println!("  panel {}", panel.label);
            for block in &panel.blocks {
                println!("    {}", describe_block(device, block));
            }
        }
    }
    if state.bundle.is_empty() {
        println!("empty: {}", state.empty_hint());
    }
    if let Some(error) = &state.config_error {
        println!("config error: {error}");
    }
}

fn describe_block(device: &model::DeviceVm, block: &BlockVm) -> String {
    let key = |setting: usize| {
        device
            .settings
            .get(setting)
            .map_or_else(|| "?".to_owned(), |setting| setting.key.clone())
    };
    match block {
        BlockVm::Chips {
            label: _,
            options,
            selected,
            setting,
        } => format!(
            "{} enum [{}] = {}",
            key(*setting),
            options.join(" | "),
            options.get(*selected).map_or("?", String::as_str)
        ),
        BlockVm::Slider {
            value,
            display,
            setting,
            ..
        } => format!("{} slider = {display} ({value})", key(*setting)),
        BlockVm::Toggle { on, setting, .. } => {
            format!("{} toggle = {on}", key(*setting))
        }
        BlockVm::Matrix { rows, cols, .. } => {
            format!("{rows}x{cols} matrix")
        }
        BlockVm::Zones { zones, .. } => format!(
            "zones = {}",
            zones
                .iter()
                .map(|zone| format!("{} {}", zone.label, zone.effect))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        BlockVm::Color { value, setting, .. } => {
            format!("{} colour = {value}", key(*setting))
        }
        BlockVm::Action { label, setting } => {
            format!("{} action {label}", key(*setting))
        }
        BlockVm::Readout { label, value } => format!("{label} = {value}"),
        BlockVm::Text {
            label,
            value,
            key: entry,
            setting,
        } => format!("{} text {label} [{entry}] = {value}", key(*setting)),
        BlockVm::ActionPick {
            label,
            key: entry,
            current_label,
            choices,
            setting,
            ..
        } => format!(
            "{} action {label} [{entry}] = {current_label} ({} choices)",
            key(*setting),
            choices.len()
        ),
        BlockVm::MacroSlot {
            label,
            key: entry,
            summary,
            setting,
            ..
        } => format!("{} macro {label} [{entry}] = {summary}", key(*setting)),
    }
}

/// Payload for one zone edit: `{"<zone>":{"effect":…,"color":…}}`.
fn zone_value(zone_id: &str, mode: i32, hex: &str) -> String {
    let effect = match mode {
        0 => "off",
        1 => "fixed",
        2 => "breathing",
        _ => "cycle",
    };
    let mut params = serde_json::Map::new();
    params.insert("effect".to_owned(), serde_json::Value::from(effect));
    if matches!(effect, "fixed" | "breathing") {
        let color = if hex.is_empty() { "#ffffff" } else { hex };
        params.insert("color".to_owned(), serde_json::Value::from(color));
    }
    if effect == "breathing" {
        params.insert("period".to_owned(), serde_json::Value::from(2000));
    }
    let mut zones = serde_json::Map::new();
    zones.insert(zone_id.to_owned(), serde_json::Value::Object(params));
    serde_json::Value::Object(zones).to_string()
}

/// Apply one raw value, refresh the view and surface the result. Shared by the
/// generic setting callback and the zone editor.
fn commit_value(
    ui: &AppWindow,
    state: &Rc<RefCell<State>>,
    device_index: i32,
    setting_index: i32,
    value: &str,
) {
    let mut state = state.borrow_mut();
    let result = state.apply(device_index as usize, setting_index as usize, value);
    let device = state.bundle.device(device_index as usize).cloned();
    let read_error = state.record_error(device_index as usize);
    ui::apply_bundle(ui, &state);
    match result {
        Ok(note) => ui::apply_device(
            ui,
            device.as_ref(),
            read_error.as_deref(),
            Some(note.as_str()),
        ),
        Err(error) => ui::apply_device(ui, device.as_ref(), Some(error.as_str()), None),
    }
}

fn run_ui(discovery: &Discovery) -> Result<(), slint::PlatformError> {
    let state = Rc::new(RefCell::new(State::load(discovery)));
    let app = AppWindow::new()?;

    {
        let state = state.borrow();
        ui::install(&app, &state);
        if let Some(error) = &state.config_error {
            app.set_settings_status(format!("Config: {error}").into());
            app.set_settings_status_error(true);
        }
        ui::apply_device(
            &app,
            state.bundle.device(0),
            state.record_error(0).as_deref(),
            None,
        );
    }
    app.set_view(model::VIEW_DEVICES);
    app.set_device_index(-1);

    {
        let weak = app.as_weak();
        app.on_nav(move |index| {
            if let Some(ui) = weak.upgrade() {
                ui.set_view(index);
                ui.set_device_index(-1);
            }
        });
    }

    {
        let weak = app.as_weak();
        let state = Rc::clone(&state);
        app.on_open_device(move |index| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let state = state.borrow();
            let device = state.bundle.device(index as usize).cloned();
            let Some(device) = device else {
                return;
            };
            let error = state.record_error(index as usize);
            ui::apply_device(&ui, Some(&device), error.as_deref(), None);
            ui.set_device_index(index);
            ui.set_view(model::VIEW_DEVICE);
        });
    }

    {
        let weak = app.as_weak();
        app.on_back(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_view(model::VIEW_DEVICES);
                ui.set_device_index(-1);
            }
        });
    }

    {
        let weak = app.as_weak();
        let state = Rc::clone(&state);
        app.on_apply_setting(move |device_index, setting_index, value| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            commit_value(&ui, &state, device_index, setting_index, value.as_str());
        });
    }

    {
        let weak = app.as_weak();
        let state = Rc::clone(&state);
        app.on_apply_zone(move |device_index, setting_index, zone_id, mode, hex| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let effect = match mode {
                0 => "off",
                1 => "fixed",
                2 => "breathing",
                _ => "cycle",
            };
            let mut params = serde_json::Map::new();
            params.insert("effect".to_owned(), serde_json::Value::from(effect));
            if matches!(effect, "fixed" | "breathing") {
                let color = if hex.is_empty() {
                    "#ffffff"
                } else {
                    hex.as_str()
                };
                params.insert("color".to_owned(), serde_json::Value::from(color));
            }
            if effect == "breathing" {
                params.insert("period".to_owned(), serde_json::Value::from(2000));
            }
            let mut zones = serde_json::Map::new();
            zones.insert(zone_id.to_string(), serde_json::Value::Object(params));
            let value = serde_json::Value::Object(zones).to_string();
            commit_value(&ui, &state, device_index, setting_index, &value);
        });
    }

    {
        let weak = app.as_weak();
        let state = Rc::clone(&state);
        app.on_grant_access(|| {
            // polkit prompts once; the helper installs the udev rule as root.
            std::thread::spawn(|| {
                let _ = charlotte_core::run(["--install-udev".to_string()]);
            });
        });

        app.on_refresh(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let view = ui.get_view();
            let mut state = state.borrow_mut();
            state.reload();
            ui::apply_bundle(&ui, &state);
            if view == model::VIEW_DEVICE {
                let index = ui.get_device_index();
                let device = state.bundle.device(index as usize).cloned();
                match device {
                    Some(device) => {
                        let error = state.record_error(index as usize);
                        ui::apply_device(&ui, Some(&device), error.as_deref(), None);
                    }
                    None => {
                        ui::apply_device(&ui, None, None, None);
                        ui.set_view(model::VIEW_DEVICES);
                        ui.set_device_index(-1);
                    }
                }
            }
        });
    }

    // Live refresh: re-read the device on screen while nobody is editing it.
    let refresh_timer = slint::Timer::default();
    {
        let weak = app.as_weak();
        let state = Rc::clone(&state);
        refresh_timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(400),
            move || {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                let now = std::time::Instant::now();
                let busy = ui::user_busy(&ui);
                let visible = ui.get_view() == model::VIEW_DEVICE && ui.get_device_index() >= 0;
                let Ok(mut state) = state.try_borrow_mut() else {
                    return;
                };
                if state.poll_refresh(now, visible && !busy) == state::Refreshed::Changed {
                    let index = ui.get_device_index();
                    let device = state.bundle.device(index as usize).cloned();
                    let error = state.record_error(index as usize);
                    ui::apply_bundle(&ui, &state);
                    ui::refresh_device(&ui, device.as_ref(), error.as_deref());
                }
                if visible && !busy {
                    state.start_refresh(ui.get_device_index() as usize, now);
                }
            },
        );
    }

    {
        let weak = app.as_weak();
        let state = Rc::clone(&state);
        app.on_export_settings(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let state = state.borrow();
            match state.export() {
                Ok(path) => {
                    ui.set_settings_status(format!("Exported to {}", path.display()).into());
                    ui.set_settings_status_error(false);
                }
                Err(error) => {
                    ui.set_settings_status(format!("Export failed: {error}").into());
                    ui.set_settings_status_error(true);
                }
            }
        });
    }

    {
        let weak = app.as_weak();
        let state = Rc::clone(&state);
        app.on_set_app_toggle(move |name, value| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let mut state = state.borrow_mut();
            match state.set_app_toggle(name.as_str(), value) {
                Ok(()) => {
                    ui.set_settings_status(
                        format!("Saved to {}", state.config_path.display()).into(),
                    );
                    ui.set_settings_status_error(false);
                }
                Err(error) => {
                    ui.set_settings_status(format!("Save failed: {error}").into());
                    ui.set_settings_status_error(true);
                }
            }
            ui::apply_settings(&ui, &state);
        });
    }

    {
        let weak = app.as_weak();
        let state = Rc::clone(&state);
        app.on_reset_settings(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let mut state = state.borrow_mut();
            match state.reset_config() {
                Ok(()) => {
                    ui.set_settings_status(
                        format!(
                            "Reset to defaults and saved to {}",
                            state.config_path.display()
                        )
                        .into(),
                    );
                    ui.set_settings_status_error(false);
                }
                Err(error) => {
                    ui.set_settings_status(format!("Reset failed: {error}").into());
                    ui.set_settings_status_error(true);
                }
            }
            ui::apply_settings(&ui, &state);
        });
    }

    editor::install(&app, &state);

    app.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(items: &[&str]) -> Result<Command, String> {
        let args: Vec<String> = items.iter().map(|item| (*item).to_owned()).collect();
        parse_args(&args)
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn zone_editor_builds_module_effect_payloads() {
        assert_eq!(
            zone_value("primary", 0, ""),
            r#"{"primary":{"effect":"off"}}"#
        );
        assert_eq!(
            zone_value("primary", 1, "#4c8dff"),
            r##"{"primary":{"color":"#4c8dff","effect":"fixed"}}"##
        );
        assert_eq!(
            zone_value("primary", 1, ""),
            r##"{"primary":{"color":"#ffffff","effect":"fixed"}}"##
        );
        assert_eq!(
            zone_value("primary", 2, "#7fb069"),
            r##"{"primary":{"color":"#7fb069","effect":"breathing","period":2000}}"##
        );
        assert_eq!(
            zone_value("logo", 3, "#ffffff"),
            r#"{"logo":{"effect":"cycle"}}"#
        );
    }

    #[test]
    fn no_arguments_starts_the_ui() {
        assert_eq!(parse(&[]), Ok(Command::Ui(Discovery::default())));
    }

    #[test]
    fn ui_word_starts_the_ui() {
        assert_eq!(parse(&["ui"]), Ok(Command::Ui(Discovery::default())));
    }

    #[test]
    fn cli_commands_pass_through_unchanged() {
        assert_eq!(parse(&["--dump"]), Ok(Command::Cli(strings(&["--dump"]))));
        assert_eq!(
            parse(&["--dump", "--json"]),
            Ok(Command::Cli(strings(&["--dump", "--json"])))
        );
        assert_eq!(
            parse(&["--list-modules"]),
            Ok(Command::Cli(strings(&["--list-modules"])))
        );
        assert_eq!(
            parse(&["--set", "mock/1", "dpi=800"]),
            Ok(Command::Cli(strings(&["--set", "mock/1", "dpi=800"])))
        );
        assert_eq!(
            parse(&["--probe", "--json"]),
            Ok(Command::Cli(strings(&["--probe", "--json"])))
        );
    }

    #[test]
    fn modules_flag_configures_the_ui() {
        let command = parse(&["--modules", "a", "--modules=b"]).unwrap();
        let Command::Ui(discovery) = command else {
            panic!("expected the UI: {command:?}");
        };
        assert_eq!(
            discovery.paths,
            vec![std::path::PathBuf::from("a"), std::path::PathBuf::from("b")]
        );
    }

    #[test]
    fn dump_vm_is_headless_and_accepts_discovery_flags() {
        let command = parse(&["--dump-vm", "--modules", "modules"]).unwrap();
        let Command::DumpVm(discovery) = command else {
            panic!("expected dump-vm");
        };
        assert_eq!(discovery.paths, vec![std::path::PathBuf::from("modules")]);
        assert!(parse(&["--dump-vm", "extra"]).is_err());
    }

    #[test]
    fn discovery_flags_reach_the_cli_unchanged() {
        assert_eq!(
            parse(&["--modules", "a", "--dump"]),
            Ok(Command::Cli(strings(&["--modules", "a", "--dump"])))
        );
    }

    #[test]
    fn help_prints_the_merged_surface() {
        assert_eq!(parse(&["--help"]), Ok(Command::Help));
        assert_eq!(parse(&["-h"]), Ok(Command::Help));
    }

    #[test]
    fn unknown_command_is_a_usage_error() {
        assert!(parse(&["frobnicate"]).is_err());
        assert!(parse(&["--bogus"]).is_err());
        assert!(parse(&["ui", "--dump"]).is_err());
    }
}
