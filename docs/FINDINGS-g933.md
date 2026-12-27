# Findings: Logitech G933 headset dongle (046d:0a5b)

Date: 2026-12-10. Status: **blocked on hidraw permission — no HID I/O was
possible**. Everything below is from USB/sysfs descriptors and code reading.
No report was sent to the device, declared or otherwise. No code changed:
support is not implemented on a guess (AGENTS.md hard rules 2–3).

Confidence tags: **[USB]** descriptor fact, **[TOOL]** this host's sysfs/kernel
state, **[INF]** inference, **[?]** unknown.

## 1. Blocker: `/dev/hidraw4` is not openable by this user

```
$ ls -l /dev/hidraw4
crw------- 1 nobody nogroup 242, 4 ... /dev/hidraw4
$ getfacl /dev/hidraw4
user::rw-  group::---  other::---
```

- Opening it read-only **and** read-write both fail `EACCES` **[TOOL]**.
- The sibling Logitech nodes on the same host (`hidraw0`–`hidraw3`, G512 and
  G502 X) are `0666`, so this is specific to the G933 node, not a host-wide
  rule **[TOOL]**.
- No charlotte udev rule is installed (`/etc/udev/rules.d/` has no `046d`
  rule) **[TOOL]**.
- Consequence in the module: `discover()` finds the device (see §4), then
  `open_device()` fails `PermissionDenied`, `enumerate()` logs
  `permission denied for 0a5b` and skips it (`modules/logitech-hidpp/src/main.rs:266`).
  The "did not answer" path is never reached today.
- Confirmed with the built CLI (2026-12-10): `--permissions` lists
  `hidraw4 … permission denied`, the other four nodes `ok`, exit code 3;
  `--probe --path /dev/hidraw4 --json` exits 2 with
  `permission denied opening HID device` — the open fails before any
  report could be written **[TOOL]**.

Exact unblock, in a real terminal (this sandbox forbids `sudo`/`chmod`):

```sh
cd /tmp/gap-g933 && . /tmp/charlotte-env.sh
cargo build -p charlotte-core        # light binary; -p charlotte-app also works
# persistent fix (polkit prompt, installs the uaccess rule):
./target/orch/debug/charlotte-core --install-udev
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=hidraw   # or re-plug the dongle
./target/orch/debug/charlotte-core --permissions  # expect: hidraw4 ok, exit 0
```

One-off alternative: `sudo ./target/orch/debug/charlotte-core --probe --path /dev/hidraw4 --json`
(manual rule text is in `docs/PERMISSIONS.md`).

## 2. USB shape: audio interfaces 0–2, one HID interface 3 **[USB]**

`lsusb -v -d 046d:0a5b` (partial: libusb could not open the device and the
report descriptor shows UNAVAILABLE; sizes below are cross-checked against
sysfs, which is complete). Full-speed (12 Mbps), `bcdDevice 1.01`, 1
configuration, 4 interfaces, no serial (`iSerial 0`):

| Iface | Class/sub | Endpoints | Role |
|---|---|---|---|
| 0 | 01/01 AudioControl | none | Mic input terminal → feature unit (mute/vol) → USB streaming; USB streaming → feature unit (mute/vol) → speaker. Collection: ifaces 1, 2 |
| 1 | 01/02 AudioStreaming alt 1 | EP1 IN isoch, 144 B | Microphone, 1 ch, 16 bit, 8–48 kHz |
| 2 | 01/02 AudioStreaming alt 2 | EP2 OUT isoch, 288 B | Speaker, 2 ch, 16 bit, 8–48 kHz |
| 3 | 03/00 HID (protocol 0) | EP3 IN interrupt, **32 B max packet** | HID `1.11`, report descriptor **407 B** |

ALSA sees the dongle as a normal USB-audio card (`USB-Audio - Logitech G933
Gaming Wireless H`, playback + capture) **[TOOL]**. Audio needs no Charlotte
code. Everything Charlotte could ever configure lives on interface 3,
`/dev/hidraw4` (`usb-…-2/input3`, HID id `0003:046D:0A5B.0026`, empty uniq).

## 3. HID report descriptor (407 B, from sysfs) **[USB]**

Top-level collections, in order. Sizes are payload excluding the report-ID
byte; total = payload + 1 where an ID exists.

| Report | Dir | Payload | Meaning |
|---|---|---|---|
| `0x01` | IN | 4 B | Consumer page `0x0c`: volume-inc/dec bits (usages `0xe9/0xea`) + padding. Kernel: `…Consumer Control` input device, volume keys |
| `0x08` | IN | 1 B | Telephony page `0x0b`: hook-switch + headset/mute bits + padding. Kernel: second input device |
| `0x11` | IN+OUT | **19 B** | **Vendor page `0xff43`, usage `0x0202`: one opaque 19-byte array each way** |
| `0xff` | IN | 4 B | Vendor `0xff00:0x0001` → logical `0x000a`: one 32-bit field, usage `0x0b`, signed range ≈ ±2³¹ |
| `0x90` | IN+OUT | 14 B | Vendor `0xff00:0x0022`: byte usage `0x33`, byte usage `0x34`, u16 Generic-Desktop `0x3b` (Byte Count), 10 B Ordinal-page (`0x0a`) array |
| `0xc4` | IN+OUT | 63 B | Same head as `0x90`, 59 B Ordinal array |
| `0xff` | FEATURE | 63 B | Vendor `0xff00:0x000c`: u8 Byte Count + counted-buffer Ordinal array (feature reports travel on EP0 control transfers) |
| `0xe2` | IN | 63 B | Same Byte-Count + counted-buffer layout as interrupt input |

Notes:

- There is **no report ID `0x10` anywhere**, and no `0x11` under `0xff00`.
  The only HID++-sized report is `0x11`/19 B, and it sits under
  `0xff43:0x0202`, not under the usual `0xff00:0x0001` **[USB]**.
- No OUT interrupt endpoint exists. Output reports (`0x11`, `0x90`, `0xc4`)
  must go via HID `SET_REPORT` control transfers on EP0 **[INF]**.
- The `0xff00` reports (`0x90`/`0xc4`/`0xe2`/`0xff`) are **not HID++ framing**:
  their sizes (14/63/63 B) and structured heads (usages `0x33`/`0x34`, Byte
  Count, ordinal arrays) do not match HID++ short (6 B) or long (19 B)
  payloads **[USB]**. Their semantics are unknown **[?]** — plausibly the
  headset-native channel for EQ/lighting/battery, given the LGS manifest
  hints (`f8070` lighting, 10-band EQ) recorded in `docs/FINDINGS-logitech.md`
  §7.3, but no byte has been observed on the wire.
- Sibling comparison (same sysfs method): G502 X `hidraw3` declares `0x10`
  (6 B) **and** `0x11` (19 B) under `0xff00`; G512 `hidraw1` declares `0x11`
  (19 B) under `0xff43:0x0602` and **no `0x10`**, plus a 63 B `0x12` **[USB]**.
  So "only `0x11` under `0xff43`" is a Logitech wired-device pattern, not a
  G933 anomaly.

## 4. Why the module skips it — two stacked causes

1. **Today: permission.** `open("/dev/hidraw4")` → `PermissionDenied` →
   skipped at `main.rs:266`, before any ping. (Verified by `EACCES` above;
   `--permissions` re-check pending the build in §1.)
2. **With permission: the ping itself is undeclared.** `discover()` accepts
   `0xff00`/`0xff43` nodes (`main.rs:425`); hidapi lists 17 collections for
   `hidraw4`, every vendor-page one with the same path, pid, product and
   empty serial, so they merge into one `Discovered` with a single path. `Device::new` then pings device index `0x00`, then `0xff`
   (`crates/hidpp/src/device.rs:58`). But `ping()` carries 3 params, so the
   codec frames it as a **short report `0x10`, 7 bytes**
   (`crates/hidpp/src/device.rs:105`, `crates/codecs/src/hidpp.rs:263`).
   Report `0x10` is not declared in the G933 descriptor (§3). Sending an
   undeclared output report stalls the USB control transfer → `EPIPE`
   ("Broken pipe") → `HidError::Io` → `HidppError::Io` → with
   `CHARLOTTE_DEBUG=1`, `0a5b did not answer (HID++ I/O error: Broken pipe…)`
   and skip (`main.rs:275`). That matches the historical symptom; it was
   **not** re-observed today because the open already fails. The existing
   `--probe` walk is short-only too (`crates/core/src/probe.rs:106`), so it
   would record the same `no reply` after unblocking — it cannot answer the
   long-only question yet.

**Long-only hypothesis [INF, unproven]:** a HID++ long frame is exactly
20 bytes total — ID `0x11` + 19 B (`crates/codecs/src/hidpp.rs:29`), the
size the `0xff43` collection declares. If the dongle speaks HID++ at all,
it can only be long-form over `0xff43:0x11`. But the collection is an opaque
array: 19 B is also just a vendor pipe size (cf. G512's `0x12`/63 B beside
its `0x11`). Size alone proves nothing, so no transport change was made.

The static table already has a G933 entry (`crates/hidpp/src/descriptor.rs:129`,
zones left/right) — correct and harmless: every setting is still gated on a
feature answering during enumeration, so the entry surfaces nothing until a
ping succeeds.

## 5. Conclusion

Not audio-only (interface 3 HID is real and vendor-rich), and not standard
HID++ as this codebase speaks it (short `0x10` undeclared; `0xff00` reports
are a different, undecoded protocol). Possibly HID++ **long-only** on
`0xff43:0x11` — untested, because `hidraw4` is `0600` and this sandbox may
not elevate. No speculative code; the descriptor entry stays inert.

## 6. Next probe (read-only; run after §1 unblock)

Existing baseline first (expected: write failure / no reply per §4):

```sh
./target/orch/debug/charlotte-core --permissions
./target/orch/debug/charlotte-core --probe --path /dev/hidraw4 --json
```

Then a **long-form ping**, ping params `[0,0,mark]`, `mark=0x7f`
(software-id 1 → function/software byte `0x11`), at both device indexes:

```
idx 0x00: 11 00 00 11 00 00 7f 00×13    (20 bytes, then read ≤1 s)
idx 0xff: 11 ff 00 11 00 00 7f 00×13
```

HID++-alive reply: `11 <idx> 00 11 <major> <minor> 7f …`.
Long `getFeature` likewise: `11 <idx> 00 00 <feature-hi> <feature-lo> 00×14`
for `0x0000, 0x0003, 0x0005, 0x1004, 0x8070, 0x8100`.
Record: write errno, raw reply hex, and timeout-vs-reply per frame.
**No writes to the `0xff00` collection** (`0x90`/`0xc4`) in this probe.

Decision rule:

- Long ping answered (or HID++ error frame, feature `0xff`) → HID++ long
  transport is real: implement per-device long-report selection in the
  module, then declare only features that answer `getFeature`.
- `0x11` write stalls, or silence at both indexes → `0xff43:0x11` is not
  HID++. Then the only remaining surface is the `0xff00`
  `0x90`/`0xc4`/`0xe2` protocol, which needs one-control-at-a-time RE
  (vendor app on Windows, diffing `0x90`/`0xc4` reports) before any code.

## 7. Evidence commands run (2026-12-10, this host)

```sh
ls -l /dev/hidraw4; getfacl /dev/hidraw4        # 0600 nobody:nogroup, no ACLs
lsusb -v -d 046d:0a5b                           # partial (couldn't open device)
# sysfs: /sys/bus/usb/devices/3-2{,:1.0,:1.1,:1.2,:1.3}, udevadm info,
# /sys/class/hidraw/hidraw4/device/report_descriptor (407 B, parsed offline),
# sibling descriptors hidraw1/hidraw3 parsed the same way
# /proc/bus/input/devices (consumer + telephony input devices, empty uniq)
python3 -c 'open("/dev/hidraw4","rb")'          # Errno 13 EACCES (r+b identical)
cat /proc/asound/cards                         # USB-Audio G933 present
# built charlotte-core (gap tree): --permissions → hidraw4 denied, exit 3;
# --probe --path /dev/hidraw4 --json → exit 2, open denied (no write sent);
# --probe --json → 17 hidraw4 collections, all serial '' (other devices'
# serials redacted here, none recorded in this file)
```

No HID report was written; the device's audio path was not disturbed.
