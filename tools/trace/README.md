# Photo → wireframe tracer

`trace.py` turns one photograph of a device into the stroke-only SVG the
Charlotte UI ships. It is deliberately conservative: when a photo is noisy it
emits a clean silhouette and a few confident lines instead of tracing every
shadow and speck.

The output matches the contract in `modules/*/wireframes/README.md`:
`fill="none"`, `stroke="currentColor"`, `stroke-width="1.4"`, explicit
`viewBox`, no `width`/`height`, one outer `<g>`, no text, images, logos or
gradients.

## Photo requirements

Take the photo yourself. Vendor marketing images are shape references only and
must never be shipped (see the rules below).

- One device, flat top-down view, square to the camera.
- Uniform, plain background that contrasts with the device (white or mid-grey
  paper/sheet works well).
- Diffuse light. No hard shadows, no glossy highlights or screen reflections.
- The whole device visible with a little background around it. No hands, cables,
  stands, boxes or other objects.
- Raw camera JPEG/PNG/WebP is fine; the tracer downscales anything whose long
  edge exceeds 1600 px.

## Quick start

```sh
nix develop

# via just (defaults to design/out.svg)
just trace design/photos/logitech-g502-x.jpg

# explicit output, with debug bitmaps
nix develop -c python3 tools/trace/trace.py \
    design/photos/logitech-g502-x.jpg \
    --out modules/logitech-hidpp/wireframes/g502-x.svg \
    --debug

# wide device (keyboard): a wider viewBox keeps strokes from bunching up
nix develop -c python3 tools/trace/trace.py \
    design/photos/logitech-g512.jpg \
    --out modules/logitech-hidpp/wireframes/g512.svg \
    --width 320

# headset
nix develop -c python3 tools/trace/trace.py \
    design/photos/logitech-g933.jpg \
    --out modules/logitech-hidpp/wireframes/g933.svg

# laptop (Razer)
nix develop -c python3 tools/trace/trace.py \
    design/photos/razer-blade-15-2022.jpg \
    --out modules/razer-laptop/wireframes/blade-15-2022.svg
```

Run the tests with:

```sh
nix develop -c python3 tools/trace/test_trace.py
```

## Flags

| Flag | Default | Meaning |
| --- | --- | --- |
| `--out` | `design/out.svg` | Output SVG path. |
| `--width` | `260` | `viewBox` width in px. The height follows the photo's aspect ratio. |
| `--bg` | `auto` | Backdrop colour, `auto` (median of the border) or `#rrggbb`. |
| `--tol` | `0.10` | Normalised RGB distance from the background that counts as foreground. Raise it to drop more background, lower it for light devices. |
| `--blur` | `1.0` | Gaussian blur applied before masking, to suppress sensor noise. |
| `--largest` / `--no-largest` | on | Keep only the largest connected blob. Turn off only for deliberately multi-part shots. |
| `--pad` | `0.06` | Crop padding, as a fraction of the content size. |
| `--detail` | `0.92` | Sobel-magnitude percentile kept as internal lines. Higher = fewer lines. |
| `--min-path-length` | `12` | Drop paths shorter than this many source pixels. Raise it to kill specks. |
| `--erode` | `8` | Pixels eroded from the silhouette before detail extraction, so the outline is not traced twice. |
| `--engine` | `potrace` | Silhouette tracer: `potrace` or `autotrace`. |
| `--debug` | off | Write masks, thinned edges and the raw traces to `<out>.debug/`. |
| `--json` | off | Print a JSON summary (paths, bbox, viewBox, sizes). |

## Pipeline

1. Load and downscale to a 1600 px long edge.
2. Estimate the background from the image border (or use `--bg`), build a
   colour-distance mask, blur, then open/close with `MinFilter`/`MaxFilter`.
3. Keep the largest 4-connected component (`--largest`) and crop to its bbox
   plus `--pad`.
4. **Silhouette:** write a PBM and trace it with **potrace** (`--svg --flat`,
   no fill in the final output). This gives one closed outline per blob and
   nothing else.
5. **Detail lines:** grayscale → unsharp mask → numpy Sobel → percentile
   threshold (`--detail`) inside the eroded silhouette → Zhang–Suen thinning
   to 1 px → prune loose hairs → grow and round the skeleton for autotrace's
   rasteriser (it does not join pixels that only touch at a corner) →
   **autotrace `-centerline`**. Buttons, wheels and seams become single clean
   strokes instead of hundreds of specks.
6. Merge both sets, drop paths shorter than `--min-path-length`, round every
   coordinate to 1 decimal, sort paths, and write one SVG.

### Why potrace for the silhouette

`autotrace` in outline mode treats the bitmap as two colour regions, so it also
emits the background rectangle (the tracer filters that path by its bbox), and
its contours are less stable around soft photo edges. Potrace traces only the
foreground boundary on a stable integer grid and its output is trivially
deterministic. Autotrace is still the right tool for detail lines because
potrace has no centreline mode. `--engine autotrace` remains available for
comparison, but `potrace` is the default.

## Output contract

- `viewBox="0 0 <width> <h>"`, no `width`/`height` attributes.
- One outer `<g>` with `translate(...) scale(...)`; 16 px optical padding.
- Every path is absolute `M/L/C/Z` with 1-decimal coordinates, sorted, so the
  same photo and flags produce byte-identical SVG.
- No `<text>`, `<image>`, gradients or fills other than `none`.
- 1.4 px stroke, round caps and joins, `currentColor`, so theme and accent
  work exactly like the rest of the set.

## Dropping a result into a module

1. Name the file the way that module names its art (for example
   `modules/logitech-hidpp/wireframes/g502-x.svg`). See the module's
   `wireframes/README.md`.
2. Add or update the `[[device]]` entry in
   `modules/<module>/wireframes/manifest.toml` (`match` = `vendor:product`,
   `file` = the SVG).
3. Open `design/wireframes.html` (or the app) and check the art at the real
   size. Rewrite by hand if the trace invents detail; the tracer is a starting
   point, not a substitute for judgement.
4. Keep the debug directory out of the repo (`<out>.debug/`).

## Rules

- Trace **our own photos** of the actual device.
- Vendor marketing images, press renders and product-page shots are reference
  only: never ship them, never embed them, and never trace them pixel-for-pixel
  into a module. No vendor assets are redistributed.
- No logos, wordmarks or trademark shapes in the output.

## Known failure modes

- **Hard shadows** merge into the silhouette and thicken one side. Reshoot with
  diffuse light, or raise `--tol` and lower `--pad`.
- **Reflections / glossy plastic** create phantom internal lines. Raise
  `--detail` (for example `0.96`) or `--min-path-length`.
- **Transparent or missing backgrounds** (PNG cut-outs): pass `--bg #rrggbb`
  matching the flattened backdrop, or composite the photo on white first.
- **Cables, hands, stands** become part of the largest component. Crop them out
  before tracing; do not rely on `--largest`.
- **Multiple devices** in one shot: `--largest` keeps one; shoot each device
  separately instead.
- **Very wide keyboards** at `--width 260` look dense; use `--width 320` and
  raise `--detail`.
