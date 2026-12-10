# Clean-room notes: Logitech HID++ 2.0

This file records where the protocol knowledge in `crates/hidpp` and
`modules/logitech-hidpp` came from, what is verified, and what is still inferred.

## Sources

| Source | Used for | Not used for |
|---|---|---|
| Logitech HID++ 2.0 public specification | framing, root feature, error codes, function numbers | no code or tables copied |
| libratbag `src/hidpp20.c`, `src/hidpp20.h` | cross-check of feature ids, function numbers and payload offsets | no source copied; GPL-2.0 code was read as a protocol reference only |
| Solaar `lib/logitech_receiver/hidpp20.py`, `settings_templates.py`, `common.py` | cross-check of battery, DPI, LED effect and report-rate layouts | no source copied; GPL-2.0 code was read as a protocol reference only |
| Solaar `lib/logitech_receiver/base.py` notification dispatch | cross-check that HID++ 2.0 notifications carry software id 0 | no source copied; GPL-2.0 code was read as a protocol reference only |
| OpenLogi HID++ feature documentation (`openlogi.org/hidpp/features/`) | notification layouts for `0x1004`, `0x1000`, `0x1d4b`, `0x1b04` (event fn 0 payloads) | documentation read as a protocol reference; no code copied |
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
10. **Descriptor data.** G502 X DPI 100..25600 step 50, G933 one-cup-per-side
    zones, and all button counts come from vendor manifests/teardowns and
    product knowledge, not from this host's devices. (The G512 key layout was
    an inferred 5×15 hint here; it was replaced by the probed grid below.)
11. **`0x1b04` info layout.** `[control_id_u16, task_id_u16, flags]` is read-only.
    No `setCidReporting` is implemented because the divert/mapping payload was not
    certain enough to write.

## Deliberate omissions

- No `0x8081` per-key lighting (the G512 does not answer it; it answers
  `0x8080`, implemented below) and no `0x8080` fn 4 (set-all-keys), whose
  payload was not probed.
- No `0x8060` probe, no onboard profiles, no macros, no EQ/audio, no firmware
  update, no HID++ 1.0.
- Interrupt-pipe notifications are parsed only for the layouts listed under
  "HID++ notifications" below; other event functions are skipped. `events`
  still polls the battery at most once per 5 s as a fallback and otherwise
  returns `{"timeout":true}`.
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

## HID++ notifications (2026-12-10)

Code: `crates/hidpp/src/notifications.rs`, `Device::next_notification` in
`crates/hidpp/src/device.rs`, module wiring in
`modules/logitech-hidpp/src/main.rs` (`Service::events`).

Sources (protocol reference only, nothing copied): OpenLogi HID++ feature
documentation for `0x1004` (event fn 0 reuses the fn-1 status layout),
`0x1000` (event fn 0 broadcast `[level, next_level, status]`), `0x1d4b`
(event fn 0 `[status, request, reason]`) and `0x1b04` (event fn 0 diverted
buttons, four big-endian control ids); Solaar `base.py` for the rule that
HID++ 2.0 notifications carry software id 0 while replies echo the request
software id (`1..=0xf`); libratbag `hidpp20.h` cross-check of the `0x1000`
status enum (`0..=7`).

**Verified on hardware, 2026-12-10:** the rebuilt module binary against the
wired G502 X (`046d:c099`, `/dev/hidraw2`) and G512 (`046d:c33c`,
`/dev/hidraw0`, both world-readable after the udev rule). `events` with
`timeout_ms` 2000 and 500 answered in 2.00 s / 0.50 s with
`{"timeout":true}` on both devices, inside the host contract (timeout plus
2 s grace). Neither wired unit reports a battery feature (no `battery.*`
settings, no battery readback), so the battery-notification and
fallback-poll paths were **not** exercised on hardware; no notification of
any decoded type arrived during the idle waits. Decoding correctness rests
on the scripted-frame tests in `crates/hidpp/tests/notifications.rs`.

Not decoded: `0x1b04` raw-XY (fn 1), analytics-key (fn 2) and raw-wheel
(fn 4) events. They only occur while a control is diverted via
`setCidReporting`, which this stack deliberately never enables (see the
`0x1b04` note above), so there is nothing honest to decode against yet.
Receiver slot walking beyond `0x00`/`0xff` stays out of scope for the
reasons recorded in `docs/HIDPP.md` §6.

## Onboard profiles, button bindings and macros (`0x8100`)

Code: `crates/hidpp/src/features/onboard.rs`, `modules/logitech-hidpp/src/{profiles,script}.rs`.

Sources: libratbag `src/hidpp20.h` and `src/hidpp20.c` read as a protocol
reference only (GPL-2.0, nothing copied): function numbers, button-binding byte
layout, special-action ids, macro opcode values, CRC placement. Layouts were
re-derived and tested here against a simulated memory.

**Verified on a real G502 HERO (firmware U1 27.03.B0010), 2026-12-09:**

- `0x8100` is feature index 12; description reports memory model 1, profile
  format 2, macro format 1, 5 profiles, 11 buttons, 16 sectors of 256 bytes.
- Sector CRC is CRC-16/CCITT-FALSE, big-endian in the last two bytes. It matched
  on the directory and all five profile sectors read from the device.
- Sectors 6..15 were all zero (no CRC) on a unit with no macros.
- Write sequence (`6` start, 16-byte `7` chunks, `8` end) stored a sector that
  read back byte-identical: an identical rewrite of sector 1, a one-binding edit,
  and a macro in sector 6.
- A binding edit changed only the four binding bytes and the CRC.
- Button bindings decoded as expected (left/right/middle/back/forward, DPI
  shift/prev/next, cycle profile, tilt left/right).
- A full restore from a pre-test dump left all 4096 bytes identical.
- Writing an all-zero (CRC-less) sector stores the data but the end-of-write
  request is not acknowledged (timeout). Sealed sectors acknowledge normally.

**Macro execution, verified by capturing the mouse's keyboard interface
(`evtest`) while the user pressed the buttons (2026-12-09):**
- `0x43` key down, `0x40` delay, `0x44` key up, `0xff` end, bound with
  `00 <sector> 00 00`: a single-key macro fired F12 down then up 21 ms later.
- `0x02` as the **last op** before `0xff` repeats the whole macro while the
  button is held; the cycle in progress finishes, then it stops on release.
  22 repeats in 2.6 s at a 123 ms period for a 20 ms + 100 ms body.
- `0x01` between key down and key up holds the key until the button is released
  (F14 down at press, up at release 1.95 s later).
- `0x03` as the **last op** starts a repeating macro on one press and stops it on
  the next press. One run: 54 repeats over 6.6 s, last event a key-up. A second run
  with a quick double tap showed a 48 ms gap (stop then restart), consistent with
  that reading.
- Period accuracy of `interval` padding: a requested 150 ms period measured
  153 ms on all 9 gaps (about 3 ms device overhead per loop), the 10 ms hold of
  `hold 10ms` measured 11 ms and the default 20 ms hold 21 ms.
- An unrolled `repeat 5 interval 100ms { f16 }` (57 bytes, crossing several
  16-byte chunks inside one sector) fired exactly 5 presses 102 ms apart with a
  21 ms hold, then stopped. Multi-chunk macros within one sector therefore work.
- A macro modifier byte of `0` with the key's own HID usage works for modifier
  keys as separate down/up ops (modifiers `0xe0..0xe7`).

**Not verified:** `0x02` / `0x03` / `0x01` anywhere other than as described
above (the compiler never emits them elsewhere); `0x60` jump, `0x41/0x42`
button and `0x45/0x46` consumer opcodes (not emitted); macros that continue over
more than one sector; consumer-key bindings. The opcode values `0x01..0x03` and
`0x60` come from libratbag's `hidpp20.h`; their operands and placement are not
described there and were found by experiment. Modifier bytes other than `0` in
key ops are not exercised by the script language.

Safety limits in code: sector 0 is never written; only the active profile's
sector and macro sectors 6..9 are written; only profile format 2 / macro format
1 in onboard mode is offered; every write is read back; an edit that would leave
no left-click button is refused.

## Per-key lighting (`0x8080`), verified on a G512

Code: `crates/hidpp/src/features/perkey.rs`,
`modules/logitech-hidpp/src/perkey.rs`. The very-long report (`0x12`) framing
needed by fn 2 replies and large fn 3 frames lives in
`crates/codecs/src/hidpp.rs`.

Sources, read as protocol references only (no code, tables or comments
copied):

- OpenRGB `LogitechHIDPP20Controller` (feature/function numbers, fn 0/1/2/3/5
  payload offsets, 14 entries per frame, busy-retry on flush).
- OpenLogi feature pages for `0x8080`/`0x8081` (`openlogi.org`), which agree
  on the `0x8080` fn 3 framing (`key_type`, `count`, `(key_id, R, G, B)`)
  and the fn 5 flush. These layouts were derived from Options+ static
  analysis there; here they were re-derived from the byte layouts and then
  checked against the device below.
- libratbag lists `0x8080`/`0x8081` by name only and implements neither;
  Solaar marks `0x8080` unsupported and implements `0x8081` (absent on this
  G512). Neither supplied a usable `0x8080` layout.
- USB HID 1.12 keyboard usage page (public specification) for key identity
  in the layout mapping; row breaks/counts from this repo's wireframe grid
  (`tools/wireframes/overlays.py`, read off the product photo).

**Verified on a real G512 (046d:c33c), 2026-12-10.** The HID++ node answered
at device index `0xff`; `0x8080` is feature index `0x0c`, version 2;
`0x8081` is absent (root `getFeature` on both hidraw nodes).

- fn 0 reply params start `00 41 00 00 01 00 02`: type flags `0x0041`
  (keyboard `0x01`, indicators `0x40`).
- fn 1: keyboard reported count 104, indicators 3 (parameter bytes
  `ff ff ff`); key types outside the flags (e.g. `0x08`) are rejected.
- fn 2 (very-long replies): keyboard ids `4..=101, 135..=139, 224..=231`
  (111 ids), indicator ids `1..=5`; every colour initially `(0,0,0)`.
  An empty page at start index 112 ends the keyboard walk. **The fn 1
  counts disagree with fn 2 (104 vs 111, 3 vs 5)**, so fn 2 is treated as
  authoritative and fn 1 is not a gate.
- fn 3 staging usage 4 at `#ff00ff`, then fn 5 flush: fn 2 read the key
  back as `#ff00ff`. The `0x8070` zone effect (fn 14) was byte-identical
  before and after. The key was restored to black, flushed, and read back
  black. A single-entry fn 3 fits a long report; the codec selects the
  very-long report only when the payload needs it.
- The same write through the shipped module (`apply lighting.keys
  {"a": "#ff00ff"}`) returned that map as `actual`, a fresh `read`
  confirmed it with the zone effect unchanged, and `apply {}` restored the
  all-black state. That apply also exercises the multi-frame very-long
  path (blackouts for the other 103 grid keys).
- Layout: the 104 physical keys (function row 16, number 21, QWERTY 21,
  ASDF 16, ZXCV 17, bottom 13) match both the fn 2 ids and the wireframe
  grid — six rows, not the descriptor's earlier inferred 5×15, which was
  corrected to 6×21. The seven extra probed usages (`50, 100, 135..=139`)
  have no physical key; they and the five indicator keys keep generic ids
  (`u50`, `ind1`, …) outside the grid rather than guessed names.

**Not verified:** persistence across a replug (no persistence byte was
observed in fn 3/fn 5 payloads; the fn 2 request persistence byte is sent
as 0); fn 4; the identities of the indicator keys; per-key behaviour while
a `0x8070` zone effect is animating.

## Button labels and structured macro editor

- Button labels come only from the verified default bindings of the
  device's onboard profile (left, right, middle, back, forward, DPI shift,
  wheel tilt right/left). Buttons without a verified default are labelled
  by number only; nothing is guessed.
- The `buttons` setting declares an option list (mouse buttons, DPI
  actions, profile cycle, wheel tilt, disabled, key combos, `Macro N`)
  and the keys it can encode; no new device traffic is involved.
- The `macro_editor` setting (compatible new kind) carries a structured
  macro (mode, count, interval, key hold, ordered steps). The module
  compiles it to the script grammar documented above, writes it through
  the same verified path and reads it back. The structured form is kept in
  a side file (`macros.json`) and shown only while it still recompiles to
  exactly the ops stored on the device; otherwise the decoded ops are
  shown. No new opcodes are emitted.

## Mouse-button macro steps (verified on hardware)

Opcodes `0x41` (button down) and `0x42` (button up), operand a big-endian
16-bit button mask (left 1, right 2, middle 4, back 8, forward 0x10).
Verified on a G502 HERO by writing test macros, capturing the mouse's pointer
interface with evtest and pressing the bound button:

- E1 left down, 100 ms, up: LEFT down, ~100 ms later up. Matched.
- E2 right then middle, 50 ms holds: matched.
- E3 back then forward: matched (evdev names SIDE = back 0x113, EXTRA =
  forward 0x114).

`script::VERIFIED_MOUSE_BUTTONS` lists exactly these five. Other masks are
not emitted and are refused with a reason.

**Combined key + held click (verified):** B1 (left down, 300 ms, F13 down/up,
300 ms, left up) on the thumb button produced LEFT down at 0 ms, F13 at about
301/332 ms and LEFT up at about 633 ms.

**E4 resolved:** the earlier E4 saw nothing because index 7 (button 8) is not
the physical button that was pressed; the test said nothing about the macro.

## Modifier keys (ctrl and shift verified; others refused)

The earlier B2 test (`43 00 e0` ctrl down, left click, `44 00 e0`) produced no
CTRL event, and an older note here claimed modifier usages `0xe0..0xe7` work
as separate key ops. **That claim was wrong and is withdrawn**: a modifier
usage in the key byte with mask 0 does not press anything. The mask byte
carries the modifiers. Verified on a G502 HERO by `mouse_exp3.py` (evdev
capture of the pointer and keyboard interfaces):

- C1 `43 01 00` / `44 01 00`: CTRL down/up, 61 ms hold.
- C2 `43 01 06` / `44 01 06`: CTRL+C in one op.
- C3 `43 01 00; 43 00 06; ...`: CTRL down at 0 ms, C down 31, C up 92,
  CTRL up 123 (correct ordering).
- C4 mask `01` plus usage `e0`: also CTRL (redundant, never emitted).
- Direct button bindings: `80 02 01 06` = ctrl+c, `80 02 01 00` = ctrl alone,
  `80 02 02 04` = shift+a (shift mask `02`), `80 02 00 68` = plain F13.

Encoding in the compiler: modifiers become the mask of the first plain key
(`ctrl+c` is one op pair `43 01 06` / `44 01 06`); a modifier alone is
`(mask, 0)`; `down:`/`up:` accept `ctrl+c`-style single presses. Only ctrl
(`0x01`) and shift (`0x02`) are accepted. **Not verified:** alt (`0x04`),
super (`0x08`) and the right-hand variants; they are refused with "not
verified on this device yet", the editor does not offer them, the recorder
skips them and the picker has no Alt+Tab. Existing device data that uses
them is still decoded and shown. Copy/Paste/Cut/Undo (ctrl-based) are in the
picker again.

## Button labels and structured macro editor

- Button labels come only from the verified default bindings of the
  device's onboard profile (left, right, middle, back, forward, DPI shift,
  wheel tilt right/left). Buttons without a verified default are labelled
  by number only; nothing is guessed.
- The `buttons` setting declares an option list (mouse buttons, DPI
  actions, profile cycle, wheel tilt, disabled, key combos, `Macro N`)
  and the keys it can encode; no new device traffic is involved.
- The `macro_editor` setting (compatible new kind) carries a structured
  macro (mode, count, interval, key hold, ordered steps). The module
  compiles it to the script grammar documented above, writes it through
  the same verified path and reads it back. The structured form is kept in
  a side file (`macros.json`) and shown only while it still recompiles to
  exactly the ops stored on the device; otherwise the decoded ops are
  shown. No new opcodes are emitted.

## Mouse-button macro steps (verified on hardware)

Opcodes `0x41` (button down) and `0x42` (button up), operand a big-endian
16-bit button mask (left 1, right 2, middle 4, back 8, forward 0x10).
Verified on a G502 HERO by writing test macros, capturing the mouse's pointer
interface with evtest and pressing the bound button:

- E1 left down, 100 ms, up: LEFT down, ~100 ms later up. Matched.
- E2 right then middle, 50 ms holds: matched.
- E3 back then forward: matched (evdev names SIDE = back 0x113, EXTRA =
  forward 0x114).

`script::VERIFIED_MOUSE_BUTTONS` lists exactly these five. Other masks are
not emitted and are refused with a reason.

**Combined key + held click (verified):** B1 (left down, 300 ms, F13 down/up,
300 ms, left up) on the thumb button produced LEFT down at 0 ms, F13 at about
301/332 ms and LEFT up at about 633 ms.

**E4 resolved:** the earlier E4 saw nothing because index 7 (button 8) is not
the physical button that was pressed; the test said nothing about the macro.

## Modifier keys (NOT verified; refused)

B2 (`43 00 e0` ctrl down, left click, `44 00 e0`) produced the click but **no
CTRL key event**, so a modifier pressed with the plain key-down opcode does not
work. This also contradicts the earlier note here that modifier usages
`0xe0..0xe7` work as separate down/up ops: that note was never confirmed by a
capture and is withdrawn. Until a capture shows a working encoding, the
compiler refuses ctrl/shift/alt/super in macro scripts, structured steps,
hold-until-release and `key:` button bindings ("modifier keys ... are not
verified on this device yet"), the editor offers no modifier keys and the
recorder skips them, and the picker lists no Ctrl/Alt shortcuts. Existing
bindings and macros that use modifiers are still decoded and shown. Candidate
encodings (modifier mask in the key-down op, one-op chords, direct bindings
with a modifier byte) are tested by `mouse_exp3.py`.

## Button labels

Capture on the user's G502 HERO: the small button behind the scroll wheel is
button 9 (a marker macro bound there fired). Its factory binding is "cycle
profile" (special `0x0a`), and the five factory profiles carry different
DPI settings in their headers (read from the backup, layout inferred: profile 1
lists 1200/2400/3200/6400, profile 2 lists 800/1800/3200/6400, profiles 3 to 5
hold a single 2400, 3200 and 6400), so cycling profiles also changes DPI. It is labelled "Profile / DPI cycle (button
behind the wheel)". Buttons 6 to 8 have factory bindings (DPI shift, DPI down,
DPI up) but the owner reports no such buttons, so they are labelled by number
only.
