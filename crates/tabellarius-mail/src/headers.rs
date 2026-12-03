//! Header fields of a message, parsed with mail-parser (RFC 2047 words decoded).

use mail_parser::{AddressList, MessageParser};

use crate::cache::HeaderRow;

fn joined(list: Option<AddressList<'_>>) -> String {
    list.map(|l| {
        l.mailboxes()
            .filter_map(|m| m.address().map(str::to_string))
            .take(50)
            .collect::<Vec<_>>()
            .join(", ")
    })
    .unwrap_or_default()
}

/// Strips control characters (headers are untrusted) and caps the length.
pub fn clean(value: &str, max_chars: usize) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

/// A server-provided name shown on one line (folder names): every control, format (bidi,
/// zero-width) and separator character is removed after decoding, then the length is capped.
pub fn display_name(value: &str, max_chars: usize) -> String {
    let visible: String = value
        .chars()
        .filter(|c| !tabellarius_mail_security::is_hidden_in_a_label(*c))
        .collect();
    visible
        .trim()
        .chars()
        .take(max_chars)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// Parses a header block (or a whole message). `fallback_date` is used when Date is missing.
pub fn parse_header_block(raw: &[u8], fallback_date: i64) -> HeaderRow {
    let parser = MessageParser::new();
    let Some(message) = parser.parse_headers(raw) else {
        return HeaderRow {
            date: fallback_date,
            subject: "(unreadable message)".into(),
            ..HeaderRow::default()
        };
    };
    let from = message.from().and_then(|l| l.first());
    HeaderRow {
        message_id: message.message_id().map(|m| clean(m, 300)),
        date: message
            .date()
            .map(|d| d.to_timestamp())
            .unwrap_or(fallback_date),
        from_name: clean(from.as_ref().and_then(|m| m.name()).unwrap_or(""), 200),
        from_email: clean(from.as_ref().and_then(|m| m.address()).unwrap_or(""), 254),
        to: clean(&joined(message.to()), 2000),
        cc: clean(&joined(message.cc()), 2000),
        subject: clean(message.subject().unwrap_or(""), 1000),
        ..HeaderRow::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_encoded_words_and_addresses() {
        let raw = b"From: =?utf-8?q?Caf=C3=A9_Team?= <team@example.com>\r\nTo: a@example.com, B <b@example.org>\r\nSubject: =?utf-8?b?SG9sYQ==?=\r\nMessage-ID: <x1@example.com>\r\nDate: Tue, 1 Dec 2026 10:00:00 +0000\r\n\r\nbody";
        let h = parse_header_block(raw, 0);
        assert_eq!(h.from_name, "Café Team");
        assert_eq!(h.from_email, "team@example.com");
        assert_eq!(h.to, "a@example.com, b@example.org");
        assert_eq!(h.subject, "Hola");
        assert_eq!(h.message_id.as_deref(), Some("x1@example.com"));
        assert_eq!(h.date, 1_796_119_200);
    }

    #[test]
    fn display_names_lose_controls_bidi_zero_width_and_separators() {
        assert_eq!(
            display_name("Invoices\u{202E}fdp.exe", 200),
            "Invoicesfdp.exe"
        );
        assert_eq!(display_name("a\u{2066}b\u{2069}c\u{202A}d", 200), "abcd");
        assert_eq!(
            display_name("Pay\u{200B}Pal\u{FEFF}\u{200D}", 200),
            "PayPal"
        );
        assert_eq!(
            display_name("one\ntwo\r\u{2028}three\u{2029}\t", 200),
            "onetwothree"
        );
        assert_eq!(
            display_name("Caf\u{e9} \u{65e5}\u{672c}", 200),
            "Caf\u{e9} \u{65e5}\u{672c}"
        );
        assert_eq!(display_name("  long name  ", 4), "long");
    }

    #[test]
    fn missing_fields_fall_back() {
        let h = parse_header_block(b"X-Other: 1\r\n\r\n", 42);
        assert_eq!(h.date, 42);
        assert_eq!(h.subject, "");
    }
}
