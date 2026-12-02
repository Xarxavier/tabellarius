//! Outgoing mail: message building (plain text only) and SMTP submission with rustls.

use std::time::Duration;

use lettre::message::header::ContentType;
use lettre::message::{Mailbox, Mailboxes};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::error::{MailError, MailResult, codes};
use crate::model::{Security, ServerSettings};

/// A message ready to submit, with its RFC 5322 bytes (for the Sent copy and the local cache).
pub struct Outgoing {
    pub message: Message,
    pub raw: Vec<u8>,
    pub message_id: String,
}

/// Parses "a@example.com, B <b@example.org>; c@example.net".
pub fn parse_recipients(field: &str) -> MailResult<Vec<Mailbox>> {
    let mut out = Vec::new();
    for part in field
        .split([',', ';'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        let mailbox: Mailbox = part.parse().map_err(|_| {
            MailError::invalid(format!(
                "“{}” is not a valid address.",
                crate::headers::clean(part, 80)
            ))
        })?;
        out.push(mailbox);
    }
    if out.len() > 100 {
        return Err(MailError::invalid("Too many recipients (100 at most)."));
    }
    Ok(out)
}

/// Builds a plain-text message. `domain` is used for the Message-ID.
pub fn build(
    from_name: &str,
    from_email: &str,
    to: &str,
    cc: &str,
    subject: &str,
    text: &str,
) -> MailResult<Outgoing> {
    let from: Mailbox = Mailbox::new(
        (!from_name.trim().is_empty()).then(|| from_name.trim().to_string()),
        from_email
            .parse()
            .map_err(|_| MailError::invalid("The sender address is not valid."))?,
    );
    let to = parse_recipients(to)?;
    let cc = parse_recipients(cc)?;
    if to.is_empty() {
        return Err(MailError::invalid("Add at least one recipient."));
    }
    let domain = from_email
        .rsplit_once('@')
        .map(|(_, d)| d)
        .unwrap_or("localhost");
    let message_id = format!("{}@{}", uuid::Uuid::new_v4(), domain);
    let mut builder = Message::builder()
        .from(from)
        .subject(crate::headers::clean(subject, 998))
        .message_id(Some(format!("<{message_id}>")))
        .date_now()
        .header(ContentType::TEXT_PLAIN);
    let to_list: Mailboxes = to.into_iter().collect();
    for m in to_list {
        builder = builder.to(m);
    }
    for m in cc {
        builder = builder.cc(m);
    }
    let message = builder
        .body(text.replace("\r\n", "\n").replace('\n', "\r\n"))
        .map_err(|e| MailError::invalid(format!("The message could not be built: {e}")))?;
    let raw = message.formatted();
    Ok(Outgoing {
        message,
        raw,
        message_id,
    })
}

/// Submits a message over SMTP (implicit TLS, required STARTTLS, or plain to loopback only).
pub async fn send(
    server: &ServerSettings,
    username: &str,
    password: &str,
    outgoing: &Outgoing,
) -> MailResult<()> {
    server.validate("SMTP")?;
    let host = server.host.trim().to_string();
    let tls = match server.security {
        Security::Tls => Tls::Wrapper(tls_parameters(&host)?),
        Security::StartTls => Tls::Required(tls_parameters(&host)?),
        Security::None => Tls::None,
    };
    let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
        .port(server.port)
        .tls(tls)
        .credentials(Credentials::new(username.to_string(), password.to_string()))
        .timeout(Some(Duration::from_secs(60)))
        .build();
    transport.send(outgoing.message.clone()).await.map_err(|e| {
        tracing::info!("SMTP submission failed: {e}");
        if e.is_permanent() {
            MailError::new(
                codes::SEND_FAILED,
                "The outgoing server refused the message (check the recipients, user name and password).",
            )
        } else {
            MailError::new(
                codes::SEND_FAILED,
                "The message could not be sent. It is still in Drafts; try again later.",
            )
        }
    })?;
    Ok(())
}

fn tls_parameters(host: &str) -> MailResult<TlsParameters> {
    TlsParameters::new_rustls(host.to_string()).map_err(|e| {
        tracing::info!("SMTP TLS setup failed: {e}");
        MailError::invalid("The outgoing server name is not valid for TLS.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_a_plain_text_message() {
        let out = build(
            "You",
            "you@example.com",
            "a@example.org; B <b@example.net>",
            "c@example.com",
            "Hi",
            "Line 1\nLine 2",
        )
        .unwrap();
        let text = String::from_utf8(out.raw.clone()).unwrap();
        assert!(text.contains("To: a@example.org, B <b@example.net>"));
        assert!(text.contains("Cc: c@example.com"));
        assert!(text.contains("Content-Type: text/plain"));
        assert!(text.contains(&format!("Message-ID: <{}>", out.message_id)));
        assert!(out.message_id.ends_with("@example.com"));
    }

    #[test]
    fn refuses_bad_recipients() {
        assert!(build("", "you@example.com", "", "", "", "").is_err());
        assert!(build("", "you@example.com", "not an address", "", "", "").is_err());
        assert!(build("", "bad", "a@example.org", "", "", "").is_err());
    }

    #[tokio::test]
    async fn plaintext_smtp_is_refused_for_remote_hosts() {
        let out = build("", "you@example.com", "a@example.org", "", "", "x").unwrap();
        let server = ServerSettings {
            host: "smtp.example.com".into(),
            port: 25,
            security: Security::None,
        };
        assert_eq!(
            send(&server, "u", "p", &out).await.unwrap_err().code,
            codes::INVALID_INPUT
        );
    }
}
