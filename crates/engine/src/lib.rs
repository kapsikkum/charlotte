//! Charlotte engine: configuration, profiles, rules, history and guards.
//!
//! The engine is the part of the core that owns scheduling and persistence so
//! modules can stay simple. This crate is deliberately free of I/O beyond the
//! config file: there are no threads, no clocks in the policy code, and no
//! operating-system calls. Callers (the application shell) supply paths,
//! timestamps, and running-process lists.
//!
//! - [`config`]: versioned TOML settings with atomic saves, quarantine, and
//!   migration.
//! - [`device`]: typed device identity and changes that name their device.
//! - [`profiles`]: AC/battery profile sets and the diff between two sources.
//! - [`rules`]: per-executable overrides layered on top of the active profile.
//! - [`history`]: fixed-capacity ring buffers for chart series.
//! - [`guards`]: pure cross-device safety policies.
//!
//! # Change targeting
//!
//! [`charlotte_device_core::Change`] carries only a setting key and a value.
//! Everywhere the engine emits changes it returns [`TargetedChange`], which
//! pairs the plain [`charlotte_device_core::Change`] with a typed [`DeviceKey`]
//! (`"<module>:<unit>"`). The setting key is never rewritten to carry the
//! device: routing uses `apply(device, change)`.
//!
//! See `docs/CONFIG.md` for the on-disk schema.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod config;
pub mod device;
pub mod guards;
pub mod history;
pub mod profiles;
pub mod rules;

pub use device::{DeviceKey, DeviceKeyError, TargetedChange};

/// Value conversion between configuration and module types.
pub mod convert;

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    /// A unique directory under the system temp dir, removed on drop.
    pub(crate) struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        pub(crate) fn new(tag: &str) -> Self {
            let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "charlotte-engine-{}-{}-{}",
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
