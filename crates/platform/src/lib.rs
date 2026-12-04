//! Platform integration for Charlotte.
//!
//! This crate isolates the operating-system specific pieces of the application
//! behind small traits and plain data types. It intentionally has no external
//! dependencies and never calls `unsafe` code.
//!
//! The modules are:
//!
//! - [`paths`]: per-OS config, data, cache, state and module directories.
//! - [`single_instance`]: a PID lock file used to keep one running copy.
//! - [`autostart`]: enabling and disabling start-on-login.
//! - [`permissions`]: inspecting HID device access and udev rule snippets.
//! - [`watcher`]: polling based hotplug detection.
//! - [`power`]: suspend/resume notification plumbing.
//!
//! See `docs/PLATFORM.md` for the matrix of what is implemented per OS and
//! what is deliberately stubbed for v1.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod autostart;
pub mod paths;
pub mod permissions;
pub mod power;
pub mod single_instance;
pub mod watcher;

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    pub(crate) struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        pub(crate) fn new(tag: &str) -> Self {
            let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "charlotte-platform-{}-{}-{}",
                std::process::id(),
                tag,
                counter
            ));
            std::fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }

        pub(crate) fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}
