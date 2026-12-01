//! Cookie names and `Set-Cookie` construction. With `secure`, names carry the `__Host-` prefix
//! (Secure, `Path=/`, no `Domain`), so a sibling subdomain cannot plant or overwrite them.

use axum::http::{HeaderMap, HeaderValue, header};

/// Angular's HttpClient reads this cookie and echoes it in [`XSRF_HEADER`] on mutating requests.
pub const XSRF_COOKIE: &str = "XSRF-TOKEN";
pub const XSRF_HEADER: &str = "x-xsrf-token";

#[derive(Debug, Clone, Copy)]
pub struct CookiePolicy {
    pub secure: bool,
}

impl CookiePolicy {
    pub fn session_name(self) -> &'static str {
        if self.secure {
            "__Host-tab_session"
        } else {
            "tab_session"
        }
    }

    pub fn login_name(self) -> &'static str {
        if self.secure {
            "__Host-tab_login"
        } else {
            "tab_login"
        }
    }

    /// `max_age_seconds = 0` deletes the cookie.
    pub fn build(
        self,
        name: &str,
        value: &str,
        max_age_seconds: i64,
        http_only: bool,
    ) -> HeaderValue {
        let mut cookie = format!("{name}={value}; Path=/; Max-Age={max_age_seconds}; SameSite=Lax");
        if http_only {
            cookie.push_str("; HttpOnly");
        }
        if self.secure {
            cookie.push_str("; Secure");
        }
        HeaderValue::from_str(&cookie).expect("cookie values are URL-safe tokens")
    }

    pub fn clear(self, name: &str, http_only: bool) -> HeaderValue {
        self.build(name, "", 0, http_only)
    }
}

/// Reads a cookie from the request's `Cookie` headers.
pub fn read(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.to_owned())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_cookie_among_others() {
        let mut headers = HeaderMap::new();
        headers.append(
            header::COOKIE,
            HeaderValue::from_static("a=1; tab_session=abc"),
        );
        headers.append(header::COOKIE, HeaderValue::from_static("b=2"));
        assert_eq!(read(&headers, "tab_session").as_deref(), Some("abc"));
        assert_eq!(read(&headers, "b").as_deref(), Some("2"));
        assert_eq!(read(&headers, "missing"), None);
    }

    #[test]
    fn secure_cookies_are_host_prefixed_and_flagged() {
        let policy = CookiePolicy { secure: true };
        let cookie = policy.build(policy.session_name(), "v", 60, true);
        assert_eq!(
            cookie.to_str().unwrap(),
            "__Host-tab_session=v; Path=/; Max-Age=60; SameSite=Lax; HttpOnly; Secure"
        );
    }

    #[test]
    fn development_cookies_are_not_secure() {
        let policy = CookiePolicy { secure: false };
        let cookie = policy.clear(XSRF_COOKIE, false);
        assert_eq!(
            cookie.to_str().unwrap(),
            "XSRF-TOKEN=; Path=/; Max-Age=0; SameSite=Lax"
        );
    }
}
