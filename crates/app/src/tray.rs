//! System-tray availability and the window hide/quit decisions.
//!
//! The tray icon itself is Slint's `SystemTrayIcon` element (ksni
//! StatusNotifierItem on Linux/BSD, `Shell_NotifyIconW` on Windows,
//! `NSStatusItem` on macOS); see the `CharlotteTray` component in
//! `ui/main.slint`. This module owns only the pure decisions around it:
//! whether the window may hide into the tray, whether it starts hidden,
//! and how the hidden poll interval is clamped. Keeping them pure makes
//! the "never trap the user behind a tray that does not exist" rule
//! unit-testable without a display.
//!
//! No global hotkeys are registered; showing the window is a tray
//! activation or menu choice only.

use std::path::Path;
use std::time::Duration;

/// What a window-close request should do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseAction {
    /// Hide the window and keep the app (and worker) running in the tray.
    HideToTray,
    /// Actually exit the app.
    Quit,
}

/// Decide a window close. Hiding is allowed only when the user asked for
/// close-to-tray *and* a tray icon is usable; hiding without a tray would
/// strand a windowless process with no way back.
pub fn close_action(close_to_tray: bool, tray_available: bool) -> CloseAction {
    if close_to_tray && tray_available {
        CloseAction::HideToTray
    } else {
        CloseAction::Quit
    }
}

/// Whether the window starts hidden. Same trap rule as [`close_action`]:
/// `start_minimized` is ignored when no tray is usable.
pub fn should_start_hidden(start_minimized: bool, tray_available: bool) -> bool {
    start_minimized && tray_available
}

/// Clamp the configured tray poll interval so a bogus `0` in config.toml
/// cannot turn the hidden reload into a busy loop. The floor is generous
/// relative to the 5 s default and only guards the pathological values.
pub fn tray_poll_interval(poll_tray_ms: u64) -> Duration {
    Duration::from_millis(poll_tray_ms.max(250))
}

/// Whether a tray icon can be shown on this platform/session.
///
/// - Windows and macOS: the native shell tray always exists.
/// - Linux/BSD: the StatusNotifierItem backend registers with
///   `org.kde.StatusNotifierWatcher` on the session bus. Require a session
///   bus *and* an owner for that name. A bus alone is not enough: inside a
///   Flatpak without `--talk-name=org.kde.StatusNotifierWatcher`, or on a
///   desktop with no tray host, registration fails, and starting hidden
///   would leave a running process with no window and no icon.
/// - Anything else: no backend compiled in.
pub fn tray_available() -> bool {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        true
    }
    #[cfg(all(
        unix,
        not(any(target_os = "windows", target_os = "macos", target_os = "android"))
    ))]
    {
        session_bus_present(
            std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_deref(),
            std::env::var_os("XDG_RUNTIME_DIR")
                .map(|dir| Path::new(&dir).join("bus").exists())
                .unwrap_or(false),
        ) && status_notifier_watcher_present()
    }
    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        all(
            unix,
            not(any(target_os = "windows", target_os = "macos", target_os = "android"))
        )
    )))]
    {
        false
    }
}

/// Bus name the StatusNotifierItem backend registers with.
#[cfg(all(
    unix,
    not(any(target_os = "windows", target_os = "macos", target_os = "android"))
))]
const STATUS_NOTIFIER_WATCHER: &str = "org.kde.StatusNotifierWatcher";

/// Whether the session bus has an owner for [`STATUS_NOTIFIER_WATCHER`]
/// that this process can see. Any error (no bus, name not visible, call
/// refused by a sandbox proxy) counts as "no tray".
#[cfg(all(
    unix,
    not(any(target_os = "windows", target_os = "macos", target_os = "android"))
))]
fn status_notifier_watcher_present() -> bool {
    let check = || -> zbus::Result<bool> {
        let connection = zbus::blocking::Connection::session()?;
        let bus = zbus::blocking::fdo::DBusProxy::new(&connection)?;
        let name = zbus::names::BusName::try_from(STATUS_NOTIFIER_WATCHER)?;
        Ok(bus.name_has_owner(name)?)
    };
    check().unwrap_or(false)
}

/// Session-bus presence from the two signals zbus would consult.
fn session_bus_present(address: Option<&str>, default_socket_exists: bool) -> bool {
    match address {
        Some(address) => !address.trim().is_empty() || default_socket_exists,
        None => default_socket_exists,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_hides_only_when_enabled_and_tray_present() {
        assert_eq!(close_action(true, true), CloseAction::HideToTray);
        assert_eq!(close_action(true, false), CloseAction::Quit);
        assert_eq!(close_action(false, true), CloseAction::Quit);
        assert_eq!(close_action(false, false), CloseAction::Quit);
    }

    #[test]
    fn start_hidden_only_when_enabled_and_tray_present() {
        assert!(should_start_hidden(true, true));
        assert!(!should_start_hidden(true, false));
        assert!(!should_start_hidden(false, true));
        assert!(!should_start_hidden(false, false));
    }

    #[test]
    fn poll_interval_is_clamped_below() {
        assert_eq!(tray_poll_interval(0), Duration::from_millis(250));
        assert_eq!(tray_poll_interval(100), Duration::from_millis(250));
        assert_eq!(tray_poll_interval(5000), Duration::from_millis(5000));
    }

    #[test]
    fn session_bus_presence_accepts_address_or_socket() {
        assert!(session_bus_present(
            Some("unix:path=/run/user/1000/bus"),
            false
        ));
        assert!(session_bus_present(Some("  "), true));
        assert!(session_bus_present(None, true));
        assert!(!session_bus_present(Some(""), false));
        assert!(!session_bus_present(Some("   "), false));
        assert!(!session_bus_present(None, false));
    }
}
