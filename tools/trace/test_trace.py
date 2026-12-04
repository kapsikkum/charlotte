#!/usr/bin/env python3
"""Tests for tools/trace/trace.py.

Run inside the dev shell:

    nix develop -c python3 tools/trace/test_trace.py
"""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

HERE = Path(__file__).resolve().parent
TRACE = HERE / "trace.py"


def make_photo(path: Path) -> None:
    """A synthetic product-like photo: light body, shaded, dark controls."""
    width, height = 900, 640
    image = Image.new("RGB", (width, height), (246, 246, 244))
    draw = ImageDraw.Draw(image)

    body = (198, 201, 206)
    draw.rounded_rectangle((150, 110, 750, 540), radius=80, fill=body)

    # Soft vertical shading across the body, clipped by the body outline.
    mask = Image.new("L", (width, height), 0)
    ImageDraw.Draw(mask).rounded_rectangle((150, 110, 750, 540), radius=80, fill=255)
    gradient = np.linspace(228, 148, height, dtype=np.float32)
    shade = np.repeat(gradient[:, None], width, axis=1)
    shade_rgb = np.stack([shade * 0.99, shade, shade * 1.02], axis=2)
    shade_rgb = np.clip(shade_rgb, 0, 255).astype(np.uint8)
    image.paste(Image.fromarray(shade_rgb, "RGB"), (0, 0), mask)

    draw = ImageDraw.Draw(image)
    # Two dark shoulder buttons.
    draw.rounded_rectangle((265, 170, 405, 235), radius=16, fill=(64, 66, 72))
    draw.rounded_rectangle((455, 170, 595, 235), radius=16, fill=(64, 66, 72))
    # Scroll wheel: dark ring with a lighter centre.
    draw.ellipse((390, 285, 510, 405), fill=(86, 88, 94))
    draw.ellipse((420, 315, 480, 375), fill=(150, 152, 158))
    # A seam across the body.
    draw.line((205, 440, 695, 440), fill=(128, 130, 136), width=5)

    image = image.filter(ImageFilter.GaussianBlur(0.6))
    image.save(path)


class TraceTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.tmp = tempfile.TemporaryDirectory(prefix="charlotte-trace-test-")
        cls.root = Path(cls.tmp.name)
        cls.photo = cls.root / "synthetic-mouse.png"
        make_photo(cls.photo)

    @classmethod
    def tearDownClass(cls) -> None:
        cls.tmp.cleanup()

    def run_trace(self, out: Path, *extra: str) -> subprocess.CompletedProcess[str]:
        command = [sys.executable, str(TRACE), str(self.photo), "--out", str(out), *extra]
        result = subprocess.run(command, capture_output=True, text=True, check=False)
        self.assertEqual(
            result.returncode,
            0,
            f"trace failed\nstdout:\n{result.stdout}\nstderr:\n{result.stderr}",
        )
        return result

    def test_svg_contract(self) -> None:
        out = self.root / "contract.svg"
        result = self.run_trace(out, "--json", "--debug")
        summary = json.loads(result.stdout)
        self.assertGreaterEqual(summary["paths"], 1)
        self.assertIn("viewBox", summary)
        self.assertEqual(summary["source_size"], [900, 640])

        text = out.read_text(encoding="utf-8")
        root = ET.fromstring(text)
        self.assertTrue(root.tag.endswith("svg"))
        self.assertIn("viewBox", root.attrib)
        self.assertIn("currentColor", text)
        self.assertIn('fill="none"', text)
        self.assertNotIn('fill="#', text)
        self.assertNotIn("<text", text.lower())
        self.assertNotIn("<image", text.lower())
        self.assertGreaterEqual(len(list(root.iter("{http://www.w3.org/2000/svg}path"))), 1)
        self.assertEqual(len(list(root.iter("{http://www.w3.org/2000/svg}g"))), 1)

        debug = Path(str(out) + ".debug")
        self.assertTrue(debug.is_dir())
        self.assertTrue(any(debug.iterdir()), "debug directory is empty")

    def test_deterministic(self) -> None:
        first = self.root / "first.svg"
        second = self.root / "second.svg"
        self.run_trace(first)
        self.run_trace(second)
        self.assertEqual(first.read_bytes(), second.read_bytes())

    def test_min_path_length_drops_specks(self) -> None:
        all_paths = self.root / "all.svg"
        filtered = self.root / "filtered.svg"
        unfiltered = json.loads(self.run_trace(all_paths, "--json").stdout)
        result = self.run_trace(filtered, "--json", "--min-path-length", "400")
        summary = json.loads(result.stdout)
        self.assertGreaterEqual(summary["paths"], 1)
        self.assertLessEqual(summary["paths"], unfiltered["paths"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
