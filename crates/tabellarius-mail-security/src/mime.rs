//! MIME parsing (mail-parser) down to what the inspection needs: headers, the body parts as
//! bounded text, attachments, a calendar invitation and the sender authentication verdict.

use mail_parser::{Encoding, Message, MessageParser, MessagePart, PartId, PartKind};

use crate::calendar;
use crate::deception::Sender;
use crate::model::{AuthOutcome, AuthResults, InspectLimits};
use crate::text;

/// Largest calendar part kept as an invitation.
pub(crate) const MAX_INVITE_BYTES: usize = 256 * 1024;

/// Nesting and part limits for hostile messages.
const MAX_MIME_DEPTH: usize = 16;
const MAX_MIME_PARTS: usize = 1000;

/// Bytes of an attachment's decoded content kept for file type sniffing.
const HEAD_BYTES: usize = 16;

/// Encoded bytes of an attachment decoded at most to read its head.
const HEAD_ENCODED_BYTES: usize = 64 * 1024;

pub(crate) struct RawAttachment {
    pub name: String,
    pub content_type: String,
    pub size: u64,
    /// The first bytes of the decoded content (file type sniffing).
    pub head: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct ParsedMail {
    pub subject: String,
    pub from: Option<Sender>,
    /// "Name <address>", for the Unicode checks.
    pub from_display: String,
    pub reply_to: Vec<String>,
    /// The HTML body and whether it was cut at the limit.
    pub html: Option<(String, bool)>,
    pub plain: Option<String>,
    pub attachments: Vec<RawAttachment>,
    pub invite: Option<String>,
    /// SPF/DKIM/DMARC from the topmost `Authentication-Results`, when a trusted server wrote it.
    pub auth: Option<AuthResults>,
}

fn parser() -> MessageParser {
    MessageParser::new()
        .max_depth(MAX_MIME_DEPTH)
        .max_parts(MAX_MIME_PARTS)
}

pub(crate) fn parse(raw: &[u8], limits: &InspectLimits) -> ParsedMail {
    let Some(message) = parser().parse(raw) else {
        return ParsedMail::default();
    };
    let mut mail = ParsedMail {
        subject: message.subject().unwrap_or_default().to_string(),
        ..ParsedMail::default()
    };
    if let Some(sender) = message.from().and_then(|list| list.first()) {
        let name = sender.name().unwrap_or_default().to_string();
        let address = sender.address().unwrap_or_default().to_string();
        mail.from_display = format!("{name} <{address}>");
        mail.from = Some(Sender { name, address });
    }
    if let Some(list) = message.reply_to() {
        mail.reply_to = list
            .mailboxes()
            .filter_map(|m| m.address().map(str::to_string))
            .take(20)
            .collect();
    }

    let mut html = String::new();
    let mut html_cut = false;
    let mut has_html = false;
    for part in message.html_body() {
        if matches!(part.kind(), PartKind::Html) {
            has_html = true;
            html_cut |= append_text(&mut html, &part, limits.max_html_bytes);
        }
    }
    if has_html {
        mail.html = Some((html, html_cut));
    }

    let mut plain = String::new();
    let mut has_plain = false;
    for part in message.text_body() {
        let declared_plain = part.content_type().is_none() || part.is_content_type("text", "plain");
        if matches!(part.kind(), PartKind::Text) && declared_plain {
            has_plain = true;
            append_text(&mut plain, &part, limits.max_text_bytes);
        }
    }
    if has_plain {
        mail.plain = Some(plain);
    }

    let invite = invite(&message);
    // A message whose only text is the invitation (Outlook sends some as a single text/calendar
    // part) shows the event's description as its plain-text body.
    let no_text = mail.html.is_none() && mail.plain.as_deref().is_none_or(|p| p.trim().is_empty());
    if no_text
        && let Some(description) = invite.as_ref().and_then(|i| calendar::description(&i.text))
    {
        let kept = text::floor_boundary(&description, limits.max_text_bytes);
        mail.plain = Some(kept.to_string());
    }
    mail.attachments = listed_attachments(&message, invite.as_ref())
        .map(|part| describe(&part))
        .collect();
    mail.invite = invite.map(|i| i.text);
    mail.auth = auth_results(&message, limits);
    mail
}

/// The attachments shown to the user: every attachment part except the invitation's own
/// calendar part, which is the RSVP card. An invitation explicitly attached as a named file
/// (`Content-Disposition: attachment; filename=…`) is still listed so it can be saved.
fn listed_attachments<'m>(
    message: &'m Message<'m>,
    invite: Option<&Invite>,
) -> impl Iterator<Item = MessagePart<'m>> + 'm {
    let hidden = invite.filter(|i| !i.named_attachment).map(|i| i.part);
    message
        .attachments()
        .filter(move |part| Some(part.id()) != hidden)
}

/// Appends the part's text, bounded; whether it was cut.
fn append_text(out: &mut String, part: &MessagePart<'_>, max: usize) -> bool {
    let room = max.saturating_sub(out.len());
    if room == 0 {
        return true;
    }
    let Some(text) = part.text_prefix_bytes(room + 1) else {
        return false;
    };
    if !out.is_empty() {
        out.push('\n');
    }
    let kept = text::floor_boundary(&text, room);
    out.push_str(kept);
    kept.len() < text.len()
}

fn content_type(part: &MessagePart<'_>) -> String {
    part.content_type()
        .map(|ct| {
            format!("{}/{}", ct.ctype(), ct.subtype().unwrap_or("octet-stream"))
                .to_ascii_lowercase()
        })
        .unwrap_or_else(|| "application/octet-stream".to_string())
}

fn attachment_name(part: &MessagePart<'_>) -> String {
    if let Some(name) = part.attachment_name() {
        return name.to_string();
    }
    if let PartKind::Message(nested) = part.kind() {
        let subject = nested.subject().map(str::trim).filter(|s| !s.is_empty());
        return format!("{}.eml", subject.unwrap_or("message"));
    }
    default_name(&content_type(part))
}

/// The name of an attachment sent without one, from its content type.
fn default_name(content_type: &str) -> String {
    let extension = match content_type {
        "text/calendar" | "application/ics" => return "invite.ics".to_string(),
        "message/rfc822" | "message/global" => return "message.eml".to_string(),
        "text/plain" => "txt",
        "text/html" => "html",
        "text/csv" => "csv",
        "text/xml" | "application/xml" => "xml",
        "text/vcard" | "text/x-vcard" => "vcf",
        "application/json" => "json",
        "application/pdf" => "pdf",
        "application/zip" | "application/x-zip-compressed" => "zip",
        "application/gzip" | "application/x-gzip" => "gz",
        "application/x-7z-compressed" => "7z",
        "application/vnd.rar" | "application/x-rar-compressed" => "rar",
        "application/msword" => "doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.ms-excel" => "xls",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.ms-powerpoint" => "ppt",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/vnd.oasis.opendocument.text" => "odt",
        "application/vnd.oasis.opendocument.spreadsheet" => "ods",
        "application/rtf" | "text/rtf" => "rtf",
        "application/ms-tnef" | "application/vnd.ms-tnef" => "dat",
        "application/pkcs7-signature" | "application/x-pkcs7-signature" => "p7s",
        "application/pkcs7-mime" | "application/x-pkcs7-mime" => "p7m",
        "application/pgp-signature" | "application/pgp-encrypted" => "asc",
        "image/png" => "png",
        "image/jpeg" | "image/jpg" | "image/pjpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/tiff" => "tif",
        "image/svg+xml" => "svg",
        "image/heic" => "heic",
        "audio/mpeg" => "mp3",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/ogg" => "ogg",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        _ => "bin",
    };
    format!("attachment.{extension}")
}

/// Name, type, estimated size and head of an attachment, without decoding the whole of it.
fn describe(part: &MessagePart<'_>) -> RawAttachment {
    RawAttachment {
        name: attachment_name(part),
        content_type: content_type(part),
        size: estimated_size(part.encoding(), part.raw_body()),
        head: head(part.encoding(), part.raw_body()),
    }
}

/// The decoded size of a body estimated from its encoded form: base64 counts its alphabet
/// characters (line breaks, padding and stray bytes excluded) times 3/4; quoted-printable and
/// unencoded bodies count as their encoded length.
pub(crate) fn estimated_size(encoding: Encoding, raw: &[u8]) -> u64 {
    match encoding {
        Encoding::Base64 => {
            let symbols = raw
                .iter()
                .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
                .count() as u64;
            symbols * 3 / 4
        }
        Encoding::QuotedPrintable | Encoding::None => raw.len() as u64,
    }
}

/// The first decoded bytes of a body, decoding at most [`HEAD_ENCODED_BYTES`] of it.
pub(crate) fn head(encoding: Encoding, raw: &[u8]) -> Vec<u8> {
    let mut slice = &raw[..raw.len().min(HEAD_ENCODED_BYTES)];
    if encoding == Encoding::QuotedPrintable && slice.len() < raw.len() {
        // Never cut an escape ("=4D") in half.
        let tail = slice.len().saturating_sub(2);
        if let Some(at) = slice[tail..].iter().position(|&b| b == b'=') {
            slice = &slice[..tail + at];
        }
    }
    encoding
        .decode(slice)
        .iter()
        .take(HEAD_BYTES)
        .copied()
        .collect()
}

/// The calendar part that becomes [`crate::Inspection::invite`].
pub(crate) struct Invite {
    pub part: PartId,
    /// Sent as a named file (`Content-Disposition: attachment` with a file name).
    pub named_attachment: bool,
    pub text: String,
}

/// The first calendar part (text/calendar, application/ics or a `.ics` file) of at most 256 KiB
/// whose METHOD is REQUEST, CANCEL or REPLY; the part may be the whole message.
fn invite(message: &Message<'_>) -> Option<Invite> {
    message.root().parts().find_map(|part| {
        let calendar = part.is_content_type("text", "calendar")
            || part.is_content_type("application", "ics")
            || part
                .attachment_name()
                .is_some_and(|n| n.to_ascii_lowercase().ends_with(".ics"));
        if !calendar || estimated_size(part.encoding(), part.raw_body()) > MAX_INVITE_BYTES as u64 {
            return None;
        }
        let bytes = part.decoded();
        if bytes.len() > MAX_INVITE_BYTES {
            return None;
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        calendar::method(&text)?;
        let named_attachment = part
            .content_disposition()
            .is_some_and(|d| d.is_attachment())
            && part.attachment_name().is_some();
        Some(Invite {
            part: part.id(),
            named_attachment,
            text,
        })
    })
}

/// The SPF, DKIM and DMARC results of the topmost `Authentication-Results` header, only when a
/// trusted authentication server wrote it. Receiving servers prepend their verdict, so the first
/// header is the one written by the server that delivered the message to this mailbox; any further
/// one may have been written by the sender itself and proves nothing. The topmost one only counts
/// when its authserv-id names a trusted server (anyone can write a header that claims
/// `dmarc=pass`), or when it has no authserv-id and the caller trusts unnamed results (Microsoft
/// Exchange Online stamps them that way).
fn auth_results(message: &Message<'_>, limits: &InspectLimits) -> Option<AuthResults> {
    let header = message.headers().all("Authentication-Results").next()?;
    let value = String::from_utf8_lossy(header.raw_value()).to_ascii_lowercase();
    trusted_results(&value, limits).then(|| AuthResults {
        spf: outcome(&value, "spf"),
        dkim: outcome(&value, "dkim"),
        dmarc: outcome(&value, "dmarc"),
    })
}

/// True only when the trusted topmost header reports `dmarc=pass` (see [`auth_results`]).
#[cfg(test)]
fn verified(message: &Message<'_>, limits: &InspectLimits) -> bool {
    auth_results(message, limits).is_some_and(|auth| auth.dmarc == AuthOutcome::Pass)
}

/// Whether an `Authentication-Results` value (lower-cased) comes from a trusted server.
fn trusted_results(value: &str, limits: &InspectLimits) -> bool {
    match authserv_id(value) {
        Some(id) => limits.trusted_auth_servers.iter().any(|entry| {
            let suffix = entry.trim().trim_matches('.').to_ascii_lowercase();
            !suffix.is_empty() && (id == suffix || id.ends_with(&format!(".{suffix}")))
        }),
        None => limits.trust_unnamed_auth_results,
    }
}

/// The authserv-id of an `Authentication-Results` value (RFC 8601): the first token before the
/// first ';', unless that token is already a result ("spf=pass"), as Exchange Online writes it.
fn authserv_id(value: &str) -> Option<String> {
    let first = value.split(';').next().unwrap_or_default();
    let token = first.split_whitespace().next()?;
    let token = token.trim_end_matches('.');
    (!token.is_empty() && !token.contains('=')).then(|| token.to_string())
}

/// The result of one method (`spf`, `dkim`, `dmarc`) in an `Authentication-Results` value
/// (lower-cased): `method=result` as a whole token. A method may appear more than once (several
/// DKIM signatures): any pass passes, else any fail fails.
fn outcome(value: &str, method: &str) -> AuthOutcome {
    let bytes = value.as_bytes();
    let key = format!("{method}=");
    let mut found = AuthOutcome::None;
    let mut from = 0;
    while let Some(offset) = value[from..].find(&key) {
        let at = from + offset;
        from = at + key.len();
        let starts_token = at == 0 || matches!(bytes[at - 1], b' ' | b'\t' | b';' | b'\r' | b'\n');
        if !starts_token {
            continue;
        }
        let result: String = value[from..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        let this = match result.as_str() {
            "pass" => AuthOutcome::Pass,
            "fail" => AuthOutcome::Fail,
            "none" | "" => AuthOutcome::None,
            _ => AuthOutcome::Other,
        };
        found = match (found, this) {
            (AuthOutcome::Pass, _) | (_, AuthOutcome::Pass) => AuthOutcome::Pass,
            (AuthOutcome::Fail, _) | (_, AuthOutcome::Fail) => AuthOutcome::Fail,
            (AuthOutcome::Other, _) | (_, AuthOutcome::Other) => AuthOutcome::Other,
            _ => AuthOutcome::None,
        };
    }
    found
}

/// A name safe to save the attachment under: no invisible or direction characters, no path or
/// reserved characters, bounded.
pub(crate) fn safe_file_name(name: &str) -> String {
    let cleaned: String = text::strip_invisible(name)
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches(['.', ' ']);
    let mut result = text::truncate_chars(trimmed, 120);
    let stem = result
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        result.insert(0, '_');
    }
    if result.is_empty() {
        "attachment".to_string()
    } else {
        result
    }
}

pub(crate) fn attachment_bytes(raw: &[u8], index: usize) -> Option<(String, Vec<u8>)> {
    let message = parser().parse(raw)?;
    let invite = invite(&message);
    let part = listed_attachments(&message, invite.as_ref()).nth(index)?;
    Some((
        safe_file_name(&attachment_name(&part)),
        part.decoded().into_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_passing_dmarc_token_verifies() {
        let dmarc = |value: &str| outcome(value, "dmarc");
        assert_eq!(
            AuthOutcome::Pass,
            dmarc("mx.example.com; spf=pass; dmarc=pass (p=reject) header.from=example.com")
        );
        assert_eq!(
            AuthOutcome::Fail,
            dmarc("mx.example.com; dmarc=fail; x-dmarc=pass")
        );
        assert_eq!(AuthOutcome::Other, dmarc("mx.example.com; dmarc=passed"));
        assert_eq!(AuthOutcome::None, dmarc("mx.example.com; spf=pass"));
    }

    #[test]
    fn each_method_result_is_read_as_a_whole_token() {
        let value = "mx.example.com; spf=softfail smtp.mailfrom=example.com; dkim=fail header.d=other.example; dkim=pass header.d=example.com; dmarc=fail (p=none)";
        assert_eq!(AuthOutcome::Other, outcome(value, "spf"));
        assert_eq!(AuthOutcome::Pass, outcome(value, "dkim"));
        assert_eq!(AuthOutcome::Fail, outcome(value, "dmarc"));
        assert_eq!(
            AuthOutcome::Fail,
            outcome("mx.example.com;\r\n\tdkim=fail (bad signature)", "dkim")
        );
        assert_eq!(
            AuthOutcome::None,
            outcome(
                "mx.example.com; dkim=none (message not signed); comment(spf=fail)",
                "spf"
            )
        );
    }

    fn auth_with(headers: &[&str], limits: &InspectLimits) -> Option<AuthResults> {
        let mut raw = String::from("From: a@example.com\r\nSubject: s\r\n");
        for header in headers {
            raw.push_str(&format!("Authentication-Results: {header}\r\n"));
        }
        raw.push_str("\r\nbody\r\n");
        let message = parser().parse(raw.as_bytes()).expect("a message");
        auth_results(&message, limits)
    }

    #[test]
    fn auth_results_come_only_from_the_trusted_topmost_header() {
        let limits = trusting(&["google.com"], false);
        assert_eq!(
            Some(AuthResults {
                spf: AuthOutcome::Fail,
                dkim: AuthOutcome::None,
                dmarc: AuthOutcome::Fail,
            }),
            auth_with(&["mx.google.com; spf=fail; dmarc=fail (p=REJECT)"], &limits)
        );
        // A forged or untrusted topmost header is ignored, whatever it says.
        assert_eq!(
            None,
            auth_with(&["attacker.example; spf=fail; dmarc=fail"], &limits)
        );
        assert_eq!(
            None,
            auth_with(&["mx.google.com.attacker.example; dmarc=pass"], &limits)
        );
        assert_eq!(None, auth_with(&["spf=fail; dmarc=fail"], &limits));
        // A lower header (possibly written by the sender) never counts.
        assert_eq!(
            None,
            auth_with(
                &["attacker.example; dmarc=pass", "mx.google.com; dmarc=fail"],
                &limits
            )
        );
        assert_eq!(None, auth_with(&[], &limits));
        assert_eq!(
            Some(AuthOutcome::Fail),
            auth_with(&["spf=pass; dkim=fail; dmarc=pass"], &trusting(&[], true)).map(|a| a.dkim)
        );
    }

    fn trusting(servers: &[&str], unnamed: bool) -> InspectLimits {
        InspectLimits {
            trusted_auth_servers: servers.iter().map(|s| s.to_string()).collect(),
            trust_unnamed_auth_results: unnamed,
            ..InspectLimits::default()
        }
    }

    fn verified_with(headers: &[&str], limits: &InspectLimits) -> bool {
        let mut raw = String::from("From: a@example.com\r\nSubject: s\r\n");
        for header in headers {
            raw.push_str(&format!("Authentication-Results: {header}\r\n"));
        }
        raw.push_str("\r\nbody\r\n");
        let message = parser().parse(raw.as_bytes()).expect("a message");
        verified(&message, limits)
    }

    const GMAIL_PASS: &str = "mx.google.com;\r\n       dkim=pass header.i=@example.com;\r\n       spf=pass smtp.mailfrom=example.com;\r\n       dmarc=pass (p=REJECT sp=REJECT dis=NONE) header.from=example.com";

    #[test]
    fn a_trusted_server_reporting_dmarc_pass_verifies() {
        assert!(verified_with(
            &[GMAIL_PASS],
            &trusting(&["google.com"], false)
        ));
        assert!(verified_with(
            &[GMAIL_PASS],
            &trusting(&["mx.google.com"], false)
        ));
        assert!(verified_with(
            &["mx.google.com 1; dmarc=pass"],
            &trusting(&["MX.Google.com"], false)
        ));
    }

    #[test]
    fn nothing_verifies_without_trusted_servers() {
        assert!(!verified_with(&[GMAIL_PASS], &InspectLimits::default()));
        assert!(!verified_with(
            &["spf=pass smtp.mailfrom=example.com; dmarc=pass action=none"],
            &InspectLimits::default()
        ));
    }

    #[test]
    fn a_forged_authserv_id_does_not_verify() {
        let limits = trusting(&["mx.google.com", "google.com"], false);
        assert!(!verified_with(
            &["mx.google.com.attacker.example; dmarc=pass"],
            &limits
        ));
        assert!(!verified_with(&["evilgoogle.com; dmarc=pass"], &limits));
    }

    #[test]
    fn only_the_topmost_header_counts() {
        let limits = trusting(&["google.com"], false);
        assert!(!verified_with(
            &["mx.google.com; dmarc=fail", "mx.google.com; dmarc=pass"],
            &limits
        ));
        assert!(!verified_with(
            &["mx.google.com; dmarc=fail", "attacker.example; dmarc=pass"],
            &limits
        ));
        assert!(!verified_with(
            &["mx.google.com; spf=pass; dkim=pass; dmarc=fail (p=NONE)"],
            &limits
        ));
    }

    #[test]
    fn unnamed_results_verify_only_when_trusted() {
        let exchange = "spf=pass smtp.mailfrom=example.com; dkim=pass (signature was verified) header.d=example.com;dmarc=pass action=none header.from=example.com;compauth=pass reason=100";
        assert!(verified_with(&[exchange], &trusting(&[], true)));
        assert!(!verified_with(
            &[exchange],
            &trusting(&["protection.outlook.com"], false)
        ));
        assert!(!verified_with(
            &["spf=pass; dmarc=fail action=none"],
            &trusting(&[], true)
        ));
        // A named server is judged by its name, never by the unnamed flag.
        assert!(!verified_with(
            &["attacker.example; dmarc=pass"],
            &trusting(&[], true)
        ));
    }

    #[test]
    fn attachment_sizes_are_estimated_without_decoding() {
        assert_eq!(6, estimated_size(Encoding::Base64, b"TVqQ\r\nAAMA"));
        assert_eq!(4, estimated_size(Encoding::Base64, b"TVqQAA==\r\n"));
        assert_eq!(5, estimated_size(Encoding::QuotedPrintable, b"a=3Db"));
        assert_eq!(3, estimated_size(Encoding::None, b"abc"));
    }

    #[test]
    fn the_head_is_decoded_from_a_bounded_prefix() {
        assert!(head(Encoding::Base64, b"TVqQAA==").starts_with(b"MZ\x90\x00"));
        let big = "TVqQ".repeat(100_000);
        assert_eq!(HEAD_BYTES, head(Encoding::Base64, big.as_bytes()).len());
        let qp = format!("{}=4D", "a".repeat(HEAD_ENCODED_BYTES - 1));
        let decoded = head(Encoding::QuotedPrintable, qp.as_bytes());
        assert!(decoded.iter().all(|&b| b == b'a'));
    }

    #[test]
    fn file_names_are_made_safe() {
        assert_eq!("invoicefdp.exe", safe_file_name("invoice\u{202E}fdp.exe"));
        assert_eq!("_.._etc_passwd", safe_file_name("/../etc/passwd"));
        assert_eq!("_CON.txt", safe_file_name("CON.txt"));
        assert_eq!("attachment", safe_file_name(" .. "));
    }
}
