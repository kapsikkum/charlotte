#!/usr/bin/env python3
"""Linker wrapper for the Arch build.

Arch rustc links with ld.lld (single-pass archive search) through gcc, whose
collect2 does not preserve -Wl,--start-group/--whole-archive inserted here.
zstd-sys bundles libzstd.a inside its rlib, and lld misses the object
defining ZSTD_decompressStream, leaving an undefined symbol.

So this wrapper bypasses gcc/collect2: it translates the gcc-style argv
rustc passes (strip -Wl, prefixes, drop -m64/-nodefaultlibs/-fuse-ld=*),
injects the crt objects gcc would have added, whole-archives the zstd-sys
rlib (whose bundled members must all be linked regardless of search
order), appends the usual system libraries, and execs ld.lld directly.
"""
import os
import subprocess
import sys


def crt_files():
    names = ["crt1.o", "crti.o", "crtbeginS.o", "crtendS.o", "crtn.o"]
    paths = []
    for name in names:
        out = subprocess.run(
            ["cc", "-print-file-name=" + name],
            capture_output=True, text=True, check=False,
        ).stdout.strip()
        if out and out != name and os.path.exists(out):
            paths.append(out)
    return paths


def main():
    args = sys.argv[1:]
    # Only the final `charlotte` binary link needs the direct-lld path
    # (it is the only link pulling in zstd/ring via charlotte-core).
    # Build scripts and module binaries keep the normal gcc driver:
    # our crt injection makes host build-script binaries segfault on Arch.
    output = None
    for i, arg in enumerate(args):
        if arg == "-o" and i + 1 < len(args):
            output = os.path.basename(args[i + 1])
            break
    if output != "charlotte":
        os.execvp("cc", ["cc"] + args)
    crt = crt_files()
    head = crt[:3]  # crt1, crti, crtbeginS (before user objects)
    if "-shared" in args:
        # Shared libs (proc-macro .so) must not include crt1.o/_start.
        head = [p for p in head if os.path.basename(p) != "crt1.o"]
    tail_crt = crt[3:]  # crtendS, crtn (after user objects)
    out = ["-m", "elf_x86_64"] + head
    search_dirs = []
    i = 0
    while i < len(args):
        arg = args[i]
        i += 1
        if arg in ("-m64", "-nodefaultlibs", "-lgcc_s") or arg.startswith("-fuse-ld=") or arg.startswith("-B/"):
            continue
        if arg.startswith("-Wl,"):
            # --gc-sections discards the cpu_intel section despite it being
            # referenced (Arch ld.lld); linking without GC keeps it.
            out += [p for p in arg[4:].split(",") if p != "--gc-sections"]
            continue
        if arg == "--gc-sections":
            continue
        if arg == "-L" and i < len(args):
            search_dirs.append(args[i])
            out += [arg, args[i]]
            i += 1
            continue
        if arg.startswith("-L"):
            search_dirs.append(arg[2:])
            out.append(arg)
            continue
        out.append(arg)
    # ring's C archive rides inside the libring rlib bundle, but Arch's
    # ld.lld misses the cpu_intel member (OPENSSL_cpuid_setup) even when
    # the rlib and the .a are whole-archived, and even linked directly at
    # the end. Extract that member object and insert it right after the
    # crt head (early); --allow-multiple-definition guards against the
    # bundle copy.
    extracted_objs = []
    for directory in search_dirs:
        try:
            names = os.listdir(directory)
        except OSError:
            continue
        for name in sorted(names):
            if name.startswith("libring_core_") and name.endswith(".a") and "__test" not in name:
                archive = os.path.join(directory, name)
                listing = subprocess.run(
                    ["ar", "t", archive], capture_output=True, text=True, check=False
                ).stdout
                for member in listing.splitlines():
                    if "cpu_intel" in member and member.endswith(".o"):
                        tmpdir = subprocess.run(
                            ["mktemp", "-d"], capture_output=True, text=True, check=False
                        ).stdout.strip()
                        if tmpdir:
                            subprocess.run(
                                ["ar", "x", archive, member],
                                cwd=tmpdir, capture_output=True, check=False,
                            )
                            extracted = os.path.join(tmpdir, member)
                            if os.path.exists(extracted):
                                # The definition is GLOBAL HIDDEN; Arch's
                                # ld.lld will not bind it to the reference.
                                # Globalize it on our extracted copy.
                                oc = subprocess.run(
                                    ["objcopy",
                                     "--globalize-symbol=ring_core_0_17_14__OPENSSL_cpuid_setup",
                                     extracted],
                                    capture_output=True, text=True, check=False,
                                )
                                print(
                                    "WRAPOC:rc=%d err=%s"
                                    % (oc.returncode, (oc.stderr or "").strip().splitlines()[0][:120] if oc.stderr.strip() else "-"),
                                    file=sys.stderr,
                                )
                                extracted_objs.append(extracted)
    if extracted_objs:
        out[2 + len(head):2 + len(head)] = ["--allow-multiple-definition"] + extracted_objs
    def print_file_name(name):
        found = subprocess.run(
            ["cc", "-print-file-name=" + name],
            capture_output=True, text=True, check=False,
        ).stdout.strip()
        return found if found and os.path.exists(found) else None

    gcc_s_file = print_file_name("libgcc_s.so.1")
    gcc_s = gcc_s_file or "-lgcc_s"
    # Must precede rustc's own -lgcc_s/-lc tokens in the argv. libgcc.a and
    # libgcc_s.so.1 live in different dirs (version subdir vs top lib dir).
    pos = 2 if out[:2] == ["-m", "elf_x86_64"] else 0
    extra_dirs = []
    for candidate in (print_file_name("libgcc.a"), gcc_s_file):
        if candidate:
            directory = os.path.dirname(candidate)
            if directory not in extra_dirs:
                extra_dirs.append(directory)
    for directory in reversed(extra_dirs):
        out.insert(pos, "-L" + directory)
    out += ["--no-as-needed", "-lgcc", gcc_s, "-lc", "-lm",
            "-lpthread", "-ldl", "-lutil", "-u", "ZSTD_decompressStream",
            "-u", "ring_core_0_17_14__OPENSSL_cpuid_setup"]
    out += tail_crt
    try:
        ver = subprocess.run(
            ["ld.bfd", "--version"], capture_output=True, text=True, check=False
        ).stdout.strip().splitlines()
    except OSError:
        ver = []
    vis = "-"
    if extracted_objs:
        probe = subprocess.run(
            ["nm", extracted_objs[0]], capture_output=True, text=True, check=False
        ).stdout
        hits = [ln.strip()[:100] for ln in probe.splitlines() if "cpuid" in ln.lower()]
        vis = "|".join(hits[:3]) if hits else "-"
    idxs = [i for i, p in enumerate(out) if p in extracted_objs]
    print(
        "WRAPDIAG:ver=%s idx=%s vis=%s outlen=%d"
        % (ver[0][:70] if ver else "?", idxs, vis, len(out)),
        file=sys.stderr,
    )
    os.execvp("ld.bfd", ["ld.bfd"] + out)


if __name__ == "__main__":
    main()
