# Charlotte CLI

Charlotte ships as one executable. With no arguments (or the explicit `ui`
subcommand) it opens the desktop window. Every other invocation is a CLI
command, handled by `charlotte_core::run` and forwarded by the same binary.

```
charlotte [--modules <dir>]...                     # UI (default)
charlotte ui                                        # same as no arguments
charlotte --list-modules
charlotte --dump [--json]
charlotte --dump-vm                                 # headless view-model dump
charlotte --set <module-id>/<device-id> <key>=<value>
charlotte --probe [--path /dev/hidrawN] [--json] [--feature 0x1004]
charlotte --repo-check <url> [--repo-pin <fingerprint>]
charlotte --install-module <url> <module-id> [--repo-pin <fingerprint>]
charlotte --permissions
charlotte --install-udev [--dry-run]
charlotte --help
```

## Commands

| Command | What it does |
|---|---|
| *no arguments*, `ui` | Starts the Slint window. Default mode. |
| `--list-modules` | Lists discovered modules: id, name, version, ABI, load state, directory. |
| `--dump [--json]` | Prints every module, its devices, settings, caps, and current values. `--json` emits one JSON array. |
| `--dump-vm` | Loads modules without a window and prints the view model: module rows, devices, battery/firmware/conflict, and every rendered setting with its current value. Used to verify discovery and the UI layer headlessly. |
| `--set <module>/<device> <key>=<value>` | Applies one setting and prints the resulting change. The value is parsed as JSON, falling back to a string. |
| `--probe [--path <hidraw>] [--json] [--feature <hex>]` | Read-only HID++ 2.0 probe. Without `--path` it enumerates Logitech HID interfaces. No setting is ever written. |
| `--permissions` | Lists Logitech/Razer hidraw nodes and whether this user can open them. Exit `3` if access is missing. |
| `--install-udev [--dry-run]` | Installs `/etc/udev/rules.d/60-charlotte.rules` through polkit, or prints the `sudo` commands. `--dry-run` prints only the rule. |
| `--repo-check <url> [--repo-pin <fingerprint>]` | Fetches and verifies a module repo index over HTTPS (10 s timeout, bounded body), prints the repo id, sequence, and modules, and caches the verified index for offline listing. Exit `2` on any network, signature, pinning, or rollback failure. |
| `--install-module <url> <module-id> [--repo-pin <fingerprint>]` | Fetches and verifies the repo index, downloads the asset for this platform (mirrors allowed), verifies size/SHA-256/per-asset signature, and installs into the user module store. Existing installs are kept for rollback. |

Repo URLs must be `https://`. For a repo that is not pinned yet (or whose
signing keys changed), the command prints the signing key fingerprints
(installing nothing) and exits `2`; confirm a fingerprint out of band
and re-run with `--repo-pin <fingerprint>` to pin and retry. Pins live in
`<config>/charlotte/pins.json`; the verified index, ETag, and last
`sequence` per repo live in the user module store. See
`docs/REPO-CLIENT.md`.
| `--help`, `-h` | Prints the merged UI + CLI help surface. |

## Discovery flags

`--modules <dir>` applies to both the UI and the CLI.

| Flag | Effect |
|---|---|
| `--modules <dir>` | Discover modules in `<dir>` instead of the host defaults. Repeatable; `--modules=<dir>` is also accepted. |

There is no demo mode and no sample device list. With no modules discovered the
window shows an empty state that names the user module directory; `--modules`
against an empty directory reaches the same state. Discovery is always real.

The flags may appear before or after the command, for example
`charlotte --dump --modules ./modules` and `charlotte --modules ./modules --dump`
are equivalent.

Default discovery order: system modules, user data, `./modules`, then
`CHARLOTTE_MODULE_PATH` (highest priority).

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success. |
| `1` | Usage error: unknown command, missing argument, or rejected flag. |
| `2` | Module, device, or protocol failure; also a failed feature walk. |

Usage errors print the message and a pointer to `charlotte --help` on stderr.
The UI itself exits `1` only for a usage error; a window/runtime failure is
reported by Slint.

## Examples

```sh
# Start the UI with modules from a checkout.
charlotte --modules ./modules

# Headless view model for the same modules.
charlotte --dump-vm --modules ./modules

# What is installed?
charlotte --list-modules

# Full tree, human readable, then machine readable.
charlotte --dump
charlotte --dump --json

# Change one setting on one device.
charlotte --set mock/1 dpi=1600
charlotte --set mock/1 mode='"wave"'

# Read-only HID probe.
charlotte --probe
charlotte --probe --path /dev/hidraw3 --json
charlotte --probe --path /dev/hidraw3 --feature 0x1004
```

## Notes

- The UI is the default. Any command that is not `ui` and does not start with a
  known flag is a usage error (exit `1`).
- `charlotte_core::run` returns the exit code and never calls `process::exit`;
  the binary wrapper is the only place that terminates the process.
- `just dump`, `just vm`, `just modules`, and `just probe` run the same commands
  through `cargo run -p charlotte-app`.
