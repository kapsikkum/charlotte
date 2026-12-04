# Platform layer

`crates/platform` holds every OS-specific call behind a small trait or plain
data type. Modules never call OS APIs directly. The crate has no dependencies,
forbids `unsafe`, and does not start background threads.

## Directories

| Purpose | Windows | Linux |
|---|---|---|
| Config | `%APPDATA%\charlotte` | `$XDG_CONFIG_HOME/charlotte` (`~/.config/charlotte`) |
| Data | `%LOCALAPPDATA%\charlotte` | `$XDG_DATA_HOME/charlotte` (`~/.local/share/charlotte`) |
| Cache | `%LOCALAPPDATA%\charlotte\cache` | `$XDG_CACHE_HOME/charlotte` (`~/.cache/charlotte`) |
| State | `%LOCALAPPDATA%\charlotte\state` | `$XDG_STATE_HOME/charlotte` (`~/.local/state/charlotte`) |
| User modules | `%LOCALAPPDATA%\charlotte\modules` | `$XDG_DATA_HOME/charlotte/modules` |

Overrides, highest priority first:

1. `CHARLOTTE_CONFIG_DIR`, `CHARLOTTE_DATA_DIR`, `CHARLOTTE_CACHE_DIR`,
   `CHARLOTTE_STATE_DIR` (the override is used verbatim; no `charlotte`
   suffix is appended).
2. OS variables listed above.
3. Home fallbacks (`HOME` on Linux; `APPDATA`/`LOCALAPPDATA` are required on
   Windows).

`Paths::resolve()` reads the real environment. `Paths::resolve_with(closure)`
and `Paths::resolve_for(platform, closure)` do not, which is what the tests use.
`Paths::ensure()` creates every directory with `create_dir_all`.

## Single instance

* Lock file: `<state_dir>/charlotte.lock` (callers pass the path explicitly;
  parent directories are created).
* Contents: owner pid on line 1, Unix start time on line 2.
* `Guard::acquire` uses `create_new`, so creation is atomic.
* `Guard::try_holder` reports `{ pid, started_at, alive }`.
  Liveness is `/proc/<pid>` on Linux, `tasklist /FI "PID eq <pid>" /NH` on
  Windows, and optimistic `true` elsewhere.
* A lock whose pid is dead, or whose contents cannot be parsed, is stale: it is
  removed and acquired again.
* `Drop` removes the file only when it still names this process.

The PID file is not the notification channel from PLAN §3.10. Focusing the
running window (abstract socket / named pipe) is a later step; for v1 the second
process exits with `AlreadyRunning`.

## Autostart

| OS | Mechanism |
|---|---|
| Linux | `~/.config/autostart/charlotte.desktop` |
| Windows | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value `Charlotte`, written with `reg.exe` |
| Other | `NullAutostart` |

The Linux entry contains `Type=Application`, `Exec=<current exe>`,
`X-GNOME-Autostart-enabled=true`, and `Terminal=false`. `disable()` deletes the
file only when its `Exec=` points at the current executable. A foreign entry is
left alone. `XdgAutostart::with_dir` lets tests use a temporary directory
instead of the real home.

## HID permissions

Linux hidraw nodes are accessible to the logged-in seat user when a udev rule
tags them:

```
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="046d", TAG+="uaccess"
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="1532", TAG+="uaccess"
```

Ship this as `60-charlotte.rules`. `permissions::udev_rule_snippet()` generates
the lines. For the tarball and AppImage, `charlotte --install-udev` will print
the exact `sudo` command; the package manager is the privileged install path.

`permissions::scan()` reads `/sys/class/hidraw/*/device/uevent`, keeps USB
devices (`HID_ID=0003:...`), and tries to open `/dev/hidrawN` for reading. The
result reports `accessible` and the open error. A missing `/sys/class/hidraw`
returns an empty list, not an error. Windows and other systems return an empty
list in v1. Modules surface an unopenable node as `Busy`, never as a missing
device.

## Hotplug

`HidrawWatcher` polls the `hidraw*` entries of a directory (default `/dev`) and
diffs them into `HotplugEvent::Added` / `Removed`. The initial scan is the
baseline, so the first poll is quiet. Polling is the v1 implementation;
`DeviceWatcher` is the seam for udev netlink (Linux) and `WM_DEVICECHANGE`
(Windows) later.

## Sleep and resume

`PowerEvents::subscribe()` returns a `Receiver<PowerEvent>` for `Suspend` and
`Resume`. v1 ships only `NoopPowerEvents`, which never emits. The planned
backends are logind `PrepareForSleep` over D-Bus on Linux and
`WM_POWERBROADCAST` on Windows. No fake thread is started.

## Stubbed for v1

| Concern | Status |
|---|---|
| Hotplug transport | polling only; no udev netlink / `WM_DEVICECHANGE` |
| Sleep/resume | `NoopPowerEvents`; no D-Bus or window message loop |
| Single instance handoff | lock only; no focus-the-first-window channel |
| Tray | not in this crate (`Shell_NotifyIcon` / StatusNotifierItem) |
| Global hotkey | not in this crate (`RegisterHotKey` / X11 / portal) |
| Udev rule install | snippet generator only; printing/installing is a CLI task |
| Windows HID access | hidapi layer lives elsewhere; `scan()` is empty here |

## Windows compile status

Windows branches are behind `#[cfg(windows)]` and use only `std` plus
`std::process::Command` (`reg.exe`, `tasklist`). They are written to match the
Linux API but were not compiled in this environment because no Windows target
is installed.
