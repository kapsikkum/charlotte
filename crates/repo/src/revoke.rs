//! Revocation lookup.

use semver::{Version, VersionReq};

use crate::index::{Index, Revocation};

/// Return the first revocation that covers `module_id` at `version`.
///
/// The version is a semver string from the index or from the installed module.
/// A malformed version never matches. A malformed range never matches either;
/// the schema should have rejected it earlier, and the core is expected to
/// surface the broken index rather than guess a range.
pub fn is_revoked<'a>(
    index: &'a Index,
    module_id: &str,
    version: &str,
) -> Option<&'a Revocation> {
    let version = Version::parse(version).ok()?;
    index
        .revoked
        .iter()
        .find(|revocation| revocation.id == module_id && range_matches(&revocation.range, &version))
}

fn range_matches(range: &str, version: &Version) -> bool {
    VersionReq::parse(range)
        .map(|requirement| requirement.matches(version))
        .unwrap_or(false)
}
