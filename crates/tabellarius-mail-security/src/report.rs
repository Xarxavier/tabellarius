//! Collects findings and hidden layers and turns them into the banner's assessment.

use crate::model::{
    Finding, HiddenLayer, HiddenSegment, HidingTechnique, SecurityAssessment, Severity, Verdict,
};
use crate::{text, unicode};

/// Findings of one kind kept; more of the same add nothing a reader needs.
const MAX_PER_KIND: usize = 10;

/// Visible characters of hidden text shown per layer.
const MAX_LAYER_CHARS: usize = 300;

/// Invisible characters named per layer.
const MAX_LAYER_INVISIBLE: usize = 24;

pub(crate) const SUSPICIOUS_HEADLINE: &str = "This message looks like phishing";
pub(crate) const CAUTION_HEADLINE: &str = "This message hides or disguises something";
pub(crate) const INFORMATIONAL_HEADLINE: &str = "From a sender you trust";
pub(crate) const SUMMARY: &str =
    "Nothing has been opened. Links and attachments stay blocked until you decide.";

#[derive(Default)]
pub(crate) struct Report {
    findings: Vec<Finding>,
    layers: Vec<HiddenLayer>,
}

impl Report {
    #[cfg(test)]
    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    pub fn add(&mut self, finding: Finding) {
        let same_kind = self
            .findings
            .iter()
            .filter(|f| std::mem::discriminant(*f) == std::mem::discriminant(&finding))
            .count();
        if same_kind >= MAX_PER_KIND || self.findings.iter().any(|f| duplicate(f, &finding)) {
            return;
        }
        self.findings.push(finding);
    }

    /// A look-alike domain or word: punycode decoded, with the letters it substitutes.
    pub fn lookalike(&mut self, text: &str) {
        let domain = text::truncate_chars(&text::strip_invisible(&unicode::decode_host(text)), 120);
        if domain.is_empty() {
            return;
        }
        let (imitates, substitutions) = unicode::skeleton(&domain);
        let severity = if substitutions.is_empty() {
            Severity::Warning
        } else {
            Severity::Critical
        };
        self.add(Finding::LookalikeDomain {
            severity,
            domain,
            imitates,
            substitutions,
        });
    }

    /// Adds hidden content to the layer of its technique (one layer per technique).
    pub fn layer(&mut self, technique: HidingTechnique, raw: &str, words: Option<u32>) {
        let index = match self.layers.iter().position(|l| l.technique == technique) {
            Some(index) => index,
            None => {
                self.layers.push(HiddenLayer {
                    technique,
                    word_count: None,
                    segments: Vec::new(),
                });
                self.layers.len() - 1
            }
        };
        let layer = &mut self.layers[index];
        if let Some(words) = words {
            layer.word_count = Some(layer.word_count.unwrap_or(0).saturating_add(words));
        }
        append_segments(&mut layer.segments, raw);
    }

    /// `None` when nothing was found. Verdict: see [`verdict`].
    pub fn assessment(mut self) -> Option<SecurityAssessment> {
        if self.findings.is_empty() {
            return None;
        }
        self.layers.retain(|l| !l.segments.is_empty());
        Some(build(self.findings, self.layers))
    }
}

/// The verdict of a set of findings: suspicious when any finding is critical or two findings or
/// more drive the verdict (independent signals compound), caution with one warning, informational
/// when every finding is informational. [`Severity::Info`] findings never drive the verdict.
pub(crate) fn verdict(findings: &[Finding]) -> Verdict {
    let drivers = findings
        .iter()
        .filter(|f| f.severity() != Severity::Info)
        .collect::<Vec<_>>();
    if drivers.len() >= 2 || drivers.iter().any(|f| f.severity() == Severity::Critical) {
        Verdict::Suspicious
    } else if drivers.is_empty() {
        Verdict::Informational
    } else {
        Verdict::Caution
    }
}

/// An assessment of these findings (most severe first) and hidden layers.
pub(crate) fn build(
    mut findings: Vec<Finding>,
    hidden_layers: Vec<HiddenLayer>,
) -> SecurityAssessment {
    findings.sort_by_key(|f| std::cmp::Reverse(f.severity()));
    let verdict = verdict(&findings);
    let headline = match verdict {
        Verdict::Suspicious => SUSPICIOUS_HEADLINE,
        Verdict::Caution => CAUTION_HEADLINE,
        Verdict::Informational => INFORMATIONAL_HEADLINE,
    };
    SecurityAssessment {
        verdict,
        headline: headline.to_string(),
        summary: SUMMARY.to_string(),
        findings,
        hidden_layers,
    }
}

fn duplicate(existing: &Finding, new: &Finding) -> bool {
    match (existing, new) {
        (
            Finding::LookalikeDomain { domain: a, .. },
            Finding::LookalikeDomain { domain: b, .. },
        ) => a.to_lowercase() == b.to_lowercase(),
        _ => existing == new,
    }
}

/// Splits hidden text into inert text and named invisible characters, folding whitespace and
/// capping both.
fn append_segments(segments: &mut Vec<HiddenSegment>, raw: &str) {
    let mut shown = segments
        .iter()
        .map(|s| match s {
            HiddenSegment::Text { text } => text.chars().count(),
            HiddenSegment::Invisible { .. } => 0,
        })
        .sum::<usize>();
    let mut invisible = segments
        .iter()
        .filter(|s| matches!(s, HiddenSegment::Invisible { .. }))
        .count();
    if shown >= MAX_LAYER_CHARS {
        return;
    }
    let mut current = String::new();
    if !segments.is_empty() {
        current.push(' ');
    }
    for c in raw.chars() {
        if shown >= MAX_LAYER_CHARS {
            current.push_str("...");
            break;
        }
        if unicode::is_named_invisible(c) && !matches!(c, '\r') {
            if invisible >= MAX_LAYER_INVISIBLE {
                continue;
            }
            if !current.trim().is_empty() {
                segments.push(HiddenSegment::Text {
                    text: std::mem::take(&mut current),
                });
            }
            current.clear();
            segments.push(HiddenSegment::Invisible {
                name: text::invisible_name(c),
                code_point: text::code_point(c),
            });
            invisible += 1;
            continue;
        }
        if c.is_whitespace() || c == '\r' {
            if !current.is_empty() && !current.ends_with(' ') {
                current.push(' ');
                shown += 1;
            }
            continue;
        }
        current.push(c);
        shown += 1;
    }
    let trimmed = current.trim_end();
    if !trimmed.trim().is_empty() {
        segments.push(HiddenSegment::Text {
            text: trimmed.to_string(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_text_becomes_capped_text_and_named_invisible_segments() {
        let mut report = Report::default();
        report.layer(HidingTechnique::NotDisplayed, "pa\u{200B}ss  word", Some(2));
        let layer = &report.layers[0];
        assert_eq!(
            vec![
                HiddenSegment::Text { text: "pa".into() },
                HiddenSegment::Invisible {
                    name: "ZERO WIDTH SPACE".into(),
                    code_point: "U+200B".into()
                },
                HiddenSegment::Text {
                    text: "ss word".into()
                },
            ],
            layer.segments
        );

        report.layer(HidingTechnique::NotDisplayed, &"x".repeat(1000), Some(1));
        let shown: usize = report.layers[0]
            .segments
            .iter()
            .map(|s| match s {
                HiddenSegment::Text { text } => text.chars().count(),
                HiddenSegment::Invisible { .. } => 0,
            })
            .sum();
        assert!(shown <= MAX_LAYER_CHARS + 5);
        assert_eq!(Some(3), report.layers[0].word_count);
    }
}
