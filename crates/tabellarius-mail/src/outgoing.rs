//! What an outgoing message is made of besides its headers: the composer's HTML (generated from
//! its editor model, never pasted HTML), the inline images it embeds as `data:` URLs (sent as
//! `multipart/related` parts referenced by `cid:`), the attached files and the size limits per
//! account type.

use base64::Engine as _;

use crate::error::{MailError, MailResult, codes};

/// Largest message (attachments and inline images, decoded) an IMAP/SMTP account may send. Most
/// providers refuse more than 25 MB.
pub const IMAP_MAX_MESSAGE_BYTES: usize = 25 * 1024 * 1024;
/// Largest message a Microsoft account may send (Exchange Online's default limit, 35 MB). Above
/// [`GRAPH_INLINE_REQUEST_BYTES`] the attachments go through upload sessions.
pub const GRAPH_MAX_MESSAGE_BYTES: usize = 35 * 1024 * 1024;
/// Graph's `sendMail` request must stay under 4 MB; attachments up to this total (decoded, i.e.
/// before base64) are sent in the request itself.
pub const GRAPH_INLINE_REQUEST_BYTES: usize = 3 * 1024 * 1024;
/// Largest composer HTML accepted (inline images included, base64).
pub const MAX_HTML_BYTES: usize = 48 * 1024 * 1024;
/// Most attachments per message.
pub const MAX_ATTACHMENTS: usize = 100;

/// A file to send: attached (`content_id: None`) or embedded in the HTML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingPart {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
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

/// Image types the composer may embed (the editor shows them as `data:` URLs).
const INLINE_IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// Replaces every `src="data:image/…;base64,…"` of the composer's HTML by a `cid:` reference
/// and returns the images as inline parts. Anything else that looks like a `data:` URL is
/// refused: the composer never produces one.
pub fn extract_inline_images(html: &str, domain: &str) -> MailResult<(String, Vec<OutgoingPart>)> {
    const MARKER: &str = "src=\"data:";
    let mut out = String::with_capacity(html.len().min(64 * 1024));
    let mut parts = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find(MARKER) {
        out.push_str(&rest[..at]);
        let after = &rest[at + MARKER.len()..];
        let end = after
            .find('"')
            .ok_or_else(|| MailError::invalid("The message has a damaged image."))?;
        let url = &after[..end];
        let (meta, payload) = url
            .split_once(',')
            .ok_or_else(|| MailError::invalid("The message has a damaged image."))?;
        let content_type = meta
            .strip_suffix(";base64")
            .map(str::to_ascii_lowercase)
            .filter(|t| INLINE_IMAGE_TYPES.contains(&t.as_str()))
            .ok_or_else(|| {
                MailError::invalid("The message has an image of a type that cannot be sent.")
            })?;
        let data = base64::engine::general_purpose::STANDARD
            .decode(payload.trim())
            .map_err(|_| MailError::invalid("The message has a damaged image."))?;
        let content_id = format!("{}@{}", uuid::Uuid::new_v4().simple(), domain);
        let extension = content_type.rsplit('/').next().unwrap_or("png");
        let extension = if extension == "jpeg" {
            "jpg"
        } else {
            extension
        };
        out.push_str(&format!("src=\"cid:{content_id}\""));
        parts.push(OutgoingPart {
            name: format!("image{:03}.{extension}", parts.len() + 1),
            content_type,
            data,
            content_id: Some(content_id),
        });
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok((out, parts))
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

    #[test]
    fn data_images_become_cid_parts() {
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG-bytes");
        let html = format!(
            "<p>Hi <img src=\"data:image/png;base64,{png}\" alt=\"x\"> and <img src=\"data:image/jpeg;base64,{png}\"></p>"
        );
        let (out, parts) = extract_inline_images(&html, "example.com").unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].content_type, "image/png");
        assert_eq!(parts[0].data, b"\x89PNG-bytes");
        assert_eq!(parts[1].name, "image002.jpg");
        let cid = parts[0].content_id.as_deref().unwrap();
        assert!(cid.ends_with("@example.com"));
        assert!(out.contains(&format!("src=\"cid:{cid}\"")));
        assert!(!out.contains("data:"));
        assert!(out.ends_with("</p>"));
    }

    #[test]
    fn other_data_urls_are_refused() {
        for html in [
            "<img src=\"data:text/html;base64,PHNjcmlwdD4=\">",
            "<img src=\"data:image/svg+xml;base64,PHN2Zz4=\">",
            "<img src=\"data:image/png,raw\">",
            "<img src=\"data:image/png;base64,***\">",
            "<img src=\"data:image/png;base64,AAAA",
        ] {
            assert!(
                extract_inline_images(html, "example.com").is_err(),
                "{html}"
            );
        }
        let (same, parts) = extract_inline_images("<p>no images</p>", "example.com").unwrap();
        assert_eq!(same, "<p>no images</p>");
        assert!(parts.is_empty());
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
}
