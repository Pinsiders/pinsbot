//! redart: mention -> read -> parse -> resolve -> execute -> reply, for each user on their own
//! PopDEX account.
//!
//! - X: the official X API v2 only (`xapi`, `oauth1`). By default trades arrive over X's
//!   Filtered Stream (`filtered`), whose rules let through only trade-like posts from allowed
//!   authors, with a catch-up search after drops; the Activity API stream (`activity`) with a
//!   mentions poll is the alternative. Both streams are held by `push`. The reply goes out
//!   through `POST /2/tweets` (`reply`), only for trades.
//! - Command: deterministic parser (`command`), smart resolution (`resolve`).
//! - Users: each links an X account and a PopDEX wallet on the site (`web`, `onboarding`,
//!   `siwe`) and approves a trading agent for their own account; its key is sealed
//!   (`crypto`) in the user store (`users`).
//! - Execution: each user's own PopDEX account, through their agent, with redart's Builder
//!
//! Everything else the earlier codebase did (volume sessions, the strategy engine, the web
//! app, the store, cards, linking, stats) was removed for this MVP; see README.md.

pub mod accounts;
pub mod activity;
pub mod command;
pub mod config;
pub mod crypto;
pub mod filtered;
pub mod markets;
pub mod mentions;
pub mod oauth1;
pub mod onboarding;
pub mod pipeline;
pub mod prices;
pub mod push;
pub mod reply;
pub mod resolve;
pub mod siwe;
pub mod state;
pub mod users;
pub mod venues;
pub mod web;
pub mod xapi;
