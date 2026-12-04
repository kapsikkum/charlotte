# Logitech RE findings: G HUB, LGS, G-series

Date: 2026-12-04. Status: descriptor enumeration only. No HID feature request has
been sent yet from this host.

Confidence tags: **[USB]** from the device descriptor (certain), **[TOOL]** from our
own probe output, **[INF]** inference, **[?]** not known.

## 0. Blocker

`/dev/hidraw*` on this host are owned by `nobody:nogroup` (`0600`/`0660`) and no
`uaccess` rule is installed. This sandbox also sets `no_new_privs`, so `sudo` refuses
to elevate:

```
sudo: The "no new privileges" flag is set, which prevents sudo from running as root.
```

Enumeration works unprivileged. The HID++ feature walk does not. Unblock with either:

```sh
# one-off, in a real terminal (not the sandbox)
sudo ./target/probe/debug/charlotte --probe --path /dev/hidraw3 --json
```

or install the rule once and re-plug the devices:

```sh
sudo tee /etc/udev/rules.d/60-charlotte.rules >/dev/null <<'EOF'
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="046d", TAG+="uaccess"
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="1532", TAG+="uaccess"
EOF
sudo udevadm control --reload
sudo udevadm trigger
```

After the rule, the same command runs without `sudo`, which is also the shipping
model (`docs/PLATFORM.md`).

## 1. Hardware on this host [USB][TOOL]

`./target/probe/debug/charlotte --probe` output, 15 top-level collections:

| Device | USB ID | Serial | hidraw | Vendor collection | Notes |
|---|---|---|---|---|---|
| G502 X | `046d:c099` | `207334724E46` | `hidraw2`, `hidraw3` | `0xff00:0x0001`, `0xff00:0x0002` on `hidraw3` | `hidraw2` is the mouse collection only (`0x0001:0x0002`) |
| G512 RGB | `046d:c33c` | `0D6539623132` | `hidraw0`, `hidraw1` | `0xff43:0x0602` on `hidraw1` | `hidraw0` is keyboard-only; `hidraw1` also has consumer control |
| G933 | `046d:0a5b` | *(empty)* | `hidraw4` | `0xff00:0x0001`, `0xff43:0x0202` | composite node: consumer, telephony, vendor pages together |

Consequences:

- **Never select a node by index.** Select by top-level usage page. A physical
  device exposes two or more hidraw nodes, and the vendor collection is not the
  first one.
- `hidraw3` and `hidraw1`/`hidraw4` are the likely HID++ carriers **[INF]**, based
  on `0xff00` / `0xff43` presence. Confirm with the probe, do not assume.
- G502 X and G512 report a serial. G933 reports none, so identity for receiver-hosted
  devices must come from HID++ device info (feature `0x0003`/`0x0005` once probed).
- Two identical G502 X bodies can be told apart by serial, which matches the plan's
  unit-ID rule.

Full descriptor map:

```
/dev/hidraw2  046d:c099  usage=0x0001:0x0002                       mouse
/dev/hidraw3  046d:c099  usage=0x0001:0x0006                       keyboard
/dev/hidraw3  046d:c099  usage=0x000c:0x0001                       consumer
/dev/hidraw3  046d:c099  usage=0x0001:0x0080                       system control
/dev/hidraw3  046d:c099  usage=0xff00:0x0001                       vendor
/dev/hidraw3  046d:c099  usage=0xff00:0x0002                       vendor
/dev/hidraw0  046d:c33c  usage=0x0001:0x0006                       keyboard
/dev/hidraw1  046d:c33c  usage=0x0001:0x0006                       keyboard
/dev/hidraw1  046d:c33c  usage=0x000c:0x0001                       consumer
/dev/hidraw1  046d:c33c  usage=0xff43:0x0602                       vendor
/dev/hidraw4  046d:0a5b  usage=0x000c:0x0001                       consumer
/dev/hidraw4  046d:0a5b  usage=0x000b:0x0001                       telephony
/dev/hidraw4  046d:0a5b  usage=0xff43:0x0202                       vendor
/dev/hidraw4  046d:0a5b  usage=0xff00:0x0001                       vendor
```

## 2. Probe tool

`charlotte --probe` (read-only):

```
--probe                         enumerate Logitech devices and their collections
--path /dev/hidrawN             walk HID++ 2.0 IRoot.getFeature for a candidate list
--feature 0x1004                read functions 0/1/2 of one present feature
--json                          machine-readable
```

It sends only `getFeature` requests. It never writes a setting, never calls
`feature_write`, and treats "absent" and "no reply" as data.

Candidate feature IDs it tests:

```
0x0000 0x0001 0x0003 0x0005 0x1000 0x1001 0x1004 0x1300 0x1814 0x1815
0x1b04 0x1df3 0x1e00 0x2110 0x2111 0x2201 0x2205 0x8071 0x8081 0x8100
```

## 3. Feature map to fill

Nothing here is verified yet. Fill from the probe output, one table per device.

| Feature ID | G502 X | G512 | G933 | Meaning (candidate) |
|---|---|---|---|---|
| `0x0000` | ? | ? | ? | root |
| `0x0001` | ? | ? | ? | feature set |
| `0x0003` | ? | ? | ? | device firmware version |
| `0x0005` | ? | ? | ? | device name |
| `0x1000` | ? | ? | ? | battery level/status (legacy) |
| `0x1001` | ? | ? | ? | battery voltage |
| `0x1004` | ? | ? | ? | unified battery |
| `0x1300` | ? | ? | ? | LED control (legacy) |
| `0x1814` | ? | ? | ? | report rate |
| `0x1815` | ? | ? | ? | extended report rate |
| `0x1b04` | ? | ? | ? | reprogrammable controls |
| `0x1df3` | ? | ? | ? | change host |
| `0x1e00` | ? | ? | ? | enable hidden features |
| `0x2110` | ? | ? | ? | illumination level |
| `0x2111` | ? | ? | ? | illumination level 2 |
| `0x2201` | ? | ? | ? | adjustable DPI |
| `0x2205` | ? | ? | ? | pointer speed |
| `0x8071` | ? | ? | ? | color LED effects |
| `0x8081` | ? | ? | ? | per-key lighting v2 |
| `0x8100` | ? | ? | ? | onboard profiles |

Rules for filling it:

- Record `featureIndex`, `featureType`, `featureVersion` from `IRoot.getFeature`.
- Record which hidraw node and which device index answered (`0x00` or `0xff`).
- Mark `absent` (error reply) separately from `no reply` (timeout).
- A feature that answers on one firmware may not exist on another; never key a
  capability off the model name alone.

## 4. On-device audio and keybinds

Not started. Planned, in this order:

1. Probe `0x1b04` and `0x8100` on the G512: button/control table, action encoding,
   onboard macro storage. This is the keybind path.
2. Probe the G933 vendor pages for EQ preset, sidetone, mic gain, surround. LGS
   writes these to the device, so they should be readable and restorable.
3. Only then decide whether the G933 exposes enough for a lighting-only module plus
   an on-device audio panel.

No LGS or G HUB install exists on this Linux host, so file-level RE still has to
happen on the Windows machine. `docs/FINDINGS-logitech.md` will gain the file map
then; the schema and method are in `PLAN.md` 4.2.

## 5. Open questions

- Which node carries HID++ on the G512: `hidraw0` or `hidraw1`?
- Does the G933 answer at device index `0x00` or only `0xff` (receiver)?
- Is `0xff00:0x0001` the HID++ interface on all three, or does the G512's
  `0xff43:0x0602` carry it instead?
- G933 serial is empty. Which feature returns a stable unit ID on Lightspeed?
- Do G502 X and G512 use the same report rate / DPI feature family, or per-device
  variants?

## 6. Commands run

```sh
./target/probe/debug/charlotte --probe
./target/probe/debug/charlotte --probe --path /dev/hidraw2   # exit 2, permission denied
```

Enumeration confirmed all three devices and their collections. The feature walk has
not run yet.

## 7. LGS 9.02.65: installer and file map

Obtained 2026-12-05. Not committed and not shipped; it lives outside the repo at
`/mnt/nvme-1tb/code/vendor/lgs/`.

| | |
|---|---|
| Source | `archive.org/details/lgs-9.02.65-x-64-logitech` |
| File | `LGS_9.02.65_x64_Logitech.exe` |
| Size | 125,871,888 bytes |
| SHA-1 | `4ce97a7acd1ad26d4c4a8ff6d7dc88ed1429beb7` (matches archive metadata) |
| MD5 | `d6b42ce958780c9fa554df6524929669` (matches) |
| Wrapper | Nullsoft installer, PE32 i386, 2018-10-05 |
| Payload | nested NSIS `Setup.exe` (x64), 4,796 files, ~341 MB unpacked |
| Authenticode | outer and inner both signed `CN=Logitech Inc`, DigiCert EV Code Signing |

Install layout after double extraction:

```
<install>/                       # $_5_
  LCore.exe                      # main app, native Qt x64
  Logitech Game Integrations.exe
  LAClient/ Drivers/ FWUpdate/ SDK/ Applets/ Resources/
  Resources/<MODEL>/Manifest/Device_Manifest.xml
  Resources/<MODEL>/Images/...
  Resources/Profile/*.xml
  Resources/ArqControlMgr/...    # JS applets
<install>/G-key/{x86,x64}/LogitechGkey.dll
<install>/LED/.../LogitechLed.dll
<install>/LCD/.../LgLcdApi.dll
<install>/Arx Control/.../LogitechGArxControl.dll
<install>/SteeringWheel/.../LogitechSteeringWheel.dll
```

`LCore.exe` is native x64 Qt, not .NET. It carries the HID discovery paths
(`Unifying`, receiver, LIGHTSPEED) as strings, so the protocol layer is in native
code, not in the manifests.

### 7.1 Device manifests

One directory per device under `Resources/`, 90 in total. Present: `G502`,
`G502RGB`, `G610`, `G810`, `G933`. **Absent:** G512 (`0xC33C`) and G502 X
(`0xC099`) — 9.02.65 predates both. Their manifests need G HUB or a newer LGS
(9.04.49, 2022). Do not infer G512 capabilities from G610.

The `fNNNN_` prefix in `view_id` is the HID++ 2.0 feature ID the view drives
**[MAN]**, which narrows the probe list:

| view_id | Feature ID | Seen on |
|---|---|---|
| `f1300_lighting_view` | `0x1300` | G502 |
| `f4522_disablekeys_view` | `0x4522` | G610 |
| `f8070_colorLEDEffects_view`, `f8070_multizone_view` | `0x8070` | G933 |
| `f8100_lighting_view` | `0x8100` | G-series lighting |

Note `0x8070`, not `0x8071` as the plan guessed. Treat all IDs as `[MAN]` until
the probe confirms them on hardware.

### 7.2 G502 manifest (G502, `0xC07D`)

- Probes: `usagepage 0xFF00` `usage 1` and `usage 2`, plus a `hidfilter_probe`.
- Lighting: `logo` intensity 255, `dpi` disabled, breathing rate 3000, sleep timer.
- Pointer: hardware mode default, four DPI steps (1200/2400/3200/6400), report
  rate 1000.
- Ten controls (`Button1`..`Button11`), each with a default task: `leftclick`,
  `rightclick`, `middleclick`, `back`, `forward`, `dpishift`, `dpidown`, `dpiup`,
  `scrollleft`.
- Views: device, macro assignment, onboard, pointer settings, lighting, surface
  tuning, input tracker.

### 7.3 G933 manifest (`0x0A5B`)

- Probe: `usagepage 0x0B` `usage 0x1`.
- `custom-eq` and `custom-lighting` enabled; battery widget, sleep indicator,
  firmware update indicator.
- 10-band EQ, plus a 2-band "simple" EQ. Preset list is embedded as JSON:
  FPS, MOBA, FLAT, Drop the Bass, Cinematic Gaming, and more. Each preset carries
  `advanced_eq.band_eqs[10]`, `simple_eq.band_eqs[2]`, and `use_simple_eq`.
- Lighting: `f8070_colorLEDEffects`, zones `logoGlow` and `primaryGlow`, effects with
  `effectId`, `intensity`, `rate`, `color`, plus a combined mode and sleep timer.
- Controls: `G1` → `cycle_effect`, `G2` → `surroundsoundtoggle`, `G3` → `eqcycle`.
  These are device-side button tasks, so EQ/surround state survives without LGS
  **[MAN]**.
- Views: audio levels and surround sound. No `sidetone` string exists in this
  manifest; if sidetone is exposed at all it is G HUB-era.

### 7.4 Profile, macro, and keybind format

`Resources/Profile/*.xml` is the user profile store. Shape:

```xml
<profiles>
  <profile guid="{...}" name="Default Profile">
    <target path=""/>
    <macros>
      <macro guid="{...}" name="A">
        <keystroke><key value="A"/></keystroke>
      </macro>
    </macros>
    <assignments devicecategory="Logitech.Gaming.Mouse.G502">
      <assignment contextid="Button4" shiftstate="1" macroguid="{...}"/>
    </assignments>
    <pointers>
      <pointer devicemodel="Logitech.Gaming.Mouse.G600">
        <mode shiftstate="1">
          <reportrate rate="500"/>
          <dpitable defaultindex="0" shiftindex="0" syncxy="1">
            <dpi x="1200" y="1200" enabled="1"/> ...
          </dpitable>
        </mode>
      </pointer>
    </pointers>
    <backlight devicemodel="..."><mode shiftstate="1" color="#ff0000"/></backlight>
    <script>function OnEvent(event, arg) ... end</script>
  </profile>
</profiles>
```

- Keybinds are `(device category, control id, shiftstate)` → macro GUID.
- `shiftstate` 1..3 = base, G-shift, third shift.
- Macro bodies can be keystrokes, mouse functions, media, text blocks, or a Lua
  script. The Lua `<script>` is host-executed, so a profile can reference behaviour
  that the device cannot store.
- Profile also carries DPI tables, report rate, backlight color per shift state.

Implication for our keybind work:

1. Import LGS profiles by reading this XML; map control IDs and known task names to
   HID++ `0x1b04` actions, and to `0x8100` onboard slots where supported.
2. Device-side remap and onboard macros are portable. Host Lua macros are not, and
   must be reported as "not imported" rather than silently dropped.
3. Shift states and per-device DPI tables are part of the keybind model, not a
   separate feature.

### 7.5 Reference art

`Resources/<MODEL>/Images/Svg/*.svg` contains vendor device art (for example
`G502.svg`). It is a useful shape reference for our own tracing, but it must never
be shipped: licence and trademark. Photos or our own traces only.

### 7.6 Next

- Check whether LGS 9.04.49 (2022) includes G512; if not, G HUB is required for
  G512 and G502 X.
- Probe `0x1300`, `0x4522`, `0x8070`, `0x8100` on the G502 X and G512 first.
- Decompile/extract G HUB's per-device add-ins for G512/G502 X and for any G933
  settings LGS does not expose (sidetone, mic gain).
