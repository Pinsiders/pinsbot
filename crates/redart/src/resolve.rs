//! Smart resolution: turning a parsed command into a trade the venue can take.
//!
//! - **Leverage is arithmetic, not a guess.** Left out, it is 1x when the size fits the
//!   available balance. Otherwise it is the implied leverage `ceil(size / available)`, taken
//!   only if it is within the venue's maximum and the operator's cap; above that the trade is
//!   refused with the number that would be needed.
//! - **The small structured model only fills a missing action or market.** It runs locally
//!   (`REDART_MODEL_URL`, see `model/`), is asked to choose from fixed labels including "none",
//!   and its answer is used only above `REDART_MODEL_MIN_CONFIDENCE`. It never supplies a size or
//!   leverage, and never settles a conflict the parser found. Without it, an incomplete post
//!   is refused with a clear reply.

use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use crate::command::{Action, Exchange, Parsed};
use crate::markets::Market;

/// A command with every field the venue needs, except leverage for an open.
#[derive(Debug, Clone, PartialEq)]
pub struct Intent {
    pub exchange: Option<Exchange>,
    pub market: Market,
    pub action: Action,
    pub usd: Option<f64>,
    pub leverage: Option<u32>,
    /// Which fields the model supplied (for the log).
    pub from_model: Vec<&'static str>,
}

/// The model's choice for one field.
#[derive(Debug, Clone, Deserialize)]
pub struct Choice {
    pub label: String,
    pub confidence: Option<f64>,
}

/// A local decision model behind a small HTTP sidecar:
/// `POST {url}/decide {"text": ..., "fields": {"action": [...], "market": [...]}}` returns
/// `{"action": {"label": "long", "confidence": 0.93}, ...}`.
#[derive(Clone)]
pub struct ModelClient {
    http: reqwest::Client,
    url: String,
    min_confidence: f64,
}

impl ModelClient {
    pub fn new(url: &str, min_confidence: f64) -> Result<Self, String> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(3)).build().map_err(|e| e.to_string())?;
        Ok(Self { http, url: url.trim_end_matches('/').to_string(), min_confidence })
    }

    async fn decide(&self, text: &str, fields: &[(&'static str, Vec<&'static str>)]) -> Result<Vec<(&'static str, Option<String>)>, String> {
        let schema: serde_json::Map<String, serde_json::Value> = fields.iter().map(|(k, labels)| (k.to_string(), json!(labels))).collect();
        let resp = self.http.post(format!("{}/decide", self.url)).json(&json!({"text": text, "fields": schema})).send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("model returned {}", resp.status()));
        }
        let mut out: std::collections::HashMap<String, Choice> = resp.json().await.map_err(|e| e.to_string())?;
        Ok(fields
            .iter()
            .map(|(k, labels)| {
                let accepted = out
                    .remove(*k)
                    .filter(|c| c.label != "none" && labels.contains(&c.label.as_str()) && c.confidence.is_some_and(|p| p >= self.min_confidence))
                    .map(|c| c.label);
                (*k, accepted)
            })
            .collect())
    }
}

pub struct Resolver {
    pub model: Option<ModelClient>,
    pub max_trade_usd: f64,
    pub max_leverage: u32,
}

const ACTIONS: [&str; 4] = ["long", "short", "close", "none"];
const MARKETS: [&str; 5] = ["btc", "eth", "us500", "us100", "none"];

impl Resolver {
    /// Settles everything but an open's leverage. `Err` is the reason, for the reply.
    pub async fn intent(&self, p: Parsed, text: &str) -> Result<Intent, String> {
        if let Some(problem) = p.problems.first() {
            return Err(format!("I found {problem}"));
        }
        let mut action = p.action;
        let mut market = p.market;
        let mut from_model = Vec::new();
        if action.is_none() || market.is_none() {
            let Some(model) = &self.model else {
                return Err(match (action, market) {
                    (None, _) => "say long, short or close".into(),
                    _ => "name the market (btc, eth, us500 or us100)".into(),
                });
            };
            let mut fields = Vec::new();
            if action.is_none() {
                fields.push(("action", ACTIONS.to_vec()));
            }
            if market.is_none() {
                fields.push(("market", MARKETS.to_vec()));
            }
            for (field, label) in model.decide(text, &fields).await.map_err(|e| format!("could not resolve the command ({e})"))? {
                match (field, label.as_deref()) {
                    ("action", Some("long")) => action = Some(Action::Long),
                    ("action", Some("short")) => action = Some(Action::Short),
                    ("action", Some("close")) => action = Some(Action::Close),
                    ("market", Some(m)) => market = Market::from_word(m),
                    _ => {}
                }
                if label.is_some() {
                    from_model.push(field);
                }
            }
        }
        let (Some(action), Some(market)) = (action, market) else {
            return Err("I could not tell the action and market apart; try: long btc 10$".into());
        };
        if action != Action::Close {
            // the size is never the model's: it must be written in the post
            let usd = p.usd.ok_or("say the size in USD, for example 10$")?;
            if usd > self.max_trade_usd {
                return Err(format!("${usd:.2} is above the ${:.0} limit per trade", self.max_trade_usd));
            }
        }
        Ok(Intent { exchange: p.exchange, market, action, usd: p.usd, leverage: p.leverage, from_model })
    }
}

/// Leverage for an open: as written, or 1x, or implied by size over available balance.
/// Returns (leverage, implied).
pub fn leverage(usd: f64, written: Option<u32>, available: f64, venue_max: u32, cap: u32) -> Result<(u32, bool), String> {
    let max = venue_max.min(cap).max(1);
    if let Some(l) = written {
        if l == 0 || l > max {
            return Err(format!("{l}x is above the {max}x limit"));
        }
        return Ok((l, false));
    }
    if usd <= available {
        return Ok((1, false));
    }
    if available <= 0.0 {
        return Err("there is no available balance".into());
    }
    let need = (usd / available - 1e-9).ceil().max(1.0) as u32;
    if need > max {
        return Err(format!("${usd:.2} on ${available:.2} available needs {need}x, above the {max}x limit"));
    }
    Ok((need, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::parse;

    fn resolver() -> Resolver {
        Resolver { model: None, max_trade_usd: 100.0, max_leverage: 20 }
    }

    #[test]
    fn implied_leverage_is_arithmetic() {
        assert_eq!(leverage(10.0, None, 50.0, 100, 20), Ok((1, false)), "fits: 1x");
        assert_eq!(leverage(10.0, None, 5.0, 100, 20), Ok((2, true)));
        assert_eq!(leverage(10.0, None, 3.0, 100, 20), Ok((4, true)), "3.33 rounds up");
        assert_eq!(leverage(100.0, None, 4.0, 100, 20), Err("$100.00 on $4.00 available needs 25x, above the 20x limit".into()));
        assert_eq!(leverage(100.0, None, 4.0, 20, 50).unwrap_err(), "$100.00 on $4.00 available needs 25x, above the 20x limit", "venue max wins");
        assert_eq!(leverage(10.0, Some(10), 1.0, 100, 20), Ok((10, false)), "written leverage is taken as written");
        assert!(leverage(10.0, Some(50), 100.0, 100, 20).is_err());
        assert!(leverage(10.0, None, 0.0, 100, 20).is_err());
    }

    #[tokio::test]
    async fn without_the_model_an_incomplete_post_is_refused() {
        let r = resolver();
        assert_eq!(r.intent(parse("btc 10$"), "btc 10$").await.unwrap_err(), "say long, short or close");
        assert!(r.intent(parse("long 10$"), "").await.unwrap_err().contains("name the market"));
        assert!(r.intent(parse("long btc"), "").await.unwrap_err().contains("size in USD"));
        assert!(r.intent(parse("long btc 500"), "").await.unwrap_err().contains("above the $100 limit"));
        assert!(r.intent(parse("long btc eth 5"), "").await.unwrap_err().contains("two markets"));
        let i = r.intent(parse("long btc 10$ 3x"), "").await.unwrap();
        assert_eq!((i.exchange, i.leverage, i.usd), (None, Some(3), Some(10.0)), "no exchange named: the venue picks the default");
        assert_eq!(r.intent(parse("long btc 10$ p"), "").await.unwrap().exchange, Some(Exchange::PopDex));
    }
}
