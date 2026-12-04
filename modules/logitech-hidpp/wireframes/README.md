# Logitech HID++ wireframes

Stroke-only device art, one SVG per supported device, shipped inside the module
next to its descriptor. The core sizes, themes and lays out the files; the module
only ships the files and the manifest.

## Naming

`<vendor>-<model-slug>.svg` for device art, lowercase, hyphen-separated, no
spaces or vendor branding: `g502-x.svg`, `g512.svg`, `g933.svg`. Category
fallbacks live in `generic/<category>.svg` (`keyboard`, `mouse`, `headset`).

The same convention applies to the Razer module (`blade-15-2022.svg`,
`generic/laptop.svg`).

## Manifest

`manifest.toml` maps a device match to a file, plus one fallback per category:

```toml
[[device]]
match = "046d:c099"
file = "g502-x.svg"

[generic]
mouse = "generic/mouse.svg"
```

`match` is the vendor/product id: bare `0x028a` when the match is scoped to the
module's own vendor, `vendor:product` (`046d:c099`) otherwise.

## Hard requirements

Every file must:

- set `fill="none"`, `stroke="currentColor"`, `stroke-width="1.4"`,
  `stroke-linecap="round"`, `stroke-linejoin="round"`; no per-element stroke
  overrides, so optical weight stays identical across the set;
- carry an explicit `viewBox` and no `width`/`height` attributes — the core
  decides the rendered size and preserves aspect ratio;
- keep about 16 px of optical padding inside the viewBox, so strokes never touch
  the edge at any size;
- contain only `path`, `rect`, `circle`, `ellipse`, `line`, `polyline` and `g`;
  no `<text>`, no `<image>`, no gradients, no fills other than `none`;
- carry no logos, vendor wordmarks, product names or trademark shapes;
- use the same detail level and optical weight as the rest of the set. Prefer
  fewer, clearer strokes over dense micro-detail that muddies at 130 px.

## Choosing the fallback

If the manifest has no `[[device]]` entry for the connected device, the core
looks up `[generic]` by the device's category (as reported by the module
descriptor). If the category is missing too, the core draws no art and shows the
name only. A specific entry always beats the generic one.

## Art source

Art must be traced from our own product photographs of the actual device.
Vendor marketing images, press renders or product-page shots may be used as a
shape reference only and must never be shipped, embedded or traced pixel-for-
pixel into the module. No vendor assets are redistributed.
