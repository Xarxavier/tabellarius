//! IMAP connections: implicit TLS, STARTTLS (required, never opportunistic) or plain TCP to a
//! loopback test server. TLS is rustls with the Mozilla root store (webpki-roots).

use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use async_imap::{Client, Session};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::error::{MailError, MailResult, codes};
use crate::model::{Security, ServerSettings};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(90);
/// TCP keepalive on mail connections: probes after this much silence, then every
/// `KEEPALIVE_INTERVAL`, so a connection the network dropped fails instead of hanging.
pub const KEEPALIVE_IDLE: Duration = Duration::from_secs(60);
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// A plain or TLS stream, so sessions have one type.
#[derive(Debug)]
pub enum MailStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for MailStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            MailStream::Plain(s) => Pin::new(s).poll_read(cx, buf),
            MailStream::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for MailStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            MailStream::Plain(s) => Pin::new(s).poll_write(cx, buf),
            MailStream::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            MailStream::Plain(s) => Pin::new(s).poll_flush(cx),
            MailStream::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            MailStream::Plain(s) => Pin::new(s).poll_shutdown(cx),
            MailStream::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

pub type ImapSession = Session<MailStream>;

pub(crate) fn tls_connector() -> TlsConnector {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    let config = CONFIG.get_or_init(|| {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("rustls protocol versions")
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    });
    TlsConnector::from(config.clone())
}

async fn tls_wrap(tcp: TcpStream, host: &str) -> MailResult<MailStream> {
    let name = rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|_| MailError::invalid("The server name is not valid."))?;
    let tls = tokio::time::timeout(CONNECT_TIMEOUT, tls_connector().connect(name, tcp))
        .await
        .map_err(|_| MailError::connect("TLS handshake timed out"))?
        .map_err(|e| {
            tracing::info!("TLS handshake failed: {e}");
            MailError::new(
                codes::CONNECT_FAILED,
                "The secure connection to the mail server failed (certificate or TLS error).",
            )
        })?;
    Ok(MailStream::Tls(Box::new(tls)))
}

/// Opens a connection and reads the server greeting (upgrading with STARTTLS when asked).
pub async fn connect(server: &ServerSettings) -> MailResult<Client<MailStream>> {
    server.validate("IMAP")?;
    let host = server.host.trim();
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host, server.port)))
        .await
        .map_err(|_| MailError::connect("connect timed out"))?
        .map_err(MailError::connect)?;
    let _ = tcp.set_nodelay(true);
    keep_alive(&tcp);
    match server.security {
        Security::Tls => {
            let mut client = Client::new(tls_wrap(tcp, host).await?);
            read_greeting(&mut client).await?;
            Ok(client)
        }
        Security::None => {
            let mut client = Client::new(MailStream::Plain(tcp));
            read_greeting(&mut client).await?;
            Ok(client)
        }
        Security::StartTls => {
            let mut client = Client::new(MailStream::Plain(tcp));
            read_greeting(&mut client).await?;
            timed(client.run_command_and_check_ok("STARTTLS", None))
                .await?
                .map_err(|e| {
                    tracing::info!("STARTTLS refused: {e}");
                    MailError::new(codes::CONNECT_FAILED, "The server does not offer STARTTLS.")
                })?;
            let MailStream::Plain(tcp) = client.into_inner() else {
                unreachable!("plain stream before STARTTLS")
            };
            Ok(Client::new(tls_wrap(tcp, host).await?))
        }
    }
}

/// Turns TCP keepalive on (best effort: a platform that refuses it keeps the command timeouts).
fn keep_alive(tcp: &TcpStream) {
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(KEEPALIVE_IDLE)
        .with_interval(KEEPALIVE_INTERVAL);
    if socket2::SockRef::from(tcp)
        .set_tcp_keepalive(&keepalive)
        .is_err()
    {
        tracing::info!("TCP keepalive unavailable");
    }
}

async fn read_greeting(client: &mut Client<MailStream>) -> MailResult<()> {
    match timed(client.read_response()).await? {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(MailError::connect("connection closed before the greeting")),
        Err(e) => Err(MailError::connect(e)),
    }
}

/// Connects and logs in.
pub async fn login(
    server: &ServerSettings,
    username: &str,
    password: &str,
) -> MailResult<ImapSession> {
    let client = connect(server).await?;
    match timed(client.login(username, password)).await? {
        Ok(session) => Ok(session),
        Err((e, _)) => {
            tracing::info!("IMAP login refused: {e}");
            Err(MailError::new(
                codes::AUTH_FAILED,
                "The mail server refused the user name or password. Some providers need an app password.",
            ))
        }
    }
}

/// Runs a future with the command timeout.
pub async fn timed<T>(future: impl std::future::Future<Output = T>) -> MailResult<T> {
    tokio::time::timeout(COMMAND_TIMEOUT, future)
        .await
        .map_err(|_| MailError::connect("the mail server stopped answering"))
}
