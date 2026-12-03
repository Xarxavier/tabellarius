//! Behavior tests: hidden-text detection on HTML bodies, the deception checks and the whole
//! pipeline on raw RFC 822 messages. Ported from a reference implementation, with expectations
//! adapted to the typed findings.

mod end_to_end;
mod hidden_content;
mod html_body;
mod invitations;

use crate::html::{self, HtmlBodyText};
use crate::{Finding, HiddenSegment, InspectLimits, Inspection, body, inspect};

/// Visible text, all hidden text kept, and the raw result.
pub(super) fn extract(html: &str) -> (String, String, HtmlBodyText) {
    let result = html::extract(html);
    let visible = body::to_text(&body::from_events(&result.events));
    let hidden = result
        .hidden
        .iter()
        .map(|(_, h)| h.kept.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    (visible, hidden, result)
}

pub(super) fn assert_hidden(html: &str) {
    let (visible, hidden, _) = extract(&format!(
        "<html><body><p>Visible start</p>{html}<p>Visible end</p></body></html>"
    ));
    assert!(!visible.contains("SECRET"), "visible: {visible} <- {html}");
    assert!(hidden.contains("SECRET"), "hidden: {hidden} <- {html}");
    assert!(visible.contains("Visible start"), "{visible} <- {html}");
}

pub(super) fn assert_visible(html: &str) {
    let (visible, hidden, _) = extract(&format!("<html><body>{html}</body></html>"));
    assert!(visible.contains("SHOWN"), "visible: {visible} <- {html}");
    assert!(!hidden.contains("SHOWN"), "hidden: {hidden} <- {html}");
}

/// RFC 2231 value for a non-ASCII parameter.
fn encode_parameter(value: &str) -> String {
    if value.is_ascii() && !value.contains(['"', '\\']) {
        return format!("=\"{value}\"");
    }
    let encoded: String = value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_' {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    format!("*=utf-8''{encoded}")
}

/// A message builder for tests.
pub(super) struct Mail {
    pub from: String,
    pub reply_to: Option<String>,
    pub subject: String,
    pub extra_headers: Vec<String>,
    pub html: Option<String>,
    pub plain: Option<String>,
    pub attachments: Vec<(String, String, Vec<u8>)>,
    pub calendar: Option<String>,
}

impl Default for Mail {
    fn default() -> Self {
        Mail {
            from: "Billing <billing@example.com>".into(),
            reply_to: None,
            subject: "Invoice".into(),
            extra_headers: Vec::new(),
            html: None,
            plain: None,
            attachments: Vec::new(),
            calendar: None,
        }
    }
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

impl Mail {
    pub fn html(html: &str) -> Self {
        Mail {
            html: Some(html.into()),
            ..Mail::default()
        }
    }

    pub fn plain(text: &str) -> Self {
        Mail {
            plain: Some(text.into()),
            ..Mail::default()
        }
    }

    fn text_part(content_type: &str, body: &str) -> String {
        format!(
            "Content-Type: {content_type}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
            base64(body.as_bytes())
        )
    }

    pub fn build(&self) -> Vec<u8> {
        let mut out = format!(
            "From: {}\r\nTo: Ana <ana@example.com>\r\nSubject: =?utf-8?B?{}?=\r\nMIME-Version: 1.0\r\n",
            self.from,
            base64(self.subject.as_bytes())
        );
        if let Some(reply_to) = &self.reply_to {
            out.push_str(&format!("Reply-To: {reply_to}\r\n"));
        }
        for header in &self.extra_headers {
            out.push_str(header);
            out.push_str("\r\n");
        }
        let mut bodies = Vec::new();
        if let Some(plain) = &self.plain {
            bodies.push(Self::text_part("text/plain", plain));
        }
        if let Some(html) = &self.html {
            bodies.push(Self::text_part("text/html", html));
        }
        let alternative = if bodies.len() == 1 {
            bodies.remove(0)
        } else {
            let mut part =
                "Content-Type: multipart/alternative; boundary=\"alt\"\r\n\r\n".to_string();
            for body in &bodies {
                part.push_str("--alt\r\n");
                part.push_str(body);
            }
            part.push_str("--alt--\r\n");
            part
        };
        let mut extra = Vec::new();
        if let Some(calendar) = &self.calendar {
            extra.push(format!(
                "Content-Type: text/calendar; method=REQUEST; charset=utf-8\r\n\r\n{calendar}\r\n"
            ));
        }
        for (name, content_type, bytes) in &self.attachments {
            extra.push(format!(
                "Content-Type: {content_type}\r\nContent-Disposition: attachment; filename{}\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
                encode_parameter(name),
                base64(bytes)
            ));
        }
        if extra.is_empty() {
            out.push_str(&alternative);
        } else {
            out.push_str("Content-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n--mix\r\n");
            out.push_str(&alternative);
            for part in extra {
                out.push_str("--mix\r\n");
                out.push_str(&part);
            }
            out.push_str("--mix--\r\n");
        }
        out.into_bytes()
    }

    pub fn inspect(&self) -> Inspection {
        inspect(&self.build(), &InspectLimits::default())
    }
}

pub(super) fn findings(inspection: &Inspection) -> Vec<Finding> {
    inspection
        .assessment
        .as_ref()
        .map(|a| a.findings.clone())
        .unwrap_or_default()
}

pub(super) fn body_text(inspection: &Inspection) -> String {
    body::to_text(&inspection.body)
}

/// The text segments of every hidden layer, joined.
pub(super) fn layers_text(inspection: &Inspection) -> String {
    inspection
        .assessment
        .iter()
        .flat_map(|a| &a.hidden_layers)
        .flat_map(|l| &l.segments)
        .filter_map(|s| match s {
            HiddenSegment::Text { text } => Some(text.as_str()),
            HiddenSegment::Invisible { .. } => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn outgoing_attachments_use_the_same_risk_list() {
    assert_eq!(
        crate::outgoing_attachment_risk("setup.exe", "application/octet-stream", b"").as_deref(),
        Some("Windows program (.exe)")
    );
    assert!(crate::outgoing_attachment_risk("Invoice.pdf.js", "", b"").is_some());
    assert!(
        crate::outgoing_attachment_risk("report.pdf", "application/pdf", b"MZ\x90\x00").is_some()
    );
    assert!(crate::outgoing_attachment_risk("report.pdf", "application/pdf", b"%PDF").is_none());
    assert!(crate::outgoing_attachment_risk("photo.png", "image/png", b"\x89PNG").is_none());
}
