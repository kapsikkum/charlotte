#!/usr/bin/env python3
"""Linker wrapper for the Arch build.

Arch rustc links with ld.lld, which searches static archives single-pass.
Native archives emitted by zstd-sys/ring-sys can sit before the rlibs that
reference them, leaving ZSTD_*/ring_core_* undefined. Opening a
--start-group right after -Wl,-Bstatic (and closing it at the end of the
command line) makes the linker rescan the archives until resolved.
"""
import os
import sys

args = sys.argv[1:]
out = []
for arg in args:
    out.append(arg)
    if arg == "-Wl,-Bstatic":
        out.append("-Wl,--start-group")
out.append("-Wl,--end-group")
print("WRAPARGS:start-group=%d end-group=%d nargs=%d" % (out.count("-Wl,--start-group"), out.count("-Wl,--end-group"), len(out)), file=sys.stderr)
os.execvp("cc", ["cc"] + out)
