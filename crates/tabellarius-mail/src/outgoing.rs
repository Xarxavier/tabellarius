//! What an outgoing message is made of besides its headers: the composer's HTML (generated from
//! its editor model, never pasted HTML), the inline images it embeds as `data:` URLs (sent as
//! `multipart/related` parts referenced by `cid:`), the attached files and the size limits per
//! account type.

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use bytes::Bytes;

use crate::error::{MailError, MailResult, codes};

/// Largest message an IMAP/SMTP account may send, measured on the encoded MIME bytes (base64
/// included). Most providers refuse more than 25 MB.
pub const IMAP_MAX_MESSAGE_BYTES: usize = 25 * 1024 * 1024;
/// Largest message a Microsoft account may send (Exchange Online's default limit, 35 MB). Files
/// that do not fit in one Graph request go through a draft and upload sessions.
pub const GRAPH_MAX_MESSAGE_BYTES: usize = 35 * 1024 * 1024;
/// Graph refuses requests over 4 MB; JSON bodies (files as base64 included) are kept under this,
/// with room left for the request line and headers.
pub const GRAPH_REQUEST_BUDGET_BYTES: usize = 4_000_000 - 64 * 1024;
/// Largest composer HTML accepted (inline images included, base64).
pub const MAX_HTML_BYTES: usize = 48 * 1024 * 1024;
/// Most bytes of composer files an account may keep staged (in drafts or not yet sent).
pub const MAX_STAGED_BYTES_PER_ACCOUNT: u64 = 256 * 1024 * 1024;
/// Largest signature HTML accepted (embedded images included, base64).
pub const MAX_SIGNATURE_HTML_BYTES: usize = 2 * 1024 * 1024;
/// Most signatures per account.
pub const MAX_SIGNATURES_PER_ACCOUNT: usize = 50;
/// Longest signature name (characters).
pub const MAX_SIGNATURE_NAME_CHARS: usize = 64;
/// Most attachments per message.
pub const MAX_ATTACHMENTS: usize = 100;

/// A file to send: attached (`content_id: None`) or embedded in the HTML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingPart {
    pub name: String,
    pub content_type: String,
    /// Shared, so Graph upload chunks and the MIME body need no copies.
    pub data: Bytes,
    /// Set for inline images (`<img src="cid:…">`), without angle brackets.
    pub content_id: Option<String>,
}

/// The body of an outgoing message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutgoingBody {
    /// Plain text (the alternative the composer derived from its HTML, or the only body).
    pub text: String,
    /// Full HTML document with `cid:` references, or `None` for a plain-text message.
    pub html: Option<String>,
    pub inline: Vec<OutgoingPart>,
    pub attachments: Vec<OutgoingPart>,
}

impl OutgoingBody {
    /// Decoded bytes of every file (inline images and attachments).
    pub fn file_bytes(&self) -> usize {
        self.inline
            .iter()
            .chain(&self.attachments)
            .map(|p| p.data.len())
            .sum()
    }
}

/// What a reply or forward answers: the original's Message-ID and its `References` (ids without
/// angle brackets), so the new message stays in the original's thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Thread {
    pub in_reply_to: String,
    pub references: Vec<String>,
}

/// Image types the composer may embed (the editor shows them as `data:` URLs).
const INLINE_IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// Elements the composer's editor produces; everything else is dropped (scripts and styles with
/// their content).
const ALLOWED_TAGS: [&str; 30] = [
    "a",
    "b",
    "blockquote",
    "br",
    "code",
    "del",
    "div",
    "em",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "img",
    "li",
    "mark",
    "ol",
    "p",
    "pre",
    "s",
    "span",
    "strike",
    "strong",
    "sub",
    "sup",
    "u",
    "ul",
];
/// Elements removed together with their content.
const DROPPED_WITH_CONTENT: [&str; 9] = [
    "script", "style", "template", "noscript", "iframe", "object", "embed", "svg", "math",
];
/// CSS properties the editor writes (`<span style>` for text color and size).
const ALLOWED_STYLE_PROPERTIES: [&str; 2] = ["color", "font-size"];

#[derive(Default)]
struct InlineImages {
    parts: Vec<OutgoingPart>,
    error: Option<MailError>,
}

fn damaged() -> MailError {
    MailError::invalid("The message has a damaged image.")
}

/// Decodes `data:image/…;base64,…` into an inline part referenced as `cid:`.
fn inline_image(url: &str, domain: &str, index: usize) -> MailResult<OutgoingPart> {
    let (meta, payload) = url
        .trim()
        .get("data:".len()..)
        .and_then(|rest| rest.split_once(','))
        .ok_or_else(damaged)?;
    let content_type = meta
        .strip_suffix(";base64")
        .map(str::to_ascii_lowercase)
        .filter(|t| INLINE_IMAGE_TYPES.contains(&t.as_str()))
        .ok_or_else(|| {
            MailError::invalid("The message has an image of a type that cannot be sent.")
        })?;
    let compact: String = payload
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let data = base64::engine::general_purpose::STANDARD
        .decode(compact)
        .map_err(|_| damaged())?;
    let extension = match content_type.rsplit('/').next().unwrap_or("png") {
        "jpeg" => "jpg",
        other => other,
    };
    Ok(OutgoingPart {
        name: format!("image{:03}.{extension}", index + 1),
        content_type,
        data: data.into(),
        content_id: Some(format!("{}@{}", uuid::Uuid::new_v4().simple(), domain)),
    })
}

/// Rewrites the `src` of `<img>` elements (only real elements reach it: ammonia calls it with
/// the attributes of the parsed tree) and drops every other risky attribute value.
struct AttributeGuard {
    found: Arc<Mutex<InlineImages>>,
    /// `Some`: images become `cid:` parts with ids in this domain (sending); `None`: they stay
    /// embedded `data:` URLs, checked and normalized (stored signatures).
    domain: Option<String>,
}

impl AttributeGuard {
    fn image(&self, value: &str) -> Option<String> {
        let mut images = self.found.lock().unwrap_or_else(|e| e.into_inner());
        if images.error.is_some() {
            return None;
        }
        let index = images.parts.len();
        let domain = self.domain.as_deref().unwrap_or("localhost");
        match inline_image(value, domain, index) {
            Ok(part) => {
                let src = if self.domain.is_some() {
                    format!("cid:{}", part.content_id.as_deref().unwrap_or_default())
                } else {
                    format!(
                        "data:{};base64,{}",
                        part.content_type,
                        base64::engine::general_purpose::STANDARD.encode(&part.data)
                    )
                };
                images.parts.push(part);
                Some(src)
            }
            Err(e) => {
                images.error = Some(e);
                None
            }
        }
    }
}

impl AttributeGuard {
    fn filter<'a>(&self, element: &str, attribute: &str, value: &'a str) -> Option<Cow<'a, str>> {
        // URL parsers drop ASCII whitespace and controls (`da	ta:`, a leading C0 control), so
        // schemes are checked on the value without them.
        let compact: String = value
            .chars()
            .filter(|c| !c.is_ascii_whitespace() && !c.is_ascii_control())
            .collect::<String>()
            .to_ascii_lowercase();
        let is_data = compact.starts_with("data:");
        match (element, attribute) {
            // Links: only web and mail addresses (ammonia allows `data` for images).
            ("a", "href") => ["http:", "https:", "mailto:"]
                .iter()
                .any(|scheme| compact.starts_with(scheme))
                .then_some(Cow::Borrowed(value)),
            ("img", "src") if is_data => self.image(value).map(Cow::Owned),
            // Only embedded images: no remote images (tracking pixels), no other references.
            ("img", "src") => None,
            _ if is_data => None,
            (_, "style") => {
                let lower = value.to_ascii_lowercase();
                let risky = ["url(", "\\", "expression", "@import", "image-set"]
                    .iter()
                    .any(|p| lower.contains(p));
                (!risky).then_some(Cow::Borrowed(value))
            }
            _ => Some(Cow::Borrowed(value)),
        }
    }
}

/// The composer's HTML as it is sent: parsed as HTML and rebuilt from an allowlist (the
/// composer's own elements, `http`/`https`/`mailto` links, text color and size), whatever the
/// webview handed over. Scripts, event handlers, remote images, CSS `url()` and every other
/// `data:` URL are removed; the `data:` images of real `<img>` elements become `cid:` parts
/// (text that merely looks like an image tag stays text).
pub fn prepare_html(fragment: &str, domain: &str) -> MailResult<(String, Vec<OutgoingPart>)> {
    clean_html(fragment, Some(domain))
}

/// A signature's HTML as it is stored: the same allowlist as [`prepare_html`], its embedded
/// images checked (PNG, JPEG, GIF or WebP `data:` URLs; never remote) and kept embedded. They
/// become `cid:` parts when a message that contains the signature is sent.
pub fn sanitize_signature_html(fragment: &str) -> MailResult<String> {
    clean_html(fragment, None).map(|(html, _)| html)
}

fn clean_html(fragment: &str, domain: Option<&str>) -> MailResult<(String, Vec<OutgoingPart>)> {
    let found = Arc::new(Mutex::new(InlineImages::default()));
    let html = ammonia::Builder::empty()
        .add_tags(ALLOWED_TAGS)
        .clean_content_tags(DROPPED_WITH_CONTENT.into_iter().collect())
        .add_tag_attributes("a", ["href", "title"])
        .add_tag_attributes("img", ["src", "alt", "width", "height"])
        .add_tag_attributes("ol", ["start"])
        .add_tag_attributes("span", ["style"])
        .filter_style_properties(ALLOWED_STYLE_PROPERTIES.into_iter().collect())
        .url_schemes(["http", "https", "mailto", "data"].into_iter().collect())
        .url_relative(ammonia::UrlRelative::Deny)
        .link_rel(Some("noopener noreferrer"))
        .strip_comments(true)
        .attribute_filter({
            let guard = AttributeGuard {
                found: Arc::clone(&found),
                domain: domain.map(str::to_string),
            };
            move |element, attribute, value| guard.filter(element, attribute, value)
        })
        .clean(fragment)
        .to_string();
    let mut images = found.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(error) = images.error.take() {
        return Err(error);
    }
    Ok((html, std::mem::take(&mut images.parts)))
}

/// Wraps the composer's HTML fragment in a minimal document.
pub fn html_document(fragment: &str) -> String {
    format!(
        "<!DOCTYPE html>\r\n<html><head><meta charset=\"utf-8\"></head><body>{fragment}</body></html>\r\n"
    )
}

/// A MIME type as given by the webview, or `application/octet-stream` when it is not a plain
/// `type/subtype` (no parameters, no line breaks).
pub fn clean_content_type(content_type: &str) -> String {
    let t = content_type.trim().to_ascii_lowercase();
    let token = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
    };
    match t.split_once('/') {
        Some((a, b)) if token(a) && token(b) => t,
        _ => "application/octet-stream".to_string(),
    }
}

/// Characters of `n` bytes as base64.
pub fn base64_len(n: usize) -> usize {
    n.div_ceil(3) * 4
}

/// Bytes of `n` bytes as a base64 MIME body (lines of 76 characters and CRLF).
pub fn mime_base64_len(n: usize) -> usize {
    let encoded = base64_len(n);
    encoded + encoded.div_ceil(76) * 2
}

/// Whether a Graph JSON body of this many bytes may be sent in one request.
pub fn fits_graph_request(json_bytes: usize) -> bool {
    json_bytes <= GRAPH_REQUEST_BUDGET_BYTES
}

/// Refuses a file that would take the account's staged files past
/// [`MAX_STAGED_BYTES_PER_ACCOUNT`].
pub fn check_staged_total(already_staged: u64, adding: usize) -> MailResult<()> {
    if already_staged.saturating_add(adding as u64) > MAX_STAGED_BYTES_PER_ACCOUNT {
        return Err(MailError::new(
            codes::TOO_LARGE,
            "Too many attached files are waiting in drafts of this account. Send or discard some drafts first.",
        ));
    }
    Ok(())
}

/// Refuses a message whose files exceed the account's limit.
pub fn check_size(total: usize, limit: usize) -> MailResult<()> {
    if total > limit {
        return Err(MailError::new(
            codes::TOO_LARGE,
            format!(
                "The attachments are too large to send from this account ({} MB at most).",
                limit / (1024 * 1024)
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(data: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(data)
    }

    #[test]
    fn data_images_become_cid_parts() {
        let png = b64(b"\x89PNG-bytes");
        let html = format!(
            "<p>Hi <img src=\"data:image/png;base64,{png}\" alt=\"x\"> and <img src=\"data:image/jpeg;base64,{png}\"></p>"
        );
        let (out, parts) = prepare_html(&html, "example.com").unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].content_type, "image/png");
        assert_eq!(parts[0].data.as_ref(), b"\x89PNG-bytes");
        assert_eq!(parts[1].name, "image002.jpg");
        let cid = parts[0].content_id.as_deref().unwrap();
        assert!(cid.ends_with("@example.com"));
        assert!(out.contains(&format!("src=\"cid:{cid}\"")), "{out}");
        assert!(!out.contains("data:"));
        assert!(out.ends_with("</p>"));
    }

    #[test]
    fn text_that_looks_like_an_image_tag_stays_text() {
        let png = b64(b"\x89PNG");
        // What the editor serializes when someone types an image tag as text.
        let html = format!(
            "<p>&lt;img src=\"data:image/png;base64,{png}\"&gt; and &lt;img src=\"data:text/html,x\"&gt;</p>"
        );
        let (out, parts) = prepare_html(&html, "example.com").unwrap();
        assert!(parts.is_empty());
        assert!(
            out.contains("&lt;img src=\"data:image/png;base64,"),
            "{out}"
        );
        assert!(out.contains("data:text/html,x"), "{out}");
        assert!(!out.contains("cid:"));
    }

    #[test]
    fn other_data_urls_in_images_are_refused() {
        for html in [
            "<img src=\"data:text/html;base64,PHNjcmlwdD4=\">",
            "<img src=\"data:image/svg+xml;base64,PHN2Zz4=\">",
            "<img src=\"data:image/png,raw\">",
            "<img src=\"data:image/png;base64,***\">",
        ] {
            assert!(prepare_html(html, "example.com").is_err(), "{html}");
        }
        let (same, parts) = prepare_html("<p>no images</p>", "example.com").unwrap();
        assert_eq!(same, "<p>no images</p>");
        assert!(parts.is_empty());
    }

    #[test]
    fn signatures_keep_their_images_embedded_through_the_same_allowlist() {
        let png = b64(b"\x89PNG-logo");
        let html = format!(
            "<p onclick=\"x()\">Ana <b>Example</b><script>alert(1)</script></p>             <p><img src=\"data:image/png;base64,{png}\" alt=\"logo\">              <img src=\"https://tracker.example.com/p.gif\">              <a href=\"javascript:alert(1)\">js</a> <a href=\"https://example.com\">site</a></p>"
        );
        let clean = sanitize_signature_html(&html).unwrap();
        assert!(
            clean.contains(&format!("src=\"data:image/png;base64,{png}\"")),
            "{clean}"
        );
        for absent in ["onclick", "script", "tracker", "javascript", "cid:"] {
            assert!(!clean.contains(absent), "{absent} in {clean}");
        }
        assert!(clean.contains("href=\"https://example.com\""));
        // Only image types the composer can send.
        assert!(
            sanitize_signature_html("<img src=\"data:image/svg+xml;base64,PHN2Zz4=\">").is_err()
        );
        // Sending a message that contains it turns the image into a cid part.
        let (sent, parts) = prepare_html(&clean, "example.com").unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].data.as_ref(), b"\x89PNG-logo");
        assert!(sent.contains("src=\"cid:"));
    }

    #[test]
    fn obfuscated_data_and_script_links_are_dropped() {
        for href in [
            "da\tta:text/html,<script>alert(1)</script>",
            "\u{1}data:text/html,x",
            " \u{7f}data:text/html,x",
            "d\nata:text/html,x",
            "java\tscript:alert(1)",
            "\u{0}javascript:alert(1)",
            "vbscript:x",
            "file:///c:/x",
        ] {
            let html = format!("<a href=\"{href}\">x</a>");
            for (out, kind) in [
                (prepare_html(&html, "example.com").unwrap().0, "send"),
                (sanitize_signature_html(&html).unwrap(), "signature"),
            ] {
                assert!(!out.contains("href"), "{kind}: {href:?} kept in {out}");
            }
        }
        for href in [
            "https://example.com/a",
            "HTTP://example.com",
            "mailto:a@example.com",
        ] {
            let html = format!("<a href=\"{href}\">x</a>");
            assert!(
                prepare_html(&html, "example.com")
                    .unwrap()
                    .0
                    .contains("href="),
                "{href}"
            );
        }
    }

    #[test]
    fn the_html_is_rebuilt_from_an_allowlist() {
        let html = concat!(
            "<p onclick=\"steal()\">Hi<script>alert(1)</script><style>p{color:red}</style></p>",
            "<img src=\"https://tracker.example.com/pixel.gif\" alt=\"t\">",
            "<img src=\"cid:other@example.com\">",
            "<a href=\"javascript:alert(1)\">js</a>",
            "<a href=\"data:text/html,x\">data</a>",
            "<a href=\"https://example.com/a\">ok</a>",
            "<a href=\"mailto:a@example.com\">mail</a>",
            "<span style=\"color: #ff0000; font-size: 18px; position: fixed\">red</span>",
            "<span style=\"color: red; background-image: url(https://tracker.example.com/x)\">bg</span>",
            "<span style=\"color: u\\72l(https://tracker.example.com/y)\">esc</span>",
            "<iframe src=\"https://example.com\"></iframe><form><input value=\"x\"></form>",
            "<!-- comment --><ul><li>one</li></ul><ol start=\"3\"><li>three</li></ol>",
            "<blockquote>quoted</blockquote><s>gone</s><u>under</u>",
        );
        let (out, parts) = prepare_html(html, "example.com").unwrap();
        assert!(parts.is_empty());
        for absent in [
            "onclick",
            "script",
            "alert",
            "style>",
            "tracker",
            "javascript",
            "data:",
            "cid:",
            "position",
            "iframe",
            "form",
            "input",
            "comment",
            "url(",
            "\\72",
        ] {
            assert!(!out.contains(absent), "{absent} in {out}");
        }
        for present in [
            "<p>Hi</p>",
            "href=\"https://example.com/a\"",
            "rel=\"noopener noreferrer\"",
            "href=\"mailto:a@example.com\"",
            "color:#ff0000",
            "font-size:18px",
            "<ol start=\"3\">",
            "<blockquote>quoted</blockquote>",
            "<u>under</u>",
        ] {
            assert!(
                out.replace(": ", ":").contains(present),
                "{present} not in {out}"
            );
        }
    }

    #[test]
    fn content_types_are_plain_tokens() {
        assert_eq!(clean_content_type("Application/PDF"), "application/pdf");
        assert_eq!(
            clean_content_type("text/html; charset=utf-8"),
            "application/octet-stream"
        );
        assert_eq!(
            clean_content_type("text/plain\r\nX-Evil: 1"),
            "application/octet-stream"
        );
        assert_eq!(clean_content_type(""), "application/octet-stream");
    }

    #[test]
    fn size_limits() {
        assert!(check_size(IMAP_MAX_MESSAGE_BYTES, IMAP_MAX_MESSAGE_BYTES).is_ok());
        assert_eq!(
            check_size(IMAP_MAX_MESSAGE_BYTES + 1, IMAP_MAX_MESSAGE_BYTES)
                .unwrap_err()
                .code,
            codes::TOO_LARGE
        );
    }

    #[test]
    fn staged_files_are_capped_per_account() {
        let cap = MAX_STAGED_BYTES_PER_ACCOUNT;
        assert!(check_staged_total(0, 1024).is_ok());
        assert!(check_staged_total(cap - 10, 10).is_ok());
        assert_eq!(
            check_staged_total(cap - 10, 11).unwrap_err().code,
            codes::TOO_LARGE
        );
        assert!(check_staged_total(u64::MAX, 1).is_err());
    }

    #[test]
    fn encoded_sizes() {
        assert_eq!(base64_len(0), 0);
        assert_eq!(base64_len(1), 4);
        assert_eq!(base64_len(3), 4);
        assert_eq!(base64_len(4), 8);
        // 57 bytes fill one 76-character line.
        assert_eq!(mime_base64_len(57), 78);
        assert_eq!(mime_base64_len(58), 78 + 6);
        let encoded = b64(&vec![7u8; 1000]);
        assert_eq!(base64_len(1000), encoded.len());
    }

    #[test]
    fn three_mib_of_files_no_longer_fit_one_graph_request() {
        // Before: up to 3 MiB (decoded) went in one sendMail, i.e. 4 MiB of base64.
        assert!(!fits_graph_request(base64_len(3 * 1024 * 1024)));
        assert!(fits_graph_request(base64_len(2 * 1024 * 1024 + 512 * 1024)));
        assert!(fits_graph_request(GRAPH_REQUEST_BUDGET_BYTES));
        assert!(!fits_graph_request(GRAPH_REQUEST_BUDGET_BYTES + 1));
        const { assert!(GRAPH_REQUEST_BUDGET_BYTES < 4_000_000) };
    }
}
