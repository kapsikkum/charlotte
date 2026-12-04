# Clean-room notes: Logitech HID++ 2.0

This file records where the protocol knowledge in `crates/hidpp` and
`modules/logitech-hidpp` came from, what is verified, and what is still inferred.

## Sources

| Source | Used for | Not used for |
|---|---|---|
| Logitech HID++ 2.0 public specification | framing, root feature, error codes, function numbers | no code or tables copied |
| libratbag `src/hidpp20.c`, `src/hidpp20.h` | cross-check of feature ids, function numbers and payload offsets | no source copied; GPL-2.0 code was read as a protocol reference only |
| Solaar `lib/logitech_receiver/hidpp20.py`, `settings_templates.py`, `common.py` | cross-check of battery, DPI, LED effect and report-rate layouts | no source copied; GPL-2.0 code was read as a protocol reference only |
| `docs/FINDINGS-logitech.md` §1, §7 | USB PIDs, usage pages, LGS manifests, zone names, button counts | nothing beyond what that document tags |
| LGS 9.02.65 `Resources/<MODEL>/Manifest/*.xml` (outside the repo) | G933 zones, G502 control count, feature id hints | no vendor assets shipped |

Protocol facts (feature ids, function numbers, byte offsets, error bytes) are
not copyrightable expression. No function body, parser structure, table literal
or comment text was copied from libratbag or Solaar. The Rust here was written
from the byte layouts and then covered with its own tests.

Feature ids `0x8070` (not `0x8071`) and the `f8070_` view prefix come from the
G933 LGS manifest, as recorded in `docs/FINDINGS-logitech.md` §7.1.

## Hardware verification

**Nothing has been run against real hardware.**

`/dev/hidraw*` on the development host is root-only and the sandbox sets
`no_new_privs`, so no HID feature request has been sent. All tests use a scripted
transport. No test asserts a value that was measured from a device, because none
was.

Consequences:

- Device index detection, root ping mark matching, and timeout behaviour are
  tested against expected frames, not against a receiver.
- Battery percentages, DPI values, report rates, LED effects and control tables
  in the tests are synthetic payloads built from the public layouts.
- The descriptor ranges and button counts are from manifests/teardowns, not from
  `getSensorDpiList` or `getCidInfo` on the actual units.

## Inferred, not yet verified

1. **Root ping frame.** Feature `0x0000`, function 1, parameters
   `[0, 0, mark]`, reply `[major, minor, mark]`. Cross-checked against Solaar's
   `base.ping`; the mark check is stricter than "any root reply".
2. **`0x1814` as report rate.** Current Solaar maps `0x1814` to `CHANGE_HOST`
   and uses `0x8060` for adjustable report rate. The brief specified `0x1814`, so
   that is what is probed. If fn 1 does not return code 1/2/4/8, the setting is
   omitted. This needs hardware confirmation; the wrapper is written so a wrong
   feature map fails closed rather than writing to the wrong feature.
3. **Report-rate direction.** Code 1 = 1 ms = 1000 Hz, code 8 = 8 ms = 125 Hz,
   per libratbag `hidpp20.h` and Solaar. The brief's `1/2/4/8 = 125/250/500/1000`
   is inverted and was not followed.
4. **`0x8070` function numbers.** fn 0 info, fn 1 zone info, fn 2 effect info,
   fn 3 set effect, fn 14 get effect. The brief listed 1/2/3/4 for the first four
   operations; that is shifted by one and was not followed. Confirmed by
   libratbag and Solaar, not by hardware.
5. **Unified battery fn-0 fallback.** Only the standard fn-1 status layout is
   documented here; the fallback reuses the same parser on fn 0. Unverified on
   firmware that actually needs it.
6. **LED fixed-effect intensity.** `0x8070` fixed colour has no intensity field.
   Reading a fixed effect reports 100; writing a fixed effect ignores a requested
   intensity and the read-back returns 100. This is a reported quantisation, not
   a hidden slider.
7. **Legacy LED on/off mapping.** `0x1300` has no percentage brightness. The
   module maps 0 % to off and anything above 0 to on. `0x80` (breathing) is read
   as on.
8. **Breathing/cycle parameters.** Period is sent in milliseconds and waveform
   is left at 0 (default). The device may clamp or ignore the period; `apply`
   reports whatever it reads back.
9. **Receiver transport.** Device index `0xff` is reported as
   `{"receiver":{"slot":255}}`; slot walking 1..6 is not implemented, so a
   device behind a receiver at a numbered slot is not discovered yet.
10. **Descriptor data.** G502 X DPI 100..25600 step 50, G512 5×15 key layout,
    G933 one-cup-per-side zones, and all button counts come from vendor
    manifests/teardowns and product knowledge, not from this host's devices.
11. **`0x1b04` info layout.** `[control_id_u16, task_id_u16, flags]` is read-only.
    No `setCidReporting` is implemented because the divert/mapping payload was not
    certain enough to write.

## Deliberate omissions

- No `0x8081` per-key lighting matrix. The G512's 5×15 layout is in the
  descriptor but no setting is emitted for it.
- No `0x8060` probe, no onboard profiles, no macros, no EQ/audio, no firmware
  update, no HID++ 1.0.
- No interrupt-pipe notification parsing. `events` polls the battery at most once
  per 5 s and otherwise returns `{"timeout":true}`.
- No reading of `/sys/class/power_supply`; the kernel driver's battery view is not
  duplicated or fought over.

## Verification checklist for hardware

When a readable node is available:

```sh
cargo test -p charlotte-hidpp
cargo build -p logitech-hidpp
cp target/debug/logitech-hidpp modules/logitech-hidpp/bin/
cargo run -p charlotte-app -- --list-modules
cargo run -p charlotte-app -- --dump
```

Then check, per device:

- which index answered `0x00` or `0xff`, and whether the reported transport is
  right;
- which of `0x0003 0x0005 0x1004 0x1300 0x1814 0x1b04 0x2201 0x8070` actually
  answer, and their feature indexes;
- whether `0x1814` behaves as report rate or as `CHANGE_HOST`;
- whether the DPI range from `getSensorDpiList` matches the descriptor;
- whether `0x8070` zone count/locations match the manifest names;
- whether a written DPI/rate/effect reads back to the same value.

Until that runs, treat every setting as "implemented from the public layout,
not proven on this hardware".
