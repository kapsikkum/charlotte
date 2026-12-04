//! Charlotte module host v1: discovery, process lifecycle, and the line-delimited
//! JSON protocol spoken to module children.
//!
//! The host owns no device knowledge. It starts a module, performs the `hello`
//! handshake, and forwards typed requests. One bad module is reported as a
//! failed [`LoadState`] and never takes down the rest of the host.

pub mod discover;
pub mod error;
pub mod process;

use std::path::PathBuf;

pub use charlotte_device_core as device;
pub use discover::{DiscoveredModule, LoadState, default_paths, discover, discover_in};
pub use error::HostError;
pub use process::{
    HELLO_TIMEOUT, HelloInfo, ModuleHandle, PollOutcome, ProcessModule, REQUEST_TIMEOUT,
};

/// Wire protocol version written in every `hello`.
pub const PROTOCOL_VERSION: u32 = 1;
/// Capability/ABI version understood by this host.
pub const PROTOCOL_ABI: u32 = 1;
/// Core version reported to modules.
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// A discovered module plus its optional live process and current load state.
pub struct HostedModule {
    pub module: DiscoveredModule,
    pub process: Option<ProcessModule>,
    pub state: LoadState,
}

impl HostedModule {
    pub fn id(&self) -> &str {
        &self.module.manifest.id
    }

    pub fn name(&self) -> &str {
        &self.module.manifest.name
    }

    pub fn state_label(&self) -> String {
        self.state.label()
    }

    /// The live handle, if this module spawned and answered `hello`.
    pub fn handle(&mut self) -> Option<&mut ProcessModule> {
        self.process.as_mut()
    }
}

/// Load every module found under `paths`. Modules that are incompatible,
/// data-only, invalid, or fail their handshake are kept in the list with a
/// [`LoadState`] explaining why. The process for a failed handshake is killed.
pub fn load_in(paths: &[PathBuf]) -> Vec<HostedModule> {
    discover_in(paths)
        .into_iter()
        .map(|module| {
            if module.state != LoadState::Ready {
                let state = module.state.clone();
                return HostedModule {
                    module,
                    process: None,
                    state,
                };
            }
            match ProcessModule::spawn(&module) {
                Ok(process) => HostedModule {
                    module,
                    process: Some(process),
                    state: LoadState::Loaded,
                },
                Err(error) => HostedModule {
                    module,
                    process: None,
                    state: LoadState::Failed(error.to_string()),
                },
            }
        })
        .collect()
}

/// Load every module found with [`default_paths`].
pub fn load() -> Vec<HostedModule> {
    load_in(&default_paths())
}
