# Clean-room notes: audio-pipewire (Razer Kraken V4 X)

This module drives the headset's audio side through standard Linux audio tools.
It speaks no proprietary protocol and uses no vendor code, binaries or captures.

## Sources

| Source | Used for |
|---|---|
| `wpctl`, `pw-dump`, `pw-cli`, `pipewire` (PipeWire 1.6.12) manual pages and `--help` | volume, mute, default sink, node discovery, setting node params |
| PipeWire filter-chain module documentation and the stock `/usr/share/pipewire/filter-chain.conf` and `filter-chain/sink-eq6.conf` | the client-mode config header and the `bq_*` builtin biquad graph layout |
| ALSA `amixer` and the kernel `snd-usb-audio` control names | mic capture volume/switch and sidetone controls |
| Observation of this headset on the development machine | control names and ranges, the sink's `alsa.components` match string |

No source code was copied. The EQ band layout and presets are original choices.

## What is controlled, and how it is read back

| Setting | Write | Read back |
|---|---|---|
| `output.volume`, `output.mute` | `wpctl set-volume`, `set-mute` on the Kraken sink node | `wpctl get-volume` |
| `mic.volume`, `mic.mute` | `amixer cset name='Mic Capture Volume' / 'Mic Capture Switch'` | `amixer cget` |
| `mic.boost`, only when a capture node exists | `wpctl set-volume -l 5.00` on the capture node | `wpctl get-volume` |
| `sidetone.enabled`, `sidetone.volume` | `amixer cset name='Sidetone Playback Switch' / 'Sidetone Playback Volume'` | `amixer cget` |
| `eq.enabled` | start/stop a detached `pipewire -c charlotte-audio-eq.conf` | `charlotte_eq` node present in `pw-dump` |
| `eq.preset`, `eq.band.N` | `pw-cli set-param <node> Props { params = [ "eqN:Gain" x ] }` | `eqN:Gain` in the node's `Props.params` in `pw-dump` |
| `eq.route` | `wpctl set-default` | `wpctl inspect @DEFAULT_AUDIO_SINK@` |

Why ALSA for the microphone: the headset's card profile is `output:analog-stereo`,
so WirePlumber creates no capture node and `wpctl` has nothing to adjust. The USB
mixer controls are the real hardware gain. The software boost needs a capture node,
so it is hidden unless the card profile has an input.

Mic volume is a percentage of the control's range (raw 0..7680, -30..0 dB).
Sidetone is the raw step 0..42 (-64..-22 dB).

## Hardware verification (Razer Kraken V4 X, 1532:056d, PipeWire 1.6.12)

Verified on the real headset:

- Output volume and mute: write, read back, and restore. Raw ALSA speaker value
  returned to its original after the test.
- Mic volume, mic mute, sidetone volume and switch: write and read back through
  the ALSA mixer, restored afterwards.
- Out-of-range, wrong-type and unknown-key requests return typed errors and change nothing.
- EQ: starts, reports `charlotte_eq` in `pw-dump`, bands and presets apply live and
  match an independent `pw-dump` read. It keeps running after the module exits and a
  fresh module instance adopts it.
- Routing: with a silent stream playing, `eq.route` on moves the stream to
  `charlotte_eq` (which feeds the Kraken sink), and off moves it back to the Kraken sink.
  Disabling the EQ while routed restores the default sink and stops the process.

Not verified:

- The software boost, with or without a capture node. It is covered by tests only.
- That the microphone gain audibly or measurably changes the captured level. Only the
  mixer control state was checked, not a recording.
- That sidetone is audible at a given step.
- The EQ's frequency response. The filter graph, links and parameter values were checked,
  but no sweep or recording was made.

## Behaviour to know about

- The EQ runs as its own process and **keeps running after Charlotte closes**, so a
  routed EQ does not drop out. It does not survive logout or reboot. State lives in
  `$XDG_RUNTIME_DIR/charlotte-audio/` (config, pid, log).
- `wpctl set-default` is remembered by WirePlumber as the configured default sink.
  The module restores the previous default (or the Kraken) when routing is turned off.
- Nothing else is touched: other sinks, sources and card profiles are never changed.

## Undoing EQ changes

In Charlotte: turn **Play system audio through the equaliser** off, then **Equaliser** off.

By hand:

```sh
wpctl set-default $(wpctl status | grep -m1 'Razer Kraken V4 X Analog Stereo' | grep -o '[0-9]\+' | head -1)
pkill -f charlotte-audio-eq.conf
rm -rf "$XDG_RUNTIME_DIR/charlotte-audio"
```

Logging out or rebooting also removes the EQ.

## Tests

`python3 -m unittest discover -s modules/audio-pipewire/tests` runs against a
scripted fake of `wpctl`, `amixer`, `pw-dump`, `pw-cli` and the child process. They
need no hardware or PipeWire.
