# HID transport (`charlotte-hid`)

`charlotte-hid` is the only crate that talks to an operating-system HID API. It
turns `hidapi` into a small blocking interface: list interfaces, open one by
path, and read/write feature and interrupt reports. It contains no vendor
protocol knowledge, no device tables, no retries, no sleeps, and no logging.

## Crate choice

We use [`hidapi`](https://crates.io/crates/hidapi) 2.x.

- One API for Windows and Linux, both first-class targets.
- The Linux hidraw backend exposes usage page and usage, which the module host
  needs to pick a vendor collection among several interfaces.
- Feature reports are exactly the `HIDIOCGFEATURE` / `HIDIOCSFEATURE` ioctls on
  Linux, which is the semantics Razer and HID++ framing already assume.
- Writing raw hidraw ioctls by hand would duplicate a mature C implementation,
  including report-descriptor parsing and the Windows `HidD_*` layer.

The crate is built with its default features, so on Linux it uses
`linux-static-hidraw`: the bundled C hidapi is compiled into the binary against
hidraw, with no libudev or libusb runtime dependency. The flake dev shell has a C
compiler (`cc`) and `pkg-config`, so this builds in the sandbox. On Windows the
same dependency selects the native `hid.dll` backend.

## API shape

```rust
pub fn enumerate(filter: &Filter) -> Result<Vec<DeviceInfo>, HidError>;
pub fn open(path: &str) -> Result<Handle, HidError>;

impl Handle {
    pub fn feature_read(&mut self, buf: &mut [u8]) -> Result<usize, HidError>;
    pub fn feature_write(&mut self, buf: &[u8]) -> Result<usize, HidError>;
    pub fn read_timeout(&mut self, buf: &mut [u8], ms: i32) -> Result<usize, HidError>;
    pub fn write(&mut self, buf: &[u8]) -> Result<usize, HidError>;
    pub fn info(&self) -> &DeviceInfo;
}
```

`Filter` is pure data; `Filter::matches(&DeviceInfo)` decides interface
selection and is unit-tested without hardware. An unset field matches anything.
A usage filter only matches when the backend reports usage, which the Linux
hidraw backend does and the libusb backends do not.

`enumerate` refreshes the OS device list on every call. A single node that
cannot be described is skipped by hidapi; it does not fail the whole call. A
backend-level failure is returned as `Err`, never turned into an empty list.

`open` reads metadata from the opened handle. If the backend cannot describe it,
the handle keeps the path and leaves the other fields empty rather than failing
an otherwise successful open.

## Report semantics

`charlotte-codecs` owns framing. This crate only transports bytes, and byte 0 is
always the HID report ID:

- Razer feature reports are `0x00` + 90-byte packet (91 bytes total).
- HID++ reports are `0x10` (7 bytes) or `0x11` (20 bytes).

The report ID is never stripped, added, or rewritten. `feature_write` sends the
buffer as-is; `feature_read` expects the caller to put the wanted report ID in
`buf[0]` and leaves it there on return, with the byte count including it.
hidapi does not return a separate byte count for feature writes, so
`feature_write` returns `buf.len()` on success.

Buffers must be 1 to 4096 bytes. Empty buffers are a `Usage` error (a report
needs a report ID), and anything over 4096 bytes is rejected as `Usage` before
the OS is called; that limit matches hidapi's report-descriptor maximum.

Feature reports travel over the control endpoint and are request/response:
write a report, then read the reply. Interrupt reports travel over the interrupt
endpoint and are asynchronous: `read_timeout` is how a module long-polls for
HID++ events, and `write` is for output reports such as HID++ lighting updates.
On Windows both go through `HidD_SetFeature` / `HidD_GetFeature` and
`WriteFile` / `ReadFile`; on Linux they map to the hidraw feature ioctls and
`read`/`write` on the node. No caller-visible difference exists apart from
`usage_page`/`usage` availability on Linux.

## Linux permissions

hidraw nodes are root-owned by default. Charlotte never runs as root and never
installs a kernel driver. Access comes from a udev rule that tags matching nodes
with `uaccess`, which grants the logged-in seat user access without changing
ownership:

```
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="046d", TAG+="uaccess"
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="1532", TAG+="uaccess"
```

`charlotte-platform`'s `permissions` module inspects `/sys/class/hidraw` and
generates this snippet; the packaging step installs it as `60-charlotte.rules`.
For portable tarballs and AppImages, `charlotte --install-udev` prints the exact
`sudo` command and file path.

When the rule is missing or stale, `open` fails with
`HidError::PermissionDenied` (`EACCES`), not `NotFound`. hidapi surfaces OS
errors as strings, so the crate classifies the standard `strerror` text
("Permission denied", "No such file or directory", "Device or resource busy")
and `io::ErrorKind`; an unrecognised error stays `Io`. If the in-kernel
`hid-logitech-hidpp` driver claims an interface, the open or report can also
fail with `Busy`; a module must treat that as "claimed", not as "missing".

## Windows and Linux differences

| Concern | Windows | Linux |
|---|---|---|
| Backend | native `hid.dll` | bundled C hidapi over hidraw |
| Identity | device path plus HID interface | `/dev/hidrawN` |
| Usage page/usage | reported | reported by hidraw |
| Permission failure | `Access is denied` (`ERROR_ACCESS_DENIED`) | `EACCES` on the hidraw node, fixed by `uaccess` |
| Exclusive claim | usually shared unless opened exclusively | kernel driver or another process can hold the node (`EBUSY`) |
| Enumeration | SetupAPI device interfaces | `/sys/class/hidraw` via hidapi |

Two `/dev/hidraw*` nodes for one Logitech device is normal: one per HID
interface. Modules must select the vendor collection by usage, never by index.
On Windows the same device also appears once per interface, so the same rule
applies.

## Thread safety

There is exactly one `hidapi::HidApi` context per process, created on first use
behind a `OnceLock` and never deinitialized. `enumerate` and `open` serialize on
a mutex around it because hidapi caches the device list and refreshes it with
`&mut self`. Report I/O on a `Handle` does not touch that mutex.

`Handle` is `Send`: the underlying `hidapi::HidDevice` is `Send`, so a handle can
be moved to a worker thread, and one handle must not be shared between threads at
the same time. `Handle` is not `Sync`, and every method takes `&mut self`.
No `unsafe` code is written in this crate; the `Send` property comes from
hidapi's own implementation, and it is asserted by a unit test.

The thread-safety assumption worth stating: hidapi's C library is lazily
initialized once and its global error string is not thread-safe. We serialize
context creation and all calls that can set the global error through the
`OnceLock`/`Mutex` pair, and per-handle errors are read immediately after the
failing call inside that call's mapping, so no global error text is shared
between threads.

## Deliberately not done

- **Hotplug.** No udev netlink or `WM_DEVICECHANGE` subscription. Callers
  re-enumerate when the platform layer tells them something changed.
- **Retries and backoff.** A failed report is returned to the module. Razer
  `Busy` (`0x01`) and HID++ error replies are protocol concerns, not transport
  ones.
- **Sleeps and timeouts beyond `read_timeout`.** No internal polling loops.
- **Serial configuration.** `DeviceInfo` carries the serial string, but baud
  rate, DTR, and other serial settings are meaningless for HID and are not
  exposed.
- **Feature-report discovery.** Report lengths and IDs come from the codecs and
  the module, not from parsing the report descriptor here.
- **Vendor logic.** No PIDs, no device tables, no packet interpretation.
- **Exclusive/shared open modes.** Whatever the backend default is; there is no
  platform-specific open flag.
- **Logging.** Errors are data (`HidError`); the caller decides what to show.
