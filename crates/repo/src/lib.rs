//! Charlotte module repository client: verification, installation, and an
//! injectable-transport network client.
//!
//! The verifier half is inert (no network, no threads, no `unsafe`): it
//! answers four questions about bytes the caller supplies:
//!
//! - Is this index signed by a key the core pinned? ([`verify_index`])
//! - Do these asset bytes match the index and carry a valid asset signature?
//!   ([`verify_asset`], [`verify_asset_signature`])
//! - Is this installed version revoked? ([`is_revoked`])
//! - Can this archive be installed safely? ([`install_archive`])
//!
//! The network half ([`RepoClient`]) performs blocking HTTPS GETs only
//! through a [`Transport`] trait — scripted in tests, `ureq`+rustls in
//! production ([`UreqTransport`]) — and owns URL policy (https-only, mirror
//! allowlist, bounded bodies, vetted redirects), ETag/304 handling, key
//! pinning with fingerprint confirmation ([`PinStore`]), and the persisted
//! last-verified `sequence` / last-good index ([`RepoCacheStore`]).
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

mod client;
mod error;
mod index;
mod install;
mod net;
mod pin;
mod revoke;
mod state;
mod util;
mod verify;

pub use client::{
    ClientError, DEFAULT_MAX_REDIRECTS, DEFAULT_TIMEOUT, IndexOutcome, MAX_INDEX_BYTES,
    MAX_SIG_BYTES, RepoClient, current_os_arch, select_asset,
};
pub use error::RepoError;
pub use index::{
    Asset, Core, Index, KeyEntry, ModuleEntry, Provenance, Repo, Revocation, Signature,
};
pub use install::{Installed, MAX_ENTRIES, MAX_TOTAL_UNCOMPRESSED, install_archive};
pub use net::{
    HttpRequest, HttpResponse, NetError, Transport, UreqTransport, fetch_get, https_host,
};
pub use pin::{OFFICIAL_KEYS, PinStore, fingerprint, official_keys_for};
pub use revoke::is_revoked;
pub use state::{CachedIndex, RepoCacheEntry, RepoCacheStore};
pub use util::{base64_encode, parse_rfc3339, sha256_hex};
pub use verify::{
    DetachedSig, MAX_ASSET_SIZE, PinnedKey, verify_asset, verify_asset_signature, verify_index,
};
