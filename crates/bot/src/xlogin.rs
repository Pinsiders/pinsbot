//! "Connect X" on the site: X's OAuth 2.0 Authorization Code Flow with PKCE, used once per
//! link and only to learn which X account belongs to the signed-in wallet.
//!
//! - Scopes `tweet.read users.read`: the least that reads the account's id and handle
//!   (`GET /2/users/me`). Nothing that can post, follow or read DMs.
//! - The access token is used for that one read and revoked at once (`oauth2/revoke`).
//!   PINS keeps nothing from the user's X account but its id and handle.
//! - The flow is bound to the wallet that started it (server-side, by `state`) and to the
//!   browser (a short-lived cookie holding the same `state`). The authorization code is valid
//!   for 30 s, so it is exchanged inside the callback.
//! - Confidential client: the token and revoke calls carry the Client ID and Client Secret as
//!   HTTP Basic auth.
//!
//! Endpoints, from X's OAuth 2.0 guide: authorize `https://x.com/i/oauth2/authorize`, token
//! `POST /2/oauth2/token`, revoke `POST /2/oauth2/revoke`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::digest::{SHA256, digest};
use serde_json::Value;

use crate::crypto::random_bytes;
use crate::oauth1::encode;
use crate::onboarding::{Fail, Res};
use crate::xapi::detail;

pub const AUTHORIZE_URL: &str = "https://x.com/i/oauth2/authorize";
pub const SCOPES: &str = "tweet.read users.read";
/// The longest a user may take on X's consent page.
const FLOW_TTL_MS: i64 = 10 * 60_000;
const MAX_FLOWS: usize = 10_000;

struct Flow {
    wallet: String,
    verifier: String,
    /// The site address the flow started on, which X returns to (and the token exchange
    /// names again).
    redirect_uri: String,
    created_ms: i64,
}

/// The X account a finished flow proved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proven {
    pub wallet: String,
    pub x_user_id: String,
    pub handle: String,
}

pub struct XLogin {
    http: reqwest::Client,
    api_base: String,
    authorize_url: String,
    client_id: String,
    client_secret: String,
    flows: Mutex<HashMap<String, Flow>>,
}

fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// PKCE S256: BASE64URL(SHA256(verifier)).
pub fn challenge(verifier: &str) -> String {
    b64url(digest(&SHA256, verifier.as_bytes()).as_ref())
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect::<Vec<_>>().join("&")
}

impl XLogin {
    pub fn new(api_base: &str, authorize_url: &str, client_id: &str, client_secret: &str) -> Result<Self, String> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).user_agent("bot").build().map_err(|e| e.to_string())?;
        Ok(Self {
            http,
            api_base: api_base.trim_end_matches('/').to_string(),
            authorize_url: authorize_url.to_string(),
            client_id: client_id.to_string(),
            client_secret: client_secret.to_string(),
            flows: Mutex::default(),
        })
    }

    fn basic(&self) -> String {
        format!("Basic {}", STANDARD.encode(format!("{}:{}", self.client_id, self.client_secret)))
    }

    /// Starts a flow for `wallet` that returns to `redirect_uri`, the callback on the site
    /// address in use; it must be registered, exactly, as a callback URL in the X app's
    /// settings. Returns X's authorize URL and the `state` (also kept in a cookie on the
    /// browser).
    pub fn start(&self, wallet: &str, redirect_uri: &str, now_ms: i64) -> Res<(String, String)> {
        let state = b64url(&random_bytes::<24>().map_err(Fail::internal)?);
        let verifier = b64url(&random_bytes::<32>().map_err(Fail::internal)?);
        let url = format!(
            "{}?{}",
            self.authorize_url,
            form(&[
                ("response_type", "code"),
                ("client_id", &self.client_id),
                ("redirect_uri", redirect_uri),
                ("scope", SCOPES),
                ("state", &state),
                ("code_challenge", &challenge(&verifier)),
                ("code_challenge_method", "S256"),
            ])
        );
        let mut flows = self.flows.lock().expect("flows lock");
        flows.retain(|_, f| now_ms - f.created_ms <= FLOW_TTL_MS);
        if flows.len() >= MAX_FLOWS {
            return Err(Fail { status: 429, msg: "too many X connections in progress; try again in a minute".into() });
        }
        flows.insert(state.clone(), Flow { wallet: wallet.to_lowercase(), verifier, redirect_uri: redirect_uri.to_string(), created_ms: now_ms });
        Ok((url, state))
    }

    /// Finishes the flow `state` with X's authorization `code`: exchanges it, reads the
    /// account, revokes the token. A state works once.
    pub async fn finish(&self, state: &str, code: &str, now_ms: i64) -> Res<Proven> {
        let flow =
            self.flows.lock().expect("flows lock").remove(state).ok_or_else(|| Fail::bad("this X connection is unknown or was already used; start again"))?;
        if now_ms - flow.created_ms > FLOW_TTL_MS {
            return Err(Fail::bad("this X connection took too long; start again"));
        }
        let body = form(&[("code", code), ("grant_type", "authorization_code"), ("redirect_uri", &flow.redirect_uri), ("code_verifier", &flow.verifier)]);
        let resp = self
            .http
            .post(format!("{}/2/oauth2/token", self.api_base))
            .header(reqwest::header::AUTHORIZATION, self.basic())
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| Fail::upstream(format!("X: {e}")))?;
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        if !(200..300).contains(&status) {
            return Err(Fail::upstream(format!("X refused the connection ({status}: {})", detail(&text))));
        }
        let v: Value = serde_json::from_str(&text).map_err(|_| Fail::upstream("unexpected answer from X's token endpoint"))?;
        let token = v["access_token"].as_str().ok_or_else(|| Fail::upstream("X sent no access token"))?.to_string();
        let me = self.http.get(format!("{}/2/users/me", self.api_base)).bearer_auth(&token).send().await;
        // the token is never needed again, whatever the read did
        self.revoke(&token).await;
        let me: Value = me.map_err(|e| Fail::upstream(format!("X: {e}")))?.json().await.map_err(|_| Fail::upstream("unexpected answer from X's users/me"))?;
        match (me["data"]["id"].as_str(), me["data"]["username"].as_str()) {
            (Some(id), Some(handle)) => Ok(Proven { wallet: flow.wallet, x_user_id: id.to_string(), handle: handle.to_string() }),
            _ => Err(Fail::upstream(format!("X did not say which account this is ({})", detail(&me.to_string())))),
        }
    }

    async fn revoke(&self, token: &str) {
        let r = self
            .http
            .post(format!("{}/2/oauth2/revoke", self.api_base))
            .header(reqwest::header::AUTHORIZATION, self.basic())
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(form(&[("token", token), ("token_type_hint", "access_token")]))
            .send()
            .await;
        if let Err(e) = r {
            tracing::warn!("could not revoke an X connection token ({e}); it expires on its own within 2 hours");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_follows_rfc_7636() {
        // RFC 7636, appendix B
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn the_authorize_url_asks_for_the_least() {
        let x = XLogin::new("https://api.x.com", AUTHORIZE_URL, "cid", "secret").unwrap();
        let (url, state) = x.start("0xABC", "https://pinsider.bot/api/x/callback", 0).unwrap();
        assert!(url.starts_with("https://x.com/i/oauth2/authorize?response_type=code&client_id=cid&"), "{url}");
        assert!(url.contains("redirect_uri=https%3A%2F%2Fpinsider.bot%2Fapi%2Fx%2Fcallback"));
        assert!(url.contains("scope=tweet.read%20users.read&"), "read-only scopes, no offline access: {url}");
        assert!(url.contains("code_challenge_method=S256") && url.contains(&format!("state={state}")));
        assert_eq!(x.flows.lock().unwrap()[&state].wallet, "0xabc");
        let (url, other) = x.start("0xABC", "https://bot.pinsider.org/api/x/callback", 0).unwrap();
        assert!(url.contains("redirect_uri=https%3A%2F%2Fbot.pinsider.org%2Fapi%2Fx%2Fcallback"), "each flow returns where it started: {url}");
        assert_eq!(x.flows.lock().unwrap()[&other].redirect_uri, "https://bot.pinsider.org/api/x/callback");
    }
}
