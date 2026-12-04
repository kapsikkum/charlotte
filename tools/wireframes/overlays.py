"""Hand-drawn clean lines that replace traced interior detail.

Each device entry returns polylines in the traced SVG's viewBox units. The
coordinates were read off the photo laid under the trace (same crop and scale
as trace.py), so they line up with the traced silhouette. filter.py smooths
and writes them; nothing here depends on the photo at build time.

Standard library only; output is deterministic.
"""

from __future__ import annotations

import math
from typing import Callable

Point = tuple[float, float]
Poly = list[Point]


# ---------------------------------------------------------------- primitives


def line(*pts: Point) -> Poly:
    return [(float(x), float(y)) for x, y in pts]


def closed(*pts: Point) -> Poly:
    p = line(*pts)
    return p + [p[0]]


def rrect(x0: float, y0: float, x1: float, y1: float, r: float, steps: int = 4) -> Poly:
    """Axis-aligned rounded rectangle, closed."""
    r = min(r, (x1 - x0) / 2, (y1 - y0) / 2)
    corners = [(x1 - r, y0 + r, -90), (x1 - r, y1 - r, 0), (x0 + r, y1 - r, 90), (x0 + r, y0 + r, 180)]
    pts: Poly = []
    for cx, cy, a0 in corners:
        for s in range(steps + 1):
            a = math.radians(a0 + 90 * s / steps)
            pts.append((cx + r * math.cos(a), cy + r * math.sin(a)))
    return pts + [pts[0]]


def ellipse(cx: float, cy: float, rx: float, ry: float, rot: float = 0.0, steps: int = 24) -> Poly:
    c, s = math.cos(math.radians(rot)), math.sin(math.radians(rot))
    pts = []
    for k in range(steps):
        a = 2 * math.pi * k / steps
        x, y = rx * math.cos(a), ry * math.sin(a)
        pts.append((cx + x * c - y * s, cy + x * s + y * c))
    return pts + [pts[0]]


def inside(p: Point, poly: Poly) -> bool:
    x, y = p
    hit = False
    for (x1, y1), (x2, y2) in zip(poly, poly[1:] + poly[:1]):
        if (y1 > y) != (y2 > y) and x < x1 + (y - y1) * (x2 - x1) / (y2 - y1):
            hit = not hit
    return hit


def clip(polys: list[Poly], outline: Poly, step: float = 0.5) -> list[Poly]:
    """Keep only the parts of each polyline that lie inside the silhouette."""
    if len(outline) < 3:
        return polys
    out: list[Poly] = []
    for poly in polys:
        run: Poly = []
        for a, b in zip(poly, poly[1:]):
            n = max(1, int(math.dist(a, b) / step))
            for k in range(n + (1 if b is poly[-1] else 0)):
                p = (a[0] + (b[0] - a[0]) * k / n, a[1] + (b[1] - a[1]) * k / n)
                if inside(p, outline):
                    run.append(p)
                elif run:
                    out.append(run)
                    run = []
        if run:
            out.append(run)
    return [simplify(r) for r in out if len(r) > 1]


def simplify(poly: Poly) -> Poly:
    """Drop the dense points clip() introduced on straight segments."""
    if len(poly) < 3:
        return poly
    out = [poly[0]]
    for i in range(1, len(poly) - 1):
        a, b, c = out[-1], poly[i], poly[i + 1]
        cross = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        if abs(cross) > 1e-3:
            out.append(b)
    out.append(poly[-1])
    return out


def homography(src: list[Point], dst: list[Point]) -> Callable[[float, float], Point]:
    """Least-squares plane-to-image homography (8 parameters, h33 = 1)."""
    rows, rhs = [], []
    for (u, v), (x, y) in zip(src, dst):
        rows.append([u, v, 1, 0, 0, 0, -u * x, -v * x])
        rhs.append(x)
        rows.append([0, 0, 0, u, v, 1, -u * y, -v * y])
        rhs.append(y)
    n = 8
    ata = [[sum(r[i] * r[j] for r in rows) for j in range(n)] for i in range(n)]
    atb = [sum(r[i] * b for r, b in zip(rows, rhs)) for i in range(n)]
    for col in range(n):
        piv = max(range(col, n), key=lambda r: abs(ata[r][col]))
        ata[col], ata[piv] = ata[piv], ata[col]
        atb[col], atb[piv] = atb[piv], atb[col]
        for r in range(n):
            if r != col:
                f = ata[r][col] / ata[col][col]
                ata[r] = [a - f * b for a, b in zip(ata[r], ata[col])]
                atb[r] -= f * atb[col]
    h = [atb[i] / ata[i][i] for i in range(n)]

    def apply(u: float, v: float) -> Point:
        w = h[6] * u + h[7] * v + 1
        return ((h[0] * u + h[1] * v + h[2]) / w, (h[3] * u + h[4] * v + h[5]) / w)

    return apply


# ------------------------------------------------------------------- devices


def blade_15_2022(outline: Poly) -> list[Poly]:
    """Front view: lid and bezel, webcam, hinge, keyboard deck, palm-rest lip."""
    return [
        rrect(70.0, 34.5, 227.5, 128.0, 1.2),  # display (replaces wallpaper edges)
        ellipse(150.0, 32.6, 0.9, 0.9, steps=10),  # webcam
        line((67.5, 136.5), (229.5, 136.5)),  # hinge
        closed((76.0, 138.6), (221.5, 138.6), (226.0, 145.4), (71.5, 145.4)),  # key deck
        line((74.3, 141.9), (223.6, 141.9)),  # key rows
        line((34.0, 151.8), (266.0, 151.8)),  # base front edge
        line((104.5, 151.8), (107.0, 154.0), (193.0, 154.0), (195.5, 151.8)),  # trackpad lip
    ]


# G512 layout in key units: (u, v, w, h), v = row top, F-row at 0.
def _g512_keys() -> list[tuple[float, float, float, float]]:
    keys: list[tuple[float, float, float, float]] = [(0, 0, 1, 1)]
    keys += [(u, 0, 1, 1) for u in (2, 3, 4, 5, 6.5, 7.5, 8.5, 9.5, 11, 12, 13, 14)]
    keys += [(u, 0, 1, 1) for u in (15.25, 16.25, 17.25)]
    v = 1.5
    keys += [(u, v, 1, 1) for u in range(13)] + [(13, v, 2, 1)]
    keys += [(u, v, 1, 1) for u in (15.25, 16.25, 17.25, 18.5, 19.5, 20.5, 21.5)]
    v = 2.5
    keys += [(0, v, 1.5, 1)] + [(1.5 + i, v, 1, 1) for i in range(12)] + [(13.5, v, 1.5, 1)]
    keys += [(u, v, 1, 1) for u in (15.25, 16.25, 17.25, 18.5, 19.5, 20.5)] + [(21.5, v, 1, 2)]
    v = 3.5
    keys += [(0, v, 1.75, 1)] + [(1.75 + i, v, 1, 1) for i in range(11)] + [(12.75, v, 2.25, 1)]
    keys += [(u, v, 1, 1) for u in (18.5, 19.5, 20.5)]
    v = 4.5
    keys += [(0, v, 2.25, 1)] + [(2.25 + i, v, 1, 1) for i in range(10)] + [(12.25, v, 2.75, 1)]
    keys += [(16.25, v, 1, 1)] + [(u, v, 1, 1) for u in (18.5, 19.5, 20.5)] + [(21.5, v, 1, 2)]
    v = 5.5
    keys += [(u, v, 1.25, 1) for u in (0, 1.25, 2.5)] + [(3.75, v, 6.25, 1)]
    keys += [(u, v, 1.25, 1) for u in (10, 11.25, 12.5, 13.75)]
    keys += [(u, v, 1, 1) for u in (15.25, 16.25, 17.25)] + [(18.5, v, 2, 1), (20.5, v, 1, 1)]
    return keys


# Key-centre (u, v) -> photo position of that key's top face, read off the photo.
G512_FIT = [
    ((0.5, 2.0), (53.8, 66.5)),
    ((1.5, 2.0), (75.0, 65.5)),
    ((2.5, 2.0), (95.0, 69.0)),
    ((4.5, 2.0), (130.5, 75.5)),
    ((6.5, 2.0), (161.0, 81.5)),
    ((8.5, 2.0), (188.0, 86.5)),
    ((10.5, 2.0), (212.0, 90.5)),
    ((12.5, 2.0), (233.0, 95.3)),
    ((2.0, 3.0), (85.8, 90.0)),
    ((11.0, 3.0), (218.0, 109.3)),
    ((2.25, 4.0), (92.5, 114.8)),
    ((10.25, 4.0), (212.0, 125.6)),
    ((2.75, 5.0), (103.8, 138.8)),
    ((9.75, 5.0), (196.8, 143.6)),
    ((2.5, 0.5), (86.8, 39.0)),
    ((5.5, 0.5), (138.0, 51.3)),
    ((7.0, 0.5), (163.0, 58.0)),
    ((10.0, 0.5), (201.0, 67.3)),
    ((14.5, 0.5), (248.0, 78.5)),
]


def g512(outline: Poly) -> list[Poly]:
    """Every key top as a rounded quad on the fitted key plane, clipped to the case."""
    src, dst = zip(*G512_FIT)
    plane = homography(list(src), list(dst))
    gap, r = 0.14, 0.12
    polys: list[Poly] = []
    for u, v, w, h in _g512_keys():
        quad = rrect(u + gap, v + gap, u + w - gap, v + h - gap, r, steps=2)
        polys.append([plane(x, y) for x, y in quad])
    case = [line((24.0, 25.5), (29.5, 167.5))]  # front edge of the left case wall
    return case + clip(polys, outline)


def g502_x(outline: Poly) -> list[Poly]:
    """Top view: main-button seams, centre strip, wheel, DPI/G9 buttons, side buttons."""
    return [
        line((50.4, 34.5), (47.0, 60.0), (42.5, 98.0), (42.0, 107.0)),  # left button / side strip seam
        line((38.6, 59.6), (48.6, 61.3)),  # G8 | G7
        line((35.0, 95.0), (42.7, 97.5)),  # G7 lower end
        line((42.0, 107.0), (68.8, 100.0)),  # left button rear seam
        line((85.6, 93.8), (109.5, 85.5)),  # right button rear seam
        line((68.0, 28.5), (68.8, 104.0), (71.0, 107.5), (83.5, 105.0), (85.6, 101.0), (84.0, 26.0)),  # centre strip
        rrect(71.0, 49.4, 81.4, 75.2, 2.6),  # wheel slot
        rrect(72.6, 51.5, 79.8, 73.0, 2.4),  # wheel
        rrect(72.8, 77.6, 80.6, 100.0, 1.4),  # DPI + G9 housing
        line((72.8, 88.8), (80.6, 88.8)),
        line((37.8, 100.5), (39.5, 116.0), (42.5, 127.5), (47.0, 134.5), (54.0, 138.5),
             (66.0, 141.5), (80.0, 143.5), (95.0, 144.5), (101.5, 149.0)),  # thumb rest + palm seam
        line((104.0, 40.5), (107.5, 60.0), (109.5, 85.5)),  # right side panel
    ]


def g933(outline: Poly) -> list[Poly]:
    """3/4 view: headband seams, near cup plate and rim, far pad and cup, controls.

    The boom is retracted into the near cup in this photo, so none is drawn.
    """
    return [
        # near headband: segment seams and the slider's outer edge
        line((50.0, 70.0), (60.8, 66.7), (75.0, 73.3)),
        line((40.8, 97.5), (55.8, 95.0), (69.0, 98.3)),
        line((50.0, 70.0), (50.8, 86.7), (52.5, 100.0), (55.8, 113.3), (62.5, 126.7), (66.0, 132.0)),
        # near yoke, from the headband opening down to the cup
        line((71.7, 99.0), (76.7, 120.0), (88.3, 135.0), (96.7, 148.3), (99.2, 165.0), (98.3, 177.0), (91.5, 179.0)),
        # near cup: shell edge, front plate, grille slots
        line((39.2, 130.8), (63.3, 129.2), (75.0, 138.3), (86.7, 158.3), (89.2, 181.7), (89.2, 211.7), (86.7, 223.3)),
        line((30.8, 139.2), (45.0, 137.6), (58.3, 136.7), (68.3, 145.0), (78.3, 158.3), (82.5, 173.3),
             (83.3, 188.3), (82.5, 211.7), (80.8, 228.3)),
        line((31.7, 157.0), (65.0, 153.7)),
        line((32.5, 177.0), (75.8, 172.0)),
        line((40.0, 195.0), (79.2, 191.2)),
        # near cup rim: lighting strip, outer edge, power button, G1-G3 + mic mute
        line((82.5, 116.7), (96.7, 136.7), (106.7, 150.0), (110.0, 170.0), (110.0, 208.3), (106.7, 221.7)),
        line((76.0, 111.0), (96.0, 115.0), (112.0, 127.0), (120.0, 142.0), (123.0, 160.0), (123.5, 185.0), (123.5, 197.0)),
        rrect(96.0, 128.5, 104.5, 133.5, 1.2),
        line((113.5, 141.0), (119.5, 141.0)),
        line((114.0, 155.5), (120.5, 155.5)),
        line((114.5, 172.0), (121.0, 172.0)),
        line((114.5, 188.5), (121.0, 188.5)),
        # far pad: speaker cloth and the pad/shell seam
        line((120.0, 107.5), (148.0, 110.0), (165.0, 116.0), (171.0, 128.0), (170.0, 150.0), (163.0, 170.0), (152.0, 184.0), (142.0, 190.0)),
        line((176.0, 117.5), (182.0, 138.0), (178.0, 162.0), (168.0, 180.0), (159.0, 188.0)),
        # far headband slider
        line((132.0, 57.0), (157.5, 61.5)),
        line((134.0, 89.0), (161.5, 86.2)),
    ]


DEVICES: dict[str, Callable[[Poly], list[Poly]]] = {
    "blade-15-2022": blade_15_2022,
    "g502-x": g502_x,
    "g512": g512,
    "g933": g933,
}


def paths(device: str, outline: Poly) -> list[Poly]:
    if device not in DEVICES:
        raise SystemExit(f"overlays: no overlay for {device!r}")
    return DEVICES[device](outline)
