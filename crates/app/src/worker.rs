//! Worker thread for module I/O.
//!
//! Opening, applying and re-reading a device can block for as long as the
//! module's HID call takes. The window only ever talks to this thread through
//! channels, so the Slint event loop stays responsive and can render a busy
//! state while the work runs.

use std::sync::mpsc::{Receiver, Sender};

use charlotte_core::Discovery;

use crate::state::{State, View};

/// One action requested by the window.
pub enum Command {
    Apply {
        module: String,
        device_id: String,
        setting_key: String,
        raw: String,
    },
    Zone {
        module: String,
        device_id: String,
        setting_key: String,
        zone: String,
        mode: i32,
        hex: String,
    },
    Button {
        module: String,
        device_id: String,
        setting_key: String,
        id: String,
        action: String,
    },
    Refresh,
    GrantAccess,
    Export,
    ResetConfig,
    /// Persist one `[app]` toggle from the settings screen.
    SetAppToggle {
        name: String,
        value: bool,
    },
    /// The window is hidden in the tray (true) or visible (false). While
    /// hidden the worker reloads on the `poll_tray_ms` cadence so hotplug
    /// and access changes are picked up without a visible window.
    SetHidden {
        hidden: bool,
    },
}

/// How the window should react to one update.
#[derive(Default)]
pub struct Notice {
    /// Device identity (module id, device id) the note or error belongs to.
    pub device: Option<(String, String)>,
    pub note: Option<String>,
    pub error: Option<String>,
    /// Settings-screen message and whether it is an error.
    pub settings: Option<(String, bool)>,
}

/// A fresh render snapshot plus the outcome of the command that produced it.
pub struct Update {
    pub view: View,
    pub notice: Notice,
    /// True only for snapshots that answer no command (startup and the
    /// hidden tray-poll reloads), so the UI thread does not decrement its
    /// pending-command counter for them.
    pub initial: bool,
}

/// Start the worker and its initial load. The first update arrives once the
/// modules have answered, so the window can show a loading state until then.
pub fn spawn(discovery: Discovery) -> (Sender<Command>, Receiver<Update>) {
    let (commands_tx, commands_rx) = std::sync::mpsc::channel();
    let (updates_tx, updates_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut state = State::load(&discovery);
        if updates_tx
            .send(Update {
                view: state.view(),
                notice: Notice::default(),
                initial: true,
            })
            .is_err()
        {
            return;
        }
        // While the window is hidden in the tray, wake on the configured
        // poll cadence and reload; while visible, block until a command
        // arrives (no periodic polling — refresh stays user-driven).
        let mut hidden = false;
        loop {
            let command = if hidden {
                match commands_rx.recv_timeout(crate::tray::tray_poll_interval(
                    state.config.app.poll_tray_ms,
                )) {
                    Ok(command) => command,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        state.reload();
                        if updates_tx
                            .send(Update {
                                view: state.view(),
                                notice: Notice::default(),
                                initial: true,
                            })
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match commands_rx.recv() {
                    Ok(command) => command,
                    Err(_) => break,
                }
            };
            // Visibility changes need no render snapshot; answering one
            // would also disturb the UI thread's pending-command count.
            let visibility_only = matches!(command, Command::SetHidden { .. });
            let notice = handle(&mut state, command, &mut hidden);
            if visibility_only {
                continue;
            }
            if updates_tx
                .send(Update {
                    view: state.view(),
                    notice,
                    initial: false,
                })
                .is_err()
            {
                break;
            }
        }
    });
    (commands_tx, updates_rx)
}

fn handle(state: &mut State, command: Command, hidden: &mut bool) -> Notice {
    match command {
        Command::Apply {
            module,
            device_id,
            setting_key,
            raw,
        } => applied(
            (module.clone(), device_id.clone()),
            state.apply_by_identity(&module, &device_id, &setting_key, &raw),
        ),
        Command::Zone {
            module,
            device_id,
            setting_key,
            zone,
            mode,
            hex,
        } => {
            let effect = match mode {
                0 => "off",
                1 => "fixed",
                2 => "breathing",
                _ => "cycle",
            };
            let mut params = serde_json::Map::new();
            params.insert("effect".to_owned(), serde_json::Value::from(effect));
            if matches!(effect, "fixed" | "breathing") {
                let color = if hex.is_empty() { "#ffffff" } else { &hex };
                params.insert("color".to_owned(), serde_json::Value::from(color));
            }
            if effect == "breathing" {
                params.insert("period".to_owned(), serde_json::Value::from(2000));
            }
            let mut zones = serde_json::Map::new();
            zones.insert(zone, serde_json::Value::Object(params));
            let raw = serde_json::Value::Object(zones).to_string();
            applied(
                (module.clone(), device_id.clone()),
                state.apply_by_identity(&module, &device_id, &setting_key, &raw),
            )
        }
        Command::Button {
            module,
            device_id,
            setting_key,
            id,
            action,
        } => {
            let raw = serde_json::json!({ id.as_str(): action.as_str() }).to_string();
            applied(
                (module.clone(), device_id.clone()),
                state.apply_by_identity(&module, &device_id, &setting_key, &raw),
            )
        }
        Command::Refresh => {
            state.reload();
            Notice::default()
        }
        Command::GrantAccess => {
            let code = charlotte_core::run(["--install-udev".to_string()]);
            state.reload();
            let message = if code == 0 {
                "HID access updated; devices rescanned.".to_owned()
            } else {
                format!("HID access setup exited with code {code}.")
            };
            Notice {
                settings: Some((message, code != 0)),
                ..Notice::default()
            }
        }
        Command::Export => match state.export() {
            Ok(path) => Notice {
                settings: Some((format!("Exported to {}", path.display()), false)),
                ..Notice::default()
            },
            Err(error) => Notice {
                settings: Some((format!("Export failed: {error}"), true)),
                ..Notice::default()
            },
        },
        Command::ResetConfig => match state.reset_config() {
            Ok(()) => Notice {
                settings: Some((
                    format!(
                        "Reset to defaults and saved to {}",
                        state.config_path.display()
                    ),
                    false,
                )),
                ..Notice::default()
            },
            Err(error) => Notice {
                settings: Some((format!("Reset failed: {error}"), true)),
                ..Notice::default()
            },
        },
        Command::SetAppToggle { name, value } => match state.set_app_toggle(&name, value) {
            Ok(()) => Notice::default(),
            Err(error) => Notice {
                settings: Some((format!("Setting was not saved: {error}"), true)),
                ..Notice::default()
            },
        },
        Command::SetHidden { hidden: is_hidden } => {
            *hidden = is_hidden;
            Notice::default()
        }
    }
}

fn applied(device: (String, String), result: Result<String, String>) -> Notice {
    match result {
        Ok(note) => Notice {
            device: Some(device),
            note: Some(note),
            ..Notice::default()
        },
        Err(error) => Notice {
            device: Some(device),
            error: Some(error),
            ..Notice::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use charlotte_core::Discovery;
    use charlotte_platform::paths::Paths;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "charlotte-worker-{}-{tag}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |duration| duration.as_nanos())
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn empty_state(root: &Path) -> (State, Paths) {
        let modules = root.join("modules");
        std::fs::create_dir_all(&modules).expect("modules dir");
        let paths = Paths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            state_dir: root.join("state"),
            modules_dir: root.join("data/modules"),
        };
        std::fs::create_dir_all(&paths.config_dir).expect("config dir");
        (
            State::load_with(
                &Discovery {
                    paths: vec![modules],
                },
                Some(paths.clone()),
            ),
            paths,
        )
    }

    #[test]
    fn export_command_writes_and_reports_the_path() {
        let dir = TempDir::new("export");
        let (mut state, paths) = empty_state(dir.path());
        let notice = handle(&mut state, Command::Export, &mut false);
        let (message, is_error) = notice.settings.expect("export status");
        assert!(!is_error, "{message}");
        assert!(message.starts_with("Exported to"), "{message}");
        assert!(
            std::fs::read_dir(&paths.config_dir)
                .unwrap()
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().ends_with(".toml"))
        );
    }

    #[test]
    fn reset_command_saves_defaults() {
        let dir = TempDir::new("reset");
        let (mut state, paths) = empty_state(dir.path());
        state.set_app_toggle("start_minimized", false).unwrap();
        let notice = handle(&mut state, Command::ResetConfig, &mut false);
        let (message, is_error) = notice.settings.expect("reset status");
        assert!(!is_error, "{message}");
        assert!(message.contains("Reset to defaults"));
        assert!(state.config.app.start_minimized);
        let saved = std::fs::read_to_string(paths.config_dir.join("config.toml")).unwrap();
        assert!(saved.contains("start_minimized = true"));
    }

    #[test]
    fn apply_without_devices_reports_an_error() {
        let dir = TempDir::new("apply");
        let (mut state, _) = empty_state(dir.path());
        let notice = handle(
            &mut state,
            Command::Apply {
                module: "mock".to_owned(),
                device_id: "nope".to_owned(),
                setting_key: "sync".to_owned(),
                raw: "1".to_owned(),
            },
            &mut false,
        );
        assert_eq!(notice.device, Some(("mock".to_owned(), "nope".to_owned())));
        assert!(
            notice
                .error
                .unwrap_or_default()
                .contains("device changed; setting not applied"),
            "expected an honest device-changed error"
        );
    }

    #[test]
    fn set_app_toggle_persists_and_reports_failures() {
        let dir = TempDir::new("toggle");
        let (mut state, paths) = empty_state(dir.path());
        let notice = handle(
            &mut state,
            Command::SetAppToggle {
                name: "close_to_tray".to_owned(),
                value: false,
            },
            &mut false,
        );
        assert!(notice.settings.is_none(), "success stays quiet");
        assert!(!state.config.app.close_to_tray);
        let saved = std::fs::read_to_string(paths.config_dir.join("config.toml")).unwrap();
        assert!(saved.contains("close_to_tray = false"), "{saved}");

        let notice = handle(
            &mut state,
            Command::SetAppToggle {
                name: "teleport".to_owned(),
                value: true,
            },
            &mut false,
        );
        let (message, is_error) = notice.settings.expect("failure is reported");
        assert!(is_error, "{message}");
        assert!(message.contains("unknown application setting"), "{message}");
    }

    #[test]
    fn set_hidden_tracks_visibility_without_side_effects() {
        let dir = TempDir::new("hidden");
        let (mut state, _) = empty_state(dir.path());
        let mut hidden = false;
        let notice = handle(&mut state, Command::SetHidden { hidden: true }, &mut hidden);
        assert!(hidden);
        assert!(notice.settings.is_none());
        let _ = handle(
            &mut state,
            Command::SetHidden { hidden: false },
            &mut hidden,
        );
        assert!(!hidden);
    }
}
