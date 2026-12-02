//! A sender the user trusts, applied at read time to an assessment the detector already made (so
//! trusting or untrusting a sender never needs a rescan).

use crate::deception::domain_of;
use crate::model::{AuthResults, Finding, SecurityAssessment, SenderMismatchReason, Severity};
use crate::{report, text, unicode};

/// The assessment of a message from a sender the user trusts (the caller has matched the From
/// address exactly against the user's list).
///
/// - When the receiving server's trusted `Authentication-Results` ([`crate::Inspection::auth`])
///   report `spf=fail`, `dkim=fail` or `dmarc=fail`, trust does not apply: every finding keeps its
///   severity and a critical [`Finding::TrustedSenderAuthFailed`] is added (likely spoofed).
/// - Otherwise findings about the From identity (look-alike From domain or display-name words, a
///   display name carrying another address) are dropped; risky attachments stay critical (they
///   are blocked whoever sends them); every other finding (hidden content, link mismatches,
///   reply-to, unchecked parts...) becomes [`Severity::Info`]: still listed, with its hidden
///   layers, but it no longer drives the verdict.
///
/// `None` when nothing is left to show.
pub fn apply_trusted_sender(
    assessment: Option<&SecurityAssessment>,
    auth: Option<&AuthResults>,
    from_name: &str,
    from_address: &str,
) -> Option<SecurityAssessment> {
    let failed = auth.map(AuthResults::failed).unwrap_or_default();
    if !failed.is_empty() {
        let (mut findings, layers) = assessment
            .map(|a| (a.findings.clone(), a.hidden_layers.clone()))
            .unwrap_or_default();
        findings.push(Finding::TrustedSenderAuthFailed {
            severity: Severity::Critical,
            failed,
        });
        return Some(report::build(findings, layers));
    }

    let assessment = assessment?;
    let findings: Vec<Finding> = assessment
        .findings
        .iter()
        .filter(|f| !concerns_the_sender(f, from_name, from_address))
        .map(|f| match f {
            Finding::RiskyAttachment { .. } | Finding::TrustedSenderAuthFailed { .. } => f.clone(),
            _ => f.clone().with_severity(Severity::Info),
        })
        .collect();
    if findings.is_empty() {
        return None;
    }
    Some(report::build(findings, assessment.hidden_layers.clone()))
}

/// Whether a finding is about the From identity the user chose to trust.
fn concerns_the_sender(finding: &Finding, from_name: &str, from_address: &str) -> bool {
    match finding {
        Finding::SenderMismatch {
            reason: SenderMismatchReason::DisplayNameSpoof,
            ..
        } => true,
        Finding::LookalikeDomain { domain, .. } => {
            let domain = domain.to_lowercase();
            if domain.is_empty() {
                return false;
            }
            let from_domain = domain_of(from_address)
                .map(|d| text::strip_invisible(&unicode::decode_host(&d)).to_lowercase());
            from_domain.as_deref() == Some(domain.as_str())
                || text::strip_invisible(from_name)
                    .to_lowercase()
                    .contains(&domain)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AuthMethod, AuthOutcome, HiddenLayer, HiddenSegment, HidingTechnique};
    use crate::{UnicodeCategory, Verdict};

    fn lookalike(domain: &str) -> Finding {
        Finding::LookalikeDomain {
            severity: Severity::Critical,
            domain: domain.into(),
            imitates: domain.into(),
            substitutions: Vec::new(),
        }
    }

    fn hidden() -> Finding {
        Finding::HiddenText {
            severity: Severity::Critical,
            technique: HidingTechnique::NotDisplayed,
            word_count: 30,
            invisible_characters: 0,
        }
    }

    fn link() -> Finding {
        Finding::LinkMismatch {
            severity: Severity::Critical,
            shown_url: "bank.example.com".into(),
            actual_url: "https://tracker.example.net/".into(),
        }
    }

    fn risky() -> Finding {
        Finding::RiskyAttachment {
            severity: Severity::Critical,
            file_name: "invoice.pdf.exe".into(),
            actual_extension: "exe".into(),
            actual_type: "Windows program".into(),
            disguised_as: "PDF".into(),
        }
    }

    fn assessment(findings: Vec<Finding>) -> SecurityAssessment {
        report::build(
            findings,
            vec![HiddenLayer {
                technique: HidingTechnique::NotDisplayed,
                word_count: Some(30),
                segments: vec![HiddenSegment::Text {
                    text: "hidden words".into(),
                }],
            }],
        )
    }

    fn auth(spf: AuthOutcome, dkim: AuthOutcome, dmarc: AuthOutcome) -> AuthResults {
        AuthResults { spf, dkim, dmarc }
    }

    #[test]
    fn findings_about_the_trusted_from_identity_are_dropped() {
        let original = assessment(vec![
            lookalike("exаmple.example.com"),
            lookalike("pаypal"),
            Finding::SenderMismatch {
                severity: Severity::Critical,
                reason: SenderMismatchReason::DisplayNameSpoof,
                shown: "boss@example.org".into(),
                actual: "news@xn--exmple-4nf.example.com".into(),
            },
        ]);
        let result = apply_trusted_sender(
            Some(&original),
            None,
            "Pаypal team",
            "news@xn--exmple-4nf.example.com",
        );
        assert_eq!(None, result);
    }

    #[test]
    fn other_findings_become_informational_and_keep_their_hidden_layers() {
        let original = assessment(vec![
            hidden(),
            link(),
            Finding::InvisibleUnicode {
                severity: Severity::Warning,
                category: UnicodeCategory::ZeroWidth,
                count: 3,
            },
            lookalike("bаnk.example.com"),
        ]);
        let result = apply_trusted_sender(
            Some(&original),
            Some(&auth(
                AuthOutcome::Pass,
                AuthOutcome::Pass,
                AuthOutcome::Pass,
            )),
            "Billing",
            "billing@example.com",
        )
        .expect("informational findings");
        assert_eq!(Verdict::Informational, result.verdict);
        assert_eq!(4, result.findings.len());
        assert!(
            result
                .findings
                .iter()
                .all(|f| f.severity() == Severity::Info)
        );
        assert_eq!(original.hidden_layers, result.hidden_layers);
    }

    #[test]
    fn risky_attachments_still_make_it_suspicious() {
        let original = assessment(vec![risky(), hidden()]);
        let result = apply_trusted_sender(Some(&original), None, "Billing", "billing@example.com")
            .expect("an assessment");
        assert_eq!(Verdict::Suspicious, result.verdict);
        assert_eq!(risky(), result.findings[0]);
        assert_eq!(Severity::Info, result.findings[1].severity());
    }

    #[test]
    fn failed_authentication_keeps_everything_and_adds_a_critical_finding() {
        let original = assessment(vec![link()]);
        let result = apply_trusted_sender(
            Some(&original),
            Some(&auth(
                AuthOutcome::Fail,
                AuthOutcome::Pass,
                AuthOutcome::Fail,
            )),
            "Billing",
            "billing@example.com",
        )
        .expect("suspicious");
        assert_eq!(Verdict::Suspicious, result.verdict);
        assert!(result.findings.contains(&link()));
        assert!(result.findings.contains(&Finding::TrustedSenderAuthFailed {
            severity: Severity::Critical,
            failed: vec![AuthMethod::Spf, AuthMethod::Dmarc],
        }));

        // Even a message the detector found clean.
        let clean = apply_trusted_sender(
            None,
            Some(&auth(
                AuthOutcome::Pass,
                AuthOutcome::Fail,
                AuthOutcome::None,
            )),
            "Billing",
            "billing@example.com",
        )
        .expect("suspicious");
        assert_eq!(Verdict::Suspicious, clean.verdict);
        assert_eq!(
            vec![Finding::TrustedSenderAuthFailed {
                severity: Severity::Critical,
                failed: vec![AuthMethod::Dkim],
            }],
            clean.findings
        );
    }

    #[test]
    fn softfail_or_missing_results_do_not_count_as_failures() {
        let result = apply_trusted_sender(
            None,
            Some(&auth(
                AuthOutcome::Other,
                AuthOutcome::None,
                AuthOutcome::None,
            )),
            "Billing",
            "billing@example.com",
        );
        assert_eq!(None, result);
    }
}
