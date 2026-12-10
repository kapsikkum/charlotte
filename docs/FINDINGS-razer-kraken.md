# Findings: Razer Kraken V4 X (1532:056d)

- hidraw interface 3 exposes two HID collections. Neither is the Razer 91-byte frame; the standard frame times out (ETIMEDOUT) with transaction ids 0x1f, 0xff and 0x3f.
- Collection 1 (Consumer Control, usage page 0x0c): input 0x52 is two consumer-control bits (usages 0xe9/0xea, volume up/down); reports 0x01, 0x04, 0x05, 0x08, 0x0c, 0x20/0x21, 0x30/0x31, 0x40/0x41, 0x70/0x71 are opaque vendor-style byte arrays (usage 0). Purpose unknown. Not probed with writes.
- Collection 2 (usage page 0x59, LampArray): feature reports 0x81 attributes, 0x82/0x83 lamp attributes request/response, 0x84 multi-update, 0x85 range-update, 0x86 control. This is the standard HID LampArray and is what the module uses.
- Measured: 2 lamps, kind Headset, 20 ms min update, lamp 0 at x=25 mm and lamp 1 at x=40 mm (y=50 mm, z=10 mm), both RGB programmable.
- 0x82, 0x84, 0x85 and 0x86 are write-only on this device: GET_FEATURE gives EPIPE, so colour and autonomous mode cannot be read back.
- A write test (host control, red, green, blue for 3 s each, then autonomous restored) completed with every write accepted. The effect on the ear cups was not observed by the author of the module.
