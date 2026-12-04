//! On-disk shapes of `index.json` and `module.toml`.
//!
//! Every struct ignores unknown fields so a newer repo can add fields without
//! breaking older clients. Nothing here is validation; see [`crate::verify_index`].

use serde::{Deserialize, Serialize};

/// A signed repository index (`index.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Index {
    /// Protocol version. Only `1` is accepted.
    #[serde(default)]
    pub schema_version: u32,
    /// Repository identity; `id` is what keys are pinned to.
    #[serde(default)]
    pub repo: Repo,
    /// Monotonic anti-rollback counter.
    #[serde(default)]
    pub sequence: u64,
    /// RFC 3339 creation time.
    #[serde(default)]
    pub generated: String,
    /// RFC 3339 end of trust for auto-update.
    #[serde(default)]
    pub expires: String,
    /// Core compatibility advertised by the repo.
    #[serde(default)]
    pub core: Core,
    /// Signing keys this index claims.
    #[serde(default)]
    pub keys: Vec<KeyEntry>,
    /// Detached Ed25519 signatures over the exact `index.json` bytes.
    #[serde(default)]
    pub signatures: Vec<Signature>,
    /// Installable modules.
    #[serde(default)]
    pub modules: Vec<ModuleEntry>,
    /// Versions that must not be loaded.
    #[serde(default)]
    pub revoked: Vec<Revocation>,
}

/// Repository identity.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Repo {
    /// Stable id, e.g. `charlotte-official`.
    #[serde(default)]
    pub id: String,
    /// Human name for the Modules screen.
    #[serde(default)]
    pub name: Option<String>,
    /// Canonical base URL.
    #[serde(default)]
    pub url: String,
    /// Optional description.
    #[serde(default)]
    pub description: Option<String>,
}

/// Core version/ABI window advertised by the repo.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Core {
    /// Minimum core semver, if declared.
    #[serde(default)]
    pub min: Option<String>,
    /// Accepted module ABIs.
    #[serde(default)]
    pub abi: Vec<u32>,
}

/// A public key listed in the index. Pinning lives in the core, not here.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeyEntry {
    /// Key id referenced by signatures.
    #[serde(default)]
    pub id: String,
    /// Always `ed25519` today.
    #[serde(default)]
    pub algorithm: String,
    /// Base64 of the 32-byte public key.
    #[serde(default)]
    pub public_key: String,
    /// RFC 3339 lower bound, if any.
    #[serde(default)]
    pub not_before: Option<String>,
    /// RFC 3339 upper bound, if any.
    #[serde(default)]
    pub not_after: Option<String>,
    /// Refused even if pinned.
    #[serde(default)]
    pub revoked: bool,
}

/// One detached signature over the exact `index.json` bytes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Signature {
    /// Id of the signing key.
    #[serde(default)]
    pub key_id: String,
    /// Base64 of the 64-byte Ed25519 signature.
    #[serde(default)]
    pub signature: String,
}

/// One installable module at one version.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModuleEntry {
    /// Module id, also the directory name under the module store.
    #[serde(default)]
    pub id: String,
    /// Display name.
    #[serde(default)]
    pub name: String,
    /// One-line description.
    #[serde(default)]
    pub summary: Option<String>,
    /// Semver string.
    #[serde(default)]
    pub version: String,
    /// Module ABI version.
    #[serde(default)]
    pub abi: u32,
    /// Minimum core semver for this module.
    #[serde(default)]
    pub min_core: Option<String>,
    /// Supported operating systems.
    #[serde(default)]
    pub os: Vec<String>,
    /// Supported architectures.
    #[serde(default)]
    pub arch: Vec<String>,
    /// SPDX-ish licence name.
    #[serde(default)]
    pub license: String,
    /// Project URL.
    #[serde(default)]
    pub homepage: Option<String>,
    /// Human-readable capability list for the Modules screen.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Where the module came from.
    #[serde(default)]
    pub provenance: Provenance,
    /// Per-platform archives.
    #[serde(default)]
    pub assets: Vec<Asset>,
    /// Hidden from new installs but kept for existing users.
    #[serde(default)]
    pub deprecated: bool,
    /// Changelog text.
    #[serde(default)]
    pub changelog: Option<String>,
}

/// One platform archive.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Asset {
    /// Target OS.
    #[serde(default)]
    pub os: String,
    /// Target architecture.
    #[serde(default)]
    pub arch: String,
    /// Canonical download URL.
    #[serde(default)]
    pub url: String,
    /// Alternate download URLs.
    #[serde(default)]
    pub mirrors: Vec<String>,
    /// Exact byte length, 1..=134217728.
    #[serde(default)]
    pub size: u64,
    /// Lowercase hex SHA-256.
    #[serde(default)]
    pub sha256: String,
    /// Base64 detached Ed25519 signature over the exact archive bytes.
    #[serde(default)]
    pub signature: String,
}

/// Clean-room provenance shown on the Modules screen.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Provenance {
    /// Reimplemented without vendor code.
    #[serde(default)]
    pub cleanroom: bool,
    /// URL or path to the CLEANROOM record.
    #[serde(default)]
    pub record: Option<String>,
    /// Sources consulted.
    #[serde(default)]
    pub sources: Vec<String>,
    /// USB ids verified on hardware.
    #[serde(default)]
    pub verified_on: Vec<String>,
    /// Declared but not verified.
    #[serde(default)]
    pub unverified: Vec<String>,
    /// Must be false; kept as data so the UI can flag a violation.
    #[serde(default)]
    pub vendor_code: bool,
    /// Must be false; kept as data so the UI can flag a violation.
    #[serde(default)]
    pub vendor_dll: bool,
}

/// A forbidden module version range.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Revocation {
    /// Module id.
    #[serde(default)]
    pub id: String,
    /// Semver range, e.g. `<0.2.1`, `=0.1.4`, `>=1.0.0, <1.1.0`.
    #[serde(default)]
    pub range: String,
    /// Shown to the user.
    #[serde(default)]
    pub reason: Option<String>,
}
