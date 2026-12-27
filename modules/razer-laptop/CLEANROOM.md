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

## Sim coverage audit (2026-12-10)

Scope: `tests/sim_ec.rs` + `tests/fixtures/blade15-2022-ec.json` against
everything the module declares (`src/caps.rs`). Method: code reading of the
module and of librazer's `sim` model (fixture format, `Support`/`Fault`
vocabulary); tests below were added where a gap was closable in sim only.
"Sim-proven" means *this code's mapping* over librazer's simulated EC. It
never means the hardware answered.

Declared surface: 9 writable keys (`perf.mode`, `perf.cpu_boost`,
`perf.gpu_boost`, `fan.mode`, `fan.rpm`, `battery.limit`, `light.brightness`,
`light.effect`, `light.logo`) and 6 probe-gated readouts (`fan1.rpm`,
`fan2.rpm`, `temp.cpu`, `temp.gpu`, `power.source`, `power.charger_w`), in
panels performance/fans/lighting/battery.

**Sim-proven (mapping):**

- Enumerate: id/model/pid/wireframe, all four panels, fan envelope
  3500–5000 and charge range 50–100 from the descriptor, perf options
  balanced/performance/custom/silent, no display panel.
- Read: every fixture register maps to state/sensors (perf performance,
  fan auto, battery 80, brightness 128→50%, effect spectrum, logo static,
  fan actuals 2800/3000, temps 62/48 from the synthetic `[2,62,48,0,0]`
  reply, power main/230 W from the synthetic `[13,13]` reply).
- Apply + read-back for all 9 writable keys, including effect `off` and
  logo `off` (power-write-only path), and boost keys appearing after
  switching to custom.
- Conditional absence on read: boost keys hidden outside Custom,
  `fan.rpm` hidden in Auto.
- Validation: fan RPM below range / off-step / in Auto, charge limit
  below 50, boost outside Custom, read-only and unknown keys.
- Probes (added 2026-12-10, mutated fixture models): `0x0d85`/`0x078c`/
  `0x0d88` answering NotSupported hides temps/power/fan-actual
  settings, state and sensors while panels survive; `0x0d82` NotSupported
  makes `read` fail `unsupported` instead of returning a snapshot; wire
  perf modes 6/7 read back named (`battery`/`hyperboost`) but are neither
  offered in caps nor writable.
- Events: quiet poll times out; an external charge-limit change surfaces
  as one `battery` event. Fixture `rules` cover all 19 commands the module
  issues on the read/apply paths (`sim.gaps()` empty after read).

**Unit/scripted only (not through the sim EC):** descriptor-absent
features omit keys/panels (hand-built descriptor), librazer error →
protocol-code mapping (NotSupported/Busy/Failure/Timeout), hello
version/ABI, unknown-device and shutdown handling.

**Still not sim-covered (remaining sim gaps, not hardware claims):**

- Fault injection end-to-end. The fixture has `"faults": []` and no
  rule uses `failure`/`mismatch`/`ignored` support, although the sim
  model offers them plus `Busy`/`FailZone2`/`IgnoreWrites`/
  `ChargeReadsOffOnce`/`LoneZoneZero` faults. So a busy- or
  failure-answering EC, a write the EC silently ignores, and the
  lagging read-backs (perf-mode confirm; librazer's ~9-read charge-limit
  confirm) are unit-mapped but never driven through the module.
- Unusual read values: `0x0d82` zones disagreeing, unknown keyboard
  effect id (`0x0f82` → `None` → key omitted), temps count 0/1
  (fixture replies count 2 only), power-source codes other than mains
  230 W, per-zone fan-probe asymmetry, manual-fan behaviour restricted
  to observed perf modes (fixture assumes `manual: honored` in every
  mode, inside its own 3500–5000 envelope — an assumption, recorded in
  the fixture's `evidence` string).
- Descriptor variants through sim: the fixture always resolves the
  catalogued RZ09-0421N full feature set. Other Blade PIDs and
  feature-poor descriptors are covered only by the hand-built-descriptor
  unit test; the Linux DMI-serial `unit_id` path and the real
  `ec::detect()` HID path have no sim coverage at all, and the 2 s
  event-poll floor is bypassed in sim tests by design.
- Module lifecycle edges in sim: enumerate-after-death re-detect, and
  an `events` poll with no cached snapshot.

**Hardware-pending (unchanged, everything):** detection of a real
Blade 15 (2022) `0x028a`; whether its EC implements `0x0d85`/`0x078c`
at all; every write being accepted rather than ignored/clamped by this
chassis (other-Blade measurements in `docs/FINDINGS.md` do not transfer);
manual fan honoured at a set point; charge-limit and mode persistence
across suspend/replug; visible keyboard/logo effects.
