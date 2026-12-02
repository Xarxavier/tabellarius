//! Microsoft accounts connected to Windows, through the Web Account Manager (WAM,
//! `Windows.Security.Authentication.Web.Core`): the mail engine's `AccountBroker`.
//!
//! - Work or school accounts (Settings › Accounts › Access work or school / Email & accounts) are
//!   listed with `FindAllAccountsAsync(provider "organizations", client id)`.
//! - Personal accounts (`consumers`) cannot be listed by apps (`NotAllowedByProvider`); the user
//!   picks one in the Windows dialog (`RequestTokenForWindowAsync` without an account).
//! - Silent requests (`GetTokenSilentlyAsync`) run on a blocking worker thread and never show UI;
//!   dialogs are started on the main thread, owned by the main window
//!   (`IWebAuthenticationCoreManagerInterop`, the one place that needs `unsafe`: `mod native`).
//!
//! Requests follow what MSAL sends to WAM: `wam_compat=2.0` for Entra ID (v2 scopes; the
//! response carries `TokenExpiresOn` and `wamcompat_scopes`), `api-version=2.0` +
//! `oauth2_batch=1` for personal accounts (the token is then a form-encoded
//! `access_token=…&scope=…&expires_in=…`). The app registration must list the broker redirect
//! URI `ms-appx-web://microsoft.aad.brokerplugin/<client id>` (docs/ARCHITECTURE.md).
//!
//! Account ids handed to the engine are `<authority>|<WebAccount.Id>`, so the right provider can
//! be found again. Nothing here stores credentials: Windows keeps them.

use tabellarius_mail::codes;
use tabellarius_mail::{BrokerAccountKind, MailError};

/// WAM provider id of Microsoft accounts (personal and work/school, told apart by authority).
pub const PROVIDER_ID: &str = "https://login.microsoft.com";
pub const ORGANIZATIONS: &str = "organizations";
pub const CONSUMERS: &str = "consumers";

/// `<authority>|<web account id>`.
pub fn encode_account_id(authority: &str, web_account_id: &str) -> String {
    format!("{authority}|{web_account_id}")
}

/// The authority (only the two known ones) and the WAM account id.
pub fn decode_account_id(id: &str) -> Option<(&'static str, &str)> {
    let (authority, web_id) = id.split_once('|')?;
    if web_id.is_empty() {
        return None;
    }
    match authority {
        ORGANIZATIONS => Some((ORGANIZATIONS, web_id)),
        CONSUMERS => Some((CONSUMERS, web_id)),
        _ => None,
    }
}

pub fn kind_of(authority: &str) -> BrokerAccountKind {
    if authority == CONSUMERS {
        BrokerAccountKind::Personal
    } else {
        BrokerAccountKind::WorkOrSchool
    }
}

/// Seconds until `TokenExpiresOn`: Unix seconds, or a Windows FILETIME (100 ns since 1601).
pub fn expires_in_from(expires_on: &str, now_unix: i64) -> Option<u64> {
    let value: i64 = expires_on.trim().parse().ok()?;
    let unix = if value > 100_000_000_000_000 {
        value / 10_000_000 - 11_644_473_600
    } else {
        value
    };
    Some(u64::try_from(unix - now_unix).unwrap_or(0))
}

/// Space-separated scope list → scopes (empty entries dropped).
pub fn split_scopes(scopes: &str) -> Vec<String> {
    scopes
        .replace("%20", " ")
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// A personal-account (v2 batch) response: `access_token=…&scope=…&expires_in=…`. `None` when the
/// token is a bare access token.
pub fn parse_form_token(token: &str) -> Option<(String, Vec<String>, Option<u64>)> {
    if !token.contains("access_token=") {
        return None;
    }
    let mut access = None;
    let mut scope = Vec::new();
    let mut expires = None;
    for (key, value) in url::form_urlencoded::parse(token.as_bytes()) {
        match key.to_ascii_lowercase().as_str() {
            "access_token" => access = Some(value.into_owned()),
            "scope" => scope = split_scopes(&value),
            "expires_in" => expires = value.trim().parse().ok(),
            _ => {}
        }
    }
    access
        .filter(|a| !a.is_empty())
        .map(|a| (a, scope, expires))
}

/// `WebTokenRequestStatus` values (kept numeric so this maps and tests on every platform).
pub mod status {
    pub const SUCCESS: i32 = 0;
    pub const USER_CANCEL: i32 = 1;
    pub const ACCOUNT_SWITCH: i32 = 2;
    pub const USER_INTERACTION_REQUIRED: i32 = 3;
    pub const ACCOUNT_PROVIDER_NOT_AVAILABLE: i32 = 4;
    pub const PROVIDER_ERROR: i32 = 5;
}

/// Name of a `WebTokenRequestStatus` value, for the diagnostic log.
pub fn status_name(request_status: i32) -> &'static str {
    match request_status {
        status::SUCCESS => "Success",
        status::USER_CANCEL => "UserCancel",
        status::ACCOUNT_SWITCH => "AccountSwitch",
        status::USER_INTERACTION_REQUIRED => "UserInteractionRequired",
        status::ACCOUNT_PROVIDER_NOT_AVAILABLE => "AccountProviderNotAvailable",
        status::PROVIDER_ERROR => "ProviderError",
        _ => "Unknown",
    }
}

/// The diagnostic log line of a failed WAM request: stage, provider and authority, status and
/// the provider's error code as an HRESULT (`0x80048820`). Never tokens, addresses, account ids
/// or provider messages (they may contain account details).
pub fn failure_log_line(
    stage: &str,
    authority: &str,
    request_status: i32,
    provider_code: u32,
) -> String {
    format!(
        "WAM {stage} request failed: provider {PROVIDER_ID} authority {authority}, WebTokenRequestStatus {} ({request_status}), ProviderError {provider_code:#010x}",
        status_name(request_status)
    )
}

/// The engine error for a failed WAM request (logged with [`failure_log_line`]). Only
/// `UserCancel` maps to `SIGN_IN_CANCELLED`, which is what stops the engine's browser fallback.
pub fn request_error(
    stage: &str,
    authority: &str,
    request_status: i32,
    provider_code: u32,
) -> MailError {
    tracing::info!(
        "{}",
        failure_log_line(stage, authority, request_status, provider_code)
    );
    match request_status {
        status::USER_CANCEL => MailError::new(codes::SIGN_IN_CANCELLED, "Sign-in was cancelled."),
        status::USER_INTERACTION_REQUIRED | status::ACCOUNT_SWITCH => MailError::new(
            codes::SIGN_IN_REQUIRED,
            "Windows needs you to sign in to this account.",
        ),
        status::ACCOUNT_PROVIDER_NOT_AVAILABLE => MailError::new(
            codes::SIGN_IN_UNAVAILABLE,
            "Windows sign-in is not available on this computer.",
        ),
        _ => MailError::new(
            codes::SIGN_IN_FAILED,
            "Windows could not sign in to this Microsoft account.",
        ),
    }
}

#[cfg(windows)]
pub use windows_impl::WamBroker;

/// The Windows broker when this build has a Microsoft client id (and the platform is Windows).
pub fn platform_broker(
    app: &tauri::AppHandle,
    oauth: Option<&tabellarius_mail::oauth::OAuthConfig>,
) -> Option<std::sync::Arc<dyn tabellarius_mail::AccountBroker>> {
    #[cfg(windows)]
    {
        oauth.map(|config| {
            std::sync::Arc::new(WamBroker::new(app.clone(), config.client_id.clone()))
                as std::sync::Arc<dyn tabellarius_mail::AccountBroker>
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (app, oauth);
        None
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::sync::mpsc;

    use tabellarius_mail::codes;
    use tabellarius_mail::{AccountBroker, BrokerAccount, BrokerToken, MailError, MailResult};
    use tauri::Manager;
    use windows::Security::Authentication::Web::Core::{
        FindAllWebAccountsStatus, WebAuthenticationCoreManager, WebTokenRequest,
        WebTokenRequestResult,
    };
    use windows::Security::Credentials::{WebAccount, WebAccountProvider};
    use windows::core::HSTRING;
    use windows_future::IAsyncOperation;
    use zeroize::Zeroizing;

    use super::*;

    pub struct WamBroker {
        app: tauri::AppHandle,
        client_id: String,
    }

    impl WamBroker {
        pub fn new(app: tauri::AppHandle, client_id: String) -> Self {
            Self { app, client_id }
        }
    }

    fn unavailable(detail: windows::core::Error) -> MailError {
        tracing::info!(
            "WAM unavailable: provider {PROVIDER_ID}, HRESULT {:#010x}",
            detail.code().0 as u32
        );
        MailError::new(
            codes::SIGN_IN_UNAVAILABLE,
            "Windows sign-in is not available on this computer.",
        )
    }

    fn failed(detail: windows::core::Error) -> MailError {
        tracing::info!(
            "WAM call failed: provider {PROVIDER_ID}, HRESULT {:#010x}",
            detail.code().0 as u32
        );
        MailError::new(
            codes::SIGN_IN_FAILED,
            "Windows could not sign in to this Microsoft account.",
        )
    }

    fn provider(authority: &str) -> MailResult<WebAccountProvider> {
        WebAuthenticationCoreManager::FindAccountProviderWithAuthorityAsync(
            &HSTRING::from(PROVIDER_ID),
            &HSTRING::from(authority),
        )
        .and_then(|op| op.join())
        .map_err(unavailable)
    }

    fn property(account: &WebAccount, key: &str) -> Option<String> {
        account
            .Properties()
            .ok()?
            .Lookup(&HSTRING::from(key))
            .ok()
            .map(|v| v.to_string())
            .filter(|v| !v.is_empty())
    }

    fn broker_account(authority: &str, account: &WebAccount) -> MailResult<BrokerAccount> {
        let web_id = account.Id().map_err(failed)?.to_string();
        let email = account.UserName().map_err(failed)?.to_string();
        Ok(BrokerAccount {
            id: encode_account_id(authority, &web_id),
            display_name: property(account, "DisplayName").unwrap_or_default(),
            email,
            kind: kind_of(authority),
        })
    }

    /// Accounts of one provider that this client id may use; empty when not allowed.
    fn list(authority: &str, client_id: &str) -> MailResult<Vec<BrokerAccount>> {
        let provider = provider(authority)?;
        let result = WebAuthenticationCoreManager::FindAllAccountsWithClientIdAsync(
            &provider,
            &HSTRING::from(client_id),
        )
        .and_then(|op| op.join())
        .map_err(unavailable)?;
        let status = result.Status().map_err(unavailable)?;
        if status != FindAllWebAccountsStatus::Success {
            let code = result
                .ProviderError()
                .and_then(|e| e.ErrorCode())
                .unwrap_or(0);
            tracing::info!(
                "WAM accounts not listed: provider {PROVIDER_ID} authority {authority}, FindAllWebAccountsStatus {}, ProviderError {code:#010x}",
                status.0
            );
            return Ok(Vec::new());
        }
        let accounts = result.Accounts().map_err(unavailable)?;
        let mut out = Vec::new();
        for i in 0..accounts.Size().map_err(unavailable)? {
            let account = accounts.GetAt(i).map_err(unavailable)?;
            out.push(broker_account(authority, &account)?);
        }
        Ok(out)
    }

    fn request(
        provider: &WebAccountProvider,
        authority: &str,
        scopes: &str,
        client_id: &str,
    ) -> MailResult<WebTokenRequest> {
        let request =
            WebTokenRequest::Create(provider, &HSTRING::from(scopes), &HSTRING::from(client_id))
                .map_err(failed)?;
        let properties = request.Properties().map_err(failed)?;
        let set = |k: &str, v: &str| {
            properties
                .Insert(&HSTRING::from(k), &HSTRING::from(v))
                .map(drop)
                .map_err(failed)
        };
        if authority == CONSUMERS {
            set("api-version", "2.0")?;
            set("oauth2_batch", "1")?;
        } else {
            set("wam_compat", "2.0")?;
        }
        Ok(request)
    }

    /// The token (and the account it belongs to) of a finished request.
    fn read_result(
        stage: &str,
        authority: &str,
        result: WebTokenRequestResult,
    ) -> MailResult<(BrokerAccount, BrokerToken)> {
        let status = result.ResponseStatus().map_err(failed)?.0;
        if status != status::SUCCESS {
            let code = result
                .ResponseError()
                .and_then(|e| e.ErrorCode())
                .unwrap_or(0);
            return Err(request_error(stage, authority, status, code));
        }
        let response = result
            .ResponseData()
            .and_then(|d| d.GetAt(0))
            .map_err(failed)?;
        let account = broker_account(authority, &response.WebAccount().map_err(failed)?)?;
        let raw = Zeroizing::new(response.Token().map_err(failed)?.to_string());
        let props = response.Properties().map_err(failed)?;
        let prop = |k: &str| props.Lookup(&HSTRING::from(k)).ok().map(|v| v.to_string());
        let token = match parse_form_token(&raw) {
            Some((access, scopes, expires_in)) => BrokerToken {
                access_token: Zeroizing::new(access),
                expires_in,
                granted_scopes: scopes,
            },
            None => BrokerToken {
                access_token: raw.clone(),
                expires_in: prop("TokenExpiresOn").and_then(|v| expires_in_from(&v, chrono_now())),
                granted_scopes: prop("wamcompat_scopes")
                    .or_else(|| prop("scope"))
                    .map(|s| split_scopes(&s))
                    .unwrap_or_default(),
            },
        };
        if token.access_token.is_empty() {
            return Err(MailError::new(
                codes::SIGN_IN_FAILED,
                "Windows returned no access token.",
            ));
        }
        Ok((account, token))
    }

    fn chrono_now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn find_account(provider: &WebAccountProvider, web_id: &str) -> MailResult<WebAccount> {
        WebAuthenticationCoreManager::FindAccountAsync(provider, &HSTRING::from(web_id))
            .and_then(|op| op.join())
            .map_err(|e| {
                tracing::info!(
                    "WAM account not found: provider {PROVIDER_ID}, HRESULT {:#010x}",
                    e.code().0 as u32
                );
                MailError::new(
                    codes::SIGN_IN_REQUIRED,
                    "This account is no longer connected to Windows.",
                )
            })
    }

    fn silent(account_id: &str, scopes: &str, client_id: &str) -> MailResult<BrokerToken> {
        let (authority, web_id) = decode_account_id(account_id)
            .ok_or_else(|| MailError::invalid("Unknown Windows account."))?;
        let provider = provider(authority)?;
        let account = find_account(&provider, web_id)?;
        let request = request(&provider, authority, scopes, client_id)?;
        let result =
            WebAuthenticationCoreManager::GetTokenSilentlyWithWebAccountAsync(&request, &account)
                .and_then(|op| op.join())
                .map_err(failed)?;
        read_result("silent", authority, result).map(|(_, token)| token)
    }

    /// Starts the Windows dialog on the main thread (owned by the main window) and waits for
    /// it on this (blocking) thread.
    fn interactive(
        app: &tauri::AppHandle,
        account_id: Option<&str>,
        scopes: &str,
        client_id: &str,
    ) -> MailResult<(BrokerAccount, BrokerToken)> {
        let (authority, web_id) = match account_id {
            Some(id) => {
                let (authority, web_id) = decode_account_id(id)
                    .ok_or_else(|| MailError::invalid("Unknown Windows account."))?;
                (authority, Some(web_id))
            }
            None => (CONSUMERS, None),
        };
        let provider = provider(authority)?;
        let account = web_id.map(|id| find_account(&provider, id)).transpose()?;
        let request = request(&provider, authority, scopes, client_id)?;
        let window = app.get_webview_window("main").ok_or_else(|| {
            MailError::new(codes::SIGN_IN_FAILED, "The main window is not available.")
        })?;
        let (tx, rx) = mpsc::channel::<MailResult<IAsyncOperation<WebTokenRequestResult>>>();
        app.run_on_main_thread(move || {
            let started = window
                .hwnd()
                .map_err(|_| {
                    MailError::new(codes::SIGN_IN_FAILED, "The main window is not available.")
                })
                .and_then(|hwnd| {
                    let hwnd = windows::Win32::Foundation::HWND(hwnd.0);
                    native::request_for_window(hwnd, &request, account.as_ref()).map_err(failed)
                });
            let _ = tx.send(started);
        })
        .map_err(|_| MailError::new(codes::SIGN_IN_FAILED, "The app is closing."))?;
        let operation = rx
            .recv()
            .map_err(|_| MailError::new(codes::SIGN_IN_FAILED, "The app is closing."))??;
        let result = operation.join().map_err(failed)?;
        read_result("interactive", authority, result)
    }

    async fn blocking<T: Send + 'static>(
        job: impl FnOnce() -> MailResult<T> + Send + 'static,
    ) -> MailResult<T> {
        tokio::task::spawn_blocking(job).await.map_err(|_| {
            MailError::new(
                codes::SIGN_IN_FAILED,
                "Windows sign-in stopped unexpectedly.",
            )
        })?
    }

    #[async_trait::async_trait]
    impl AccountBroker for WamBroker {
        async fn accounts(&self) -> MailResult<Vec<BrokerAccount>> {
            let client_id = self.client_id.clone();
            blocking(move || {
                let mut all = list(ORGANIZATIONS, &client_id)?;
                // Usually not allowed for apps; kept in case Windows lists them.
                all.extend(list(CONSUMERS, &client_id).unwrap_or_default());
                Ok(all)
            })
            .await
        }

        async fn token_silent(&self, account_id: &str, scopes: &str) -> MailResult<BrokerToken> {
            let (id, scopes, client_id) = (
                account_id.to_string(),
                scopes.to_string(),
                self.client_id.clone(),
            );
            blocking(move || silent(&id, &scopes, &client_id)).await
        }

        async fn token_interactive(
            &self,
            account_id: Option<&str>,
            scopes: &str,
        ) -> MailResult<(BrokerAccount, BrokerToken)> {
            let (app, id, scopes, client_id) = (
                self.app.clone(),
                account_id.map(str::to_string),
                scopes.to_string(),
                self.client_id.clone(),
            );
            blocking(move || interactive(&app, id.as_deref(), &scopes, &client_id)).await
        }
    }

    /// Manual check against this computer's real Web Account Manager (unpackaged test exe):
    /// `cargo test -p tabellarius-desktop wam_on_this_computer -- --ignored --nocapture`.
    /// Prints only counts, kinds and status codes, never addresses.
    #[cfg(test)]
    mod live {
        use super::*;

        #[test]
        #[ignore = "uses this computer's Windows accounts"]
        fn wam_on_this_computer() {
            let client_id = option_env!("TABELLARIUS_GRAPH_CLIENT_ID")
                .unwrap_or("00000000-0000-0000-0000-000000000001");
            for authority in [ORGANIZATIONS, CONSUMERS] {
                let listed = list(authority, client_id);
                println!(
                    "{authority}: {:?}",
                    listed.as_ref().map(|a| a.len()).map_err(|e| e.code)
                );
                if let Some(first) = listed.ok().and_then(|a| a.into_iter().next()) {
                    println!(
                        "  kind {:?}, has @ {}",
                        first.kind,
                        first.email.contains('@')
                    );
                    let silent = silent(&first.id, "User.Read Mail.Read", client_id);
                    println!(
                        "  silent: {:?}",
                        silent.map(|_| "token").map_err(|e| e.code)
                    );
                }
            }
        }
    }

    /// The window-owned WAM dialog: `IWebAuthenticationCoreManagerInterop` methods are `unsafe`
    /// in the bindings (raw HWND); this is the only unsafe code of the module.
    #[allow(unsafe_code)]
    mod native {
        use windows::Security::Authentication::Web::Core::{
            WebAuthenticationCoreManager, WebTokenRequest, WebTokenRequestResult,
        };
        use windows::Security::Credentials::WebAccount;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::WinRT::IWebAuthenticationCoreManagerInterop;
        use windows_future::IAsyncOperation;

        /// Must run on the thread that owns `hwnd` (the main thread).
        pub fn request_for_window(
            hwnd: HWND,
            request: &WebTokenRequest,
            account: Option<&WebAccount>,
        ) -> windows::core::Result<IAsyncOperation<WebTokenRequestResult>> {
            let interop = windows::core::factory::<
                WebAuthenticationCoreManager,
                IWebAuthenticationCoreManagerInterop,
            >()?;
            match account {
                // SAFETY: `hwnd` is the live main window (from Tauri, on its own thread);
                // `request`/`account` are valid WinRT objects; the result type is the
                // documented `IAsyncOperation<WebTokenRequestResult>`.
                Some(account) => unsafe {
                    interop.RequestTokenWithWebAccountForWindowAsync(hwnd, request, account)
                },
                // SAFETY: as above.
                None => unsafe { interop.RequestTokenForWindowAsync(hwnd, request) },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_ids_round_trip_only_for_known_authorities() {
        let id = encode_account_id(ORGANIZATIONS, "abc|def");
        assert_eq!(decode_account_id(&id), Some((ORGANIZATIONS, "abc|def")));
        assert_eq!(decode_account_id("consumers|x"), Some((CONSUMERS, "x")));
        assert_eq!(decode_account_id("common|x"), None);
        assert_eq!(decode_account_id("organizations|"), None);
        assert_eq!(decode_account_id("nothing"), None);
        assert_eq!(kind_of(CONSUMERS), BrokerAccountKind::Personal);
        assert_eq!(kind_of(ORGANIZATIONS), BrokerAccountKind::WorkOrSchool);
    }

    #[test]
    fn expiry_from_unix_seconds_or_filetime() {
        assert_eq!(expires_in_from("1000", 400), Some(600));
        assert_eq!(expires_in_from("100", 400), Some(0));
        // 1970-01-01T00:10:00Z as FILETIME.
        let filetime = (600 + 11_644_473_600i64) * 10_000_000;
        assert_eq!(expires_in_from(&filetime.to_string(), 0), Some(600));
        assert_eq!(expires_in_from("soon", 0), None);
    }

    #[test]
    fn personal_account_batch_tokens_are_form_encoded() {
        let (token, scopes, expires) = parse_form_token(
            "token_type=bearer&access_token=at%2B1&scope=User.Read%20Mail.Read&expires_in=3599",
        )
        .unwrap();
        assert_eq!(token, "at+1");
        assert_eq!(scopes, vec!["User.Read", "Mail.Read"]);
        assert_eq!(expires, Some(3599));
        assert!(parse_form_token("eyJ0eXAi.bare.jwt").is_none());
        assert!(parse_form_token("access_token=&scope=x").is_none());
    }

    #[test]
    fn scopes_split_on_spaces() {
        assert_eq!(
            split_scopes(" User.Read  Mail.Read%20Calendars.ReadWrite "),
            vec!["User.Read", "Mail.Read", "Calendars.ReadWrite"]
        );
    }

    #[test]
    fn the_failure_log_line_has_codes_and_no_account_data() {
        let line = failure_log_line(
            "interactive",
            CONSUMERS,
            status::PROVIDER_ERROR,
            0x8004_8820,
        );
        assert_eq!(
            line,
            "WAM interactive request failed: provider https://login.microsoft.com authority consumers, WebTokenRequestStatus ProviderError (5), ProviderError 0x80048820"
        );
        assert!(
            failure_log_line("silent", ORGANIZATIONS, 3, 0xcaa1_0001)
                .contains("UserInteractionRequired (3), ProviderError 0xcaa10001")
        );
    }

    #[test]
    fn request_statuses_map_to_engine_codes() {
        let error = |status, code| request_error("interactive", CONSUMERS, status, code);
        assert_eq!(error(status::USER_CANCEL, 0).code, codes::SIGN_IN_CANCELLED);
        assert_eq!(
            error(status::USER_INTERACTION_REQUIRED, 0xcaa1_0001).code,
            codes::SIGN_IN_REQUIRED
        );
        assert_eq!(
            error(status::ACCOUNT_PROVIDER_NOT_AVAILABLE, 0).code,
            codes::SIGN_IN_UNAVAILABLE
        );
        assert_eq!(
            error(status::PROVIDER_ERROR, 0x8004_8820).code,
            codes::SIGN_IN_FAILED
        );
    }
}
