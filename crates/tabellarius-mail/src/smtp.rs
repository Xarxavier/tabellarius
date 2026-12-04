//! Outgoing mail: MIME message building (plain text, or text + HTML with inline images and
//! attachments) and SMTP submission with rustls.

use std::time::Duration;

use lettre::Message;
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, Mailboxes, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::authentication::Mechanism;
use lettre::transport::smtp::client::{AsyncSmtpConnection, Tls, TlsParameters};
use lettre::transport::smtp::commands::{Data, Mail, Rcpt};
use lettre::transport::smtp::extension::{ClientId, Extension, MailBodyParameter, MailParameter};

use crate::error::{MailError, MailResult, codes};
use crate::model::{Security, ServerSettings};
use crate::outgoing::{OutgoingBody, Thread};

/// A message ready to submit, with its RFC 5322 bytes (for the Sent copy and the local cache).
pub struct Outgoing {
    pub message: Message,
    pub raw: Vec<u8>,
    pub message_id: String,
}

/// Splits on commas and semicolons outside double quotes and angle brackets.
fn split_recipients(field: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut quoted, mut angle, mut escaped, mut start) = (false, false, false, 0);
    for (i, c) in field.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' if !angle => quoted = !quoted,
            '<' if !quoted => angle = true,
            '>' if !quoted => angle = false,
            ',' | ';' if !quoted && !angle => {
                parts.push(&field[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&field[start..]);
    parts
}

/// Parses `a@example.com, B <b@example.org>; "Last, First" <c@example.net>`.
pub fn parse_recipients(field: &str) -> MailResult<Vec<Mailbox>> {
    let mut out = Vec::new();
    for part in split_recipients(field)
        .into_iter()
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

/// Who a message is from and to, and its subject.
#[derive(Debug, Clone, Copy, Default)]
pub struct Addressing<'a> {
    pub from_name: &'a str,
    pub from_email: &'a str,
    pub to: &'a str,
    pub cc: &'a str,
    /// Delivered to, never written in the message (lettre leaves `Bcc` out of the bytes).
    pub bcc: &'a str,
    pub subject: &'a str,
    /// A reply or forward: `In-Reply-To` and `References` of the original.
    pub thread: Option<&'a Thread>,
}

/// The domain of an address (for Message-ID and Content-ID values).
pub fn domain_of(email: &str) -> &str {
    email
        .rsplit_once('@')
        .map(|(_, d)| d)
        .filter(|d| !d.is_empty())
        .unwrap_or("localhost")
}

fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

fn content_type(value: &str) -> ContentType {
    ContentType::parse(value).unwrap_or_else(|_| {
        ContentType::parse("application/octet-stream").expect("valid content type")
    })
}

/// The body as MIME: `text/plain` alone; `multipart/alternative` (text + HTML), inside
/// `multipart/related` when the HTML embeds images; all of it inside `multipart/mixed` when
/// files are attached.
/// The body is consumed: file bytes move into the message without copies.
fn mime_body(body: OutgoingBody) -> MultiPartOrSingle {
    let text = SinglePart::plain(crlf(&body.text));
    let main = match &body.html {
        None => MultiPartOrSingle::Single(text),
        Some(html) => {
            let alternative = MultiPart::alternative()
                .singlepart(text)
                .singlepart(SinglePart::html(crlf(html)));
            if body.inline.is_empty() {
                MultiPartOrSingle::Multi(alternative)
            } else {
                let mut related = MultiPart::related().multipart(alternative);
                for part in body.inline {
                    let mime_type = content_type(&part.content_type);
                    related = related.singlepart(
                        Attachment::new_inline_with_name(
                            part.content_id.unwrap_or_default(),
                            part.name,
                        )
                        .body(Vec::from(part.data), mime_type),
                    );
                }
                MultiPartOrSingle::Multi(related)
            }
        }
    };
    if body.attachments.is_empty() {
        return main;
    }
    let mut mixed = match main {
        MultiPartOrSingle::Single(single) => MultiPart::mixed().singlepart(single),
        MultiPartOrSingle::Multi(multi) => MultiPart::mixed().multipart(multi),
    };
    for part in body.attachments {
        let mime_type = content_type(&part.content_type);
        mixed = mixed.singlepart(Attachment::new(part.name).body(Vec::from(part.data), mime_type));
    }
    MultiPartOrSingle::Multi(mixed)
}

enum MultiPartOrSingle {
    Single(SinglePart),
    Multi(MultiPart),
}

/// A Message-ID as written in `In-Reply-To`/`References` (without angle brackets): printable
/// ASCII, no spaces or brackets.
fn valid_message_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 300
        && id.contains('@')
        && id
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"<>\"\\".contains(&b))
}

/// `In-Reply-To` and `References` values for a reply or forward: the original's references
/// (the last 20) followed by its own Message-ID. Invalid ids are left out.
fn thread_headers(thread: &Thread) -> Option<(String, String)> {
    if !valid_message_id(&thread.in_reply_to) {
        return None;
    }
    let mut references: Vec<&str> = thread
        .references
        .iter()
        .map(String::as_str)
        .filter(|r| valid_message_id(r) && *r != thread.in_reply_to)
        .collect();
    let keep = references.len().saturating_sub(19);
    references.drain(..keep);
    references.push(&thread.in_reply_to);
    let references = references
        .iter()
        .map(|r| format!("<{r}>"))
        .collect::<Vec<_>>()
        .join(" ");
    Some((format!("<{}>", thread.in_reply_to), references))
}

/// Checks the sender and recipients as [`build`] does, without building the body.
pub fn check_addressing(addressing: &Addressing<'_>) -> MailResult<()> {
    headers(addressing).map(drop)
}

/// The message headers and its Message-ID (which uses the sender's domain).
fn headers(addressing: &Addressing<'_>) -> MailResult<(lettre::message::MessageBuilder, String)> {
    let from: Mailbox = Mailbox::new(
        (!addressing.from_name.trim().is_empty()).then(|| addressing.from_name.trim().to_string()),
        addressing
            .from_email
            .parse()
            .map_err(|_| MailError::invalid("The sender address is not valid."))?,
    );
    let to = parse_recipients(addressing.to)?;
    let cc = parse_recipients(addressing.cc)?;
    let bcc = parse_recipients(addressing.bcc)?;
    if to.is_empty() && cc.is_empty() && bcc.is_empty() {
        return Err(MailError::invalid("Add at least one recipient."));
    }
    if to.len() + cc.len() + bcc.len() > 100 {
        return Err(MailError::invalid("Too many recipients (100 at most)."));
    }
    let message_id = format!(
        "{}@{}",
        uuid::Uuid::new_v4(),
        domain_of(addressing.from_email)
    );
    let mut builder = Message::builder()
        .from(from)
        .subject(crate::headers::clean(addressing.subject, 998))
        .message_id(Some(format!("<{message_id}>")))
        .date_now();
    if let Some((in_reply_to, references)) = addressing.thread.and_then(thread_headers) {
        builder = builder.in_reply_to(in_reply_to).references(references);
    }
    let to_list: Mailboxes = to.into_iter().collect();
    for m in to_list {
        builder = builder.to(m);
    }
    for m in cc {
        builder = builder.cc(m);
    }
    for m in bcc {
        builder = builder.bcc(m);
    }
    Ok((builder, message_id))
}

/// Builds the message (consuming the body, whose file bytes move into it).
pub fn build(addressing: &Addressing<'_>, body: OutgoingBody) -> MailResult<Outgoing> {
    let (builder, message_id) = headers(addressing)?;
    let built = match mime_body(body) {
        MultiPartOrSingle::Single(single) => builder.singlepart(single),
        MultiPartOrSingle::Multi(multi) => builder.multipart(multi),
    };
    let message =
        built.map_err(|e| MailError::invalid(format!("The message could not be built: {e}")))?;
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
    let timeout = Some(Duration::from_secs(60));
    let hello = ClientId::default();
    // Until the server has accepted DATA nothing was handed over: a failure leaves the message
    // unsent.
    let mut conn = AsyncSmtpConnection::connect_tokio1(
        (host.as_str(), server.port),
        timeout,
        &hello,
        match &tls {
            Tls::Wrapper(params) => Some(params.clone()),
            _ => None,
        },
        None,
    )
    .await
    .map_err(not_sent)?;
    if let Tls::Required(params) = &tls {
        conn.starttls(params.clone(), &hello)
            .await
            .map_err(not_sent)?;
    }
    conn.auth(
        &[Mechanism::Plain, Mechanism::Login],
        &Credentials::new(username.to_string(), password.to_string()),
    )
    .await
    .map_err(not_sent)?;
    let envelope = outgoing.message.envelope();
    let mut options = Vec::new();
    let non_ascii = envelope
        .from()
        .into_iter()
        .chain(envelope.to())
        .any(|a: &lettre::Address| !a.to_string().is_ascii());
    if non_ascii {
        if !conn.server_info().supports_feature(Extension::SmtpUtfEight) {
            return Err(MailError::new(
                codes::SEND_FAILED,
                "The outgoing server does not accept international addresses (SMTPUTF8).",
            ));
        }
        options.push(MailParameter::SmtpUtfEight);
    }
    if !outgoing.raw.is_ascii() {
        if !conn.server_info().supports_feature(Extension::EightBitMime) {
            return Err(MailError::new(
                codes::SEND_FAILED,
                "The outgoing server does not accept 8-bit messages (8BITMIME).",
            ));
        }
        options.push(MailParameter::Body(MailBodyParameter::EightBitMime));
    }
    conn.command(Mail::new(envelope.from().cloned(), options))
        .await
        .map_err(not_sent)?;
    for to in envelope.to() {
        conn.command(Rcpt::new(to.clone(), vec![]))
            .await
            .map_err(not_sent)?;
    }
    conn.command(Data).await.map_err(not_sent)?;
    // From here the server has the message: only its answer says whether it took it.
    conn.message(&outgoing.raw).await.map_err(|e| {
        tracing::info!("SMTP submission ended after the message data: {e}");
        if e.is_permanent() || e.is_transient() {
            refused(&e)
        } else {
            MailError::new(
                codes::SEND_FAILED,
                "The server did not confirm the message: it may have been sent. Check Sent before sending it again.",
            )
        }
    })?;
    let _ = conn.quit().await;
    Ok(())
}

/// The server answered with a refusal (4xx/5xx): nothing was sent.
fn refused(e: &lettre::transport::smtp::Error) -> MailError {
    if e.is_permanent() {
        MailError::new(
            codes::SEND_FAILED,
            "The outgoing server refused the message (check the recipients, user name and password).",
        )
    } else {
        MailError::new(
            codes::SEND_FAILED,
            "The outgoing server refused the message for now. It is still in Drafts; try again later.",
        )
    }
}

/// A failure before the server accepted DATA: the message was not sent.
fn not_sent(e: lettre::transport::smtp::Error) -> MailError {
    tracing::info!("SMTP submission failed: {e}");
    if e.is_permanent() {
        refused(&e)
    } else {
        MailError::new(
            codes::SEND_FAILED,
            "The message could not be sent. It is still in Drafts; try again later.",
        )
    }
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
    use crate::outgoing::OutgoingPart;

    fn to(to: &str) -> Addressing<'_> {
        Addressing {
            from_name: "You",
            from_email: "you@example.com",
            to,
            subject: "Hi",
            ..Addressing::default()
        }
    }

    fn text(text: &str) -> OutgoingBody {
        OutgoingBody {
            text: text.into(),
            ..OutgoingBody::default()
        }
    }

    fn raw(out: &Outgoing) -> String {
        String::from_utf8(out.raw.clone()).unwrap()
    }

    fn file(name: &str, content_type: &str, data: &[u8], cid: Option<&str>) -> OutgoingPart {
        OutgoingPart {
            name: name.into(),
            content_type: content_type.into(),
            data: data.to_vec().into(),
            content_id: cid.map(str::to_string),
        }
    }

    #[test]
    fn builds_a_plain_text_message() {
        let out = build(
            &Addressing {
                cc: "c@example.com",
                ..to("a@example.org; B <b@example.net>")
            },
            text("Line 1\nLine 2"),
        )
        .unwrap();
        let text = raw(&out);
        assert!(text.contains("To: a@example.org, B <b@example.net>"));
        assert!(text.contains("Cc: c@example.com"));
        assert!(text.contains("Content-Type: text/plain"));
        assert!(!text.contains("multipart"));
        assert!(text.contains(&format!("Message-ID: <{}>", out.message_id)));
        assert!(out.message_id.ends_with("@example.com"));
    }

    #[test]
    fn refuses_bad_recipients() {
        assert!(build(&to(""), text("")).is_err());
        assert!(build(&to("not an address"), text("")).is_err());
        assert!(
            build(
                &Addressing {
                    from_email: "bad",
                    ..to("a@example.org")
                },
                text("")
            )
            .is_err()
        );
        let many = (0..60)
            .map(|i| format!("u{i}@example.org"))
            .collect::<Vec<_>>()
            .join(", ");
        assert!(
            build(
                &Addressing {
                    cc: &many,
                    ..to(&many)
                },
                text("")
            )
            .is_err(),
            "100 recipients at most over To, Cc and Bcc"
        );
    }

    #[test]
    fn quoted_names_may_contain_separators() {
        let list = parse_recipients("\"Doe, Ana\" <ana@example.org>; b@example.net").unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name.as_deref(), Some("Doe, Ana"));
        assert_eq!(list[0].email.to_string(), "ana@example.org");
        assert_eq!(list[1].email.to_string(), "b@example.net");
    }

    #[test]
    fn bcc_is_delivered_but_not_written() {
        let out = build(
            &Addressing {
                bcc: "hidden@example.net",
                ..to("")
            },
            text("x"),
        )
        .unwrap();
        assert!(!raw(&out).contains("hidden@example.net"));
        let envelope: Vec<String> = out
            .message
            .envelope()
            .to()
            .iter()
            .map(|a| a.to_string())
            .collect();
        assert_eq!(envelope, ["hidden@example.net"]);
    }

    #[test]
    fn html_is_sent_as_an_alternative_to_text() {
        let out = build(
            &to("a@example.org"),
            OutgoingBody {
                text: "Hello world".into(),
                html: Some("<p>Hello <strong>world</strong></p>".into()),
                ..OutgoingBody::default()
            },
        )
        .unwrap();
        let mail = mail_parser::MessageParser::default()
            .parse(&out.raw)
            .unwrap();
        assert!(raw(&out).contains("Content-Type: multipart/alternative"));
        assert!(!raw(&out).contains("multipart/mixed"));
        assert_eq!(mail.body_text(0).unwrap().trim(), "Hello world");
        assert!(
            mail.body_html(0)
                .unwrap()
                .contains("<strong>world</strong>")
        );
    }

    #[test]
    fn inline_images_are_related_and_attachments_mixed() {
        let out = build(
            &to("a@example.org"),
            OutgoingBody {
                text: "See".into(),
                html: Some("<p>See <img src=\"cid:img1@example.com\"></p>".into()),
                inline: vec![file(
                    "image001.png",
                    "image/png",
                    b"\x89PNG",
                    Some("img1@example.com"),
                )],
                attachments: vec![
                    file(
                        "Informe año 2026 — final.pdf",
                        "application/pdf",
                        b"%PDF-1.7",
                        None,
                    ),
                    file(
                        "data.bin",
                        "application/octet-stream",
                        &[0, 159, 146, 150],
                        None,
                    ),
                ],
            },
        )
        .unwrap();
        let text = raw(&out);
        let mixed = text.find("multipart/mixed").unwrap();
        let related = text.find("multipart/related").unwrap();
        let alternative = text.find("multipart/alternative").unwrap();
        assert!(mixed < related && related < alternative, "{text}");
        assert!(text.contains("Content-ID: <img1@example.com>"));
        assert!(
            text.contains("filename*"),
            "non-ASCII names are RFC 2231 encoded"
        );

        let mail = mail_parser::MessageParser::default()
            .parse(&out.raw)
            .unwrap();
        let names: Vec<String> = mail
            .attachments()
            .filter_map(|a| a.attachment_name().map(str::to_string))
            .collect();
        assert!(
            names.contains(&"Informe año 2026 — final.pdf".to_string()),
            "{names:?}"
        );
        assert!(names.contains(&"data.bin".to_string()));
        let pdf = mail
            .attachments()
            .find(|a| a.attachment_name() == Some("Informe año 2026 — final.pdf"))
            .unwrap();
        assert_eq!(pdf.decoded().as_ref(), b"%PDF-1.7");
        let bin = mail
            .attachments()
            .find(|a| a.attachment_name() == Some("data.bin"))
            .unwrap();
        assert_eq!(bin.decoded().as_ref(), &[0, 159, 146, 150]);
    }

    #[test]
    fn plain_text_with_attachments_is_mixed() {
        let out = build(
            &to("a@example.org"),
            OutgoingBody {
                text: "Attached".into(),
                attachments: vec![file("a.txt", "text/plain", b"hello", None)],
                ..OutgoingBody::default()
            },
        )
        .unwrap();
        let text = raw(&out);
        assert!(text.contains("multipart/mixed"));
        assert!(!text.contains("multipart/alternative"));
    }

    #[test]
    fn replies_and_forwards_carry_the_thread_headers() {
        let thread = Thread {
            in_reply_to: "orig@example.org".into(),
            references: (0..25)
                .map(|i| format!("r{i}@example.org"))
                .chain(["bad id@example.org".to_string(), "orig@example.org".into()])
                .collect(),
        };
        let out = build(
            &Addressing {
                thread: Some(&thread),
                ..to("a@example.org")
            },
            text("x"),
        )
        .unwrap();
        let mail = mail_parser::MessageParser::default()
            .parse(&out.raw)
            .unwrap();
        let in_reply_to: Vec<&str> = mail.in_reply_to().unwrap().iter().collect();
        assert_eq!(in_reply_to, ["orig@example.org"]);
        let references: Vec<&str> = mail.references().unwrap().iter().collect();
        assert_eq!(references.len(), 20, "{references:?}");
        assert_eq!(references[0], "r6@example.org");
        assert_eq!(references[18], "r24@example.org");
        assert_eq!(references[19], "orig@example.org");
        assert!(!raw(&out).contains("bad id"));

        // Without a valid original Message-ID nothing is written.
        let broken = Thread {
            in_reply_to: "no-at-sign".into(),
            references: vec![],
        };
        let out = build(
            &Addressing {
                thread: Some(&broken),
                ..to("a@example.org")
            },
            text("x"),
        )
        .unwrap();
        assert!(!raw(&out).contains("In-Reply-To"));
        assert!(!raw(&out).contains("References"));
        let new = build(&to("a@example.org"), text("x")).unwrap();
        assert!(!raw(&new).contains("In-Reply-To"));
    }

    #[test]
    fn the_message_is_measured_encoded() {
        let data = vec![0xA5u8; 300 * 1024];
        let out = build(
            &to("a@example.org"),
            OutgoingBody {
                text: "x".into(),
                attachments: vec![file("a.bin", "application/octet-stream", &data, None)],
                ..OutgoingBody::default()
            },
        )
        .unwrap();
        assert!(out.raw.len() >= crate::outgoing::mime_base64_len(data.len()));
        assert!(out.raw.len() > data.len() * 4 / 3);
    }

    #[tokio::test]
    async fn plaintext_smtp_is_refused_for_remote_hosts() {
        let out = build(&to("a@example.org"), text("x")).unwrap();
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

    /// Where a scripted SMTP server stops answering.
    #[derive(Clone, Copy)]
    enum Failure {
        DropAtRcpt,
        RefuseRcpt,
        DropAfterData,
        RefuseAfterData,
    }

    async fn failing_server(failure: Failure) -> u16 {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (read, mut write) = stream.into_split();
            let mut reader = BufReader::new(read);
            let _ = write.write_all(b"220 test\r\n").await;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let upper = line.to_ascii_uppercase();
                let reply: &[u8] = if upper.starts_with("EHLO") {
                    b"250-test\r\n250 AUTH PLAIN LOGIN\r\n"
                } else if upper.starts_with("AUTH") {
                    b"235 ok\r\n"
                } else if upper.starts_with("RCPT") {
                    match failure {
                        Failure::DropAtRcpt => return,
                        Failure::RefuseRcpt => b"550 no such user\r\n",
                        _ => b"250 ok\r\n",
                    }
                } else if upper.starts_with("DATA") {
                    let _ = write.write_all(b"354 go\r\n").await;
                    loop {
                        let mut l = String::new();
                        if reader.read_line(&mut l).await.unwrap_or(0) == 0 || l == ".\r\n" {
                            break;
                        }
                    }
                    match failure {
                        // The message was received; the connection drops before the answer.
                        Failure::DropAfterData => return,
                        Failure::RefuseAfterData => b"554 rejected\r\n",
                        _ => b"250 queued\r\n",
                    }
                } else {
                    b"250 ok\r\n"
                };
                if write.write_all(reply).await.is_err() {
                    return;
                }
            }
        });
        port
    }

    #[tokio::test]
    async fn a_failure_after_the_message_data_is_unconfirmed() {
        let out = build(&to("a@example.org"), text("x")).unwrap();
        let mut messages = Vec::new();
        for failure in [
            Failure::DropAtRcpt,
            Failure::RefuseRcpt,
            Failure::DropAfterData,
            Failure::RefuseAfterData,
        ] {
            let server = ServerSettings {
                host: "127.0.0.1".into(),
                port: failing_server(failure).await,
                security: Security::None,
            };
            let err = send(&server, "u", "p", &out).await.unwrap_err();
            assert_eq!(err.code, codes::SEND_FAILED);
            messages.push(err.message);
        }
        assert!(messages[0].contains("still in Drafts"), "{}", messages[0]);
        assert!(messages[1].contains("refused"), "{}", messages[1]);
        assert!(
            messages[2].contains("may have been sent") && messages[2].contains("Sent"),
            "{}",
            messages[2]
        );
        assert!(messages[3].contains("refused"), "{}", messages[3]);
    }
}
