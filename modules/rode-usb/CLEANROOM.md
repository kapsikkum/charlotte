# Clean-room notes: RØDE NT-USB Mini (`rode-usb`)

## What the device is

USB `19f7:0015`, "RØDE NT-USB Mini", USB revision `0236`, full speed, one
48 kHz stream each way (capture: mono S24_3LE or S16_LE; playback: stereo
S24_3LE). It is a class-compliant USB Audio device, so Linux drives it with
`snd-usb-audio` and no vendor driver.

## Sources

| Source | Used for |
|---|---|
| `amixer -c <card> contents` on the real device | the control names, ranges and units below |
| `pw-dump`, `wpctl status`, `wpctl get-volume` on the real device | the PipeWire sink/source nodes, `alsa.components = USB19f7:0015` |
| `/proc/asound/card*/stream0` | sample rate and formats |
| `/sys/bus/usb/devices/*/{idVendor,idProduct,serial,bcdDevice}` | serial and revision readouts |
| the device's HID report descriptor (`/sys/class/hidraw/hidraw0/device/report_descriptor`) | shape of the vendor HID interface only |

No vendor software, vendor binary, installer, decompiled output or capture of
RØDE Central was used. RØDE Central is Windows and macOS only; its protocol is
not documented publicly and nothing was copied from anywhere.

## What the module controls (all verified on the real device)

Every setting is written, read back, and the read-back value is returned as
`actual`. Verified on 2026-12-10 by driving the module over its stdio protocol,
with every original value restored afterwards (final state equal to the
original).

| Setting | Path | Notes |
|---|---|---|
| `mic.gain` | ALSA `Mic Capture Volume`, 0..40 dB in 1 dB steps | wrote 20, 40, 5, read back exactly |
| `monitor.enabled` | ALSA `Mic Playback Switch` | on/off read back. Tested for under a second, with the gain lowered to 5 dB first so feedback was not a risk |
| `mic.mute` | `wpctl set-mute` on the PipeWire source node | the device has no hardware capture-mute control in its USB mixer, so this is a PipeWire-level mute |
| `output.volume`, `output.mute` | `wpctl` on the PipeWire sink node | wraps the device's `PCM Playback Volume` (0..60, -60..0 dB) and `PCM Playback Switch` |
| `device.serial`, `device.revision`, `device.rate` | sysfs and `/proc/asound` | read-only readouts |

Invalid values (out of range, wrong type) are refused with `rejected` before
any command runs, and read-only or unknown keys return `unsupported`.

## Not exposed, and why

- **The hardware headphone dial and mix (mic vs. playback balance) knob.**
  They are on the device. Nothing readable on this system reports their
  position, so they are not shown (rule 2: no dead controls).
- **The vendor HID interface** (`/dev/hidraw0`, interface 3, usage page
  `0xFF00`, report ids 2 to 9 as input/output pairs). Its descriptor is
  vendor defined and there is no public specification. Nothing was written to
  it. It could not even be listened to read-only: the installed udev rule only
  covers Logitech (`046d`) and Razer (`1532`), so the node is root-only, and
  this work did not touch `/etc`. Anything the HID interface carries (for
  example a dial or mute button event stream, or RØDE Central's settings) is
  therefore **unknown**, not unsupported.
- **No capture-mute, EQ, DSP, gate or compressor.** The NT-USB Mini has no DSP.
  Those controls belong to the larger RØDE products.
- **Sample-rate switching.** The device offers 48 kHz only.

## Safety

- Every external command is an argv list (`amixer`, `wpctl`, `pw-dump`). No
  shell, no files written, no process spawned that outlives the module.
- The ALSA card number is the only PipeWire-supplied value passed to a command.
  It must be a plain non-negative integer or the device is treated as absent.
- Setting values are checked as a bool or bounded number before use.
- The serial number is used as the unit id only if it matches
  `[A-Za-z0-9_.-]{1,64}`.
- The module only touches the nodes and mixer of the card whose
  `alsa.components` is `USB19f7:0015`. Other audio devices, and the system
  default sink or source, are never changed.

## Class

`DEVICE_CLASS` is `microphone`. The app's `DeviceInfo.class` supports laptop,
keyboard, mouse, headset and microphone (`docs/MODULE-PROTOCOL.md` §5.2, added
compatibly in §8). A host that predates the class ignores the value and guesses
an icon from the model name, which for this device would be a keyboard. The
icon is purely a display hint; it changes no device behaviour.
