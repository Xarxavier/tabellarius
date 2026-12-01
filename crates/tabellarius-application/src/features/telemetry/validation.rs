//! Validation of incoming telemetry fields (no regex dependency).

pub const MAX_VERSION_LENGTH: usize = 64;
pub const MAX_OS_LENGTH: usize = 16;

fn numeric_identifier(part: &str) -> bool {
    !part.is_empty()
        && part.bytes().all(|b| b.is_ascii_digit())
        && (part == "0" || !part.starts_with('0'))
}

fn alnum_identifier(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Semantic Versioning 2.0.0 (`1.2.3`, `1.2.3-rc.1`, `1.2.3+build.5`).
pub fn is_semver(value: &str) -> bool {
    if value.is_empty() || value.len() > MAX_VERSION_LENGTH {
        return false;
    }
    let (rest, build) = match value.split_once('+') {
        Some((rest, build)) => (rest, Some(build)),
        None => (value, None),
    };
    if let Some(build) = build
        && !build.split('.').all(alnum_identifier)
    {
        return false;
    }
    let (core, pre) = match rest.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (rest, None),
    };
    if let Some(pre) = pre {
        let ok = pre.split('.').all(|p| {
            alnum_identifier(p) && (!p.bytes().all(|b| b.is_ascii_digit()) || numeric_identifier(p))
        });
        if !ok {
            return false;
        }
    }
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| numeric_identifier(p))
}

/// `^[a-z0-9_]{1,16}$`, like Rust's `std::env::consts::OS` values.
pub fn is_valid_os(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_OS_LENGTH
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_semver() {
        for v in [
            "0.1.0",
            "1.2.3",
            "10.20.30",
            "1.0.0-rc.1",
            "1.0.0-alpha-1.x",
            "1.0.0+build.5",
            "1.0.0-0.3.7+exp.sha.5114f85",
        ] {
            assert!(is_semver(v), "{v}");
        }
    }

    #[test]
    fn rejects_non_semver() {
        for v in [
            "",
            "1",
            "1.2",
            "1.2.3.1000",
            "01.2.3",
            "1.2.3-",
            "1.2.3-01",
            "1.2.3+",
            "v1.2.3",
            "1.2.3 ",
            "1.2.3-ä",
        ] {
            assert!(!is_semver(v), "{v}");
        }
        assert!(!is_semver(&format!("1.2.3-{}", "a".repeat(64))));
    }

    #[test]
    fn validates_os() {
        assert!(is_valid_os("windows"));
        assert!(is_valid_os("macos"));
        assert!(is_valid_os("linux_x86"));
        assert!(!is_valid_os(""));
        assert!(!is_valid_os("Windows"));
        assert!(!is_valid_os("win dows"));
        assert!(!is_valid_os("a_very_long_os_name"));
    }
}
