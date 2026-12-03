//! Pinmaker strategy core: pure, deterministic decisions with no IO.
//!
//! A port of `popdex-maker/strategy` (Python). Every function takes time as an
//! argument and never reads a clock, so the backtester, paper trading and the live
//! engine make identical decisions from identical inputs. `tests/parity.rs` replays
//! golden vectors recorded from the Python reference and requires identical output.

pub mod fees;
pub mod maker;
pub mod num;
pub mod oms;
pub mod params;
pub mod quoting;
pub mod risk;
pub mod sessions;
pub mod signals;
pub mod tickets;

pub use maker::{MakerStrategy, MarketSpec};
pub use params::StrategyParams;
pub use quoting::{Quote, QuoteInputs, Quotes, compute_quotes};
