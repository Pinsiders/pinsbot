//! Pinmaker MVP: mention -> read -> parse -> resolve -> execute -> reply, and nothing else.
//!
//! - X: the official X API v2 only (`xapi`, `oauth1`). By default trades arrive over X's
//!   Filtered Stream (`filtered`), whose rules let through only trade-like posts from allowed
//!   authors, with a catch-up search after drops; the Activity API stream (`activity`) with a
//!   mentions poll is the alternative. Both streams are held by `push`. The reply goes out
//!   through `POST /2/tweets` (`reply`), only for trades.
//! - Command: deterministic parser (`command`), smart resolution (`resolve`).
//!
//! Everything else the earlier codebase did (volume sessions, the strategy engine, the web
//! app, the store, cards, linking, stats) was removed for this MVP; see README.md.

pub mod activity;
pub mod command;
pub mod config;
pub mod filtered;
pub mod markets;
pub mod mentions;
pub mod oauth1;
pub mod pipeline;
pub mod prices;
pub mod push;
pub mod reply;
pub mod resolve;
pub mod state;
pub mod venues;
pub mod xapi;
