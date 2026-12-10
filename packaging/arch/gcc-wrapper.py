#!/usr/bin/env python3
"""Linker wrapper for the Arch build.

Arch rustc links with ld.lld, which searches static archives single-pass.
Native archives emitted by zstd-sys/ring-sys can sit before the rlibs that
reference them, leaving ZSTD_*/ring_core_* undefined. (A --start-group
inserted here does not survive Arch's gcc/collect2.) Instead, repeat the
-Wl,-Bstatic .. -Wl,-Bdynamic segment once at the end of the command line:
the second pass over the archives resolves whatever the first pass left
undefined, which is exactly the rescan --start-group would have done.
"""
import os
import sys

args = sys.argv[1:]
parts = []
for i, arg in enumerate(args):
    if "zstd" in arg.lower():
        parts.append("%d:%s" % (i, os.path.basename(arg)[:60]))
for special in ("-Wl,-Bstatic", "-Wl,-Bdynamic", "-o"):
    if special in args:
        parts.append("%s@%d" % (special, args.index(special)))
if len(args) > 300:
    print("ZSUMMARY:" + ";".join(parts), file=sys.stderr)
out = list(args)
try:
    start = args.index("-Wl,-Bstatic")
    end = args.index("-Wl,-Bdynamic", start)
    out += args[start:end]
except ValueError:
    pass
os.execvp("cc", ["cc"] + out)
