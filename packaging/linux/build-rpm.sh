#!/usr/bin/env bash
# Build the RPM for Charlotte from an existing binary.
#
# Stages a source tarball (charlotte-<version>.tar.gz holding the binary,
# desktop entry, icon, udev rule, README, LICENSE and modules/) and runs
# rpmbuild -bb on a copy of packaging/linux/charlotte.spec. The spec's
# %install section lays the files out as an installed package; library
# requirements are generated automatically from the ELF binary.
#
# The script does not build anything and never touches the network. All paths
# are resolved against the repository root unless given as absolute paths.
# On failure or with --stage-only the rpmbuild work directory is kept and
# its path printed, so the staged tarball and spec copy can be inspected.
set -euo pipefail

work=
keep_work=0

die() {
	printf 'error: %s\n' "$*" >&2
	[ -n "$work" ] && keep_work=1
	exit 1
}

cleanup() {
	if [ "$keep_work" -eq 1 ] && [ -n "$work" ]; then
		printf 'workdir kept: %s\n' "$work" >&2
	else
		[ -n "$work" ] && rm -rf -- "$work"
	fi
}
trap cleanup EXIT

usage() {
	cat <<'EOF'
usage: build-rpm.sh [options]

  --bin <path>       Charlotte executable (default: target/release/charlotte)
  --out <dir>        artifact directory (default: dist)
  --version <v>      version string (default: 0.1.0)
  --modules <dir>    module source directory (default: modules)
  --include-mock     bundle modules/mock (developer builds only)
  --stage-only       stage the tarball and spec copy, do not invoke rpmbuild
  -h, --help         show this help

Produces, under <out>:
  charlotte-<v>-1.x86_64.rpm            unless --stage-only
EOF
}

root=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)

bin=target/release/charlotte
out=dist
version=0.1.0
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

# An RPM Version may not contain '-' (that separates Version from Release).
case "$version" in
"" | *[!A-Za-z0-9.+_]*) die "invalid version: '$version' (RPM versions allow letters, digits, '.', '+' and '_')" ;;
esac

host_arch=$(uname -m)
if [ "$host_arch" != x86_64 ]; then
	printf 'warn: host arch is %s; charlotte.spec is pinned to BuildArch x86_64 (stage an x86_64 binary)\n' "$host_arch" >&2
fi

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
spec_src=$root/packaging/linux/charlotte.spec
license_src=$root/LICENSE

[ -f "$bin" ] || die "binary not found: $bin (build it first or pass --bin)"
[ -d "$modules" ] || die "modules directory not found: $modules"
[ -f "$rules_src" ] || die "missing udev rule source: $rules_src"
[ -f "$desktop_src" ] || die "missing desktop entry source: $desktop_src"
[ -f "$logo_src" ] || die "missing logo source: $logo_src"
[ -f "$spec_src" ] || die "missing spec source: $spec_src"
[ -f "$license_src" ] || die "missing LICENSE source: $license_src (the spec lists it via %license)"
command -v tar >/dev/null 2>&1 || die "tar not found"
command -v gzip >/dev/null 2>&1 || die "gzip not found"

mkdir -p "$out"

work=$(mktemp -d)
mkdir -p -- "$work/SOURCES" "$work/SPECS" "$work/BUILD" "$work/BUILDROOT" "$work/RPMS" "$work/SRPMS"
mkdir -p -- "$work/src/charlotte-$version/modules"

src=$work/src/charlotte-$version
install -Dm0755 -- "$bin" "$src/charlotte"
install -Dm0644 -- "$desktop_src" "$src/charlotte.desktop"
install -Dm0644 -- "$logo_src" "$src/charlotte.svg"
install -Dm0644 -- "$rules_src" "$src/60-charlotte.rules"
install -Dm0644 -- "$license_src" "$src/LICENSE"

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
	cp -R -- "${dir%/}" "$src/modules/"
	[ "$id" = mock ] || found=$((found + 1))
done

if [ "$include_mock" -eq 0 ] && [ -e "$src/modules/mock" ]; then
	die "modules/mock was staged without --include-mock"
fi
if [ "$found" -eq 0 ]; then
	printf 'warn: no modules bundled\n' >&2
fi

cat >"$src/README.md" <<EOF
# Charlotte $version (RPM package)

Run \`charlotte\`. Bundled modules are in \`/usr/lib/charlotte/modules\`
(literally, also on Fedora where \`%{_libdir}\` is \`/usr/lib64\`:
Charlotte only searches \`/usr/lib\` and \`/usr/local/lib\`); user modules go in
\`\$XDG_DATA_HOME/charlotte/modules\` and win on id collisions.

Configuration: \`\$XDG_CONFIG_HOME/charlotte/config.toml\`
(\`~/.config/charlotte/config.toml\`). Data: \`\$XDG_DATA_HOME/charlotte\`.

HID access: the package installs \`60-charlotte.rules\` (uaccess for
Logitech 046d and Razer 1532) to \`/usr/lib/udev/rules.d/\` and its
scriptlets reload udev rules on install and removal.

Full details: docs/PACKAGING.md in the source repository.
EOF

tar -czf "$work/SOURCES/charlotte-$version.tar.gz" -C "$work/src" "charlotte-$version"

cp -- "$spec_src" "$work/SPECS/charlotte.spec"
if [ "$version" != 0.1.0 ]; then
	spec_tmp=$work/SPECS/charlotte.spec.tmp
	sed "s/^Version:.*/Version:        $version/" "$work/SPECS/charlotte.spec" >"$spec_tmp"
	mv -- "$spec_tmp" "$work/SPECS/charlotte.spec"
fi

printf 'stage:    %s\n' "$work/SOURCES/charlotte-$version.tar.gz"
printf 'spec:     %s\n' "$work/SPECS/charlotte.spec"

if [ "$stage_only" -eq 1 ]; then
	keep_work=1
	printf 'skip: --stage-only (rpmbuild not invoked)\n'
	exit 0
fi

command -v rpmbuild >/dev/null 2>&1 ||
	die "rpmbuild not found (install rpm-build, or pass --stage-only)"

rpmbuild --define "_topdir $work" -bb "$work/SPECS/charlotte.spec"

built=$(find "$work/RPMS" -name 'charlotte-*.rpm' -type f | head -n 1)
[ -n "$built" ] || die "rpmbuild produced no .rpm under $work/RPMS"
cp -- "$built" "$out/"
printf 'artifact: %s\n' "$out/$(basename -- "$built")"
