//! Anonymous usage statistics (on by default, one switch to turn off — see
//! [`DEFAULT_USAGE_STATS`] for switching to opt-in; "Privacy & statistics" in README.md).
//!
//! Exactly five fields are sent: a random install id, a random per-launch session id, the event
//! (`open`, `heartbeat` every 30 minutes, `close`), the app version and the OS family. No
//! timestamps, accounts, addresses, mail data or host names. The endpoint is a build-time
//! setting (`TABELLARIUS_STATS_URL`, https only); builds without it never send anything.

mod install_id;
mod payload;
mod sender;
mod settings;

pub use install_id::{INSTALL_ID_FILE, load_or_create as load_or_create_install_id};
pub use payload::{EventKind, Payload};
pub use sender::{
    CLOSE_CAP, HEARTBEAT_EVERY, HttpTransport, REQUEST_TIMEOUT, Stats, StatsInfo, Transport,
    send_with_cap,
};
pub use settings::{DEFAULT_USAGE_STATS, SETTINGS_FILE, Settings};

/// The statistics endpoint compiled into this build, if any (https only).
pub fn compiled_endpoint() -> Option<&'static str> {
    option_env!("TABELLARIUS_STATS_URL").filter(|url| url.starts_with("https://"))
}

/// What the Settings page lists, word for word.
pub const SENT_FIELDS: [&str; 5] = [
    "A random install id (not linked to you or your accounts)",
    "A random id for each time the app runs",
    "When Tabellarius opens and closes (and a signal every 30 minutes while open)",
    "The app version",
    "The operating system family (for example \"windows\")",
];
