//! Pinmaker on X: users post commands that mention the bot, and the bot runs them on the
//! wallet they linked once on the site. Fixed command words, flexible order, template
//! replies; nothing a post says can move money except a recognised command from the linked
//! account itself, inside the caps that account set on the site.

pub mod cards;
pub mod executor;
pub mod grammar;
pub mod replies;
pub mod worker;

pub use executor::{CardOut, Executor, ExecutorConfig, Handled, Mention, Reply};
pub use grammar::{Command, Market, ParseError, Range, Side, Venue, parse};
pub use worker::{LogReplier, MentionSource, ReplySink, SimSource, Worker};
