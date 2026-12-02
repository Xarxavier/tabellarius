//! System account broker port: Microsoft accounts already connected to the operating system
//! (on Windows the Web Account Manager, implemented in the desktop app). The broker keeps the
//! credentials; the engine stores only the broker's account id and keeps access tokens in memory.
//! See "Mail engine › Accounts" in docs/ARCHITECTURE.md.

use serde::Serialize;
use zeroize::Zeroizing;

use crate::error::{MailError, MailResult, codes};

/// True when a broker error is the user's explicit cancel (no browser fallback then).
pub fn is_user_cancel(error: &MailError) -> bool {
    error.code == codes::SIGN_IN_CANCELLED
}

/// Personal Microsoft account (Outlook.com, Hotmail) or work/school (Microsoft Entra ID).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BrokerAccountKind {
    Personal,
    WorkOrSchool,
}

/// An account the broker knows. `id` is opaque to the engine and stable for the broker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrokerAccount {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub kind: BrokerAccountKind,
}

/// An access token from the broker (never persisted).
pub struct BrokerToken {
    pub access_token: Zeroizing<String>,
    /// Seconds until expiry, when the broker says.
    pub expires_in: Option<u64>,
    /// Scopes granted, when the broker says (empty: assume the requested ones).
    pub granted_scopes: Vec<String>,
}

impl std::fmt::Debug for BrokerToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrokerToken")
            .field("access_token", &"<redacted>")
            .field("expires_in", &self.expires_in)
            .field("granted_scopes", &self.granted_scopes)
            .finish()
    }
}

/// The operating system's account broker. Errors use the `tabMailSignIn*` codes:
/// `SIGN_IN_CANCELLED` **only** when the user explicitly cancelled the broker's dialog (the
/// engine then stops; see [`is_user_cancel`]); `SIGN_IN_REQUIRED` when the user must interact;
/// `SIGN_IN_UNAVAILABLE` when the broker cannot be used here; `SIGN_IN_FAILED` for anything
/// else. Every error but a cancel makes the engine continue in the browser.
#[async_trait::async_trait]
pub trait AccountBroker: Send + Sync {
    /// Accounts connected to the system that this app may use (empty when none or not allowed).
    async fn accounts(&self) -> MailResult<Vec<BrokerAccount>>;

    /// A token without any user interface. Called from background sync too, so it must never
    /// show anything.
    async fn token_silent(&self, account_id: &str, scopes: &str) -> MailResult<BrokerToken>;

    /// A token with the broker's own dialog (consent, password, MFA). Only ever called for a
    /// user action. `None` lets the user pick a personal account connected to the system (such
    /// accounts cannot be listed by apps).
    async fn token_interactive(
        &self,
        account_id: Option<&str>,
        scopes: &str,
    ) -> MailResult<(BrokerAccount, BrokerToken)>;
}
