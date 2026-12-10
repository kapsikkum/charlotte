use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ed25519_dalek::{Signer, SigningKey};
use rand_core::OsRng;
use serde_json::{Value, json};

use charlotte_repo::{
    Asset, DetachedSig, Index, KeyEntry, ModuleEntry, PinnedKey, RepoError, Revocation,
    base64_encode, install_archive, is_revoked, parse_rfc3339, sha256_hex, verify_asset,
    verify_asset_signature, verify_index,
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
            { "id": "gamma", "range": ">=1.0.0, <1.1.0", "reason": "abi" },
            { "id": "pre", "range": ">=1.0.0-alpha, <1.0.0" }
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

    // No '-' in the range: compare the release tuple, prerelease stripped.
    assert!(is_revoked(&index, "alpha", "0.2.0-rc.1").is_some());
    assert!(is_revoked(&index, "alpha", "0.2.1-rc.1").is_none());
    // '-' in the range: match the prerelease version as-is.
    assert!(is_revoked(&index, "pre", "1.0.0-beta").is_some());
    assert!(is_revoked(&index, "pre", "0.9.9").is_none());
}

#[test]
fn key_lifecycle_is_enforced() {
    let (signing, pinned) = keypair();
    let value = base_index(42, json!([]), json!([]));
    let (bytes, signature) = signed(&value, &signing);

    let mut revoked = pinned.clone();
    revoked.revoked = true;
    assert!(matches!(
        verify_index(
            &bytes,
            std::slice::from_ref(&signature),
            &[revoked],
            valid_now(),
            None
        ),
        Err(RepoError::UnknownKey)
    ));

    let mut not_yet = pinned.clone();
    not_yet.not_before = Some(valid_now() + 1);
    assert!(matches!(
        verify_index(
            &bytes,
            std::slice::from_ref(&signature),
            &[not_yet],
            valid_now(),
            None
        ),
        Err(RepoError::UnknownKey)
    ));

    let mut expired = pinned.clone();
    expired.not_after = Some(valid_now());
    assert!(matches!(
        verify_index(
            &bytes,
            std::slice::from_ref(&signature),
            &[expired],
            valid_now(),
            None
        ),
        Err(RepoError::UnknownKey)
    ));

    // Inside the window (inclusive lower bound) still verifies.
    let mut in_window = pinned.clone();
    in_window.not_before = Some(valid_now());
    in_window.not_after = Some(valid_now() + 1);
    assert!(verify_index(&bytes, &[signature], &[in_window], valid_now(), None).is_ok());
}

#[test]
fn key_entry_lifecycle_converts_to_pinned() {
    let (_, pinned) = keypair();
    let entry = KeyEntry {
        id: KEY_ID.to_string(),
        algorithm: "ed25519".to_string(),
        public_key: base64_encode(&pinned.public_key),
        not_before: Some("2026-01-01T00:00:00Z".to_string()),
        not_after: Some("2027-01-01T00:00:00Z".to_string()),
        revoked: true,
    };
    let converted = entry.to_pinned().unwrap();
    assert!(converted.revoked);
    assert_eq!(converted.not_before, parse_rfc3339("2026-01-01T00:00:00Z"));
    assert_eq!(converted.not_after, parse_rfc3339("2027-01-01T00:00:00Z"));

    // Old entries without lifecycle fields parse with open defaults.
    let bare: KeyEntry =
        serde_json::from_value(json!({ "id": KEY_ID, "algorithm": "ed25519", "public_key": base64_encode(&pinned.public_key) }))
            .unwrap();
    let converted = bare.to_pinned().unwrap();
    assert!(!converted.revoked);
    assert_eq!(converted.not_before, None);
    assert_eq!(converted.not_after, None);

    let bad = KeyEntry {
        not_before: Some("not-a-date".to_string()),
        ..entry
    };
    assert!(matches!(
        bad.to_pinned(),
        Err(RepoError::Malformed("key.not_before"))
    ));
}

#[test]
fn malformed_revoked_range_and_module_version_fail() {
    let (signing, pinned) = keypair();
    let value = base_index(
        42,
        json!([]),
        json!([{ "id": "demo", "range": "not a range!!" }]),
    );
    let (bytes, signature) = signed(&value, &signing);
    assert!(matches!(
        verify_index(
            &bytes,
            &[signature],
            std::slice::from_ref(&pinned),
            valid_now(),
            None
        ),
        Err(RepoError::Malformed("revoked.range"))
    ));

    let modules = json!([{
        "id": "demo", "name": "Demo", "version": "not-semver", "abi": 1,
        "os": ["linux"], "arch": ["x86_64"], "license": "MIT",
        "provenance": { "cleanroom": true },
        "assets": [{
            "os": "linux", "arch": "x86_64",
            "url": "https://modules.charlotte.dev/demo.tar.zst",
            "size": 5, "sha256": sha256_hex(b"hello"), "signature": "AAAA"
        }]
    }]);
    let value = base_index(42, modules, json!([]));
    let (bytes, signature) = signed(&value, &signing);
    assert!(matches!(
        verify_index(&bytes, &[signature], &[pinned], valid_now(), None),
        Err(RepoError::Malformed("module.version"))
    ));
}

#[test]
fn asset_signature_key_lifecycle_is_enforced() {
    let (signing, pinned) = keypair();
    let bytes = b"archive bytes";
    let asset = asset_for(bytes, &signing);

    let mut revoked = pinned.clone();
    revoked.revoked = true;
    assert!(matches!(
        verify_asset_signature(bytes, &asset, &[revoked], valid_now()),
        Err(RepoError::BadAssetSignature)
    ));

    let mut expired = pinned;
    expired.not_after = Some(valid_now());
    assert!(matches!(
        verify_asset_signature(bytes, &asset, &[expired], valid_now()),
        Err(RepoError::BadAssetSignature)
    ));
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

/// The staging dir may exist after an install, but must hold nothing.
fn staging_left(dest: &Path) -> bool {
    match fs::read_dir(dest.join(".staging")) {
        Err(_) => false,
        Ok(mut entries) => entries.next().is_some(),
    }
}

fn test_index(entry: &ModuleEntry, asset: &Asset) -> Index {
    let mut listed = entry.clone();
    listed.assets = vec![asset.clone()];
    Index {
        modules: vec![listed],
        ..Index::default()
    }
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
    let entry = module_entry(id, new);
    let index = test_index(&entry, &asset);

    let installed = install_archive(&archive, &entry, &asset, &index, &[pinned], dest, 0).unwrap();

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

    assert!(!staging_left(dest));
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
    let entry = module_entry(id, version);
    let index = test_index(&entry, &asset);

    let installed =
        install_archive(&tar, &entry, &asset, &index, &[pinned], temp.path(), 0).unwrap();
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
    let entry = module_entry(id, version);
    let index = test_index(&entry, &asset);

    let err = install_archive(&tar, &entry, &asset, &index, &[pinned], dest, 0).unwrap_err();
    assert!(matches!(err, RepoError::Archive("unsafe path")), "{err}");
    assert!(!staging_left(dest));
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
    let entry = module_entry(id, version);
    let index = test_index(&entry, &asset);

    let err = install_archive(&tar, &entry, &asset, &index, &[pinned], dest, 0).unwrap_err();
    assert!(
        matches!(err, RepoError::Archive("unsupported entry type")),
        "{err}"
    );
    assert!(!staging_left(dest));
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
    let entry = module_entry(id, version);
    let index = test_index(&entry, &asset);

    let err = install_archive(&tar, &entry, &asset, &index, &[pinned], dest, 0).unwrap_err();
    assert!(
        matches!(err, RepoError::Archive("too many entries")),
        "{err}"
    );
    assert!(!staging_left(dest));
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
    let entry = module_entry(id, new);
    let index = test_index(&entry, &asset);
    let err = install_archive(&tar, &entry, &asset, &index, &[pinned], dest, 0).unwrap_err();

    assert!(matches!(err, RepoError::Mismatch), "{err}");
    assert!(!staging_left(dest));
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
    let entry = module_entry(id, version);
    let index = test_index(&entry, &asset);

    let err = install_archive(&tar, &entry, &asset, &index, &[pinned], temp.path(), 0).unwrap_err();
    assert!(
        matches!(err, RepoError::Archive("module.toml missing")),
        "{err}"
    );
    assert!(!staging_left(temp.path()));
}

#[test]
fn asset_signature_tamper_and_missing_fail() {
    let (signing, pinned) = keypair();
    let bytes = b"archive bytes";
    let asset = asset_for(bytes, &signing);
    assert!(
        verify_asset_signature(bytes, &asset, std::slice::from_ref(&pinned), valid_now()).is_ok()
    );

    let mut tampered = asset.clone();
    tampered.signature = base64_encode(&signing.sign(b"different bytes").to_bytes());
    assert!(matches!(
        verify_asset_signature(bytes, &tampered, std::slice::from_ref(&pinned), valid_now()),
        Err(RepoError::BadAssetSignature)
    ));

    let mut missing = asset;
    missing.signature.clear();
    assert!(matches!(
        verify_asset_signature(bytes, &missing, &[pinned], valid_now()),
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
        verify_asset_signature(bytes, &asset, &[pinned], valid_now()),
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
    let entry = module_entry(id, version);
    let index = test_index(&entry, &asset);

    let err =
        install_archive(&tar, &entry, &asset, &index, &[pinned], dest, valid_now()).unwrap_err();
    assert!(matches!(err, RepoError::BadAssetSignature), "{err}");
    assert!(!staging_left(dest));
    assert!(!dest.join(".staging").exists());
    assert!(!dest.join(id).exists());
}

#[test]
fn install_rejects_unlisted_and_revoked_entries() {
    let temp = TempDir::new();
    let dest = temp.path();
    let id = "demo";
    let version = "1.0.0";
    let tar = tar_with(&[("module.toml", manifest(id, version).as_bytes())]);
    let (signing, pinned) = keypair();
    let asset = asset_for(&tar, &signing);
    let entry = module_entry(id, version);

    let unlisted = Index::default();
    let err = install_archive(
        &tar,
        &entry,
        &asset,
        &unlisted,
        std::slice::from_ref(&pinned),
        dest,
        0,
    )
    .unwrap_err();
    assert!(
        matches!(err, RepoError::Malformed("index.modules")),
        "{err}"
    );
    assert!(!dest.join(id).exists());

    let mut revoked_index = test_index(&entry, &asset);
    revoked_index.revoked = vec![Revocation {
        id: id.to_string(),
        range: "=1.0.0".to_string(),
        reason: None,
    }];
    let err =
        install_archive(&tar, &entry, &asset, &revoked_index, &[pinned], dest, 0).unwrap_err();
    assert!(
        matches!(err, RepoError::Malformed("module.revoked")),
        "{err}"
    );
    assert!(!dest.join(id).exists());
    assert!(!dest.join(".staging").exists());
}

#[test]
fn install_rejects_invalid_active_state() {
    let temp = TempDir::new();
    let dest = temp.path();
    let id = "demo";
    let version = "1.0.0";

    fs::create_dir_all(dest.join(id)).unwrap();
    let state_path = dest.join(id).join("state.json");
    let original = r#"{"active":"../evil","previous":null}"#;
    fs::write(&state_path, original).unwrap();

    let tar = tar_with(&[("module.toml", manifest(id, version).as_bytes())]);
    let (signing, pinned) = keypair();
    let asset = asset_for(&tar, &signing);
    let entry = module_entry(id, version);
    let index = test_index(&entry, &asset);

    let err = install_archive(&tar, &entry, &asset, &index, &[pinned], dest, 0).unwrap_err();
    assert!(matches!(err, RepoError::Malformed("state.active")), "{err}");
    assert!(!staging_left(dest));
    assert!(!dest.join(id).join(version).exists());
    assert_eq!(fs::read_to_string(&state_path).unwrap(), original);
}
