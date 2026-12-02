//! The privacy policy link shown in Settings › Privacy & statistics.
//!
//! The policy lives on the website at `/privacy`. Its URL is a build-time setting:
//! `TABELLARIUS_PRIVACY_URL` (https only), or else the origin of `TABELLARIUS_STATS_URL` +
//! `/privacy` (the statistics endpoint is served by the same website). Builds with neither have
//! no link. Only this fixed URL can ever be opened; the UI cannot pass one.

use url::Url;

/// The policy URL for the given build-time values, if any (https only).
pub fn policy_url(explicit: Option<&str>, stats_endpoint: Option<&str>) -> Option<String> {
    let https = |value: &str| {
        Url::parse(value.trim())
            .ok()
            .filter(|u| u.scheme() == "https")
    };
    if let Some(url) = explicit.and_then(https) {
        return Some(url.to_string());
    }
    let mut url = stats_endpoint.and_then(https)?;
    url.set_path("/privacy");
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}

/// The policy URL compiled into this build.
pub fn compiled_policy_url() -> Option<String> {
    policy_url(
        option_env!("TABELLARIUS_PRIVACY_URL"),
        option_env!("TABELLARIUS_STATS_URL"),
    )
}

/// `privacy_policy_url`: the link Settings shows, or `null` when this build has none.
#[tauri::command]
pub fn privacy_policy_url() -> Option<String> {
    compiled_policy_url()
}

/// `open_privacy_policy`: opens the compiled-in policy URL in the default browser.
#[tauri::command]
pub fn open_privacy_policy() -> Result<(), String> {
    let url = compiled_policy_url().ok_or("This build has no privacy policy link.")?;
    open_in_browser(&url).map_err(|e| format!("Could not open the browser: {e}"))
}

#[cfg(windows)]
pub(crate) fn open_in_browser(url: &str) -> std::io::Result<()> {
    // `url` is a parsed https URL compiled into the app, never user input.
    std::process::Command::new("explorer.exe")
        .arg(url)
        .spawn()
        .map(drop)
}

#[cfg(target_os = "macos")]
pub(crate) fn open_in_browser(url: &str) -> std::io::Result<()> {
    std::process::Command::new("open")
        .arg(url)
        .spawn()
        .map(drop)
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn open_in_browser(url: &str) -> std::io::Result<()> {
    std::process::Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_the_explicit_https_url() {
        assert_eq!(
            policy_url(
                Some("https://tabellarius.example.com/privacy"),
                Some("https://other.example.com/api/telemetry/events")
            )
            .as_deref(),
            Some("https://tabellarius.example.com/privacy")
        );
    }

    #[test]
    fn derives_it_from_the_statistics_endpoint() {
        assert_eq!(
            policy_url(
                None,
                Some("https://tabellarius.example.com/api/telemetry/events?x=1")
            )
            .as_deref(),
            Some("https://tabellarius.example.com/privacy")
        );
    }

    #[test]
    fn refuses_anything_but_https() {
        for bad in [
            "http://tabellarius.example.com/privacy",
            "$(TABELLARIUS_PRIVACY_URL)",
            "file:///c:/privacy.html",
            "",
        ] {
            assert_eq!(policy_url(Some(bad), None), None, "{bad}");
            assert_eq!(policy_url(None, Some(bad)), None, "{bad}");
        }
        assert_eq!(policy_url(None, None), None);
    }
}
