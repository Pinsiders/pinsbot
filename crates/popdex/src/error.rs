use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("websocket: {0}")]
    Ws(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("PopDEX API error {code}: {msg}")]
    Api { code: String, msg: String },
    #[error("JSON-RPC error {code}: {message}")]
    Rpc { code: i64, message: String },
    #[error("rate limited: blocked for {0:.1}s")]
    RateLimited(f64),
    #[error("request skipped: optional call while the IP weight budget is near its limit")]
    BudgetSkipped,
    #[error("sending transactions is locked (set PINMAKER_ALLOW_SEND to the network name to unlock)")]
    SendLocked,
    #[error("signer refused: {0}")]
    SignerRefused(String),
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("abi decode: {0}")]
    Abi(#[from] alloy_sol_types::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
