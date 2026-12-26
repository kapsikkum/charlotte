# Charlotte

Vendor-neutral control for Razer laptops and Logitech G-series peripherals. One
native app, no account, no telemetry, no vendor services. A small core plus
drop-in **modules** that contain all device knowledge.

Charlotte is a clean-room replacement for Razer Synapse, Logitech G HUB, and
Logitech Gaming Software. It talks user-space HID only: no kernel driver, no vendor
DLL, no background service.

## Status

Early. The platform and device modules are built; several hardware
verifications and features remain open.

| Works | Not yet |
|---|---|
| Module protocol v1, host, mock module, CLI | Tray, hotkeys |
| Real modules: Logitech HID++, Razer laptop/keyboard/Kraken, Audio (PipeWire), RØDE USB | Per-key lighting (`0x8081`) |
| Config, AC/battery profiles, per-app rules, history, guards | Repo network fetch (the Rust client verifies/installs but does no fetching) |
| HID transport + Razer/HID++ framing, unit-tested | Hardware verification for G933 and the Razer Blade laptop module |
| Slint UI with live module data; settings apply via a worker thread. Single `charlotte` binary forwards CLI flags | Inno Setup / AppImage execution in CI (see `docs/PACKAGING.md`) |
| Logitech `0x8100` onboard buttons/macros verified on a real G502 HERO (2026-12-09) | HID++ notification parsing (battery polling fallback only) |
| Module repo tooling + Rust client (signed index, staged install, tested) | Real device wireframes |
| Photo → wireframe tracer | |
| Packaging scripts + release workflow (Linux tarball, Windows portable zip, Flatpak) | |

`PLAN.md` §9 has the exact state. `modules/*/CLEANROOM.md` records, per module,
what has been verified on hardware.

## Layout

```
crates/
  app/          Slint UI, the `charlotte` binary
  core/         CLI (dump, set, probe, modules)
  device-core/  types shared with modules
  module-host/  process host, stdio JSON protocol
  platform/     paths, autostart, lock, permissions, hotplug
  hid/          hidapi transport
  codecs/       Razer command class, HID++ 1.0/2.0
  engine/       config, profiles, rules, history, guards
  repo/         signed index verify, archive install
modules/
  mock/             fake keyboard + mouse, used by tests and the UI (dev_only)
  logitech-hidpp/   Logitech G-series over HID++
  razer-laptop/     Razer Blade laptops
  razer-keyboard/   Razer keyboards
  razer-kraken/     Razer Kraken (HID LampArray)
  audio-pipewire/   PipeWire audio / headset EQ (Linux)
  rode-usb/         RØDE USB audio (Linux)
docs/           protocol, config, platform, packaging, RE findings
tools/repo      keygen, sign, verify, build index (Node)
tools/trace     photo → stroke-only SVG
design/         logo, wireframe contact sheet
```

Modules are executables speaking line-delimited JSON over stdio. A module adds a
device family with no core change. See `docs/MODULE-PROTOCOL.md`.

## Development

Nix flake is the supported environment:

```sh
nix develop
just test      # cargo test --workspace
just check     # clippy -D warnings
just dump      # load modules, print devices
just probe     # enumerate HID, read-only feature walk
```

Without Nix, you need Rust 1.85+, a C compiler, and the usual GUI headers
(`fontconfig`, `freetype`, `libxkbcommon`, Wayland/X11) for the Slint build.

Linux needs a udev rule for unprivileged HID access:

```
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="046d", TAG+="uaccess"
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="1532", TAG+="uaccess"
```

## Design rules

- Core has no vendor names, PIDs, or HID payloads.
- The UI renders module-declared panels and settings; no `if model == ...`.
- Never write a value the device has not been verified to accept.
- Device-side settings (remap, macros, onboard profiles) over host hooks.
- Modules carry `CLEANROOM.md`: sources, hardware verification, no vendor code.
- Core MIT. Module licences separate.

## Docs

- `PLAN.md` — architecture, milestones, decisions
- `docs/MODULE-PROTOCOL.md` — module API v1
- `docs/CONFIG.md` — settings file
- `docs/MODULE-REPO.md` — signing and distribution
- `docs/PACKAGING.md` — artifacts and paths
- `docs/PERMISSIONS.md` — HID access on Linux/Windows, one-prompt udev helper
- `docs/FINDINGS*.md` — reverse-engineering notes

## License

MIT for the core. Modules are independent and may carry their own licence.
The bundled Inter typeface is under the SIL Open Font License 1.1, see
`crates/app/ui/fonts/`.
