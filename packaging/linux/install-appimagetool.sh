#!/usr/bin/env bash
# Download the pinned appimagetool release binary, verify its SHA-256, and
# install it to the destination path given as the first argument.
#
# CI calls this so `packaging/linux/package.sh` can build the AppImage
# instead of printing `skip: appimagetool not found`. The version and digest
# are pinned here together: bump both in the same commit, and update the
# digest from a fresh download of the new release asset.
#
# Usage: install-appimagetool.sh [destination]
#   destination   where to install (default: /usr/local/bin/appimagetool)
#
# Requires: bash, coreutils (install, mktemp, sha256sum), curl.
set -euo pipefail

die() {
	printf 'error: %s\n' "$*" >&2
	exit 1
}

usage() {
	cat <<'EOF'
usage: install-appimagetool.sh [destination]

Download appimagetool 1.9.1 (pinned), verify its SHA-256, and install it
to [destination] (default: /usr/local/bin/appimagetool). Needs write
permission on the destination directory; CI runs it under sudo.
EOF
}

version=1.9.1
sha256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
url=https://github.com/AppImage/appimagetool/releases/download/$version/appimagetool-x86_64.AppImage

dest=${1:-/usr/local/bin/appimagetool}
case "$dest" in
-h | --help)
	usage
	exit 0
	;;
-*) die "unknown argument: $dest (try --help)" ;;
esac
[ "$#" -le 1 ] || die "unexpected extra arguments (try --help)"

command -v curl >/dev/null 2>&1 || die "curl not found"
command -v sha256sum >/dev/null 2>&1 || die "sha256sum not found"
command -v install >/dev/null 2>&1 || die "install not found"

tmp=$(mktemp)
trap 'rm -f -- "$tmp"' EXIT

printf 'download: %s\n' "$url"
curl -fsSL --retry 3 -o "$tmp" "$url"

if ! printf '%s  %s\n' "$sha256" "$tmp" | sha256sum -c - >/dev/null; then
	die "sha256 mismatch for appimagetool $version (expected $sha256); refusing to install"
fi
printf 'verified: appimagetool %s sha256 %s\n' "$version" "$sha256"

mkdir -p -- "$(dirname -- "$dest")"
install -m 0755 -- "$tmp" "$dest"
printf 'installed: %s\n' "$dest"
