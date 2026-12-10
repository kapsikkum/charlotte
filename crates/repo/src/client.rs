//! End-to-end repo client built on the injectable [`Transport`].
//!
//! [`RepoClient::fetch_index`] covers the "core still owns" network list from
//! `docs/REPO-CLIENT.md`: HTTPS-only fetches of `index.json` and
//! `index.json.sig` with short timeouts and bounded bodies, `ETag` /
//! `If-None-Match` with 304 handling, mirror allowlisting for assets, the
//! last verified `sequence` fed back as `min_sequence`, and last-good index
//! persistence for offline listing. Verification itself stays in
//! [`crate::verify_index`] / [`crate::install_archive`]; this module wires
//! the fetched bytes into them and integrates two things the pure verifier
//! cannot see:
//!
//! - **Key lifecycle from the signed index.** `keys[].revoked` /
//!   `not_before` / `not_after` are intersected with the pinned keys before
//!   calling `verify_index`, so an index listing a signing key as revoked
//!   (or outside its window) fails even when the pin store still lists it
//!   as valid. The window logic itself lives in `verify.rs` and is not
//!   duplicated here.
//! - **Pin confirmation (TOFU).** When a repo is not pinned (or its key set
//!   changed), the client verifies the index against the candidates from
//!   `keys[]` only to identify the repo and its signing key, then returns
//!   [`ClientError::ConfirmationRequired`] / [`ClientError::KeyChanged`]
//!   carrying fingerprints for the user to confirm out of band. Nothing is
//!   trusted or persisted until a pin exists.

use std::fmt;
use std::io;
use std::path::Path;
use std::time::Duration;

use crate::error::RepoError;
use crate::index::{Asset, Index, ModuleEntry, Signature};
use crate::install::{Installed, install_archive};
use crate::net::{NetError, Transport, fetch_get, https_host};
use crate::pin::{PinStore, pin_confirmed};
use crate::revoke::is_revoked;
use crate::state::RepoCacheStore;
use crate::verify::{DetachedSig, PinnedKey, verify_asset, verify_asset_signature, verify_index};

/// Bounded `index.json` body (8 MiB).
pub const MAX_INDEX_BYTES: u64 = 8 * 1024 * 1024;
/// Bounded `index.json.sig` body (64 KiB).
pub const MAX_SIG_BYTES: u64 = 64 * 1024;
/// Default per-request timeout. Short: a slow repo is "offline", not a hang.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
/// Default redirect hop limit (every hop re-validated).
pub const DEFAULT_MAX_REDIRECTS: u32 = 5;

/// Everything the network client can fail with.
#[derive(Debug)]
pub enum ClientError {
    /// Transport/URL-policy failure.
    Net(NetError),
    /// Verification or protocol failure from the pure verifier.
    Repo(RepoError),
    /// Repo is not pinned yet. Confirm one of `signing_fingerprints`
    /// out of band, then pin `candidates` for `repo_id` and retry.
    ConfirmationRequired {
        /// Repo id from the (self-verified) index.
        repo_id: String,
        /// Candidate keys from the index `keys[]` list.
        candidates: Vec<PinnedKey>,
        /// Fingerprints of the keys that signed the index.
        signing_fingerprints: Vec<String>,
    },
    /// Repo is pinned, but its `keys[]` set changed. Hard error until the
    /// user re-confirms one of `signing_fingerprints`.
    KeyChanged {
        /// Repo id.
        repo_id: String,
        /// Candidate keys from the index `keys[]` list.
        candidates: Vec<PinnedKey>,
        /// Fingerprints of the keys that signed the index.
        signing_fingerprints: Vec<String>,
    },
    /// The repo serving this URL no longer matches the repo id recorded
    /// for it (e.g. the domain changed hands).
    RepoIdMismatch {
        /// Repo id recorded in the cache for this URL.
        expected: String,
        /// Repo id in the verified index.
        found: String,
    },
    /// Module id is not in the index, is revoked, or has no asset for this
    /// platform.
    ModuleNotFound(String),
    /// Local filesystem failure (cache or pin-adjacent IO).
    Io(io::Error),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Net(err) => write!(f, "{err}"),
            Self::Repo(err) => write!(f, "{err}"),
            Self::ConfirmationRequired {
                repo_id,
                signing_fingerprints,
                ..
            } => write!(
                f,
                "repo {repo_id} is not pinned yet; confirm a signing key fingerprint ({}) to trust it",
                signing_fingerprints.join(", ")
            ),
            Self::KeyChanged {
                repo_id,
                signing_fingerprints,
                ..
            } => write!(
                f,
                "repo {repo_id} signing keys changed; re-confirm a fingerprint ({}) before trusting the new keys",
                signing_fingerprints.join(", ")
            ),
            Self::RepoIdMismatch { expected, found } => {
                write!(f, "repo id mismatch: cached {expected}, index says {found}")
            }
            Self::ModuleNotFound(id) => {
                write!(
                    f,
                    "module {id} not found for this platform in the repo index"
                )
            }
            Self::Io(err) => write!(f, "io error: {err}"),
        }
    }
}

impl std::error::Error for ClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Net(err) => Some(err),
            Self::Repo(err) => Some(err),
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<NetError> for ClientError {
    fn from(err: NetError) -> Self {
        Self::Net(err)
    }
}

impl From<RepoError> for ClientError {
    fn from(err: RepoError) -> Self {
        Self::Repo(err)
    }
}

impl From<io::Error> for ClientError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Result of a successful index fetch.
#[derive(Debug, Clone)]
pub struct IndexOutcome {
    /// Verified index.
    pub index: Index,
    /// Effective pinned keys that verified it (lifecycle-intersected with
    /// the index). Pass these to asset verification / install.
    pub pinned: Vec<PinnedKey>,
    /// `false` when the repo answered 304 and the cached index was reused.
    pub updated: bool,
}

/// Repo client generic over its transport (scripted in tests, ureq in prod).
#[derive(Debug)]
pub struct RepoClient<T: Transport> {
    transport: T,
    timeout: Duration,
    max_index_bytes: u64,
    max_sig_bytes: u64,
    max_redirects: u32,
}

impl<T: Transport> RepoClient<T> {
    /// Client with default timeout and size bounds.
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            timeout: DEFAULT_TIMEOUT,
            max_index_bytes: MAX_INDEX_BYTES,
            max_sig_bytes: MAX_SIG_BYTES,
            max_redirects: DEFAULT_MAX_REDIRECTS,
        }
    }

    /// Override timeout, index/signature size bounds, and redirect limit.
    pub fn with_limits(
        mut self,
        timeout: Duration,
        max_index_bytes: u64,
        max_sig_bytes: u64,
        max_redirects: u32,
    ) -> Self {
        self.timeout = timeout;
        self.max_index_bytes = max_index_bytes;
        self.max_sig_bytes = max_sig_bytes;
        self.max_redirects = max_redirects;
        self
    }

    /// Borrow the transport.
    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Fetch, verify, and cache the index at `base_url` (an `https://` repo
    /// base such as `https://modules.example.com`).
    ///
    /// Sends `If-None-Match` with the cached ETag when available; a 304
    /// re-verifies and returns the cached last-good index. On 200 the index
    /// and its detached signature are fetched, verified against pinned (or
    /// candidate, pending confirmation) keys, and persisted with the new
    /// `sequence` for the next fetch's rollback check.
    pub fn fetch_index(
        &self,
        base_url: &str,
        pins: &PinStore,
        cache: &RepoCacheStore,
        now_unix: u64,
    ) -> Result<IndexOutcome, ClientError> {
        let base = base_url.trim().trim_end_matches('/');
        let host = https_host(base)?;
        let allowed = vec![host];
        let cached = cache.entry_for_url(base)?;
        let min_sequence = cached.as_ref().map(|(_, entry)| entry.sequence);
        let mut headers = Vec::new();
        if let Some((_, entry)) = &cached
            && let Some(etag) = &entry.etag
        {
            headers.push(("If-None-Match".to_owned(), etag.clone()));
        }

        let index_url = format!("{base}/index.json");
        let response = fetch_get(
            &self.transport,
            &index_url,
            &headers,
            self.timeout,
            self.max_index_bytes,
            &allowed,
            self.max_redirects,
        )?;

        if response.status == 304 {
            let Some((repo_id, _)) = cached else {
                return Err(ClientError::Net(NetError::HttpStatus(304)));
            };
            let Some(cached_index) = cache.load_cached(&repo_id)? else {
                return Err(ClientError::Net(NetError::HttpStatus(304)));
            };
            let (index, pinned) = verify_fetched_index(
                &cached_index.index_bytes,
                &cached_index.sig_bytes,
                pins,
                min_sequence,
                Some(&repo_id),
                now_unix,
            )?;
            return Ok(IndexOutcome {
                index,
                pinned,
                updated: false,
            });
        }
        if response.status != 200 {
            return Err(ClientError::Net(NetError::HttpStatus(response.status)));
        }

        let sig_url = format!("{base}/index.json.sig");
        let sig_response = fetch_get(
            &self.transport,
            &sig_url,
            &[],
            self.timeout,
            self.max_sig_bytes,
            &allowed,
            self.max_redirects,
        )?;
        if sig_response.status != 200 {
            return Err(ClientError::Net(NetError::HttpStatus(sig_response.status)));
        }

        let etag = response.header("etag").map(ToOwned::to_owned);
        let expected = cached.as_ref().map(|(repo_id, _)| repo_id.clone());
        let (index, pinned) = verify_fetched_index(
            &response.body,
            &sig_response.body,
            pins,
            min_sequence,
            expected.as_deref(),
            now_unix,
        )?;
        cache.record(
            &index.repo.id,
            base,
            index.sequence,
            etag,
            &response.body,
            &sig_response.body,
        )?;
        Ok(IndexOutcome {
            index,
            pinned,
            updated: true,
        })
    }

    /// Download one asset (primary URL, then `mirrors` in order), enforcing
    /// https + the signed index's host allowlist, the declared size bound,
    /// SHA-256, and the per-asset signature. A candidate that fails any
    /// check is skipped; the last failure is returned if all fail.
    pub fn fetch_asset(
        &self,
        asset: &Asset,
        index: &Index,
        pinned: &[PinnedKey],
        now_unix: u64,
    ) -> Result<Vec<u8>, ClientError> {
        if asset.size == 0 || asset.size > crate::MAX_ASSET_SIZE {
            return Err(ClientError::Repo(RepoError::Malformed("asset.size")));
        }
        let primary_host = https_host(&asset.url)?;
        let mut allowed = vec![primary_host];
        if let Ok(repo_host) = https_host(&index.repo.url)
            && !allowed.iter().any(|host| host == &repo_host)
        {
            allowed.push(repo_host);
        }
        for mirror in &asset.mirrors {
            if let Ok(host) = https_host(mirror)
                && !allowed.iter().any(|known| known == &host)
            {
                allowed.push(host);
            }
        }
        let mut candidates = vec![asset.url.as_str()];
        candidates.extend(asset.mirrors.iter().map(String::as_str));

        let mut last_error: Option<ClientError> = None;
        for url in candidates {
            if https_host(url).is_err() {
                continue; // unusable mirror entry; primary already validated
            }
            let response = match fetch_get(
                &self.transport,
                url,
                &[],
                self.timeout,
                asset.size,
                &allowed,
                self.max_redirects,
            ) {
                Ok(response) => response,
                Err(err) => {
                    last_error = Some(ClientError::Net(err));
                    continue;
                }
            };
            if response.status != 200 {
                last_error = Some(ClientError::Net(NetError::HttpStatus(response.status)));
                continue;
            }
            if let Err(err) = verify_asset(&response.body, &asset.sha256, asset.size) {
                last_error = Some(ClientError::Repo(err));
                continue;
            }
            if let Err(err) = verify_asset_signature(&response.body, asset, pinned, now_unix) {
                last_error = Some(ClientError::Repo(err));
                continue;
            }
            return Ok(response.body);
        }
        Err(last_error.unwrap_or_else(|| {
            ClientError::Net(NetError::Transport("no usable asset url".to_owned()))
        }))
    }

    /// Fetch the index, pick the newest non-revoked entry for `module_id`
    /// with an asset for this platform, download it, and install it into
    /// `dest_root` (the user module store) via [`install_archive`].
    pub fn fetch_and_install(
        &self,
        base_url: &str,
        module_id: &str,
        pins: &PinStore,
        cache: &RepoCacheStore,
        dest_root: &Path,
        now_unix: u64,
    ) -> Result<Installed, ClientError> {
        let outcome = self.fetch_index(base_url, pins, cache, now_unix)?;
        let (os, arch) = current_os_arch();
        let Some(entry) = best_entry(&outcome.index, module_id, os, arch) else {
            return Err(ClientError::ModuleNotFound(module_id.to_owned()));
        };
        let Some(asset) = select_asset(entry, os, arch) else {
            return Err(ClientError::ModuleNotFound(module_id.to_owned()));
        };
        let bytes = self.fetch_asset(asset, &outcome.index, &outcome.pinned, now_unix)?;
        Ok(install_archive(
            &bytes,
            entry,
            asset,
            &outcome.index,
            &outcome.pinned,
            dest_root,
            now_unix,
        )?)
    }
}

/// The asset of `entry` built for `os`/`arch`, if any.
#[must_use]
pub fn select_asset<'a>(entry: &'a ModuleEntry, os: &str, arch: &str) -> Option<&'a Asset> {
    entry
        .assets
        .iter()
        .find(|asset| asset.os == os && asset.arch == arch)
}

/// This build's `(os, arch)` in index vocabulary (`linux`/`windows`/
/// `macos`, `x86_64`/`aarch64`).
#[must_use]
pub const fn current_os_arch() -> (&'static str, &'static str) {
    (std::env::consts::OS, std::env::consts::ARCH)
}

/// Newest non-revoked entry for `module_id` that has a `os`/`arch` asset.
fn best_entry<'a>(
    index: &'a Index,
    module_id: &str,
    os: &str,
    arch: &str,
) -> Option<&'a ModuleEntry> {
    index
        .modules
        .iter()
        .filter(|module| {
            module.id == module_id
                && is_revoked(index, &module.id, &module.version).is_none()
                && select_asset(module, os, arch).is_some()
        })
        .max_by_key(|module| {
            semver::Version::parse(&module.version).unwrap_or(semver::Version::new(0, 0, 0))
        })
}

/// Verify fetched index bytes against the correct key set for this repo.
///
/// Order: pinned keys (lifecycle-intersected with the index's `keys[]`)
/// first; if that fails, the candidate keys from `keys[]` — which can only
/// succeed for a self-signed index, and then only yields confirmation /
/// key-changed errors or a re-verification under the authoritative pins.
fn verify_fetched_index(
    bytes: &[u8],
    sig_bytes: &[u8],
    pins: &PinStore,
    min_sequence: Option<u64>,
    expected_repo_id: Option<&str>,
    now_unix: u64,
) -> Result<(Index, Vec<PinnedKey>), ClientError> {
    let preview: Option<Index> = serde_json::from_slice(bytes).ok();
    let mut signatures = parse_sig_bytes(sig_bytes);
    if let Some(index) = &preview {
        for signature in &index.signatures {
            if let Ok(detached) = signature.to_detached()
                && !signatures.iter().any(|known| known == &detached)
            {
                signatures.push(detached);
            }
        }
    }
    let candidates: Vec<PinnedKey> = preview
        .as_ref()
        .map(|index| {
            index
                .keys
                .iter()
                .filter_map(|entry| entry.to_pinned().ok())
                .collect()
        })
        .unwrap_or_default();
    let preview_repo_id = preview
        .as_ref()
        .map(|index| index.repo.id.trim().to_owned())
        .filter(|id| !id.is_empty());

    let mut last_error: Option<RepoError> = None;
    if let Some(repo_id) = &preview_repo_id
        && let Some(authoritative) = pins.keys_for(repo_id)
    {
        let effective = overlay_lifecycle(authoritative, preview.as_ref());
        match verify_index(bytes, &signatures, &effective, now_unix, min_sequence) {
            Ok(index) => {
                check_expected_repo(&index, expected_repo_id)?;
                return Ok((index, effective));
            }
            Err(err) => last_error = Some(err),
        }
    }

    match verify_index(bytes, &signatures, &candidates, now_unix, min_sequence) {
        Ok(index) => {
            let signing_ids: Vec<String> = signatures
                .iter()
                .map(|sig| sig.key_id.clone())
                .filter(|id| candidates.iter().any(|key| &key.id == id))
                .collect();
            let authoritative = pin_confirmed(pins, &index.repo.id, &candidates, &signing_ids)?;
            let effective = overlay_lifecycle(authoritative, preview.as_ref());
            let index = verify_index(bytes, &signatures, &effective, now_unix, min_sequence)?;
            check_expected_repo(&index, expected_repo_id)?;
            Ok((index, effective))
        }
        Err(err) => Err(ClientError::Repo(last_error.unwrap_or(err))),
    }
}

fn check_expected_repo(index: &Index, expected: Option<&str>) -> Result<(), ClientError> {
    match expected {
        Some(expected) if index.repo.id != expected => Err(ClientError::RepoIdMismatch {
            expected: expected.to_owned(),
            found: index.repo.id.clone(),
        }),
        _ => Ok(()),
    }
}

/// Intersect each pinned key with the lifecycle the signed index claims in
/// `keys[]`: revoked wins, `not_before` takes the max, `not_after` the min.
/// A listed key whose lifecycle cannot be parsed is revoked (fail closed).
/// Keys the index does not list keep their pinned lifecycle unchanged.
fn overlay_lifecycle(keys: Vec<PinnedKey>, preview: Option<&Index>) -> Vec<PinnedKey> {
    let Some(preview) = preview else {
        return keys;
    };
    keys.into_iter()
        .map(|mut key| {
            if let Some(entry) = preview.keys.iter().find(|entry| entry.id == key.id) {
                match entry.to_pinned() {
                    Ok(listed) => {
                        key.revoked |= listed.revoked;
                        key.not_before = match (key.not_before, listed.not_before) {
                            (Some(a), Some(b)) => Some(a.max(b)),
                            (a, b) => a.or(b),
                        };
                        key.not_after = match (key.not_after, listed.not_after) {
                            (Some(a), Some(b)) => Some(a.min(b)),
                            (a, b) => a.or(b),
                        };
                    }
                    Err(_) => key.revoked = true,
                }
            }
            key
        })
        .collect()
}

/// Parse an `index.json.sig` body: one `{"key_id","signature"}` object (the
/// form `tools/repo/sign-index.mjs` writes) or an array of them. Unparseable
/// bodies yield no signatures, which `verify_index` rejects as `UnknownKey`.
fn parse_sig_bytes(bytes: &[u8]) -> Vec<DetachedSig> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Vec::new();
    };
    if let Ok(single) = serde_json::from_str::<Signature>(text) {
        return single
            .to_detached()
            .map(|sig| vec![sig])
            .unwrap_or_default();
    }
    serde_json::from_str::<Vec<Signature>>(text)
        .map(|many| {
            many.iter()
                .filter_map(|signature| signature.to_detached().ok())
                .collect()
        })
        .unwrap_or_default()
}
