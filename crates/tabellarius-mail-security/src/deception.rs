//! Checks on headers, links, attachment names and the plain-text alternative that reveal a
//! disguised sender or payload.

use std::collections::HashSet;

use crate::html::MailLink;
use crate::model::{Finding, SenderMismatchReason, Severity};
use crate::report::Report;
use crate::{text, unicode};

/// Who sent a message, as the envelope says.
pub(crate) struct Sender {
    pub name: String,
    pub address: String,
}

pub(crate) fn headers(from: Option<&Sender>, reply_to: &[String], report: &mut Report) {
    let Some(from) = from else {
        return;
    };
    let from_domain = domain_of(&from.address);
    if let Some(domain) = &from_domain
        && unicode::is_lookalike_domain(domain)
    {
        report.lookalike(domain);
    }
    for word in unicode::lookalike_words(&from.name, 3) {
        report.lookalike(&word);
    }

    // A display name such as "support@example.com" sent from another address impersonates a sender.
    let separators = [' ', '<', '>', '(', ')', '"', '\'', ',', ';'];
    if let Some(token) = from.name.split(separators).find(|token| {
        token.contains('@')
            && domain_of(token).is_some()
            && !token.eq_ignore_ascii_case(&from.address)
    }) {
        report.add(Finding::SenderMismatch {
            severity: Severity::Critical,
            reason: SenderMismatchReason::DisplayNameSpoof,
            shown: clean(token, 200),
            actual: clean(&from.address, 200),
        });
    }

    for address in reply_to {
        let Some(domain) = domain_of(address) else {
            continue;
        };
        if let Some(from_domain) = &from_domain
            && !same_site(&domain, from_domain)
        {
            report.add(Finding::SenderMismatch {
                severity: Severity::Warning,
                reason: SenderMismatchReason::ReplyToMismatch,
                shown: clean(from_domain, 200),
                actual: clean(&domain, 200),
            });
        }
        if unicode::is_lookalike_domain(&domain) {
            report.lookalike(&domain);
        }
    }
}

pub(crate) fn links(links: &[MailLink], report: &mut Report) {
    for link in links {
        let Some(target) = host_of(&link.href) else {
            continue;
        };
        if unicode::is_lookalike_domain(&target) {
            report.lookalike(&target);
        }
        let shown_text = text::strip_invisible(&link.text);
        if let Some(shown) = shown_domain(&shown_text)
            && !same_site(&target, &shown)
        {
            report.add(Finding::LinkMismatch {
                severity: Severity::Critical,
                shown_url: text::snippet(&shown_text, 200),
                actual_url: text::snippet(&text::strip_invisible(&link.href), 200),
            });
        }
    }
}

/// Domains found in plain text (no link to compare): only the look-alike check applies.
pub(crate) fn text_domains(text: &str, report: &mut Report) {
    let separators = [
        ' ', '\n', '\r', '\t', '<', '>', '(', ')', '"', '\'', ',', ';',
    ];
    for token in text
        .split(separators)
        .filter(|t| !t.is_empty())
        .take(50_000)
    {
        let trimmed = token.trim_end_matches(['.', '/']);
        let host = host_of(token).or_else(|| looks_like_domain(trimmed).then(|| trimmed.into()));
        if let Some(host) = host
            && host.contains('.')
            && unicode::is_lookalike_domain(&host)
        {
            report.lookalike(&host.to_lowercase());
        }
    }
}

pub(crate) fn lookalike_words(text: &str, report: &mut Report) {
    for word in unicode::lookalike_words(text, 3) {
        report.lookalike(&word);
    }
}

/// Distinct words of the text/plain part missing from the HTML's visible text before it counts as
/// different.
const MISMATCH_MIN_WORDS: usize = 8;

/// Share of the text/plain part's distinct words missing from the HTML that counts as different.
const MISMATCH_MIN_SHARE: f64 = 0.2;

/// Flags the text/plain alternative saying materially more than the HTML a reader sees: a mail
/// client shows the HTML, so text only in the plain part reaches a text-reading assistant unseen.
/// Word-level, case and whitespace insensitive, URLs and addresses ignored.
pub(crate) fn alternative_mismatch(html_visible: &str, plain: &str, report: &mut Report) {
    let shown: HashSet<String> = words(html_visible).into_iter().collect();
    let plain_words = words(plain);
    if plain_words.is_empty() {
        return;
    }
    let missing: Vec<String> = plain_words
        .iter()
        .filter(|w| !shown.contains(*w))
        .cloned()
        .collect();
    if missing.len() >= MISMATCH_MIN_WORDS
        && missing.len() as f64 >= plain_words.len() as f64 * MISMATCH_MIN_SHARE
    {
        report.add(Finding::AlternativeMismatch {
            severity: Severity::Warning,
            missing_words: missing.into_iter().take(25).collect(),
        });
    }
}

/// Distinct lower-case words (letters and digits, two or more) in first-seen order, URL-like tokens
/// skipped; bounded.
fn words(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for token in text::strip_invisible(text).split_whitespace() {
        if result.len() >= 5000 {
            break;
        }
        let lower = token.to_lowercase();
        if lower.contains("://")
            || lower.contains('@')
            || lower.starts_with("www.")
            || lower.starts_with("<http")
            || lower.starts_with("[http")
        {
            continue;
        }
        for word in lower.split(|c: char| !c.is_alphanumeric()) {
            if word.chars().count() >= 2 && seen.insert(word.to_string()) {
                result.push(word.to_string());
            }
        }
    }
    result
}

pub(crate) fn domain_of(address: &str) -> Option<String> {
    let at = address.rfind('@')?;
    let domain = address[at + 1..]
        .trim()
        .trim_end_matches(['>', '.'])
        .to_lowercase();
    (!domain.is_empty() && domain.contains('.')).then_some(domain)
}

/// The host of an absolute URL (any scheme with "//"), lower-cased.
pub(crate) fn host_of(url: &str) -> Option<String> {
    let start = url.find("://")?;
    let rest = &url[start + 3..];
    let end = rest.find(['/', '?', '#', ':', ' ']).unwrap_or(rest.len());
    let host = rest[..end].to_lowercase();
    let host = match host.rfind('@') {
        Some(at) => host[at + 1..].to_string(),
        None => host,
    };
    (!host.is_empty()).then_some(host)
}

/// The domain a link's text shows ("https://bank.example.com/login" or "www.bank.example.com").
fn shown_domain(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if let Some(host) = host_of(trimmed) {
        return Some(host);
    }
    trimmed
        .split_whitespace()
        .find(|token| looks_like_domain(token))
        .map(|token| {
            token
                .split('/')
                .next()
                .unwrap_or_default()
                .trim_end_matches('.')
                .to_lowercase()
        })
}

fn looks_like_domain(token: &str) -> bool {
    let host = token
        .split('/')
        .next()
        .unwrap_or_default()
        .trim_end_matches('.');
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() >= 2
        && labels
            .iter()
            .all(|l| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-'))
        && labels
            .last()
            .is_some_and(|tld| tld.chars().count() >= 2 && tld.chars().all(char::is_alphabetic))
}

/// Same host, or one is a subdomain of the other ("www.bank.example" and "bank.example").
fn same_site(a: &str, b: &str) -> bool {
    let a = a.strip_prefix("www.").unwrap_or(a);
    let b = b.strip_prefix("www.").unwrap_or(b);
    a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}"))
}

fn clean(text: &str, max: usize) -> String {
    text::snippet(&text::strip_invisible(text), max)
}

/// Why an attachment is risky.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttachmentRisk {
    pub actual_extension: String,
    pub actual_type: String,
    pub disguised_as: String,
}

const RISKY_EXTENSIONS: &[(&str, &str)] = &[
    ("exe", "Windows program"),
    ("scr", "Windows screen saver (a program)"),
    ("com", "Windows program"),
    ("pif", "Windows program"),
    ("msi", "Windows installer"),
    ("cpl", "Control panel extension (a program)"),
    ("bat", "Script"),
    ("cmd", "Script"),
    ("ps1", "PowerShell script"),
    ("vbs", "Script"),
    ("vbe", "Script"),
    ("js", "Script"),
    ("jse", "Script"),
    ("wsf", "Script"),
    ("hta", "HTML application (a program)"),
    ("reg", "Registry file"),
    ("lnk", "Shortcut"),
    ("iso", "Disk image"),
    ("img", "Disk image"),
    ("vhd", "Disk image"),
    ("vhdx", "Disk image"),
    ("jar", "Java program"),
    ("html", "Web page"),
    ("htm", "Web page"),
    ("svg", "Image that can run scripts"),
    ("docm", "Word document with macros"),
    ("xlsm", "Excel workbook with macros"),
    ("pptm", "PowerPoint presentation with macros"),
    ("xlam", "Excel add-in with macros"),
    ("one", "OneNote notebook"),
    ("chm", "Compiled help file"),
    ("dll", "Windows program library"),
    ("msix", "Windows app installer"),
    ("msixbundle", "Windows app installer"),
    ("appx", "Windows app installer"),
    ("appxbundle", "Windows app installer"),
    ("msp", "Windows installer patch"),
    ("application", "ClickOnce application (a program)"),
    ("appref-ms", "ClickOnce application (a program)"),
    ("gadget", "Windows gadget (a program)"),
    ("url", "Internet shortcut"),
    ("scf", "Windows Explorer command file"),
    ("library-ms", "Windows location file"),
    ("search-ms", "Windows location file"),
    ("inf", "Setup information file (can run programs)"),
    ("ws", "Script"),
    ("wsh", "Script"),
    ("wsc", "Script component"),
    ("sct", "Script component"),
    ("xll", "Excel add-in (a program)"),
    ("dotm", "Word template with macros"),
    ("xltm", "Excel template with macros"),
    ("potm", "PowerPoint template with macros"),
    ("ppsm", "PowerPoint slide show with macros"),
    ("sldm", "PowerPoint slide with macros"),
    ("ppam", "PowerPoint add-in with macros"),
    ("ade", "Access database (can run code)"),
    ("adp", "Access database (can run code)"),
    ("mde", "Access database (can run code)"),
    ("mht", "Web archive"),
    ("mhtml", "Web archive"),
    ("xhtml", "Web page"),
    ("iqy", "Excel web query"),
    ("slk", "Spreadsheet file that can run commands"),
];

/// Archives and compressed files: not blocked, but their contents are never inspected.
const ARCHIVE_EXTENSIONS: &[&str] = &[
    "zip", "rar", "7z", "gz", "tgz", "cab", "tar", "bz2", "tbz2", "xz", "txz", "zst", "lz", "lzh",
    "arj", "ace",
];

const ARCHIVE_CONTENT_TYPES: &[&str] = &[
    "application/zip",
    "application/x-zip-compressed",
    "application/vnd.rar",
    "application/x-rar-compressed",
    "application/x-7z-compressed",
    "application/gzip",
    "application/x-gzip",
    "application/x-tar",
    "application/x-bzip2",
    "application/x-xz",
    "application/vnd.ms-cab-compressed",
];

/// Signatures of archive formats that are never used as document containers (unlike zip, which
/// every Office document is).
const ARCHIVE_HEADERS: &[&[u8]] = &[b"Rar!\x1a\x07", b"7z\xbc\xaf'\x1c", b"\x1f\x8b", b"MSCF"];

const DOCUMENT_EXTENSIONS: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "jpg", "jpeg", "png", "gif", "csv",
    "rtf", "odt", "zip",
];

const EXECUTABLE_CONTENT_TYPES: &[&str] = &[
    "application/x-msdownload",
    "application/x-msdos-program",
    "application/x-dosexec",
    "application/x-executable",
    "application/hta",
    "application/x-ms-shortcut",
    "application/x-sh",
];

fn has_bidi(name: &str) -> bool {
    name.chars().any(|c| unicode::is_bidi(c) && c != '\u{061C}')
}

/// How a name with direction overrides is displayed: the text after a right-to-left override is
/// shown reversed ("invoice\u{202E}fdp.exe" reads "invoiceexe.pdf").
fn displayed_name(name: &str) -> String {
    match name.rfind('\u{202E}') {
        Some(at) => {
            let (before, after) = name.split_at(at);
            let after = &after['\u{202E}'.len_utf8()..];
            let (reversed, rest) = match after.find('\u{202C}') {
                Some(end) => (&after[..end], &after[end..]),
                None => (after, ""),
            };
            let shown: String = reversed.chars().rev().collect();
            text::strip_invisible(&format!("{before}{shown}{rest}"))
        }
        None => text::strip_invisible(name),
    }
}

fn extension(name: &str) -> Option<String> {
    let (_, ext) = name.rsplit_once('.')?;
    (!ext.is_empty()).then(|| ext.to_lowercase())
}

/// An archive or compressed file by its real extension, its declared type or its header; what it
/// contains is not inspected.
pub(crate) fn is_archive(name: &str, content_type: &str, head: &[u8]) -> bool {
    let clean = text::strip_invisible(name);
    let clean = clean.trim().trim_end_matches(['.', ' ']);
    let by_name = clean
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ARCHIVE_EXTENSIONS.contains(&ext.to_lowercase().as_str()));
    by_name
        || ARCHIVE_CONTENT_TYPES.contains(&content_type)
        || ARCHIVE_HEADERS.iter().any(|h| head.starts_with(h))
}

/// Risky by its real extension (programs, scripts, shortcuts, disk images, macro documents), by a
/// direction override in its name, by a declared executable type, or by starting with a Windows
/// program header while named as something else.
pub(crate) fn attachment_risk(
    name: &str,
    content_type: &str,
    head: &[u8],
) -> Option<AttachmentRisk> {
    let clean = text::strip_invisible(name);
    let clean = clean.trim().trim_end_matches(['.', ' ']);
    let parts: Vec<&str> = clean.split('.').collect();
    let real = (parts.len() >= 2).then(|| parts[parts.len() - 1].to_lowercase());
    let bidi = has_bidi(name);
    let risky_type = real.as_deref().and_then(|ext| {
        RISKY_EXTENSIONS
            .iter()
            .find(|(e, _)| *e == ext)
            .map(|(_, t)| *t)
    });

    let disguise = if bidi {
        extension(&displayed_name(name)).filter(|shown| Some(shown) != real.as_ref())
    } else if risky_type.is_some() && parts.len() >= 3 {
        let previous = parts[parts.len() - 2].to_lowercase();
        DOCUMENT_EXTENSIONS
            .contains(&previous.as_str())
            .then_some(previous)
    } else {
        None
    };
    let disguised_as = disguise.map(|d| d.to_uppercase()).unwrap_or_default();

    if let Some(actual_type) = risky_type {
        return Some(AttachmentRisk {
            actual_extension: real.unwrap_or_default(),
            actual_type: actual_type.to_string(),
            disguised_as,
        });
    }
    let program_header = head.starts_with(b"MZ");
    let executable_type = EXECUTABLE_CONTENT_TYPES.contains(&content_type);
    if program_header || executable_type {
        return Some(AttachmentRisk {
            actual_extension: if program_header {
                "exe".into()
            } else {
                real.clone().unwrap_or_default()
            },
            actual_type: "Windows program".into(),
            disguised_as: real.map(|r| r.to_uppercase()).unwrap_or_default(),
        });
    }
    if bidi {
        return Some(AttachmentRisk {
            actual_extension: real.unwrap_or_default(),
            actual_type: "File with a disguised name".into(),
            disguised_as,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_extensions_are_reported() {
        for (name, disguised) in [
            ("invoice.pdf.exe", "PDF"),
            ("statement.docx.js", "DOCX"),
            ("photo.jpg.scr", "JPG"),
            ("tool.exe", ""),
        ] {
            let risk = attachment_risk(name, "application/octet-stream", b"").expect(name);
            assert_eq!(disguised, risk.disguised_as, "{name}");
        }
    }

    #[test]
    fn risky_attachment_types_are_reported() {
        for name in [
            "macro.docm",
            "disk.iso",
            "shortcut.lnk",
            "page.html",
            "image.svg",
            "script.vbs",
            "app.hta",
        ] {
            assert!(attachment_risk(name, "", b"").is_some(), "{name}");
        }
        assert!(attachment_risk("report.pdf", "application/pdf", b"%PDF").is_none());
    }

    #[test]
    fn installers_shortcuts_add_ins_and_web_archives_are_blocked() {
        for name in [
            "setup.dll",
            "app.msix",
            "app.msixbundle",
            "app.appx",
            "app.appxbundle",
            "patch.msp",
            "link.url",
            "explorer.scf",
            "driver.inf",
            "run.ws",
            "run.wsh",
            "run.wsc",
            "run.sct",
            "addin.xll",
            "template.dotm",
            "template.xltm",
            "template.potm",
            "show.ppsm",
            "slide.sldm",
            "addin.ppam",
            "db.ade",
            "db.adp",
            "db.mde",
            "tool.gadget",
            "tool.application",
            "tool.appref-ms",
            "folder.library-ms",
            "query.search-ms",
            "page.mht",
            "page.mhtml",
            "page.xhtml",
            "query.iqy",
            "sheet.slk",
            "Invoice.PDF.URL",
        ] {
            let risk = attachment_risk(name, "application/octet-stream", b"").expect(name);
            assert!(!risk.actual_type.is_empty(), "{name}");
        }
        assert_eq!(
            "PDF",
            attachment_risk("Invoice.PDF.URL", "", b"")
                .unwrap()
                .disguised_as
        );
    }

    #[test]
    fn archives_are_recognized_but_not_blocked() {
        for name in [
            "files.zip",
            "files.RAR",
            "files.7z",
            "files.tar.gz",
            "files.tgz",
            "files.cab",
        ] {
            assert!(is_archive(name, "application/octet-stream", b""), "{name}");
            assert!(attachment_risk(name, "application/octet-stream", b"").is_none());
        }
        assert!(is_archive("data.bin", "application/zip", b""));
        assert!(is_archive(
            "report.pdf",
            "application/pdf",
            b"Rar!\x1a\x07\x00"
        ));
        assert!(!is_archive(
            "report.docx",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            b"PK\x03\x04"
        ));
        assert!(!is_archive("report.pdf", "application/pdf", b"%PDF"));
    }

    #[test]
    fn a_right_to_left_override_reveals_the_real_extension() {
        let risk = attachment_risk("invoice\u{202E}fdp.exe", "", b"").unwrap();
        assert_eq!("exe", risk.actual_extension);
        assert_eq!("PDF", risk.disguised_as);
    }

    #[test]
    fn a_program_named_as_a_document_is_caught_by_its_header() {
        let risk = attachment_risk("report.pdf", "application/pdf", b"MZ\x90\x00").unwrap();
        assert_eq!("exe", risk.actual_extension);
        assert_eq!("PDF", risk.disguised_as);
    }

    #[test]
    fn links_to_the_shown_site_or_a_subdomain_are_fine() {
        let mut report = Report::default();
        links(
            &[MailLink {
                href: "https://login.mybank.example.com/x".into(),
                text: "www.mybank.example.com".into(),
            }],
            &mut report,
        );
        assert!(report.findings().is_empty());
    }
}
