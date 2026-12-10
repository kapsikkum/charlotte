# Module protocol v1

Charlotte core talks to a **code module** as a child process over
line-delimited JSON on stdin/stdout. This document is the complete v1 contract:
a module author can implement it without reading the Rust.

- Protocol version: `1`
- ABI: `1`
- Transport: one UTF-8 JSON object per line (`\n`), stdin/stdout
- Concurrency: exactly one request in flight
- Language: any language that can read/write stdio and parse JSON

The reference implementation is `modules/mock/module.py`. Host-side types live in
`crates/device-core`; discovery and process handling live in
`crates/module-host`.

## 1. Discovery and package layout

A module is a directory containing `module.toml`.

v1 searches, lowest precedence to highest:

1. System module directories:
   - Windows: `<exe dir>/modules`.
   - Linux: `/usr/lib/charlotte/modules`, then
     `/usr/local/lib/charlotte/modules` (only if they exist).
2. User data directory, resolved by `charlotte-platform`
   (`charlotte_platform::paths::Paths`): `paths.data_dir/modules`.
   - Windows: `%LOCALAPPDATA%\charlotte\modules`. Roaming `%APPDATA%` is used
     for configuration only, not modules.
   - Linux: `$XDG_DATA_HOME/charlotte/modules`, otherwise
     `~/.local/share/charlotte/modules`.
   - `CHARLOTTE_DATA_DIR` overrides the data dir; `CHARLOTTE_DATA_HOME` is
     accepted as a legacy alias.
   - If path resolution fails (no `HOME`/`APPDATA`), the user dir is skipped;
     `./modules` and explicit entries still apply.
3. Dev fallback `./modules`, relative to the working directory (the repo root
   in the normal `cargo run` flow).
4. Each entry in `CHARLOTTE_MODULE_PATH`, highest precedence. Entries use the
   platform path-list separator (`std::env::split_paths`: `:` on Linux, `;` on
   Windows), so Windows drive letters are preserved.

Discovery lives in `charlotte-module-host` and delegates data-directory rules to
`charlotte-platform`; it does not duplicate XDG/APPDATA resolution.

No other directories are searched. Missing directories are ignored. Search
order decides duplicate ids: **a later path wins**, so explicit
`CHARLOTTE_MODULE_PATH` entries override the user dir, which overrides the
system dirs. Within one directory, the first `module.toml` id wins. Results are
sorted by id for display.

A directory without `module.toml` is skipped. A directory with a broken manifest
is still listed as `invalid`, with the parse error, but is never spawned.

### `module.toml`

```toml
id = "mock"                  # required, unique module id
name = "Charlotte Mock Module" # display name
version = "0.1.0"            # module version, semver by convention
abi = 1                      # required protocol ABI
os = ["linux", "windows"]    # required; "linux" | "windows"
arch = ["x86_64"]            # required; "x86_64"
entry = "module.py"          # optional, see below
data_only = false            # optional, default false
dev_only = false             # optional, developer-only module
```

- `os` and `arch` may be a single string or an array. An empty list means "any".
- Values are compared with the host's `std::env::consts::OS` / `ARCH`
  (`linux`, `windows`; `x86_64`). A module for another OS/arch is discovered and
  listed as `wrong OS/arch`, never spawned.
- `abi` other than `1` is listed as incompatible, never spawned.
- `entry` is resolved relative to the module directory. Defaults:
  1. `module.py` if it exists;
  2. otherwise `bin/<id>` on Linux, `bin/<id>.exe` on Windows.
- An entry ending in `.py` runs as `python3 module.py` (or `python` on Windows).
  Any other entry is executed directly. `CHARLOTTE_PYTHON` overrides the Python
  executable.
- `data_only = true` marks a data module (no executable). v1 lists it as
  `data-only` and does not run it. See §9.
- `dev_only = true` modules are skipped entirely unless `CHARLOTTE_DEV_MODULES` is
  set. The mock module uses this so a normal run never shows fake devices.
- Unknown manifest keys are ignored and preserved by the host.

Typical package:

```text
modules/mock/
  module.toml
  module.py            # code module entry, or
  bin/<id>[.exe]       # native entry
  devices/*.toml       # data modules only (v1: not executed)
```

## 2. Process lifecycle

1. Host spawns the entry with the module directory as working directory.
   stdin and stdout are pipes; stderr is inherited (free for logs).
2. Host writes `hello`. The module must answer within **5 s**.
3. Host validates `ok`, `requires.abi`, and then calls `enumerate`.
4. Requests are serialised. The host never sends a second request before the
   first response arrives, and a module must never emit unsolicited lines.
5. On shutdown the host sends `shutdown`, waits up to **1 s** for the response,
   then kills the process. Dropping a live module also kills it.
6. A crash, EOF on stdout, timeout, malformed JSON, or bad error object marks the
   module dead. The process is killed and every later request fails. Other
   modules keep running.

Only protocol objects may be written to stdout. One line per object, flushed.
Logging goes to stderr.

## 3. Exact messages

All examples show host request followed by module response.

### 3.1 `hello`

Host:

```json
{"v":1,"op":"hello","core":"0.1.0","abi":1}
```

Module:

```json
{"ok":true,"name":"Charlotte Mock Module","version":"0.1.0",
 "os":["linux","windows"],"arch":["x86_64"],"requires":{"abi":1}}
```

- Host must reject `ok` not `true`, any `error`, or `requires.abi` other than `1`.
- `name` / `version` fall back to the manifest if omitted.
- `os` / `arch` in the response are informational; the manifest is authoritative
  for filtering.

### 3.2 `enumerate`

Host:

```json
{"op":"enumerate"}
```

Module:

```json
{"devices":[
  {"id":"keyboard","vendor":"Charlotte","model":"Mock Keyboard","pid":4097,
   "unit_id":"MOCK-KB-0001","transport":"usb",
   "panels":[],"settings":{}},
  {"id":"mouse","vendor":"Charlotte","model":"Mock Mouse","pid":4098,
   "unit_id":"MOCK-MS-0002","transport":{"receiver":{"slot":2}},
   "panels":[],"settings":{}}
]}
```

`devices` is required and may be empty. Device descriptors carry no live state;
use `read`.

### 3.3 `open`

Host:

```json
{"op":"open","id":"keyboard"}
```

Module:

```json
{"ok":true,"id":"keyboard"}
```

The response body is not otherwise inspected, only for `error`. `open` is
idempotent. A module may return `disconnected` or `busy`.

### 3.4 `read`

Host:

```json
{"op":"read","id":"keyboard"}
```

Module:

```json
{"state":{"light.brightness":70,"report.rate":1000},
 "sensors":[{"id":"battery","label":"Battery","unit":"%","value":87}]}
```

`state` is an object of setting key → value. `sensors` is optional and defaults
to `[]`.

### 3.5 `apply`

Host:

```json
{"op":"apply","id":"keyboard","key":"light.brightness","value":57}
```

Module:

```json
{"actual":55,"state":{"light.brightness":55,"report.rate":1000}}
```

- The module validates `key` and `value`. Unknown keys must return `unsupported`;
  out-of-range or malformed values return `rejected`.
- `actual` is required and may differ from the requested value when the device
  quantises or clamps it ("set 3500, runs 3800").
- `state` is optional; when present it is the full post-apply state.
- A read-only key returns `unsupported`, not `rejected`.

### 3.6 `events`

Host:

```json
{"op":"events","id":"keyboard","timeout_ms":1000}
```

Module, with an event:

```json
{"events":[{"device":"keyboard","kind":"battery",
            "data":{"percent":87,"charging":false}}]}
```

Module, no event before the timeout:

```json
{"timeout":true}
```

`{"events":[]}` is also valid and means "no events" without claiming the timeout
elapsed. The host waits `timeout_ms` **plus 2 s** before treating the request as
timed out, so a module may block up to `timeout_ms`.

### 3.7 `shutdown`

Host:

```json
{"op":"shutdown"}
```

Module:

```json
{"ok":true}
```

The module should exit after replying. The host kills it after 1 s regardless.

## 4. Errors

Any response may instead be:

```json
{"error":{"code":"rejected","message":"brightness must be a number"}}
```

`code` is one of:

| Code | Meaning |
|---|---|
| `unsupported` | Unknown setting key, device feature, or operation the module does not implement. Also ABI mismatch. |
| `busy` | Device or resource is claimed / not ready; retry later. |
| `rejected` | Value or request failed the module's validation. |
| `disabled` | Setting/device is intentionally off in module policy. |
| `disconnected` | Device id is unknown or the device is gone. |
| `protocol` | Malformed request or internal protocol violation. |

`message` is human-readable and has no machine contract. The host maps these to
typed module errors. An unknown code is treated as `protocol`.

## 5. Field types

### 5.1 Values

A value is any JSON value:

- boolean, integer, number, string — first class;
- object, array, `null` — opaque but round-tripped verbatim.

The core does not interpret unknown value shapes. This keeps newer module state
readable by older cores. `Value` in Rust stores unknown shapes as raw JSON.

### 5.2 `DeviceInfo`

| Field | Type | Required | Notes |
|---|---|---|---|
| `id` | string | yes | Module-scoped handle used by `open`/`read`/`apply`/`events`. |
| `vendor` | string | yes | Display only. |
| `model` | string | yes | Display only. |
| `pid` | integer | yes | USB product id (u16 range in v1). |
| `unit_id` | string | no | Serial / HID++ unit id; identity for config and history. |
| `transport` | `"usb"` or `{"receiver":{"slot":N}}` | yes | Slot is 0–255. |
| `wireframe` | string | no | Module-shipped SVG path or inline markup. |
| `class` | string | no | Icon hint: `laptop`, `keyboard`, `mouse`, `headset` or `microphone`. The host prefers it over any guess from `pid` or `model`; unknown values are ignored by the host and preserved. |
| `panels` | array | no | Display grouping, see §5.3. |
| `settings` | object | no | Key → capability descriptor, see §5.4. |

### 5.3 `Panel`

```json
{"id":"lighting","label":"Lighting","order":0,"icon":null,
 "settings":["light.brightness","light.matrix"]}
```

| Field | Type | Notes |
|---|---|---|
| `id` | string | Stable panel id. |
| `label` | string | Display label. |
| `order` | integer | Ascending display order; default `0`. |
| `icon` | string | Optional icon name. |
| `settings` | array of strings | Setting keys, in display order. |

Ordering and grouping are data. The core renders panels; it does not hard-code
"Lighting" or "Performance".

### 5.4 `SettingCaps`

Every descriptor has `kind` and `label`; fields relevant to the kind are filled
in. Unknown fields and unknown kinds are preserved.

| Field | Type | Used by |
|---|---|---|
| `kind` | string | all |
| `label` | string | all |
| `unit` | string | slider, readout, chart |
| `min`, `max`, `step` | number | slider, chart |
| `default` | value | any |
| `options` | array of `{value,label}` | enum |
| `layout` | `{rows,cols,keys[]}` | matrix |
| `zones` | array of `{id,label}` | zones |
| `buttons` | array of `{id,label}` | buttons |
| `action` | string | action |

Optional `extra` fields on `buttons` (all compatible additions): `options`
(each `{value,label}` may carry `label_from: {setting,id,field}` so the label
follows another setting's value, e.g. a macro's name), `keys` (key names the
device can encode; enables "press a combo" capture) and `custom_hint` (example
text for typing a raw action). Button values stay `id → action string`.

The `macro_editor` kind: `buttons` lists the slots (`id`, `label`); `extra`
carries `modes`, `step_kinds` (each with the `fields` it uses), `limits` and
`keys`. The value is `slot → {name, mode, count, interval_ms, hold_ms,
steps:[{type, keys, ms, hold_ms}], script}`. Apply sends the same shape (or a
plain script string for the advanced path); the module validates, writes,
reads back and returns `actual`. Rejections are typed errors with a reason.

Kinds:

| Kind | Renders |
|---|---|
| `slider` | Integer range with unit and step. |
| `enum` | Option list. |
| `toggle` | Boolean. |
| `color` | Single colour picker. |
| `matrix` | Per-key grid from `layout`. |
| `zones` | Lighting zones; each zone has its own colour/effect value. |
| `buttons` | Remappable actions (device-side remap). |
| `readout` | Read-only value. |
| `chart` | Series from host history. |
| `action` | Button that runs a module-declared action key. |
| `text_map` | Editable text per entry. `buttons` lists the entries (`id`, `label`); the value is an object `id → string` (for example macro scripts). The host sends one entry per edit as `{"<id>": "<text>"}`; the module validates the text and the `apply` read-back returns the full map. Hosts that do not know the kind show it as unsupported. |

`matrix` layout:

```json
{"rows":3,"cols":3,"keys":[{"row":0,"col":0,"id":"k00"}]}
```

An unknown `kind` (for example a future `"hologram"`) is accepted and kept; the
core may render a placeholder or skip it.

### 5.5 `Snapshot`

```json
{"state":{"light.brightness":70},"sensors":[]}
```

`state` is setting key → value. `sensors` entries are
`{id,label,unit?,value}`.

### 5.6 `Change` and `Applied`

`Change` is the host-side request `{key, value}`. `Applied` is
`{requested, actual, state?}`. `actual` is authoritative; the host stores it.

### 5.7 `Event`

```json
{"device":"keyboard","kind":"battery","data":{"percent":87}}
```

`kind` is a module-defined string. Core-known values are `battery`,
`connection`, and `warning`; unknown kinds round-trip. `data` is an opaque value.

## 6. Timeouts

| Operation | Host limit |
|---|---|
| `hello` | 5 s |
| `enumerate`, `open`, `read`, `apply` | 5 s |
| `events` | `timeout_ms` + 2 s |
| `shutdown` | 1 s, then kill |
| Process exit after kill | waited on Drop |

A timeout is fatal: the late response would desynchronise the single in-flight
request, so the host kills the module and reports a crash/timeout.

## 7. Events semantics

- Events are per device and delivered only through `events`. There is no push
  channel other than stdout responses.
- The host long-polls repeatedly with a bounded `timeout_ms`. The module may
  return immediately with an event, immediately with `{"timeout":true}`, or
  block up to `timeout_ms`.
- At-most-once: an event returned once is not replayed. If the host crashes or
  the module restarts, pending events are lost.
- `{"events":[]}` and `{"timeout":true}` are both "nothing now"; the host polls
  again.
- Event order from one module is the order the module emits.
- A module must not emit events for devices it did not declare in `enumerate`
  (v1 host behaviour is to route by `device`, and unknown devices are a module
  bug).

### 5.5 One card per physical device

Several modules may drive the same physical device (for example a headset's
USB audio side and its HID lighting side). The host shows them as one card
when two or more modules each report exactly one device with the same
`vendor` (case-insensitive) and `pid`. Panels with the same `id` are joined;
other panels are appended. Every setting stays routed to the module and
`DeviceInfo.id` that declared it, so `read`, `apply` and the per-unit identity
(`unit_id`, config keys) are unchanged. Units are never merged within one
module, and a `pid` that is reported more than once by any module is left
unmerged because the pairing would be a guess. Modules should therefore agree
on `vendor` and report the model without repeating the vendor (`"Kraken V4
X"`, not `"Razer Kraken V4 X"`); the host also drops a repeated vendor prefix
from the displayed name.

Live refresh: the host re-reads (`read`) the device on screen about every
1.5 s, never while the user is editing and never more than one read at a time.
A device may add an optional `refresh_ms` (integer) to its `DeviceInfo` to ask
for a slower rate when a read is costly (it runs subprocesses); reads that
fail or are slow back off automatically. `read` must not change the device.

`macro_editor` step kinds may include `click`, `mouse_down` and `mouse_up`
(field `button`: `left`, `right`, `middle`, `back`, `forward`). The setting's
`extra.mouse_buttons` lists the buttons the module can actually store; the
host records and accepts only those and reports the rest as skipped, and the
module refuses others with a reason.

## 8. Compatibility rules

- Adding an optional field is a compatible change. All readers must ignore
  unknown fields; the Rust types preserve them in `extra`.
- Adding a new setting kind or event kind is compatible; readers keep the raw
  value.
  Added in v1 this way: the optional `DeviceInfo.class` and the `text_map`
  setting kind, then `macro_editor`. The `class` value `microphone` was added
  the same way: a host that predates it ignores the value and guesses an icon.
  The `buttons` kind is editable when its value is an object
  `id → action string`; the legacy array value stays read-only.
- Unknown setting keys and unknown value shapes must round-trip untouched.
- A module may declare an additional setting key when the device probes for
  it (for example a `matrix` per-key lighting setting); older hosts ignore
  unknown keys. The HID++ very-long report (`0x12`) used inside a module to
  carry such frames is transport framing only and adds no module-protocol
  fields; the ABI stays 1.
- Changing existing field meaning, removing a field, or changing the handshake is
  an ABI bump. v1 accepts only `abi = 1`.
- The core never validates setting ranges or key names; the module does.

## 9. Data-only modules

A data module has `data_only = true` and no entry:

```text
modules/example/
  module.toml          # data_only = true
  devices/*.toml       # match rules + setting descriptors
```

v1:

- discovers it, applies the same manifest, OS/arch, and ABI rules;
- lists it with state `data-only`;
- does not spawn anything and does not read `devices/*.toml`;
- the TOML schema for `devices/*.toml` is **not part of protocol v1**.

Future cores are expected to compile a data module into the same requests a code
module would answer. Until then, ship a code module if the device must work.

## 10. Deliberately unspecified

These are outside v1 and may change without an ABI bump:

- How a module talks to hardware. The host offers no HID RPC in v1; a native
  module opens its own handles. The plan's `hid.*` / `codec.*` host calls are
  future work.
- UI styling, wireframe SVG contents, icon names, colour formats, effect names.
- Config/profile/history storage; the core owns it and keys it by
  `(module, unit_id)`.
- Retry/backoff, restart policy, and module manager presentation.
- Hotplug signalling. A module re-enumerates on request; v1 has no separate
  hotplug message.
- Security and sandboxing. Modules run as the user with full privileges.
- Localisation, logging format, metrics.
- Receiver pairing, firmware updates, and any vendor-specific payload.
- Exact error `message` text.
- How `data_only` descriptors map to requests.
- Semver constraints between core and module beyond `abi`.

## 11. Minimal conformance checklist

A v1 module must:

1. Parse one JSON object per stdin line; reject malformed input with
   `{"error":{"code":"protocol",...}}`.
2. Answer `hello` within 5 s with `ok:true` and `requires.abi:1`.
3. Answer `enumerate`, `open`, `read`, `apply`, `events`, and `shutdown`.
4. Return `{"error":{code,message}}` for unknown keys/values/devices.
5. Write nothing but protocol lines to stdout; flush every line.
6. Exit on `shutdown` or when stdin closes.
7. Keep all state in memory or its own store; the host persists nothing for it.
