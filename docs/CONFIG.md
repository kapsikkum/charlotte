# Configuration

Charlotte stores its configuration as a single TOML file. This document is the
contract for `charlotte-engine`'s `config` module: where the file lives, how it
is written, how it is migrated, and what the engine treats as stable.

- File name: `config.toml`
- Current schema: `1`
- Encoding: UTF-8
- Format: TOML 1.0

The engine never resolves paths itself. The application shell passes an
absolute path to `Config::load` and `Config::save_atomic`.

## File location

| OS | Path | Override |
|---|---|---|
| Linux | `$XDG_CONFIG_HOME/charlotte/config.toml`, falling back to `~/.config/charlotte/config.toml` | `CHARLOTTE_CONFIG_DIR` |
| Windows | `%APPDATA%\charlotte\config.toml` | `CHARLOTTE_CONFIG_DIR` |

`charlotte-platform` computes these paths. Portable Windows builds use the same
per-user location unless overridden; the portable zip only seeds a starting
file.

Related data lives elsewhere:

| Data | Location |
|---|---|
| Installed/user modules | `$XDG_DATA_HOME/charlotte/modules`, `%LOCALAPPDATA%\charlotte\modules` |
| Cache | `$XDG_CACHE_HOME/charlotte`, `%LOCALAPPDATA%\charlotte\cache` |
| History, logs, locks | `$XDG_STATE_HOME/charlotte`, `%LOCALAPPDATA%\charlotte\state` |

## Schema

```toml
schema = 1

[app]
poll_open_ms = 1000
poll_tray_ms = 5000
start_minimized = true
close_to_tray = true
check_module_updates = true
module_auto_update = false

[profiles.ac]
[profiles.ac."logitech-hidpp:MOCK-MS"]
"dpi.x" = 1600

[profiles.battery]

[[rules]]
exe = "game.exe"

[rule_overrides]
"logitech-hidpp:MOCK-MS"."report.rate" = 1000
```

### `schema`

Required on write, optional on read. An integer. Missing or `0` is migrated to
the current schema. A value greater than the build's `CURRENT_SCHEMA` is a
typed error and the file is left untouched.

### `[app]`

Application settings, all optional. Missing keys take the defaults shown above.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `poll_open_ms` | integer | `1000` | Poll interval while the window is open, milliseconds |
| `poll_tray_ms` | integer | `5000` | Reload interval while the window is hidden in the tray, milliseconds (values below `250` are clamped) |
| `start_minimized` | boolean | `true` | Start with the window hidden in the tray (ignored when no system tray is available) |
| `close_to_tray` | boolean | `true` | Closing the window hides it to the tray and keeps the app running (ignored when no system tray is available) |
| `check_module_updates` | boolean | `true` | Allow checking the module repository |
| `module_auto_update` | boolean | `false` | Apply updates for already-installed modules automatically |

Unknown keys under `[app]` are not preserved. Do not use `[app]` as an
extension point.

### Window and tray

The app shows a system-tray icon (StatusNotifierItem on Linux/BSD,
the shell tray on Windows, `NSStatusItem` on macOS) whose menu offers
**Open Charlotte** and **Quit Charlotte**; activating the icon shows
the window. While the window is hidden in the tray the worker reloads
device state every `poll_tray_ms` so hotplug is picked up without
opening the window.

`start_minimized` and `close_to_tray` only take effect when a tray icon
can be shown in the current session. When no tray is available (for
example a headless session with no session bus), the window always
starts visible and closing it quits the app, and the Settings screen
says so instead of showing dead toggles. No global hotkeys are
registered.

### `[profiles.ac]` and `[profiles.battery]`

Each profile is a table of device key to a table of module setting key to
value:

```toml
[profiles.ac."<module>:<unit_id>"]
"<setting.key>" = <value>
```

- The device key is `"<module>:<unit_id>"`, for example
  `"razer-laptop:SN-12345"`. Identity is the unit id, not the product id, so
  two identical devices keep separate settings.
- Setting keys are opaque module-scoped strings (`dpi.x`, `fan.rpm`,
  `light.zone1`). The core does not validate them.
- Values are TOML values. Unknown keys and unknown value shapes round-trip
  verbatim; a newer module can add keys an older core does not understand.

Switching from one power source to the other emits **only keys whose values
differ**. A key present in the source profile but absent from the target is
ignored: **absence means "leave the device alone"**. This keeps sparse profiles
from resetting settings they do not mention.

### `[[rules]]`

Per-executable overrides, in priority order:

```toml
[[rules]]
exe = "game.exe"

[rules.overrides."<module>:<unit_id>"]
"<setting.key>" = <value>
```

- `exe` is a file name only. Directories, globs, and regular expressions are
  not supported.
- Matching is case-insensitive and a trailing `.exe` is optional on both the
  rule and the running process. `"Game.EXE"` matches `game`.
- When several rules match, they apply in declaration order and **later rules
  win**.
- Rules only override keys they mention. Untouched keys keep the value from the
  active profile.
- On exit, the engine restores the base profile only for keys a rule touched
  **and** that exist in the base profile. If the base does not mention a key,
  there is nothing to restore and the device is left alone.

Unknown fields inside a rule are not preserved; `exe` and `overrides` are the
only stable rule fields.

### `[rule_overrides]`

Overrides that are always active, regardless of which profile is selected:

```toml
[rule_overrides."<module>:<unit_id>"]
"<setting.key>" = <value>
```

The same absence rule applies: a key not listed here is not changed.

### Unknown top-level tables

Tables the engine does not know (for example `[device."…"]` or `[future]`) are
loaded into `Config::extra` and written back unchanged. They are never
interpreted. Unknown keys inside known tables (`[app]`, `[profiles]`, a rule)
are not preserved except where the value is already opaque (device settings and
`[rule_overrides]`).

## Writing: atomic save

`Config::save_atomic(path)`:

1. Creates the parent directory if needed.
2. Serializes the whole configuration.
3. Writes a sibling temporary file named `.<file>.<pid>.<n>.tmp` in the same
   directory.
4. Flushes and `sync_all`s the temporary file.
5. Renames the temporary file over the target. The rename is atomic on the same
   filesystem and replaces an existing file, including on Windows.
6. Removes the temporary file if any step fails.

Concurrent readers see either the old complete file or the new complete file.
There is never a partially written `config.toml`, and a failed save never
leaves a `*.tmp` behind. Cross-device or cross-filesystem saves are not
supported; keep the temporary file beside the target.

## Invalid files: quarantine

If the file cannot be parsed, or a known table has the wrong shape, the engine
does **not** overwrite it. It renames the file to:

```
<path>.corrupt-<unix-seconds>
```

If that name already exists (two bad loads in the same second), a numeric
suffix is added: `<path>.corrupt-<unix-seconds>-1`, `-2`, and so on.

The returned error is `ConfigError::Corrupt` and carries the quarantine path,
so the caller can tell the user where the file went and offer recovery. After
quarantine the original path is vacant; the next save writes a fresh default
file. A good file is never overwritten with defaults by a failed load.

A file with a **newer** schema is not quarantined: it is a valid file from a
newer build. `ConfigError::NewerSchema` reports the found and supported schema
and the file stays exactly where it is.

## Migration

Reading normalizes the in-memory schema to the current version:

- missing `schema` or `schema = 0` → migrated to `1`;
- missing `[app]` keys are filled with defaults;
- missing `[profiles.ac]`, `[profiles.battery]`, `rules`, and `rule_overrides`
  become empty;
- unknown top-level tables are kept verbatim;
- unknown device keys and setting values are kept verbatim.

The migrated file is only written on the next save. A migration never discards
data it does not understand. When a future schema changes the meaning of a key,
that change must come with a documented migration step; until then, a version
bump to `2` means an older build rejects the file instead of guessing.

## Settings export and import bundle

Export and import use a **separate** TOML bundle from the live configuration, so
a half-written export can never damage the running settings. Name it
`charlotte-settings-<YYYY-MM-DD>.toml` and write it atomically with the same
temp-and-rename rule.

```toml
schema = 1
exported = "2026-12-04T20:15:00Z"

[app]
poll_open_ms = 1000
start_minimized = true

[device."razer-laptop:SN-12345"]
"perf.mode" = "balanced"
"fan.rpm" = 3800

[device."logitech-hidpp:MOCK-MS"]
"dpi.x" = 1600
"report.rate" = 1000
```

| Key | Meaning |
|---|---|
| `schema` | Bundle schema; currently `1` |
| `exported` | ISO-8601 timestamp, informational |
| `[app]` | Same keys and defaults as the live `[app]` table |
| `[device."<module>:<unit_id>"]` | Flat map of setting key to value |

Import rules:

- Only keys the target module declares are applied.
- Unknown keys are preserved untouched when the imported values are merged into
  the live configuration.
- The import reports which keys were skipped and why (unknown key, unsupported
  by the connected device, rejected value).
- No vendor application is read or written. The bundle is produced and consumed
  by Charlotte only.

## Stable fields

Stable across minor releases (a change needs a schema bump and a migration):

- `schema`
- every key and default in `[app]` listed above
- `[profiles.ac]` and `[profiles.battery]`, including the
  `"<module>:<unit_id>"` device key form
- `[[rules]]` with `exe` and `overrides`
- `[rule_overrides]`
- unknown top-level tables surviving a load/save round trip
- device setting keys and values surviving verbatim

Not stable:

- Unknown keys inside `[app]` (dropped)
- Unknown fields inside a rule (dropped)
- The exact byte layout, ordering, and whitespace of the file
- Internal engine state such as history buffers; nothing in `config.toml` is
  written by the history ring
- The export bundle's `exported` timestamp text

## Change targeting

A module value change is `charlotte_device_core::Change`, which carries only a
plain module setting key (`dpi.x`) and a value. The device is never encoded in
that key. The engine emits `TargetedChange` values instead:

```rust
TargetedChange {
    device: DeviceKey { module: "logitech-hidpp", unit: "MOCK-MS" },
    change: Change { key: "dpi.x", value: Value::Int(1600) },
}
```

`DeviceKey` displays as `"<module>:<unit>"` and parses from the same form. Both
parts must be non-empty and must not contain `:`; anything else returns
`DeviceKeyError`. On disk the device key stays the single string
`"<module>:<unit>"`, so the configuration shape above is unchanged. Routing
uses `ModuleHandle::apply(device, change)`.
