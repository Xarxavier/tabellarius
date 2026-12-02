//! Linear helpers that turn mail-derived text into inert plain text. Mail is attacker-controlled:
//! nothing here backtracks or allocates more than a small multiple of its input.

/// Unicode general category Cf (format characters): zero-width characters, bidi controls,
/// the tag block and friends. Hand-listed so no Unicode table crate is needed.
pub(crate) fn is_format(c: char) -> bool {
    matches!(
        c as u32,
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

fn is_private_use(c: char) -> bool {
    matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD)
}

/// Characters that render as nothing or steer rendering: controls (except line breaks and tabs),
/// format characters, the tag block, private use, noncharacters and line/paragraph separators.
pub(crate) fn is_invisible(c: char) -> bool {
    if c == '\n' || c == '\t' {
        return false;
    }
    let v = c as u32;
    c.is_control()
        || is_format(c)
        || (0xE0000..=0xE007F).contains(&v)
        || is_private_use(c)
        || (v & 0xFFFE) == 0xFFFE
        || (0xFDD0..=0xFDEF).contains(&v)
        || v == 0x2028
        || v == 0x2029
}

/// The text a person would actually see: invisible and display-steering characters removed.
pub(crate) fn strip_invisible(text: &str) -> String {
    text.chars().filter(|&c| !is_invisible(c)).collect()
}

/// Unifies line breaks, folds whitespace runs inside a line to one space, trims each line, folds
/// runs of blank lines into one and trims the whole.
pub(crate) fn normalize(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut line = String::new();
    let mut blank_lines = 0usize;
    let mut started = false;

    let mut end_line = |line: &mut String, result: &mut String| {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            blank_lines += 1;
        } else {
            if started {
                result.push_str(if blank_lines > 0 { "\n\n" } else { "\n" });
            }
            result.push_str(trimmed);
            started = true;
            blank_lines = 0;
        }
        line.clear();
    };

    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                end_line(&mut line, &mut result);
            }
            '\n' => end_line(&mut line, &mut result),
            c if c.is_whitespace() => append_space(&mut line),
            c => line.push(c),
        }
    }
    end_line(&mut line, &mut result);
    result
}

/// One line of at most `max` characters, every whitespace run folded to one space, with "..." when
/// cut.
pub(crate) fn snippet(text: &str, max: usize) -> String {
    let mut line = String::new();
    let mut count = 0usize;
    for c in text.chars() {
        if c.is_whitespace() {
            if !line.is_empty() && !line.ends_with(' ') {
                line.push(' ');
                count += 1;
            }
        } else {
            line.push(c);
            count += 1;
        }
        if count > max {
            break;
        }
    }
    let folded = line.trim();
    if folded.chars().count() <= max {
        return folded.to_string();
    }
    let cut: String = folded.chars().take(max).collect();
    format!("{}...", cut.trim_end())
}

/// At most `max` characters (no marker).
pub(crate) fn truncate_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => text[..at].to_string(),
        None => text.to_string(),
    }
}

/// The longest prefix of at most `max` bytes that ends on a character boundary.
pub(crate) fn floor_boundary(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn append_space(line: &mut String) {
    if !line.is_empty() && !line.ends_with(' ') {
        line.push(' ');
    }
}

/// "U+200B".
pub(crate) fn code_point(c: char) -> String {
    format!("U+{:04X}", c as u32)
}

/// A readable name for an invisible character, for the hidden-layer view.
pub(crate) fn invisible_name(c: char) -> String {
    let v = c as u32;
    let name = match v {
        0x00AD => "SOFT HYPHEN",
        0x061C => "ARABIC LETTER MARK",
        0x180E => "MONGOLIAN VOWEL SEPARATOR",
        0x200B => "ZERO WIDTH SPACE",
        0x200C => "ZERO WIDTH NON-JOINER",
        0x200D => "ZERO WIDTH JOINER",
        0x200E => "LEFT-TO-RIGHT MARK",
        0x200F => "RIGHT-TO-LEFT MARK",
        0x202A => "LEFT-TO-RIGHT EMBEDDING",
        0x202B => "RIGHT-TO-LEFT EMBEDDING",
        0x202C => "POP DIRECTIONAL FORMATTING",
        0x202D => "LEFT-TO-RIGHT OVERRIDE",
        0x202E => "RIGHT-TO-LEFT OVERRIDE",
        0x2060 => "WORD JOINER",
        0x2061..=0x2064 => "INVISIBLE OPERATOR",
        0x2066 => "LEFT-TO-RIGHT ISOLATE",
        0x2067 => "RIGHT-TO-LEFT ISOLATE",
        0x2068 => "FIRST STRONG ISOLATE",
        0x2069 => "POP DIRECTIONAL ISOLATE",
        0x2028 => "LINE SEPARATOR",
        0x2029 => "PARAGRAPH SEPARATOR",
        0xFEFF => "ZERO WIDTH NO-BREAK SPACE",
        0x2800 => "BRAILLE PATTERN BLANK",
        0x3164 => "HANGUL FILLER",
        0x115F => "HANGUL CHOSEONG FILLER",
        0x1160 => "HANGUL JUNGSEONG FILLER",
        0xFFA0 => "HALFWIDTH HANGUL FILLER",
        0xE0001 => "LANGUAGE TAG",
        0xE007F => "CANCEL TAG",
        0xFE00..=0xFE0F => return format!("VARIATION SELECTOR-{}", v - 0xFE00 + 1),
        0xE0100..=0xE01EF => return format!("VARIATION SELECTOR-{}", v - 0xE0100 + 17),
        0xE0020..=0xE007E => {
            let ascii = char::from_u32(v - 0xE0000).unwrap_or('?');
            return format!("TAG {}", ascii.to_ascii_uppercase());
        }
        _ if c.is_control() => "CONTROL CHARACTER",
        _ if is_private_use(c) => "PRIVATE USE CHARACTER",
        _ => "FORMAT CHARACTER",
    };
    name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn normalize_folds_blank_lines_and_trailing_spaces() {
        assert_eq!(
            "a\n\nb c\nd",
            normalize("  a  \r\n\r\n\r\n\r\nb \t c   \rd\n\n")
        );
    }

    #[test]
    fn invisible_and_control_characters_are_removed_but_line_breaks_stay() {
        let input = "a\u{200B}b\u{202E}c\u{0007}d\u{E0041}e\u{FEFF}\nf\tgh";
        assert_eq!("abcde\nf\tgh", strip_invisible(input));
    }

    #[test]
    fn a_real_replacement_character_is_kept() {
        assert_eq!("a\u{FFFD}b", strip_invisible("a\u{FFFD}b"));
    }

    #[test]
    fn snippet_is_one_capped_line() {
        assert_eq!("one two three", snippet("  one\r\n two \t three ", 50));
        assert_eq!("abcde...", snippet("abcdefghij", 5));
    }

    #[test]
    fn the_plain_text_helpers_are_linear_on_huge_input() {
        let text = " \r\n\t\u{200B}\u{FFFD}x".repeat(2 * 1024 * 1024 / 8);
        let watch = Instant::now();
        normalize(&text);
        snippet(&text, 160);
        strip_invisible(&text);
        assert!(watch.elapsed() < Duration::from_secs(10));
    }
}
