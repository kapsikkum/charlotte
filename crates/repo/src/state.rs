//! Persisted per-repo fetch state: last verified `sequence`, ETag, and the
//! last-good index bytes (for 304 handling and offline listing).
//!
//! Layout under the store directory (the user module store):
//!
//! ```text
//! repo-state.json                     {"repos": {"<id>": {url, sequence, etag}}}
//! repo-index-<hash16>.json            last verified index bytes for a repo
//! repo-index-<hash16>.json.sig        detached signature file as fetched
//! ```
//!
//! `<hash16>` is the first 16 hex chars of the SHA-256 of the repo id, so
//! hostile repo ids from an index never become path components directly.
//! The state file is written last (temp file + rename) and is the commit
//! point: a crash mid-record leaves either the old state or the new one,
//! never a sequence that runs ahead of the cached index.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::client::ClientError;
use crate::util::sha256_hex;

/// Fetch state recorded for one repo after a verified fetch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoCacheEntry {
    /// Base URL the index was fetched from.
    pub url: String,
    /// Last verified `sequence`; passed as `min_sequence` on the next fetch.
    pub sequence: u64,
    /// Last `ETag` the repo returned for `index.json`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StateFile {
    #[serde(default)]
    repos: BTreeMap<String, RepoCacheEntry>,
}

/// Last-good index bytes and signature file for one repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedIndex {
    /// Exact verified `index.json` bytes.
    pub index_bytes: Vec<u8>,
    /// Exact `index.json.sig` bytes as fetched.
    pub sig_bytes: Vec<u8>,
}

/// File-backed cache store rooted at one directory.
#[derive(Debug, Clone)]
pub struct RepoCacheStore {
    dir: PathBuf,
}

impl RepoCacheStore {
    /// Create a store rooted at `dir` (usually the user module store). The
    /// directory is created lazily by [`Self::record`].
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// State file path.
    pub fn state_path(&self) -> PathBuf {
        self.dir.join("repo-state.json")
    }

    fn index_path(&self, repo_id: &str) -> PathBuf {
        self.dir.join(index_file_name(repo_id, false))
    }

    fn sig_path(&self, repo_id: &str) -> PathBuf {
        self.dir.join(index_file_name(repo_id, true))
    }

    /// Load all recorded repo entries. Missing file means empty store.
    pub fn load(&self) -> Result<BTreeMap<String, RepoCacheEntry>, ClientError> {
        match fs::read(self.state_path()) {
            Ok(bytes) => {
                let file: StateFile = serde_json::from_slice(&bytes)
                    .map_err(|_| ClientError::Repo(crate::RepoError::Json))?;
                Ok(file.repos)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(err) => Err(ClientError::Io(err)),
        }
    }

    /// Entry (with its repo id) previously recorded for base `url`.
    pub fn entry_for_url(
        &self,
        url: &str,
    ) -> Result<Option<(String, RepoCacheEntry)>, ClientError> {
        let base = url.trim_end_matches('/');
        Ok(self
            .load()?
            .into_iter()
            .find(|(_, entry)| entry.url.trim_end_matches('/') == base))
    }

    /// Record a verified fetch: cache the exact index/signature bytes, then
    /// persist `sequence` and `etag` for `repo_id`.
    pub fn record(
        &self,
        repo_id: &str,
        url: &str,
        sequence: u64,
        etag: Option<String>,
        index_bytes: &[u8],
        sig_bytes: &[u8],
    ) -> Result<(), ClientError> {
        fs::create_dir_all(&self.dir)?;
        fs::write(self.index_path(repo_id), index_bytes)?;
        fs::write(self.sig_path(repo_id), sig_bytes)?;
        let mut repos = self.load()?;
        repos.insert(
            repo_id.to_owned(),
            RepoCacheEntry {
                url: url.trim_end_matches('/').to_owned(),
                sequence,
                etag,
            },
        );
        let bytes = serde_json::to_vec_pretty(&StateFile { repos })
            .map_err(|_| ClientError::Repo(crate::RepoError::Json))?;
        write_atomic(&self.state_path(), &bytes)?;
        Ok(())
    }

    /// Last-good `(index bytes, signature bytes)` for `repo_id`, if cached.
    /// Offline listing should still re-verify these before trusting them.
    pub fn load_cached(&self, repo_id: &str) -> Result<Option<CachedIndex>, ClientError> {
        let index = match fs::read(self.index_path(repo_id)) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(ClientError::Io(err)),
        };
        let sig = match fs::read(self.sig_path(repo_id)) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(ClientError::Io(err)),
        };
        Ok(Some(CachedIndex {
            index_bytes: index,
            sig_bytes: sig,
        }))
    }
}

fn index_file_name(repo_id: &str, sig: bool) -> String {
    let digest = sha256_hex(repo_id.as_bytes());
    let stem = format!("repo-index-{}", &digest[..16]);
    if sig {
        format!("{stem}.json.sig")
    } else {
        format!("{stem}.json")
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ClientError> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_extension(format!(
        "json.tmp-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&tmp, bytes)?;
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(first) => {
            // Windows cannot rename over an existing file.
            if path.exists() && fs::remove_file(path).is_ok() {
                fs::rename(&tmp, path).map_err(ClientError::Io)
            } else {
                let _ = fs::remove_file(&tmp);
                Err(ClientError::Io(first))
            }
        }
    }
}
