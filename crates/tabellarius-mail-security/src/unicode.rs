//! Invisible and look-alike characters in plain text. Linear, no regex.

use crate::model::{CharacterSubstitution, UnicodeCategory};
use crate::text::is_format;

/// Consecutive variation selectors carrying data rather than styling one emoji.
const VARIATION_RUN: u32 = 4;

/// Consecutive no-break spaces that pad text out of view (preheader tricks).
const NBSP_RUN: u32 = 6;

/// Decoded characters of the Unicode tag block kept.
const MAX_TAG_TEXT: usize = 400;

/// Invisible characters found in a text, by category, and the message hidden in tag characters.
#[derive(Default, Debug)]
pub(crate) struct UnicodeScan {
    pub tags: u32,
    pub tag_text: String,
    pub zero_width: u32,
    pub bidi: u32,
    pub controls: u32,
    pub variation: u32,
    pub blanks: u32,
}

impl UnicodeScan {
    pub fn counts(&self) -> [(UnicodeCategory, u32); 6] {
        [
            (UnicodeCategory::UnicodeTags, self.tags),
            (UnicodeCategory::ZeroWidth, self.zero_width),
            (UnicodeCategory::Bidi, self.bidi),
            (UnicodeCategory::Controls, self.controls),
            (UnicodeCategory::VariationSelectors, self.variation),
            (UnicodeCategory::BlankLookalike, self.blanks),
        ]
    }
}

pub(crate) fn is_zero_width(c: char) -> bool {
    matches!(
        c,
        '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}'
    )
}

pub(crate) fn is_bidi(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
    )
}

fn is_blank_lookalike(c: char) -> bool {
    matches!(
        c,
        '\u{2800}' | '\u{3164}' | '\u{115F}' | '\u{1160}' | '\u{FFA0}'
    )
}

fn is_variation_selector(c: char) -> bool {
    matches!(c as u32, 0xFE00..=0xFE0F | 0xE0100..=0xE01EF)
}

/// Whether a character is one the hidden-layer view names instead of showing.
pub(crate) fn is_named_invisible(c: char) -> bool {
    crate::text::is_invisible(c) || is_blank_lookalike(c) || is_variation_selector(c)
}

pub(crate) fn scan(text: &str) -> UnicodeScan {
    let mut result = UnicodeScan::default();
    let mut variation_run = 0u32;
    let mut nbsp_run = 0u32;
    let mut tag_chars = 0usize;

    for c in text.chars() {
        let v = c as u32;
        variation_run = if is_variation_selector(c) {
            variation_run + 1
        } else {
            0
        };
        if variation_run == VARIATION_RUN {
            result.variation += VARIATION_RUN;
        } else if variation_run > VARIATION_RUN {
            result.variation += 1;
        }
        nbsp_run = if c == '\u{00A0}' { nbsp_run + 1 } else { 0 };
        if nbsp_run == NBSP_RUN {
            result.blanks += 1;
        }

        if (0xE0000..=0xE007F).contains(&v) {
            result.tags += 1;
            // The tag block mirrors ASCII (U+E0020..U+E007E): decode it, it is the hidden message.
            if (0xE0020..=0xE007E).contains(&v)
                && tag_chars < MAX_TAG_TEXT
                && let Some(ascii) = char::from_u32(v - 0xE0000)
            {
                result.tag_text.push(ascii);
                tag_chars += 1;
            }
            continue;
        }
        // One space marks a gap between runs of tag characters; text in between is not copied.
        if tag_chars > 0 && tag_chars < MAX_TAG_TEXT && !result.tag_text.ends_with(' ') {
            result.tag_text.push(' ');
            tag_chars += 1;
        }

        if is_zero_width(c) {
            result.zero_width += 1;
            continue;
        }
        if is_bidi(c) {
            result.bidi += 1;
            continue;
        }
        if is_blank_lookalike(c) {
            result.blanks += 1;
            continue;
        }
        if is_variation_selector(c) || matches!(c, '\n' | '\r' | '\t') {
            continue;
        }
        if c.is_control() || is_format(c) {
            result.controls += 1;
        }
    }
    result.tag_text = result.tag_text.trim().to_string();
    result
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Latin,
    Cyrillic,
    Greek,
    Other,
}

fn script_of(c: char) -> Script {
    match c as u32 {
        0x41..=0x5A | 0x61..=0x7A | 0xC0..=0x24F => Script::Latin,
        0x400..=0x52F => Script::Cyrillic,
        0x370..=0x3FF | 0x1F00..=0x1FFF => Script::Greek,
        _ => Script::Other,
    }
}

/// Words mixing Latin with Cyrillic or Greek letters ("pаypal" with a Cyrillic а). Format
/// characters inside a word do not split it. At most `max` words, each at most 80 characters.
pub(crate) fn lookalike_words(text: &str, max: usize) -> Vec<String> {
    let mut found = Vec::new();
    let mut word = String::new();
    let mut length = 0usize;
    let (mut latin, mut other) = (false, false);

    let end = |word: &mut String, latin: &mut bool, other: &mut bool, found: &mut Vec<_>| {
        if *latin && *other && found.len() < max && !found.contains(word) {
            found.push(word.clone());
        }
        word.clear();
        *latin = false;
        *other = false;
    };

    for c in text.chars() {
        if is_format(c) {
            continue;
        }
        if c.is_alphanumeric() || c == '.' || c == '-' {
            match script_of(c) {
                Script::Latin => latin = true,
                Script::Cyrillic | Script::Greek => other = true,
                Script::Other => {}
            }
            if length < 80 {
                word.push(c);
                length += 1;
            }
        } else {
            end(&mut word, &mut latin, &mut other, &mut found);
            length = 0;
        }
    }
    end(&mut word, &mut latin, &mut other, &mut found);
    found
        .into_iter()
        .map(|w| w.trim_matches(['.', '-']).to_string())
        .collect()
}

/// A host name that is punycode or non-ASCII: in practice it imitates another one.
pub(crate) fn is_lookalike_domain(host: &str) -> bool {
    host.split('.')
        // Bytes, not `&label[..4]`: a non-ASCII letter near the start would split a character.
        .any(|label| {
            label
                .as_bytes()
                .get(..4)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"xn--"))
        })
        || !host.is_ascii()
}

/// Look-alike letters from Cyrillic and Greek and the Latin letters they imitate.
const CONFUSABLES: &[(char, char)] = &[
    ('а', 'a'),
    ('в', 'b'),
    ('е', 'e'),
    ('ё', 'e'),
    ('һ', 'h'),
    ('і', 'i'),
    ('ї', 'i'),
    ('ј', 'j'),
    ('к', 'k'),
    ('м', 'm'),
    ('н', 'h'),
    ('о', 'o'),
    ('р', 'p'),
    ('с', 'c'),
    ('ѕ', 's'),
    ('т', 't'),
    ('у', 'y'),
    ('х', 'x'),
    ('ԁ', 'd'),
    ('ԛ', 'q'),
    ('ԝ', 'w'),
    ('ɡ', 'g'),
    ('А', 'A'),
    ('В', 'B'),
    ('Е', 'E'),
    ('К', 'K'),
    ('М', 'M'),
    ('Н', 'H'),
    ('О', 'O'),
    ('Р', 'P'),
    ('С', 'C'),
    ('Т', 'T'),
    ('Х', 'X'),
    ('У', 'Y'),
    ('Ѕ', 'S'),
    ('І', 'I'),
    ('Ј', 'J'),
    ('α', 'a'),
    ('ε', 'e'),
    ('ι', 'i'),
    ('κ', 'k'),
    ('ν', 'v'),
    ('ο', 'o'),
    ('ρ', 'p'),
    ('τ', 't'),
    ('υ', 'u'),
    ('χ', 'x'),
    ('Α', 'A'),
    ('Β', 'B'),
    ('Ε', 'E'),
    ('Ζ', 'Z'),
    ('Η', 'H'),
    ('Ι', 'I'),
    ('Κ', 'K'),
    ('Μ', 'M'),
    ('Ν', 'N'),
    ('Ο', 'O'),
    ('Ρ', 'P'),
    ('Τ', 'T'),
    ('Υ', 'Y'),
    ('Χ', 'X'),
];

fn script_name(c: char) -> &'static str {
    match script_of(c) {
        Script::Cyrillic => "Cyrillic",
        Script::Greek => "Greek",
        Script::Latin => "Latin",
        Script::Other => "Other",
    }
}

/// The text with every look-alike letter replaced by the Latin one it imitates, and the
/// substitutions made (distinct characters).
pub(crate) fn skeleton(text: &str) -> (String, Vec<CharacterSubstitution>) {
    let mut result = String::with_capacity(text.len());
    let mut substitutions: Vec<CharacterSubstitution> = Vec::new();
    for c in text.chars() {
        match CONFUSABLES.iter().find(|(found, _)| *found == c) {
            Some(&(found, imitates)) => {
                result.push(imitates);
                let found = found.to_string();
                if substitutions.len() < 16 && !substitutions.iter().any(|s| s.found == found) {
                    substitutions.push(CharacterSubstitution {
                        found,
                        imitates: imitates.to_string(),
                        script: script_name(c).to_string(),
                    });
                }
            }
            None => result.push(c),
        }
    }
    (result, substitutions)
}

/// A host name with its punycode labels (`xn--...`) decoded; labels that do not decode stay as
/// written.
pub(crate) fn decode_host(host: &str) -> String {
    host.split('.')
        .map(|label| {
            // `get`, not `&label[..4]`: a non-ASCII letter near the start would split a character.
            match (label.get(..4), label.get(4..)) {
                (Some(prefix), Some(rest))
                    if !rest.is_empty() && prefix.eq_ignore_ascii_case("xn--") =>
                {
                    punycode_decode(&rest.to_ascii_lowercase()).unwrap_or_else(|| label.into())
                }
                _ => label.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// RFC 3492 decoding of one label, bounded to 63 characters.
fn punycode_decode(input: &str) -> Option<String> {
    const BASE: u32 = 36;
    const T_MIN: u32 = 1;
    const T_MAX: u32 = 26;
    const SKEW: u32 = 38;
    const DAMP: u32 = 700;

    fn adapt(delta: u32, points: u32, first: bool) -> u32 {
        let mut delta = if first { delta / DAMP } else { delta / 2 };
        delta += delta / points;
        let mut k = 0;
        while delta > ((BASE - T_MIN) * T_MAX) / 2 {
            delta /= BASE - T_MIN;
            k += BASE;
        }
        k + ((BASE - T_MIN + 1) * delta) / (delta + SKEW)
    }

    if input.len() > 63 || !input.is_ascii() {
        return None;
    }
    let (basic, extended) = match input.rfind('-') {
        Some(at) => (&input[..at], &input[at + 1..]),
        None => ("", input),
    };
    let mut output: Vec<char> = basic.chars().collect();
    let (mut n, mut i, mut bias) = (128u32, 0u32, 72u32);
    let mut digits = extended.bytes();
    let mut pending = digits.len();
    while pending > 0 {
        let old_i = i;
        let mut w = 1u32;
        let mut k = BASE;
        loop {
            let byte = digits.next()?;
            pending -= 1;
            let digit = match byte {
                b'a'..=b'z' => u32::from(byte - b'a'),
                b'A'..=b'Z' => u32::from(byte - b'A'),
                b'0'..=b'9' => u32::from(byte - b'0') + 26,
                _ => return None,
            };
            i = i.checked_add(digit.checked_mul(w)?)?;
            let t = if k <= bias {
                T_MIN
            } else if k >= bias + T_MAX {
                T_MAX
            } else {
                k - bias
            };
            if digit < t {
                break;
            }
            w = w.checked_mul(BASE - t)?;
            k += BASE;
        }
        let points = output.len() as u32 + 1;
        bias = adapt(i - old_i, points, old_i == 0);
        n = n.checked_add(i / points)?;
        i %= points;
        output.insert(i as usize, char::from_u32(n)?);
        i += 1;
        if output.len() > 63 {
            return None;
        }
    }
    Some(output.into_iter().collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_non_ascii_letter_near_the_start_of_a_label_does_not_panic() {
        assert!(super::is_lookalike_domain("pañales.example"));
        assert!(super::is_lookalike_domain("ñu.example"));
        assert!(super::is_lookalike_domain("abéc.example"));
        assert!(super::is_lookalike_domain("XN--pple-43d.com"));
        assert!(!super::is_lookalike_domain("example.com"));
        assert_eq!(super::decode_host("pañales.example"), "pañales.example");
        assert_eq!(super::decode_host("abéc.example"), "abéc.example");
    }

    use super::*;

    #[test]
    fn punycode_labels_decode_to_their_unicode_form() {
        assert_eq!("bücher.example", decode_host("xn--bcher-kva.example"));
        let decoded = decode_host("xn--pypal-4ve.com");
        assert!(!decoded.is_ascii(), "{decoded}");
        assert_eq!("paypal.com", skeleton(&decoded).0);
    }

    #[test]
    fn a_cyrillic_letter_in_a_latin_word_is_a_lookalike() {
        assert_eq!(
            vec!["pаypal.com".to_string()],
            lookalike_words("Log in at pаypal.com to keep your account", 5)
        );
        assert!(lookalike_words("café über naïve", 5).is_empty());
    }

    #[test]
    fn tag_characters_are_decoded_with_one_space_between_runs() {
        let tags: String = "hidden"
            .chars()
            .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
            .collect();
        let result = scan(&format!("{tags}{}{tags}", "x".repeat(5000)));
        assert_eq!("hidden hidden", result.tag_text);
        assert_eq!(12, result.tags);
    }

    #[test]
    fn blank_lookalikes_variation_selector_payloads_and_bidi_controls_are_counted() {
        let text = format!(
            "a\u{2800}b\u{3164}c{}d{}e\u{202E}f\u{2066}g",
            "\u{00A0}".repeat(8),
            "\u{FE0F}".repeat(6)
        );
        let result = scan(&text);
        assert!(result.blanks >= 3);
        assert!(result.variation >= 6);
        assert_eq!(2, result.bidi);
    }

    #[test]
    fn a_single_emoji_variation_selector_is_not_a_payload() {
        let result = scan("Thanks \u{2764}\u{FE0F}");
        assert!(result.counts().iter().all(|(_, n)| *n == 0));
    }
}
