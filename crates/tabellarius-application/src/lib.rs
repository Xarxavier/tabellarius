//! Tabellarius application core: entities, ports and use cases.
//!
//! Use cases live in `features::<area>::<use_case>` and expose a `Request`, a `Response` and a
//! handler with `async fn execute(&self, request) -> Result<Response, AppError>`. Adapters
//! (databases, identity providers) implement the traits in `common::ports`. This crate
//! depends on no other Tabellarius crate.

pub mod common;
pub mod features;

pub use common::errors::{AppError, ErrorCode};
