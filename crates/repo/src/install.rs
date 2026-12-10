//! Archive validation and atomic-ish installation into the user module store.

use std::borrow::Cow;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::error::RepoError;
use crate::index::{Asset, Index, ModuleEntry};
use crate::revoke::is_revoked;
use crate::verify::{PinnedKey, verify_asset, verify_asset_signature};

/// Hard cap on archive entries.
pub const MAX_ENTRIES: usize = 4096;
/// Hard cap on extracted file bytes (64 MiB).
pub const MAX_TOTAL_UNCOMPRESSED: u64 = 64 * 1024 * 1024;

/// Zstandard frame magic, little endian as stored.
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
/// Decoded tar stream cap: payload cap plus room for headers and padding.
const MAX_TAR_STREAM: u64 = MAX_TOTAL_UNCOMPRESSED + 16 * 1024 * 1024;

/// Result of a successful install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// Module id.
    pub id: String,
    /// Installed version.
    pub version: String,
    /// `<dest_root>/<id>/<version>`.
    pub path: PathBuf,
    /// Version that was active before this install, if any.
    pub previous: Option<String>,
}

/// Extract, validate and activate one module archive.
///
/// `entry` and `asset` come from a verified index. `pinned` is the same key set
/// used for the index. `dest_root` is the writable user module store, never the
/// system module directory.
///
/// Steps:
/// 1. Require `entry` (id+version) and `asset` (SHA-256) to be listed in
///    `index`, and `entry` not to be revoked there.
/// 2. Verify asset size, SHA-256, then Ed25519 signature over the exact bytes.
/// 3. Validate id/version as safe path components.
/// 4. Extract into `<dest_root>/.staging/<id>-<version>-<unique>` with guards.
/// 5. Require and validate `module.toml` against `entry`.
/// 6. Move staging to `<dest_root>/<id>/<version>/`.
/// 7. Write `<dest_root>/<id>/state.json` via temp file + rename.
///
/// Steps 1-2 happen before any filesystem write. Any failure removes staging
/// and leaves `state.json` untouched. If a previous directory for the same
/// version exists it is put back on failure.
pub fn install_archive(
    archive: &[u8],
    entry: &ModuleEntry,
    asset: &Asset,
    index: &Index,
    pinned: &[PinnedKey],
    dest_root: &Path,
    now_unix: u64,
) -> Result<Installed, RepoError> {
    let listed = index.modules.iter().any(|module| {
        module.id == entry.id
            && module.version == entry.version
            && module
                .assets
                .iter()
                .any(|listed_asset| listed_asset.sha256 == asset.sha256)
    });
    if !listed {
        return Err(RepoError::Malformed("index.modules"));
    }
    if is_revoked(index, &entry.id, &entry.version).is_some() {
        return Err(RepoError::Malformed("module.revoked"));
    }

    verify_asset(archive, &asset.sha256, asset.size)?;
    verify_asset_signature(archive, asset, pinned, now_unix)?;

    if !is_safe_component(&entry.id) {
        return Err(RepoError::Malformed("module.id"));
    }
    if !is_safe_component(&entry.version) || semver::Version::parse(&entry.version).is_err() {
        return Err(RepoError::Malformed("module.version"));
    }

    fs::create_dir_all(dest_root)?;
    let staging_parent = dest_root.join(".staging");
    fs::create_dir_all(&staging_parent)?;
    let staging = staging_parent.join(format!(
        "{}-{}-{}",
        entry.id,
        entry.version,
        unique_suffix()
    ));
    // Unique name; fail rather than remove whatever already sits there.
    fs::create_dir(&staging)?;

    let result = install_into_staging(archive, entry, dest_root, &staging);
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// Unpredictable-ish suffix for staging/backup/temp names within one process:
/// pid, a process-local counter, and wall-clock nanoseconds.
fn unique_suffix() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    format!(
        "{}-{}-{nanos}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

fn install_into_staging(
    archive: &[u8],
    entry: &ModuleEntry,
    dest_root: &Path,
    staging: &Path,
) -> Result<Installed, RepoError> {
    extract(archive, staging)?;

    let manifest = read_manifest(staging)?;
    if manifest.id != entry.id || manifest.version != entry.version || manifest.abi != entry.abi {
        return Err(RepoError::Mismatch);
    }

    let module_root = dest_root.join(&entry.id);
    fs::create_dir_all(&module_root)?;
    let state_path = module_root.join("state.json");
    let previous = read_active(&state_path)?;

    let target = module_root.join(&entry.version);
    let backup = module_root.join(format!(".previous-{}-{}", entry.version, unique_suffix()));
    let had_target = target.exists();
    if had_target {
        fs::rename(&target, &backup)?;
    }

    if let Err(err) = fs::rename(staging, &target) {
        if had_target {
            let _ = fs::rename(&backup, &target);
        }
        return Err(RepoError::Io(err));
    }

    if let Err(err) = write_state(&state_path, &entry.version, previous.as_deref()) {
        let _ = fs::remove_dir_all(&target);
        if had_target {
            let _ = fs::rename(&backup, &target);
        }
        return Err(err);
    }

    if had_target {
        let _ = fs::remove_dir_all(&backup);
    }

    Ok(Installed {
        id: entry.id.clone(),
        version: entry.version.clone(),
        path: target,
        previous,
    })
}

/// `module.toml` subset the installer checks. Unknown fields are allowed.
#[derive(Debug, Deserialize)]
struct ModuleToml {
    id: String,
    version: String,
    abi: u32,
}

fn read_manifest(staging: &Path) -> Result<ModuleToml, RepoError> {
    let path = staging.join("module.toml");
    if !path.is_file() {
        return Err(RepoError::Archive("module.toml missing"));
    }
    let text = fs::read_to_string(path)?;
    Ok(toml::from_str(&text)?)
}

/// Only `active` is read; everything else in the file is ignored.
#[derive(Debug, Deserialize)]
struct StateFile {
    #[serde(default)]
    active: Option<String>,
}

fn read_active(path: &Path) -> Result<Option<String>, RepoError> {
    match fs::read(path) {
        Ok(bytes) => {
            let state: StateFile = serde_json::from_slice(&bytes)?;
            match state.active {
                None => Ok(None),
                Some(active) => {
                    if !is_safe_component(&active) || semver::Version::parse(&active).is_err() {
                        return Err(RepoError::Malformed("state.active"));
                    }
                    Ok(Some(active))
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(RepoError::Io(err)),
    }
}

fn write_state(path: &Path, active: &str, previous: Option<&str>) -> Result<(), RepoError> {
    #[derive(serde::Serialize)]
    struct StateOut<'a> {
        active: &'a str,
        previous: Option<&'a str>,
    }

    let bytes = serde_json::to_vec(&StateOut { active, previous }).map_err(|_| RepoError::Json)?;
    let tmp = path.with_extension(format!("json.tmp-{}", unique_suffix()));
    fs::write(&tmp, bytes)?;

    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(first) => {
            // Windows cannot rename over an existing file; Unix never gets here.
            if path.exists() {
                fs::remove_file(path)?;
                fs::rename(&tmp, path)?;
                Ok(())
            } else {
                let _ = fs::remove_file(&tmp);
                Err(RepoError::Io(first))
            }
        }
    }
}

fn extract(archive: &[u8], staging: &Path) -> Result<(), RepoError> {
    let stream = decode_tar(archive)?;
    let mut tar = tar::Archive::new(std::io::Cursor::new(stream.as_ref()));

    let mut count = 0usize;
    let mut total = 0u64;
    for entry in tar.entries()? {
        let mut entry = entry?;

        count += 1;
        if count > MAX_ENTRIES {
            return Err(RepoError::Archive("too many entries"));
        }

        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            return Err(RepoError::Archive("unsupported entry type"));
        }

        let path = entry.path()?.into_owned();
        if !is_safe_archive_path(&path) {
            return Err(RepoError::Archive("unsafe path"));
        }

        total = total.saturating_add(entry.size());
        if total > MAX_TOTAL_UNCOMPRESSED {
            return Err(RepoError::Archive("archive too large"));
        }

        if !entry.unpack_in(staging)? {
            return Err(RepoError::Archive("unsafe path"));
        }
    }

    Ok(())
}

/// zstd first, plain tar second.
///
/// A zstd frame is identified by its magic. Plain tar never starts with those
/// four bytes in practice, and a frame that starts with them but fails to decode
/// is reported as a bad archive rather than misread as tar.
fn decode_tar(archive: &[u8]) -> Result<Cow<'_, [u8]>, RepoError> {
    if !archive.starts_with(&ZSTD_MAGIC) {
        return Ok(Cow::Borrowed(archive));
    }

    let mut decoder =
        zstd::stream::read::Decoder::new(archive).map_err(|_| RepoError::Archive("zstd"))?;
    let mut decoded = Vec::new();
    decoder
        .by_ref()
        .take(MAX_TAR_STREAM + 1)
        .read_to_end(&mut decoded)
        .map_err(|_| RepoError::Archive("zstd"))?;
    if decoded.len() as u64 > MAX_TAR_STREAM {
        return Err(RepoError::Archive("archive too large"));
    }
    Ok(Cow::Owned(decoded))
}

fn is_safe_archive_path(path: &Path) -> bool {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return false;
    }
    path.components().all(|component| match component {
        Component::Normal(name) => !name.to_string_lossy().contains('\\'),
        Component::CurDir => true,
        Component::ParentDir | Component::RootDir | Component::Prefix(_) => false,
    })
}

fn is_safe_component(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value
            .chars()
            .any(|ch| matches!(ch, '/' | '\\' | ':' | '\0'))
}
