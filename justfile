# Run inside `nix develop`. These are plain commands, no nested shell.

default:
    @just --list

build:
    cargo build --workspace

test:
    cargo test --workspace

check:
    cargo clippy --workspace --all-targets -- -D warnings

fmt:
    cargo fmt --all

fmt-check:
    cargo fmt --all -- --check

build-modules:
    cargo build -p logitech-hidpp -p razer-laptop
    mkdir -p modules/logitech-hidpp/bin modules/razer-laptop/bin
    cp "${CARGO_TARGET_DIR:-target}/debug/logitech-hidpp" modules/logitech-hidpp/bin/
    cp "${CARGO_TARGET_DIR:-target}/debug/razer-laptop" modules/razer-laptop/bin/

dump:
    cargo run -p charlotte-app -- --dump

vm:
    cargo run -p charlotte-app -- --dump-vm

modules:
    cargo run -p charlotte-app -- --list-modules

probe path="":
    cargo run -p charlotte-app -- --probe {{path}}

trace in out="design/out.svg":
    python3 tools/trace/trace.py {{in}} --out {{out}}

repo-test:
    node --test tools/repo/test.mjs

index out="/tmp/charlotte-index.json":
    node tools/repo/build-index.mjs --modules-dir modules --out {{out}}

# Rebuild all device wireframes from photos (tools/wireframes/devices.toml).
wireframes *args:
    tools/wireframes/build.sh {{args}}
