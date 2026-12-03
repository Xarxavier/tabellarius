//! Which published version counts as an update (SemVer 2.0 precedence).

use std::cmp::Ordering;

use semver::Version;

/// True when `candidate` is newer than `current` and worth offering.
///
/// Versions compare by SemVer precedence (numerically, so 0.10.0 > 0.9.0; build metadata
/// ignored). A pre-release is offered only to someone already running a pre-release: a stable
/// install never moves to a preview by itself. Anything that does not parse is never an update.
pub fn is_update(current: &str, candidate: &str) -> bool {
    let (Ok(current), Ok(candidate)) = (Version::parse(current), Version::parse(candidate)) else {
        return false;
    };
    if !candidate.pre.is_empty() && current.pre.is_empty() {
        return false;
    }
    candidate.cmp_precedence(&current) == Ordering::Greater
}

#[cfg(test)]
mod tests {
    use super::is_update;

    #[test]
    fn compares_numerically_not_as_text() {
        assert!(is_update("0.9.0", "0.10.0"));
        assert!(!is_update("0.10.0", "0.9.0"));
        assert!(is_update("0.2.2", "0.3.0"));
        assert!(is_update("1.9.9", "2.0.0"));
        assert!(is_update("0.3.0", "0.3.1"));
    }

    #[test]
    fn the_same_or_an_older_version_is_not_an_update() {
        assert!(!is_update("0.3.0", "0.3.0"));
        assert!(!is_update("0.3.0", "0.2.9"));
        assert!(
            !is_update("0.3.0", "0.3.0+build.7"),
            "build metadata is ignored"
        );
    }

    #[test]
    fn pre_releases_only_for_pre_release_installs() {
        assert!(!is_update("0.3.0", "0.4.0-beta.1"));
        assert!(is_update("0.4.0-beta.1", "0.4.0-beta.2"));
        assert!(is_update("0.4.0-beta.2", "0.4.0"));
        assert!(is_update("0.4.0-alpha", "0.4.0-beta"));
        assert!(
            is_update("0.4.0-beta.2", "0.4.0-beta.10"),
            "numeric identifiers compare as numbers"
        );
        assert!(!is_update("0.4.0", "0.4.0-rc.1"));
    }

    #[test]
    fn unparsable_versions_are_never_updates() {
        for bad in [
            "",
            "1",
            "1.2",
            "v1.2.3",
            "1.2.3.beta",
            "01.2.3",
            "latest",
            "1.2.3 ",
        ] {
            assert!(!is_update("0.3.0", bad), "{bad}");
            assert!(!is_update(bad, "9.9.9"), "{bad}");
        }
    }
}
