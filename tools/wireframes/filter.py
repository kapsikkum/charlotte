#!/usr/bin/env python3
"""Deterministic cleaner for traced wireframe SVGs.

Reads the SVG written by tools/trace/trace.py (one outer <g transform=...>,
absolute M/L/C/Z paths), bakes the tracer's translate/scale group into the
coordinates (so the 1.4 px stroke is a real 1.4 px) and works in viewBox units
from then on. The longest path is the silhouette; every other path is traced
interior detail.

Silhouette:
  simplified with Ramer-Douglas-Peucker at --rdp-outline units.

Interior detail (--interior trace, the default), in this order:
  1. RDP simplification at --rdp units;
  2. short: polyline length below --min-len;
  3. blob: closed loops (ends within 1.5 units) enclosing less than --min-area
     square units, or whose bounding box is under --min-span on its long side;
  4. squiggle: mean turning above --max-turn degrees per unit of length
     (legend glyphs, wallpaper edges, speckle chains);
  5. edge: every point within --edge units of the silhouette;
  6. duplicate: every point within --dup units of a longer kept path.
With --interior none all traced detail is dropped and only the silhouette and
the overlay remain.

Overlay (--overlay ID):
  hand-drawn clean lines from overlays.py, already in viewBox units, appended
  after the traced paths. Use it for parts the tracer cannot draw cleanly
  (key grids, screens under a wallpaper, button seams).

Output:
  points whose direction changes by less than --snap degrees are dropped
  (near-collinear runs become one straight segment); corners turning more than
  --corner degrees stay sharp, everything else is drawn as a Catmull-Rom spline
  converted to cubic Beziers. Coordinates are rounded to 0.1. Paths that end up
  shorter than 2 units are never written.

The same input and flags always give byte-identical output.

    filter.py in.svg -o out.svg [--interior trace|none] [--overlay ID] ...
"""

from __future__ import annotations

import argparse
import math
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import overlays  # noqa: E402

TOKEN = re.compile(r"[MLCZ]|-?\d+(?:\.\d+)?")
GROUP = re.compile(r'<g transform="translate\(([-\d.]+) ([-\d.]+)\) scale\(([-\d.]+)\)">')
PATH = re.compile(r'<path d="([^"]+)"\s*/>')
CURVE_STEPS = 8
CLOSE_GAP = 1.5
MIN_WRITTEN = 2.0

Point = tuple[float, float]


def sample(d: str) -> list[list[Point]]:
    """Polylines (one per subpath) approximating an absolute M/L/C/Z path."""
    tokens = TOKEN.findall(d)
    subpaths: list[list[Point]] = []
    points: list[Point] = []
    start = (0.0, 0.0)
    i = 0
    cmd = "M"
    while i < len(tokens):
        tok = tokens[i]
        if tok in "MLCZ":
            cmd = tok
            i += 1
            if cmd == "Z":
                if points:
                    points.append(start)
                continue
        if cmd in "ML":
            x, y = float(tokens[i]), float(tokens[i + 1])
            i += 2
            if cmd == "M":
                if len(points) > 1:
                    subpaths.append(points)
                points = [(x, y)]
                start = (x, y)
                cmd = "L"
            else:
                points.append((x, y))
        elif cmd == "C":
            c = [float(t) for t in tokens[i : i + 6]]
            i += 6
            p0 = points[-1] if points else (c[0], c[1])
            for s in range(1, CURVE_STEPS + 1):
                t = s / CURVE_STEPS
                u = 1.0 - t
                x = u**3 * p0[0] + 3 * u * u * t * c[0] + 3 * u * t * t * c[2] + t**3 * c[4]
                y = u**3 * p0[1] + 3 * u * u * t * c[1] + 3 * u * t * t * c[3] + t**3 * c[5]
                points.append((x, y))
        else:
            i += 1
    if len(points) > 1:
        subpaths.append(points)
    return subpaths


def length(points: list[Point]) -> float:
    return sum(math.dist(points[i], points[i + 1]) for i in range(len(points) - 1))


def is_closed(points: list[Point]) -> bool:
    return len(points) > 2 and math.dist(points[0], points[-1]) <= CLOSE_GAP


def area(points: list[Point]) -> float:
    s = 0.0
    for (x1, y1), (x2, y2) in zip(points, points[1:] + points[:1]):
        s += x1 * y2 - x2 * y1
    return abs(s) / 2.0


def bbox(points: list[Point]) -> tuple[float, float, float, float]:
    xs = [p[0] for p in points]
    ys = [p[1] for p in points]
    return min(xs), min(ys), max(xs), max(ys)


def seg_dist(p: Point, a: Point, b: Point) -> float:
    dx, dy = b[0] - a[0], b[1] - a[1]
    span = dx * dx + dy * dy
    t = 0.0 if span == 0 else max(0.0, min(1.0, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / span))
    return math.hypot(p[0] - (a[0] + t * dx), p[1] - (a[1] + t * dy))


def rdp(points: list[Point], tol: float) -> list[Point]:
    if len(points) < 3 or tol <= 0:
        return list(points)
    keep = [False] * len(points)
    keep[0] = keep[-1] = True
    stack = [(0, len(points) - 1)]
    while stack:
        a, b = stack.pop()
        best, idx = -1.0, -1
        for k in range(a + 1, b):
            d = seg_dist(points[k], points[a], points[b])
            if d > best:
                best, idx = d, k
        if idx >= 0 and best > tol:
            keep[idx] = True
            stack.append((a, idx))
            stack.append((idx, b))
    return [p for p, k in zip(points, keep) if k]


def turn(a: Point, b: Point, c: Point) -> float:
    """Absolute direction change at b, in degrees."""
    h1 = math.atan2(b[1] - a[1], b[0] - a[0])
    h2 = math.atan2(c[1] - b[1], c[0] - b[0])
    d = abs(h2 - h1)
    return math.degrees(min(d, 2 * math.pi - d))


def turning_density(points: list[Point]) -> float:
    total = sum(turn(points[i - 1], points[i], points[i + 1]) for i in range(1, len(points) - 1))
    return total / max(length(points), 1e-9)


def densify(points: list[Point], step: float) -> list[Point]:
    out = [points[0]]
    for a, b in zip(points, points[1:]):
        n = max(1, int(math.dist(a, b) / step))
        for k in range(1, n + 1):
            out.append((a[0] + (b[0] - a[0]) * k / n, a[1] + (b[1] - a[1]) * k / n))
    return out


def dist_to_polyline(pt: Point, poly: list[Point]) -> float:
    return min(seg_dist(pt, a, b) for a, b in zip(poly, poly[1:]))


def snap(points: list[Point], degrees: float) -> list[Point]:
    """Drop interior points where the direction changes by less than `degrees`."""
    if len(points) < 3:
        return points
    out = [points[0]]
    for i in range(1, len(points) - 1):
        if turn(out[-1], points[i], points[i + 1]) >= degrees:
            out.append(points[i])
    out.append(points[-1])
    return out


def fmt(v: float) -> str:
    s = f"{v:.1f}"
    return "0.0" if s == "-0.0" else s


def to_d(points: list[Point], corner: float) -> str:
    """Catmull-Rom through the points, sharp at corners; closed paths end in Z."""
    closed = is_closed(points)
    if closed:
        points = points[:-1] + [points[0]]
    n = len(points)
    parts = [f"M{fmt(points[0][0])} {fmt(points[0][1])}"]
    if n == 2:
        parts.append(f"L{fmt(points[1][0])} {fmt(points[1][1])}")
        return " ".join(parts)

    def neighbour(i: int) -> Point | None:
        if 0 <= i < n:
            return points[i]
        if closed:
            return points[1] if i == n else points[n - 2]
        return None

    def sharp(i: int) -> bool:
        a, b = neighbour(i - 1), neighbour(i + 1)
        if a is None or b is None:
            return True
        return turn(a, points[i], b) > corner

    def handle(at: Point, a: Point, b: Point, reach: float) -> Point:
        # Tangent along a->b, length a third of this segment: no overshoot
        # where a short segment meets a long one.
        dx, dy = b[0] - a[0], b[1] - a[1]
        span = math.hypot(dx, dy) or 1.0
        return (at[0] + dx / span * reach / 3, at[1] + dy / span * reach / 3)

    for i in range(n - 1):
        p1, p2 = points[i], points[i + 1]
        p0 = neighbour(i - 1)
        p3 = neighbour(i + 2)
        if sharp(i) and sharp(i + 1):
            parts.append(f"L{fmt(p2[0])} {fmt(p2[1])}")
            continue
        seg = math.dist(p1, p2)
        c1 = p1 if sharp(i) or p0 is None else handle(p1, p0, p2, seg)
        c2 = p2 if sharp(i + 1) or p3 is None else handle(p2, p3, p1, seg)
        parts.append(
            f"C{fmt(c1[0])} {fmt(c1[1])} {fmt(c2[0])} {fmt(c2[1])} {fmt(p2[0])} {fmt(p2[1])}"
        )
    if closed:
        parts.append("Z")
    return " ".join(parts)


def clean(
    polys: list[list[Point]], opts: argparse.Namespace
) -> tuple[list[list[Point]], dict[str, int]]:
    stats = {"in": len(polys), "short": 0, "blob": 0, "squiggle": 0, "edge": 0, "duplicate": 0}
    if not polys:
        return [], stats
    lens = [length(p) for p in polys]
    outer = max(range(len(polys)), key=lambda i: (lens[i], -i))
    silhouette = rdp(polys[outer], opts.rdp_outline)
    kept: list[tuple[int, list[Point]]] = [(outer, silhouette)]
    if opts.interior == "none":
        # Large closed loops are silhouette holes (e.g. a headband opening).
        for i in range(len(polys)):
            if i != outer and is_closed(polys[i]) and area(polys[i]) >= opts.keep_area:
                kept.append((i, rdp(polys[i], opts.rdp_outline)))
        kept.sort(key=lambda item: item[0])
        return [p for _, p in kept], stats

    for i in sorted(range(len(polys)), key=lambda k: (-lens[k], k)):
        if i == outer:
            continue
        pts = rdp(polys[i], opts.rdp)
        if length(pts) < opts.min_len:
            stats["short"] += 1
            continue
        x0, y0, x1, y1 = bbox(pts)
        if max(x1 - x0, y1 - y0) < opts.min_span or (is_closed(pts) and area(pts) < opts.min_area):
            stats["blob"] += 1
            continue
        if turning_density(pts) > opts.max_turn:
            stats["squiggle"] += 1
            continue
        dense = densify(pts, 1.0)
        if all(dist_to_polyline(p, silhouette) <= opts.edge for p in dense):
            stats["edge"] += 1
            continue
        duplicate = False
        for _, other in kept:
            ox0, oy0, ox1, oy1 = bbox(other)
            d = opts.dup
            if x0 < ox0 - d or y0 < oy0 - d or x1 > ox1 + d or y1 > oy1 + d:
                continue
            if all(dist_to_polyline(p, other) <= d for p in dense):
                duplicate = True
                break
        if duplicate:
            stats["duplicate"] += 1
            continue
        kept.append((i, pts))
    kept.sort(key=lambda item: item[0])
    return [p for _, p in kept], stats


def run(text: str, opts: argparse.Namespace) -> tuple[str, dict[str, int]]:
    group = GROUP.search(text)
    tx, ty, scale = (float(group.group(i)) for i in (1, 2, 3)) if group else (0.0, 0.0, 1.0)
    polys: list[list[Point]] = []
    for d in PATH.findall(text):
        for sub in sample(d):
            polys.append([(x * scale + tx, y * scale + ty) for x, y in sub])
    if group:
        text = text.replace(group.group(0), "<g>")

    kept, stats = clean(polys, opts)
    extra = overlays.paths(opts.overlay, kept[0] if kept else []) if opts.overlay else []
    stats["overlay"] = len(extra)

    out: list[str] = []
    for pts in kept + extra:
        pts = snap(pts, opts.snap)
        if len(pts) < 2 or length(pts) < MIN_WRITTEN:
            continue
        out.append(to_d(pts, opts.corner))
    stats["out"] = len(out)

    first = PATH.search(text)
    if first is None:
        return text, stats
    before = text[: first.start()]
    after = text[list(PATH.finditer(text))[-1].end() :]
    indent = re.search(r"([ \t]*)$", before).group(1)
    body = ("\n" + indent).join(f'<path d="{d}"/>' for d in out)
    return before + body + after, stats


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("input", type=Path, help="traced SVG")
    p.add_argument("-o", "--out", type=Path, help="output SVG (default: overwrite input)")
    p.add_argument("--interior", choices=("trace", "none"), default="trace", help="keep filtered traced detail, or none")
    p.add_argument("--overlay", default="", help="overlays.py device id whose hand-drawn lines are appended")
    p.add_argument("--keep-area", type=float, default=400.0, help="with --interior none, keep closed traced loops at least this large (square units)")
    p.add_argument("--rdp", type=float, default=0.8, help="RDP tolerance for detail paths (units)")
    p.add_argument("--rdp-outline", type=float, default=0.4, help="RDP tolerance for the silhouette (units)")
    p.add_argument("--min-len", type=float, default=14.0, help="drop detail shorter than this (units)")
    p.add_argument("--min-span", type=float, default=6.0, help="drop detail whose bbox long side is below this (units)")
    p.add_argument("--min-area", type=float, default=40.0, help="drop closed loops enclosing less than this (square units)")
    p.add_argument("--max-turn", type=float, default=9.0, help="drop detail turning more than this many degrees per unit")
    p.add_argument("--edge", type=float, default=2.0, help="drop detail lying within this distance of the silhouette")
    p.add_argument("--dup", type=float, default=1.5, help="drop detail lying within this distance of a longer kept path")
    p.add_argument("--snap", type=float, default=4.0, help="merge segments whose direction differs by less than this (degrees)")
    p.add_argument("--corner", type=float, default=50.0, help="keep corners sharper than this (degrees) unsmoothed")
    p.add_argument("--quiet", action="store_true", help="do not print the summary")
    return p


def main(argv: list[str] | None = None) -> int:
    opts = build_parser().parse_args(argv)
    text = opts.input.read_text()
    result, stats = run(text, opts)
    (opts.out or opts.input).write_text(result)
    if not opts.quiet:
        print(
            f"{opts.input.name}: {stats['in']} -> {stats['out']} paths "
            f"(short {stats['short']}, blob {stats['blob']}, squiggle {stats['squiggle']}, "
            f"edge {stats['edge']}, duplicate {stats['duplicate']}, overlay {stats['overlay']})",
            file=sys.stderr,
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
