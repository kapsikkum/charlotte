# Clean-room notes: Razer Kraken V4 X (HID LampArray)

## Sources
| Source | Used for | Not used for |
|---|---|---|
| USB HID Usage Tables, "Lighting and Illumination" page 0x59 (LampArray) | report ids, field order, LampArrayKind names, multi-update layout, autonomous-mode semantics | no code |
| The device's own HID report descriptor (read from `/sys/class/hidraw/hidraw1/device/report_descriptor`) | confirming report ids 0x81-0x86 and field sizes | |
| Live GET_FEATURE reads of 0x81 and 0x83 on the owner's headset | captured bytes pinned in `src/lib.rs` tests | |

No Razer software, driver, binary or decompiled output was consulted. No code from OpenRazer or OpenRGB was read or copied. The Razer 91-byte frame used by the laptop/keyboard modules does NOT apply: the headset timed out on it.

## Hardware verification (one headset, USB 1532:056d, Linux hidraw)
Verified by reading the device:
- 0x81 LampArrayAttributes: 2 lamps, 140x10x110 mm, kind 11 (Headset), min update interval 20 ms.
- 0x82 select + 0x83 read for lamp 0 and lamp 1: RGB+intensity 8-bit, programmable.

Writes accepted by the device (no stall) but NOT confirmed by observation or read-back:
- 0x86 LampArrayControl (autonomous on/off) and 0x84 LampMultiUpdate (colour). Both are write-only by the HID spec: GET_FEATURE on 0x82/0x84/0x85/0x86 returns EPIPE on this device.

Because they cannot be read back, `lighting.color` and `lighting.autonomous` are only exposed when `CHARLOTTE_KRAKEN_LIGHTING=1`. `apply` returns what it sent as `actual`. Remove the gate only after a person has watched the ear cups change.

Not implemented: the proprietary reports (0x01, 0x04, 0x05, 0x20/0x21, 0x30/0x31, 0x40/0x41, 0x70/0x71). Their meaning is unknown and none was written.
