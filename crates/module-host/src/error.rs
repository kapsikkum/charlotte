//! Typed errors from the module host.
//!
//! The variants answer "what broke": spawning the entry process, a missing
//! reply, unparseable JSON, a protocol violation, a module crash, a local I/O
//! failure, or an error object returned by the module itself.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use charlotte_device_core::ModuleError;

#[derive(Debug)]
pub enum HostError {
    Spawn {
        path: PathBuf,
        source: io::Error,
    },
    Timeout {
        op: &'static str,
        after: Duration,
    },
    Malformed {
        op: &'static str,
        line: String,
        source: serde_json::Error,
    },
    Protocol(String),
    Crashed {
        op: &'static str,
        detail: String,
    },
    Io {
        op: &'static str,
        source: io::Error,
    },
    /// The module answered with `{"error":{"code":…,"message":…}}`.
    Module(ModuleError),
}

impl HostError {
    pub fn protocol(message: impl Into<String>) -> Self {
        HostError::Protocol(message.into())
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostError::Spawn { path, source } => {
                write!(f, "cannot spawn {}: {source}", path.display())
            }
            HostError::Timeout { op, after } => {
                write!(f, "timed out after {:?} waiting for `{op}`", after)
            }
            HostError::Malformed { op, line, source } => {
                write!(f, "`{op}` returned invalid JSON ({source}): {line}")
            }
            HostError::Protocol(message) => write!(f, "protocol error: {message}"),
            HostError::Crashed { op, detail } => {
                write!(f, "module crashed during `{op}`: {detail}")
            }
            HostError::Io { op, source } => write!(f, "I/O error during `{op}`: {source}"),
            HostError::Module(error) => write!(f, "module error: {error}"),
        }
    }
}

impl std::error::Error for HostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            HostError::Spawn { source, .. } | HostError::Io { source, .. } => Some(source),
            HostError::Malformed { source, .. } => Some(source),
            HostError::Module(error) => Some(error),
            _ => None,
        }
    }
}

impl From<ModuleError> for HostError {
    fn from(value: ModuleError) -> Self {
        HostError::Module(value)
    }
}
