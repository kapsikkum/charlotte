# Wireframe traces

The per-device SVGs under `modules/*/wireframes/` are traced from real
product photographs with `tools/trace/trace.py`. They are shape references, not
vendor artwork: no vendor image, logo, wordmark or text is included in what we
ship.

The photographs themselves are **never committed** to this repository. They
live outside the tree in `/mnt/nvme-1tb/code/vendor/photos/`. Only the traced
SVG paths are redistributed.

## Sources

All photos were fetched on 2026-12-05. Each is a vendor product/press asset,
used only as a shape reference while tracing; the original file is not
redistributed and the trace is not vendor art.

| Device | Photo | Source | Terms |
| --- | --- | --- | --- |
| Razer Blade 15 (2022), `RZ09-0421N` | `razer-blade-15-2022.png` (600 × 600, front shot) | `https://dl.razerzone.com/src/5900/3900-1-EN-v1.png`, from the [Razer Blade 15" (2022) support page](https://mysupport.razer.com/app/answers/detail/a_id/5900) | © Razer Inc. Support/press asset, reference use only, not redistributed. |
| Logitech G502 X, `046d:c099` | `logitech-g502-x.png` (2500 × 2160, 3/4 top view) | `https://resource.logitech.com/content/dam/gaming/en/products/g502x-lightspeed/gallery/g502-x-lightspeed-mouse-top-angle-black-gallery-1.png` | © Logitech. Product render, reference use only, not redistributed. |
| Logitech G512 RGB, `046d:c33c` | `logitech-g512.png` (2816 × 1386, 3/4 view) | `https://resource.logitech.com/content/dam/gaming/en/non-braid/flying-v-mx-g512/g512-keyboard-hero-2x-nb.png` | © Logitech. Product render, reference use only, not redistributed. |
| Logitech G933, `046d:0a5b` | `logitech-g933.png` (1384 × 1038, 3/4 view) | `https://resource.logitech.com/content/dam/gaming/en/products/g933/g933-gallery-1.png` | © Logitech. Product render, reference use only, not redistributed. |

The Blade 15 source is an official support illustration at 600 px, below the
1200 px target. Every Razer press render that was tried instead either sat on a
dark studio backdrop or carried a full-screen wallpaper whose Sobel edges could
not be separated from the device. The 600 px front shot is the exact 2022 model
and traces cleanly, so it was preferred over a wrong angle or a noisier trace.

Rejected candidates, for the record:

- Razer Blade 15 (2020) press render (`Blade-15-neu-1.png`): clean silhouette
  but the screen wallpaper produced hundreds of internal paths.
- Razer Blade 15 (2019) studio photo: black device on a black backdrop; the
  mask fragmented.
- Logitech G502 X `top-profile-angle` gallery shot: a side profile, not a top
  view, and the mask picked up the long shelf line.

## Rule: device art is traced, generic art is hand-drawn

| Slot | Files | Source |
| --- | --- | --- |
| Device-specific | `modules/razer-laptop/wireframes/blade-15-2022.svg`, `modules/logitech-hidpp/wireframes/{g502-x,g512,g933}.svg` | Silhouette traced from our own product photos; interior lines (keys, seams, wheel, cups, pads, screen) redrawn cleanly over the photo in `overlays.py`. |
| Generic fallback | `modules/*/wireframes/generic/{laptop,keyboard,mouse,headset}.svg` | Hand-drawn, deliberately simple and clean. Written by `tools/wireframes/generic.py`. |

A specific entry in `manifest.toml` always beats the generic one. Do not put a
trace in a generic slot and do not replace a device trace with a drawing.

## Workflow

Everything is rebuilt by one command from the repository root:

```sh
just wireframes                 # or: tools/wireframes/build.sh
tools/wireframes/build.sh --photos /path/to/photos   # photos elsewhere
tools/wireframes/build.sh --only g502-x              # one device
```

`tools/wireframes/devices.toml` lists the devices (`id`, `photo`, `out`,
`width`, `tol`, `blur`, `detail`, `min_path_length`, `erode`, plus `app` for
the app copies). For each entry `build.sh`:

1. flattens the photo onto white (`magick <photo> -background white -flatten`);
2. runs `tools/trace/trace.py` with the flags from `devices.toml`;
3. runs `tools/wireframes/filter.py`, which bakes the tracer's `scale()` group
   into the coordinates (so the 1.4 px stroke is a real 1.4 px), simplifies
   the silhouette with Ramer-Douglas-Peucker, cleans or drops the traced
   interior, appends the hand-drawn interior from
   `tools/wireframes/overlays.py`, and writes smooth Bezier strokes (thresholds
   in `tools/wireframes/README.md`);
4. writes the SVG into the module's `wireframes/` directory and refreshes the
   muted and accent copies in `crates/app/ui/wireframes/`.

Afterwards it rewrites the generic fallbacks and regenerates the inline copies
in `design/wireframes.html`. If numpy, Pillow, ImageMagick, potrace or
autotrace are missing, the script re-runs itself inside a `nix shell`. See
`tools/wireframes/README.md` for adding a device.

Photos are never committed: they live in `/mnt/nvme-1tb/code/vendor/photos/`
(override with `--photos`).

## Trace settings

Tuned values, all in `devices.toml`:

| Device | width | tol | blur | detail | min_path_length | erode |
| --- | --- | --- | --- | --- | --- | --- |
| Razer Blade 15 (2022) | 300 | 0.2 | 3 | 0.95 | 20 | 5 |
| Logitech G502 X | 140 | 0.25 | 4 | 0.95 | 20 | 6 |
| Logitech G512 RGB | 340 | 0.25 | 4 | 0.95 | 20 | 6 |
| Logitech G933 | 220 | 0.25 | 4 | 0.95 | 20 | 6 |

Higher `blur` (6 or more) or `detail` (0.97 or more) removes the key and button
detail along with the legends, so the earlier near-silhouette settings
(`detail` 0.999, `blur` 10) were dropped.

Even at these settings the traced interior is dirty: key legends, the Blade
wallpaper, mesh and surface texture come out as squiggles and blobs that no
threshold separates from the seams. All four devices therefore use
`filter = { interior = "none", overlay = "<id>" }`: the traced silhouette (and
the G933 headband opening, a large closed loop) is kept and simplified, and the
interior is drawn in `tools/wireframes/overlays.py` from coordinates read off
the photo under the trace. The G512 key grid is the full 104-key layout mapped
through a homography fitted to 19 key positions on the photo and clipped to the
case.

## Result summary

Path counts are what `trace.py` emitted, then what `filter.py` wrote
(silhouette + overlay). No device path is shorter than 2 units.

| Device | viewBox | Traced | Written | Overlay | Interior drawn |
| --- | --- | --- | --- | --- | --- |
| Razer Blade 15 (2022) | `0 0 300 190.6` | 49 | 8 | 7 | display, webcam, hinge, key deck, base edge, trackpad lip |
| Logitech G502 X | `0 0 140 200.8` | 189 | 13 | 12 | button seams, centre strip, wheel, DPI/G9, G7/G8, thumb and palm seams |
| Logitech G512 RGB | `0 0 340 183.7` | 451 | 113 | 112 | every visible key top, left case wall |
| Logitech G933 | `0 0 220 261.6` | 238 | 22 | 20 | headband seams, yoke, cup shell and plate, grille, rim, lighting strip, buttons, far pad |

The G933 photo shows the boom retracted, so no boom is drawn.

## Rules

1. Photos are never committed. They are sourced into
   `/mnt/nvme-1tb/code/vendor/photos/`, traced, and left out of git.
2. Only SVGs ship. An SVG must contain no `<image>`, no embedded bitmap, no
   vendor logo and no text.
3. Traces are shape references, not vendor art. Do not treat them as licensed
   reproductions of the product photography.
4. Device files are traced; generic fallbacks (`wireframes/generic/*.svg`) are
   hand-drawn and are not replaced by traces.
5. Filenames must match the `manifest.toml` entries in each module.
6. Output is stroked `currentColor`, 1.4 px, round joins, explicit `viewBox`,
   no `width`/`height`.

## Known weaknesses

- The Blade 15 source is a front shot with a wallpaper on the screen, so
  the screen area carries blob-like strokes from the wallpaper.
- The G502 X and G933 renders are 3/4 views, so the devices sit at an angle in
  their viewBoxes.
- The G512 render is a perspective shot; keys read as rows but some carry
  legend squiggles.
- The remaining internal lines are the strongest edges only. They are
  deliberate suggestions, not a mechanical drawing.
