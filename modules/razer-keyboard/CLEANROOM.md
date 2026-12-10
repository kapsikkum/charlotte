# Clean-room notes: Razer keyboard (BlackWidow 2019, 1532:0241)

## Sources

| Source | Used for | Not used for |
|---|---|---|
| `crates/codecs/src/razer.rs` (this repo) | 91-byte feature report framing, XOR CRC, status bytes | n/a |
| OpenRazer driver / `razerchromacommon` (GPL-2.0), read as protocol reference | command class/id numbers (`0x0f02` effect, `0x0f04`/`0x0f84` brightness, `0x0081` firmware, `0x0082` serial), argument order, effect ids | no source copied; no tables, comments or structure reused |

Protocol facts (class/id numbers, byte offsets, effect ids) are not copyrightable
expression. No vendor binaries, installers or captures were used.

## Hardware verification (BlackWidow 2019, firmware 1.1, hidraw interface 0)

Verified on the real device with this module:

- `0x0081` firmware read, `0x0082` serial read: answered, parsed (`1.1`, serial).
- `0x0f84` brightness get and `0x0f04` brightness set: write then read-back;
  values 0, 40, 57, 100 read back exactly. This is the only setting with a true
  read-back.
- `0x0f02` effect set for off, fixed, breathing, cycle and wave: the keyboard
  answered status `successful` to each.

NOT verified:

- Whether the LEDs actually show the requested colour/effect. The development
  host had no way to look at the keyboard. Effects are accepted by the device;
  their visual result is untested.
- Wave direction naming: `right` sends direction byte 1, `left` sends 2. Which
  physical direction each is has not been checked.
- Wave speed byte `0x28` is the only value sent.
- The device exposes no effect getter, so `lighting.effect` is reported from the
  module's memory after an apply in the current session and is absent from `read`
  until then.
- Transaction id: the codec stamps `0x1f`; the keyboard echoes it. Other ids
  (`0xff`, `0x3f`) also worked in probing.

Not implemented: per-key lighting, macro keys / key remapping, game-mode,
polling rate.
