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
mod worker;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use charlotte_core::Discovery;
use slint::ComponentHandle;

use crate::model::BlockVm;
use crate::state::{State, View};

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
    if let Some(warning) = state.access_warning() {
        println!("access: {warning}");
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
        BlockVm::Readout { label, value } => format!("{label} = {value}"),
        BlockVm::Buttons { buttons, .. } => format!(
            "buttons = {}",
            buttons
                .iter()
                .map(|button| format!("{} {}", button.label, button.action))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// UI-side handle to the worker. Holds the latest render snapshot so
/// callbacks can look up a device without touching module processes.
struct Bridge {
    commands: std::sync::mpsc::Sender<worker::Command>,
    view: RefCell<View>,
    pending: Cell<usize>,
    /// Worker channel already reported dead; report once only.
    dead: Cell<bool>,
    /// Module id and device id of the open device page, if any.
    open: RefCell<Option<(String, String)>>,
}

impl Bridge {
    /// Resolve (device, setting) indices to device identity + setting key
    /// against the current view, at click time.
    fn identity(&self, device: i32, setting: i32) -> Option<(String, String, String)> {
        let view = self.view.borrow();
        let vm = view.bundle.device(device as usize)?;
        let setting = vm.settings.get(setting as usize)?;
        Some((vm.module.clone(), vm.id.clone(), setting.key.clone()))
    }

    fn send(&self, ui: &AppWindow, command: worker::Command) {
        match self.commands.send(command) {
            Ok(()) => {
                self.pending.set(self.pending.get() + 1);
                ui.set_busy(true);
            }
            Err(_) => {
                eprintln!("charlotte: worker stopped; command not sent");
                self.dead.set(true);
                self.pending.set(0);
                ui.set_busy(false);
                ui.set_loading(false);
                ui.set_settings_status("Worker stopped; changes were not applied.".into());
                ui.set_settings_status_error(true);
            }
        }
    }
}

/// Merge one worker update into the window. Runs on the UI thread.
fn apply_update(ui: &AppWindow, bridge: &Bridge, update: worker::Update) {
    let view = update.view;
    // Skip re-pushing identical models: resetting them drops in-progress
    // typing/dragging. Bundle plus the non-bundle fields apply_bundle
    // renders (blocked/scan, path errors/search paths) must all match.
    let unchanged = {
        let current = bridge.view.borrow();
        current.bundle == view.bundle
            && current.blocked == view.blocked
            && current.scan_error == view.scan_error
            && current.path_errors == view.path_errors
            && current.search_paths == view.search_paths
    };
    {
        let mut current = bridge.view.borrow_mut();
        *current = view.clone();
    }
    ui.set_loading(false);
    if !unchanged {
        ui::apply_bundle(ui, &view);
    }
    ui::apply_settings(ui, &view);
    ui::apply_about(ui, &view);
    if let Some(error) = &view.config_error {
        ui.set_settings_status(format!("Config: {error}").into());
        ui.set_settings_status_error(true);
    }

    if ui.get_view() == model::VIEW_DEVICE {
        let open = bridge.open.borrow().clone();
        let index = open.and_then(|(module, id)| {
            view.bundle
                .devices
                .iter()
                .position(|device| device.module == module && device.id == id)
        });
        match index {
            Some(index) => {
                ui.set_device_index(index as i32);
                let device = view.bundle.device(index).cloned();
                let read_error = view
                    .read_errors
                    .get(index)
                    .and_then(|error| error.as_deref());
                let for_device =
                    device.as_ref().is_some_and(|device| {
                        update.notice.device.as_ref().is_some_and(|(module, id)| {
                            device.module == *module && device.id == *id
                        })
                    });
                let note = for_device
                    .then_some(update.notice.note.as_deref())
                    .flatten();
                let error = for_device
                    .then_some(update.notice.error.as_deref())
                    .flatten()
                    .or(read_error);
                ui::apply_device(ui, device.as_ref(), error, note);
            }
            None => {
                ui::apply_device(ui, None, None, None);
                ui.set_view(model::VIEW_DEVICES);
                ui.set_device_index(-1);
                bridge.open.borrow_mut().take();
            }
        }
    }

    if let Some((message, is_error)) = update.notice.settings {
        ui.set_settings_status(message.into());
        ui.set_settings_status_error(is_error);
    }
}

fn run_ui(discovery: &Discovery) -> Result<(), slint::PlatformError> {
    let app = AppWindow::new()?;
    let (commands, updates) = worker::spawn(discovery.clone());
    let bridge = Rc::new(Bridge {
        commands,
        view: RefCell::new(View::default()),
        pending: Cell::new(0),
        dead: Cell::new(false),
        open: RefCell::new(None),
    });

    editor::install(&app, &bridge);
    app.set_view(model::VIEW_DEVICES);
    app.set_device_index(-1);
    app.set_loading(true);
    app.set_busy(false);
    {
        let initial = bridge.view.borrow();
        ui::install(&app, &initial);
    }

    {
        let weak = app.as_weak();
        let bridge = Rc::clone(&bridge);
        app.on_nav(move |index| {
            if let Some(ui) = weak.upgrade() {
                ui.set_view(index);
                ui.set_device_index(-1);
                bridge.open.borrow_mut().take();
            }
        });
    }

    {
        let weak = app.as_weak();
        let bridge = Rc::clone(&bridge);
        app.on_open_device(move |index| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let (device, error) = {
                let view = bridge.view.borrow();
                let Some(device) = view.bundle.device(index as usize).cloned() else {
                    return;
                };
                let error = view.read_errors.get(index as usize).cloned().flatten();
                (device, error)
            };
            ui::apply_device(&ui, Some(&device), error.as_deref(), None);
            ui.set_view(model::VIEW_DEVICE);
            *bridge.open.borrow_mut() = Some((device.module.clone(), device.id.clone()));
        });
    }

    {
        let weak = app.as_weak();
        let bridge = Rc::clone(&bridge);
        app.on_back(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_view(model::VIEW_DEVICES);
                ui.set_device_index(-1);
            }
            bridge.open.borrow_mut().take();
        });
    }

    {
        let weak = app.as_weak();
        let bridge = Rc::clone(&bridge);
        app.on_apply_setting(move |device, setting, raw| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let Some((module, device_id, setting_key)) = bridge.identity(device, setting) else {
                return;
            };
            bridge.send(
                &ui,
                worker::Command::Apply {
                    module,
                    device_id,
                    setting_key,
                    raw: raw.to_string(),
                },
            );
        });
    }

    {
        let weak = app.as_weak();
        let bridge = Rc::clone(&bridge);
        app.on_apply_zone(move |device, setting, zone, mode, hex| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let Some((module, device_id, setting_key)) = bridge.identity(device, setting) else {
                return;
            };
            bridge.send(
                &ui,
                worker::Command::Zone {
                    module,
                    device_id,
                    setting_key,
                    zone: zone.to_string(),
                    mode,
                    hex: hex.to_string(),
                },
            );
        });
    }

    {
        let weak = app.as_weak();
        let bridge = Rc::clone(&bridge);
        app.on_apply_button(move |device, setting, id, action| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let Some((module, device_id, setting_key)) = bridge.identity(device, setting) else {
                return;
            };
            bridge.send(
                &ui,
                worker::Command::Button {
                    module,
                    device_id,
                    setting_key,
                    id: id.to_string(),
                    action: action.to_string(),
                },
            );
        });
    }

    {
        let weak = app.as_weak();
        let bridge = Rc::clone(&bridge);
        app.on_grant_access(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            bridge.send(&ui, worker::Command::GrantAccess);
        });
    }

    {
        let weak = app.as_weak();
        let bridge = Rc::clone(&bridge);
        app.on_refresh(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            bridge.send(&ui, worker::Command::Refresh);
        });
    }

    {
        let weak = app.as_weak();
        let bridge = Rc::clone(&bridge);
        app.on_export_settings(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            bridge.send(&ui, worker::Command::Export);
        });
    }

    {
        let weak = app.as_weak();
        let bridge = Rc::clone(&bridge);
        app.on_reset_settings(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            bridge.send(&ui, worker::Command::ResetConfig);
        });
    }

    // Drain worker updates on the UI thread. Slint has no declarative timer,
    // so a short repeating timer keeps the event loop responsive.
    let timer = slint::Timer::default();
    {
        let weak = app.as_weak();
        let bridge = Rc::clone(&bridge);
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(50),
            move || {
                loop {
                    let update = match updates.try_recv() {
                        Ok(update) => update,
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            if !bridge.dead.get() {
                                bridge.dead.set(true);
                                bridge.pending.set(0);
                                if let Some(ui) = weak.upgrade() {
                                    ui.set_busy(false);
                                    ui.set_loading(false);
                                    ui.set_settings_status(
                                        "Worker stopped; changes were not applied.".into(),
                                    );
                                    ui.set_settings_status_error(true);
                                }
                            }
                            break;
                        }
                    };
                    let Some(ui) = weak.upgrade() else {
                        return;
                    };
                    if !update.initial {
                        bridge.pending.set(bridge.pending.get().saturating_sub(1));
                        ui.set_busy(bridge.pending.get() > 0);
                    }
                    apply_update(&ui, &bridge, update);
                }
            },
        );
    }

    let result = app.run();
    timer.stop();
    result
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
