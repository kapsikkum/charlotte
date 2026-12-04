#!/usr/bin/env python3
"""Regenerate the inline SVG copies in design/wireframes.html.

Device art goes in the first block, generic fallbacks in the second. Standard
library only.
"""

from __future__ import annotations

import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parents[2]
SHEET = ROOT / "design/wireframes.html"

ITEMS = [
    ("modules/razer-laptop/wireframes/blade-15-2022.svg", "Blade 15 (2022)", "razer-laptop · traced + redrawn"),
    ("modules/logitech-hidpp/wireframes/g512.svg", "G512 RGB", "logitech-hidpp · traced + redrawn"),
    ("modules/logitech-hidpp/wireframes/g502-x.svg", "G502 X", "logitech-hidpp · traced + redrawn"),
    ("modules/logitech-hidpp/wireframes/g933.svg", "G933", "logitech-hidpp · traced + redrawn"),
    ("modules/razer-laptop/wireframes/generic/laptop.svg", "generic laptop", "fallback · hand-drawn"),
    ("modules/logitech-hidpp/wireframes/generic/keyboard.svg", "generic keyboard", "fallback · hand-drawn"),
    ("modules/logitech-hidpp/wireframes/generic/mouse.svg", "generic mouse", "fallback · hand-drawn"),
    ("modules/logitech-hidpp/wireframes/generic/headset.svg", "generic headset", "fallback · hand-drawn"),
]


def main() -> None:
    cells = []
    for rel, name, source in ITEMS:
        body = (ROOT / rel).read_text().rstrip("\n")
        view = re.search(r'viewBox="0 0 ([\d.]+) ([\d.]+)"', body)
        size = f"{float(view.group(1)):g}×{float(view.group(2)):g}"
        cells.append(
            f'    <div class="cell"><div class="art" data-src="{rel}">{body}</div>\n'
            f'      <div class="name">{name}</div><div class="meta">{source} · {size}</div></div>\n'
        )
    html = SHEET.read_text()
    start = html.index('  <div class="grid">\n') + len('  <div class="grid">\n')
    end = html.index("  </div>\n</div>", start)
    html = html[:start] + "".join(cells) + html[end:]
    html = re.sub(
        r'<div class="sub">.*?</div>',
        '<div class="sub">Stroke-only, <code>currentColor</code>, 1.4 px. Hover = accent. '
        "No logos, no text. Device outlines are traced from photos, interiors redrawn over the photo; generic fallbacks (second row) are hand-drawn.</div>",
        html,
        count=1,
    )
    SHEET.write_text(html)
    print(f"wrote {SHEET.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
