//! Key pinning: compiled-in official keys plus a user pin store with
//! fingerprint confirmation (TOFU) for third-party repos.
//!
//! Trust rules, per `docs/MODULE-REPO.md` §4:
//! - Keys are pinned per repo id. The index's own `keys[]` list is never
//!   trusted on its own; it only becomes trusted after the user confirms the
//!   full fingerprint of the signing key.
//! - A changed key set for a pinned repo is a hard error
//!   ([`crate::ClientError::KeyChanged`]) until the user re-confirms with the
//!   new fingerprint. Comparison is over `(key id, public key)` pairs only —
//!   a lifecycle change (`revoked`, window) inside the index is signified by
//!   the signed index itself and applied by the verifier, not a pin change.
//! - Compiled-in official keys, when present for a repo, win over the user
//!   store. [`OFFICIAL_KEYS`] is currently empty: this repository ships no
//!   published official signing key yet, and inventing a trust anchor here
//!   would be a placeholder. The mechanism is exercised by tests through
//!   [`PinStore::pin`]; adding the real official key is a one-line change.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::client::ClientError;
use crate::util::{base64_encode, sha256_hex};
use crate::verify::PinnedKey;

/// Compiled-in official keys as `(repo id, key id, base64 public key)`.
///
/// Empty until an official signing key is published. Rows here are trust
/// anchors baked into the binary; the user store cannot override them.
pub const OFFICIAL_KEYS: &[(&str, &str, &str)] = &[];

/// Full fingerprint of a public key: lowercase hex SHA-256 of the raw
/// 32-byte Ed25519 public key. This is the string the user confirms.
#[must_use]
pub fn fingerprint(public_key: &[u8; 32]) -> String {
    sha256_hex(public_key)
}

/// Official (compiled-in) keys pinned for `repo_id`, if any are configured.
#[must_use]
pub fn official_keys_for(repo_id: &str) -> Vec<PinnedKey> {
    OFFICIAL_KEYS
        .iter()
        .filter(|(repo, _, _)| *repo == repo_id)
        .filter_map(|(_, id, encoded)| PinnedKey::from_base64(*id, encoded).ok())
        .collect()
}

/// User-confirmed pins, persisted as JSON.
///
/// File shape: `{"repos": {"<repo id>": [ {id, public_key, revoked,
/// not_before, not_after}, … ]}}` where `public_key` is base64 and the
/// window bounds are Unix seconds.
#[derive(Debug, Clone, Default)]
pub struct PinStore {
    user: BTreeMap<String, Vec<PinnedKey>>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PinFile {
    #[serde(default)]
    repos: BTreeMap<String, Vec<StoredKey>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredKey {
    id: String,
    public_key: String,
    #[serde(default)]
    revoked: bool,
    #[serde(default)]
    not_before: Option<u64>,
    #[serde(default)]
    not_after: Option<u64>,
}

impl PinStore {
    /// Load the store at `path`. A missing file is an empty store; malformed
    /// JSON or malformed key material is an error (never silently dropped).
    pub fn load(path: &Path) -> Result<Self, io::Error> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(err),
        };
        let file: PinFile = serde_json::from_str(&text)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
        let mut user = BTreeMap::new();
        for (repo_id, keys) in file.repos {
            let mut pinned = Vec::with_capacity(keys.len());
            for stored in keys {
                let mut key = PinnedKey::from_base64(stored.id, &stored.public_key)
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
                key.revoked = stored.revoked;
                key.not_before = stored.not_before;
                key.not_after = stored.not_after;
                pinned.push(key);
            }
            user.insert(repo_id, pinned);
        }
        Ok(Self { user })
    }

    /// Persist the store at `path`, creating parent directories. The write
    /// goes to a temp file in the same directory and is renamed over the
    /// target, so a crash cannot leave a half-written pin file.
    pub fn save(&self, path: &Path) -> Result<(), io::Error> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = PinFile {
            repos: self
                .user
                .iter()
                .map(|(repo_id, keys)| {
                    (
                        repo_id.clone(),
                        keys.iter()
                            .map(|key| StoredKey {
                                id: key.id.clone(),
                                public_key: base64_encode(&key.public_key),
                                revoked: key.revoked,
                                not_before: key.not_before,
                                not_after: key.not_after,
                            })
                            .collect(),
                    )
                })
                .collect(),
        };
        let bytes = serde_json::to_vec_pretty(&file)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let tmp = path.with_extension(format!(
            "json.tmp-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&tmp, &bytes)?;
        match fs::rename(&tmp, path) {
            Ok(()) => Ok(()),
            Err(first) => {
                // Windows cannot rename over an existing file.
                if path.exists() {
                    fs::remove_file(path)?;
                    fs::rename(&tmp, path)
                } else {
                    let _ = fs::remove_file(&tmp);
                    Err(first)
                }
            }
        }
    }

    /// Keys trusted for `repo_id`: compiled-in official keys if configured,
    /// otherwise the user-confirmed set. `None` means "not pinned yet".
    #[must_use]
    pub fn keys_for(&self, repo_id: &str) -> Option<Vec<PinnedKey>> {
        let official = official_keys_for(repo_id);
        if !official.is_empty() {
            return Some(official);
        }
        self.user.get(repo_id).cloned()
    }

    /// Whether `repo_id` has compiled-in official keys.
    #[must_use]
    pub fn is_official(&self, repo_id: &str) -> bool {
        !official_keys_for(repo_id).is_empty()
    }

    /// Pin `keys` for `repo_id`, replacing any previous user pin. Callers
    /// must only do this after the user confirmed the signing key's
    /// [`fingerprint`]; this function performs no confirmation itself.
    pub fn pin(&mut self, repo_id: impl Into<String>, keys: Vec<PinnedKey>) {
        self.user.insert(repo_id.into(), keys);
    }

    /// Remove any user pin for `repo_id`.
    pub fn unpin(&mut self, repo_id: &str) {
        self.user.remove(repo_id);
    }
}

/// Check candidate keys (from a self-verified index's `keys[]`) against the
/// store for `repo_id`.
///
/// Returns the authoritative pinned keys when the repo is already pinned with
/// the same `(id, public key)` set. Otherwise an error carrying the
/// candidates and the signing keys' fingerprints, which the caller shows to
/// the user for confirmation: [`ClientError::ConfirmationRequired`] when the
/// repo is unknown, [`ClientError::KeyChanged`] when it is pinned with a
/// different set.
pub(crate) fn pin_confirmed(
    pins: &PinStore,
    repo_id: &str,
    candidates: &[PinnedKey],
    signing_key_ids: &[String],
) -> Result<Vec<PinnedKey>, ClientError> {
    let signing_fingerprints: Vec<String> = candidates
        .iter()
        .filter(|key| signing_key_ids.iter().any(|id| id == &key.id))
        .map(|key| fingerprint(&key.public_key))
        .collect();
    match pins.keys_for(repo_id) {
        Some(authoritative) if same_key_set(&authoritative, candidates) => Ok(authoritative),
        Some(_) => Err(ClientError::KeyChanged {
            repo_id: repo_id.to_owned(),
            candidates: candidates.to_vec(),
            signing_fingerprints,
        }),
        None => Err(ClientError::ConfirmationRequired {
            repo_id: repo_id.to_owned(),
            candidates: candidates.to_vec(),
            signing_fingerprints,
        }),
    }
}

fn same_key_set(a: &[PinnedKey], b: &[PinnedKey]) -> bool {
    a.len() == b.len()
        && a.iter().all(|key| {
            b.iter()
                .any(|other| other.id == key.id && other.public_key == key.public_key)
        })
}
