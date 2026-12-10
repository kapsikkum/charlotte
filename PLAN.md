# Charlotte: modular core + clean-room device modules

Name: **Charlotte**. Final. Logo: `design/logo.svg` (source), embedded in the
binary and used for the window icon, tray icon, and installer art.

A Rust + Slint desktop app that replaces Razer Synapse for the Blade laptop and
Logitech G HUB / Logitech Gaming Software for G-series peripherals, on **Windows
and Linux**.

Shape: a small vendor-neutral **core** (shell, module host, generic UI, engine) and
**modules** that implement clean-room device control. A module adds a laptop or
peripheral family with no change to the core: drop it in `modules/`, the core
discovers it, the UI renders whatever it declares.

The core contains no vendor names, no HID packets, no device tables. All of that is
in modules, which are independent, replaceable, and can be written in any language.

Two artifacts per OS from one build: portable and installed on Windows; AppImage and
tarball on Linux. No admin, no account, no telemetry.

## 1. Goals and non-goals

Goals:

- Replace everything Synapse does for a Razer Blade laptop, with no Razer services
  running.
- Replace G HUB and Logitech Gaming Software for supported G-series devices, with
  no Logitech services running.
- Windows 10/11 x64 and Linux x86_64 (X11 and Wayland) are first-class targets.
  Same core, same module protocol, same UI. A module declares which OS/arch it
  supports; the manager hides it where it does not.
- A module adds a device family with **zero core changes**: no core edit, no core
  rebuild, no UI edit. Ship it as a folder in a module search path.
- Modules are clean-room implementations of closed-source vendor behaviour. They
  link no vendor DLL, call no vendor service, and carry a provenance record.
- Vendor-neutral UI: every control is generated from module-declared capability
  descriptors.
- Safe by default: never write a value the device has not been verified to accept;
  always be able to return the device to firmware Auto.

Non-goals (for now):

- Kernel drivers of any kind. Modules talk user-space HID only.
- Audio: headset/speaker DSP, virtual audio drivers, Blue Voice. Needs a driver.
  Headset lighting and settings the headset stores itself (EQ preset, sidetone,
  mic gain, surround) are in scope. Host audio DSP, virtual audio drivers, and
  Blue Voice are not.
- Host-side input hooks (low-level hooks, Interception). Device-side remap and
  macros stored on the device are in scope; OS-level injection is not.
- Wheel force feedback, webcams, Logitech Flow, receiver pairing, firmware
  flashing, cloud sync, accounts, Chroma SDK/G HUB SDK app integrations.
- CPU die temperature or undervolting (needs a kernel driver; see razer-ctl's
  notes on WinRing0).
- Emulating the G HUB Lua profile API. Separate, open-ended surface; revisit only
  if users ask.
- Logi Options+, SetPoint, Logi Tune (productivity/audio/webcam apps). Out until
  the gaming peripherals are done.
- Sandboxing modules. Native modules run with user privileges; policy below.

## 2. Test hardware

Laptop:

- Razer Blade 15 (2022), `RZ09-0421N`, USB PID `0x028A`, Synapse codename "Charlotte8".
- Known from razer-ctl: perf modes and custom CPU/GPU boost work; manual fan range
  3500-5000 RPM; Max Fan returns "not supported" (status `0x05`).

Logitech, already on the Linux test host:

- **G502 X**, USB PID `046d:c099`, two hidraw nodes. Mouse: zones lighting, DPI,
  polling rate, device-side remap. Covers the `zones` + `buttons` widget shapes.
- **G512 RGB Mechanical Gaming Keyboard**, USB PID `046d:c33c`, two hidraw nodes.
  Per-key RGB. Covers the `matrix` widget shape.
- **G933 Wireless Headset**, `046d:0a5b`. Two lighting zones (ear cups). Audio is
  out of scope; lighting is in scope. Also used to confirm the app ignores the
  audio-class interfaces while still controlling the HID++ lighting collection.

To acquire before M8:

- One Unifying receiver, one Bolt receiver, one Lightspeed receiver.
- A second G502 X or G512 body, to prove identity is by unit ID, not PID.

Note: two `/dev/hidraw*` nodes per Logitech device is normal. The module probes each
node with a HID++ root ping and picks the vendor collection; it never assumes an
index.

## 3. Architecture

### 3.1 Layers

```
charlotte.exe                     core: no device knowledge
  plugin host        scan/supervise modules, version handshake, timeouts, restart
  generic UI         renders panels/controls from module descriptors
  engine             profiles, rules, history, config, diagnostics, tray
  protocol codecs    shared transport framing (Razer command class, HID++ 1.0/2.0)
  platform           paths, autostart, hotplug, sleep, tray, hotkeys, single instance
  settings store     versioned TOML, per module, per device
modules/
  razer-laptop/      clean-room Synapse replacement for the Blade
  logitech-hidpp/    clean-room G HUB / LGS replacement for G-series
  ...                any future laptop or peripheral family
```

Split of responsibility:

| Layer | Knows | Must not know |
|---|---|---|
| Core | module protocol, generic widget vocabulary, config engine | vendor names, PIDs, HID payloads, "DPI", "fan" |
| Codecs | protocol framing, bulk/feature report transport | device tables, capability meaning |
| Platform | OS APIs for paths, hotplug, sleep, tray, hotkeys | device identity |
| Module | one device family: discovery, capabilities, read/apply | other vendors, the UI |
| UI | descriptors -> widgets | device identity |

The core ships with zero modules and still runs: empty device list, all app settings
work, module manager shows "no modules installed".

The Razer laptop is `modules/razer-laptop`, not core code. That is the proof the
boundary holds.

Repo layout:

```
crates/
  core/            # plugin host, generic UI, engine, codecs, tray
  platform/        # paths, autostart, hotplug, sleep, tray, hotkeys, single instance
  device-core/     # module-facing types and protocol v1
  xtask/           # packaging: portable zip, installer, AppImage, flake, signing
modules/
  razer-laptop/    # clean-room Synapse replacement
  logitech-hidpp/  # clean-room G HUB / LGS replacement
  ...              # drop-in, not compiled into the core
re/
  synapse/         # current src/ (ilspycmd output, .NET, RE input only)
  lghub/           # asar unpack + beautified JS
  lgs/             # QML + native DLL notes
docs/
  FINDINGS.md, FINDINGS-logitech.md
  MODULE-REPO.md, module-repo.schema.json
  PACKAGING.md
design/
  logo.svg, wireframes.html
```

The core has no `backend-*` crates: backends are modules, built and versioned
separately. `src/` is the decompiled Synapse output and moves to `re/synapse/` in M1.

### 3.2 Module formats

Two kinds, both drop-in:

**Data module** — `module.toml` plus `devices/*.toml`. Declares device match rules
(VID/PID, unit-id prefix, OS), setting descriptors, and which codec calls back each
setting. Covers most mice and keyboards. No code, no language.

**Code module** — a small executable speaking the module protocol on stdio. Used
when logic is real: receiver slot enumeration, computed values, dynamic effects,
firmware-version branching, per-device quirks. Any language that can print JSON
lines and open HID: Rust, C, Python, Go.

Both present the same interface to the core. A data module is compiled by the core
into the same calls a code module would make.

### 3.3 Module protocol

Line-delimited JSON over stdin/stdout. Versioned, one process per module.

```
host -> {"v":1,"op":"hello","core":"0.1.0","abi":1}
mod  -> {"ok":true,"name":"logitech-hidpp","version":"0.1.0",
         "os":["linux","windows"],"arch":["x86_64"],"requires":{"abi":1}}

host -> {"op":"enumerate"}
mod  -> {"devices":[{"id":"...","vendor":"Logitech","model":"G502 X",
                     "pid":33800,"unit_id":"...","transport":"usb|receiver:slot",
                     "panels":[...],"settings":{...}}]}

host -> {"op":"open","id":"..."}
host -> {"op":"read","id":"..."}      -> {"state":{...},"sensors":{...}}
host -> {"op":"apply","id":"...","key":"dpi.x","value":1600}
                                   -> {"actual":1600,"state":{...}}
host -> {"op":"events","id":"..."}     long-poll; returns device-pushed events
```

Transport calls available to modules (implemented in core codecs):
`hid.enumerate`, `hid.open`, `hid.feature_read`, `hid.feature_write`,
`hid.subscribe`, `codec.razer.request`, `codec.hidpp.call`, `log`, `config.get`,
`config.set`, `timer.after`.

Properties:

- **Capabilities are data.** A module declares panels, settings, widget kinds,
  ranges, units, labels. The UI renders them. The core has no `if model == ...`.
- **Keys are module-scoped strings.** `dpi.x`, `fan.rpm`, `light.zone1`. Core does
  not enumerate them, does not validate ranges; the module validates on `apply`.
- **Unknown data round-trips.** Unrecognised state and config keys are preserved
  verbatim, so a newer or older module never corrupts the store.
- **Crash isolation.** A module is a process. Panic, hang, or bad HID write kills
  that module only; core restarts it with backoff and shows the failure in the
  module manager.
- **Language freedom.** This is why it is JSON over stdio and not a Rust dylib:
  a clean-room reimplementation can be written in whatever the author prefers.
- **Latency is fine.** Button remap is written to the device (device-side), so the
  host is not in a hot input path. Lighting frames are <=60 Hz. Polls are >=0.5 s.
- **OS/arch filter.** A module that declares `linux` only is not spawned on Windows,
  and is listed as incompatible rather than silently missing.

Module search paths, in order (later wins):

| OS | Paths |
|---|---|
| Windows | `<exe dir>\modules`, `%LOCALAPPDATA%\charlotte\modules` |
| Linux (installed) | `/usr/lib/charlotte/modules`, `/usr/local/lib/charlotte/modules`, `$XDG_DATA_HOME/charlotte/modules` |
| Linux (AppImage) | `<mount>/usr/lib/charlotte/modules` (read-only), `$XDG_DATA_HOME/charlotte/modules` |

AppImage is read-only, so user-added modules always go to the XDG path. The module
manager shows which path each module came from.

### 3.4 Capability descriptors

Declared by modules, rendered by core. The widget vocabulary is the one place a
module cannot extend without a core change, so keep it small and general:

| Kind | Renders |
|---|---|
| `slider` | int range with unit and step (fan RPM, DPI, brightness, charge limit) |
| `enum` | option list (perf mode, effect, polling rate) |
| `toggle` | bool (start with Windows is core, not a module) |
| `color` | single color picker |
| `matrix` | per-key grid from `LedLayout` (G512, Blade keyboard) |
| `zones` | list of lighting zones with color/effect each (G502 X, logo) |
| `buttons` | remappable action list (device-side remap) |
| `readout` | read-only values (temperatures, RPM, firmware) |
| `chart` | series from history (temps, RPM, battery) |
| `action` | a button that runs a module command (re-enumerate, reset to default) |

A panel is `{ id, label, order, icon, settings[] }`. Ordering and grouping are data,
so "Performance", "Fans", "Lighting" are module output, not core screens.

The core screens are only: **Devices**, **Modules**, **Settings**, **About**.
Everything else is a module-declared panel under Devices.

### 3.5 Host-side types (module-facing)

```rust
pub struct DeviceInfo {
    pub id: String,                  // module-scoped handle
    pub vendor: String, pub model: String,
    pub pid: u16,
    pub unit_id: Option<String>,     // serial / HID++ unit id: identity, not PID
    pub transport: Transport,        // Usb | Receiver { slot: u8 }
    pub wireframe: Option<String>,   // module-shipped SVG path or inline markup
    pub panels: Vec<Panel>,
    pub settings: BTreeMap<String, SettingCaps>,
}

pub struct Snapshot { pub state: BTreeMap<String, Value>, pub sensors: Vec<Sensor> }
pub struct Change   { pub key: String, pub value: Value }
pub struct Applied  { pub requested: Value, pub actual: Value } // "set 3500, runs 3800"
pub struct Event    { pub device: String, pub kind: EventKind, pub data: Value }

pub trait ModuleHandle: Send {
    fn enumerate(&mut self) -> Result<Vec<DeviceInfo>>;
    fn read(&mut self, device: &str) -> Result<Snapshot>;
    fn apply(&mut self, device: &str, change: Change) -> Result<Applied>;
    fn poll_events(&mut self, device: &str) -> Result<Vec<Event>>;
    fn shutdown(&mut self);
}
```

`ModuleHandle` has one implementation in v1 (`ProcessModule`). The core talks only to
this trait, so the transport can change without touching the engine or the UI.

### 3.6 Transports, identity, hotplug

- A module owns discovery for its devices, including receiver-hosted children. The
  core sees flat `DeviceInfo` with a `transport` field, so "device behind receiver,
  slot 2" survives from module to UI to config.
- Identity is `unit_id`/serial. Config, history, and rules are keyed by
  `(module, unit_id)`, so two identical mice get separate settings.
- Hotplug: core watches HID add/remove (Windows `WM_DEVICECHANGE`, Linux udev
  netlink) and asks affected modules to re-enumerate; modules may also ask for a
  re-enumerate themselves. Reconnect on resume, dock, receiver wake, device
  power-off. A vanished device degrades to `Disconnected`, never panics.
- HID++ events arrive on the interrupt pipe; the module long-polls `events` and the
  core reacts without polling. Poll only as fallback, with idle backoff declared by
  the module (`poll.min_ms`, `poll.idle_ms`, `poll.event_driven`).
- Linux: the in-kernel `hid-logitech-hidpp` / `hid-logitech-dj` drivers may claim
  interfaces and expose battery via sysfs. That is fine; modules read and write the
  vendor collection over hidraw and must not fight the kernel driver. If a node
  refuses opens or reports, surface it as `Busy`, not as a missing device.

### 3.7 engine (core)

Owns scheduling and persistence so modules stay simple.

- **Device set:** one worker per open device; `Change` over a channel; publish
  `Snapshot`s. UI sees a list.
- **Poll policy:** declared by the module per capability; core enforces a floor so a
  buggy module cannot spin. 1 s window open, 5 s tray, minutes idle wireless, paused
  on sleep (Windows `WM_POWERBROADCAST`, Linux logind `PrepareForSleep`).
- **History:** ring buffer per device for chart series.
- **Profiles:** "Plugged in"/"Battery" for laptops, per-app profiles for all devices.
  A profile is a set of `(device, key, value)` applied through modules that
  validate each key. Keys a module no longer knows are skipped, not dropped.
- **Rules:** while a named executable runs, apply its overrides on top of the active
  profile; restore on exit. Process watch by polling the process list (`/proc` on
  Linux, Toolhelp snapshot on Windows).
- **Guards:** fan guard, weak-charger guard, vendor-app conflict detection. Guard
  logic is core because it is cross-device policy; the specific keys it writes are
  module-defined.
- **Vendor conflict:** detect Synapse, G HUB, LGS, Options+ and warn. Stopping
  services needs root/admin, which contradicts the no-admin goal, so no auto-stop;
  show instructions and a re-check button.
- **Config:** versioned TOML, atomic saves, invalid file kept aside and not applied,
  migration on schema bump. Shape:
  `[device."razer-laptop:<unit_id>"]` and `[device."logitech-hidpp:<unit_id>"]`,
  with arbitrary module keys preserved.
- **Diagnostics:** ring buffer of module traffic, scrubbed export for bug reports.
  `--dump`, `--trace`, `--set`, `--list-modules` CLI for tests and support.
- **Import:** read Synapse and G HUB profile stores, one-time import, map only
  settings the target module declares.

### 3.8 Module manager (UI)

Core screen listing every module: name, version, ABI, OS/arch support, devices found,
verification status, source path, load errors, restart count. Actions: re-enumerate,
open module log, disable. This is the surface that makes "drop in a module" real for
users, and the first debug stop when a module misbehaves.

### 3.9 Platform matrix

| Concern | Windows | Linux |
|---|---|---|
| HID access | hidapi, vendor collection, no admin | hidapi over hidraw, no root via udev `uaccess` rule |
| Hotplug | `WM_DEVICECHANGE` | udev netlink |
| Sleep/resume | `WM_POWERBROADCAST` | logind `PrepareForSleep` over D-Bus |
| Autostart | `HKCU\...\Run` | `~/.config/autostart/charlotte.desktop` |
| Config | `%APPDATA%\charlotte` | `$XDG_CONFIG_HOME/charlotte` |
| Cache/state | `%LOCALAPPDATA%\charlotte` | `$XDG_CACHE_HOME`, `$XDG_STATE_HOME` |
| Tray | `Shell_NotifyIcon` | StatusNotifierItem (`ksni`), window fallback if no host |
| Global hotkey | `RegisterHotKey` | X11 `XGrabKey`; Wayland portal `GlobalShortcuts`, else degrade with a UI note |
| Single instance | lock file in `state_dir` | lock file in `state_dir` |
| Signing | Authenticode | none; release checksums + distro/Nix signatures |
| Elevation | none | none; the udev rule is the only privileged step, installed by the package manager |

`platform` is a crate with one trait per concern and two implementations. Modules
never call OS APIs directly except through host services.

Linux HID permissions, concrete: ship `60-charlotte.rules` with
`SUBSYSTEM=="hidraw", ATTRS{idVendor}=="046d", TAG+="uaccess"` and the same for
Razer `1532`. `uaccess` grants the logged-in seat user access without root. For the
portable tarball and AppImage there is no package manager, so `charlotte
--install-udev` prints the exact `sudo` command and the file to write.

### 3.10 Packaging and distribution

One build per OS, two artifacts each.

Windows:

- **Portable:** zip with `charlotte.exe`, `modules/`, `config.toml` seed. No registry
  except optional `HKCU\...\Run`. No elevation.
- **Installed:** Inno Setup, `PrivilegesRequired=lowest`,
  `%LOCALAPPDATA%\Programs\Charlotte`, `HKCU\...\Run`, ARP entry under
  `HKCU\...\Uninstall`. Uninstall keeps config by default; `--purge` removes it.
- Build with `-C target-feature=+crt-static`; CI asserts the import table lists only
  system DLLs.

Linux:

- **AppImage:** single file, modules bundled read-only, user modules in
  `$XDG_DATA_HOME/charlotte/modules`. Built with linuxdeploy.
- **Tarball:** `charlotte` + `modules/` + `60-charlotte.rules` + `.desktop` file.
- **Nix flake:** `packages.<system>.charlotte` plus a NixOS module for the udev rule.
  This host is NixOS, so the flake output is part of M2, not an afterthought.
- Flatpak: later. Sandboxing blocks hidraw without `--device=all`, and that is a
  support burden; document it, do not ship it in v1.
- Renderer: build AppImage with Slint's software renderer so it does not depend on
  host GL/EGL; native packages may use femtovg/skia. Decide and record (D8).

Both OSes:

- **Modules dir:** beside the exe (Windows), `/usr/lib/charlotte/modules` (Linux), plus
  the XDG user dir. Users add a module by dropping a folder.
- **Single instance:** lock file with pid liveness check (`state_dir/charlotte.lock`).
  v1 exits the second copy; focusing the first window is a later channel, not a mutex.
- **App updates:** manual "check for updates" against a signed manifest. Module
  updates come from the module repo (§3.14). No telemetry, no background download.
- **Assets:** `design/logo.svg` is the source; build step generates `.ico` (Windows),
  PNGs for the tray, and the window icon, embedded via `include_bytes!`. Expected
  12-20 MB plus modules.
- **CI:** build and smoke-test both artifacts on both OSes against the mock module;
  assert desktop entry, udev rule presence, and no non-system DLL imports.

### 3.11 Module policy (clean room and trust)

- Every module ships `CLEANROOM.md`: sources consulted (decompiled app, logs,
  protocol docs, OSS), what was verified on hardware running which OS, what is still
  inference, and an explicit "no vendor code copied, no vendor DLL linked" statement.
- Modules talk user-space HID only. No kernel driver, no vendor service, no vendor
  DLL, no network.
- Modules are native code with user privileges. Core never downloads a module. The
  module manager shows provenance and a content hash; loading an unknown module
  requires an explicit user action.
- Licensing is per module: core MIT; a module may carry another licence as long as
  it is a separate process and does not copy GPL code into MIT files. Solaar is
  GPL-2.0, so read it for protocol facts, never copy it.

### 3.12 Widget vocabulary is the only fixed surface

If a module needs a control shape the core does not have, that is a **core** change,
and it should be rare and reviewed. Everything else — new device, new setting, new
panel, new effect, new transport quirk — is a module. This is the explicit tradeoff
for "no code changes".

### 3.13 UI layout and navigation

Aim: the density and directness of LGS/Synapse, without their chrome. One accent
(`#D9A441`), hairline dividers, tabular numbers, no decorative panels, no vendor
clone. The UI is the reference; no separate mockup is kept.

Three columns inside one window:

```
+----------------+-------------------------------------+-------------------+
| nav rail 200   | content                             | connected 272     |
| Devices        |                                     | Blade 15   100%   |
| Settings       |   device stage / device page /      | G512       --     |
| Modules        |   settings / modules / about        | G502 X     --     |
| About          |                                     | G933       64%    |
|                |                                     | USB Keyboard      |
+----------------+-------------------------------------+-------------------+
```

**Devices (home).** A stage holding every *supported and connected* device as a
stroke-only wireframe SVG, side by side on one baseline, at relative real-world
scale. Click a wireframe to open its device page. Hover brightens the stroke to the
accent; the selected device keeps it. Below the stage: the module ships the
wireframe, click a device to configure it.

**Empty state.** Centered "No supported devices connected", one sentence of hint, a
Rescan button. The right rail still lists every device on the bus, so "nothing
happens" never looks like a bug.

**Right rail.** Every plugged device, supported or not: name, vendor, wired/wireless,
PID, battery where reported. Unsupported devices are muted, tagged `unsupported`,
and clickable only to a "no module handles this device" hint.

**Device page.** Back link, header (name, vendor · PID · firmware · connection pill),
then a two-column panel grid; wide panels span both columns. Everything comes from
the module's descriptors, so a new device needs no UI work.

**Settings.** Three sections: Application (autostart, start minimized, close to tray,
theme, updates), All peripherals (lighting sync, master brightness, lighting-off on
display sleep, prefer onboard profiles, default report rate, reset all), Settings
data (export, import, open config folder, diagnostics bundle). Global peripheral
settings are core policy applied through module keys; the section hides settings no
connected module declares.

**Modules.** Loaded modules with version, ABI, OS support, device count, provenance,
source path, and load state (`loaded`, `wrong OS`, `crashed`, `incompatible`). This
is where "drop in a module" becomes visible.

**Wireframes.** One SVG per device, shipped by the module next to its descriptor
(`wireframes/<device>.svg`). Traced from product photography of the actual device
(own photos where possible; vendor marketing images only as a shape reference, never
shipped as art). Stroke-only, `currentColor`, ~1.4 px, no fills, explicit `viewBox`;
the core sizes and themes them. Every module also ships a generic fallback per
category (`generic/mouse.svg`, `generic/keyboard.svg`, `generic/laptop.svg`,
`generic/headset.svg`) used when a device has no specific wireframe. Needed first:
Blade 15, G512, G502 X, G933. No logos, no trademarks.

**Vendor warning.** If Synapse, G HUB, LGS, or Options+ is running and owns a device
in the current view, the device page shows an inline warning naming the app and
offering Rescan. No global banner, no auto-stop.

**Settings export.** One TOML bundle: app settings plus a `[device."<module>:<unit_id>"]`
section per device. Export writes atomically and names the file
`charlotte-settings-<YYYY-MM-DD>.toml`. Import maps only keys the target module
declares, preserves unknown keys untouched, and reports what it skipped. No vendor
app is read or written during import/export.

### 3.14 Module repository

The core can list, download, verify, install and update modules from a signed static
repo. Spec: `docs/MODULE-REPO.md`; schema: `docs/module-repo.schema.json`.

- **Core-only network.** Modules never open a socket. The core fetches a signed
  `index.json` (plus detached signature), verifies it against keys pinned per repo,
  and only then downloads assets.
- **Per-asset integrity.** Every asset declares `size`, `sha256`, and its own Ed25519
  signature. Index-only trust is not enough.
- **Rollback and freeze protection.** Monotonic `sequence`, semver comparison, an
  `expires` field, and a revocation list. A revoked installed version is disabled
  with a reason.
- **Atomic install.** Extract to staging with traversal/symlink/size guards, check
  the packaged `module.toml` against the index, switch a per-module `state.json`,
  keep the previous version for rollback, prune after two good starts.
- **System dir is read-only.** The updater writes only the user data dir
  (`%LOCALAPPDATA%\charlotte\modules`, `$XDG_DATA_HOME/charlotte/modules`).
- **No unapproved installs.** Auto-update applies only to modules the user already
  installed. A new module is one click. Both are behind a global toggle.
- **Third-party repos.** User adds URL + key fingerprint; displayed on first use and
  re-confirmed if it ever changes.

## 4. Reverse-engineering track

Purpose: find what the vendor apps do, and record the exact commands so a module can
reimplement them clean-room.

### 4.1 Razer Synapse (laptop)

Sources (all .NET, decompiled with `ilspycmd`; the 30 assemblies currently in `src/`,
1462 files):

- `C:\ProgramData\Razer\Synapse3\Service\Bin\Configurator.650_0.dll` and
  `Configurator.650_130.dll`: per-model wiring.
- `SystemFeaturesPlugin.dll`, `Contract.System.*.dll`, `Controller.*.dll`: feature
  interfaces and implementations.
- `Devices\Charlotte 8\Bin\RSy3_PerformanceMode.dll`: model-specific perf/fan logic.
- `C:\Program Files (x86)\Razer\Synapse3\WPFUI\Razer.650_0.UI\Defaults\650\DeviceInstance.json`:
  feature flags (lighting effects list, battery health optimizer, refresh-rate and
  trackpad shortcuts, supported panels).

Steps:

1. Decompile and map each Synapse feature to its HID command class/id and payload.
2. Diff against `librazer` (commands it already sends) to produce a gap list.
3. For each gap, record the command, arguments, and any read-back, in
   `docs/FINDINGS.md`.
4. Verify on the Blade with `razer-cli auto cmd` (reads first; writes only with a
   known restore value). `librazer` is Linux-first, so the Blade is the Linux test
   path; confirm the Windows hidapi path separately before M4.
5. Feed the confirmed command set into `modules/razer-laptop`.

Candidate gaps already visible from `DeviceInstance.json` (to confirm): extra keyboard
effects (reactive, ripple, fire, starlight, ambient, audiometer), trackpad toggle
shortcut, battery health optimizer behaviour, firmware/BIOS/EC version reporting.
Some effects (audiometer, ambient) are host-rendered frames, not firmware effects.

Open items from `docs/FINDINGS.md` (M0a is not done until these close):

- `0x0d83` 12-byte fan-range response layout is still unverified.
- `tPerfModeType` -> EC mode byte mapping lives in `RSy3_PerformanceMode.dll`
  native code and is not decoded.
- Semantic mappings marked `[INF]` are not confirmed on hardware.
- `docs/FINDINGS.md` currently states "static analysis only, no command sent to
  hardware", so nothing in it is live-verified yet.

### 4.2 Logitech G HUB, LGS, and the installed keyboard utilities

Scope decision (record, do not drift):

| App | Devices | Stack | Replacement status |
|---|---|---|---|
| G HUB | G-series mice, keyboards, headsets (lighting + on-device settings) | Electron + Node agent + per-device add-ins + Lua profile scripts | Target |
| LGS 9.02 | older G-series, wheels | Qt/QML UI + native device DLLs | Target (legacy) |
| Keyboard utilities installed on the test machines | G512 and similar | primitive: config files, standard HID usage codes, few vendor reports | Target, low bar |
| Logi Options+ | MX productivity line | Electron + device plugins | Out of scope for now |
| SetPoint, Logi Tune | legacy input, webcams, headsets | native | Out of scope |

The keyboard utilities are the easy tier. At M0b, inventory every Logitech program on
each test machine: name, version, install path, config/registry keys it writes, and
which HID reports it sends. Most primitive keyboard tools do three things only:
remap keys to standard HID usage codes, toggle Fn/media behaviour, and set lighting.
Once the HID++ codec exists, those become a **data module** with no code.

Method (different toolchain from Synapse; `ilspycmd` does not apply):

1. G HUB: locate the install, unpack `app.asar`, beautify the JS bundles, map the
   device add-in loading path. Profile scripts are readable Lua; they describe the
   supported per-device actions even though the Lua API is a non-goal.
2. LGS: QML files give the UI/feature model directly; device logic is in native
   DLLs, analysed as PE (no managed decompile).
3. Keyboard utilities: diff their config files before/after a setting change, and
   capture their HID writes. Small surface, quick to close.
4. Headset: G HUB/LGS write EQ preset, sidetone, mic gain and surround to the
   device, so those survive without the app. Diff the LGS headset plugin's writes
   and confirm the values are readable and restorable. Audio DSP stays out of scope;
   only settings the device stores itself are in.
5. Build a **HID++ feature -> capability map** per device. HID++ 2.0 is
   feature-indexed: feature IDs are discovered per device through the root feature,
   so the module probes at runtime and falls back to descriptor data.
6. Verify every ID against Solaar/libratbag tables, then against hardware. Do not
   trust an unverified ID list; features vary by PID and firmware.

Protocol notes for `docs/FINDINGS-logitech.md`:

- HID++ 1.0 short/long register access vs HID++ 2.0 feature calls.
- Feature map to confirm on the G502 X and G512 first: root, feature set, firmware
  version, unified battery, report rate, adjustable DPI, reprogrammable controls,
  onboard profiles, LED effects, enable-hidden-features. Treat all IDs as `[?]`
  until probed. G512 per-key lighting and G502 X zone lighting are different feature
  families; probe, do not guess.
- Headset on the G933: which features carry EQ preset, sidetone, mic gain and
  surround, and whether they are HID++ features or vendor HID pages. LGS writes them
  to the device, so they are readable and restorable without the audio stack.
- Keybinds: reprogrammable-control features hold button assignments; onboard
  profiles hold G-key macros. Both are device-side and survive without the app. Map
  which controls each device exposes, the action encoding, and the onboard slot
  format before promising macro support.
- Receivers: Unifying and Lightspeed multiplex paired devices in slots; Bolt is a
  separate, incompatible pairing scheme. Enumerate paired devices and per-slot
  errors; pairing stays with the vendor tool.
- Error codes and long/short report framing, including notification events on the
  interrupt pipe.

Reference implementations (read for protocol facts, respect licences):

- libratbag / ratbagd, MIT: HID++ driver and device data layout.
- logiops, on Linux: HID++ 2.0 daemon and config model.
- Solaar, GPL-2.0: best feature-ID tables, but copy nothing.
- Kernel `hid-logitech-hidpp` / `hid-logitech-dj`: read-only reference for
  interface claiming and sysfs behaviour.

Coexistence: detect `lghub_agent.exe`, `lghub.exe`, `LogiOptionsPlus` on Windows;
warn, do not auto-stop. On Linux the kernel HID drivers are expected and harmless.

### 4.3 Shared RE tooling

- **Record/replay harness:** record HID traffic from Synapse and G HUB, store as
  fixtures, replay into a module. Primary test path and the only way to test devices
  you do not own. Fixtures are per OS where the USB stack differs.
- **Module test harness:** run a module binary standalone with scripted JSON lines,
  no UI, no real hardware.
- **Protocol corpus:** one fixture per (device, feature), checked in.

## 5. Milestones

| # | Milestone | Done when |
|---|---|---|
| M0a | RE Razer | `docs/FINDINGS.md` lists every Synapse laptop feature, its command, and whether librazer has it; open items above closed; every write path live-verified with a restore value |
| M0b | RE Logitech | `docs/FINDINGS-logitech.md` has the G HUB/LGS/keyboard-utility inventory, HID++ feature map for G502 X, G512 and G933, the on-device audio and keybind/macro map, and the receiver model |
| M1 | Core shell + module host | Module protocol v1 works with a mock module; data-module runtime; generic panel renderer; Devices/Modules screens; CLI; hotplug on both OSes; `src/` moved to `re/synapse/` |
| M2 | Packaging, both OSes | Windows portable + per-user installer; Linux AppImage + tarball + udev rule + Nix flake; module search paths; autostart; single instance; no non-system DLL imports |
| M3 | Protocol codecs | Razer command class and HID++ 1.0/2.0 framing usable from a module; record/replay fixtures pass on both OSes |
| M4 | Razer module, read-only | `modules/razer-laptop` shows model, temps, RPM, perf mode, battery from the Blade, Linux and Windows |
| M5 | Razer controls | Perf mode, custom boost, fan Auto/Manual, charge limit write and read back |
| M6 | Razer lighting | Effects, brightness, logo, per-row/per-key where supported |
| M7 | Engine | Tray, profiles, rules, guards, conflict detection, hotkey (both OSes), start with Windows, autostart on Linux, config, import, diagnostics |
| M8 | Logitech module, read-only | `modules/logitech-hidpp` lists wired and receiver-hosted devices with identity, battery, DPI, rate, firmware |
| M9 | Logitech controls | DPI, polling rate, lighting zones, onboard profiles, onboard-vs-software mode, G933 ear-cup lighting and on-device EQ/sidetone/mic/surround where confirmed |
| M10 | Logitech buttons | Per-button and key remap via device-side reprog controls, plus onboard macros stored in device profiles; host hooks out unless D1 says otherwise |
| M11 | Module repo | Signed index fetch, verification, staged install, rollback, revocation; update states in the Modules screen |
| M12 | Shared effects | Host-rendered effects runtime usable by any module (Razer audiometer/ambient, G HUB visualizer/sampler) |
| M13 | Release | Signed Windows core + installer, Linux AppImage + tarball + flake, bundled modules, README, per-OS device-support matrix, diagnostics export |

M4-M7 (Razer) and M8-M10 (Logitech) are independent after M3 and can run in parallel.
A third-party module can be developed at any time after M1.

## 6. Testing

- Core: unit tests for module protocol, config round-trip/migration, profile and rule
  priority, guard triggers, identity by unit ID, module crash/restart, timeout.
- Modules: run standalone through the JSON harness against record/replay fixtures,
  including receiver paths and error responses. Hardware tests behind a flag, run
  manually; every write test restores the original value.
- UI: mock module declaring a superset of widget kinds; scripted snapshots (hot,
  unplugged, missing features, two identical devices, module missing). Golden
  screenshots per view and per widget kind, so a core change that breaks layout is
  caught. Every supported device must resolve a wireframe; a missing one renders a
  labelled placeholder, not an empty stage.
- Packaging: CI on clean Windows and Linux runners; portable/tarball/AppImage/installed;
  zero modules and bundled modules; desktop entry and udev rule present.
- Hotplug/resume: scripted disconnect/reconnect during a profile switch, both OSes.
- Permissions: Linux run as a normal user with the udev rule, and as a user without
  it (must show a clear permission error, not "no devices").
- Compatibility: an old-ABI or wrong-OS module is rejected with a clear Modules-screen
  error, not a crash.

## 7. Risks

- **Module is native code.** A bad module can do anything the user can. Mitigation:
  no auto-download, provenance + hash, explicit load consent, crash isolation, no
  vendor services or network in modules.
- **Protocol churn in the module API.** Version it from day one; reject mismatches;
  keep a compatibility test module.
- **Synapse or G HUB running at the same time** fights over the same settings.
  Detect and warn; auto-stop needs root/admin, so out of scope.
- **Wrong writes** to the EC or device memory. Mitigation: only send commands
  confirmed in RE, read back after every write, never guess ranges, back up onboard
  state before remapping.
- **GPL contamination.** Solaar is GPL-2.0. Reading it for protocol facts is fine;
  copying code into an MIT module is not. Review every borrowed line.
- **Linux HID permissions.** Without the udev rule the app sees nothing usable.
  Ship the rule, detect its absence, and print the exact fix.
- **Wayland.** Global hotkeys and window/tray behaviour differ per compositor.
  Hotkeys degrade; tray falls back to a window. Never crash.
- **Kernel HID drivers.** `hid-logitech-hidpp`/`hid-logitech-dj` may claim
  interfaces. Read-only is fine; a refused write is `Busy`, not a missing device.
- **AppImage + Slint.** GPU stack varies by host. Use the software renderer for the
  AppImage and keep femtovg/skia for native packages.
- **Logitech device DB drift.** Feature sets vary by PID and firmware. Descriptor
  data plus runtime probing, untested models labelled.
- **Widget vocabulary creep.** Every new control shape is a core change; if modules
  keep needing new kinds, the abstraction is wrong. Review quarterly.
- **librazer API churn.** Pin the git revision; it is used by the Razer module only.
- **SmartScreen.** Unsigned artifacts warn. Decide on a signing certificate before
  M13.
- **Module repo supply chain.** A compromised repo could ship a hostile module.
  Mitigation: Ed25519 index, per-asset hashes and signatures, pinned keys, rollback
  and expiry checks, no unapproved installs, provenance shown.
- **Wireframe art.** Tracing vendor product photography is a derivative-work risk.
  Use own photos or plain silhouettes; ship generic fallbacks; no logos.
- **VM / remote sessions.** HID passthrough fails; degrade to an empty device list.

## 8. Decisions and open questions

Decided:

- Name: Charlotte. Logo: `design/logo.svg`.
- Platforms: Windows 10/11 x64 and Linux x86_64 (X11 + Wayland), both first-class.
- Core/module split: core is device-agnostic; every laptop and peripheral family is
  a module; the Razer laptop is a module.
- Module isolation: out-of-process, JSON lines over stdio, one process per module.
  The core talks to a `ModuleHandle` trait so a `cdylib` transport can be added
  later without touching the engine or UI.
- Module formats: data-only (TOML) and code (any language), with an OS/arch filter.
- Tray: a small tray icon is the app's home. Left-click opens the window; right-click
  shows a short quick menu (perf mode, fan Auto/Manual, open, quit). Icon reflects perf
  mode; tooltip shows temps and fan RPM. Linux falls back to a window when the
  desktop has no StatusNotifier host.
- License: core MIT; per-module licence with a clean-room record.
- Packaging: Windows portable zip + per-user Inno installer; Linux AppImage +
  tarball + Nix flake; udev rule shipped; no admin/root.
- Logitech scope: G HUB, LGS, the primitive keyboard utilities, G933 ear-cup
  lighting, and any audio/keybind settings the device stores itself; Options+,
  SetPoint, Tune, host audio DSP, wheels, webcams, pairing, firmware flashing are out.
- Keybinds: device-side remap and onboard macros, no host input hooks.
- UI: three columns (nav, content, connected-device rail); home is a wireframe
  device stage; settings split into Application / All peripherals / Settings data;
  settings export is a single TOML bundle keyed by module and unit ID.
- Wireframes are module-shipped SVGs traced from device photography, with generic
  per-category fallbacks.
- Module distribution: signed static repo, core-only network, no unapproved installs.

Decide before the milestone named:

| # | Decision | Needed by | Recommendation |
|---|---|---|---|
| D1 | Remap architecture: device-side (HID++ reprog controls, Razer driver) or host-side hooks | M10 | Device-side first; host hooks only if macros are demanded |
| D2 | Windows autostart: `HKCU\...\Run` or Task Scheduler | M2 | `HKCU\...\Run`; Task Scheduler as fallback |
| D3 | Signing: buy Authenticode cert or ship unsigned with documented warning | M13 | Buy or reuse a cert; unsigned is a support burden |
| D4 | App update channel: manual check only, or opt-in auto-download | M13 | Manual check, signed manifest |
| D5 | Onboard-state backup format and whether restore is automatic | M9 | Explicit user action, file exported per device |
| D6 | Module provenance enforcement: warn only, or require a signed `CLEANROOM.md` hash | M1 | Warn only in v1 |
| D8 | Slint renderer per package: software for AppImage, femtovg/skia for native | M2 | As stated |
| D9 | Module auto-update: notify only, or apply installed-module updates automatically | M11 | Notify by default; auto-apply is a toggle |
| D10 | Third-party repo support: user-added URL + fingerprint, or official only | M11 | Allow, with fingerprint re-confirm on change |

## 9. Implementation status

Status against the current tree. Run `just test` for the current test count;
counts are not restated here.

| Area | State | Crate / path |
|---|---|---|
| Workspace + dev shell | done | `Cargo.toml`, `flake.nix`, `justfile` |
| Module protocol v1 + host + mock + CLI | done | `crates/device-core`, `crates/module-host`, `crates/core`, `modules/mock`, `docs/MODULE-PROTOCOL.md` |
| Platform layer | done | `crates/platform`, `docs/PLATFORM.md` |
| HID transport (hidapi) | done | `crates/hid`, `docs/HID.md` |
| Protocol framing (Razer, HID++) | done, unit-tested only | `crates/codecs` |
| Config, profiles, rules, history, guards | done | `crates/engine`, `docs/CONFIG.md` |
| Repo tooling (keygen/sign/verify/build) | done, 11 Node tests | `tools/repo`, `docs/MODULE-REPO.md` |
| Repo client (Rust verify/install) | done, incl. per-asset signature; tests in `crates/repo/tests/repo.rs`; no network fetch (see Known gaps) | `crates/repo`, `docs/REPO-CLIENT.md` |
| UI shell + live modules | functional, apply wired via worker thread; visual polish in progress. Single `charlotte` binary: no args starts the Slint window, CLI flags forward to `charlotte_core::run` | `crates/app` (`src/main.rs`, `src/worker.rs`) |
| HID probe | enumeration recorded on G502 X/G512/G933 on 2026-12-04; that record predates the G502 HERO hardware run below | `charlotte --probe`, `docs/FINDINGS-logitech.md` |
| Razer laptop module | implemented, sim-tested; unverified on Blade hardware | `modules/razer-laptop` (`CLEANROOM.md`) |
| Razer keyboard / Kraken modules | implemented; each has its own hardware record in its `CLEANROOM.md` | `modules/razer-keyboard`, `modules/razer-kraken` |
| Logitech RE | LGS 9.02.65 obtained, 90 device manifests, profile/keybind format decoded; G512/G502 X still need G HUB | `docs/FINDINGS-logitech.md` |
| Logitech module | implemented; `0x8100` onboard profiles, button bindings and macros verified on a real G502 HERO on 2026-12-09. G502 X DPI set/read-back and G512 lighting modes (fixed/breathing/cycle/off, all read back) were live-verified against the attached units in Dec 2026. Other settings are gated on probe answers; G933 remains unverified | `modules/logitech-hidpp`, `crates/hidpp` |
| Wireframes | traced from product photos; noise cleanup in progress | `modules/*/wireframes`, `docs/WIREFRAMES.md` |
| Packaging scripts (Linux tarball/AppImage, Windows zip/Inno) | done, smoke-tested with a stand-in binary; see `docs/PACKAGING.md` for what CI actually runs | `packaging/` |
| Tray, hotkeys | tray done in the app shell (Slint `SystemTrayIcon`, close-to-tray/start-minimized wired); hotkeys not started | `crates/app/src/tray.rs`, `crates/platform` traits |

Known gaps:

- Tray and hotkeys: not implemented. The `close_to_tray` toggle in
  `crates/app/src/state.rs` is reserved for a future tray integration.
- Per-key lighting (`0x8081`): not implemented. The G512's 5x15 layout is in the
  static descriptor only; no per-key setting is emitted.
- Repo network fetch: open. `crates/repo` is inert by design (no network access,
  no threads — `crates/repo/src/lib.rs`); no fetch implementation was found in
  `crates/core` or `crates/app`.
- G933: no hardware feature verification is recorded in-tree. Its descriptor
  entry and zones come from vendor manifests (`modules/logitech-hidpp/CLEANROOM.md`).
- Razer Blade (laptop module): unverified on hardware; tests use librazer's
  simulated EC (`modules/razer-laptop/CLEANROOM.md`).
- `0x1b04` controls are read-only: `setCidReporting` is deliberately not
  implemented (`crates/hidpp/src/features/controls.rs`).
- HID++ notifications are not parsed on the interrupt pipe; the Logitech
  module's `events` polls battery at most once per 5 s and otherwise times out
  (`modules/logitech-hidpp/src/main.rs`).
- Module host does not service `hid.*` calls from modules; protocol v1 has no
  HID RPC and modules open their own handles (`docs/MODULE-PROTOCOL.md` §10).
