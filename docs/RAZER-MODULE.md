# razer-laptop module

Charlotte code module for Razer Blade laptops. It wraps
[`librazer`](https://github.com/sqmagellan/razer-ctl) (pinned git revision
`3176a48`) and exposes the EC's performance, fan, lighting and battery-limit
registers as Charlotte settings.

- Protocol: module v1 (`docs/MODULE-PROTOCOL.md`)
- Entry: `modules/razer-laptop/bin/razer-laptop`
- Rust crate: `modules/razer-laptop`
- Clean-room statement: `modules/razer-laptop/CLEANROOM.md`

## Supported models

The list is librazer's `descriptor::SUPPORTED` table, matched by the BIOS model
number (`RZ09-…`, read from `/sys/devices/virtual/dmi/id/product_sku` on Linux
and from the registry on Windows). The **Blade 15 (2022)** is the model this
module was written for.

| Model | SKU prefix | PID | Manual fan (RPM) | Descriptor features |
|---|---|---|---|---|
| Razer Blade 15 (2022) | `RZ09-0421N` | `0x028a` | 3500–5000 | battery-care, fan, kbd-backlight, kbd-lighting, lid-logo, lights-always-on, perf |
| Razer Blade 17 (2022) | `RZ09-0423` | `0x028b` | 3500–5000 | same |
| Razer Blade 14 (2023) Mercury | `RZ09-0482X` | `0x029d` | 2200–5000 | battery-care, fan, kbd-backlight, kbd-lighting, lights-always-on, perf |
| Razer Blade 16 (2023) Black | `RZ09-0483T` | `0x029f` | 2000–5000 (measured) | battery-care, fan, kbd-backlight, kbd-lighting, lid-logo, lights-always-on, perf |
| Razer Blade 16 (2023) | `RZ09-0483U` | `0x029f` | 2000–5000 (measured) | same as above |
| Razer Blade 18 (2023) | `RZ09-0484U` | `0x02a0` | 2200–5000 | battery-care, fan, kbd-backlight, kbd-lighting, lid-logo, lights-always-on, perf |
| Razer Blade 16 (2024) | `RZ09-0510S` | `0x02b7` | 2200–5000 | battery-care, fan, kbd-backlight, kbd-lighting, lid-logo, lights-always-on, perf |
| Razer Blade 16 (2025) 5070/5080/5090 | `RZ09-05286/8/9` | `0x02c6` | 2200–5000 | battery-care, fan, kbd-backlight, kbd-lighting, lid-logo, lights-always-on, perf |

An `RZ09-` machine that is not in the table is still tried, through librazer's
generic fallback descriptor: every feature is offered, the fan envelope comes
from librazer's per-PID fallback table (or 2200–5000 when the PID is unknown),
and any control the EC lacks answers `unsupported` and is hidden after the
capability probe. `unit_id` is the serial when the platform exposes one, else the
catalogue SKU; an uncatalogued fallback gets no `unit_id` rather than a
misleading shared one.

## Settings

Only what the descriptor or the read-only probe says exists is declared. A panel
with no keys is not emitted, so there is no empty Lighting or Battery tab.

| Key | Widget | Range / options | Notes |
|---|---|---|---|
| `perf.mode` | enum | `balanced`, `performance`, `custom`, `silent` | Wire values 0/2/4/5 only. Values 6 (`battery`) and 7 (`hyperboost`) are read and named but never offered or written: they have no Synapse name on this PID (`docs/FINDINGS.md` §2.2). |
| `perf.cpu_boost` | enum | `low`, `medium`, `high`, `boost`, `overclock` | Only accepted while `perf.mode` is `custom`; the EC requires it. |
| `perf.gpu_boost` | enum | `low`, `medium`, `high` | Custom mode only. GPU levels above `high` are unverified. |
| `fan.mode` | enum | `auto`, `manual` | Sent in the same packet as the current perf mode so it is not lost. |
| `fan.rpm` | slider | descriptor range, step 100 RPM | Blade 15 2022: 3500–5000. Values are rpm/100 on the wire. Only meaningful in `manual`; in `auto` the key is absent from `read` rather than showing a stale set point. |
| `battery.limit` | slider | 50–100 %, step 1 | Battery Health Optimizer. 100 % = no limit. librazer verified the EC accepts every integer 50–100; 50 is the hard floor. |
| `light.brightness` | slider | 0–100 %, step 10 | EC register is 0–255; converted with librazer's documented rounding. `actual` is the percent read back. |
| `light.effect` | enum | `off`, `spectrum`, `wave`, `breathing` | EC-animated effects (`0x0f02`/`0x0f82`). Static colour needs a host-written frame and is not exposed. |
| `light.logo` | enum | `off`, `static`, `breathing` | Lid logo. |
| `fan1.rpm`, `fan2.rpm` | readout | RPM | Only if the tachometer probe succeeded. Also sent as sensors. |
| `temp.cpu`, `temp.gpu` | readout | °C | EC `0x0d85`; only if the probe succeeded. Also sent as sensors. |
| `power.source` | readout | `battery`, `usb-c`, `main` | EC `0x078c`; only if the probe succeeded. |
| `power.charger_w` | readout | W | From the same reply; omitted when its code is unknown. |

Panels, in order: **Performance** (`perf.*`), **Fans** (`fan.*`, tachometers,
temperatures), **Lighting** (`light.*`), **Battery** (`battery.limit`, power
readouts).

### Deliberately absent

- **Display.** There is no EC display control. Synapse changes the refresh rate
  through Windows display APIs, not the EC, and this module does not touch the
  display. No Display panel is declared.
- **GPU/MUX mode.** `0x0d09` is medium-confidence, changes the boot graphics
  path and needs a restart; out of scope.
- **Max Fan**, **device/driver mode**, **Fn lock**, **touchpad**, **per-key
  frames**, **charge-to-full-once**: not exposed. Driver mode disables the
  native Fn keys and is not a lighting toggle.
- **Microsoft/Synapse-style presets**: no per-power-source or per-app profiles,
  no hotkey cycling. Those are software policy, and the core owns profiles.

## Behaviour

- Every `apply` writes, then re-reads the whole state and returns the value the
  device actually reports. Requests outside the descriptor range, off the 100 RPM
  step, outside 50–100 %, unknown enum values or unknown keys are rejected
  (`rejected`) or `unsupported` before a write is attempted.
- Error mapping: EC status `0x05` → `unsupported`; `0x01`/`0x04`, bus mismatch
  and transport failures → `busy`; `0x03` → `rejected`.
- `events` long-polls. The EC is read **at most once every 2 s**; a host timeout
  shorter than the remaining wait returns `{"timeout":true}` and the next call
  resumes. Events cover mode/boost, fan mode/set point, charge limit and lighting
  only; tachometers, temperatures and charger wattage are live readouts, not
  events.
- `enumerate` re-checks that the open device still answers; if it does not, the
  module re-runs librazer detection. With no Razer laptop attached it returns
  `{"devices":[]}` and the module still reports `loaded` to the core.

## Running it against a Blade

Build the module, install the binary where the manifest expects it, and let the
core list modules (works with no Razer hardware: one module, zero devices):

```sh
cargo build -p razer-laptop
mkdir -p modules/razer-laptop/bin
cp target/debug/razer-laptop modules/razer-laptop/bin/razer-laptop

cargo run -p charlotte-app -- --list-modules
# razer-laptop ... loaded
```

On the laptop, talk to the module directly (the id is `razer-` plus the USB PID;
a Blade 15 2022 is `razer-028a`):

```sh
printf '%s\n' \
  '{"v":1,"op":"hello","abi":1}' \
  '{"op":"enumerate"}' \
  '{"op":"read","id":"razer-028a"}' \
  '{"op":"shutdown"}' \
  | modules/razer-laptop/bin/razer-laptop
```

Linux needs read/write access to the Razer `hidraw` node (udev rule or a group
that owns it); a node that cannot be opened surfaces as `busy`, not as a missing
device. Synapse/razer-ctl running at the same time will fight over modes: close
them before testing writes.

## Verification status

**Hardware-unverified.** No Razer laptop was attached while this module was
written. Tests use librazer's simulated EC and a synthetic model fixture; see
`modules/razer-laptop/CLEANROOM.md` for the exact list of unproven behaviour.
The first hardware run should confirm detect, read, one perf change, one manual
fan set, charge limit and keyboard lighting, each read back.
