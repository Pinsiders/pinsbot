//! Pinmaker strategy core: pure, deterministic decisions with no IO.
//!
//! A port of `popdex-maker/strategy` (Python). Every function takes time as an
//! argument and never reads a clock, so the backtester, paper trading and the live
//! engine make identical decisions from identical inputs.
