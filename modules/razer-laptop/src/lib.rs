//! Charlotte module for Razer Blade laptops.
//!
//! This crate is a thin adapter: the HID protocol and the per-model descriptor
//! table live in [`librazer`], and this module only maps them onto the Charlotte
//! module protocol v1 (panels, settings, state, events). See `CLEANROOM.md` and
//! `../../docs/RAZER-MODULE.md`.

pub mod caps;
pub mod ec;
pub mod module;
pub mod protocol;
pub mod state;

#[cfg(test)]
mod test_support;
