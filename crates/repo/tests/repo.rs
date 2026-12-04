use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ed25519_dalek::{Signer, SigningKey};
use rand_core::OsRng;
use serde_json::{Value, json};

use charlotte_repo::{
    Asset, DetachedSig, Index, ModuleEntry, PinnedKey, RepoError, base64_encode, install_archive,
    is_revoked, parse_rfc3339, sha256_hex, verify_asset, verify_asset_signature, verify_index,
};

const KEY_ID: &str = "official-2026";
const EXPIRES: &str = "2026-12-11T10:00:00Z";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "charlotte-repo-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn keypair() -> (SigningKey, PinnedKey) {
    let signing = SigningKey::generate(&mut OsRng);
    let pinned = PinnedKey::new(KEY_ID, signing.verifying_key().to_bytes());
    (signing, pinned)
}

fn detached(signing: &SigningKey, bytes: &[u8]) -> DetachedSig {
    DetachedSig::new(KEY_ID, signing.sign(bytes).to_bytes())
}

fn base_index(sequence: u64, modules: Value, revoked: Value) -> Value {
    json!({
        "schema_version": 1,
        "repo": { "id": "charlotte-official", "url": "https://modules.charlotte.dev" },
        "sequence": sequence,
        "generated": "2026-12-04T10:00:00Z",
        "expires": EXPIRES,
        "core": { "min": "0.1.0", "abi": [1] },
        "keys": [{
            "id": "official-2026",
            "algorithm": "ed25519",
            "public_key": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
        }],
        "signatures": [],
        "modules": modules,
        "revoked": revoked
    })
}

fn signed(value: &Value, signing: &SigningKey) -> (Vec<u8>, DetachedSig) {
    let bytes = serde_json::to_vec(value).unwrap();
    let signature = detached(signing, &bytes);
    (bytes, signature)
}

fn valid_now() -> u64 {
    parse_rfc3339("2026-12-04T10:00:00Z").unwrap()
}

#[test]
fn signed_index_verifies() {
    let (signing, pinned) = keypair();
    let value = base_index(42, json!([]), json!([]));
    let (bytes, signature) = signed(&value, &signing);

    let index = verify_index(&bytes, &[signature], &[pinned], valid_now(), None).unwrap();
    assert_eq!(index.schema_version, 1);
    assert_eq!(index.repo.id, "charlotte-official");
    assert_eq!(index.sequence, 42);
}

#[test]
fn tampered_byte_fails() {
    let (signing, pinned) = keypair();
    let value = base_index(42, json!([]), json!([]));
    let (bytes, signature) = signed(&value, &signing);

    let mut tampered = bytes.clone();
    tampered[0] ^= 0x01;
    assert!(matches!(
        verify_index(&tampered, &[signature], &[pinned], valid_now(), None),
        Err(RepoError::BadSignature)
    ));
}

#[test]
fn unknown_key_id_fails() {
    let (signing, pinned) = keypair();
    let value = base_index(42, json!([]), json!([]));
    let (bytes, signature) = signed(&value, &signing);
    let stranger = PinnedKey::new("someone-else", pinned.public_key);

    assert!(matches!(
        verify_index(&bytes, &[signature], &[stranger], valid_now(), None),
        Err(RepoError::UnknownKey)
    ));
}

#[test]
fn pinned_id_with_wrong_key_fails() {
    let (signing, _) = keypair();
    let (other, _) = keypair();
    let value = base_index(42, json!([]), json!([]));
    let (bytes, signature) = signed(&value, &signing);

    assert!(matches!(
        verify_index(
            &bytes,
            &[signature],
            &[PinnedKey::new(KEY_ID, other.verifying_key().to_bytes())],
            valid_now(),
            None
        ),
        Err(RepoError::BadSignature)
    ));
}

#[test]
fn expired_index_fails() {
    let (signing, pinned) = keypair();
    let value = base_index(42, json!([]), json!([]));
    let (bytes, signature) = signed(&value, &signing);
    let expires = parse_rfc3339(EXPIRES).unwrap();

    assert!(matches!(
        verify_index(&bytes, &[signature], &[pinned], expires, None),
        Err(RepoError::Expired { expires: at }) if at == expires
    ));
}

#[test]
fn sequence_rollback_fails() {
    let (signing, pinned) = keypair();
    let value = base_index(42, json!([]), json!([]));
    let (bytes, signature) = signed(&value, &signing);

    assert!(matches!(
        verify_index(&bytes, &[signature], &[pinned], valid_now(), Some(43)),
        Err(RepoError::Rollback {
            found: 42,
            minimum: 43
        })
    ));
    let (signing, pinned) = keypair();
    let (bytes, signature) = signed(&value, &signing);
    assert!(verify_index(&bytes, &[signature], &[pinned], valid_now(), Some(42)).is_ok());
}

#[test]
fn wrong_schema_fails() {
    let (signing, pinned) = keypair();
    let mut value = base_index(42, json!([]), json!([]));
    value["schema_version"] = json!(2);
    let (bytes, signature) = signed(&value, &signing);

    assert!(matches!(
        verify_index(&bytes, &[signature], &[pinned], valid_now(), None),
        Err(RepoError::Schema)
    ));
}

#[test]
fn empty_repo_id_fails() {
    let (signing, pinned) = keypair();
    let mut value = base_index(42, json!([]), json!([]));
    value["repo"]["id"] = json!("");
    let (bytes, signature) = signed(&value, &signing);

    assert!(matches!(
        verify_index(&bytes, &[signature], &[pinned], valid_now(), None),
        Err(RepoError::Malformed("repo.id"))
    ));
}

#[test]
fn asset_metadata_is_validated() {
    let good_sha = sha256_hex(b"hello");

    for (sha, size) in [
        (good_sha.to_uppercase(), 5u64),
        (good_sha.clone(), 0),
        (good_sha.clone(), 134_217_729),
        ("abc".to_string(), 5),
    ] {
        let modules = json!([{
            "id": "demo",
            "name": "Demo",
            "version": "1.0.0",
            "abi": 1,
            "os": ["linux"],
            "arch": ["x86_64"],
            "license": "MIT",
            "provenance": { "cleanroom": true },
            "assets": [{
                "os": "linux",
                "arch": "x86_64",
                "url": "https://modules.charlotte.dev/demo.tar.zst",
                "size": size,
                "sha256": sha,
                "signature": "AAAA"
            }]
        }]);
        let (signing, pinned) = keypair();
        let value = base_index(42, modules, json!([]));
        let (bytes, signature) = signed(&value, &signing);
        let err = verify_index(&bytes, &[signature], &[pinned], valid_now(), None).unwrap_err();
        assert!(
            matches!(
                err,
                RepoError::Malformed("asset.sha256") | RepoError::Malformed("asset.size")
            ),
            "sha={sha} size={size}: {err}"
        );
    }
}

#[test]
fn asset_hash_and_size_mismatch_are_distinct() {
    let bytes = b"hello";
    let digest = sha256_hex(bytes);

    assert!(verify_asset(bytes, &digest, 5).is_ok());
    assert!(matches!(
        verify_asset(bytes, &digest, 4),
        Err(RepoError::SizeMismatch)
    ));
    assert!(matches!(
        verify_asset(bytes, &"0".repeat(64), 5),
        Err(RepoError::HashMismatch)
    ));
}

#[test]
fn revocation_ranges_match_and_unmatch() {
    let index: Index = serde_json::from_value(base_index(
        1,
        json!([]),
        json!([
            { "id": "alpha", "range": "<0.2.1", "reason": "dpi" },
            { "id": "beta", "range": "=0.1.4" },
            { "id": "gamma", "range": ">=1.0.0, <1.1.0", "reason": "abi" }
        ]),
    ))
    .unwrap();

    assert_eq!(
        is_revoked(&index, "alpha", "0.2.0").and_then(|r| r.reason.as_deref()),
        Some("dpi")
    );
    assert!(is_revoked(&index, "alpha", "0.2.1").is_none());
    assert!(is_revoked(&index, "alpha", "0.1.9").is_some());

    assert!(is_revoked(&index, "beta", "0.1.4").is_some());
    assert!(is_revoked(&index, "beta", "0.1.5").is_none());

    assert!(is_revoked(&index, "gamma", "1.0.5").is_some());
    assert!(is_revoked(&index, "gamma", "1.1.0").is_none());

    assert!(is_revoked(&index, "delta", "0.2.0").is_none());
    assert!(is_revoked(&index, "alpha", "not-semver").is_none());
}

fn module_entry(id: &str, version: &str) -> ModuleEntry {
    ModuleEntry {
        id: id.to_string(),
        name: "Demo".to_string(),
        version: version.to_string(),
        abi: 1,
        os: vec!["linux".to_string()],
        arch: vec!["x86_64".to_string()],
        license: "MIT".to_string(),
        ..ModuleEntry::default()
    }
}

fn manifest(id: &str, version: &str) -> String {
    format!("id = \"{id}\"\nversion = \"{version}\"\nabi = 1\n")
}

fn tar_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, data) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        builder.append_data(&mut header, path, *data).unwrap();
    }
    builder.into_inner().unwrap()
}

fn tar_with_symlink() -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    header.set_mode(0o777);
    builder
        .append_link(&mut header, "escape-link", "/etc/passwd")
        .unwrap();
    builder.into_inner().unwrap()
}

/// The tar builder refuses to emit `..`, so build a normal header and patch the
/// name field by hand. This is exactly what a hostile archive can do.
fn tar_with_raw_name(name: &[u8], data: &[u8]) -> Vec<u8> {
    assert!(name.len() <= 100);
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    builder
        .append_data(&mut header, "placeholder", data)
        .unwrap();
    let mut bytes = builder.into_inner().unwrap();

    bytes[..100].fill(0);
    bytes[..name.len()].copy_from_slice(name);
    bytes[148..156].fill(b' ');
    let sum: u32 = bytes[..512].iter().map(|byte| u32::from(*byte)).sum();
    let checksum = format!("{sum:06o}\0 ");
    bytes[148..156].copy_from_slice(checksum.as_bytes());
    bytes
}

fn staging(dest: &Path, id: &str, version: &str) -> PathBuf {
    dest.join(".staging")
        .join(format!("{id}-{version}-{}", std::process::id()))
}

fn asset_for(archive: &[u8], signing: &SigningKey) -> Asset {
    Asset {
        os: "linux".to_string(),
        arch: "x86_64".to_string(),
        url: "https://modules.charlotte.dev/demo.tar.zst".to_string(),
        size: archive.len() as u64,
        sha256: sha256_hex(archive),
        signature: base64_encode(&signing.sign(archive).to_bytes()),
        ..Asset::default()
    }
}

#[test]
fn installs_zstd_archive_and_records_previous() {
    let temp = TempDir::new();
    let dest = temp.path();
    let id = "demo";
    let old = "0.1.0";
    let new = "0.2.0";

    fs::create_dir_all(dest.join(id).join(old)).unwrap();
    fs::write(
        dest.join(id).join("state.json"),
        r#"{"active":"0.1.0","previous":null}"#,
    )
    .unwrap();

    let tar = tar_with(&[
        ("module.toml", manifest(id, new).as_bytes()),
        ("bin/demo", b"binary"),
    ]);
    let archive = zstd::stream::encode_all(&tar[..], 3).unwrap();
    let (signing, pinned) = keypair();
    let asset = asset_for(&archive, &signing);

    let installed =
        install_archive(&archive, &module_entry(id, new), &asset, &[pinned], dest, 0).unwrap();

    assert_eq!(installed.id, id);
    assert_eq!(installed.version, new);
    assert_eq!(installed.previous.as_deref(), Some(old));
    assert_eq!(installed.path, dest.join(id).join(new));
    assert!(installed.path.join("module.toml").is_file());
    assert!(installed.path.join("bin/demo").is_file());
    assert_eq!(
        fs::read(installed.path.join("bin/demo")).unwrap(),
        b"binary"
    );

    let state: Value =
        serde_json::from_slice(&fs::read(dest.join(id).join("state.json")).unwrap()).unwrap();
    assert_eq!(state["active"], new);
    assert_eq!(state["previous"], old);

    assert!(!staging(dest, id, new).exists());
    assert!(dest.join(id).join(old).is_dir());
}

#[test]
fn plain_tar_fallback_installs() {
    let temp = TempDir::new();
    let id = "plain";
    let version = "1.0.0";
    let tar = tar_with(&[("module.toml", manifest(id, version).as_bytes())]);
    let (signing, pinned) = keypair();
    let asset = asset_for(&tar, &signing);

    let installed = install_archive(
        &tar,
        &module_entry(id, version),
        &asset,
        &[pinned],
        temp.path(),
        0,
    )
    .unwrap();
    assert_eq!(installed.version, version);
    assert!(installed.previous.is_none());
    let state: Value =
        serde_json::from_slice(&fs::read(temp.path().join(id).join("state.json")).unwrap())
            .unwrap();
    assert_eq!(state["active"], version);
    assert!(state["previous"].is_null());
}

#[test]
fn rejects_path_traversal() {
    let temp = TempDir::new();
    let dest = temp.path();
    let id = "evil";
    let version = "1.0.0";
    let tar = tar_with_raw_name(b"../escape", b"pwn");
    let (signing, pinned) = keypair();
    let asset = asset_for(&tar, &signing);

    let err =
        install_archive(&tar, &module_entry(id, version), &asset, &[pinned], dest, 0).unwrap_err();
    assert!(matches!(err, RepoError::Archive("unsafe path")), "{err}");
    assert!(!staging(dest, id, version).exists());
    assert!(!dest.join("escape").exists());
}

#[test]
fn rejects_symlink_entries() {
    let temp = TempDir::new();
    let dest = temp.path();
    let id = "linky";
    let version = "1.0.0";
    let tar = tar_with_symlink();
    let (signing, pinned) = keypair();
    let asset = asset_for(&tar, &signing);

    let err =
        install_archive(&tar, &module_entry(id, version), &asset, &[pinned], dest, 0).unwrap_err();
    assert!(
        matches!(err, RepoError::Archive("unsupported entry type")),
        "{err}"
    );
    assert!(!staging(dest, id, version).exists());
}

#[test]
fn rejects_too_many_entries() {
    let temp = TempDir::new();
    let dest = temp.path();
    let id = "many";
    let version = "1.0.0";

    let mut builder = tar::Builder::new(Vec::new());
    for index in 0..=4096 {
        let mut header = tar::Header::new_gnu();
        header.set_size(0);
        header.set_mode(0o644);
        builder
            .append_data(&mut header, format!("f{index}"), &b""[..])
            .unwrap();
    }
    let tar = builder.into_inner().unwrap();
    let (signing, pinned) = keypair();
    let asset = asset_for(&tar, &signing);

    let err =
        install_archive(&tar, &module_entry(id, version), &asset, &[pinned], dest, 0).unwrap_err();
    assert!(
        matches!(err, RepoError::Archive("too many entries")),
        "{err}"
    );
    assert!(!staging(dest, id, version).exists());
}

#[test]
fn rejects_manifest_mismatch_and_keeps_state() {
    let temp = TempDir::new();
    let dest = temp.path();
    let id = "demo";
    let old = "0.1.0";
    let new = "0.2.0";

    fs::create_dir_all(dest.join(id).join(old)).unwrap();
    let state_path = dest.join(id).join("state.json");
    let original = r#"{"active":"0.1.0","previous":null}"#;
    fs::write(&state_path, original).unwrap();

    let tar = tar_with(&[("module.toml", manifest("other", new).as_bytes())]);
    let (signing, pinned) = keypair();
    let asset = asset_for(&tar, &signing);
    let err =
        install_archive(&tar, &module_entry(id, new), &asset, &[pinned], dest, 0).unwrap_err();

    assert!(matches!(err, RepoError::Mismatch), "{err}");
    assert!(!staging(dest, id, new).exists());
    assert!(!dest.join(id).join(new).exists());
    assert_eq!(fs::read_to_string(&state_path).unwrap(), original);
}

#[test]
fn rejects_missing_manifest() {
    let temp = TempDir::new();
    let id = "demo";
    let version = "1.0.0";
    let tar = tar_with(&[("README.md", b"no manifest")]);
    let (signing, pinned) = keypair();
    let asset = asset_for(&tar, &signing);

    let err = install_archive(
        &tar,
        &module_entry(id, version),
        &asset,
        &[pinned],
        temp.path(),
        0,
    )
    .unwrap_err();
    assert!(
        matches!(err, RepoError::Archive("module.toml missing")),
        "{err}"
    );
    assert!(!staging(temp.path(), id, version).exists());
}

#[test]
fn asset_signature_tamper_and_missing_fail() {
    let (signing, pinned) = keypair();
    let bytes = b"archive bytes";
    let asset = asset_for(bytes, &signing);
    assert!(verify_asset_signature(bytes, &asset, std::slice::from_ref(&pinned)).is_ok());

    let mut tampered = asset.clone();
    tampered.signature = base64_encode(&signing.sign(b"different bytes").to_bytes());
    assert!(matches!(
        verify_asset_signature(bytes, &tampered, std::slice::from_ref(&pinned)),
        Err(RepoError::BadAssetSignature)
    ));

    let mut missing = asset;
    missing.signature.clear();
    assert!(matches!(
        verify_asset_signature(bytes, &missing, &[pinned]),
        Err(RepoError::MissingSignature)
    ));
}

#[test]
fn asset_signed_by_unpinned_key_fails() {
    let (_, pinned) = keypair();
    let (stranger, _) = keypair();
    let bytes = b"archive bytes";
    let asset = asset_for(bytes, &stranger);

    assert!(matches!(
        verify_asset_signature(bytes, &asset, &[pinned]),
        Err(RepoError::BadAssetSignature)
    ));
}

#[test]
fn install_verifies_asset_before_staging() {
    let temp = TempDir::new();
    let dest = temp.path();
    let id = "demo";
    let version = "1.0.0";
    let tar = tar_with(&[("module.toml", manifest(id, version).as_bytes())]);
    let (signing, pinned) = keypair();
    let mut asset = asset_for(&tar, &signing);
    asset.signature = base64_encode(&signing.sign(b"different bytes").to_bytes());

    let err =
        install_archive(&tar, &module_entry(id, version), &asset, &[pinned], dest, 0).unwrap_err();
    assert!(matches!(err, RepoError::BadAssetSignature), "{err}");
    assert!(!staging(dest, id, version).exists());
    assert!(!dest.join(".staging").exists());
    assert!(!dest.join(id).exists());
}
