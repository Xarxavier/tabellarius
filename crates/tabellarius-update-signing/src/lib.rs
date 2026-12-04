//! Ed25519 signatures of the desktop update manifest (see "Desktop updates" in
//! docs/ARCHITECTURE.md).
//!
//! The CI signs the exact bytes of `desktop.json` (which carries the SHA-256 of the zip) with a
//! secret key that lives only in a secret pipeline variable, and publishes the detached
//! signature next to it as `desktop.json.sig`. The desktop app compiles the public key in and
//! refuses any manifest whose signature is missing or does not verify, so a compromised web
//! server cannot publish a build of its own.
//!
//! Formats (all text, standard base64 with padding, surrounding ASCII whitespace ignored):
//! - secret key: the 32-byte Ed25519 seed;
//! - public key: the 32-byte Ed25519 public key; a build may trust several, separated by commas
//!   (at most [`MAX_PUBLIC_KEYS`]), which is how a key is rotated;
//! - signature file: the 64-byte signature, followed by a newline.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use zeroize::Zeroizing;

pub use ed25519_dalek::SigningKey as SecretKey;
pub use ed25519_dalek::VerifyingKey as PublicKey;

/// The signature file is the manifest's name plus this suffix (`desktop.json.sig`).
pub const SIGNATURE_SUFFIX: &str = ".sig";
/// Largest signature file read (base64 of 64 bytes is 88 characters).
pub const MAX_SIGNATURE_BYTES: u64 = 1024;
/// Most public keys a build trusts at once (the current and the next one during a rotation).
pub const MAX_PUBLIC_KEYS: usize = 4;
/// Build-time / pipeline variable holding the public key(s).
pub const PUBLIC_KEY_VAR: &str = "TABELLARIUS_UPDATE_PUBLIC_KEY";
/// Secret pipeline variable holding the secret key (never committed, never on a command line).
pub const SIGNING_KEY_VAR: &str = "TABELLARIUS_UPDATE_SIGNING_KEY";
/// Pipeline variable that makes signed updates mandatory: `1`/`true` turns every configuration
/// without the public key into a failure of the CI guard (`0`/`false`/unset: optional).
pub const REQUIRE_SIGNED_VAR: &str = "TABELLARIUS_REQUIRE_SIGNED";

/// Why a key could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyError {
    /// Not base64 of exactly 32 bytes.
    Malformed,
    /// 32 bytes, but not a usable Ed25519 public key (not a curve point, or a weak key).
    NotAKey,
}

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            KeyError::Malformed => "the key is not base64 of 32 bytes",
            KeyError::NotAKey => "the key is not a valid Ed25519 public key",
        })
    }
}

impl std::error::Error for KeyError {}

/// Why a signature was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureError {
    /// Not base64 of exactly 64 bytes.
    Malformed,
    /// Well formed, but not a signature of these bytes by this key.
    Invalid,
}

impl std::fmt::Display for SignatureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SignatureError::Malformed => "the signature is not base64 of 64 bytes",
            SignatureError::Invalid => "the signature does not match",
        })
    }
}

impl std::error::Error for SignatureError {}

/// An unset value: empty, or an Azure Pipelines variable that was not defined (the literal
/// `$(NAME)` reaches the step unchanged).
pub fn is_unset(value: Option<&str>) -> bool {
    match value.map(str::trim) {
        None | Some("") => true,
        Some(v) => v.starts_with("$(") && v.ends_with(')'),
    }
}

/// Reads [`REQUIRE_SIGNED_VAR`]: `Ok(true)` for `1`/`true`, `Ok(false)` for `0`/`false` or an
/// unset value, `Err` for anything else (a typo must not silently turn the requirement off).
pub fn parse_require_signed(value: Option<&str>) -> Result<bool, String> {
    if is_unset(value) {
        return Ok(false);
    }
    match value
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        _ => Err(format!("{REQUIRE_SIGNED_VAR} must be 1, true, 0 or false")),
    }
}

fn decode<const N: usize>(text: &[u8]) -> Option<Zeroizing<[u8; N]>> {
    let text = text.trim_ascii();
    // Base64 of N bytes is at most this long: refuse anything longer before decoding.
    if text.len() > N.div_ceil(3) * 4 {
        return None;
    }
    let bytes = Zeroizing::new(STANDARD.decode(text).ok()?);
    let mut out = Zeroizing::new([0u8; N]);
    if bytes.len() != N {
        return None;
    }
    out.copy_from_slice(&bytes);
    Some(out)
}

fn encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// Reads a public key.
pub fn parse_public_key(text: &str) -> Result<VerifyingKey, KeyError> {
    let bytes = decode::<32>(text.as_bytes()).ok_or(KeyError::Malformed)?;
    let key = VerifyingKey::from_bytes(&bytes).map_err(|_| KeyError::NotAKey)?;
    if key.is_weak() {
        return Err(KeyError::NotAKey);
    }
    Ok(key)
}

/// Reads the public keys a build trusts: one key, or several separated by commas (no empty
/// entries, at most [`MAX_PUBLIC_KEYS`]).
pub fn parse_public_keys(text: &str) -> Result<Vec<VerifyingKey>, KeyError> {
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    if parts.len() > MAX_PUBLIC_KEYS || parts.iter().any(|p| p.is_empty()) {
        return Err(KeyError::Malformed);
    }
    parts.into_iter().map(parse_public_key).collect()
}

/// Reads a secret key (the 32-byte seed).
pub fn parse_secret_key(text: &str) -> Result<SigningKey, KeyError> {
    let seed = decode::<32>(text.as_bytes()).ok_or(KeyError::Malformed)?;
    Ok(SigningKey::from_bytes(&seed))
}

/// The public key of a secret key, as text.
pub fn public_key_text(key: &SigningKey) -> String {
    encode(key.verifying_key().as_bytes())
}

/// The signature file's content for `message`.
pub fn sign(key: &SigningKey, message: &[u8]) -> String {
    let signature: Signature = key.sign(message);
    format!("{}\n", encode(&signature.to_bytes()))
}

/// Checks a signature file's content against `message` (strict verification: no malleable or
/// small-order signatures).
pub fn verify(key: &VerifyingKey, message: &[u8], signature: &[u8]) -> Result<(), SignatureError> {
    let bytes = decode::<64>(signature).ok_or(SignatureError::Malformed)?;
    let signature = Signature::from_bytes(&bytes);
    key.verify_strict(message, &signature)
        .map_err(|_| SignatureError::Invalid)
}

/// Checks a signature file's content against `message` with any of `keys`.
pub fn verify_any(
    keys: &[VerifyingKey],
    message: &[u8],
    signature: &[u8],
) -> Result<(), SignatureError> {
    let bytes = decode::<64>(signature).ok_or(SignatureError::Malformed)?;
    let signature = Signature::from_bytes(&bytes);
    keys.iter()
        .any(|key| key.verify_strict(message, &signature).is_ok())
        .then_some(())
        .ok_or(SignatureError::Invalid)
}

/// A new key pair from the OS random number generator: (secret key, public key) as text.
pub fn generate() -> Result<(Zeroizing<String>, String), getrandom::Error> {
    let mut seed = Zeroizing::new([0u8; 32]);
    getrandom::fill(seed.as_mut())?;
    let key = SigningKey::from_bytes(&seed);
    Ok((Zeroizing::new(encode(seed.as_ref())), public_key_text(&key)))
}

/// Checks that the secret key and the public key belong together, by signing a test message
/// and verifying it.
pub fn keys_match(secret: &SigningKey, public: &VerifyingKey) -> bool {
    keys_match_any(secret, std::slice::from_ref(public))
}

/// Whether the secret key belongs to one of the public keys (see [`keys_match`]).
pub fn keys_match_any(secret: &SigningKey, public: &[VerifyingKey]) -> bool {
    const PROBE: &[u8] = b"tabellarius update signing key check";
    verify_any(public, PROBE, sign(secret, PROBE).as_bytes()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 8032, section 7.1, test 1 (empty message).
    const RFC_SEED: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
    const RFC_PUBLIC: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    const RFC_SIGNATURE: &str = "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b";

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    fn rfc_keys() -> (SigningKey, VerifyingKey) {
        let secret = parse_secret_key(&encode(&unhex(RFC_SEED))).unwrap();
        let public = parse_public_key(&encode(&unhex(RFC_PUBLIC))).unwrap();
        (secret, public)
    }

    const MANIFEST: &[u8] = br#"{"version":"0.4.0","file":"tabellarius-0.4.0-win-x64.zip","sha256":"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08","size":12,"date":"2026-12-01T09:00:00Z"}"#;

    #[test]
    fn matches_the_rfc_8032_test_vector() {
        let (secret, public) = rfc_keys();
        assert_eq!(public_key_text(&secret), encode(&unhex(RFC_PUBLIC)));
        let signature = sign(&secret, b"");
        assert_eq!(signature, format!("{}\n", encode(&unhex(RFC_SIGNATURE))));
        assert_eq!(verify(&public, b"", signature.as_bytes()), Ok(()));
    }

    #[test]
    fn round_trip_with_a_generated_key() {
        let (secret_text, public_text) = generate().unwrap();
        let secret = parse_secret_key(&secret_text).unwrap();
        let public = parse_public_key(&public_text).unwrap();
        let signature = sign(&secret, MANIFEST);
        assert!(signature.ends_with('\n'));
        assert_eq!(verify(&public, MANIFEST, signature.as_bytes()), Ok(()));
        assert!(keys_match(&secret, &public));
        // Two generated keys differ.
        assert_ne!(generate().unwrap().1, public_text);
    }

    #[test]
    fn a_tampered_manifest_is_refused() {
        let (secret, public) = rfc_keys();
        let signature = sign(&secret, MANIFEST);
        let tampered = String::from_utf8(MANIFEST.to_vec())
            .unwrap()
            .replace("9f86d0", "0f86d0");
        assert_eq!(
            verify(&public, tampered.as_bytes(), signature.as_bytes()),
            Err(SignatureError::Invalid)
        );
        // Even whitespace changes the signed bytes.
        let mut spaced = MANIFEST.to_vec();
        spaced.push(b'\n');
        assert_eq!(
            verify(&public, &spaced, signature.as_bytes()),
            Err(SignatureError::Invalid)
        );
    }

    #[test]
    fn another_key_or_a_flipped_bit_is_refused() {
        let (secret, _) = rfc_keys();
        let (_, other_public) = generate().unwrap();
        let other = parse_public_key(&other_public).unwrap();
        let signature = sign(&secret, MANIFEST);
        assert_eq!(
            verify(&other, MANIFEST, signature.as_bytes()),
            Err(SignatureError::Invalid)
        );
        assert!(!keys_match(&secret, &other));

        let (_, public) = rfc_keys();
        let mut bytes = STANDARD.decode(signature.trim()).unwrap();
        bytes[10] ^= 1;
        assert_eq!(
            verify(&public, MANIFEST, encode(&bytes).as_bytes()),
            Err(SignatureError::Invalid)
        );
    }

    #[test]
    fn malformed_signatures_are_refused() {
        let (_, public) = rfc_keys();
        for bad in [
            &b""[..],
            b"not base64!",
            b"AAAA",
            encode(&[0u8; 63]).as_bytes(),
            encode(&[0u8; 65]).as_bytes(),
            "A".repeat(4096).as_bytes(),
        ] {
            assert_eq!(
                verify(&public, MANIFEST, bad),
                Err(SignatureError::Malformed),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn keys_are_read_strictly() {
        assert_eq!(
            parse_public_key("not a key").unwrap_err(),
            KeyError::Malformed
        );
        assert_eq!(
            parse_public_key(&encode(&[1u8; 31])).unwrap_err(),
            KeyError::Malformed
        );
        // The identity point is a weak (small-order) key.
        let mut identity = [0u8; 32];
        identity[0] = 1;
        assert_eq!(
            parse_public_key(&encode(&identity)).unwrap_err(),
            KeyError::NotAKey
        );
        assert_eq!(
            parse_secret_key(&encode(&[1u8; 33])).unwrap_err(),
            KeyError::Malformed
        );
        // Surrounding whitespace (a trailing newline from a file or a variable) is fine.
        let (secret, public) = generate().unwrap();
        assert!(parse_secret_key(&format!("  {}\r\n", *secret)).is_ok());
        assert!(parse_public_key(&format!("{public}\n")).is_ok());
    }

    #[test]
    fn a_build_may_trust_several_keys_during_a_rotation() {
        let (old_secret, old_public) = generate().unwrap();
        let (new_secret, new_public) = generate().unwrap();
        let (stranger, _) = generate().unwrap();
        let keys = parse_public_keys(&format!("{old_public}, {new_public}")).unwrap();
        assert_eq!(keys.len(), 2);
        for secret in [&old_secret, &new_secret] {
            let key = parse_secret_key(secret).unwrap();
            assert_eq!(
                verify_any(&keys, MANIFEST, sign(&key, MANIFEST).as_bytes()),
                Ok(())
            );
            assert!(keys_match_any(&key, &keys));
        }
        let stranger = parse_secret_key(&stranger).unwrap();
        assert_eq!(
            verify_any(&keys, MANIFEST, sign(&stranger, MANIFEST).as_bytes()),
            Err(SignatureError::Invalid)
        );
        assert!(!keys_match_any(&stranger, &keys));
        // One key is the usual case; empty entries and too many keys are refused.
        assert_eq!(parse_public_keys(&old_public).unwrap().len(), 1);
        for bad in [
            String::new(),
            format!("{old_public},"),
            format!("{old_public},,{new_public}"),
            vec![old_public.clone(); MAX_PUBLIC_KEYS + 1].join(","),
            format!("{old_public},garbage"),
        ] {
            assert!(parse_public_keys(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn unset_pipeline_variables_are_recognized() {
        for unset in [
            None,
            Some(""),
            Some("  "),
            Some("$(TABELLARIUS_UPDATE_PUBLIC_KEY)"),
        ] {
            assert!(is_unset(unset), "{unset:?}");
        }
        assert!(!is_unset(Some(&generate().unwrap().1)));
    }
}
