//! The operating system's display language, so the UI starts in the user's language.
//!
//! The UI only distinguishes Spanish ("es*") from everything else (English); this returns the
//! raw BCP 47 tag and leaves that choice to the frontend. On Windows `sys-locale` reads the user
//! default locale (GetUserDefaultLocaleName); elsewhere it reads the usual environment settings.

/// A BCP 47 language tag ("es-ES", "en-US"), cleaned up: POSIX forms ("es_ES.UTF-8",
/// "es_ES@euro") become "es-ES"; empty, "C" and "POSIX" mean unknown.
pub fn normalize(raw: &str) -> Option<String> {
    let tag = raw
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .trim()
        .replace('_', "-");
    let valid = !tag.is_empty()
        && tag.len() <= 35
        && tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    (valid && tag != "C" && tag != "POSIX").then_some(tag)
}

/// `app_locale`: the OS display language as a BCP 47 tag, or `null` when it cannot be read.
#[tauri::command]
pub fn app_locale() -> Option<String> {
    sys_locale::get_locale().as_deref().and_then(normalize)
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn keeps_bcp47_tags() {
        assert_eq!(normalize("es-ES").as_deref(), Some("es-ES"));
        assert_eq!(normalize("en-US").as_deref(), Some("en-US"));
        assert_eq!(normalize("es-419").as_deref(), Some("es-419"));
    }

    #[test]
    fn converts_posix_locales() {
        assert_eq!(normalize("es_ES.UTF-8").as_deref(), Some("es-ES"));
        assert_eq!(normalize("ca_ES@euro").as_deref(), Some("ca-ES"));
    }

    #[test]
    fn rejects_unknown_or_malformed_values() {
        assert_eq!(normalize(""), None);
        assert_eq!(normalize("C"), None);
        assert_eq!(normalize("POSIX.UTF-8"), None);
        assert_eq!(normalize("es ES"), None);
        assert_eq!(normalize(&"x".repeat(64)), None);
    }

    #[test]
    fn reads_the_os_locale_without_failing() {
        if let Some(tag) = super::app_locale() {
            assert!(normalize(&tag).is_some());
        }
    }
}
