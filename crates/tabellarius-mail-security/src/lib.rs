//! Mail security pipeline: MIME parsing, a sanitized text-only body and the hidden-content /
//! phishing detector.
//!
//! [`inspect`] turns a raw RFC 822 message into an [`Inspection`]: the visible text as paragraphs
//! of inert inlines (links carry their text only), the attachments with the risky ones blocked,
//! the remote images it references (never fetched), and, when something is hidden or disguised, a
//! [`SecurityAssessment`] with typed findings and the hidden content decoded as inert text.
//!
//! [`apply_trusted_sender`] adjusts an assessment for a sender the user trusts, at read time.
//!
//! Everything is bounded: input sizes ([`InspectLimits`]), MIME depth and part count, HTML
//! nesting, style rules and selector matching work, links, previews. When a bound stops the
//! analysis, the unchecked part is never shown as if it were safe and the message is flagged.

mod body;
mod calendar;
mod deception;
mod html;
mod mime;
mod model;
mod report;
mod style;
mod text;
mod trust;
mod unicode;

pub use model::*;
pub use trust::apply_trusted_sender;

use deception::{alternative_mismatch, attachment_risk, is_archive};
use report::Report;

/// True for characters a one-line label (a folder name, a header) must never show: every
/// control (line breaks too), format characters (bidi overrides and isolates, zero-width), the
/// tag block, private use, noncharacters and line/paragraph separators.
pub fn is_hidden_in_a_label(c: char) -> bool {
    c.is_control() || text::is_invisible(c)
}

/// More attachments than this is unusual enough to flag.
const MANY_ATTACHMENTS: usize = 20;

/// Characters of visible text in [`Inspection::preview`].
const PREVIEW_CHARS: usize = 200;

/// Largest message inspected (50 MiB). Larger ones are not parsed: callers should not even fetch
/// them, and show [`Inspection::too_large`] instead.
pub const MAX_MESSAGE_BYTES: usize = 50 * 1024 * 1024;

impl Inspection {
    /// The inspection of a message too large to download or check: one neutral paragraph and an
    /// [`UncheckedReason::TooLarge`] warning. `size_bytes` is the size the server reports.
    pub fn too_large(size_bytes: u64) -> Inspection {
        let megabytes = size_bytes.div_ceil(1024 * 1024);
        Inspection::unchecked(
            format!(
                "This message is {megabytes} MB, over the 50 MB limit, so it was not downloaded or checked."
            ),
            UncheckedReason::TooLarge,
        )
    }

    /// The inspection of a message the inspector itself failed on (a fault or a time limit, seen
    /// by the caller): one neutral paragraph and an [`UncheckedReason::InspectionFailed`] warning.
    /// Stored like any result, so the message is not fetched and checked again on every sync.
    pub fn unchecked_failure() -> Inspection {
        Inspection::unchecked(
            "This message could not be checked.".to_string(),
            UncheckedReason::InspectionFailed,
        )
    }

    fn unchecked(text: String, reason: UncheckedReason) -> Inspection {
        let mut report = Report::default();
        report.add(Finding::Unchecked {
            severity: Severity::Warning,
            reason,
        });
        Inspection {
            body: body::from_plain(&text),
            preview: text,
            assessment: report.assessment(),
            attachments: Vec::new(),
            images: Vec::new(),
            invite: None,
            verified: false,
            auth: None,
            auth_checked: true,
        }
    }
}

/// Inspects a raw RFC 822 message. Never fails: an unparsable message yields an empty body, one
/// over [`MAX_MESSAGE_BYTES`] yields [`Inspection::too_large`].
pub fn inspect(raw_rfc822: &[u8], limits: &InspectLimits) -> Inspection {
    if raw_rfc822.len() > MAX_MESSAGE_BYTES {
        return Inspection::too_large(raw_rfc822.len() as u64);
    }
    let mail = mime::parse(raw_rfc822, limits);
    let mut report = Report::default();
    let mut images = Vec::new();

    // The body a reader sees, and its raw text (invisible characters still in it).
    let (body, raw_visible, source) = match &mail.html {
        Some((html, cut)) => {
            let extracted = html::extract(html);
            let unparsed = extracted.unparsed || *cut;
            let mut body = body::from_events(&extracted.events);
            if unparsed && body.is_empty() {
                body = body::unchecked();
            }
            let visible = body::to_text(&body);
            hidden_html(&extracted, &mut report);
            for (flag, reason) in [
                (unparsed, UncheckedReason::UnparsedHtml),
                (extracted.unchecked_css, UncheckedReason::UncheckedCss),
                (extracted.links_truncated, UncheckedReason::LinksTruncated),
            ] {
                if flag {
                    report.add(Finding::Unchecked {
                        severity: Severity::Warning,
                        reason,
                    });
                }
            }
            deception::links(&extracted.links, &mut report);
            if let Some(plain) = &mail.plain {
                alternative_mismatch(&visible, plain, &mut report);
            }
            images = extracted
                .images
                .iter()
                .map(|source| ExternalImage {
                    source: source.clone(),
                })
                .collect();
            let raw_visible: String = extracted
                .events
                .iter()
                .filter_map(|event| match event {
                    html::BodyEvent::Text(t)
                    | html::BodyEvent::Link(_, t)
                    | html::BodyEvent::PreText(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ");
            (body, raw_visible, html.as_str())
        }
        None => {
            let plain = mail.plain.as_deref().unwrap_or_default();
            (body::from_plain(plain), plain.to_string(), plain)
        }
    };
    let visible = body::to_text(&body);

    // On the raw text, before any normalization: invisible characters count wherever they are
    // (hidden text and markup included).
    let scanned = format!(
        "{}\n{}\n{}\n{}",
        mail.subject,
        mail.from_display,
        source,
        if mail.html.is_some() {
            mail.plain.as_deref().unwrap_or_default()
        } else {
            ""
        }
    );
    invisible_unicode(&scanned, &raw_visible, &mut report);
    deception::lookalike_words(&scanned, &mut report);
    deception::text_domains(&visible, &mut report);
    deception::headers(mail.from.as_ref(), &mail.reply_to, &mut report);

    let attachments = mail
        .attachments
        .iter()
        .enumerate()
        .map(|(index, attachment)| {
            let name = text::strip_invisible(&attachment.name);
            let risk =
                attachment_risk(&attachment.name, &attachment.content_type, &attachment.head);
            let blocked_reason = risk.map(|risk| {
                let reason = blocked_reason(&risk);
                report.add(Finding::RiskyAttachment {
                    severity: Severity::Critical,
                    file_name: text::truncate_chars(&name, 200),
                    actual_extension: risk.actual_extension,
                    actual_type: risk.actual_type,
                    disguised_as: risk.disguised_as,
                });
                reason
            });
            if blocked_reason.is_none()
                && is_archive(&attachment.name, &attachment.content_type, &attachment.head)
            {
                report.add(Finding::Unchecked {
                    severity: Severity::Warning,
                    reason: UncheckedReason::ArchiveNotScanned,
                });
            }
            AttachmentInfo {
                index,
                name,
                size: attachment.size,
                content_type: attachment.content_type.clone(),
                blocked_reason,
            }
        })
        .collect::<Vec<_>>();
    if attachments.len() > MANY_ATTACHMENTS {
        report.add(Finding::Unchecked {
            severity: Severity::Warning,
            reason: UncheckedReason::ManyAttachments,
        });
    }

    Inspection {
        preview: text::snippet(&visible, PREVIEW_CHARS),
        body,
        assessment: report.assessment(),
        attachments,
        images,
        invite: mail.invite,
        verified: mail
            .auth
            .is_some_and(|auth| auth.dmarc == AuthOutcome::Pass),
        auth: mail.auth,
        auth_checked: true,
    }
}

/// Bytes of the attachment at `index` (same indexing as [`Inspection::attachments`]) and a file
/// name safe to save it under; `None` if absent.
pub fn attachment_bytes(raw_rfc822: &[u8], index: usize) -> Option<(String, Vec<u8>)> {
    mime::attachment_bytes(raw_rfc822, index)
}

/// Why a file the user attaches to an outgoing message is risky, worded like a received
/// attachment's `blocked_reason` (same list and checks: extension, disguise, declared executable
/// type, Windows program header); `None` when it is not.
pub fn outgoing_attachment_risk(name: &str, content_type: &str, head: &[u8]) -> Option<String> {
    attachment_risk(name, content_type, head).map(|risk| blocked_reason(&risk))
}

fn blocked_reason(risk: &deception::AttachmentRisk) -> String {
    let mut reason = risk.actual_type.clone();
    if !risk.actual_extension.is_empty() {
        reason.push_str(&format!(" (.{})", risk.actual_extension));
    }
    if !risk.disguised_as.is_empty() {
        reason.push_str(&format!(" disguised as {}", risk.disguised_as));
    }
    reason
}

/// Hidden HTML text, one finding and one layer per technique. Critical when there is a lot of it
/// or it carries a link; a short hidden preheader is only a warning.
fn hidden_html(extracted: &html::HtmlBodyText, report: &mut Report) {
    for (technique, hidden) in &extracted.hidden {
        if hidden.chunks == 0 {
            continue;
        }
        let carries_link = hidden.kept.contains("://") || hidden.kept.contains("www.");
        let severity = if hidden.words >= 25 || carries_link {
            Severity::Critical
        } else {
            Severity::Warning
        };
        report.add(Finding::HiddenText {
            severity,
            technique: *technique,
            word_count: hidden.words,
            invisible_characters: hidden.invisible,
        });
        report.layer(*technique, &hidden.kept, Some(hidden.words));
    }
}

/// Invisible characters by category; the message hidden in Unicode tag characters decoded; and the
/// first place invisible characters split the visible text, shown with them named.
fn invisible_unicode(scanned: &str, raw_visible: &str, report: &mut Report) {
    let scan = unicode::scan(scanned);
    for (category, count) in scan.counts() {
        if count > 0 {
            let severity = if category == UnicodeCategory::UnicodeTags {
                Severity::Critical
            } else {
                Severity::Warning
            };
            report.add(Finding::InvisibleUnicode {
                severity,
                category,
                count,
            });
        }
    }
    if !scan.tag_text.is_empty() {
        report.layer(
            HidingTechnique::ZeroWidthCharacters,
            &scan.tag_text,
            Some(html::word_count(&scan.tag_text)),
        );
    }
    let chars: Vec<char> = raw_visible.chars().collect();
    if let Some(first) = chars
        .iter()
        .position(|&c| unicode::is_zero_width(c) || unicode::is_bidi(c))
    {
        let start = first.saturating_sub(40);
        let end = (first + 120).min(chars.len());
        let window: String = chars[start..end].iter().collect();
        report.layer(HidingTechnique::ZeroWidthCharacters, &window, None);
    }
}

#[cfg(test)]
mod tests;
