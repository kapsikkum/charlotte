#!/usr/bin/env python3
"""Linker wrapper for the Arch build.

zstd-sys bundles libzstd.a inside its rlib. Arch rustc links with ld.lld,
which does not pull the archive member defining ZSTD_decompressStream
(somehow only that one object is missed; all other ZSTD_* resolve), leaving
an undefined symbol at the charlotte-app link. --whole-archive on the
zstd-sys rlib forces every bundled member in, regardless of search order.
"""
import os
import sys

args = sys.argv[1:]
out = []
for arg in args:
    base = os.path.basename(arg)
    if base.startswith("libzstd_sys-") and base.endswith(".rlib"):
        out += ["-Wl,--whole-archive", arg, "-Wl,--no-whole-archive"]
    else:
        out.append(arg)
os.execvp("cc", ["cc"] + out)
