//! Tabellarius desktop mail engine: accounts (IMAP/SMTP and Microsoft Graph), secrets in the OS
//! credential store, a local SQLCipher-encrypted store, incremental sync, user actions and the
//! calendar.
//! See "Mail engine" in docs/ARCHITECTURE.md.

pub mod accounts;
pub mod at_rest;
pub mod broker;
pub mod cache;
pub mod calendar;
pub mod credentials;
pub mod engine;
pub mod error;
pub mod graph;
pub mod headers;
pub mod imap;
pub mod model;
pub mod oauth;
pub mod outgoing;
pub mod presets;
pub mod smtp;
pub mod trust;
pub mod watch;
pub mod windows_zones;

pub use at_rest::{KeyProtector, UnprotectedDevKeyProtector};
pub use broker::{AccountBroker, BrokerAccount, BrokerAccountKind, BrokerToken};
pub use engine::{
    ARRIVAL_SLACK_SECS, ArrivalMark, CalendarData, CapabilitiesDto, Engine, EngineConfig,
    EngineEvents, SyncOutcome, is_arrival,
};
pub use error::{MailError, MailResult, codes};
