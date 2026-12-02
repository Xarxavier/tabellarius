//! `GET /install.ps1`: the one-line Windows installer of the desktop app
//! (`irm https://<site>/install.ps1 | iex`), rendered with this website's URL.
//!
//! The script runs on users' machines straight from the network, so the only value injected into
//! it is first reduced to a plain URL from a character whitelist (no quote, space, `$`, backtick or
//! newline can pass) and then quoted as a PowerShell single-quoted literal.

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use url::Url;

use crate::state::AppState;

/// The template (`src/install/install.ps1`), embedded at compile time.
pub const TEMPLATE: &str = include_str!("../install/install.ps1");
const SERVER_URL_PLACEHOLDER: &str = "'{{SERVER_URL}}'";

pub async fn get(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let base = state
        .public_base_url
        .clone()
        .or_else(|| base_url_from_host(&headers))
        .unwrap_or_default();
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        render(&base),
    )
        .into_response()
}

/// The template with `server_url` injected. An unsafe URL becomes empty, and the script then
/// refuses to run ("not rendered by a Tabellarius website").
pub fn render(server_url: &str) -> String {
    let safe = safe_url(server_url).unwrap_or_default();
    TEMPLATE.replacen(SERVER_URL_PLACEHOLDER, &single_quoted(&safe), 1)
}

fn safe_characters(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ":/._~%-[]".contains(c))
}

/// The URL without a trailing slash when it is an absolute https URL (http only for loopback
/// hosts) with no credentials, query or fragment and only URL-safe ASCII characters.
pub fn safe_url(value: &str) -> Option<String> {
    let value = value.trim();
    if !safe_characters(value) {
        return None;
    }
    let url = Url::parse(value).ok()?;
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    let scheme_ok = url.scheme() == "https" || (url.scheme() == "http" && loopback);
    if !scheme_ok
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
    {
        return None;
    }
    let normalized = url.as_str().trim_end_matches('/').to_owned();
    safe_characters(&normalized).then_some(normalized)
}

/// Fallback when no public URL is configured: the `Host` the client used (behind the reverse
/// proxy, the public name). https, except for loopback development hosts.
fn base_url_from_host(headers: &HeaderMap) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?.trim();
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
    {
        return None;
    }
    let name = host.rsplit_once(':').map_or(host, |(name, port)| {
        if port.chars().all(|c| c.is_ascii_digit()) {
            name
        } else {
            host
        }
    });
    let scheme = if matches!(name, "localhost" | "127.0.0.1" | "[::1]") {
        "http"
    } else {
        "https"
    };
    safe_url(&format!("{scheme}://{host}"))
}

/// A PowerShell single-quoted literal: nothing inside is expanded, and each quote character
/// (PowerShell also accepts the typographic single quotes) is doubled.
pub fn single_quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for c in value.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_has_exactly_one_placeholder() {
        assert_eq!(TEMPLATE.matches(SERVER_URL_PLACEHOLDER).count(), 1);
        assert!(
            TEMPLATE.is_ascii(),
            "Windows PowerShell 5.1 reads BOM-less scripts as ANSI"
        );
    }

    #[test]
    fn renders_a_safe_url_as_a_literal() {
        let script = render("https://tabellarius.example.com/");
        assert!(script.contains("$ServerUrl = 'https://tabellarius.example.com'"));
        assert!(!script.contains("{{SERVER_URL}}"));
    }

    #[test]
    fn refuses_anything_that_could_become_code() {
        for bad in [
            "https://example.com/'; Remove-Item C:\\ -Recurse; '",
            "https://example.com/$(calc)",
            "https://example.com/`n",
            "https://user:pass@example.com",
            "https://example.com/?a=b",
            "https://example.com/#x",
            "http://example.com",
            "ftp://example.com",
            "javascript:alert(1)",
            "",
        ] {
            assert_eq!(safe_url(bad), None, "{bad}");
            assert!(render(bad).contains("$ServerUrl = ''"), "{bad}");
        }
        assert_eq!(
            safe_url("http://localhost:5200").as_deref(),
            Some("http://localhost:5200")
        );
    }

    #[test]
    fn host_header_fallback() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("localhost:5200"));
        assert_eq!(
            base_url_from_host(&headers).as_deref(),
            Some("http://localhost:5200")
        );
        headers.insert(
            header::HOST,
            HeaderValue::from_static("tabellarius.example.com"),
        );
        assert_eq!(
            base_url_from_host(&headers).as_deref(),
            Some("https://tabellarius.example.com")
        );
        headers.insert(header::HOST, HeaderValue::from_static("evil.example.com'x"));
        assert_eq!(base_url_from_host(&headers), None);
    }

    #[test]
    fn single_quotes_are_doubled() {
        assert_eq!(single_quoted("a'b\u{2019}c"), "'a''b\u{2019}\u{2019}c'");
    }
}
