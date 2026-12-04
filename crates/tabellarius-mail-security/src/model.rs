//! The typed result of inspecting a message, as the desktop UI renders it. Everything here is inert
//! text: no HTML, no URL meant to be opened, nothing that drives an action.

use serde::{Deserialize, Serialize};

/// Bounds on the work done for one message (mail is attacker-controlled).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectLimits {
    /// Decoded bytes of the HTML part that are analyzed; past it the rest is not shown and the
    /// message is flagged as not fully checked.
    pub max_html_bytes: usize,
    /// Decoded bytes of the text/plain part that are used.
    pub max_text_bytes: usize,
    /// Authentication servers whose `Authentication-Results` verdict is trusted: lower-case
    /// authserv-id suffixes ("google.com" trusts "mx.google.com"). Empty: never verified.
    pub trusted_auth_servers: Vec<String>,
    /// Trust a topmost `Authentication-Results` header without an authserv-id. Microsoft Exchange
    /// Online stamps them that way; set only for messages fetched from a Microsoft mailbox.
    pub trust_unnamed_auth_results: bool,
}

impl Default for InspectLimits {
    fn default() -> Self {
        Self {
            max_html_bytes: 2 * 1024 * 1024,
            max_text_bytes: 1024 * 1024,
            trusted_auth_servers: Vec::new(),
            trust_unnamed_auth_results: false,
        }
    }
}

/// What a message shows, hides and carries, sanitized for display.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Inspection {
    /// Visible text only.
    pub body: Vec<BodyParagraph>,
    /// The first ~200 characters of the visible text, on one line.
    pub preview: String,
    /// `None` when nothing was found.
    pub assessment: Option<SecurityAssessment>,
    pub attachments: Vec<AttachmentInfo>,
    /// Remote images the HTML references; never fetched.
    pub images: Vec<ExternalImage>,
    /// Raw calendar part of a meeting request, cancellation or reply (METHOD REQUEST, CANCEL or
    /// REPLY; at most 256 KiB). It is never listed in [`Inspection::attachments`] unless it was
    /// sent as a named file.
    pub invite: Option<String>,
    /// The topmost `Authentication-Results` header was written by a trusted server
    /// ([`InspectLimits::trusted_auth_servers`]) and reports `dmarc=pass`.
    pub verified: bool,
    /// The SPF, DKIM and DMARC results of the topmost `Authentication-Results` header, only when a
    /// trusted server wrote it (same rule as [`Inspection::verified`]); `None` otherwise.
    #[serde(default)]
    pub auth: Option<AuthResults>,
    /// False for results stored before [`Inspection::auth`] existed: their authentication was
    /// never read, so a trusted sender's message must be scanned again before trust applies.
    #[serde(default)]
    pub auth_checked: bool,
}

/// One method's result in an `Authentication-Results` header.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum AuthOutcome {
    Pass,
    Fail,
    /// Not reported, or reported as `none`.
    #[default]
    None,
    /// Any other result (softfail, neutral, temperror, permerror, policy...).
    Other,
}

/// What the receiving server found when it authenticated the sender.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AuthResults {
    pub spf: AuthOutcome,
    pub dkim: AuthOutcome,
    pub dmarc: AuthOutcome,
}

impl AuthResults {
    /// The methods that failed (`fail` only), in the order SPF, DKIM, DMARC.
    pub fn failed(&self) -> Vec<AuthMethod> {
        [
            (AuthMethod::Spf, self.spf),
            (AuthMethod::Dkim, self.dkim),
            (AuthMethod::Dmarc, self.dmarc),
        ]
        .into_iter()
        .filter(|(_, outcome)| *outcome == AuthOutcome::Fail)
        .map(|(method, _)| method)
        .collect()
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AuthMethod {
    Spf,
    Dkim,
    Dmarc,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BodyParagraph {
    pub inlines: Vec<BodyInline>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BodyInline {
    Text {
        text: String,
    },
    /// The text of a link; where it goes is never part of the body.
    BlockedLink {
        text: String,
    },
    LineBreak,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInfo {
    /// Position in [`Inspection::attachments`], the index [`crate::attachment_bytes`] takes.
    pub index: usize,
    /// The name with invisible and direction-steering characters removed.
    pub name: String,
    pub size: u64,
    pub content_type: String,
    /// Set when the attachment is blocked; explains why.
    pub blocked_reason: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExternalImage {
    /// Host and path (no scheme, query or fragment), at most ~120 characters.
    pub source: String,
}

/// The banner shown above a message with findings.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SecurityAssessment {
    pub verdict: Verdict,
    pub headline: String,
    pub summary: String,
    pub findings: Vec<Finding>,
    pub hidden_layers: Vec<HiddenLayer>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    Suspicious,
    Caution,
    /// Only informational findings (a trusted sender): no banner, nothing blocked beyond what
    /// always is.
    Informational,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    /// Shown for information; never drives the verdict. The detector itself never emits it: it is
    /// what other findings become for a trusted sender ([`crate::apply_trusted_sender`]).
    Info,
    Warning,
    Critical,
}

/// How content was hidden from the reader.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub enum HidingTechnique {
    /// Tiny font size, zoom or scale.
    ZeroFontSize,
    /// Text colored like its background.
    WhiteOnWhite,
    /// Invisible characters: zero-width characters, Unicode tag characters.
    ZeroWidthCharacters,
    /// Moved out of view (offsets, negative indents or margins, translations).
    Offscreen,
    /// Not rendered at all: `display:none`, `visibility:hidden`, the `hidden` attribute,
    /// non-rendered elements, closed `details`, or nesting too deep to evaluate.
    NotDisplayed,
    /// Transparent text color or opacity faded out.
    Transparent,
    /// Clipped to nothing (`clip`, `clip-path`, a 1px box with hidden overflow).
    Clipped,
    /// Text inside an HTML comment.
    HtmlComment,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CharacterSubstitution {
    /// The look-alike character found, for example the Cyrillic "а".
    pub found: String,
    /// The character it imitates, for example the Latin "a".
    pub imitates: String,
    pub script: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum UnicodeCategory {
    Bidi,
    ZeroWidth,
    UnicodeTags,
    Controls,
    VariationSelectors,
    BlankLookalike,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SenderMismatchReason {
    /// The display name carries another address than the one that sent the message.
    DisplayNameSpoof,
    /// Replies go to another domain than the sender's.
    ReplyToMismatch,
}

/// Part of the message could not be checked; it is flagged instead of trusted.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum UncheckedReason {
    /// The HTML was too large or too deeply nested to analyze completely; the unchecked part is
    /// not shown.
    UnparsedHtml,
    /// A style rule that could hide text could not be evaluated.
    UncheckedCss,
    /// More links than the cap; the ones past it were not checked.
    LinksTruncated,
    /// Unusually many attachments.
    ManyAttachments,
    /// An archive or compressed file; what it contains is not inspected.
    ArchiveNotScanned,
    /// The message is larger than [`crate::MAX_MESSAGE_BYTES`]; it was not downloaded or checked.
    TooLarge,
    /// The check itself failed on this message (a fault or a time limit in the inspector), so
    /// nothing in it was checked.
    InspectionFailed,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Finding {
    /// A domain (or a word, for look-alike words in names and text) mixing scripts, in punycode or
    /// with non-ASCII letters.
    LookalikeDomain {
        severity: Severity,
        /// As received, punycode decoded.
        domain: String,
        /// The same text with look-alike letters replaced by the Latin ones they imitate.
        imitates: String,
        substitutions: Vec<CharacterSubstitution>,
    },
    LinkMismatch {
        severity: Severity,
        /// What the link text shows.
        shown_url: String,
        /// Where the link really goes.
        actual_url: String,
    },
    HiddenText {
        severity: Severity,
        technique: HidingTechnique,
        word_count: u32,
        /// Invisible characters inside the hidden text.
        invisible_characters: u32,
    },
    RiskyAttachment {
        severity: Severity,
        file_name: String,
        /// Real extension, without the dot ("exe").
        actual_extension: String,
        /// Human description of the real type ("Windows program").
        actual_type: String,
        /// What the name pretends to be ("PDF"); empty when it pretends nothing.
        disguised_as: String,
    },
    InvisibleUnicode {
        severity: Severity,
        category: UnicodeCategory,
        count: u32,
    },
    AlternativeMismatch {
        severity: Severity,
        /// Words only in the plain-text part (at most 25).
        missing_words: Vec<String>,
    },
    SenderMismatch {
        severity: Severity,
        reason: SenderMismatchReason,
        shown: String,
        actual: String,
    },
    Unchecked {
        severity: Severity,
        reason: UncheckedReason,
    },
    /// The message claims to come from a sender the user trusts, but the receiving server's
    /// authentication failed: likely spoofed.
    TrustedSenderAuthFailed {
        severity: Severity,
        /// The methods that failed.
        failed: Vec<AuthMethod>,
    },
}

impl Finding {
    /// The same finding with another severity.
    pub fn with_severity(mut self, new: Severity) -> Finding {
        match &mut self {
            Finding::LookalikeDomain { severity, .. }
            | Finding::LinkMismatch { severity, .. }
            | Finding::HiddenText { severity, .. }
            | Finding::RiskyAttachment { severity, .. }
            | Finding::InvisibleUnicode { severity, .. }
            | Finding::AlternativeMismatch { severity, .. }
            | Finding::SenderMismatch { severity, .. }
            | Finding::Unchecked { severity, .. }
            | Finding::TrustedSenderAuthFailed { severity, .. } => *severity = new,
        }
        self
    }

    pub fn severity(&self) -> Severity {
        match self {
            Finding::LookalikeDomain { severity, .. }
            | Finding::LinkMismatch { severity, .. }
            | Finding::HiddenText { severity, .. }
            | Finding::RiskyAttachment { severity, .. }
            | Finding::InvisibleUnicode { severity, .. }
            | Finding::AlternativeMismatch { severity, .. }
            | Finding::SenderMismatch { severity, .. }
            | Finding::Unchecked { severity, .. }
            | Finding::TrustedSenderAuthFailed { severity, .. } => *severity,
        }
    }
}

/// Hidden content of one technique, decoded for display as inert text.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HiddenLayer {
    pub technique: HidingTechnique,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub word_count: Option<u32>,
    pub segments: Vec<HiddenSegment>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HiddenSegment {
    Text {
        text: String,
    },
    /// An invisible character, by name ("ZERO WIDTH SPACE") and code point ("U+200B").
    Invisible {
        name: String,
        code_point: String,
    },
}
