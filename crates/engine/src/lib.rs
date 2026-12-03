//! Pinmaker engine: per-user sessions on shared PopDEX market data, a fair global
//! transaction scheduler, paper and live venues, the kill switch with a verified-flat
//! stop, the safety-agent watchdog, and cost analytics.

pub mod config;
pub mod estimate;
pub mod keys;
pub mod live;
pub mod paper;
pub mod refs;
pub mod runtime;
pub mod scheduler;
pub mod session;
pub mod stats;
pub mod types;
pub mod watchdog;

pub use config::EngineConfig;
pub use runtime::{CloseAck, EngineDeps, EngineHandle, EngineHealth, EngineInputs, LiveDeps, TradeAck, spawn_engine};
pub use session::{SessionSnapshot, SessionState};
pub use types::{SessionConfig, SessionMode};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("config: {0}")]
    Config(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    NotFound(String),
    /// Refused by a gate (send gate locked, live trading off).
    #[error("{0}")]
    Locked(String),
    #[error("{0}")]
    Capacity(String),
    #[error("store: {0}")]
    Store(pinmaker_store::Error),
    #[error("popdex: {0}")]
    Popdex(#[from] pinmaker_popdex::Error),
    #[error("the engine has stopped")]
    EngineGone,
}

impl From<pinmaker_store::Error> for Error {
    fn from(e: pinmaker_store::Error) -> Self {
        match e {
            pinmaker_store::Error::Conflict(m) => Self::Conflict(m),
            pinmaker_store::Error::NotFound(m) => Self::NotFound(m),
            pinmaker_store::Error::Invalid(m) => Self::Invalid(m),
            other => Self::Store(other),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
