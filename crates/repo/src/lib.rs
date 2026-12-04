//! Charlotte module repository client: verification and installation only.
//!
//! This crate is deliberately inert. It performs no network access, spawns no
//! threads, and contains no `unsafe`. The core downloads bytes and passes them
//! here; this crate answers four questions:
//!
//! - Is this index signed by a key the core pinned? ([`verify_index`])
//! - Do these asset bytes match the index and carry a valid asset signature?
//!   ([`verify_asset`], [`verify_asset_signature`])
//! - Is this installed version revoked? ([`is_revoked`])
//! - Can this archive be installed safely? ([`install_archive`])
//!
//! Trust boundary: index bytes and archive bytes are untrusted. The pinned key
//! list, the stored `sequence`, and the destination directory come from the
//! core. A successful install means the archive was listed by a verified index,
//! matched its size/hash, and carried a valid asset signature, and contained no
//! traversal, links, or over-limit payload. It does not mean the module is safe
//! to run: modules are native code and the core still owns user consent.
//!
//! See `docs/REPO-CLIENT.md` for the check order and what the core still does.

#![forbid(unsafe_code)]

mod error;
mod index;
mod install;
mod revoke;
mod util;
mod verify;

pub use error::RepoError;
pub use index::{
    Asset, Core, Index, KeyEntry, ModuleEntry, Provenance, Repo, Revocation, Signature,
};
pub use install::{Installed, MAX_ENTRIES, MAX_TOTAL_UNCOMPRESSED, install_archive};
pub use revoke::is_revoked;
pub use util::{base64_encode, parse_rfc3339, sha256_hex};
pub use verify::{
    DetachedSig, MAX_ASSET_SIZE, PinnedKey, verify_asset, verify_asset_signature, verify_index,
};
