//! PINS (`bot`): mention -> read -> parse -> resolve -> execute -> reply, for each user on their own
//! PopDEX account.
//!
//! - X: the official X API v2 only (`xapi`, `oauth1`). By default trades arrive over X's
//!   Filtered Stream (`filtered`), whose rules let through every mention from a ready user,
//!   with a catch-up search after drops; the Activity API stream (`activity`) with a
//!   mentions poll is the alternative. Both streams are held by `push`. The reply goes out
//!   through `POST /2/tweets` (`reply`), only for trades.
//! - Command: deterministic parser (`command`) for turbo tokens (`l10b50`) and the long form,
//!   with the market codes in `codes` (docs/market-codes.md); smart resolution (`resolve`).
//! - Users: each links an X account ("Connect X", `xlogin`) and a wallet on the site (`web`,
//!   `onboarding`, `siwe`) and approves a trading agent for their own PopDEX account
//!   (`onboarding`); each key is sealed (`crypto`) in the user store (`users`).
//! - Execution: each user's own PopDEX account, through their agent, with PINS's Builder fee
//!   (`accounts`, `venues::popdex` over REST and RPC, `venues::paper`).
//! - Services beside the trade path: the limit watcher (`watch`) follows resting limit orders;
//!   market making (`maker`, `make start btc 10x`) quotes post-only orders with the balance.
//!
//! Everything else the earlier codebase did (volume sessions, the strategy engine, the web
//! app, the store, cards, linking, stats) was removed for this MVP; see README.md.

pub mod accounts;
pub mod activity;
pub mod codes;
pub mod command;
pub mod config;
pub mod crypto;
pub mod filtered;
pub mod lanes;
pub mod maker;
pub mod markets;
pub mod mentions;
pub mod oauth1;
pub mod onboarding;
pub mod pipeline;
pub mod prices;
pub mod push;
pub mod release;
pub mod reply;
pub mod resolve;
pub mod signals;
pub mod siwe;
pub mod stages;
pub mod state;
pub mod users;
pub mod venues;
pub mod watch;
pub mod web;
pub mod xapi;
pub mod xlogin;
