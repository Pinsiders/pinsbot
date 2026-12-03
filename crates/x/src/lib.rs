//! Pinmaker on X: users post commands that mention the bot, and the bot runs them on the
//! wallet they linked once on the site. Fixed command words, flexible order, template
//! replies; nothing a post says can move money except a recognised command from the linked
//! account itself, inside the caps that account set on the site.

pub mod cards;
pub mod client;
pub mod executor;
pub mod grammar;
pub mod notify;
pub mod oauth1;
pub mod replies;
pub mod worker;
pub mod x_api;

pub use executor::{CardOut, Executor, ExecutorConfig, Handled, Mention, Reply};
pub use grammar::{Command, Market, ParseError, Range, Side, Venue, parse};
pub use notify::{DmSink, LogDm, Notifier};
pub use worker::{CardCache, LogReplier, MentionSource, ReplySink, SimSource, Spend, Worker};
pub use x_api::{XApiDm, XApiReplier, XApiSource};
