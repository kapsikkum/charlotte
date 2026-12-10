# Repo client (`charlotte-repo`)

`crates/repo` is the verification and installation half of the module update
protocol described in `docs/MODULE-REPO.md`. It is a pure library:

- no HTTP, no DNS, no sockets;
- no threads, no async runtime;
- no `unsafe` (`#![forbid(unsafe_code)]`).

The core downloads bytes and passes them in. This crate decides whether the
index is trustworthy, whether the asset bytes match, whether a version is
revoked, and whether an archive can be installed without escaping the module
store. Everything else (fetching, mirrors, pinning UX, consent, launching the
module) belongs to the core.

## API

```rust
verify_index(bytes, signatures, pinned, now_unix, min_sequence) -> Result<Index, RepoError>
verify_asset(bytes, expected_sha256, expected_size)         -> Result<(), RepoError>
verify_asset_signature(bytes, &Asset, pinned)               -> Result<(), RepoError>
is_revoked(&Index, module_id, version)                      -> Option<&Revocation>
install_archive(archive, entry, asset, pinned, dest_root, now_unix)
                                                            -> Result<Installed, RepoError>
```

Types: `Index`, `Repo`, `Core`, `KeyEntry`, `Signature`, `ModuleEntry`, `Asset`,
`Provenance`, `Revocation`, `DetachedSig`, `PinnedKey`, `Installed`,
`RepoError`. Index structs ignore unknown fields, so a repo can add fields
without breaking older clients. They carry no validation; the functions do.

`Signature`/`KeyEntry` have `to_detached()`/`to_pinned()` for converting the
base64 forms in `index.json` into the typed forms the verifier takes. The core
should normally pin keys from its own store and never blindly trust `keys[]`.

## Index verification order

`verify_index` runs these checks, and stops at the first failure:

1. **Signature first.** Iterate the supplied detached signatures. A signature
   counts when its `key_id` matches a pinned key id and the Ed25519 signature
   verifies over the exact `index.json` bytes. At least one must verify.
   - Signatures by unknown ids are ignored.
   - If a pinned id signed but nothing verified: `BadSignature`.
   - If no supplied signature has a pinned id: `UnknownKey`.
2. **Parse.** JSON parse failure is `Json`. This happens after signature
   verification because the bytes are attacker-controlled.
3. **Schema.** `schema_version == 1`, else `Schema`.
4. **Repo identity.** `repo.id` must be non-empty (`Malformed("repo.id")`).
   The caller must also compare it to the pinned repo id; this function cannot
   know which id the core expected.
5. **Expiry.** `expires` must parse as RFC 3339 (`Malformed("expires")`) and
   `now_unix < expires` (`Expired { expires }`). A stale index disables
   auto-update only; installed modules keep running.
6. **Rollback.** When `min_sequence` is supplied, `sequence >= min_sequence`
   (`Rollback { found, minimum }`).
7. **Asset metadata.** Every asset needs a 64-character lowercase hex `sha256`
   and a `size` in `1..=134217728`. Bad values are `Malformed("asset.sha256")`
   or `Malformed("asset.size")`. This rejects a signed-but-broken index before
   any download starts.

Timestamp parsing supports `YYYY-MM-DDTHH:MM:SSZ`, explicit `+00:00`, other
`±HH:MM` offsets, and fractional seconds. It rejects missing offsets and
impossible dates. No `time`/`chrono` dependency is used.

`now_unix` must come from the core's clock, not from the index.

## Asset verification

Assets are independently signed. The core calls, in this order:

1. `verify_asset(downloaded, asset.sha256, asset.size)`
   - wrong length -> `SizeMismatch` (usually a truncated download);
   - right length, wrong digest -> `HashMismatch` (tampering or corruption).
2. `verify_asset_signature(downloaded, asset, pinned)`
   - empty `Asset.signature` -> `MissingSignature`;
   - bad base64, tampered bytes, or a key outside the pinned set ->
     `BadAssetSignature`.

`Asset` carries no key id, so the signature is accepted when any key pinned for
this repo verifies it. Callers with several repos must pass only that repo's
keys. This is what lets a mirror serve alternate bytes: the hash alone would
still fail unless the mirror could also change the signed index, but the spec
requires per-asset signatures and we enforce them.

`install_archive` runs both checks itself before it creates any staging
directory, so a caller cannot accidentally install unverified bytes. The
end-to-end order is:

```
index signature -> schema -> expiry -> sequence
-> asset size -> asset sha256 -> asset signature
-> archive guards -> module.toml -> activate
```

Wrong index signature stays `BadSignature`; wrong asset signature is
`BadAssetSignature`.

## Revocation

`is_revoked(index, id, version)` matches semver ranges with `semver::VersionReq`:

- `<0.2.1`
- `=0.1.4`
- `>=1.0.0, <1.1.0`

It returns the first matching `Revocation` so the core can show `reason`.
Invalid version strings and invalid ranges match nothing. Schema validation in
the core should reject malformed ranges; a typo must not silently disable a
module.

A revoked installed version is not deleted by this crate. The core disables it
at next start, shows the reason, and offers an update.

## Archive guards

`install_archive` verifies the payload (size, SHA-256, Ed25519 signature) before
the staging directory exists, then treats the archive as hostile:

- **Format.** A zstd frame is detected by its magic (`28 B5 2F FD`) and decoded;
  anything else is treated as a plain tar. This is the "try zstd, fall back to
  tar" rule: a file that starts with the zstd magic but fails to decode is
  rejected as `Archive`, not retried as tar. A decoded tar stream is capped at
  64 MiB + 16 MiB (payload cap plus headers/padding).
- **Entry count.** At most 4096 entries.
- **Entry type.** Regular files and directories only. Symlinks, hardlinks,
  devices, FIFOs, and special headers are rejected.
- **Paths.** Absolute paths, `..`, Windows prefixes/roots, and backslashes in
  names are rejected before extraction. `unpack_in` does its own traversal
  check as a second line of defence.
- **Size.** Sum of declared entry sizes is capped at 64 MiB. The cap is checked
  while iterating, before each entry is written.
- **Manifest.** The archive must contain `module.toml` at its root. TOML parse
  errors are `Toml`. `id`, `version`, and `abi` must exactly match the index
  entry, else `Mismatch`. Unknown manifest fields are allowed.

The archive is never trusted for its own identity: the expected id/version/abi
come from the already-verified index entry.

## Staging, activation, rollback

```
<dest_root>/
  .staging/<id>-<version>-<pid>/     extraction
  <id>/
    state.json                       {"active": "...", "previous": "..."}
    <old-version>/                   kept for rollback
    <new-version>/                   moved from staging
```

1. Verify asset `size`, then SHA-256, then `Asset.signature` against the pinned
   keys. No staging directory exists yet.
2. Validate `id` and `version` as safe path components and semver. This happens
   before touching the filesystem.
3. Create `.staging/<id>-<version>-<pid>` under `dest_root`, removing a stale
   directory with the same name.
4. Extract with the guards above.
5. Validate `module.toml`.
6. Read the current `active` from `<id>/state.json` (missing file means no
   previous version; malformed JSON is `Json`).
7. Move staging to `<id>/<version>/`. A pre-existing directory for the same
   version is first renamed aside, so a reinstall does not lose the old copy.
8. Write `state.json` with `active` and the old `active` as `previous` using a
   temp file plus rename in the same directory.

On any error before activation, staging is removed and `state.json` is not
touched. If moving staging or writing state fails after the old directory was
set aside, the old directory is restored. `state.json` is the commit point; the
core still has to launch the new version, wait for `hello`, and roll back
`state.json` if the module fails to start.

`dest_root` is the writable user module store
(`%LOCALAPPDATA%\charlotte\modules`, `$XDG_DATA_HOME/charlotte/modules`). This
crate never writes the system module directory.

`now_unix` is currently reserved; the state schema stores only `active` and
`previous`.

## Implemented network client (`net.rs`, `client.rs`, `pin.rs`, `state.rs`)

`RepoClient<T: Transport>` runs over an injectable transport (scripted in
tests, blocking `ureq` + rustls in production; redirects disabled at the
agent level so every hop is vetted by the client):

- **Network.** HTTPS GET for `index.json`, `index.json.sig`, and assets;
  10 s timeout; bounded bodies (8 MiB index, 64 KiB signature, declared
  asset size); `https` only — `file:`, plain HTTP, userinfo, and redirect
  targets to other schemes are refused before any request to them is made.
- **ETag and mirrors.** `If-None-Match` from the cached ETag; a 304
  re-verifies and reuses the last-good index. Redirects are followed
  manually (max 5 hops, loop detection) and only to hosts on the allowlist
  (repo host for the index; repo host + asset `url` host + signed
  `mirrors` hosts for assets). Asset candidates are tried in order and
  must each pass size, SHA-256, and per-asset signature.
- **Key pinning.** `PinStore` pins Ed25519 keys per repo id
  (`<config>/charlotte/pins.json`), with an `OFFICIAL_KEYS` compiled-in
  table that wins over the user store when populated (currently empty: no
  official signing key is published in this repo yet). An unpinned or
  key-changed repo returns the candidate keys plus signing-key
  fingerprints (SHA-256 hex of the raw public key, `fingerprint()`) and
  installs nothing until the user confirms one out of band and the caller
  pins + retries. The signed index's `keys[]` lifecycle (`revoked`,
  `not_before`, `not_after`) is intersected with the pinned keys before
  `verify_index` runs, so a key the index itself revokes is refused even
  if the pin store still lists it as valid; nothing is trusted just
  because the index lists it.
- **State.** `RepoCacheStore` persists the last verified `sequence` per
  repo (passed back as `min_sequence`), the ETag, and the last-good index
  bytes + signature file in the user module store, for offline listing.
- **Platform selection.** `select_asset` / `current_os_arch` pick the
  asset matching this build; `fetch_and_install` chooses the newest
  non-revoked entry with such an asset.

## What the core still owns

- **Consent UX.** Showing the fingerprints, provenance, and revocation
  reasons, and collecting the confirmation decision (the CLI does this
  with `--repo-pin`; the Modules screen still needs it).
- **Consent.** Auto-update only modules the user already approved. New modules
  are an explicit user action. Revocation is shown, not silent.
- **Execution.** Launch the module, validate `hello`, prune old versions after
  two good starts, and roll back `state.json` if activation fails.
- **Error display.** Name the file and the reason (`RepoError` Display); do not
  retry with an older index after a verification failure.

## Trust boundary

Trusted (from the core, not the network):

- the pinned key list for a repo id;
- the stored `sequence` value;
- `now_unix`;
- `dest_root`;
- the user's consent decision.

Untrusted (from the network):

- all index bytes, including `keys[]`, `signatures[]`, timestamps, URLs, sizes,
  hashes, module metadata, and revocation ranges until the signature verifies;
- all archive bytes, including tar headers, paths, entry types, and
  `module.toml`.

A successful verification means the bytes match a key the core already trusted.
A successful install means the archive came from a verified index and respected
the extraction guards. Neither means the module code is safe: modules run
natively with user privileges, which is why provenance is displayed and install
requires consent.
