//! Pinmaker HTTP and WebSocket API for the web app.

pub mod auth;
mod routes;
mod x;

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use pinmaker_engine::{EngineConfig, EngineHandle};
use pinmaker_popdex::Network;
use pinmaker_popdex::rest::RestClient;
use pinmaker_popdex::rpc::RpcClient;
use pinmaker_store::{MasterKey, Store};
use serde_json::{Value, json};

pub use routes::router;

pub struct AppInner {
    pub engine: EngineHandle,
    pub store: Arc<dyn Store>,
    pub config: Arc<EngineConfig>,
    pub network: Network,
    /// PopDEX reads. `None` in offline tests: account and MegaPop endpoints then return 503.
    pub rest: Option<RestClient>,
    pub rpc: Option<RpcClient>,
    /// Needed to create agent keys. Without it the server can run paper sessions only.
    pub master: Option<Arc<MasterKey>>,
    pub tokens: auth::TokenKey,
    /// The web app's host as it appears in SIWE messages, e.g. "localhost:3100".
    pub siwe_domain: String,
    /// Sets the Secure flag on the session cookie.
    pub secure_cookie: bool,
    pub cache: Mutex<Cache>,
    /// Pinmaker on X, when enabled (`serve --x ...`).
    pub x: Option<XState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XMode {
    /// Mentions arrive through `POST /api/x/sim` (local testing; nothing reaches X).
    Sim,
}

pub struct XState {
    pub executor: Arc<pinmaker_x::Executor>,
    pub mode: XMode,
    pub bot_handle: String,
    /// Recent card images by id (the post they answer), for the cabinet and sharing.
    pub cards: Mutex<std::collections::VecDeque<(String, Vec<u8>)>>,
}

impl XState {
    pub fn keep_card(&self, id: &str, png: Vec<u8>) {
        let mut c = self.cards.lock().expect("cards lock");
        c.retain(|(k, _)| k != id);
        c.push_back((id.to_string(), png));
        while c.len() > 200 {
            c.pop_front();
        }
    }
    pub fn card(&self, id: &str) -> Option<Vec<u8>> {
        self.cards.lock().expect("cards lock").iter().find(|(k, _)| k == id).map(|(_, v)| v.clone())
    }
}

#[derive(Default)]
pub struct Cache {
    pub referral: Option<(i64, Value)>,
    pub megapop: Option<(i64, Value)>,
}

pub type AppState = Arc<AppInner>;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub msg: String,
}

impl ApiError {
    pub fn new(status: StatusCode, msg: impl Into<String>) -> Self {
        Self { status, msg: msg.into() }
    }
    pub fn bad(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, msg)
    }
    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "sign in first")
    }
    pub fn unavailable(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, msg)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"error": self.msg}))).into_response()
    }
}

impl From<pinmaker_engine::Error> for ApiError {
    fn from(e: pinmaker_engine::Error) -> Self {
        use pinmaker_engine::Error as E;
        let status = match &e {
            E::Invalid(_) | E::Config(_) => StatusCode::BAD_REQUEST,
            E::Conflict(_) => StatusCode::CONFLICT,
            E::NotFound(_) => StatusCode::NOT_FOUND,
            E::Locked(_) => StatusCode::LOCKED,
            E::Capacity(_) | E::EngineGone => StatusCode::SERVICE_UNAVAILABLE,
            E::Store(_) => StatusCode::INTERNAL_SERVER_ERROR,
            E::Popdex(_) => StatusCode::BAD_GATEWAY,
        };
        Self::new(status, e.to_string())
    }
}

impl From<pinmaker_store::Error> for ApiError {
    fn from(e: pinmaker_store::Error) -> Self {
        pinmaker_engine::Error::from(e).into()
    }
}

impl From<pinmaker_popdex::Error> for ApiError {
    fn from(e: pinmaker_popdex::Error) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, format!("PopDEX: {e}"))
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
