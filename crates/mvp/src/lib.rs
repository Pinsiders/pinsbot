//! Pinmaker MVP: mention -> read -> parse -> resolve -> execute -> reply, and nothing else.
//!
//! - X: the official X API v2 only (`xapi`, `oauth1`). Mentions arrive in real time over the
//!   X Activity API stream (`activity`), with a backstop poll of the mentions timeline; the
//!   reply goes out through `POST /2/tweets` (`reply`).
//! - Command: deterministic parser (`command`), smart resolution (`resolve`).
//!
//! Everything else the earlier codebase did (volume sessions, the strategy engine, the web
//! app, the store, cards, linking, stats) was removed for this MVP; see README.md.

pub mod activity;
pub mod command;
pub mod config;
pub mod markets;
pub mod mentions;
pub mod oauth1;
pub mod pipeline;
pub mod prices;
pub mod reply;
pub mod resolve;
pub mod state;
pub mod venues;
pub mod xapi;
