#!/usr/bin/env bash
# Rebuild every wireframe from devices.toml.
#
# For each [[device]]: flatten the photo onto white, trace it with
# tools/trace/trace.py, clean it with tools/wireframes/filter.py, and write
# the SVG into the module's wireframes directory. Afterwards the muted/accent
# copies used by the app and design/wireframes.html are regenerated, and the
# hand-drawn generic fallbacks are rewritten.
#
#   tools/wireframes/build.sh [--photos DIR] [--config FILE] [--only ID]... [--no-generic]
#
# Needs python3 (numpy, Pillow), ImageMagick, potrace and autotrace. If they are
# missing and nix is available the script re-runs itself inside a nix shell.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
CONFIG="$HERE/devices.toml"
PHOTOS=""
ONLY=()
GENERIC=1

usage() {
    sed -n '2,13p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

while [ $# -gt 0 ]; do
    case "$1" in
        --photos) PHOTOS="${2:?--photos needs a directory}"; shift 2 ;;
        --config) CONFIG="${2:?--config needs a file}"; shift 2 ;;
        --only) ONLY+=("${2:?--only needs a device id}"); shift 2 ;;
        --no-generic) GENERIC=0; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "build.sh: unknown argument $1" >&2; usage >&2; exit 2 ;;
    esac
done

magick_bin() {
    if command -v magick >/dev/null 2>&1; then echo magick
    elif command -v convert >/dev/null 2>&1; then echo convert
    fi
}

missing() {
    local gone=()
    python3 -c 'import numpy, PIL' >/dev/null 2>&1 || gone+=("python3 numpy/Pillow")
    [ -n "$(magick_bin)" ] || gone+=("imagemagick")
    command -v potrace >/dev/null 2>&1 || gone+=("potrace")
    command -v autotrace >/dev/null 2>&1 || gone+=("autotrace")
    printf '%s\n' "${gone[@]:-}"
}

if [ -n "$(missing)" ]; then
    if [ -z "${WIREFRAMES_IN_NIX:-}" ] && command -v nix >/dev/null 2>&1; then
        echo "build.sh: missing $(missing | paste -sd, -); re-running inside nix shell" >&2
        export WIREFRAMES_IN_NIX=1
        exec nix shell --impure --expr '
          let pkgs = (builtins.getFlake "nixpkgs").legacyPackages.${builtins.currentSystem};
          in pkgs.symlinkJoin {
            name = "wireframes-env";
            paths = [
              (pkgs.python3.withPackages (p: [ p.numpy p.pillow ]))
              pkgs.potrace pkgs.autotrace pkgs.imagemagick
            ];
          }' -c "${BASH_SOURCE[0]}" "$@"
    fi
    echo "build.sh: missing tools: $(missing | paste -sd, -)" >&2
    exit 1
fi

MAGICK="$(magick_bin)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

# id, app, photo, out, width, tol, blur, detail, min_path_length, erode,
# filter flags (tab separated, one device per line)
ROWS="$(python3 - "$CONFIG" "$PHOTOS" <<'PY'
import sys, tomllib
cfg = tomllib.load(open(sys.argv[1], "rb"))
photos = sys.argv[2] or cfg.get("photos_dir", "")
for d in cfg["device"]:
    photo = d["photo"]
    if not photo.startswith("/"):
        photo = f"{photos.rstrip('/')}/{photo}"
    row = [d["id"], d.get("app", ""), photo, d["out"], d["width"], d["tol"], d["blur"],
           d["detail"], d["min_path_length"], d["erode"],
           " ".join(f"--{k.replace('_', '-')} {v}" for k, v in d.get("filter", {}).items())]
    print("\t".join(str(v) for v in row))
PY
)"

wanted() {
    [ ${#ONLY[@]} -eq 0 ] && return 0
    local id
    for id in "${ONLY[@]}"; do [ "$id" = "$1" ] && return 0; done
    return 1
}

count_paths() { grep -o '<path ' "$1" | wc -l | tr -d ' '; }

built=0
while IFS=$'\t' read -r id app photo out width tol blur detail minlen erode fflags; do
    [ -n "$id" ] || continue
    wanted "$id" || continue
    if [ ! -f "$photo" ]; then
        echo "build.sh: $id: photo not found: $photo (use --photos DIR)" >&2
        exit 1
    fi
    echo "== $id"
    "$MAGICK" "$photo" -background white -flatten "$TMP/$id.jpg"
    python3 "$ROOT/tools/trace/trace.py" "$TMP/$id.jpg" --out "$TMP/$id.svg" \
        --width "$width" --tol "$tol" --blur "$blur" --detail "$detail" \
        --min-path-length "$minlen" --erode "$erode" >/dev/null
    # shellcheck disable=SC2086
    python3 "$HERE/filter.py" "$TMP/$id.svg" -o "$ROOT/$out" $fflags
    echo "   traced $(count_paths "$TMP/$id.svg") paths, kept $(count_paths "$ROOT/$out") -> $out"
    if [ -n "$app" ]; then
        dest="$ROOT/crates/app/ui/wireframes"
        sed 's/currentColor/#6B7480/' "$ROOT/$out" > "$dest/$app-muted.svg"
        sed 's/currentColor/#D9A441/' "$ROOT/$out" > "$dest/$app-accent.svg"
    fi
    built=$((built + 1))
done <<< "$ROWS"

if [ "$built" -eq 0 ]; then
    echo "build.sh: no device matched" >&2
    exit 1
fi

if [ "$GENERIC" -eq 1 ] && [ ${#ONLY[@]} -eq 0 ]; then
    python3 "$HERE/generic.py"
    dest="$ROOT/crates/app/ui/wireframes"
    for pair in \
        "razer-laptop/wireframes/generic/laptop.svg:generic-laptop" \
        "logitech-hidpp/wireframes/generic/keyboard.svg:generic-keyboard" \
        "logitech-hidpp/wireframes/generic/mouse.svg:generic-mouse" \
        "logitech-hidpp/wireframes/generic/headset.svg:generic-headset"; do
        src="$ROOT/modules/${pair%%:*}"
        name="${pair##*:}"
        sed 's/currentColor/#6B7480/' "$src" > "$dest/$name-muted.svg"
        sed 's/currentColor/#D9A441/' "$src" > "$dest/$name-accent.svg"
    done
fi

python3 "$HERE/sheet.py"
echo "built $built device(s)"
