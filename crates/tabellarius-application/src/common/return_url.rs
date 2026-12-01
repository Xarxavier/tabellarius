/// Where the browser lands after signing in when no (valid) return URL was requested.
pub const DEFAULT_RETURN_URL: &str = "/app";

const MAX_RETURN_URL_LENGTH: usize = 512;

/// Accepts only same-origin relative paths (`/app`, `/app?x=1#y`), so `/auth/login?returnUrl=`
/// can never become an open redirect. Anything else falls back to [`DEFAULT_RETURN_URL`].
pub fn sanitize_return_url(candidate: Option<&str>) -> String {
    match candidate {
        Some(url) if is_safe_relative_url(url) => url.to_owned(),
        _ => DEFAULT_RETURN_URL.to_owned(),
    }
}

fn is_safe_relative_url(url: &str) -> bool {
    let mut chars = url.chars();
    url.len() <= MAX_RETURN_URL_LENGTH
        && chars.next() == Some('/')
        // "//host" and "/\host" are protocol-relative for browsers.
        && !matches!(chars.next(), Some('/' | '\\'))
        && !url.contains('\\')
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
        // Never bounce back into the sign-in flow itself.
        && !url.starts_with("/auth/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_relative_paths() {
        assert_eq!(sanitize_return_url(Some("/app")), "/app");
        assert_eq!(
            sanitize_return_url(Some("/app/settings?tab=1#top")),
            "/app/settings?tab=1#top"
        );
    }

    #[test]
    fn rejects_everything_that_could_leave_the_origin() {
        for url in [
            "https://example.com",
            "//example.com",
            "/\\example.com",
            "\\\\example.com",
            "/app\\..\\x",
            "javascript:alert(1)",
            "app",
            "",
            "/ space",
            "/app\n",
            "/\t/example.com",
            "/auth/login",
        ] {
            assert_eq!(
                sanitize_return_url(Some(url)),
                DEFAULT_RETURN_URL,
                "{url:?}"
            );
        }
    }

    #[test]
    fn rejects_overlong_urls() {
        let url = format!("/{}", "a".repeat(MAX_RETURN_URL_LENGTH));
        assert_eq!(sanitize_return_url(Some(&url)), DEFAULT_RETURN_URL);
    }

    #[test]
    fn defaults_when_missing() {
        assert_eq!(sanitize_return_url(None), DEFAULT_RETURN_URL);
    }
}
