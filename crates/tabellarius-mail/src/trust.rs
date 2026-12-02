//! Trusted senders: the exact From addresses the user trusts, per account. Matching is on the
//! normalized address only (never the display name, never a whole domain).

/// Longest address accepted (RFC 5321 path limit, with room for the punycode form).
const MAX_ADDRESS_CHARS: usize = 320;

/// The form an address is stored and compared in, or `None` when it is not a single address.
///
/// Surrounding whitespace and one pair of angle brackets are removed; ASCII letters are
/// lower-cased; a domain label with non-ASCII characters is replaced by its punycode form
/// (`xn--…`) **without** any Unicode case folding or compatibility mapping, so a look-alike
/// (Cyrillic "а", fullwidth "ｅ", the Kelvin sign...) never turns into the ASCII address it imitates.
/// Non-ASCII characters of the local part are kept as they are.
pub fn normalize_address(input: &str) -> Option<String> {
    let mut address = input.trim();
    if let Some(inner) = address
        .strip_prefix('<')
        .and_then(|rest| rest.strip_suffix('>'))
    {
        address = inner.trim();
    }
    if address.is_empty()
        || address.chars().count() > MAX_ADDRESS_CHARS
        || address
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>'))
    {
        return None;
    }
    let (local, domain) = address.rsplit_once('@')?;
    if local.is_empty() || domain.is_empty() {
        return None;
    }
    let labels = domain
        .split('.')
        .map(|label| {
            if label.is_empty() {
                return None;
            }
            let lower: String = label.chars().map(|c| c.to_ascii_lowercase()).collect();
            if lower.is_ascii() {
                Some(lower)
            } else {
                idna::punycode::encode_str(&lower).map(|encoded| format!("xn--{encoded}"))
            }
        })
        .collect::<Option<Vec<_>>>()?;
    let local: String = local.chars().map(|c| c.to_ascii_lowercase()).collect();
    let normalized = format!("{local}@{}", labels.join("."));
    (normalized.chars().count() <= MAX_ADDRESS_CHARS).then_some(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_whitespace_and_angle_brackets_do_not_matter() {
        let expected = Some("billing@example.com".to_string());
        assert_eq!(expected, normalize_address("billing@example.com"));
        assert_eq!(expected, normalize_address("  Billing@example.com "));
        assert_eq!(expected, normalize_address("<billing@example.com>"));
        assert_eq!(expected, normalize_address(" < BILLING@example.com > "));
    }

    #[test]
    fn unicode_domains_compare_in_punycode_and_never_as_their_ascii_look_alike() {
        // Cyrillic "а" in "exаmple".
        let cyrillic = normalize_address("billing@ex\u{0430}mple.example.com").unwrap();
        assert_eq!("billing@xn--exmple-4nf.example.com", cyrillic);
        assert_eq!(
            Some(cyrillic.clone()),
            normalize_address("billing@XN--EXMPLE-4NF.example.com")
        );
        assert_ne!(Some(cyrillic), normalize_address("billing@example.com"));
        // Fullwidth "ｅ" and the Kelvin sign are not folded to ASCII.
        for lookalike in [
            "billing@\u{FF45}xample.com",
            "billing@\u{212A}ey.example.com",
        ] {
            let normalized = normalize_address(lookalike).unwrap();
            assert!(normalized.contains("xn--"), "{normalized}");
            assert!(normalized.is_ascii());
        }
        assert_ne!(
            normalize_address("billing@\u{212A}ey.example.com"),
            normalize_address("billing@key.example.com")
        );
    }

    #[test]
    fn anything_but_one_address_is_refused() {
        for bad in [
            "",
            "   ",
            "Billing",
            "@example.com",
            "billing@",
            "Billing <billing@example.com>",
            "billing@example.com..",
            "bill ing@example.com",
            "billing@exa\nmple.com",
            "billing@exa\u{7}mple.com",
        ] {
            assert_eq!(None, normalize_address(bad), "{bad:?}");
        }
        // Invisible characters are kept (encoded): such an address never matches the visible one.
        assert_ne!(
            normalize_address("billing@exa\u{200B}mple.com"),
            normalize_address("billing@example.com")
        );
        for bad in ["a@b@", "<billing@example.com"] {
            assert_eq!(None, normalize_address(bad), "{bad:?}");
        }
        assert_eq!(
            None,
            normalize_address(&format!("{}@example.com", "a".repeat(400)))
        );
    }
}
