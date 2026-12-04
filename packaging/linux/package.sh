#!/usr/bin/env bash
# Build the portable Linux artifacts for Charlotte from an existing binary.
#
# Requires: bash, coreutils (cp, install, ln, mkdir, rm, sha256sum), tar with
# zstd support, zstd. appimagetool is optional.
#
# The script does not build anything and never touches the network. All paths
# are resolved against the repository root unless given as absolute paths.
set -euo pipefail

die() {
	printf 'error: %s\n' "$*" >&2
	exit 1
}

usage() {
	cat <<'EOF'
usage: package.sh [options]

  --bin <path>       Charlotte executable (default: target/release/charlotte)
  --out <dir>        artifact directory (default: dist)
  --version <v>      version string (default: 0.1.0)
  --modules <dir>    module source directory (default: modules)
  --include-mock     bundle modules/mock (developer builds only)
  -h, --help         show this help

Produces, under <out>:
  charlotte-<v>-linux-x86_64/           staged tree
  charlotte-<v>-linux-x86_64.tar.zst    tarball
  sha256sums.txt                        checksums of the artifacts
  Charlotte-<v>-x86_64.AppImage         when appimagetool is on PATH
EOF
}

root=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)

bin=target/release/charlotte
out=dist
version=0.1.0
modules=modules
include_mock=0

while [ "$#" -gt 0 ]; do
	case "$1" in
	--bin)
		[ "$#" -ge 2 ] || die "--bin needs a value"
		bin=$2
		shift 2
		;;
	--bin=*)
		bin=${1#*=}
		shift
		;;
	--out)
		[ "$#" -ge 2 ] || die "--out needs a value"
		out=$2
		shift 2
		;;
	--out=*)
		out=${1#*=}
		shift
		;;
	--version)
		[ "$#" -ge 2 ] || die "--version needs a value"
		version=$2
		shift 2
		;;
	--version=*)
		version=${1#*=}
		shift
		;;
	--modules)
		[ "$#" -ge 2 ] || die "--modules needs a value"
		modules=$2
		shift 2
		;;
	--modules=*)
		modules=${1#*=}
		shift
		;;
	--include-mock)
		include_mock=1
		shift
		;;
	-h | --help)
		usage
		exit 0
		;;
	*)
		die "unknown argument: $1 (try --help)"
		;;
	esac
done

case "$version" in
"" | */* | *' '* | .) die "invalid version: '$version'" ;;
esac

# Relative defaults are relative to the repository root.
abspath() {
	case "$1" in
	/*) printf '%s\n' "$1" ;;
	*) printf '%s/%s\n' "$root" "$1" ;;
	esac
}

bin=$(abspath "$bin")
out=$(abspath "$out")
modules=$(abspath "$modules")
rules_src=$root/packaging/linux/60-charlotte.rules
desktop_src=$root/packaging/linux/charlotte.desktop
logo_src=$root/design/logo.svg

[ -f "$bin" ] || die "binary not found: $bin (build it first or pass --bin)"
[ -d "$modules" ] || die "modules directory not found: $modules"
[ -f "$rules_src" ] || die "missing udev rule source: $rules_src"
[ -f "$desktop_src" ] || die "missing desktop entry source: $desktop_src"
[ -f "$logo_src" ] || die "missing logo source: $logo_src"
command -v tar >/dev/null 2>&1 || die "tar not found"
command -v zstd >/dev/null 2>&1 || die "zstd not found (tar --zstd needs it)"
command -v sha256sum >/dev/null 2>&1 || die "sha256sum not found"

name=charlotte-$version-linux-x86_64
stage=$out/$name
tarball=$out/$name.tar.zst
appimage=$out/Charlotte-$version-x86_64.AppImage

mkdir -p "$out"

# Idempotent: rebuild the stage directory and named artifacts from scratch.
rm -rf -- "$stage" "$out/Charlotte.AppDir"
rm -f -- "$tarball" "$appimage" "$out/sha256sums.txt"
mkdir -p -- "$stage/modules"

cp -- "$bin" "$stage/charlotte"
chmod 0755 -- "$stage/charlotte"
cp -- "$rules_src" "$stage/60-charlotte.rules"
cp -- "$desktop_src" "$stage/charlotte.desktop"
cp -- "$logo_src" "$stage/charlotte.svg"
printf '%s\n' "$version" >"$stage/VERSION"

# Bundle only real modules: a directory counts only when it has module.toml.
# modules/mock is the test fixture and never ships unless --include-mock.
found=0
for dir in "$modules"/*/; do
	[ -d "$dir" ] || continue
	[ -f "${dir}module.toml" ] || continue
	id=${dir%/}
	id=${id##*/}
	if [ "$id" = mock ] && [ "$include_mock" -eq 0 ]; then
		printf 'skip: modules/mock (developer module; pass --include-mock to bundle)\n' >&2
		continue
	fi
	cp -R -- "${dir%/}" "$stage/modules/"
	[ "$id" = mock ] || found=$((found + 1))
done

if [ "$include_mock" -eq 0 ] && [ -e "$stage/modules/mock" ]; then
	die "modules/mock was staged without --include-mock"
fi
if [ "$found" -eq 0 ]; then
	printf 'warn: no modules bundled\n' >&2
fi

cat >"$stage/README.md" <<EOF
# Charlotte $version (Linux x86_64, portable)

This directory is a self-contained Charlotte build. Nothing is installed.

Run:

    ./charlotte --modules ./modules

Modules are bundled in \`modules/\`. Charlotte also reads
\`\$XDG_DATA_HOME/charlotte/modules\` (usually \`~/.local/share/charlotte/modules\`)
and \`CHARLOTTE_MODULE_PATH\`; later paths win when ids collide.

Configuration: \`\$XDG_CONFIG_HOME/charlotte/config.toml\`
(\`~/.config/charlotte/config.toml\`).
Data: \`\$XDG_DATA_HOME/charlotte\`. Cache: \`\$XDG_CACHE_HOME/charlotte\`.
State and logs: \`\$XDG_STATE_HOME/charlotte\`.

HID access needs udev rule \`60-charlotte.rules\`. With no package manager,
install it yourself:

    sudo install -m 0644 60-charlotte.rules /etc/udev/rules.d/60-charlotte.rules
    sudo udevadm control --reload-rules && sudo udevadm trigger

Verify the download with \`sha256sum -c sha256sums.txt\`.

Full details: docs/PACKAGING.md in the source repository.
EOF

tar --zstd -cf "$tarball" -C "$out" "$name"

if command -v appimagetool >/dev/null 2>&1; then
	appdir=$out/Charlotte.AppDir
	mkdir -p -- \
		"$appdir/usr/bin" \
		"$appdir/usr/lib/charlotte" \
		"$appdir/usr/share/applications" \
		"$appdir/usr/share/icons/hicolor/scalable/apps"
	cp -- "$bin" "$appdir/usr/bin/charlotte"
	chmod 0755 -- "$appdir/usr/bin/charlotte"
	cp -R -- "$stage/modules" "$appdir/usr/lib/charlotte/modules"
	cp -- "$desktop_src" "$appdir/usr/share/applications/charlotte.desktop"
	cp -- "$logo_src" "$appdir/usr/share/icons/hicolor/scalable/apps/charlotte.svg"
	ln -s -- usr/share/applications/charlotte.desktop "$appdir/charlotte.desktop"
	ln -s -- usr/share/icons/hicolor/scalable/apps/charlotte.svg "$appdir/charlotte.svg"

	cat >"$appdir/AppRun" <<'EOF'
#!/bin/sh
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
export CHARLOTTE_MODULE_PATH="$here/usr/lib/charlotte/modules${CHARLOTTE_MODULE_PATH:+:$CHARLOTTE_MODULE_PATH}"
exec "$here/usr/bin/charlotte" "$@"
EOF
	chmod 0755 -- "$appdir/AppRun"

	ARCH=x86_64 appimagetool "$appdir" "$appimage"
else
	printf 'skip: appimagetool not found\n'
fi

# Checksums last so every artifact produced by this run is covered.
(
	cd "$out"
	sha256sum "$(basename "$tarball")" >sha256sums.txt
	if [ -f "$appimage" ]; then
		sha256sum "$(basename "$appimage")" >>sha256sums.txt
	fi
)

printf 'stage:    %s\n' "$stage"
printf 'artifact: %s\n' "$tarball"
if [ -f "$appimage" ]; then
	printf 'artifact: %s\n' "$appimage"
fi
printf 'artifact: %s\n' "$out/sha256sums.txt"
