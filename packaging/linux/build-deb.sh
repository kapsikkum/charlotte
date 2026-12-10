#!/usr/bin/env bash
# Build the Debian package for Charlotte from an existing binary.
#
# Stages the installed layout in a dpkg-deb build tree and, when dpkg-deb is
# available, packs charlotte_<version>_<arch>.deb from it. The hand-written
# control and maintainer scripts live in packaging/linux/deb/DEBIAN/; this
# script copies them into the stage and rewrites Version and Architecture.
#
# Layout (mirrors the tarball, installed):
#   usr/bin/charlotte
#   usr/lib/charlotte/modules/<id>/...
#   usr/lib/udev/rules.d/60-charlotte.rules
#   usr/share/applications/charlotte.desktop
#   usr/share/icons/hicolor/scalable/apps/charlotte.svg
#   usr/share/doc/charlotte/{README.md,changelog.Debian.gz,copyright}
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
usage: build-deb.sh [options]

  --bin <path>       Charlotte executable (default: target/release/charlotte)
  --out <dir>        artifact directory (default: dist)
  --version <v>      version string (default: 0.1.0)
  --arch <arch>      Debian architecture (default: amd64; x86_64 accepted)
  --modules <dir>    module source directory (default: modules)
  --include-mock     bundle modules/mock (developer builds only)
  --stage-only       stage the build tree but do not invoke dpkg-deb
  -h, --help         show this help

Produces, under <out>:
  charlotte-<v>-linux-<arch>/          staged dpkg-deb build tree
  charlotte_<v>_<arch>.deb             unless --stage-only
EOF
}

root=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)

bin=target/release/charlotte
out=dist
version=0.1.0
arch=amd64
modules=modules
include_mock=0
stage_only=0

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
	--arch)
		[ "$#" -ge 2 ] || die "--arch needs a value"
		arch=$2
		shift 2
		;;
	--arch=*)
		arch=${1#*=}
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
	--stage-only)
		stage_only=1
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
"" | *[!A-Za-z0-9.+-~]*) die "invalid version: '$version'" ;;
esac
case "$arch" in
x86_64) arch=amd64 ;;
amd64 | arm64 | armhf | i386) ;;
*) die "unsupported arch: '$arch' (expected amd64, arm64, armhf or i386)" ;;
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
debian_src=$root/packaging/linux/deb/DEBIAN
license_src=$root/LICENSE

[ -f "$bin" ] || die "binary not found: $bin (build it first or pass --bin)"
[ -d "$modules" ] || die "modules directory not found: $modules"
[ -f "$rules_src" ] || die "missing udev rule source: $rules_src"
[ -f "$desktop_src" ] || die "missing desktop entry source: $desktop_src"
[ -f "$logo_src" ] || die "missing logo source: $logo_src"
[ -f "$debian_src/control" ] || die "missing DEBIAN/control source: $debian_src/control"
command -v gzip >/dev/null 2>&1 || die "gzip not found"

stage=$out/charlotte-$version-linux-$arch
deb=$out/charlotte_${version}_${arch}.deb

mkdir -p "$out"

# Idempotent: rebuild the stage tree and the named .deb from scratch.
rm -rf -- "$stage"
rm -f -- "$deb"
mkdir -p -- \
	"$stage/DEBIAN" \
	"$stage/usr/bin" \
	"$stage/usr/lib/charlotte/modules" \
	"$stage/usr/lib/udev/rules.d" \
	"$stage/usr/share/applications" \
	"$stage/usr/share/doc/charlotte" \
	"$stage/usr/share/icons/hicolor/scalable/apps"

cp -- "$debian_src/control" "$stage/DEBIAN/control"
for script in postinst postrm; do
	[ -f "$debian_src/$script" ] || die "missing maintainer script: $debian_src/$script"
	cp -- "$debian_src/$script" "$stage/DEBIAN/$script"
	chmod 0755 -- "$stage/DEBIAN/$script"
done
(control=$stage/DEBIAN/control.tmp; \
	sed -e "s/^Version:.*/Version: $version/" \
	    -e "s/^Architecture:.*/Architecture: $arch/" \
	    "$stage/DEBIAN/control" >"$control" && \
	mv -- "$control" "$stage/DEBIAN/control")

install -Dm0755 -- "$bin" "$stage/usr/bin/charlotte"
install -Dm0644 -- "$desktop_src" "$stage/usr/share/applications/charlotte.desktop"
install -Dm0644 -- "$logo_src" "$stage/usr/share/icons/hicolor/scalable/apps/charlotte.svg"
install -Dm0644 -- "$rules_src" "$stage/usr/lib/udev/rules.d/60-charlotte.rules"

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
	cp -R -- "${dir%/}" "$stage/usr/lib/charlotte/modules/"
	[ "$id" = mock ] || found=$((found + 1))
done

if [ "$include_mock" -eq 0 ] && [ -e "$stage/usr/lib/charlotte/modules/mock" ]; then
	die "modules/mock was staged without --include-mock"
fi
if [ "$found" -eq 0 ]; then
	printf 'warn: no modules bundled\n' >&2
fi
rmdir -- "$stage/usr/lib/charlotte/modules" 2>/dev/null || true

cat >"$stage/usr/share/doc/charlotte/README.md" <<EOF
# Charlotte $version (Debian package)

Run \`charlotte\`. Bundled modules are in \`/usr/lib/charlotte/modules\`,
a system path Charlotte checks on Linux; user modules go in
\`\$XDG_DATA_HOME/charlotte/modules\` and win on id collisions.

Configuration: \`\$XDG_CONFIG_HOME/charlotte/config.toml\`
(\`~/.config/charlotte/config.toml\`). Data: \`\$XDG_DATA_HOME/charlotte\`.

HID access: the package installs \`60-charlotte.rules\` (uaccess for
Logitech 046d and Razer 1532) to \`/usr/lib/udev/rules.d/\` and its
maintainer scripts reload udev rules on install and removal.

Full details: docs/PACKAGING.md in the source repository.
EOF

{
	printf 'charlotte (%s) unstable; urgency=medium\n\n' "$version"
	printf '  * Charlotte %s.\n\n' "$version"
	printf ' -- Charlotte contributors <https://github.com/kapsikkum/charlotte>  %s\n' "$(date -R)"
} | gzip -n -c >"$stage/usr/share/doc/charlotte/changelog.Debian.gz"

if [ -f "$license_src" ]; then
	cp -- "$license_src" "$stage/usr/share/doc/charlotte/copyright"
else
	printf 'Charlotte\n\nMIT License. See the LICENSE file in the source repository.\n' \
		>"$stage/usr/share/doc/charlotte/copyright"
fi

printf 'stage:    %s\n' "$stage"

if [ "$stage_only" -eq 1 ]; then
	printf 'skip: --stage-only (dpkg-deb not invoked)\n'
	exit 0
fi

command -v dpkg-deb >/dev/null 2>&1 ||
	die "dpkg-deb not found (install dpkg-dev, or pass --stage-only); staged tree kept at $stage"

dpkg-deb --root-owner-group --build "$stage" "$deb"

printf 'artifact: %s\n' "$deb"
