#!/usr/bin/env python3
"""Trace a product photograph into a stroke-only wireframe SVG.

Pipeline: background removal -> largest component -> crop -> silhouette
(potrace, outline only) + detail lines (Sobel -> Zhang-Suen -> autotrace
centerline) -> one deterministic SVG.

No third-party Python packages beyond Pillow and numpy. External binaries:
potrace and autotrace (both supplied by the dev shell).
"""

from __future__ import annotations

import argparse
import json
import math
import re
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter, ImageOps

MAX_EDGE = 1600
STROKE_WIDTH = 1.4
VIEW_PADDING = 16.0


class TraceError(RuntimeError):
    pass


# --------------------------------------------------------------------------
# image loading / background removal
# --------------------------------------------------------------------------


def load_photo(path: Path) -> Image.Image:
    try:
        with Image.open(path) as src:
            im = ImageOps.exif_transpose(src)
            if im.mode in ("RGBA", "LA") or (
                im.mode == "P" and "transparency" in im.info
            ):
                im = im.convert("RGBA")
                flat = Image.new("RGB", im.size, (255, 255, 255))
                flat.paste(im, mask=im.getchannel("A"))
                im = flat
            else:
                im = im.convert("RGB")
    except OSError as exc:
        raise TraceError(f"cannot read image {path}: {exc}") from exc

    if max(im.size) > MAX_EDGE:
        scale = MAX_EDGE / max(im.size)
        size = (max(1, round(im.width * scale)), max(1, round(im.height * scale)))
        im = im.resize(size, Image.Resampling.LANCZOS)
    return im


def parse_hex_colour(value: str) -> np.ndarray:
    text = value.strip().lstrip("#")
    if len(text) == 3:
        text = "".join(ch * 2 for ch in text)
    if len(text) != 6 or any(ch not in "0123456789abcdefABCDEF" for ch in text):
        raise TraceError(f"--bg must be 'auto' or #rrggbb, got {value!r}")
    return np.array(
        [int(text[0:2], 16), int(text[2:4], 16), int(text[4:6], 16)],
        dtype=np.float32,
    )


def border_median(arr: np.ndarray) -> np.ndarray:
    """Median colour of a thin border strip (the assumed backdrop)."""
    h, w = arr.shape[:2]
    band = max(2, min(h, w) // 50)
    parts = [
        arr[:band, :, :].reshape(-1, 3),
        arr[h - band :, :, :].reshape(-1, 3),
        arr[:, :band, :].reshape(-1, 3),
        arr[:, w - band :, :].reshape(-1, 3),
    ]
    return np.median(np.concatenate(parts, axis=0), axis=0).astype(np.float32)


def colour_distance(arr: np.ndarray, bg: np.ndarray) -> np.ndarray:
    diff = arr.astype(np.float32) - bg[None, None, :]
    return np.sqrt(np.sum(diff * diff, axis=2)) / (math.sqrt(3.0) * 255.0)


def morphology(mask: np.ndarray, size: int = 3) -> np.ndarray:
    """Open then close, using Pillow MinFilter/MaxFilter."""
    im = Image.fromarray(np.where(mask, 255, 0).astype(np.uint8), "L")
    opened = im.filter(ImageFilter.MinFilter(size)).filter(ImageFilter.MaxFilter(size))
    closed = opened.filter(ImageFilter.MaxFilter(size)).filter(ImageFilter.MinFilter(size))
    return np.asarray(closed) > 127


def largest_component(mask: np.ndarray) -> np.ndarray:
    """Keep the largest 4-connected foreground component.

    Runs are grouped per row and merged with union-find, which is fast in
    Python because a clean mask has few runs per row.
    """
    h, _ = mask.shape
    parent: list[int] = []

    def find(x: int) -> int:
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x

    def union(a: int, b: int) -> None:
        ra, rb = find(a), find(b)
        if ra != rb:
            parent[rb] = ra

    row_runs: list[list[tuple[int, int, int]]] = []
    prev: list[tuple[int, int, int]] = []
    for y in range(h):
        runs: list[tuple[int, int, int]] = []
        idx = np.flatnonzero(mask[y])
        if idx.size:
            starts = idx[np.r_[True, np.diff(idx) > 1]].tolist()
            ends = (idx[np.r_[np.diff(idx) > 1, True]] + 1).tolist()
            for start, end in zip(starts, ends):
                label = len(parent)
                parent.append(label)
                runs.append((start, end, label))
            i = j = 0
            while i < len(prev) and j < len(runs):
                ps, pe, pl = prev[i]
                rs, re_, rl = runs[j]
                if pe <= rs:
                    i += 1
                elif re_ <= ps:
                    j += 1
                else:
                    union(pl, rl)
                    if pe < re_:
                        i += 1
                    else:
                        j += 1
        row_runs.append(runs)
        prev = runs

    sizes: dict[int, int] = {}
    for runs in row_runs:
        for start, end, label in runs:
            root = find(label)
            sizes[root] = sizes.get(root, 0) + (end - start)
    if not sizes:
        return mask

    # Deterministic tie-break: biggest area, then lowest root label.
    best = max(sizes, key=lambda root: (sizes[root], -root))
    out = np.zeros_like(mask, dtype=bool)
    for y, runs in enumerate(row_runs):
        for start, end, label in runs:
            if find(label) == best:
                out[y, start:end] = True
    return out


def content_bbox(mask: np.ndarray) -> tuple[int, int, int, int]:
    ys, xs = np.nonzero(mask)
    if xs.size == 0:
        raise TraceError("background removal left an empty image; raise --tol or pass --bg")
    return int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1


# --------------------------------------------------------------------------
# bitmap writers for the external tracers
# --------------------------------------------------------------------------


def write_ink_png(mask: np.ndarray, path: Path) -> None:
    """Black foreground on white, as the tracers expect."""
    Image.fromarray(np.where(mask, 0, 255).astype(np.uint8), "L").save(path)


def write_pbm(mask: np.ndarray, path: Path) -> None:
    """P4 bitmap: 1 bit per pixel, 1 = black = foreground."""
    h, w = mask.shape
    packed = np.packbits(mask.astype(np.uint8), axis=1)
    path.write_bytes(b"P4\n%d %d\n" % (w, h) + packed.tobytes())


# --------------------------------------------------------------------------
# SVG path parsing, transforms and normalisation
# --------------------------------------------------------------------------

_TOKEN_RE = re.compile(r"[MmLlHhVvCcSsQqTtAaZz]|-?(?:\d+\.\d*|\.\d+|\d+)(?:[eE][-+]?\d+)?")
_TRANSFORM_RE = re.compile(r"([A-Za-z]+)\s*\(([^)]*)\)")
_PARAMS = {"M": 2, "L": 2, "H": 1, "V": 1, "C": 6, "S": 4, "Q": 4, "T": 2, "A": 7, "Z": 0}
_IDENTITY = (1.0, 0.0, 0.0, 1.0, 0.0, 0.0)


def _mat_mul(m1: tuple[float, ...], m2: tuple[float, ...]) -> tuple[float, ...]:
    a1, b1, c1, d1, e1, f1 = m1
    a2, b2, c2, d2, e2, f2 = m2
    return (
        a1 * a2 + c1 * b2,
        b1 * a2 + d1 * b2,
        a1 * c2 + c1 * d2,
        b1 * c2 + d1 * d2,
        a1 * e2 + c1 * f2 + e1,
        b1 * e2 + d1 * f2 + f1,
    )


def _transform_matrix(text: str | None) -> tuple[float, ...]:
    matrix = _IDENTITY
    if not text:
        return matrix
    for name, raw in _TRANSFORM_RE.findall(text):
        vals = [float(v) for v in re.split(r"[\s,]+", raw.strip()) if v]
        name = name.lower()
        if name == "translate" and vals:
            local = (1.0, 0.0, 0.0, 1.0, vals[0], vals[1] if len(vals) > 1 else 0.0)
        elif name == "scale" and vals:
            sx = vals[0]
            sy = vals[1] if len(vals) > 1 else sx
            local = (sx, 0.0, 0.0, sy, 0.0, 0.0)
        elif name == "matrix" and len(vals) >= 6:
            local = tuple(vals[:6])
        elif name == "rotate" and vals:
            angle = math.radians(vals[0])
            cos, sin = math.cos(angle), math.sin(angle)
            local = (cos, sin, -sin, cos, 0.0, 0.0)
            if len(vals) >= 3:
                local = _mat_mul((1.0, 0.0, 0.0, 1.0, vals[1], vals[2]), _mat_mul(local, (1.0, 0.0, 0.0, 1.0, -vals[1], -vals[2])))
        else:
            continue
        matrix = _mat_mul(matrix, local)
    return matrix


def _apply(matrix: tuple[float, ...], x: float, y: float) -> tuple[float, float]:
    a, b, c, d, e, f = matrix
    return (a * x + c * y + e, b * x + d * y + f)


def normalise_path(d: str, matrix: tuple[float, ...]) -> list[tuple[str, list[float]]] | None:
    """Convert an SVG path to absolute commands with the affine applied."""
    tokens = _TOKEN_RE.findall(d)
    i = 0
    cmd: str | None = None
    cur = (0.0, 0.0)
    start = (0.0, 0.0)
    out: list[tuple[str, list[float]]] = []

    def point(x: float, y: float) -> tuple[float, float]:
        return _apply(matrix, x, y)

    while i < len(tokens):
        token = tokens[i]
        if token.isalpha():
            cmd = token
            i += 1
            if cmd.upper() == "Z":
                out.append(("Z", []))
                cur = start
                continue
        elif cmd is None:
            return None
        else:
            if cmd.upper() == "M":
                cmd = "l" if cmd.islower() else "L"

        upper = cmd.upper()
        count = _PARAMS[upper]
        if i + count > len(tokens):
            return None
        try:
            vals = [float(v) for v in tokens[i : i + count]]
        except ValueError:
            return None
        i += count
        rel = cmd.islower()
        cx, cy = cur

        if upper == "M":
            x, y = (cx + vals[0], cy + vals[1]) if rel else (vals[0], vals[1])
            cur = start = (x, y)
            out.append(("M", list(point(x, y))))
        elif upper == "L":
            x, y = (cx + vals[0], cy + vals[1]) if rel else (vals[0], vals[1])
            cur = (x, y)
            out.append(("L", list(point(x, y))))
        elif upper == "H":
            x = cx + vals[0] if rel else vals[0]
            cur = (x, cy)
            out.append(("L", list(point(x, cy))))
        elif upper == "V":
            y = cy + vals[0] if rel else vals[0]
            cur = (cx, y)
            out.append(("L", list(point(cx, y))))
        elif upper == "C":
            pts = [
                (cx + vals[k], cy + vals[k + 1]) if rel else (vals[k], vals[k + 1])
                for k in (0, 2, 4)
            ]
            cur = pts[2]
            flat: list[float] = []
            for x, y in pts:
                flat.extend(point(x, y))
            out.append(("C", flat))
        elif upper == "S":
            pts = [
                (cx + vals[k], cy + vals[k + 1]) if rel else (vals[k], vals[k + 1])
                for k in (0, 2)
            ]
            cur = pts[1]
            flat = []
            for x, y in pts:
                flat.extend(point(x, y))
            out.append(("S", flat))
        elif upper == "Q":
            pts = [
                (cx + vals[k], cy + vals[k + 1]) if rel else (vals[k], vals[k + 1])
                for k in (0, 2)
            ]
            cur = pts[1]
            flat = []
            for x, y in pts:
                flat.extend(point(x, y))
            out.append(("Q", flat))
        elif upper == "T":
            x, y = (cx + vals[0], cy + vals[1]) if rel else (vals[0], vals[1])
            cur = (x, y)
            out.append(("T", list(point(x, y))))
        elif upper == "A":
            rx, ry, rot, large, sweep = vals[:5]
            x, y = (cx + vals[5], cy + vals[6]) if rel else (vals[5], vals[6])
            cur = (x, y)
            scale = math.hypot(matrix[0], matrix[1])
            px, py = point(x, y)
            out.append(("A", [rx * scale, ry * scale, rot, large, sweep, px, py]))
    return out


def path_length(commands: list[tuple[str, list[float]]]) -> float:
    total = 0.0
    cur = (0.0, 0.0)
    for cmd, vals in commands:
        if cmd == "M":
            cur = (vals[0], vals[1])
        elif cmd in ("L", "T"):
            nxt = (vals[0], vals[1])
            total += math.dist(cur, nxt)
            cur = nxt
        elif cmd in ("C",):
            p1, p2, p3 = (vals[0], vals[1]), (vals[2], vals[3]), (vals[4], vals[5])
            total += math.dist(cur, p1) + math.dist(p1, p2) + math.dist(p2, p3)
            cur = p3
        elif cmd in ("S", "Q"):
            p1, p2 = (vals[0], vals[1]), (vals[2], vals[3])
            total += math.dist(cur, p1) + math.dist(p1, p2)
            cur = p2
        elif cmd == "A":
            nxt = (vals[5], vals[6])
            total += math.dist(cur, nxt)
            cur = nxt
    return total


def path_start(commands: list[tuple[str, list[float]]]) -> tuple[float, float]:
    for cmd, vals in commands:
        if cmd == "M":
            return (vals[0], vals[1])
    return (0.0, 0.0)


def path_bbox(commands: list[tuple[str, list[float]]]) -> tuple[float, float, float, float]:
    xs: list[float] = []
    ys: list[float] = []
    for cmd, vals in commands:
        if cmd == "Z":
            continue
        if cmd == "A":
            xs.append(vals[5])
            ys.append(vals[6])
        else:
            xs.extend(vals[0::2])
            ys.extend(vals[1::2])
    if not xs:
        return (0.0, 0.0, 0.0, 0.0)
    return (min(xs), min(ys), max(xs), max(ys))


def _fmt(value: float) -> str:
    rounded = round(float(value) + 0.0, 1)
    if rounded == 0:
        rounded = 0.0
    return f"{rounded:.1f}"


def _fmt_scale(value: float) -> str:
    text = f"{value:.6f}".rstrip("0").rstrip(".")
    return text or "0"


def command_string(commands: list[tuple[str, list[float]]]) -> str:
    parts: list[str] = []
    for cmd, vals in commands:
        if cmd == "Z":
            parts.append("Z")
        elif cmd == "A":
            parts.append(
                "A"
                + " ".join(
                    [
                        _fmt(vals[0]),
                        _fmt(vals[1]),
                        _fmt(vals[2]),
                        _fmt(vals[3]),
                        _fmt(vals[4]),
                        _fmt(vals[5]),
                        _fmt(vals[6]),
                    ]
                )
            )
        else:
            parts.append(cmd + " ".join(_fmt(v) for v in vals))
    return " ".join(parts)


def load_traced_paths(svg_path: Path) -> list[list[tuple[str, list[float]]]]:
    """Read all <path d> from a tracer SVG, applying ancestor transforms.

    Each SVG path element may hold several subpaths (``M ... M ...``). They are
    split so the per-subpath length filter can drop specks independently.
    """
    try:
        root = ET.parse(svg_path).getroot()
    except (ET.ParseError, OSError) as exc:
        raise TraceError(f"tracer produced unreadable SVG {svg_path}: {exc}") from exc

    paths: list[list[tuple[str, list[float]]]] = []

    def add_subpaths(commands: list[tuple[str, list[float]]]) -> None:
        current: list[tuple[str, list[float]]] = []
        for cmd, vals in commands:
            if cmd == "M":
                if current:
                    paths.append(current)
                current = [(cmd, vals)]
            elif current:
                current.append((cmd, vals))
        if current:
            paths.append(current)

    def walk(element: ET.Element, parent_matrix: tuple[float, ...]) -> None:
        matrix = _mat_mul(parent_matrix, _transform_matrix(element.get("transform")))
        tag = element.tag.rsplit("}", 1)[-1]
        if tag == "path":
            raw = element.get("d")
            if raw:
                commands = normalise_path(raw, matrix)
                if commands:
                    add_subpaths(commands)
        for child in element:
            walk(child, matrix)

    walk(root, _IDENTITY)
    return paths


# --------------------------------------------------------------------------
# tracers
# --------------------------------------------------------------------------


def _run(cmd: list[str]) -> None:
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    except FileNotFoundError as exc:
        raise TraceError(f"missing tracer binary: {cmd[0]}") from exc
    if proc.returncode != 0:
        detail = (proc.stderr or proc.stdout).strip().splitlines()
        message = detail[-1] if detail else f"exit {proc.returncode}"
        raise TraceError(f"{cmd[0]} failed: {message}")


def trace_silhouette(mask: np.ndarray, work: Path, engine: str) -> Path:
    """Trace the filled silhouette. potrace emits foreground boundaries only."""
    out = work / "silhouette.svg"
    if engine == "potrace":
        pbm = work / "silhouette.pbm"
        write_pbm(mask, pbm)
        _run(
            [
                "potrace",
                "--svg",
                "--flat",
                "--output",
                str(out),
                str(pbm),
            ]
        )
    else:
        png = work / "silhouette.png"
        write_ink_png(mask, png)
        # No -background-color here: autotrace then emits the background
        # rectangle as a second path, which the caller drops by bbox.
        _run(
            [
                "autotrace",
                "-output-format",
                "svg",
                "-output-file",
                str(out),
                "-color-count",
                "2",
                str(png),
            ]
        )
    return out


def trace_detail(mask: np.ndarray, work: Path) -> Path:
    out = work / "detail.svg"
    png = work / "detail.png"

    # Remove short hairs left by thinning (endpoints disappear, loops stay).
    skeleton = mask.copy()
    for _ in range(4):
        padded = np.pad(skeleton.astype(np.uint8), 1)
        h, w = skeleton.shape
        neighbours = sum(
            padded[1 + dy : 1 + dy + h, 1 + dx : 1 + dx + w]
            for dy in (-1, 0, 1)
            for dx in (-1, 0, 1)
            if (dy, dx) != (0, 0)
        )
        ends = skeleton & (neighbours == 1)
        if not ends.any():
            break
        skeleton[ends] = False

    # autotrace does not join pixels that only touch at a corner, so a
    # one-pixel diagonal skeleton would be traced as hundreds of specks.
    # Grow it, round off the staircases, then let the tracer recover the
    # centreline; the result is the original one-pixel line, smoothed.
    grown = (
        np.asarray(
            Image.fromarray(np.where(skeleton, 0, 255).astype(np.uint8), "L").filter(
                ImageFilter.MinFilter(5)
            )
        )
    )
    rounded = np.asarray(Image.fromarray(grown, "L").filter(ImageFilter.GaussianBlur(1.5)))
    binary = rounded < 128
    write_ink_png(binary, png)
    _run(
        [
            "autotrace",
            "-centerline",
            "-output-format",
            "svg",
            "-output-file",
            str(out),
            "-background-color",
            "ffffff",
            "-despeckle-level",
            "2",
            str(png),
        ]
    )
    return out


# --------------------------------------------------------------------------
# detail extraction
# --------------------------------------------------------------------------


def sobel_magnitude(gray: np.ndarray) -> np.ndarray:
    arr = gray.astype(np.float32)
    padded = np.pad(arr, 1, mode="edge")
    gx = (
        padded[:-2, 2:]
        + 2.0 * padded[1:-1, 2:]
        + padded[2:, 2:]
        - padded[:-2, :-2]
        - 2.0 * padded[1:-1, :-2]
        - padded[2:, :-2]
    )
    gy = (
        padded[2:, :-2]
        + 2.0 * padded[2:, 1:-1]
        + padded[2:, 2:]
        - padded[:-2, :-2]
        - 2.0 * padded[:-2, 1:-1]
        - padded[:-2, 2:]
    )
    return np.hypot(gx, gy)


def zhang_suen(image: np.ndarray) -> np.ndarray:
    """Thin a binary image to one pixel using the Zhang-Suen algorithm."""
    img = (image > 0).astype(np.uint8)
    for _ in range(200):
        changed = False
        for step in (0, 1):
            padded = np.pad(img, 1)
            p2 = padded[:-2, 1:-1]
            p3 = padded[:-2, 2:]
            p4 = padded[1:-1, 2:]
            p5 = padded[2:, 2:]
            p6 = padded[2:, 1:-1]
            p7 = padded[2:, :-2]
            p8 = padded[1:-1, :-2]
            p9 = padded[:-2, :-2]
            neighbours = p2 + p3 + p4 + p5 + p6 + p7 + p8 + p9
            transitions = (
                ((p2 == 0) & (p3 == 1)).astype(np.uint8)
                + ((p3 == 0) & (p4 == 1)).astype(np.uint8)
                + ((p4 == 0) & (p5 == 1)).astype(np.uint8)
                + ((p5 == 0) & (p6 == 1)).astype(np.uint8)
                + ((p6 == 0) & (p7 == 1)).astype(np.uint8)
                + ((p7 == 0) & (p8 == 1)).astype(np.uint8)
                + ((p8 == 0) & (p9 == 1)).astype(np.uint8)
                + ((p9 == 0) & (p2 == 1)).astype(np.uint8)
            )
            if step == 0:
                extra = (p2 * p4 * p6 == 0) & (p4 * p6 * p8 == 0)
            else:
                extra = (p2 * p4 * p8 == 0) & (p2 * p6 * p8 == 0)
            remove = (
                (img == 1)
                & (neighbours >= 2)
                & (neighbours <= 6)
                & (transitions == 1)
                & extra
            )
            if remove.any():
                img[remove] = 0
                changed = True
        if not changed:
            break
    return img.astype(bool)


def detail_bitmap(
    image: Image.Image,
    keep_inside: np.ndarray,
    percentile: float,
) -> tuple[np.ndarray, np.ndarray]:
    gray = image.convert("L")
    gray = gray.filter(ImageFilter.UnsharpMask(radius=2, percent=150, threshold=3))
    magnitude = sobel_magnitude(np.asarray(gray))

    if percentile >= 100:
        threshold = float("inf")
    else:
        inside_values = magnitude[keep_inside]
        threshold = (
            float(np.percentile(inside_values, percentile))
            if inside_values.size
            else float("inf")
        )
        # Never let a flat interior (all values zero) become a threshold of
        # zero: Zhang-Suen would then thin the whole body into a skeleton.
        threshold = max(threshold, 8.0)
    edges = (magnitude >= threshold) & keep_inside
    return edges, zhang_suen(edges)


# --------------------------------------------------------------------------
# SVG assembly
# --------------------------------------------------------------------------


def build_svg(
    paths: list[str],
    crop_w: float,
    crop_h: float,
    width: int,
) -> tuple[str, str, float]:
    scale = (width - 2.0 * VIEW_PADDING) / crop_w
    height = crop_h * scale + 2.0 * VIEW_PADDING
    view_box = f"0 0 {width} {_fmt(height)}"
    transform = (
        f"translate({_fmt(VIEW_PADDING)} {_fmt(VIEW_PADDING)}) "
        f"scale({_fmt_scale(scale)})"
    )
    lines = [
        (
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view_box}" '
            f'fill="none" stroke="currentColor" stroke-width="{STROKE_WIDTH}" '
            f'stroke-linecap="round" stroke-linejoin="round">'
        ),
        f'  <g transform="{transform}">',
    ]
    for d in paths:
        lines.append(f'    <path d="{d}"/>')
    lines.append("  </g>")
    lines.append("</svg>")
    return "\n".join(lines) + "\n", view_box, scale


# --------------------------------------------------------------------------
# main
# --------------------------------------------------------------------------


def trace(args: argparse.Namespace) -> dict[str, object]:
    input_path = Path(args.input)
    out_path = Path(args.out)
    if not input_path.is_file():
        raise TraceError(f"input not found: {input_path}")
    if args.width <= 2 * VIEW_PADDING + 8:
        raise TraceError("--width is too small for the 16 px padding")

    photo = load_photo(input_path)
    source_size = photo.size

    arr = np.asarray(photo)
    if args.bg.lower() == "auto":
        bg = border_median(arr)
    else:
        bg = parse_hex_colour(args.bg)

    if args.blur > 0:
        photo = photo.filter(ImageFilter.GaussianBlur(args.blur))
        arr = np.asarray(photo)

    distance = colour_distance(arr, bg)
    mask = distance > args.tol
    mask = morphology(mask, 3)
    if args.largest:
        mask = largest_component(mask)
    if not mask.any():
        raise TraceError("background removal left an empty mask; raise --tol or pass --bg")

    x0, y0, x1, y1 = content_bbox(mask)
    content = (x0, y0, x1 - x0, y1 - y0)

    pad_px = int(round(args.pad * max(content[2], content[3])))
    cx0 = max(0, x0 - pad_px)
    cy0 = max(0, y0 - pad_px)
    cx1 = min(photo.width, x1 + pad_px)
    cy1 = min(photo.height, y1 + pad_px)
    crop = photo.crop((cx0, cy0, cx1, cy1))
    crop_mask = mask[cy0:cy1, cx0:cx1]
    crop_w, crop_h = crop.size

    work = Path(tempfile.mkdtemp(prefix="charlotte-trace-"))
    try:
        silhouette_svg = trace_silhouette(crop_mask, work, args.engine)

        erode = max(3, args.erode)
        if erode % 2 == 0:
            erode += 1
        eroded = (
            np.asarray(
                Image.fromarray(np.where(crop_mask, 255, 0).astype(np.uint8), "L").filter(
                    ImageFilter.MinFilter(2 * erode + 1)
                )
            )
            > 127
        )
        detail_edges, detail_thin = detail_bitmap(crop, eroded, args.detail)
        detail_svg = trace_detail(detail_thin, work) if detail_thin.any() else None

        raw_paths = load_traced_paths(silhouette_svg)
        if args.engine == "autotrace":
            kept_silhouette = []
            for commands in raw_paths:
                bx0, by0, bx1, by1 = path_bbox(commands)
                width_ratio = (bx1 - bx0) / max(1.0, float(crop_w))
                height_ratio = (by1 - by0) / max(1.0, float(crop_h))
                if width_ratio >= 0.98 and height_ratio >= 0.98:
                    continue  # the background rectangle autotrace emits
                kept_silhouette.append(commands)
            raw_paths = kept_silhouette
        raw_detail_paths: list[list[tuple[str, list[float]]]] = []
        if detail_svg is not None:
            raw_detail_paths = load_traced_paths(detail_svg)

        def clean(paths: list[list[tuple[str, list[float]]]]) -> list[tuple[str, tuple[float, float]]]:
            result: list[tuple[str, tuple[float, float]]] = []
            for commands in paths:
                if path_length(commands) < args.min_path_length:
                    continue
                d = command_string(commands)
                if not d or "M" not in d:
                    continue
                result.append((d, path_start(commands)))
            return result

        cleaned = clean(raw_paths) + clean(raw_detail_paths)
        unique = {d: start for d, start in cleaned}
        ordered = sorted(unique.items(), key=lambda item: (item[1][0], item[1][1], item[0]))
        d_paths = [d for d, _ in ordered]

        silhouette_paths = len({d for d, _ in clean(raw_paths)})
        detail_paths = len({d for d, _ in clean(raw_detail_paths)})

        svg, view_box, scale = build_svg(d_paths, crop_w, crop_h, args.width)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(svg, encoding="utf-8")

        if args.debug:
            debug_dir = Path(str(out_path) + ".debug")
            debug_dir.mkdir(parents=True, exist_ok=True)
            write_ink_png(mask, debug_dir / "mask.png")
            write_ink_png(crop_mask, debug_dir / "crop-mask.png")
            write_ink_png(detail_edges, debug_dir / "edges.png")
            write_ink_png(detail_thin, debug_dir / "detail-thin.png")
            shutil.copyfile(silhouette_svg, debug_dir / "silhouette.svg")
            if detail_svg is not None:
                shutil.copyfile(detail_svg, debug_dir / "detail.svg")
            (debug_dir / "trace.json").write_text(
                json.dumps(
                    {
                        "engine": args.engine,
                        "source_size": list(source_size),
                        "content_bbox": list(content),
                        "crop": [cx0, cy0, crop_w, crop_h],
                        "paths": len(d_paths),
                        "viewBox": view_box,
                    },
                    indent=2,
                    sort_keys=True,
                )
                + "\n",
                encoding="utf-8",
            )

        summary: dict[str, object] = {
            "input": str(input_path),
            "out": str(out_path),
            "source_size": list(source_size),
            "content_bbox": list(content),
            "crop": [cx0, cy0, crop_w, crop_h],
            "viewBox": view_box,
            "width": args.width,
            "scale": round(scale, 6),
            "paths": len(d_paths),
            "silhouette_paths": silhouette_paths,
            "detail_paths": detail_paths,
            "engine": args.engine,
        }
        return summary
    finally:
        shutil.rmtree(work, ignore_errors=True)


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Trace a product photo into a stroke-only wireframe SVG."
    )
    parser.add_argument("input", help="photo to trace (JPEG/PNG/WebP)")
    parser.add_argument("--out", default="design/out.svg", help="output SVG path")
    parser.add_argument("--width", type=int, default=260, help="viewBox width in px (default 260)")
    parser.add_argument(
        "--bg",
        default="auto",
        help="background colour: auto or #rrggbb (default auto)",
    )
    parser.add_argument(
        "--tol",
        type=float,
        default=0.10,
        help="normalised colour distance kept as foreground (default 0.10)",
    )
    parser.add_argument(
        "--blur",
        type=float,
        default=1.0,
        help="Gaussian blur radius before masking (default 1.0)",
    )
    parser.add_argument(
        "--largest",
        action=argparse.BooleanOptionalAction,
        default=True,
        help="keep only the largest foreground component (default on)",
    )
    parser.add_argument(
        "--pad",
        type=float,
        default=0.06,
        help="crop padding as a fraction of the content size (default 0.06)",
    )
    parser.add_argument(
        "--detail",
        type=float,
        default=0.92,
        help="Sobel percentile kept as detail lines (default 0.92)",
    )
    parser.add_argument(
        "--min-path-length",
        type=float,
        default=12.0,
        help="drop paths shorter than this many source pixels (default 12)",
    )
    parser.add_argument(
        "--erode",
        type=int,
        default=8,
        help="silhouette erosion radius before detail extraction (default 8)",
    )
    parser.add_argument(
        "--engine",
        choices=["potrace", "autotrace"],
        default="potrace",
        help="silhouette tracer (default potrace)",
    )
    parser.add_argument("--debug", action="store_true", help="write intermediate bitmaps")
    parser.add_argument("--json", action="store_true", help="print a JSON summary")
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        summary = trace(args)
    except TraceError as exc:
        print(f"trace: {exc}", file=sys.stderr)
        return 2
    if args.json:
        print(json.dumps(summary, indent=2, sort_keys=True))
    else:
        print(
            f"wrote {summary['out']} — {summary['paths']} paths, "
            f"viewBox {summary['viewBox']}"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
