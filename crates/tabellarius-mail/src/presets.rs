//! Server presets for common providers. Public, documented server names only; no lookup is sent
//! anywhere (autodiscovery services would learn the user's domain), the user can always edit.

use serde::Serialize;

use crate::model::{Security, ServerSettings};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Server {
    pub host: &'static str,
    pub port: u16,
    pub security: Security,
}

impl Server {
    pub fn settings(&self) -> ServerSettings {
        ServerSettings {
            host: self.host.to_string(),
            port: self.port,
            security: self.security,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub domains: &'static [&'static str],
    pub imap: Server,
    pub smtp: Server,
    /// The server files sent mail itself (no APPEND to Sent after SMTP).
    pub server_saves_sent: bool,
    pub note: Option<&'static str>,
}

const fn tls(host: &'static str, port: u16) -> Server {
    Server {
        host,
        port,
        security: Security::Tls,
    }
}

const fn starttls(host: &'static str, port: u16) -> Server {
    Server {
        host,
        port,
        security: Security::StartTls,
    }
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "gmail",
        label: "Gmail",
        domains: &["gmail.com", "googlemail.com"],
        imap: tls("imap.gmail.com", 993),
        smtp: tls("smtp.gmail.com", 465),
        server_saves_sent: true,
        note: Some(
            "Gmail needs an app password: turn on 2-Step Verification in your Google Account, then create one under Security › App passwords and paste it here.",
        ),
    },
    Preset {
        id: "yahoo",
        label: "Yahoo Mail",
        domains: &["yahoo.com", "ymail.com"],
        imap: tls("imap.mail.yahoo.com", 993),
        smtp: tls("smtp.mail.yahoo.com", 465),
        server_saves_sent: true,
        note: Some("Yahoo needs an app password (Account security › Generate app password)."),
    },
    Preset {
        id: "icloud",
        label: "iCloud Mail",
        domains: &["icloud.com", "me.com", "mac.com"],
        imap: tls("imap.mail.me.com", 993),
        smtp: starttls("smtp.mail.me.com", 587),
        server_saves_sent: true,
        note: Some("iCloud needs an app-specific password (Apple Account › Sign-In and Security)."),
    },
    Preset {
        id: "fastmail",
        label: "Fastmail",
        domains: &["fastmail.com", "fastmail.fm"],
        imap: tls("imap.fastmail.com", 993),
        smtp: tls("smtp.fastmail.com", 465),
        server_saves_sent: false,
        note: Some("Fastmail needs an app password (Settings › Privacy & Security)."),
    },
    Preset {
        id: "gmx",
        label: "GMX",
        domains: &["gmx.net", "gmx.de", "gmx.at", "gmx.ch"],
        imap: tls("imap.gmx.net", 993),
        smtp: starttls("mail.gmx.net", 587),
        server_saves_sent: false,
        note: Some("Turn on IMAP access in the GMX web settings first."),
    },
    Preset {
        id: "zoho",
        label: "Zoho Mail",
        domains: &["zoho.com", "zohomail.com"],
        imap: tls("imap.zoho.com", 993),
        smtp: tls("smtp.zoho.com", 465),
        server_saves_sent: false,
        note: Some("Turn on IMAP access in Zoho Mail settings; use an app password with 2FA."),
    },
    Preset {
        id: "aol",
        label: "AOL Mail",
        domains: &["aol.com"],
        imap: tls("imap.aol.com", 993),
        smtp: tls("smtp.aol.com", 465),
        server_saves_sent: true,
        note: Some("AOL needs an app password (Account security › Generate app password)."),
    },
];

/// Microsoft consumer domains: these accounts must use the Microsoft sign-in (Graph), since
/// Outlook.com no longer accepts passwords over IMAP.
pub const MICROSOFT_DOMAINS: &[&str] = &["outlook.com", "hotmail.com", "live.com", "msn.com"];

pub fn by_id(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

pub fn for_email(email: &str) -> Option<&'static Preset> {
    for_domain(email.rsplit_once('@')?.1)
}

pub fn for_domain(domain: &str) -> Option<&'static Preset> {
    let domain = domain.trim().to_ascii_lowercase();
    PRESETS
        .iter()
        .find(|p| p.domains.contains(&domain.as_str()))
}

/// JSON shape of a preset for the UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetDto {
    pub id: &'static str,
    pub label: &'static str,
    pub domains: &'static [&'static str],
    pub imap: ServerSettings,
    pub smtp: ServerSettings,
    pub note: Option<&'static str>,
}

pub fn dtos() -> Vec<PresetDto> {
    PRESETS
        .iter()
        .map(|p| PresetDto {
            id: p.id,
            label: p.label,
            domains: p.domains,
            imap: p.imap.settings(),
            smtp: p.smtp.settings(),
            note: p.note,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_presets_by_domain_case_insensitively() {
        assert_eq!(for_domain("GMAIL.com").map(|p| p.id), Some("gmail"));
        assert_eq!(for_domain("example.com"), None);
        assert_eq!(for_email("someone@example.com"), None);
        assert_eq!(for_email("not-an-address"), None);
    }

    #[test]
    fn every_preset_is_encrypted_and_valid() {
        for p in PRESETS {
            assert!(p.imap.settings().validate("IMAP").is_ok(), "{}", p.id);
            assert!(p.smtp.settings().validate("SMTP").is_ok(), "{}", p.id);
            assert_ne!(p.imap.security, Security::None);
        }
        let json = serde_json::to_value(&dtos()[0]).unwrap();
        assert_eq!(json["imap"]["security"], "tls");
        assert_eq!(json["id"], "gmail");
    }
}
