//! Which new messages are announced, and with what text (pure, so it is tested without
//! Windows).
//!
//! Only messages the engine reports as new arrivals in an account's inbox (never a first sync, a
//! backfill, mail already read, spam or custom folders; see `Engine::sync_quietly`) reach this
//! module. Here: nothing during "Do not disturb", for an account turned off, or for an account
//! whose inbox the user is looking at in the focused window. More than [`GROUP_ABOVE`] at once
//! from one account become one summary. Sender and subject are shown only for messages the
//! detector checked and found clean; anything flagged, cautioned or not checked gets a neutral
//! text without any attacker-controlled words. Everything shown is cleaned of bidi, invisible
//! and control characters and shortened.

use std::collections::HashSet;

use tabellarius_mail::model::{NewMessage, Screening};

use super::settings::NotifySettings;

/// More than this many new messages from one account at once: one summary notification.
pub const GROUP_ABOVE: usize = 3;
/// Longest sender, subject and account label shown (characters).
pub const MAX_SENDER: usize = 64;
pub const MAX_SUBJECT: usize = 120;
pub const MAX_LABEL: usize = 48;

/// What to show for one batch of new mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Toast {
    /// One message; clicking opens it.
    Message {
        account_id: String,
        message_id: String,
        title: String,
        body: String,
        /// The account (small line).
        attribution: String,
    },
    /// Several messages of one account; clicking opens its inbox.
    Summary {
        account_id: String,
        title: String,
        body: String,
        attribution: String,
    },
}

/// What decides whether and how new mail is announced right now.
pub struct Context<'a> {
    pub settings: &'a NotifySettings,
    /// Accounts whose inbox is on screen in the focused window (empty when the window is not
    /// focused).
    pub watched_inboxes: &'a HashSet<String>,
    pub spanish: bool,
}

/// Removes what could reorder, hide or fake text in a notification: bidi controls and isolates,
/// zero-width and other format characters, Unicode tags, variation selectors, controls, and
/// blank look-alikes; folds line breaks and runs of white space into one space; shortens to
/// `max` characters (with "…").
pub fn sanitize(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if is_hidden(c) {
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    if out.chars().count() > max {
        let cut: String = out.chars().take(max.saturating_sub(1)).collect();
        return format!("{}…", cut.trim_end());
    }
    out
}

/// Characters never shown in a notification.
fn is_hidden(c: char) -> bool {
    let u = c as u32;
    c.is_control()
        || matches!(
            u,
            0x00AD             // soft hyphen
            | 0x034F           // combining grapheme joiner
            | 0x061C           // Arabic letter mark
            | 0x115F | 0x1160  // Hangul fillers
            | 0x17B4 | 0x17B5  // Khmer inherent vowels
            | 0x180B..=0x180F  // Mongolian variation selectors and vowel separator
            | 0x200B..=0x200F  // zero-width space/joiners, LRM, RLM
            | 0x2028..=0x202E  // separators, bidi embeddings and overrides
            | 0x2060..=0x206F  // word joiner, invisible operators, bidi isolates, deprecated
            | 0x2800           // braille blank
            | 0x3164           // Hangul filler
            | 0xFE00..=0xFE0F  // variation selectors
            | 0xFEFF           // zero-width no-break space
            | 0xFFA0           // halfwidth Hangul filler
            | 0xFFF0..=0xFFFB  // specials and interlinear annotations
            | 0x1D173..=0x1D17A // musical format characters
            | 0xE0000..=0xE007F // tags
            | 0xE0100..=0xE01EF // variation selectors supplement
        )
        || (0xE000..=0xF8FF).contains(&u)
        || (0xF0000..=0x10FFFF).contains(&u)
}

struct Texts {
    flagged_title: &'static str,
    flagged_body: &'static str,
    neutral_title: &'static str,
    caution_body: &'static str,
    unchecked_body: &'static str,
    no_subject: &'static str,
    summary_title: fn(usize) -> String,
    summary_flagged: fn(usize) -> String,
    summary_body: &'static str,
}

const ENGLISH: Texts = Texts {
    flagged_title: "New message flagged as suspicious",
    flagged_body: "Open Tabellarius to review it safely.",
    neutral_title: "New message",
    caution_body: "Open Tabellarius to read it and its security notes.",
    unchecked_body: "Open Tabellarius to read it.",
    no_subject: "(no subject)",
    summary_title: |n| format!("{n} new messages"),
    summary_flagged: |n| {
        if n == 1 {
            "1 is flagged as suspicious.".to_owned()
        } else {
            format!("{n} are flagged as suspicious.")
        }
    },
    summary_body: "Open Tabellarius to read them.",
};

const SPANISH: Texts = Texts {
    flagged_title: "Mensaje nuevo marcado como sospechoso",
    flagged_body: "Abra Tabellarius para revisarlo con seguridad.",
    neutral_title: "Mensaje nuevo",
    caution_body: "Abra Tabellarius para leerlo junto con sus avisos de seguridad.",
    unchecked_body: "Abra Tabellarius para leerlo.",
    no_subject: "(sin asunto)",
    summary_title: |n| format!("{n} mensajes nuevos"),
    summary_flagged: |n| {
        if n == 1 {
            "1 está marcado como sospechoso.".to_owned()
        } else {
            format!("{n} están marcados como sospechosos.")
        }
    },
    summary_body: "Abra Tabellarius para leerlos.",
};

fn message_toast(m: &NewMessage, texts: &Texts, attribution: String) -> Toast {
    let (title, body) = match m.screening {
        Screening::Clean => {
            let mut sender = sanitize(&m.from_name, MAX_SENDER);
            if sender.is_empty() {
                sender = sanitize(&m.from_email, MAX_SENDER);
            }
            if sender.is_empty() {
                sender = texts.neutral_title.to_owned();
            }
            let mut subject = sanitize(&m.subject, MAX_SUBJECT);
            if subject.is_empty() {
                subject = texts.no_subject.to_owned();
            }
            (sender, subject)
        }
        Screening::Suspicious => (texts.flagged_title.into(), texts.flagged_body.into()),
        Screening::Caution => (texts.neutral_title.into(), texts.caution_body.into()),
        Screening::Unchecked => (texts.neutral_title.into(), texts.unchecked_body.into()),
    };
    Toast::Message {
        account_id: m.account_id.clone(),
        message_id: m.id.clone(),
        title,
        body,
        attribution,
    }
}

/// The notifications for one batch of new mail (in the order the accounts first appear).
pub fn plan(arrivals: &[NewMessage], ctx: &Context<'_>) -> Vec<Toast> {
    if ctx.settings.do_not_disturb {
        return Vec::new();
    }
    let texts = if ctx.spanish { &SPANISH } else { &ENGLISH };
    let mut accounts: Vec<&str> = Vec::new();
    for m in arrivals {
        if !accounts.contains(&m.account_id.as_str()) {
            accounts.push(&m.account_id);
        }
    }
    let mut toasts = Vec::new();
    for account in accounts {
        if !ctx.settings.account_enabled(account) || ctx.watched_inboxes.contains(account) {
            continue;
        }
        let mine: Vec<&NewMessage> = arrivals
            .iter()
            .filter(|m| m.account_id == account)
            .collect();
        let attribution = sanitize(&mine[0].account_label, MAX_LABEL);
        if mine.len() > GROUP_ABOVE {
            let flagged = mine
                .iter()
                .filter(|m| m.screening == Screening::Suspicious)
                .count();
            let body = if flagged > 0 {
                format!(
                    "{} {}",
                    (texts.summary_flagged)(flagged),
                    texts.summary_body
                )
            } else {
                texts.summary_body.to_owned()
            };
            toasts.push(Toast::Summary {
                account_id: account.to_owned(),
                title: (texts.summary_title)(mine.len()),
                body,
                attribution,
            });
        } else {
            toasts.extend(
                mine.into_iter()
                    .map(|m| message_toast(m, texts, attribution.clone())),
            );
        }
    }
    toasts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, account: &str, screening: Screening) -> NewMessage {
        NewMessage {
            id: id.into(),
            account_id: account.into(),
            account_label: "Work".into(),
            from_name: "Ana Pérez".into(),
            from_email: "ana@example.org".into(),
            subject: "Lunch on Friday?".into(),
            screening,
        }
    }

    fn ctx<'a>(settings: &'a NotifySettings, watched: &'a HashSet<String>) -> Context<'a> {
        Context {
            settings,
            watched_inboxes: watched,
            spanish: false,
        }
    }

    #[test]
    fn a_clean_message_shows_sender_and_subject_never_the_body() {
        let settings = NotifySettings::default();
        let watched = HashSet::new();
        let toasts = plan(
            &[message("7", "a1", Screening::Clean)],
            &ctx(&settings, &watched),
        );
        assert_eq!(
            toasts,
            [Toast::Message {
                account_id: "a1".into(),
                message_id: "7".into(),
                title: "Ana Pérez".into(),
                body: "Lunch on Friday?".into(),
                attribution: "Work".into(),
            }]
        );
    }

    #[test]
    fn flagged_cautioned_or_unchecked_mail_gets_a_neutral_text() {
        let settings = NotifySettings::default();
        let watched = HashSet::new();
        for (screening, title) in [
            (Screening::Suspicious, "New message flagged as suspicious"),
            (Screening::Caution, "New message"),
            (Screening::Unchecked, "New message"),
        ] {
            let mut m = message("7", "a1", screening);
            m.from_name = "Your Bank Security".into();
            m.subject = "Verify your account now".into();
            let toasts = plan(&[m], &ctx(&settings, &watched));
            let Toast::Message {
                title: shown,
                body,
                message_id,
                ..
            } = &toasts[0]
            else {
                panic!("one message");
            };
            assert_eq!(shown, title, "{screening:?}");
            assert_eq!(message_id, "7", "clicking still opens it");
            for text in [shown, body] {
                assert!(
                    !text.contains("Bank") && !text.contains("Verify"),
                    "{screening:?}: {text}"
                );
            }
        }
    }

    #[test]
    fn more_than_three_at_once_become_one_summary_per_account() {
        let settings = NotifySettings::default();
        let watched = HashSet::new();
        let mut batch: Vec<NewMessage> = (1..=5)
            .map(|i| message(&i.to_string(), "a1", Screening::Clean))
            .collect();
        batch[1].screening = Screening::Suspicious;
        batch.push(message("9", "a2", Screening::Clean));
        let toasts = plan(&batch, &ctx(&settings, &watched));
        assert_eq!(toasts.len(), 2);
        assert_eq!(
            toasts[0],
            Toast::Summary {
                account_id: "a1".into(),
                title: "5 new messages".into(),
                body: "1 is flagged as suspicious. Open Tabellarius to read them.".into(),
                attribution: "Work".into(),
            }
        );
        assert!(matches!(&toasts[1], Toast::Message { message_id, .. } if message_id == "9"));
        // Three is not "more than three".
        let three: Vec<NewMessage> = (1..=3)
            .map(|i| message(&i.to_string(), "a1", Screening::Clean))
            .collect();
        assert_eq!(plan(&three, &ctx(&settings, &watched)).len(), 3);
    }

    #[test]
    fn do_not_disturb_muted_accounts_and_a_watched_inbox_stay_quiet() {
        let batch = [
            message("1", "a1", Screening::Clean),
            message("2", "a2", Screening::Clean),
        ];
        let watched = HashSet::new();
        let dnd = NotifySettings {
            do_not_disturb: true,
            ..Default::default()
        };
        assert!(plan(&batch, &ctx(&dnd, &watched)).is_empty());

        let mut muted = NotifySettings::default();
        muted.set_account("a1", false);
        let toasts = plan(&batch, &ctx(&muted, &watched));
        assert_eq!(toasts.len(), 1);
        assert!(matches!(&toasts[0], Toast::Message { account_id, .. } if account_id == "a2"));

        let settings = NotifySettings::default();
        let watched: HashSet<String> = ["a2".to_owned()].into();
        let toasts = plan(&batch, &ctx(&settings, &watched));
        assert_eq!(toasts.len(), 1);
        assert!(matches!(&toasts[0], Toast::Message { account_id, .. } if account_id == "a1"));
    }

    #[test]
    fn shown_text_is_cleaned_of_bidi_invisible_and_control_characters() {
        assert_eq!(
            sanitize("Pay\u{202E}fdp.exe\u{202C} now", 100),
            "Payfdp.exe now"
        );
        assert_eq!(
            sanitize("a\u{200B}b\u{2066}c\u{2069}d\u{FEFF}", 100),
            "abcd"
        );
        assert_eq!(sanitize("tag\u{E0041}\u{E0042}s", 100), "tags");
        assert_eq!(sanitize("ok\u{FE0F}\u{0007}\u{001B}[31m", 100), "ok[31m");
        assert_eq!(sanitize("line\r\nbreak\t\ttab", 100), "line break tab");
        assert_eq!(sanitize("\u{3164}\u{2800} \u{00AD}", 100), "");
        assert_eq!(sanitize("  spaced   out  ", 100), "spaced out");
        let long = sanitize(&"x".repeat(200), 10);
        assert_eq!(long.chars().count(), 10);
        assert!(long.ends_with('…'));

        let settings = NotifySettings::default();
        let watched = HashSet::new();
        let mut m = message("1", "a1", Screening::Clean);
        m.from_name = "\u{202E}\u{200B}".into();
        m.subject = "\u{2066}\u{2069}".into();
        m.account_label = "Wo\u{202E}rk".into();
        let Toast::Message {
            title,
            body,
            attribution,
            ..
        } = &plan(&[m], &ctx(&settings, &watched))[0]
        else {
            panic!("one message");
        };
        assert_eq!(title, "ana@example.org", "falls back to the address");
        assert_eq!(body, "(no subject)");
        assert_eq!(attribution, "Work");
    }

    #[test]
    fn speaks_spanish() {
        let settings = NotifySettings::default();
        let watched = HashSet::new();
        let spanish = Context {
            settings: &settings,
            watched_inboxes: &watched,
            spanish: true,
        };
        let batch: Vec<NewMessage> = (1..=4)
            .map(|i| message(&i.to_string(), "a1", Screening::Suspicious))
            .collect();
        let Toast::Summary { title, body, .. } = &plan(&batch, &spanish)[0] else {
            panic!("summary");
        };
        assert_eq!(title, "4 mensajes nuevos");
        assert!(body.starts_with("4 están marcados como sospechosos."));
        let Toast::Message { title, .. } = &plan(&batch[..1], &spanish)[0] else {
            panic!("message");
        };
        assert_eq!(title, "Mensaje nuevo marcado como sospechoso");
    }
}
