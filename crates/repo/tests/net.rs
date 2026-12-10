use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use rand_core::OsRng;
use serde_json::{Value, json};

use charlotte_repo::{
    Asset, ClientError, HttpRequest, HttpResponse, Index, ModuleEntry, NetError, PinStore,
    PinnedKey, RepoCacheStore, RepoClient, RepoError, Transport, base64_encode, fingerprint,
    parse_rfc3339, select_asset, sha256_hex, verify_index,
};

const KEY_ID: &str = "official-2026";
const BASE: &str = "https://modules.example.com";
const NOW: &str = "2026-12-04T10:00:00Z";

fn now() -> u64 {
    parse_rfc3339(NOW).unwrap()
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "charlotte-repo-net-{}-{}-{}",
            std::process::id(),
            tag,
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

/// Scripted transport: canned responses keyed by exact URL, request log.
/// No sockets, ever.
#[derive(Default)]
struct Scripted {
    responses: RefCell<HashMap<String, HttpResponse>>,
    requests: RefCell<Vec<HttpRequest>>,
}

impl Scripted {
    fn respond(&self, url: &str, status: u16, body: Vec<u8>) -> &Self {
        self.respond_headers(url, status, body, Vec::new());
        self
    }

    fn respond_headers(
        &self,
        url: &str,
        status: u16,
        body: Vec<u8>,
        headers: Vec<(String, String)>,
    ) {
        self.responses.borrow_mut().insert(
            url.to_owned(),
            HttpResponse {
                status,
                headers,
                body,
                url: url.to_owned(),
            },
        );
    }

    fn requested_urls(&self) -> Vec<String> {
        self.requests
            .borrow()
            .iter()
            .map(|request| request.url.clone())
            .collect()
    }

    fn header_for(&self, url: &str, name: &str) -> Option<String> {
        self.requests
            .borrow()
            .iter()
            .find(|request| request.url == url)
            .and_then(|request| {
                request
                    .headers
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(name))
                    .map(|(_, value)| value.clone())
            })
    }
}

impl Transport for Scripted {
    fn get(&self, request: &HttpRequest) -> Result<HttpResponse, NetError> {
        self.requests.borrow_mut().push(request.clone());
        self.responses
            .borrow()
            .get(&request.url)
            .cloned()
            .ok_or_else(|| NetError::Transport(format!("no scripted response for {}", request.url)))
    }
}

fn keypair() -> (SigningKey, PinnedKey) {
    let signing = SigningKey::generate(&mut OsRng);
    let pinned = PinnedKey::new(KEY_ID, signing.verifying_key().to_bytes());
    (signing, pinned)
}

fn index_value(sequence: u64, modules: Value, keys_extra: Value, pubkey_b64: &str) -> Value {
    let mut key = json!({
        "id": KEY_ID,
        "algorithm": "ed25519",
        "public_key": pubkey_b64,
    });
    key.as_object_mut()
        .unwrap()
        .extend(keys_extra.as_object().unwrap().clone());
    json!({
        "schema_version": 1,
        "repo": { "id": "charlotte-official", "url": BASE },
        "sequence": sequence,
        "generated": NOW,
        "expires": "2026-12-11T10:00:00Z",
        "core": { "min": "0.1.0", "abi": [1] },
        "keys": [key],
        "signatures": [],
        "modules": modules,
        "revoked": []
    })
}

fn signed_index(
    signing: &SigningKey,
    pinned: &PinnedKey,
    sequence: u64,
    modules: Value,
) -> (Vec<u8>, Vec<u8>, Value) {
    signed_index_extra(signing, pinned, sequence, modules, json!({}))
}

fn signed_index_extra(
    signing: &SigningKey,
    pinned: &PinnedKey,
    sequence: u64,
    modules: Value,
    keys_extra: Value,
) -> (Vec<u8>, Vec<u8>, Value) {
    let value = index_value(
        sequence,
        modules,
        keys_extra,
        &base64_encode(&pinned.public_key),
    );
    let bytes = serde_json::to_vec(&value).unwrap();
    let sig = signing.sign(&bytes).to_bytes();
    let sig_file = serde_json::to_vec(&json!({
        "key_id": KEY_ID,
        "signature": base64_encode(&sig),
    }))
    .unwrap();
    (bytes, sig_file, value)
}

fn pinned_store(pinned: &PinnedKey) -> PinStore {
    let mut store = PinStore::default();
    store.pin("charlotte-official", vec![pinned.clone()]);
    store
}

fn cache_in(temp: &TempDir) -> RepoCacheStore {
    RepoCacheStore::new(temp.path().join("store"))
}

#[test]
fn fetch_index_verifies_and_persists_then_304_reuses_cache() {
    let temp = TempDir::new("happy");
    let (signing, pinned) = keypair();
    let (bytes, sig_file, _) = signed_index(&signing, &pinned, 42, json!([]));

    let scripted = Scripted::default();
    scripted.respond_headers(
        &format!("{BASE}/index.json"),
        200,
        bytes.clone(),
        vec![("etag".to_owned(), "\"v42\"".to_owned())],
    );
    scripted.respond(&format!("{BASE}/index.json.sig"), 200, sig_file.clone());
    let client = RepoClient::new(scripted);
    let cache = cache_in(&temp);
    let pins = pinned_store(&pinned);

    let outcome = client.fetch_index(BASE, &pins, &cache, now()).unwrap();
    assert!(outcome.updated);
    assert_eq!(outcome.index.sequence, 42);
    assert_eq!(outcome.index.repo.id, "charlotte-official");

    // Persisted: sequence + etag recorded, last-good bytes on disk.
    let recorded = cache.entry_for_url(BASE).unwrap().unwrap();
    assert_eq!(recorded.1.sequence, 42);
    assert_eq!(recorded.1.etag.as_deref(), Some("\"v42\""));
    assert_eq!(
        cache
            .load_cached("charlotte-official")
            .unwrap()
            .unwrap()
            .index_bytes,
        bytes
    );

    // Second fetch: server says 304. If-None-Match must carry the ETag and
    // the signature endpoint must not be hit again.
    let scripted2 = Scripted::default();
    scripted2.respond(&format!("{BASE}/index.json"), 304, Vec::new());
    let client2 = RepoClient::new(scripted2);
    let outcome2 = client2.fetch_index(BASE, &pins, &cache, now()).unwrap();
    assert!(!outcome2.updated);
    assert_eq!(outcome2.index.sequence, 42);
    assert_eq!(
        client2
            .transport()
            .header_for(&format!("{BASE}/index.json"), "If-None-Match")
            .as_deref(),
        Some("\"v42\"")
    );
    assert_eq!(client2.transport().requested_urls().len(), 1);
}

#[test]
fn unpinned_repo_requires_fingerprint_confirmation() {
    let temp = TempDir::new("tofu");
    let (signing, pinned) = keypair();
    let (bytes, sig_file, _) = signed_index(&signing, &pinned, 1, json!([]));
    let scripted = Scripted::default();
    scripted.respond(&format!("{BASE}/index.json"), 200, bytes);
    scripted.respond(&format!("{BASE}/index.json.sig"), 200, sig_file);
    let client = RepoClient::new(scripted);
    let cache = cache_in(&temp);

    let err = client
        .fetch_index(BASE, &PinStore::default(), &cache, now())
        .unwrap_err();
    match err {
        ClientError::ConfirmationRequired {
            repo_id,
            signing_fingerprints,
            ..
        } => {
            assert_eq!(repo_id, "charlotte-official");
            assert_eq!(signing_fingerprints, vec![fingerprint(&pinned.public_key)]);
        }
        other => panic!("expected ConfirmationRequired, got {other:?}"),
    }
    // Nothing persisted before confirmation.
    assert!(cache.entry_for_url(BASE).unwrap().is_none());
}

#[test]
fn changed_signing_key_is_a_hard_error() {
    let temp = TempDir::new("changed");
    let (old_signing, old_pinned) = keypair();
    let (new_signing, new_pinned) = keypair();
    let (bytes, sig_file, _) = signed_index(&new_signing, &new_pinned, 2, json!([]));
    let scripted = Scripted::default();
    scripted.respond(&format!("{BASE}/index.json"), 200, bytes);
    scripted.respond(&format!("{BASE}/index.json.sig"), 200, sig_file);
    let client = RepoClient::new(scripted);
    let cache = cache_in(&temp);

    // The old key is pinned under the same repo/key id.
    let pins = pinned_store(&old_pinned);
    let err = client.fetch_index(BASE, &pins, &cache, now()).unwrap_err();
    match err {
        ClientError::KeyChanged {
            repo_id,
            signing_fingerprints,
            ..
        } => {
            assert_eq!(repo_id, "charlotte-official");
            assert_eq!(
                signing_fingerprints,
                vec![fingerprint(&new_pinned.public_key)]
            );
            assert_ne!(signing_fingerprints[0], fingerprint(&old_pinned.public_key));
        }
        other => panic!("expected KeyChanged, got {other:?}"),
    }
    let _ = old_signing;
}

#[test]
fn bad_signature_fails_and_nothing_is_persisted() {
    let temp = TempDir::new("badsig");
    let (signing, pinned) = keypair();
    let (bytes, _, _) = signed_index(&signing, &pinned, 1, json!([]));
    // Signature over different bytes.
    let wrong_sig = base64_encode(&signing.sign(b"other bytes").to_bytes());
    let sig_file = serde_json::to_vec(&json!({"key_id": KEY_ID, "signature": wrong_sig})).unwrap();
    let scripted = Scripted::default();
    scripted.respond(&format!("{BASE}/index.json"), 200, bytes);
    scripted.respond(&format!("{BASE}/index.json.sig"), 200, sig_file);
    let client = RepoClient::new(scripted);
    let cache = cache_in(&temp);

    let err = client
        .fetch_index(BASE, &pinned_store(&pinned), &cache, now())
        .unwrap_err();
    assert!(
        matches!(err, ClientError::Repo(RepoError::BadSignature)),
        "{err:?}"
    );
    assert!(cache.entry_for_url(BASE).unwrap().is_none());
}

#[test]
fn index_claimed_key_revocation_and_expiry_are_honoured() {
    // Pinned key looks fine in the store, but the signed index lists it as
    // revoked / expired: verification must fail closed.
    for (label, extra) in [
        ("revoked", json!({"revoked": true})),
        ("expired", json!({"not_after": "2026-12-04T10:00:00Z"})),
        ("not-yet", json!({"not_before": "2026-12-05T10:00:00Z"})),
    ] {
        let temp = TempDir::new(label);
        let (signing, pinned) = keypair();
        let (bytes, sig_file, _) = signed_index_extra(&signing, &pinned, 1, json!([]), extra);
        let scripted = Scripted::default();
        scripted.respond(&format!("{BASE}/index.json"), 200, bytes);
        scripted.respond(&format!("{BASE}/index.json.sig"), 200, sig_file);
        let client = RepoClient::new(scripted);
        let cache = cache_in(&temp);
        let err = client
            .fetch_index(BASE, &pinned_store(&pinned), &cache, now())
            .unwrap_err();
        assert!(
            matches!(err, ClientError::Repo(RepoError::UnknownKey)),
            "{label}: {err:?}"
        );
    }
}

#[test]
fn rollback_below_cached_sequence_fails() {
    let temp = TempDir::new("rollback");
    let (signing, pinned) = keypair();
    let cache = cache_in(&temp);
    let pins = pinned_store(&pinned);

    let (bytes42, sig42, _) = signed_index(&signing, &pinned, 42, json!([]));
    let scripted = Scripted::default();
    scripted.respond(&format!("{BASE}/index.json"), 200, bytes42);
    scripted.respond(&format!("{BASE}/index.json.sig"), 200, sig42);
    RepoClient::new(scripted)
        .fetch_index(BASE, &pins, &cache, now())
        .unwrap();

    // A replayed older (but validly signed) index must be rejected.
    let (bytes41, sig41, _) = signed_index(&signing, &pinned, 41, json!([]));
    let scripted2 = Scripted::default();
    scripted2.respond(&format!("{BASE}/index.json"), 200, bytes41);
    scripted2.respond(&format!("{BASE}/index.json.sig"), 200, sig41);
    let err = RepoClient::new(scripted2)
        .fetch_index(BASE, &pins, &cache, now())
        .unwrap_err();
    assert!(
        matches!(
            err,
            ClientError::Repo(RepoError::Rollback {
                found: 41,
                minimum: 42
            })
        ),
        "{err:?}"
    );
}

#[test]
fn plain_http_and_file_urls_are_refused_without_any_request() {
    let temp = TempDir::new("schemes");
    let cache = cache_in(&temp);
    for bad in ["http://modules.example.com", "file:///tmp/repo"] {
        let client = RepoClient::new(Scripted::default());
        let err = client
            .fetch_index(bad, &PinStore::default(), &cache, now())
            .unwrap_err();
        assert!(
            matches!(err, ClientError::Net(NetError::SchemeNotAllowed)),
            "{bad}: {err:?}"
        );
        assert!(client.transport().requested_urls().is_empty(), "{bad}");
    }
}

#[test]
fn redirect_to_http_or_foreign_host_is_rejected() {
    let temp = TempDir::new("redirect");
    let cache = cache_in(&temp);
    for (label, location, expected) in [
        (
            "to-http",
            "http://modules.example.com/index.json",
            NetError::SchemeNotAllowed,
        ),
        (
            "to-foreign",
            "https://evil.example.net/index.json",
            NetError::HostNotAllowed("evil.example.net".to_owned()),
        ),
    ] {
        let scripted = Scripted::default();
        scripted.respond_headers(
            &format!("{BASE}/index.json"),
            302,
            Vec::new(),
            vec![("location".to_owned(), location.to_owned())],
        );
        let client = RepoClient::new(scripted);
        let err = client
            .fetch_index(BASE, &PinStore::default(), &cache, now())
            .unwrap_err();
        assert!(
            matches!(err, ClientError::Net(ref actual) if actual == &expected),
            "{label}: {err:?}"
        );
        // Only the first (allowed) request was made; the target was not fetched.
        assert_eq!(client.transport().requested_urls().len(), 1, "{label}");
    }

    // Same-host redirect is fine and is followed.
    let (signing, pinned) = keypair();
    let (bytes, sig_file, _) = signed_index(&signing, &pinned, 7, json!([]));
    let scripted = Scripted::default();
    scripted.respond_headers(
        &format!("{BASE}/index.json"),
        302,
        Vec::new(),
        vec![("location".to_owned(), format!("{BASE}/moved/index.json"))],
    );
    scripted.respond(&format!("{BASE}/moved/index.json"), 200, bytes);
    scripted.respond(&format!("{BASE}/index.json.sig"), 200, sig_file);
    let client = RepoClient::new(scripted);
    let outcome = client
        .fetch_index(BASE, &pinned_store(&pinned), &cache, now())
        .unwrap();
    assert_eq!(outcome.index.sequence, 7);
}

#[test]
fn oversized_bodies_are_rejected() {
    let temp = TempDir::new("oversized");
    let cache = cache_in(&temp);
    let scripted = Scripted::default();
    scripted.respond(&format!("{BASE}/index.json"), 200, vec![b'x'; 2048]);
    let client = RepoClient::new(scripted).with_limits(Duration::from_secs(1), 512, 512, 5);
    let err = client
        .fetch_index(BASE, &PinStore::default(), &cache, now())
        .unwrap_err();
    assert!(
        matches!(err, ClientError::Net(NetError::BodyTooLarge)),
        "{err:?}"
    );
}

fn asset_for(archive: &[u8], signing: &SigningKey, url: &str, mirrors: Vec<String>) -> Asset {
    Asset {
        os: "linux".to_string(),
        arch: "x86_64".to_string(),
        url: url.to_owned(),
        mirrors,
        size: archive.len() as u64,
        sha256: sha256_hex(archive),
        signature: base64_encode(&signing.sign(archive).to_bytes()),
    }
}

fn index_with_asset(asset: &Asset) -> Index {
    let mut index: Index = serde_json::from_value(json!({
        "schema_version": 1,
        "repo": {"id": "charlotte-official", "url": BASE},
        "sequence": 1,
        "generated": NOW,
        "expires": "2026-12-11T10:00:00Z",
        "keys": [],
        "signatures": [],
        "modules": [],
        "revoked": []
    }))
    .unwrap();
    let mut entry = ModuleEntry {
        id: "demo".to_string(),
        name: "Demo".to_string(),
        version: "1.0.0".to_string(),
        abi: 1,
        os: vec!["linux".to_string()],
        arch: vec!["x86_64".to_string()],
        license: "MIT".to_string(),
        ..ModuleEntry::default()
    };
    entry.assets = vec![asset.clone()];
    index.modules = vec![entry];
    index
}

#[test]
fn asset_download_falls_back_to_mirror_and_verifies() {
    let (signing, pinned) = keypair();
    let archive = b"archive bytes".to_vec();
    let primary = format!("{BASE}/demo/1.0.0/demo.tar.zst");
    let mirror = "https://mirror.example.com/demo.tar.zst".to_string();
    let asset = asset_for(&archive, &signing, &primary, vec![mirror.clone()]);
    let index = index_with_asset(&asset);

    // Primary 500s; mirror serves the genuine bytes.
    let scripted = Scripted::default();
    scripted.respond(&primary, 500, b"boom".to_vec());
    scripted.respond(&mirror, 200, archive.clone());
    let client = RepoClient::new(scripted);
    let bytes = client
        .fetch_asset(&asset, &index, std::slice::from_ref(&pinned), now())
        .unwrap();
    assert_eq!(bytes, archive);

    // Mirror serving tampered bytes fails hash/signature even if primary dies.
    let scripted2 = Scripted::default();
    scripted2.respond(&primary, 500, Vec::new());
    // Same length as the genuine archive, wrong bytes: hash must fail.
    scripted2.respond(&mirror, 200, b"tampered-byte".to_vec());
    let err = RepoClient::new(scripted2)
        .fetch_asset(&asset, &index, &[pinned], now())
        .unwrap_err();
    assert!(
        matches!(
            err,
            ClientError::Repo(RepoError::SizeMismatch | RepoError::HashMismatch)
        ),
        "{err:?}"
    );
}

#[test]
fn platform_asset_selection_matches_os_and_arch() {
    let entry = ModuleEntry {
        assets: vec![
            Asset {
                os: "windows".to_string(),
                arch: "x86_64".to_string(),
                url: "https://x/win".to_string(),
                ..Asset::default()
            },
            Asset {
                os: "linux".to_string(),
                arch: "x86_64".to_string(),
                url: "https://x/linux".to_string(),
                ..Asset::default()
            },
        ],
        ..ModuleEntry::default()
    };
    assert_eq!(
        select_asset(&entry, "linux", "x86_64").unwrap().url,
        "https://x/linux"
    );
    assert!(select_asset(&entry, "macos", "aarch64").is_none());
}

#[test]
fn pin_store_round_trips_through_disk() {
    let temp = TempDir::new("pins");
    let path = temp.path().join("config").join("pins.json");
    let (_, pinned) = keypair();
    let mut store = PinStore::default();
    store.pin("charlotte-official", vec![pinned.clone()]);
    store.save(&path).unwrap();

    let loaded = PinStore::load(&path).unwrap();
    assert_eq!(loaded.keys_for("charlotte-official").unwrap(), vec![pinned]);
    assert!(loaded.keys_for("someone-else").is_none());
    assert!(!loaded.is_official("charlotte-official"));

    // Missing file loads as empty; garbage is an error, not silently dropped.
    assert!(
        PinStore::load(&temp.path().join("nope.json"))
            .unwrap()
            .keys_for("charlotte-official")
            .is_none()
    );
    let bad = temp.path().join("bad.json");
    fs::write(&bad, "not json").unwrap();
    assert!(PinStore::load(&bad).is_err());
}

#[test]
fn fetch_and_install_end_to_end_with_scripted_transport() {
    let temp = TempDir::new("install");
    let dest = temp.path().join("modules");
    let (signing, pinned) = keypair();

    // Build a real (plain tar) module archive.
    let manifest = "id = \"demo\"\nversion = \"1.0.0\"\nabi = 1\n";
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in [
        ("module.toml", manifest.as_bytes()),
        ("bin/demo", b"binary"),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        builder.append_data(&mut header, name, data).unwrap();
    }
    let archive = builder.into_inner().unwrap();

    let asset_url = format!("{BASE}/demo/1.0.0/demo-1.0.0-linux-x86_64.tar.zst");
    let asset = asset_for(&archive, &signing, &asset_url, Vec::new());
    let modules = json!([{
        "id": "demo",
        "name": "Demo",
        "version": "1.0.0",
        "abi": 1,
        "os": ["linux"],
        "arch": ["x86_64"],
        "license": "MIT",
        "provenance": {"cleanroom": true},
        "assets": [{
            "os": "linux",
            "arch": "x86_64",
            "url": asset_url,
            "size": asset.size,
            "sha256": asset.sha256,
            "signature": asset.signature,
        }]
    }]);
    let (bytes, sig_file, value) = signed_index(&signing, &pinned, 3, modules);
    // Sanity: the pure verifier accepts the same index.
    let detached = charlotte_repo::DetachedSig::new(KEY_ID, signing.sign(&bytes).to_bytes());
    assert!(
        verify_index(
            &bytes,
            std::slice::from_ref(&detached),
            std::slice::from_ref(&pinned),
            now(),
            None
        )
        .is_ok()
    );
    let _ = value;

    let scripted = Scripted::default();
    scripted.respond(&format!("{BASE}/index.json"), 200, bytes);
    scripted.respond(&format!("{BASE}/index.json.sig"), 200, sig_file);
    scripted.respond(&asset_url, 200, archive);

    let client = RepoClient::new(scripted);
    let cache = cache_in(&temp);
    let installed = client
        .fetch_and_install(BASE, "demo", &pinned_store(&pinned), &cache, &dest, now())
        .unwrap();
    assert_eq!(installed.id, "demo");
    assert_eq!(installed.version, "1.0.0");
    assert!(installed.path.join("module.toml").is_file());
    assert_eq!(
        fs::read(installed.path.join("bin/demo")).unwrap(),
        b"binary"
    );
    let state: Value =
        serde_json::from_slice(&fs::read(dest.join("demo/state.json")).unwrap()).unwrap();
    assert_eq!(state["active"], "1.0.0");
}
