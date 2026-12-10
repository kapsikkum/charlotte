# AGENTS.md

Instructions for anyone — human or agent — changing Charlotte. Read this file
first, then the deeper document for the area you are touching. When this file
and `docs/` disagree, `docs/` wins for wire formats and protocol details; this
file wins for process and design rules.

## What Charlotte is

A single native desktop app that configures gaming peripherals without the
vendor's software. The core knows nothing about vendors. Device support lives in
separate executables (modules) that speak line-delimited JSON over stdio. The UI
renders whatever panels and settings those modules declare; it never branches on
a product name.

## Hard rules

1. **The core stays vendor-neutral.** No vendor names, USB PIDs, feature ids or
   HID payloads in `crates/` (except the generic HID transport itself). Those
   belong in a module. If a change needs a vendor branch in the core, the
   design is wrong.
2. **No placeholders and no dead controls.** Every visible setting must read and
   apply on real hardware, or it must not be shown. A read-only fact is a
   `readout`; an action you cannot verify is omitted.
3. **Never write a value the device has not been verified to accept.** `apply`
   reads the value back from the device and returns what it actually sees, not
   what was requested. On rejection, return a typed error; never clamp silently
   and claim success.
4. **Modules are out of process.** One module cannot crash the app or another
   module. Only protocol JSON goes to stdout; logs go to stderr.
5. **Clean room.** Reading public specifications and other projects' source as a
   protocol reference is allowed; copying code is not. Vendor binaries,
   decompiled output, installers and product photos never enter git. See
   "Reverse engineering" below and each `modules/<id>/CLEANROOM.md`.
6. **The UI is generic.** `crates/app` renders module-declared panels/settings.
   No `if model == …` in the view layer. A module that needs a new widget kind
   proposes a protocol change, not a UI special case.
7. **Licensing.** Core is MIT. A module is an independent work and may carry its
   own licence, but no GPL/ proprietary code may be copied into this repository.
   By contributing you agree your changes are MIT.
8. **Sign commits; push with local git.** Commits are SSH-signed
   (`gpg.format = ssh`, `commit.gpgsign = true`). Push from a local clone over
   SSH (`git@github.com:kapsikkum/charlotte.git`) so signatures survive and
   GitHub shows them Verified. Never push through the GitHub API
   (`push_files` creates unsigned commits). If ssh rejects the user config
   (`Bad owner or permissions`), use
   `GIT_SSH_COMMAND="ssh -F /dev/null -o IdentitiesOnly=yes"`.

## Layout

```
crates/app/          Slint window, the `charlotte` binary, config + apply wiring
crates/core/         CLI (`--dump`, `--set`, `--probe`, `--permissions`, …)
crates/device-core/  types shared with modules (descriptors, values, errors)
crates/module-host/  discovery, spawning, stdio JSON transport
crates/platform/     paths, udev/permission helpers, hotplug, lock, autostart
crates/hid/          hidapi transport
crates/codecs/       Razer command class, HID++ 1.0/2.0 framing and CRC
crates/hidpp/        HID++ 2.0 feature layer + static device descriptors
crates/engine/       config, profiles, rules, history, guards
crates/repo/         signed module index + archive install
modules/<id>/        one module: `module.toml`, `bin/` or `module.py`, tests
modules/mock/        developer fixture, never ships (dev_only)
docs/                protocol, config, permissions, packaging, RE findings
tools/repo/          index build, signing, verification (Node)
tools/trace/         photo → stroke-only SVG
tools/wireframes/    photo → cleaned device wireframe pipeline
design/              logo, wireframe contact sheet (photos are ignored)
packaging/           Linux tarball, Windows portable/Inno, Flatpak, Arch, Nix
```

## Environment and commands

The supported development environment is the Nix flake:

```sh
nix develop
just build            # cargo build --workspace
just test             # cargo test --workspace
just check            # cargo clippy --workspace --all-targets -- -D warnings
just fmt              # cargo fmt --all
just fmt-check
just build-modules    # build module binaries into modules/<id>/bin/
just dump             # load modules and print devices
just probe /dev/hidraw3
```

CI runs the same commands without the `-D warnings` gate on clippy, so run
`just check` locally: it is stricter.

Device access on Linux:

```sh
cargo run -p charlotte-app -- --permissions     # exit 3 if any node is unreadable
cargo run -p charlotte-app -- --install-udev    # polkit prompt, installs the rule
```

Without the rule, `/dev/hidraw*` is root-only. Windows asks for elevation when
the helper runs. Full details: `docs/PERMISSIONS.md`.

Useful module controls:

```sh
CHARLOTTE_MODULE_PATH=/tmp/mymodules just dump   # try a module without installing
CHARLOTTE_DEV_MODULES=1 just dump                # include dev_only modules (mock)
CHARLOTTE_DEBUG=1 just dump                      # module diagnostics on stderr
```

## Tests and CI

- Unit tests must not need hardware. Use a scripted transport (see
  `crates/hidpp/tests/device.rs`) and synthetic frames built from the spec.
- Codec tests pin framing, CRC, byte order and error bytes. Feature tests pin the
  request/response layout. Module tests pin descriptor probing and `apply`
  read-back.
- CI jobs: `test-linux`, `test-windows`, `nix`, `flatpak`, `arch`, `appimage`.
  All must pass. `.github/workflows/release.yml` publishes `v<version>` when the
  workspace version is bumped; do not create release tags by hand.
- A change to a wire format needs a new test and a compatibility note in
  `docs/MODULE-PROTOCOL.md` §8. Never break an existing module silently; bump the
  ABI only for an intentionally breaking protocol change.

## Adding a module

A module is a directory with `module.toml` and an entry point. Follow
`docs/MODULE-PROTOCOL.md` exactly; it is the wire contract.

### 1. Skeleton

```text
modules/acme-mouse/
  Cargo.toml
  module.toml
  src/main.rs
  tests/
  CLEANROOM.md
  bin/                 # built binary, produced by `just build-modules`
```

`module.toml`:

```toml
id = "acme-mouse"        # unique, lowercase, stable
name = "Acme Mouse"
version = "0.1.0"
abi = 1
os = ["linux", "windows"]
arch = ["x86_64"]
entry = "bin/acme-mouse" # optional; this is the default for a Rust module
```

Add the crate to the workspace `members` list in `Cargo.toml`.

### 2. Speak the protocol

Read a JSON object per line from stdin, write exactly one response line per
request, flush it. Nothing else may go to stdout.

- `hello` → `{"ok":true,"name":…,"version":…,"requires":{"abi":1}}`
- `enumerate` → the devices you can actually open, with descriptor metadata
- `open` → prepare one device id for reads/applies
- `read` → a snapshot of every declared setting
- `apply` → write one setting, read it back, return `{"actual":…}`
- `events` → unsolicited device events, only when the host asks
- `shutdown` → stop cleanly

The host serialises requests and enforces 5 s for `hello` and 1 s for
`shutdown`. Errors use `{"error":{"code":"…","message":"…"}}` with a code from
`ModuleError` (`rejected`, `busy`, `unsupported`, `disconnected`, …).

Do not invent extra stdout lines, banners, or progress output. If a probe fails,
log to stderr and continue with fewer capabilities.

### 3. Declare only what you can prove

Build the descriptor from what enumeration actually verified:

- A setting appears only if the device answered the probe that backs it.
- If it is readable but not safely writable, declare `readout`.
- If neither, omit it. Never ship a guessed range, option list or button map.
- For unknown PIDs, expose only settings proven by probing; no PID table entry
  means no assumed capabilities.

Setting kinds are fixed by the core: `slider`, `enum`, `toggle`, `color`,
`matrix`, `zones`, `buttons`, `readout`, `chart`, `action`.

### 4. Apply and read back

`apply` must:

1. validate the value against the declared caps;
2. write it with the vendor protocol;
3. read the same setting again;
4. return the read-back value as `actual` (and a fresh `state` when cheap).

If the device rejects the write, map the protocol error to `ModuleError`; do not
retry blindly. If the value cannot be read back, do not claim success.

### 5. Register the module everywhere

Linux tarball, Windows portable and the Inno installer copy any directory with a
`module.toml`, so they need no per-module edit. These places list modules
explicitly and must be updated:

- `packaging/flatpak/org.charlotte.Charlotte.yml`
- `packaging/arch/PKGBUILD`
- `flake.nix` (`cargoBuildFlags` and the install lines)
- `.github/workflows/ci.yml` (`appimage` build and `module binaries` steps)
- `Cargo.toml` workspace members

Build the binary into `modules/<id>/bin/<id>` (`just build-modules` does this
for the current modules; add yours to that recipe).

### 6. Document

- `modules/<id>/CLEANROOM.md`: sources used, what is verified on hardware, what
  is inferred.
- `docs/<VENDOR>-MODULE.md`: supported devices, settings, limits, permissions.
- `README.md` device list and `PLAN.md` status when the feature set changes.

### Definition of done

- `just fmt-check`, `just check`, `just test` pass.
- `--dump` shows only settings the device really answered for.
- Each writable setting has a hardware read-back recorded in the PR.
- Settings persist across a replug when the device claims persistence.
- Packaging and CI build the module.
- No vendor asset, serial number or vendor source is in the diff.

## Adding a device to an existing module

1. Add a `DeviceDescriptor` entry in the protocol crate's table
   (`crates/hidpp/src/descriptor.rs` for Logitech) with the PID, transport,
   nominal ranges and class. Nominal values are hints; probing still decides
   what is declared.
2. Verify the device answers the features you think it does
   (`--probe /dev/hidrawN`) before trusting the table.
3. Add the PID to the module's tests with a synthetic device.
4. Update the module doc and wireframe entry if the product has one.

If a device speaks the same protocol but a different feature map, prefer probing
over a new module. A new module is for a new vendor or a genuinely different
transport.

## Reverse engineering a vendor's current software

The goal is protocol knowledge, not vendor code. Work on hardware you own, and
record only facts.

### Ground rules

- Never commit installers, DLLs, firmware, decompiled output, memory dumps,
  product photos, or logs containing serial numbers. `src/` and
  `design/photos/` are ignored and must stay untracked.
- Reading a public specification is the primary source. Reading another
  project's implementation as a cross-check is allowed if you do not copy code,
  tables or comments; record it in `CLEANROOM.md`.
- A capture is evidence, not a deliverable. Commit the conclusion (byte layout,
  feature id, error code) with a test, not the capture file.
- Redact serial numbers, paths and account names from anything you paste into a
  PR or issue.

### Sources, in order

1. Public protocol specifications and vendor SDK documentation.
2. The user's installed vendor software resources: model manifests, profile
   files, exported settings. These reveal feature ids, zone names and value
   encodings without touching code.
3. USB descriptors (`lsusb -v -d VID:PID`), HID report descriptors, usage pages,
   interface numbers, report sizes.
4. Live HID traffic while toggling one control at a time.
5. Other open-source implementations, as a cross-check only.

### Capture loop

1. Identify the device and its nodes:

   ```sh
   lsusb -v -d 046d:c099
   charlotte --permissions
   charlotte --probe /dev/hidraw3
   ```

2. Snapshot the current state (`charlotte --dump`), change exactly one setting in
   the vendor app, snapshot again. The difference narrows the payload.
3. For read/write protocols, send one probe at a time and record request and
   reply bytes. For HID++ use the root feature table; for Razer use the command
   class and CRC.
4. Note which values are persisted to the device and which are host-side.
5. Write the findings to `docs/FINDINGS-<vendor>.md` with a confidence column:
   verified on hardware, matches public spec, or inferred.

### From capture to code

1. Framing and CRC first: `crates/codecs` with round-trip and malformed-input
   tests.
2. Feature/command layer next: one function per operation, explicit byte order,
   explicit error mapping.
3. Module last: descriptor probe, read snapshot, apply with read-back.
4. Fail closed. If a reply does not parse, omit the setting instead of guessing.

### Verification on hardware

```sh
charlotte --dump
charlotte --set acme-mouse/<device-id> pointer.dpi=1600
charlotte --dump | grep pointer.dpi      # must show 1600
```

Repeat after a replug when persistence is claimed. For lighting, set each
supported effect and read it back. For any value the device rejects, downgrade
the setting to `readout` or remove it, and say so in the module doc.

### When the vendor app is the only source

- Prefer exported profiles and manifests over disassembly.
- If you must inspect a binary, keep it outside the repo, extract only protocol
  facts, and record the method in `CLEANROOM.md`. Do not paste disassembly.
- Do not ship a table you cannot explain. An unexplained constant with no test
  is a bug waiting for a firmware update.

## Wireframes and design assets

- Product photos are reference only and never committed.
- Ship traced SVGs: `just wireframes` rebuilds them from
  `tools/wireframes/devices.toml`.
- Traced outlines plus a clean interior; no squiggles, no autotrace noise.
- Generic device art is a hand-drawn fallback, used only when no trace exists.

## Contribution workflow

Default branch is `master`. CI runs on every push and pull request.

1. Branch: `feat/<module>-<device>`, `fix/<area>-<symptom>`, `docs/<area>`.
2. Commits: `scope: summary` (e.g. `logitech-hidpp: read report rate from
   0x8060`, `ci(flatpak): build in the freedesktop image`), signed (hard rule
   8). One logical change per commit; every commit builds and passes its tests
   on its own, so history stays cherry-pickable. See "PR and commit sizing".
3. Before opening a PR: `just fmt-check && just check && just test`, then
   `just build-modules` and a real `--dump`.
4. Include hardware evidence for device changes: PID, command, output before and
   after. Say what was not tested.
5. Open the PR against `master` with:
   - what changed and why;
   - devices tested (PID, connection, firmware) and what remains unverified;
   - commands and output for the read-back;
   - a note that no vendor assets or serials are included;
   - doc/CI/packaging updates listed.
6. Wait for CI. A red job is a blocker, not a flake to re-run. Fix the cause.
7. Squash only if the history is noisy; never rewrite `master`.

### PR and commit sizing

One PR is one reviewable change: one module, one device, one fix, or one
packaging change. Never bundle several modules, protocol changes, UI work and
packaging into a single PR — #1 arrived as 61 files / +13,742 lines in one
commit and had to be split into five PRs before anyone could review it.

- Aim for under ~500 changed lines per PR; treat ~1,000 as a hard ceiling and
  split anything bigger.
- Split by layer when a change spans layers: protocol/type addition, then the
  module, then app/UI, then packaging/CI. Stack PRs when dependent (base the
  next PR on the dependency's branch) instead of growing one PR.
- Keep generated files (`Cargo.lock`, icons) in their own commit, and say in
  the PR body why a large diff is unavoidable when it is.

### PR checklist

```text
[ ] just fmt-check, just check, just test pass
[ ] module binaries built and packaging lists updated (if a module changed)
[ ] every new setting is proven on hardware; read-only ones are readouts
[ ] apply returns the device read-back
[ ] tests cover framing/parsing and descriptor probing
[ ] docs updated (module doc, README/PLAN, CLEANROOM.md)
[ ] no vendor binaries, decompiled output, photos, or serial numbers
[ ] PR is reviewable in one sitting (aim < ~500 lines; unrelated features
    split into separate or stacked PRs)
[ ] CI green
```

## Where to read more

- `docs/MODULE-PROTOCOL.md` — protocol v1, message shapes, compatibility rules
- `docs/MODULE-REPO.md` — signing and third-party module distribution
- `docs/HIDPP.md`, `docs/HID.md` — Logitech feature map, HID basics
- `docs/RAZER-MODULE.md`, `docs/FINDINGS.md` — Razer module and protocol notes
- `docs/FINDINGS-logitech.md` — Logitech manifests and feature evidence
- `docs/PERMISSIONS.md` — Linux udev and Windows elevation
- `docs/PACKAGING.md`, `packaging/README.md` — artifacts and install layout
- `docs/WIREFRAMES.md`, `tools/wireframes/README.md` — trace pipeline
- `PLAN.md` — architecture decisions and milestone status
