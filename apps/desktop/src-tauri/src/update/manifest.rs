//! `desktop.json`, the build manifest the website publishes next to the portable zip
//! (`scripts/package-desktop.ps1`): `{ "version", "file", "sha256", "size", "date" }`.
//!
//! Parsed with the same rules as `/install.ps1`, and stricter: the file name must be exactly
//! `tabellarius-<version>-win-x64.zip` for the manifest's `version` (so it cannot point anywhere
//! but next to the manifest, nor at another build),
//! the SHA-256 64 hex digits and the size a positive integer. Anything else is refused.

use serde_json::Value;
use url::Url;

use super::error::{UpdateError, codes};

/// Largest manifest read (it is about 200 bytes).
pub const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
/// Largest zip accepted (the portable build is a few tens of MB).
pub const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    pub file: String,
    /// Lowercase hex.
    pub sha256: String,
    pub size: u64,
}

fn malformed(what: &str) -> UpdateError {
    UpdateError::new(codes::MALFORMED, format!("desktop.json: {what}"))
}

fn text<'a>(json: &'a Value, name: &str) -> Result<&'a str, UpdateError> {
    json.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| malformed(&format!("missing or invalid \"{name}\"")))
}

/// Exactly `tabellarius-<version>-win-x64.zip` for the manifest's own version.
fn valid_file_name(file: &str, version: &str) -> bool {
    file == format!("tabellarius-{version}-win-x64.zip")
}

impl Manifest {
    pub fn parse(body: &[u8]) -> Result<Self, UpdateError> {
        if body.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(UpdateError::new(
                codes::TOO_LARGE,
                "desktop.json is too large",
            ));
        }
        let json: Value =
            serde_json::from_slice(body).map_err(|_| malformed("not a JSON object"))?;
        if !json.is_object() {
            return Err(malformed("not a JSON object"));
        }
        let version = text(&json, "version")?;
        if version.len() > 64 || semver::Version::parse(version).is_err() {
            return Err(malformed("\"version\" is not a SemVer version"));
        }
        let file = text(&json, "file")?;
        // The version is SemVer (letters, digits, `.`, `+`, `-`), so the name stays a plain
        // file name next to the manifest.
        if !valid_file_name(file, version) {
            return Err(malformed("unexpected \"file\""));
        }
        let sha256 = text(&json, "sha256")?;
        if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(malformed("\"sha256\" is not 64 hex digits"));
        }
        // A JSON number (what the packaging script writes) or a string of digits.
        let size = match json.get("size") {
            Some(Value::Number(n)) => n.as_u64(),
            Some(Value::String(s)) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => {
                s.parse().ok()
            }
            _ => None,
        }
        .filter(|size| *size > 0)
        .ok_or_else(|| malformed("missing or invalid \"size\""))?;
        if size > MAX_DOWNLOAD_BYTES {
            return Err(UpdateError::new(
                codes::TOO_LARGE,
                "the published build is larger than allowed",
            ));
        }
        Ok(Self {
            version: version.to_owned(),
            file: file.to_owned(),
            sha256: sha256.to_ascii_lowercase(),
            size,
        })
    }

    /// The zip's URL: the manifest's own folder (same scheme, host and port by construction,
    /// checked again here).
    pub fn download_url(&self, manifest_url: &Url) -> Result<Url, UpdateError> {
        let url = manifest_url
            .join(&self.file)
            .map_err(|_| malformed("unexpected \"file\""))?;
        if url.scheme() != "https" || url.origin() != manifest_url.origin() {
            return Err(malformed("the download is not on the update server"));
        }
        Ok(url)
    }
}

/// The manifest URL for the given build-time values (https only, no credentials):
/// `TABELLARIUS_UPDATE_URL`, or else `/downloads/desktop.json` on the statistics endpoint's
/// site (the website serves both).
pub fn manifest_url(explicit: Option<&str>, stats_endpoint: Option<&str>) -> Option<Url> {
    let https = |value: &str| {
        Url::parse(value.trim()).ok().filter(|u| {
            u.scheme() == "https"
                && u.host_str().is_some()
                && u.username().is_empty()
                && u.password().is_none()
        })
    };
    if let Some(url) = explicit.and_then(https) {
        return Some(url);
    }
    let mut url = stats_endpoint.and_then(https)?;
    url.set_path("/downloads/desktop.json");
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

/// The manifest URL compiled into this build, if any.
pub fn compiled_manifest_url() -> Option<Url> {
    manifest_url(
        option_env!("TABELLARIUS_UPDATE_URL"),
        option_env!("TABELLARIUS_STATS_URL"),
    )
}

/// The detached signature next to the manifest: `desktop.json.sig`.
pub fn signature_url(manifest_url: &Url) -> Url {
    let mut url = manifest_url.clone();
    url.set_path(&format!(
        "{}{}",
        manifest_url.path(),
        tabellarius_update_signing::SIGNATURE_SUFFIX
    ));
    url.set_query(None);
    url.set_fragment(None);
    url
}

/// Whether this build requires a signed manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignaturePolicy {
    /// No public key compiled in (development builds): HTTPS + SHA-256 only, as before.
    NotRequired,
    /// Every manifest must carry a valid signature by one of these keys (one; two during a key
    /// rotation).
    Required(Vec<tabellarius_update_signing::PublicKey>),
    /// A public key was compiled in but cannot be read: every manifest is refused (fail closed;
    /// the CI guard makes this unreachable for published builds).
    Unusable,
}

/// The policy for the build-time public key(s) (`TABELLARIUS_UPDATE_PUBLIC_KEY`, comma-separated
/// during a key rotation; empty or an unset pipeline variable `$(NAME)` counts as none).
pub fn signature_policy(public_key: Option<&str>) -> SignaturePolicy {
    if tabellarius_update_signing::is_unset(public_key) {
        return SignaturePolicy::NotRequired;
    }
    match tabellarius_update_signing::parse_public_keys(public_key.unwrap_or_default()) {
        Ok(keys) => SignaturePolicy::Required(keys),
        Err(_) => SignaturePolicy::Unusable,
    }
}

/// The policy compiled into this build.
pub fn compiled_signature_policy() -> SignaturePolicy {
    signature_policy(option_env!("TABELLARIUS_UPDATE_PUBLIC_KEY"))
}

impl SignaturePolicy {
    /// Checks the manifest's exact bytes against its signature file (`None`: the server has
    /// none).
    pub fn check(&self, manifest: &[u8], signature: Option<&[u8]>) -> Result<(), UpdateError> {
        let key = match self {
            SignaturePolicy::NotRequired => return Ok(()),
            SignaturePolicy::Unusable => {
                return Err(UpdateError::new(
                    codes::SIGNATURE_INVALID,
                    "This build's update signing key is unusable",
                ));
            }
            SignaturePolicy::Required(keys) => keys,
        };
        let signature = signature.ok_or_else(|| {
            UpdateError::new(
                codes::SIGNATURE_MISSING,
                "The update server published no signature for the update",
            )
        })?;
        tabellarius_update_signing::verify_any(key, manifest, signature).map_err(|_| {
            UpdateError::new(
                codes::SIGNATURE_INVALID,
                "The update's signature does not match; the update was ignored",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

    fn json(version: &str, file: &str, sha256: &str, size: &str) -> Vec<u8> {
        format!(
            r#"{{ "version": {version}, "file": {file}, "sha256": {sha256}, "size": {size}, "date": "2026-01-15T09:00:00Z" }}"#
        )
        .into_bytes()
    }

    fn valid() -> Vec<u8> {
        json(
            "\"0.3.0\"",
            "\"tabellarius-0.3.0-win-x64.zip\"",
            &format!("\"{}\"", HASH.to_uppercase()),
            "4903138",
        )
    }

    #[test]
    fn parses_what_the_packaging_script_writes() {
        let manifest = Manifest::parse(&valid()).unwrap();
        assert_eq!(
            manifest,
            Manifest {
                version: "0.3.0".into(),
                file: "tabellarius-0.3.0-win-x64.zip".into(),
                sha256: HASH.into(),
                size: 4_903_138,
            }
        );
        // The size may also be a string of digits (install.ps1 accepts both).
        let text_size = json(
            "\"0.3.0\"",
            "\"tabellarius-0.3.0-win-x64.zip\"",
            &format!("\"{HASH}\""),
            "\"12\"",
        );
        assert_eq!(Manifest::parse(&text_size).unwrap().size, 12);
    }

    #[test]
    fn refuses_malformed_or_missing_fields() {
        let file = "\"tabellarius-0.3.0-win-x64.zip\"";
        let hash = format!("\"{HASH}\"");
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("not json", b"<html>".to_vec()),
            ("array", b"[]".to_vec()),
            ("empty object", b"{}".to_vec()),
            ("missing version", br#"{"file":"tabellarius-0.3.0-win-x64.zip"}"#.to_vec()),
            ("version not semver", json("\"0.3\"", file, &hash, "1")),
            ("version not a string", json("3", file, &hash, "1")),
            ("path in file", json("\"0.3.0\"", "\"../tabellarius-0.3.0-win-x64.zip\"", &hash, "1")),
            ("absolute file", json("\"0.3.0\"", "\"https://example.com/tabellarius-0.3.0-win-x64.zip\"", &hash, "1")),
            ("other file", json("\"0.3.0\"", "\"tabellarius-0.3.0-win-x64.exe\"", &hash, "1")),
            ("slash in version", json("\"0.3.0\"", "\"tabellarius-0/3-win-x64.zip\"", &hash, "1")),
            ("another version", json("\"0.3.0\"", "\"tabellarius-0.2.9-win-x64.zip\"", &hash, "1")),
            ("older build of the same version", json("\"0.3.0\"", "\"tabellarius-0.3.0-rc.1-win-x64.zip\"", &hash, "1")),
            ("short hash", json("\"0.3.0\"", file, "\"abc\"", "1")),
            ("non-hex hash", json("\"0.3.0\"", file, &format!("\"{}\"", "z".repeat(64)), "1")),
            ("missing size", br#"{"version":"0.3.0","file":"tabellarius-0.3.0-win-x64.zip","sha256":"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"}"#.to_vec()),
            ("zero size", json("\"0.3.0\"", file, &hash, "0")),
            ("negative size", json("\"0.3.0\"", file, &hash, "-5")),
            ("fractional size", json("\"0.3.0\"", file, &hash, "1.5")),
            ("text size", json("\"0.3.0\"", file, &hash, "\"12 MB\"")),
        ];
        for (name, body) in cases {
            let error = Manifest::parse(&body).expect_err(name);
            assert_eq!(error.code, codes::MALFORMED, "{name}");
        }
    }

    #[test]
    fn refuses_oversized_manifests_and_builds() {
        let huge = vec![b' '; MAX_MANIFEST_BYTES as usize + 1];
        assert_eq!(Manifest::parse(&huge).unwrap_err().code, codes::TOO_LARGE);
        let big = json(
            "\"0.3.0\"",
            "\"tabellarius-0.3.0-win-x64.zip\"",
            &format!("\"{HASH}\""),
            &(MAX_DOWNLOAD_BYTES + 1).to_string(),
        );
        assert_eq!(Manifest::parse(&big).unwrap_err().code, codes::TOO_LARGE);
    }

    #[test]
    fn the_download_is_next_to_the_manifest() {
        let manifest = Manifest::parse(&valid()).unwrap();
        let base = Url::parse("https://tabellarius.example.com/downloads/desktop.json").unwrap();
        assert_eq!(
            manifest.download_url(&base).unwrap().as_str(),
            "https://tabellarius.example.com/downloads/tabellarius-0.3.0-win-x64.zip"
        );
    }

    #[test]
    fn the_signature_is_next_to_the_manifest() {
        let base = Url::parse("https://tabellarius.example.com/downloads/desktop.json").unwrap();
        assert_eq!(
            signature_url(&base).as_str(),
            "https://tabellarius.example.com/downloads/desktop.json.sig"
        );
    }

    #[test]
    fn the_signature_policy_comes_from_the_build_time_key() {
        let (secret, public) = tabellarius_update_signing::generate().unwrap();
        assert_eq!(signature_policy(None), SignaturePolicy::NotRequired);
        assert_eq!(signature_policy(Some("")), SignaturePolicy::NotRequired);
        assert_eq!(
            signature_policy(Some("$(TABELLARIUS_UPDATE_PUBLIC_KEY)")),
            SignaturePolicy::NotRequired
        );
        assert_eq!(signature_policy(Some("garbage")), SignaturePolicy::Unusable);
        let policy = signature_policy(Some(&public));
        assert!(matches!(policy, SignaturePolicy::Required(_)));

        let key = tabellarius_update_signing::parse_secret_key(&secret).unwrap();
        let body = valid();
        let signature = tabellarius_update_signing::sign(&key, &body);
        assert_eq!(policy.check(&body, Some(signature.as_bytes())), Ok(()));
        let mut tampered = body.clone();
        tampered[5] ^= 1;
        assert_eq!(
            policy
                .check(&tampered, Some(signature.as_bytes()))
                .unwrap_err()
                .code,
            codes::SIGNATURE_INVALID
        );
        assert_eq!(
            policy
                .check(&body, Some(b"not a signature"))
                .unwrap_err()
                .code,
            codes::SIGNATURE_INVALID
        );
        assert_eq!(
            policy.check(&body, None).unwrap_err().code,
            codes::SIGNATURE_MISSING
        );
        assert_eq!(
            SignaturePolicy::Unusable
                .check(&body, Some(signature.as_bytes()))
                .unwrap_err()
                .code,
            codes::SIGNATURE_INVALID
        );
        // Development builds without a key accept unsigned manifests.
        assert_eq!(SignaturePolicy::NotRequired.check(&body, None), Ok(()));
    }

    #[test]
    fn the_manifest_url_comes_from_build_time_settings() {
        assert_eq!(
            manifest_url(
                Some("https://updates.example.com/downloads/desktop.json"),
                Some("https://tabellarius.example.com/api/telemetry/events")
            )
            .unwrap()
            .as_str(),
            "https://updates.example.com/downloads/desktop.json"
        );
        assert_eq!(
            manifest_url(
                None,
                Some("https://tabellarius.example.com/api/telemetry/events?x=1")
            )
            .unwrap()
            .as_str(),
            "https://tabellarius.example.com/downloads/desktop.json"
        );
        for bad in [
            "http://tabellarius.example.com/downloads/desktop.json",
            "https://user:pass@tabellarius.example.com/downloads/desktop.json",
            "$(TABELLARIUS_UPDATE_URL)",
            "file:///c:/desktop.json",
            "",
        ] {
            assert_eq!(manifest_url(Some(bad), None), None, "{bad}");
            assert_eq!(manifest_url(None, Some(bad)), None, "{bad}");
        }
        assert_eq!(manifest_url(None, None), None);
    }
}
