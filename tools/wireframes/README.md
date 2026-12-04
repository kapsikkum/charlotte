# Wireframe build

One command rebuilds every wireframe in the repository:

```sh
just wireframes                                   # or tools/wireframes/build.sh
tools/wireframes/build.sh --photos /path/to/photos
tools/wireframes/build.sh --only g512
```

## Files

| File | Role |
| --- | --- |
| `devices.toml` | One `[[device]]` per traced device: `id`, `photo`, `out`, `width`, `tol`, `blur`, `detail`, `min_path_length`, `erode`, plus `app` (name of the muted/accent copies) and an optional `filter` table of `filter.py` flags. |
| `build.sh` | Flatten, trace, filter, write; then app copies, generic fallbacks and the contact sheet. |
| `filter.py` | Deterministic cleaner for traced SVGs. `filter.py --help` lists the flags. |
| `overlays.py` | Hand-drawn clean interior lines per device (key grid, seams, screen), in viewBox units. |
| `generic.py` | Hand-drawn generic fallbacks (`generic/laptop.svg`, `keyboard.svg`, `mouse.svg`, `headset.svg`). |
| `sheet.py` | Regenerates the inline copies in `design/wireframes.html`. |

## Photos

Photos live outside the repository, by default in
`/mnt/nvme-1tb/code/vendor/photos/` (`photos_dir` in `devices.toml`). Override
with `--photos DIR`. **Photos are never committed**: only the SVG paths ship.
`photo` is relative to the photos directory unless it is an absolute path.
Take photos yourself, or use vendor images as shape references only; see
`tools/trace/README.md` and `docs/WIREFRAMES.md`.

## Pipeline per device

1. `magick <photo> -background white -flatten` into a temp JPEG.
2. `tools/trace/trace.py` with the flags from `devices.toml`.
3. `filter.py` bakes the tracer's `translate/scale` group into the
   coordinates (so the stroke is a real 1.4 px), then cleans in viewBox units.
   The longest path is the silhouette. Defaults:

   | Step | Flag | Default | Effect |
   | --- | --- | --- | --- |
   | silhouette RDP | `--rdp-outline` | 0.4 | Ramer-Douglas-Peucker tolerance for the outline |
   | interior mode | `--interior` | `trace` | `none` drops all traced detail |
   | holes | `--keep-area` | 400 | with `none`, keep closed traced loops this large (headband opening) |
   | detail RDP | `--rdp` | 0.8 | RDP tolerance for detail paths |
   | short | `--min-len` | 14 | drop detail shorter than this |
   | blob | `--min-span`, `--min-area` | 6, 40 | drop detail with a bbox long side under 6, or closed loops under 40 sq units |
   | squiggle | `--max-turn` | 9 | drop detail turning more than 9 degrees per unit (legends, wallpaper, speckle) |
   | edge | `--edge` | 2.0 | drop detail within 2 units of the silhouette |
   | duplicate | `--dup` | 1.5 | drop detail within 1.5 units of a longer kept path |
   | overlay | `--overlay` | none | append the hand-drawn lines for that id from `overlays.py` |
   | snap | `--snap` | 4 | merge segments whose direction differs by under 4 degrees |
   | corners | `--corner` | 50 | corners sharper than 50 degrees stay sharp; the rest become Catmull-Rom cubics |

   Paths shorter than 2 units are never written; coordinates are rounded to
   0.1.
4. Writes `out`, then writes `crates/app/ui/wireframes/<app>-muted.svg` and
   `<app>-accent.svg`.

The output is deterministic: same photo and flags, same bytes.

## Adding a device

1. Put the photo in the photos directory.
2. Add a `[[device]]` to `devices.toml`. Start from a similar device and tune
   `blur` (3 to 6), `detail` (0.9 to 0.97), `min_path_length` (12 to 30) and
   `erode` (4 to 8). Use `--only <id>` to iterate.
3. Look at the result. If the filtered trace still shows legends, wallpaper or
   texture, set `filter = { interior = "none", overlay = "<id>" }` and draw the
   interior in `overlays.py`: lay the photo under a 10-unit grid with the
   trace's crop and scale (`trace.py --json` prints `crop` and `scale`; the
   padding is 16 units) and read coordinates off it. Keyboards can fit a
   homography from key centres to photo positions and draw the whole layout,
   as `g512` does.
4. Add the match to the module's `wireframes/manifest.toml`.
5. Add the app copies to `crates/app/ui/main.slint` if the stage should show it
   (the Slint file is edited separately).
6. Run `just wireframes` and check `design/wireframes.html`.

## Output contract

The SVG is stroked `currentColor`, `stroke-width="1.4"`, round caps and joins,
an explicit `viewBox`, no `width`/`height`, no text, images or gradients, and
no logos. Generic fallbacks follow the same contract.

## Requirements

python3 with numpy and Pillow, ImageMagick, potrace and autotrace. If they are
missing and nix is available, `build.sh` re-runs itself inside a `nix shell`.
