# HID++ 2.0 support

Status: implemented against public protocol references. The `0x8100`
onboard-profile path has been verified on a real G502 HERO (2026-12-09; see
`modules/logitech-hidpp/CLEANROOM.md`), and per-key lighting (`0x8080`) was
verified on a real G512 on 2026-12-10 (probe, one-key write with read-back,
and restore). Other features are implemented from public layouts and gated
on probe answers; §6 lists what remains unverified.
This document records what the code does, which function numbers it uses, and
which parts are inferred.

Crates:

- `crates/codecs/src/hidpp.rs` — report framing (short `0x10`, long `0x11`).
- `crates/hidpp` (`charlotte-hidpp`) — transport trait, device index detection,
  `IRoot.getFeature` resolution, feature wrappers, static descriptor table.
- `modules/logitech-hidpp` — module protocol v1 binary (no UI).

## 1. Framing and transport

Every frame is built with `charlotte_codecs::hidpp::Report`:

| Byte | Short `0x10` | Long `0x11` | Very-long `0x12` |
|---|---|---|---|
| 0 | report id | report id | report id |
| 1 | device index | device index | device index |
| 2 | feature index | feature index | feature index |
| 3 | function (high nibble) + software id (low nibble) | same | same |
| 4.. | up to 3 parameters, zero padded | up to 16 parameters, zero padded | up to 60 parameters, zero padded (64 bytes total) |

The very-long report is additive framing: the codec picks the smallest report
that fits the parameter list, so short/long frames are unchanged. It exists
for `0x8080` (below), whose frames carry up to 14 keys.

`charlotte-hidpp::HidppTransport` is one round trip:

```rust
fn request(&mut self, report: &[u8], timeout_ms: i32) -> Result<Vec<u8>, HidppError>;
```

The implementation for `charlotte_hid::Handle` writes the framed report with
`Handle::write`, then reads with `Handle::read_timeout` until a report with the
same device index arrives or the timeout expires. Reports for other receiver
slots are ignored. `timeout_ms = 0` polls once. The same `read_timeout` path
backs `next_report`, which reads a report without sending anything; that is
how unsolicited notifications are awaited (see §3).

Feature requests use a rolling software id `1..=0x0f`. A reply whose feature
index is `0xff` is an error reply; parameter byte 2 is the HID++ error code.

`HidppError` is deliberately coarse:

| Variant | Meaning |
|---|---|
| `NoReply` | timeout, or a reply for another device |
| `PermissionDenied` | `/dev/hidraw*` access refused |
| `Io(String)` | lower-level transport failure |
| `Short` | buffer too short or a payload that does not parse |
| `Error(u8)` | device error reply, raw code preserved |
| `Unsupported` | feature or function absent (`0x09`) |

## 2. Device index and feature resolution

`Device::new(transport)` sends a root ping (`feature 0x0000`, function 1,
parameters `[0, 0, mark]`) to index `0x00`, then to `0xff`; the first reply whose
mark byte matches wins. `0x00` is treated as a directly attached device and
`0xff` as a receiver route. This crate does not walk receiver slots 1..6.

`IRoot.getFeature` is feature `0x0000`, function 0, parameters
`[id_hi, id_lo]`; the reply is `[feature_index, type, version]`. Resolution is
cached per feature id, including absence. An error reply, no reply, or feature
index 0 means the feature is absent and no setting is emitted for it.

A `Device` exposes typed accessors; each resolves its feature before the first
request and returns `Unsupported` if it is not present.

## 3. Implemented features

Function numbers are zero-based, as on the wire.

### `0x0003` DEVICE_FW_VERSION

- fn 0 `getEntityCount`: reply `[count]`.
- fn 1 `getEntityInfo(index)`: reply
  `[index|kind, name0, name1, name2, major, minor, build_hi, build_lo, ...]`.
- Only kinds 0 and 1 are shown as firmware. Version text is `MM.mm`, plus
  `.BBBBB` when the build is non-zero.
- `device.firmware` joins entities as `"RQM 23.01.B001E, ..."`.

### `0x0005` DEVICE_NAME

- fn 0: reply `[length]`.
- fn 1 `getDeviceName(offset)`: reply is the name fragment starting at `offset`.
- Name is read in fragments, capped at 128 bytes, trailing NULs removed.

### `0x1004` UNIFIED_BATTERY

- Status is read from fn 1. If fn 1 fails, fn 0 is tried with the same layout and
  validation. *The fn-0 fallback is inferred*; on the standard feature fn 0 is a
  capability query, not a status query.
- Reply validation: at least 3 bytes, level `0..=100`.
- Level `0` means "unknown" and is reported as absent, matching Solaar.
- Status byte: `0` discharging, `1` recharging, `2` almost full, `3` full,
  `4` slow recharge, `5` invalid, `6` thermal.
- `charging` is true for `1` and `4`. `external_power` is true for `1..=4`, so a
  full battery on AC is on external power but not charging.

### `0x1814` REPORT_RATE

**Function numbers:** fn 1 get, fn 2 set. Fn 0, when it answers, is the supported
rate bit mask.

**Rate direction:** the code is the report period in milliseconds. Bit 0 / code 1
is 1 ms = 1000 Hz; code 2 = 500 Hz, 4 = 250 Hz, 8 = 125 Hz. libratbag's
`hidpp20.h` states this explicitly ("bit 0 equals 1ms, bit 1 2ms, ..."), and
Solaar's `ReportRate` uses the same direction. The task brief listed
`1/2/4/8 = 125/250/500/1000`; that order is inverted relative to the protocol and
is **not** used here.

**Caveat:** in current Solaar feature maps `0x1814` is `CHANGE_HOST`; adjustable
report rate is `0x8060`. The code probes `0x1814` first, then `0x8060`
(`crates/hidpp/src/features/report_rate.rs`). If fn 1 does not return one of
the four known rate codes, the setting is absent rather than exposing nonsense.
On the attached units both answer report rate via the `0x8060` read path (see §6).

### `0x2201` ADJUSTABLE_DPI

- fn 0 `getSensorCount`: reply `[count]`.
- fn 1 `getSensorDpiList(sensor)`: reply starts with the sensor index, then
  big-endian entries terminated by `0`. A value above `0xE000` is
  `0xE000 + step`, not a DPI.
- fn 2 `getSensorDpi(sensor)`: reply `[sensor, dpi_hi, dpi_lo, default_hi, default_lo]`.
- fn 3 `setSensorDpi(sensor, dpi_hi, dpi_lo)`.
- Only sensor 0 is exposed. Values are clamped to the range reported by fn 1 when
  available, otherwise to the descriptor's nominal range; both are then snapped
  to the device step. `apply` reads fn 2 again and returns the device's value.
- An unknown device with no fn-1 range and no table entry gets **no** DPI setting.

### `0x8070` COLOR_LED_EFFECTS

**Function numbers:** fn 0 `getInfo`, fn 1 `getZoneInfo`, fn 2 `getEffectInfo`,
fn 3 `setZoneEffect`, fn 14 `getZoneEffect`. The task brief listed info/zone/get/set
as 1/2/3/4; those are the same operations shifted by one and do not match the
public layout. This module uses the libratbag/Solaar numbering above.

- fn 0: `[zone_count, nv_caps_u16, ext_caps_u16]`.
- fn 1 `getZoneInfo(index)`: `[index, location_u16, effect_count, persistency]`.
- fn 14 `getZoneEffect(index)`: `[index, mode, 10 effect bytes]`.
- fn 3 `setZoneEffect`: long report
  `[zone, mode, 10 effect bytes, 1]`; the trailing `1` asks the device to persist
  to flash.
- Effect modes: `0x00` off, `0x01` fixed, `0x02` breathing, `0x03` cycle,
  `0x04` wave, `0x05` starlight, `0x0a` custom. This module writes off, fixed,
  breathing and cycle; the others are read and surfaced as `unknown` rather
  than guessed.
- The feature is exposed only when `getInfo` parses, at least one zone parses,
  and that zone's current effect parses. Zones that fail are skipped.
- Zone ids come from the device location code: `primary`, `logo`, `left`,
  `right`, `combined`, `primaryN`.

Wire formats written:

| Mode | Effect bytes |
|---|---|
| off | all zero |
| fixed | `R G B 0 0 0 0 0 0 0` |
| breathing | `R G B period_hi period_lo 0 intensity 0 0 0` |
| cycle | `0 0 0 0 0 period_hi period_lo intensity 0 0` |

`intensity` is `1..=100`; the device treats 0 as 100, which is normalised on read.

### `0x8080` PER_KEY_LIGHTING

Keys are addressed by `(key_type, key_id)`: a single-bit `u16` key type and a
`u8` key id (a USB HID usage on the keyboard key type). This is the legacy
per-key feature; `0x8081` is a different, zone-addressed family that the G512
does not answer.

| Function | Name | Request parameters | Reply |
|---|---|---|---|
| 0 | `getInfo` | — | `type_flags_u16BE` at byte 0 |
| 1 | `getKeyTypeInfo` | `key_type_u16BE` | `key_count_u16BE`, then 3 parameter bytes |
| 2 | `getKeyColors` | `key_type_u16BE, start_index_u16BE, 0` | very-long: echoed `(key_type, start)` header, then 14 × `(key_id, R, G, B)`; `key_id 0` is padding |
| 3 | `setKeyColors` | `key_type_u16BE, count_u16BE, count × (key_id, R, G, B)` | echoes the request; at most 14 entries per frame |
| 5 | `flushLeds` | empty | commits the staged colours; error `0x08` (busy) is retried briefly |

Function 3 payloads of more than three entries do not fit a long report, so
they ride the very-long report; the codec selects the report size from the
parameter count. Writes are sent one frame at a time, waiting for each reply,
then flushed once. There is no per-key read in the `0x8081` style: function 2
is the read-back, and a write whose read-back disagrees is a verify error.

The function-1 count is informational and is **not** used as a gate: on the
G512 it reports 104 keyboard keys and 3 indicator keys, while function 2
lists 111 keyboard ids and 5 indicator ids. Function 2 is the authority for
which keys exist; paging stops at the first empty page.

**Verified on a G512 (`046d:c33c`, hidraw node answering at device index
`0xff`, feature index `0x0c`, version 2), 2026-12-10:**

- `0x8080` present; `0x8081` absent (root `getFeature`).
- fn 0 flags `0x0041` (keyboard `0x01`, indicators `0x40`).
- fn 1: keyboard count 104, indicators 3; fn 2: keyboard ids
  `4..=101, 135..=139, 224..=231` (111), indicator ids `1..=5`, all colours
  initially `(0,0,0)`.
- One key (usage 4) set to `#ff00ff` via fn 3 + fn 5 read back as `#ff00ff`
  via fn 2; the `0x8070` zone effect was byte-identical before and after.
  The key was then restored to black and read back black.
- Not verified: persistence across a replug (no persistence byte was observed
  in the fn 3/fn 5 payloads), and the identities of the indicator keys.

The feature is exposed only when fn 0 flags name a known key type, fn 1
answers for it, and fn 2 lists at least one live key.

### `0x1300` LED_CONTROL (legacy)

Used only when `0x8070` is absent.

- fn 0 `getLedCount`: reply `[count]`.
- fn 4 `getLedState(0)`: `[index, mode_hi, mode_lo, ...]`.
- fn 5 `setLedState`: `[index, mode_hi, mode_lo, blink_index_u16, on_u16, off_u16]`.
- Modes: `0x01` off, `0x02` on, `0x80` breathing (treated as on).
- This feature has no percentage brightness. The module exposes
  `lighting.brightness` as `0` or `100` with step 100 and returns the quantised
  read-back value, never a fake linear level.

### `0x1b04` REPROG_CONTROLS_V4

- fn 0 `getCount`: reply `[count]`.
- fn 1 `getCidInfo(index)`:
  `[control_id_u16, task_id_u16, flags, pos, group, group_mask, extra_flags]`.
  Flags byte: mouse `0x01`, fkey `0x02`, hotkey `0x04`, fn-toggle `0x08`,
  reprogrammable `0x10`, divertable `0x20`, persistently divertable `0x40`,
  virtual `0x80`; extra-flags bit 0 is the raw-XY capability.
- fn 2 `getCidReporting(cid)`:
  `[control_id_u16, flags, remapped_u16, flags_high]`; flags bit 0 diverted,
  bit 2 persistently diverted, bit 4 raw-XY diverted. `remapped` is the
  target control id, or 0 for "itself".
- fn 3 `setCidReporting(cid, flags, remap)`: five parameter bytes
  `[cid_u16, flags, remap_u16]` in a long report. Each flags value bit has a
  sibling valid bit (divert `0x01`/`0x02`, persist `0x04`/`0x08`, raw-XY
  `0x10`/`0x20`); flags without a valid bit are left unchanged. `remap` is
  the target control id, the control's own id to restore its default, or 0
  to keep the current mapping. The device echoes the request packet.
- Only targets the source control's group mask names (group mask bit
  `1 << (group - 1)`) plus the control itself are written; anything else is
  refused before writing. Divert/persist/raw-XY state is preserved.
  `apply` writes only buttons whose effective mapping changes, verifies by
  read-back, and rolls earlier writes back if a later one fails.
- Hardware (2026-12-10, details in `modules/logitech-hidpp/CLEANROOM.md`):
  the write/read-back path was proven on a G512 (divert toggle, self-remap,
  restore byte-identical). The G502 X firmware has no `0x1b04` feature at
  all, and the G512's probed table offers no non-self target (all group
  masks zero), so `buttons.map` is writable on neither unit today: absent
  on the G502 X, read-only on the G512. The generic remap is also
  temporary device state (reset by a HID++ configuration reset); stored
  per-profile bindings remain the `0x8100` onboard path.

### Notifications (unsolicited reports)

Replies echo the request's software id (`1..=0xf`); a report whose software
id is `0` is a notification, with the event function id in the high nibble.
`Device::next_notification(timeout_ms)` reads such frames with a timeout,
skipping replies, error frames, other devices' traffic and undecoded
layouts. Notifications that arrive while a request is in flight are stashed
(bounded at 32) and drained before new transport reads, so they are not lost
between requests.

Decoded layouts, and only these:

| Feature | Event fn | Payload |
|---|---|---|
| `0x1004` UNIFIED_BATTERY | 0 | `[level, level_flags, status]`, same as the fn-1 read; status must be `0..=7` |
| `0x1000` BATTERY_STATUS | 0 | `[level, next_level, status]`; zero level is `0` discharging, `100` full, unknown otherwise |
| `0x1d4b` WIRELESS_DEVICE_STATUS | 0 | `[status, request, reason]` broadcast bytes, kept raw; `status` `1` means reconnecting |
| `0x1b04` REPROG_CONTROLS_V4 | 0 | four big-endian control ids currently held down (`0` = empty slot) |

`0x1b04` raw-XY (fn 1), analytics-key (fn 2) and raw-wheel (fn 4) events only
occur while a control is diverted, which this stack never enables, so they
are not decoded. A frame whose payload does not validate is dropped, never
surfaced as a guessed value.

### `0x8100` ONBOARD_PROFILES

Implemented in `crates/hidpp/src/features/onboard.rs` and surfaced by
`modules/logitech-hidpp/src/profiles.rs` as `onboard.buttons` and
`onboard.macros`.

- Function numbers: fn 0 description, fn 1 set mode, fn 2 get mode, fn 3 set
  profile, fn 4 get profile, fn 5 memory read, fn 6 memory write start,
  fn 7 memory write chunk (16 bytes), fn 8 memory write end.
- Sector 0 is never written. Every write is read back and compared before it
  is reported done. A setting is shown only when probing proves profile
  format 2 / macro format 1, onboard mode is active, and the active profile
  sector is CRC-clean.
- Verified on a real G502 HERO on 2026-12-09, including macro execution;
  see `modules/logitech-hidpp/CLEANROOM.md`.
>>>>>>> upstream/master

## 4. Static descriptor table

`charlotte_hidpp::descriptor` contains only the data the device cannot provide.

| PID | Name | Class | Wireframe | DPI | Rates | Zones / layout | Buttons |
|---|---|---|---|---|---|---|---|
| `046d:c099` | G502 X | mouse | `wireframes/g502-x.svg` | 100..25600 step 50 | 1000/500/250/125 | logo, DPI indicator | 11 |
| `046d:c33c` | G512 | keyboard | `wireframes/g512.svg` | — | 1000/500/250/125 | per-key 6×21 (104 keys) | 15 |
| `046d:0a5b` | G933 | headset | `wireframes/g933.svg` | — | 1000 | left cup, right cup | 3 |

An unknown Logitech PID has no entry. It is described by probed features only,
uses `wireframes/generic/<class>.svg`, and gets no DPI range or rate options
unless the device itself reports them.

The DPI range, rate list, zone expectations and button counts for the three known
PIDs are **inferred** from the vendor manifests/teardowns in
`docs/FINDINGS-logitech.md`; none is measured on hardware. The G512 per-key
grid is the exception: six rows and 104 physical keys were measured from the
device and match the wireframe key grid (see `0x8080` above), superseding an
earlier inferred 5×15 hint.

## 5. Module mapping

Enumeration filters `charlotte_hid::enumerate` to `vid = 0x046d` and keeps only
usage pages `0xff00` and `0xff43`. Nodes are grouped by serial + PID, or by
product + PID when the device has no serial (G933). Every vendor node path is a
candidate; the module tries each until a root ping answers. A device that cannot
be opened is omitted. If every node is permission-denied, `enumerate` returns an
empty list and the handshake still succeeds.

Settings are generated only from probed features:

| Key | Kind | Source |
|---|---|---|
| `battery.level` | readout, `%` | `0x1004` |
| `battery.charging` | readout | `0x1004` |
| `device.name` | readout | `0x0005` |
| `device.firmware` | readout | `0x0003` |
| `pointer.dpi` | slider | `0x2201` |
| `pointer.report_rate` | enum | `0x1814` |
| `lighting.effect` | zones | `0x8070` |
| `lighting.keys` | matrix | `0x8080`, G512 layout only |
| `lighting.brightness` | slider | `0x1300`, only if `0x8070` absent |
| `buttons.count` | readout | `0x1b04` |
| `buttons.map` | buttons (writable only when hardware-verified and a real target exists, else read-only) | `0x1b04` |
| `onboard.buttons` | buttons | `0x8100`, only when the onboard probe succeeds |
| `onboard.macros` | `macro_editor` (other kind) | `0x8100`, only when the onboard probe succeeds |

Panels are emitted in class-appropriate order: Lighting, Performance
(DPI/rate), Buttons, Device (battery/firmware). Empty panels are omitted.

`apply` validates against the descriptor/probe, writes, then reads back and
returns `actual`. Read-only keys return `unsupported`; malformed/out-of-range
values return `rejected`; transport failures return `busy`.

`lighting.effect` is an object keyed by zone id:

```json
{
  "logo": {"effect": "fixed", "color": "#00ff00", "intensity": 100, "period": 0},
  "dpi":  {"effect": "off",   "color": null,      "intensity": 0,   "period": 0}
}
```

`apply` accepts a subset of zones and writes only those; the returned `actual`
and the follow-up `state` contain every zone read back from the device.

`lighting.keys` state is an object of key id → `#rrggbb` for every probed key
that is not black; black keys are absent. Ids are key names on the G512
(`esc`, `q`, `space`, …); probed keys with no physical key or no known
identity use claim-free ids (`u50`, `ind1`, …) and are not in the grid.
Unlike zones, an apply value is the complete desired map for grid keys:
listed grid keys are written with their colour and grid keys absent from the
map are written black (that is what the host matrix toggle-off sends).
Non-grid keys are written only when listed. Every value is validated against
the probed ids before anything is written, then read back.

`events` waits for a real notification first (§3), for up to the requested
`timeout_ms`. Battery notifications update the tracked battery state and are
returned as a `battery` event when level or charging changed; wireless
status broadcasts become `connection` events and diverted-button events
become `buttons` events. When no notification arrives within the timeout
and the 5-second battery poll interval has elapsed, the battery is polled
as a fallback (with time reserved inside the wait so the reply stays within
the host's timeout plus its 2 s grace); a changed reading returns a `battery`
event carrying `"source":"poll"` instead of `"source":"notification"`.
Nothing arriving answers `{"timeout":true}`.

## 6. Not implemented / unverified

- No HID++ 1.0 support, no receiver pairing, no slot walk beyond `0x00`/`0xff`.
  Walking receiver slots `1..6` is not a small extension of index detection:
  each numbered slot is a separate device index behind a receiver, so it
  needs receiver enumeration plus a per-slot root ping, and getting it wrong
  means probing slots with no device paired. Until a receiver-attached
  device is available to verify against, slots stay undiscovered rather
  than guessed.
- No `0x8081` per-key lighting (the G512 answers `0x8080` instead; see
  above — per-key is emitted as `lighting.keys` from the `0x8080` probe),
  no EQ/audio, and no firmware updates.
>>>>>>> upstream/master
- `0x8060` report rate is implemented as a fallback after `0x1814`
  (`crates/hidpp/src/features/report_rate.rs`); on the attached G502 X and
  G512 both answer via the `0x8060` read path.
- Onboard profiles and macros **are** implemented (`0x8100`; see §3
  `0x8100` ONBOARD_PROFILES and `modules/logitech-hidpp/src/profiles.rs`).
- `0x1b04` writes are implemented (`setCidReporting` with verified
  read-back, `crates/hidpp/src/features/controls.rs`), but `buttons.map`
  only becomes writable when a probed non-self target exists: on the
  G502 X the feature is absent, and on the G512 no target exists, so it
  stays read-only on both attached units.
- Notifications are decoded only for the layouts in §3; other event
  functions (including `0x1b04` raw-XY/analytics/raw-wheel, which need
  diversion this stack never enables) are skipped, not guessed.
- No store-and-forward retry policy. One request is in flight per device.
- Hardware has run: the `0x8100` path was verified on a real G502 HERO on
  2026-12-09 (`modules/logitech-hidpp/CLEANROOM.md`). Against the attached
  G502 X (`046d:c099`) and G512 (`046d:c33c`), DPI set/read-back on the G502 X
  and lighting modes (fixed/breathing/cycle/off, each read back) on the G512
  were live-verified in Dec 2026, and G512 per-key (`0x8080`) writes were
  verified with read-back and restore on 2026-12-10; the `0x1b04` remap
  write path was likewise verified on the G512 on 2026-12-10
  (snapshot/remap/restore, byte-identical after; see
  `modules/logitech-hidpp/CLEANROOM.md`). `docs/FINDINGS-logitech.md`
  (2026-12-04) records the earlier enumeration for those three units. The
  G933 remains unverified.
>>>>>>> upstunverified. The module `events` op on the wired G502 X and G512 answers
within the requested timeout with `{"timeout":true}` when idle (verified
2026-12-10); neither wired unit reports a battery feature, so battery
notification decoding rests on scripted frames.
