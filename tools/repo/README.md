# Module repository tooling

Publish and check the signed module index described in
[`docs/MODULE-REPO.md`](../../docs/MODULE-REPO.md), with the layout in
[`docs/module-repo.schema.json`](../../docs/module-repo.schema.json).

Node ESM, standard library only (`node:crypto`, `node:fs`, `node:test`). No
network, no npm packages, no telemetry.

```
tools/repo/
  lib.mjs          shared helpers (base64, Ed25519, TOML subset, hashing)
  keygen.mjs       create a signing keypair
  sign-index.mjs   sign index.json bytes, write index.json.sig
  verify-index.mjs verify index (and a downloaded asset) against pinned keys
  build-index.mjs  scan module.toml files and emit a draft index.json
  test.mjs         node --test suite
```

## Commands

```sh
# 1. Keys (once per rotation; keep the private key offline)
node tools/repo/keygen.mjs --out ~/.keys/charlotte-official-2026.pem
# stdout: base64 of the raw 32-byte public key -> keys[].public_key

# 2. Draft the index from module manifests and built tarballs
node tools/repo/build-index.mjs \
  --modules-dir modules \
  --asset-dir dist \
  --out dist/index.json \
  --repo-id charlotte-official \
  --repo-url https://modules.charlotte.dev \
  --sequence 42

# 3. Sign the exact bytes
node tools/repo/sign-index.mjs \
  --index dist/index.json \
  --key ~/.keys/charlotte-official-2026.pem \
  --key-id official-2026

# 4. Verify before publishing
node tools/repo/verify-index.mjs \
  --index dist/index.json \
  --key official-2026=<base64 public key> \
  --min-sequence 41

# 5. Verify a downloaded asset against index metadata
node tools/repo/verify-index.mjs \
  --index dist/index.json --key official-2026=<base64> \
  --asset demo-module-0.1.0-linux-x86_64.tar.zst \
  --sha256 <64 lowercase hex> --size 812345

# 6. Tests (no network)
node --test tools/repo/test.mjs
```

`verify-index.mjs` exits `0` verified, `1` verification failure, `2` usage
error. Each failure is one line on stderr; there are no stack traces. Pinned
keys are passed as `--key <id>=<base64>`; repeat `--key` for multiple pins.
The signature file defaults to `<index>.sig`; override with `--sig`.

`build-index.mjs` writes `<modules-dir>/index.json` unless `--out` is given.
Only modules with at least one matching
`<asset-dir>/<id>-<version>-<os>-<arch>.tar.zst` are indexed; the rest are
skipped with a warning, so a draft index still validates. `keys` and
`signatures` are empty and `sequence` is a placeholder (`--sequence`, default
`1`): bump it and re-sign before publishing. Asset `signature` fields are
emitted empty; they must be produced over the exact tarball bytes by the release
process. The draft carries `generated` = now and `expires` = now + 7 days.

## Key handling

- The private key never enters the repository, a build artifact, or chat. `keygen`
  writes PKCS#8 PEM with mode `0600` and refuses to overwrite an existing file.
- Publish only the base64 raw public key. The core pins it per repo id in
  `keys[]`, so a mirror cannot substitute a key.
- No key material is derived from, or stored in, `index.json` beyond public keys.
- `sign-index.mjs` refuses to sign if `index.json` already lists the given
  `--key-id` with a different public key than the private key yields.

## Exact-bytes signing rule

`sign-index.mjs` reads `index.json` as a `Buffer`, signs it with Ed25519, and
writes a detached signature. It never parses-then-re-serializes. Any edit after
signing — whitespace, key order, trailing newline — invalidates the signature.
Always re-sign after `build-index.mjs` or any manual edit, and never let a
formatter touch a signed file. Clients verify the raw bytes they fetch.

## Rotation and revocation

Follow [`docs/MODULE-REPO.md`](../../docs/MODULE-REPO.md) §4:

- **Rotation:** add the new key to `keys[]` while the old key still signs, sign
  with both, publish, then drop the old key after the transition window. Clients
  accept an index when at least one `keys[]` entry is pinned and every signature
  verifies; `verify-index.mjs` enforces the same rule.
- **Revocation:** set `"revoked": true` on a compromised `keys[]` entry.
  `verify-index.mjs` refuses it even if pinned. Version ranges go in
  `revoked[]` (`{"id": ..., "range": "<0.2.1", "reason": ...}`), which the core
  applies at next start.
- **Rollback:** `sequence` is monotonic per repo id. Publish with an increasing
  value and check with `--min-sequence <last seen>`; a lower value is a rollback
  attack.
- **Expiry:** a past `expires` stops auto-updates, never breaks installed
  modules. `--allow-expired` is for manual inspection only and warns on stderr.

Third-party repos are TOFU: the user confirms the full key fingerprint (SHA-256
of the raw 32-byte key) on first use; a later key change is a hard error until
re-confirmed.
