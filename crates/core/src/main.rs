//! Thin binary wrapper around [`charlotte_core::run`].
//!
//! The shipped executable is `charlotte` from `charlotte-app`; this target keeps
//! the CLI crate runnable on its own during development.

fn main() {
    std::process::exit(charlotte_core::run(std::env::args().skip(1)));
}
