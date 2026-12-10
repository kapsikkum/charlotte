//! Revocation lookup.

use semver::{BuildMetadata, Prerelease, Version, VersionReq};

use crate::index::{Index, Revocation};

/// Return the first revocation that covers `module_id` at `version`.
///
/// The version is a semver string from the index or from the installed module.
/// A malformed version never matches. A malformed range never matches either;
/// `verify_index` rejects malformed ranges, and the core is expected to
/// surface the broken index rather than guess a range.
pub fn is_revoked<'a>(index: &'a Index, module_id: &str, version: &str) -> Option<&'a Revocation> {
    let version = Version::parse(version).ok()?;
    index
        .revoked
        .iter()
        .find(|revocation| revocation.id == module_id && range_matches(&revocation.range, &version))
}

fn range_matches(range: &str, version: &Version) -> bool {
    let Ok(requirement) = VersionReq::parse(range) else {
        return false;
    };
    if range.contains('-') {
        requirement.matches(version)
    } else {
        // semver requirements without a prerelease never match a prerelease
        // version, so compare the release tuple: `0.2.0-rc` is covered by
        // `<0.2.1` and subject to revocation like `0.2.0`.
        let mut release = version.clone();
        release.pre = Prerelease::EMPTY;
        release.build = BuildMetadata::EMPTY;
        requirement.matches(&release)
    }
}
