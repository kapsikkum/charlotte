//! Signature and payload verification.

use ed25519_dalek::{Signature as Ed25519Signature, Verifier, VerifyingKey};

use semver::{Version, VersionReq};

use crate::error::RepoError;
use crate::index::{Asset, Index, KeyEntry, Signature};
use crate::util::{base64_decode, parse_rfc3339, sha256_hex};

/// Largest asset the protocol allows (128 MiB).
pub const MAX_ASSET_SIZE: u64 = 134_217_728;

/// A signature detached from the exact bytes it protects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetachedSig {
    /// Id of the key that produced it.
    pub key_id: String,
    /// Raw 64-byte Ed25519 signature.
    pub signature: [u8; 64],
}

impl DetachedSig {
    /// Build from raw bytes.
    pub fn new(key_id: impl Into<String>, signature: [u8; 64]) -> Self {
        Self {
            key_id: key_id.into(),
            signature,
        }
    }

    /// Build from the base64 form used in `index.json`.
    pub fn from_base64(key_id: impl Into<String>, encoded: &str) -> Result<Self, RepoError> {
        let raw = base64_decode(encoded).ok_or(RepoError::Malformed("signature"))?;
        let signature: [u8; 64] = raw
            .try_into()
            .map_err(|_| RepoError::Malformed("signature"))?;
        Ok(Self::new(key_id, signature))
    }
}

/// A key the core trusts out of band, per repo id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedKey {
    /// Key id; must match a signature entry.
    pub id: String,
    /// Raw 32-byte Ed25519 public key.
    pub public_key: [u8; 32],
    /// Refused even though pinned.
    pub revoked: bool,
    /// Unix seconds before which the key must not be used, if any.
    pub not_before: Option<u64>,
    /// Unix seconds at and after which the key must not be used, if any.
    pub not_after: Option<u64>,
}

impl PinnedKey {
    /// Build from raw bytes.
    pub fn new(id: impl Into<String>, public_key: [u8; 32]) -> Self {
        Self {
            id: id.into(),
            public_key,
            revoked: false,
            not_before: None,
            not_after: None,
        }
    }

    /// Build from the base64 form used in `index.json`.
    pub fn from_base64(id: impl Into<String>, encoded: &str) -> Result<Self, RepoError> {
        let raw = base64_decode(encoded).ok_or(RepoError::Malformed("public_key"))?;
        let public_key: [u8; 32] = raw
            .try_into()
            .map_err(|_| RepoError::Malformed("public_key"))?;
        Ok(Self::new(id, public_key))
    }
}

impl KeyEntry {
    /// Convert an index key into the typed form the verifier takes.
    pub fn to_pinned(&self) -> Result<PinnedKey, RepoError> {
        if self.algorithm != "ed25519" {
            return Err(RepoError::Malformed("key.algorithm"));
        }
        let not_before = match &self.not_before {
            Some(value) => {
                Some(parse_rfc3339(value).ok_or(RepoError::Malformed("key.not_before"))?)
            }
            None => None,
        };
        let not_after = match &self.not_after {
            Some(value) => Some(parse_rfc3339(value).ok_or(RepoError::Malformed("key.not_after"))?),
            None => None,
        };
        let mut pinned = PinnedKey::from_base64(self.id.clone(), &self.public_key)?;
        pinned.revoked = self.revoked;
        pinned.not_before = not_before;
        pinned.not_after = not_after;
        Ok(pinned)
    }
}

impl Signature {
    /// Convert an index signature into the typed form the verifier takes.
    pub fn to_detached(&self) -> Result<DetachedSig, RepoError> {
        DetachedSig::from_base64(self.key_id.clone(), &self.signature)
    }
}

/// Verify a signed index and run every protocol check that does not need the
/// currently installed state.
///
/// Check order:
/// 1. At least one signature by a pinned key id verifies over `bytes`.
///    Revoked keys and keys outside their `[not_before, not_after]` window at
///    `now_unix` never verify (a `None` bound is open).
/// 2. JSON parses.
/// 3. `schema_version == 1`.
/// 4. `repo.id` is non-empty.
/// 5. `expires` parses and `now_unix < expires`.
/// 6. `sequence >= min_sequence`, when the caller has one.
/// 7. Every asset has a lowercase hex SHA-256 and a size in range, every
///    module version parses as semver, and every revocation range parses.
///
/// `min_sequence` should come from the core's persisted state, never from the
/// fetched index.
pub fn verify_index(
    bytes: &[u8],
    signatures: &[DetachedSig],
    pinned: &[PinnedKey],
    now_unix: u64,
    min_sequence: Option<u64>,
) -> Result<Index, RepoError> {
    let mut saw_pinned_key = false;
    let mut verified = false;
    for signature in signatures {
        let Some(key) = pinned.iter().find(|key| key.id == signature.key_id) else {
            continue;
        };
        if !key_valid_at(key, now_unix) {
            continue;
        }
        saw_pinned_key = true;
        if pinned_key_verifies(bytes, &signature.signature, key) {
            verified = true;
            break;
        }
    }
    if !verified {
        return Err(if saw_pinned_key {
            RepoError::BadSignature
        } else {
            RepoError::UnknownKey
        });
    }

    let index: Index = serde_json::from_slice(bytes).map_err(|_| RepoError::Json)?;

    if index.schema_version != 1 {
        return Err(RepoError::Schema);
    }
    if index.repo.id.trim().is_empty() {
        return Err(RepoError::Malformed("repo.id"));
    }

    let expires = parse_rfc3339(&index.expires).ok_or(RepoError::Malformed("expires"))?;
    if now_unix >= expires {
        return Err(RepoError::Expired { expires });
    }

    match min_sequence {
        Some(minimum) if index.sequence < minimum => {
            return Err(RepoError::Rollback {
                found: index.sequence,
                minimum,
            });
        }
        _ => {}
    }

    for revocation in &index.revoked {
        if VersionReq::parse(&revocation.range).is_err() {
            return Err(RepoError::Malformed("revoked.range"));
        }
    }

    for module in &index.modules {
        if Version::parse(&module.version).is_err() {
            return Err(RepoError::Malformed("module.version"));
        }
        for asset in &module.assets {
            if !is_lowercase_sha256(&asset.sha256) {
                return Err(RepoError::Malformed("asset.sha256"));
            }
            if asset.size == 0 || asset.size > MAX_ASSET_SIZE {
                return Err(RepoError::Malformed("asset.size"));
            }
        }
    }

    Ok(index)
}

/// Check downloaded bytes against the index metadata.
///
/// Size is compared first (cheap), then SHA-256. Both failures are distinct so
/// the UI can say "truncated download" versus "tampered file".
pub fn verify_asset(
    bytes: &[u8],
    expected_sha256: &str,
    expected_size: u64,
) -> Result<(), RepoError> {
    if bytes.len() as u64 != expected_size {
        return Err(RepoError::SizeMismatch);
    }
    if sha256_hex(bytes) != expected_sha256.to_ascii_lowercase() {
        return Err(RepoError::HashMismatch);
    }
    Ok(())
}

/// Verify `Asset.signature` over the exact asset bytes.
///
/// Assets carry no key id. Per `docs/module-repo.schema.json` the signature is
/// made by one of the keys listed in the index, so this tries every pinned key
/// and succeeds if one verifies. Callers with several repos must pass only the
/// keys pinned for the repo that produced the index.
///
/// Empty signature: `MissingSignature`. Bad base64, wrong key, or tampered
/// bytes: `BadAssetSignature`.
pub fn verify_asset_signature(
    asset_bytes: &[u8],
    asset: &Asset,
    pinned: &[PinnedKey],
    now_unix: u64,
) -> Result<(), RepoError> {
    if asset.signature.trim().is_empty() {
        return Err(RepoError::MissingSignature);
    }
    let raw = base64_decode(&asset.signature).ok_or(RepoError::BadAssetSignature)?;
    let signature: [u8; 64] = raw.try_into().map_err(|_| RepoError::BadAssetSignature)?;
    if pinned
        .iter()
        .filter(|key| key_valid_at(key, now_unix))
        .any(|key| pinned_key_verifies(asset_bytes, &signature, key))
    {
        Ok(())
    } else {
        Err(RepoError::BadAssetSignature)
    }
}

/// A pinned key verifies only while not revoked and inside its window.
fn key_valid_at(key: &PinnedKey, now_unix: u64) -> bool {
    if key.revoked {
        return false;
    }
    if let Some(from) = key.not_before
        && now_unix < from
    {
        return false;
    }
    if let Some(until) = key.not_after
        && now_unix >= until
    {
        return false;
    }
    true
}

fn pinned_key_verifies(bytes: &[u8], signature: &[u8; 64], key: &PinnedKey) -> bool {
    let Ok(verifying_key) = VerifyingKey::from_bytes(&key.public_key) else {
        return false;
    };
    verifying_key
        .verify(bytes, &Ed25519Signature::from_bytes(signature))
        .is_ok()
}

fn is_lowercase_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
