# Module repository and update protocol

Purpose: let the core list, download, verify, install and update device modules
without a store account, a telemetry call, or a vendor service. The index format is
`docs/module-repo.schema.json`.

Constraints that shape it:

- Modules are native code running as the user. A repo compromise must not silently
  become code execution on every user's machine.
- The core, not a module, does all network access. A module never opens a socket.
- Failed verification leaves the installed version untouched.
- Offline users keep every installed module.

## 1. Files

```
<repo>/
  index.json              signed list of modules and assets
  index.json.sig          detached Ed25519 signature over index.json bytes
  <module>/<version>/<module>-<version>-<os>-<arch>.tar.zst
```

`index.json` carries the module list, asset hashes, and revocation ranges. Each
asset is signed independently, so an asset tampered in transit or at rest fails even
if the index is stale.

## 2. Example index

```json
{
  "schema_version": 1,
  "repo": { "id": "charlotte-official", "url": "https://modules.charlotte.dev" },
  "sequence": 42,
  "generated": "2026-12-04T10:00:00Z",
  "expires": "2026-12-11T10:00:00Z",
  "core": { "min": "0.1.0", "abi": [1] },
  "keys": [
    { "id": "official-2026", "algorithm": "ed25519", "public_key": "…" }
  ],
  "signatures": [ { "key_id": "official-2026", "signature": "…" } ],
  "modules": [
    {
      "id": "logitech-hidpp",
      "name": "Logitech HID++",
      "summary": "G-series mice, keyboards, headset lighting and on-device settings.",
      "version": "0.2.1",
      "abi": 1,
      "os": ["windows", "linux"],
      "arch": ["x86_64"],
      "license": "MIT",
      "capabilities": ["dpi", "poll.rate", "lighting.zones", "lighting.matrix", "buttons.remap", "onboard.profiles"],
      "provenance": {
        "cleanroom": true,
        "record": "https://github.com/…/CLEANROOM.md",
        "sources": ["G HUB 2023.10", "LGS 9.02", "HID++ 2.0 notes"],
        "verified_on": ["046d:c099", "046d:c33c", "046d:0a5b"],
        "unverified": ["046d:c092"],
        "vendor_code": false,
        "vendor_dll": false
      },
      "assets": [
        {
          "os": "linux", "arch": "x86_64",
          "url": "https://modules.charlotte.dev/logitech-hidpp/0.2.1/logitech-hidpp-0.2.1-linux-x86_64.tar.zst",
          "size": 812345,
          "sha256": "9f2c…",
          "signature": "…"
        }
      ]
    }
  ],
  "revoked": [
    { "id": "logitech-hidpp", "range": "<0.2.1", "reason": "wrong DPI encoding on G502 X" }
  ]
}
```

## 3. Client flow

1. **Fetch.** `GET index.json` with `If-None-Match`; `GET index.json.sig`. A 304 means
   nothing to do. Timeout is short; failure is not an error state, just "offline".
2. **Verify index.** Check `schema_version`, parse, then verify at least one
   `signatures[]` entry against a key pinned in the core for that repo. Reject on:
   unknown key, bad signature, `sequence` lower than the stored value, `repo.id`
   mismatch, index older than `expires + grace` (warn and stop auto-updating, keep
   installed modules running).
3. **Merge.** Match entries to installed modules by `id`. Compare `version`
   (semver), `abi`, `core.min`, `os`, `arch`. Ignore entries for other platforms.
   Show update state in the Modules screen.
4. **Select asset.** Exact `os`/`arch` match, `size <= 128 MiB`, `url` on the repo's
   host or a listed mirror. Refuse `file:`, loops, and plain HTTP.
5. **Download.** To a temp file beside the module store. Enforce `size`, then
   `sha256`, then the asset `signature`. Any mismatch aborts and deletes the file.
6. **Validate package.** Extract to `modules/.staging/<id>-<version>/` (no path
   traversal, no symlinks, entry count and uncompressed-size caps). Require
   `module.toml` with `id`, `version`, `abi`, `os`, `arch` matching the index.
   Confirm the executable bit on Linux and the `.exe` on Windows.
7. **Activate.** Write `modules/<id>/state.json` with the new version, then rename
   the staging dir into `modules/<id>/<version>/`. The previous version stays until
   the new one loads and answers `hello`. Failure rolls back `state.json`.
8. **Never auto-install a module the user never approved.** Auto-update only applies
   to modules already installed. New modules are one click in the Modules screen.
9. **Revocation.** After merging, any installed module version inside a `revoked`
   range is disabled at next start, with the reason shown and a "update now" action.

## 4. Trust and keys

- The core pins one or more Ed25519 public keys **per repo id**. Official repo keys
  are compiled in; adding a third-party repo requires the user to paste a URL and
  confirm the full fingerprint on first use (TOFU). A later key change for that repo
  is a hard error until the user re-confirms.
- Rotation: a new key enters `keys[]` while the old key still signs. After the
  transition window the old key is removed and the client drops it. A key listed as
  `revoked: true` is refused even if pinned.
- Mirror compromise cannot inject a module: assets carry their own signature.
- Rollback: monotonic `sequence` plus per-module version comparison. A repo cannot
  downgrade a client into an older vulnerable build.
- Freeze: `expires` bounds how long a stale index is trusted for auto-update. It
  never disables installed modules.

## 5. Storage layout

```
<data>/charlotte/modules/
  index.json                  last verified index (cache)
  index.json.sig
  state.json                  { "repos": {...}, "sequence": 42 }
  logitech-hidpp/
    state.json                { "active": "0.2.1", "previous": "0.2.0" }
    0.2.1/
      module.toml
      wireframes/*.svg
      devices/*.toml
      bin/logitech-hidpp      (code modules only)
    0.2.0/                    kept for rollback, pruned after 2 good starts
```

Data dir: `%LOCALAPPDATA%\charlotte\modules` on Windows, `$XDG_DATA_HOME/charlotte/modules`
on Linux. The system module dir (`/usr/lib/charlotte/modules`, `<exe>\modules`) is
never written by the updater.

## 6. What the user sees

- Modules screen: installed version, latest version, status (`loaded`, `update
  available`, `revoked`, `incompatible`, `wrong OS`, `verification failed`), source
  path, provenance link.
- One global switch: "Check for module updates" (default on). One per-repo switch.
- A failed verification names the file and the reason. It does not silently retry
  with an older index.
- No device identifiers, no usage data, no account. Index requests carry only normal
  HTTP headers.

## 7. Threat model summary

| Attack | Mitigation |
|---|---|
| Malicious index | Ed25519 signature, pinned keys, `repo.id` match |
| Tampered asset | SHA-256 + size + per-asset signature |
| Rollback to vulnerable version | Monotonic `sequence`, version comparison, revocation |
| Expired/frozen index | `expires`, warn, no auto-update |
| Key compromise | Rotation window, `revoked` flag, fingerprint re-confirm for third-party repos |
| Zip-slip / archive bomb | No traversal, no symlinks, size and entry caps |
| Native module compromise | Out of scope for the repo: modules are trusted code, shown with provenance and hash; no auto-install of unapproved modules |

## 8. Open decisions

- D9: auto-update installed modules by default, or only notify. Recommendation:
  notify by default; auto-apply for the official repo is a per-install toggle.
- Repo hosting: static files behind a CDN is enough. No API, no auth.
