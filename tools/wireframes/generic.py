#!/usr/bin/env python3
"""Hand-drawn generic wireframes: the fallback art for each device class.

Writes only the four generic slots, nothing device-specific:

    modules/razer-laptop/wireframes/generic/laptop.svg
    modules/logitech-hidpp/wireframes/generic/keyboard.svg
    modules/logitech-hidpp/wireframes/generic/mouse.svg
    modules/logitech-hidpp/wireframes/generic/headset.svg

They are deliberately simple and clean. Specific devices use traced art
(see build.sh); these are what an unknown laptop, keyboard, mouse or headset
falls back to. Output follows the wireframe contract: stroke currentColor,
1.4 px, round joins, explicit viewBox, no text.

Standard library only. Run from anywhere: the repo root is found from this file.
"""

from __future__ import annotations

import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parents[2]
HEAD = (
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" fill="none" '
    'stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">\n'
)


def f(v):
    s = f"{v:.1f}"
    return s[:-2] if s.endswith(".0") else s


def rect(x, y, w, h, r=0):
    rr = f' rx="{f(r)}"' if r else ""
    return f'<rect x="{f(x)}" y="{f(y)}" width="{f(w)}" height="{f(h)}"{rr}/>'


def path(d):
    return f'<path d="{d}"/>'


def mirror_x(d, cx):
    """Mirror an absolute-coordinate path (M/L/C/Q with numbers only) around x=cx."""
    toks = re.findall(r"[MLCQZ]|-?\d+(?:\.\d+)?", d)
    out, i, idx = [], 0, 0
    for t in toks:
        if t in "MLCQZ":
            out.append(t)
            idx = 0
        else:
            v = float(t)
            if idx % 2 == 0:
                v = 2 * cx - v
            out.append(f(v))
            idx += 1
    return " ".join(out)


# ---------------------------------------------------------------- Blade 15
def laptop():
    w, h = 320, 188
    el = [
        rect(64, 16, 192, 116, 7),                   # lid
        rect(70, 22, 180, 104, 2),                   # screen
        '<circle cx="160" cy="19" r="1"/>',           # camera
        path("M62 132 L22 160 Q18 163 20 166 Q22 170 28 170 L292 170 Q298 170 300 166 Q302 163 298 160 L258 132"),
        path("M22 160 L298 160"),                     # deck edge
        path("M132 166 L188 166"),                    # front notch
    ]
    # keyboard bed: trapezoid with row dividers, then trackpad
    y0, y1 = 137.0, 150.0
    lx = lambda y: 84 - (y - y0) * 16 / (y1 - y0)
    rx = lambda y: 236 + (y - y0) * 16 / (y1 - y0)
    el.append(path(f"M{f(lx(y0))} {f(y0)} L{f(rx(y0))} {f(y0)} L{f(rx(y1))} {f(y1)} L{f(lx(y1))} {f(y1)} Z"))
    for y in (y0 + (y1 - y0) / 3, y0 + 2 * (y1 - y0) / 3):
        el.append(path(f"M{f(lx(y))} {f(y)} L{f(rx(y))} {f(y)}"))
    el.append(rect(134, 152.5, 52, 5.5, 2))        # trackpad
    return w, h, el


# ---------------------------------------------------------------- G512
def keyboard():
    w, h = 400, 150
    x0, y0, W, H = 16, 16, 368, 118
    pad = 9
    u = (W - 2 * pad) / 23.0
    kh = (H - 2 * pad) / 6.4
    ox, oy = x0 + pad, y0 + pad
    el = [rect(x0, y0, W, H, 8)]

    def key(ux, uy, uw=1.0, uh=1.0):
        el.append(rect(ox + ux * u + 1, oy + uy * kh + 1, uw * u - 2, uh * kh - 2, 1.8))

    def row(ux, uy, widths):
        for wd in widths:
            if wd > 0:
                key(ux, uy, wd)
            ux += abs(wd)

    # function row: esc, F1-4, F5-8, F9-12
    key(0, 0)
    row(2, 0, [1] * 4)
    row(6.5, 0, [1] * 4)
    row(11, 0, [1] * 4)
    main = [
        [1] * 13 + [2],
        [1.5] + [1] * 12 + [1.5],
        [1.8] + [1] * 11 + [2.2],
        [2.3] + [1] * 10 + [2.7],
        [1.4, 1.4, 1.4, 6.2, 1.4, 1.4, 1.4],
    ]
    for i, r in enumerate(main):
        row(0, 1.4 + i, r)
    # nav cluster
    row(15.5, 0, [1, 1, 1])
    row(15.5, 1.4, [1, 1, 1])
    row(15.5, 2.4, [1, 1, 1])
    row(16.5, 4.4, [1])
    row(15.5, 5.4, [1, 1, 1])
    # numpad
    row(19, 1.4, [1] * 4)
    row(19, 2.4, [1] * 4)
    row(19, 3.4, [1] * 4)
    row(19, 4.4, [1] * 4)
    row(19, 5.4, [2, 1, 1])
    return w, h, el


# ---------------------------------------------------------------- G502 X
def mouse():
    w, h = 140, 208
    body = ("M52 24 C62 18 96 16 104 26 C112 36 116 50 116 66 L116 120 C116 152 104 180 82 190 "
            "C66 195 50 192 42 184 C34 176 30 164 28 152 C22 142 14 130 14 112 C14 98 18 86 26 78 "
            "C30 74 32 70 33 64 C34 52 36 40 40 32 C42 28 46 26 52 24 Z")
    el = [
        path(body),
        rect(56, 26, 28, 74, 6),                      # centre channel
        rect(63, 34, 14, 26, 5),                      # wheel
        path("M66 42 L74 42 M66 47 L74 47 M66 52 L74 52"),   # wheel ridges
        rect(65, 66, 10, 9, 2.5),                     # dpi
        rect(65, 80, 10, 9, 2.5),                     # g9
        path("M34 84 C42 82 50 80 56 78"),             # split, left
        path("M84 76 C95 74 106 72 116 70"),           # split, right
        rect(41, 40, 8, 14, 3),                       # thumb buttons
        rect(40, 58, 8, 14, 3),
        path("M23 98 C21 114 26 130 38 142"),          # thumb grip
        path("M42 154 C62 164 94 162 114 146"),        # palm seam
    ]
    return w, h, el


# ---------------------------------------------------------------- G933
def headset():
    w, h = 224, 208
    el = [
        path("M54 88 C50 46 76 22 112 22 C148 22 174 46 170 88"),       # band outer
        path("M70 88 C68 62 86 40 112 40 C138 40 156 62 154 88"),       # band inner
    ]
    cup_l = "M34 104 L44 88 L72 88 L72 156 L48 168 L34 156 Z"
    pad_l = "M72 98 C82 102 82 144 72 150"
    mic_l = "M44 166 C44 176 52 183 62 184"
    cup_r = mirror_x(cup_l, 112)
    pad_r = mirror_x(pad_l, 112)
    panel_l = "M41 107 L48 96 L64 96 L64 150 L50 158 L41 151 Z"
    el += [path(panel_l), path(mirror_x(panel_l, 112))]
    el += [path(cup_l), path(cup_r), path(pad_l), path(pad_r), path(mic_l),
           rect(60, 181, 14, 7, 3.5)]
    return w, h, el


GENERIC = {
    "modules/razer-laptop/wireframes/generic/laptop.svg": laptop,
    "modules/logitech-hidpp/wireframes/generic/keyboard.svg": keyboard,
    "modules/logitech-hidpp/wireframes/generic/mouse.svg": mouse,
    "modules/logitech-hidpp/wireframes/generic/headset.svg": headset,
}


def render(drawer) -> str:
    w, h, el = drawer()
    return HEAD.format(w=w, h=h) + "".join(f"  {e}\n" for e in el) + "</svg>\n"


def main() -> None:
    for rel, drawer in GENERIC.items():
        out = ROOT / rel
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(render(drawer))
        print(f"wrote {rel}")


if __name__ == "__main__":
    main()
