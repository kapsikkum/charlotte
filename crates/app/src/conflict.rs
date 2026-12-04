//! Vendor-application conflict detection.
//!
//! A running vendor app owns the same device and can overwrite anything this
//! shell applies. Detection is a pure function over a process list so it can be
//! tested without a real process table. The list comes from `/proc/*/comm` on
//! Linux and `tasklist` on Windows.

/// The vendor family a running application belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vendor {
    Razer,
    Logitech,
}

/// One detected vendor application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunningApp {
    /// Name shown to the user.
    pub label: &'static str,
    pub vendor: Vendor,
}

const SYNAPSE: RunningApp = RunningApp {
    label: "Razer Synapse",
    vendor: Vendor::Razer,
};
const G_HUB: RunningApp = RunningApp {
    label: "Logitech G HUB",
    vendor: Vendor::Logitech,
};
const OPTIONS_PLUS: RunningApp = RunningApp {
    label: "Logi Options+",
    vendor: Vendor::Logitech,
};

/// Classify one process name. Case-insensitive; `/proc/<pid>/comm` truncates to
/// 15 characters, so prefix matching is intentional.
pub fn classify(process: &str) -> Option<RunningApp> {
    let name = process.trim().to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    if name.contains("synapse") {
        Some(SYNAPSE)
    } else if name.contains("logioptions") {
        Some(OPTIONS_PLUS)
    } else if name.contains("lghub") {
        Some(G_HUB)
    } else {
        None
    }
}

/// Detect every known vendor application in a process list, de-duplicated and
/// in a stable order (Razer first, then G HUB, then Options+).
pub fn detect<I, S>(processes: I) -> Vec<RunningApp>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut found = Vec::new();
    for process in processes {
        if let Some(app) = classify(process.as_ref()) {
            if !found.contains(&app) {
                found.push(app);
            }
        }
    }
    found.sort_by_key(|app| match app.vendor {
        Vendor::Razer => 0,
        Vendor::Logitech if app.label.contains("G HUB") => 1,
        Vendor::Logitech => 2,
    });
    found
}

/// The running app that can overwrite a device owned by `vendor`, if any.
pub fn conflict_for(vendor: &str, running: &[RunningApp]) -> Option<String> {
    let name = vendor.to_ascii_lowercase();
    let wanted = if name.contains("razer") {
        Vendor::Razer
    } else if name.contains("logitech") {
        Vendor::Logitech
    } else {
        return None;
    };
    running
        .iter()
        .find(|app| app.vendor == wanted)
        .map(|app| app.label.to_owned())
}

/// Read the live process list and detect vendor applications.
pub fn running_apps() -> Vec<RunningApp> {
    detect(live_process_names())
}

#[cfg(target_os = "linux")]
fn live_process_names() -> Vec<String> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        if let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) {
            names.push(comm.trim().to_owned());
        }
    }
    names
}

#[cfg(windows)]
fn live_process_names() -> Vec<String> {
    let Ok(output) = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .filter_map(|line| line.split(',').next())
        .map(|name| name.trim_matches('"').to_owned())
        .filter(|name| !name.is_empty())
        .collect()
}

#[cfg(not(any(target_os = "linux", windows)))]
fn live_process_names() -> Vec<String> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_four_known_apps_case_insensitively() {
        let apps = detect([
            "synapse",
            "Synapse.Service",
            "lghub_agent",
            "lghub",
            "LogiOptionsPlus",
            "firefox",
            "rust-analyzer",
        ]);
        assert_eq!(
            apps,
            vec![SYNAPSE, G_HUB, OPTIONS_PLUS],
            "de-duplicated and ordered"
        );
    }

    #[test]
    fn ignores_unrelated_and_empty_processes() {
        assert!(detect(Vec::<String>::new()).is_empty());
        assert!(detect(["", "systemd", "bash"]).is_empty());
    }

    #[test]
    fn conflict_is_vendor_scoped() {
        let running = detect(["synapse", "lghub_agent"]);
        assert_eq!(
            conflict_for("Razer", &running).as_deref(),
            Some("Razer Synapse")
        );
        assert_eq!(
            conflict_for("Logitech", &running).as_deref(),
            Some("Logitech G HUB")
        );
        assert_eq!(conflict_for("Charlotte", &running), None);
        assert_eq!(conflict_for("Logitech", &detect(["synapse"])), None);
    }
}
