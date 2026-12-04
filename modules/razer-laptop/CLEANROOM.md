# Clean-room statement: razer-laptop

This module is a **thin wrapper around `librazer`**, the library of
[razer-ctl](https://github.com/sqmagellan/razer-ctl). It is pinned to the git
commit `3176a488c764c01967a9fa006ede1297f43caba2`.

## What this crate contains

- `src/ec.rs` – a narrow, object-safe wrapper over the `librazer::command`
  functions this module uses (perf/fan mode, boost, charge limit, keyboard
  brightness and effect, logo, temperatures, power source).
- `src/caps.rs` – capability/panel descriptors built from librazer's per-model
  `Descriptor` (`features`, `fan_rpm_range`) and from a read-only capability
  probe.
- `src/state.rs` – conversion between librazer's typed values and the Charlotte
  state map, `apply` validation, and event diffs.
- `src/protocol.rs`, `src/module.rs`, `src/main.rs` – module protocol v1 framing
  and dispatch.
- Unit tests and one integration test under `tests/`, using librazer's `sim`
  feature and a **synthetic** EC fixture.

## What was not done

- No vendor code was copied, decompiled, or transplanted. The HID packet format,
  command ids, transaction id, CRC and retry policy all stay inside `librazer`
  (MIT). This crate never builds a `Packet`, never opens a HID handle itself and
  never talks to `hidapi` directly.
- No command id, fan range, mode name, charge-limit encoding or status-code
  meaning was invented here. They come from `librazer`'s source and from
  `docs/FINDINGS.md`, which records what was read from Synapse's own code/logs.
- No decompilation or packet reverse-engineering was done for this module. The
  only original work is the adapter layer: mapping existing typed values onto
  Charlotte setting keys, panels, validation and events.

## Licence

`librazer` is MIT-licensed. razer-ctl's README documents that the Razer laptop
protocol was already reverse-engineered by that project (and before it by
OpenRazer and razer-laptop-control). This module inherits no GPL code: it does
not link OpenRazer or razer-laptop-control.

## Hardware verification status

**Unverified on hardware.** No Razer laptop was attached to the machine this
module was written on. Everything below is therefore unproven against a real EC:

- detection and enumeration on a Blade 15 (2022), PID `0x028a`;
- every read and every write path;
- the capability probe for temperatures, power source and fan tachometers;
- the 2 s event-poll floor and the event diffs;
- the assumption that a Blade 15 2022's EC supports the read-only `0x0d85`
  temperature and `0x078c` adapter-level commands (both are guarded: a
  `NotSupported` answer simply hides the readout).

The integration test runs against librazer's **simulated** EC with a synthetic
model file (`tests/fixtures/blade15-2022-ec.json`). That fixture is not a
capture: its register values and its "manual fan honoured" setting are made up
for testing the mapping. It only asserts what the *code* does with register
values, never that the hardware produces them.

The first real-hardware run must confirm, at minimum: detect/enumerate, a
read snapshot, one perf-mode change with read-back, one manual fan set with
read-back, charge limit and keyboard lighting. Until then treat every write as
capable of being rejected or clamped by the EC, which is why every write reads
its value back.
