//! Pinmaker MVP: mention -> read -> parse -> resolve -> execute -> reply, and nothing else.
//!
//! - Mentions: twitterapi.io (`mentions`).
//! - Post content: FxTwitter v2 (`fx`).
//! - Command: deterministic parser (`command`), smart resolution (`resolve`).
//! - Reply: official X API (`reply`, `oauth1`).
//!
//! Everything else the earlier codebase did (volume sessions, the strategy engine, the web
//! app, the store, cards, linking, stats) was removed for this MVP; see README.md.

pub mod command;
pub mod config;
pub mod fx;
pub mod markets;
pub mod mentions;
pub mod oauth1;
pub mod pipeline;
pub mod prices;
pub mod reply;
pub mod resolve;
pub mod state;
pub mod venues;
