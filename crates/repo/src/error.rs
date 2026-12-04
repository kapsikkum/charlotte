use std::fmt;

/// Everything this crate can reject.
///
/// The variants are deliberately coarse. Callers display a reason, log the
/// detail, and keep the installed version untouched. No variant carries
/// attacker-controlled text except `Io`, which is local.
#[derive(Debug)]
pub enum RepoError {
    /// A signature with a pinned key id was present but did not verify.
    BadSignature,
    /// The asset signature did not verify under any pinned key.
    BadAssetSignature,
    /// The asset declares no signature at all.
    MissingSignature,
    /// No supplied signature was made by a pinned key id.
    UnknownKey,
    /// `schema_version` is not the supported version.
    Schema,
    /// The index is past `expires`. The timestamp is Unix seconds.
    Expired { expires: u64 },
    /// The index `sequence` is lower than the caller's stored value.
    Rollback { found: u64, minimum: u64 },
    /// A field violates the protocol (static name, never user data).
    Malformed(&'static str),
    /// Asset bytes do not match the declared SHA-256.
    HashMismatch,
    /// Asset bytes do not match the declared size.
    SizeMismatch,
    /// Archive guard or archive decoder failure.
    Archive(&'static str),
    /// Packaged `module.toml` disagrees with the index entry.
    Mismatch,
    /// Local filesystem failure.
    Io(std::io::Error),
    /// `index.json` is not valid JSON, or a local state file is not.
    Json,
    /// `module.toml` is not valid TOML.
    Toml,
}

impl fmt::Display for RepoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadSignature => f.write_str("index signature did not verify"),
            Self::BadAssetSignature => f.write_str("asset signature did not verify"),
            Self::MissingSignature => f.write_str("asset has no signature"),
            Self::UnknownKey => f.write_str("no signature by a pinned key"),
            Self::Schema => f.write_str("unsupported index schema_version (expected 1)"),
            Self::Expired { expires } => write!(f, "index expired at unix time {expires}"),
            Self::Rollback { found, minimum } => {
                write!(f, "index sequence {found} is below required {minimum}")
            }
            Self::Malformed(field) => write!(f, "malformed {field}"),
            Self::HashMismatch => f.write_str("asset sha256 mismatch"),
            Self::SizeMismatch => f.write_str("asset size mismatch"),
            Self::Archive(reason) => write!(f, "invalid module archive: {reason}"),
            Self::Mismatch => {
                f.write_str("packaged module.toml does not match the index entry")
            }
            Self::Io(err) => write!(f, "io error: {err}"),
            Self::Json => f.write_str("invalid json"),
            Self::Toml => f.write_str("invalid module.toml"),
        }
    }
}

impl std::error::Error for RepoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for RepoError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for RepoError {
    fn from(_: serde_json::Error) -> Self {
        Self::Json
    }
}

impl From<toml::de::Error> for RepoError {
    fn from(_: toml::de::Error) -> Self {
        Self::Toml
    }
}
