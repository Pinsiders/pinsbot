//! Smart resolution: turning a parsed command into a trade the venue can take.
//!
//! - **No caps of PINS's own.** Any size and any leverage up to the market's own maximum.
//! - **Leverage is arithmetic, not a guess** ([`sizing`]). Written, it is taken as written.
//!   Left out, it is 1x when the size fits the available balance; above that it is the largest
//!   whole multiple of the balance (`$1,900` on `$200` is 9x), capped by the market's maximum,
//!   and the size shrinks to what that leverage can open with room for fees.
//! - **The small structured model only fills a missing action or market.** It runs locally
//!   (`BOT_MODEL_URL`, see `model/`), is asked to choose from fixed labels including "none",
//!   and its answer is used only above `BOT_MODEL_MIN_CONFIDENCE`. It never supplies a size or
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
    /// The exchange the post named; None means the default (PopDEX).
    pub exchange: Option<Exchange>,
    pub market: Market,
    pub action: Action,
    pub usd: Option<f64>,
    /// A share of the available balance in percent; an open with neither `usd` nor `pct`
    /// uses the whole balance.
    pub pct: Option<f64>,
    pub leverage: Option<u32>,
    /// A limit order's price; None is a market order.
    pub limit: Option<f64>,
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
}

const ACTIONS: [&str; 4] = ["long", "short", "close", "none"];
const MARKETS: [&str; 6] = ["btc", "eth", "sol", "us500", "tech100", "none"];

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
                    _ => "name the market (a code such as b, or a symbol such as btc)".into(),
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
                    ("market", Some(m)) => market = Some(Market::new(m)),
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
        // the size is never the model's: an open with none written uses the whole balance
        Ok(Intent { exchange: p.exchange, market, action, usd: p.usd, pct: p.pct, leverage: p.leverage, limit: p.limit, from_model })
    }
}

/// The share of a position's value kept free for fees when the size is fitted to the balance:
/// PopDEX's taker fee (at most 0.1%) on top of the Builder fee.
pub const TAKER_FEE_ROOM: f64 = 0.001;

/// How an open is placed: the leverage, the size that opens, and why.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sizing {
    pub leverage: u32,
    pub usd: f64,
    /// The leverage came from the size over the balance, not from the post.
    pub implied: bool,
    /// The size was cut to fit the balance at that leverage.
    pub shrunk: bool,
    /// The size came from a share of the balance (100 for the whole balance).
    pub share: Option<f64>,
}

/// How much to open: an amount in USD, or a share of the available balance in percent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Size {
    Usd(f64),
    Share(f64),
}

impl Size {
    /// The size an intent asks for: its amount, its percent, or the whole balance.
    pub fn of(usd: Option<f64>, pct: Option<f64>) -> Self {
        match (usd, pct) {
            (Some(u), _) => Self::Usd(u),
            (None, Some(p)) => Self::Share(p),
            (None, None) => Self::Share(100.0),
        }
    }

    /// Whether the balance must be read to size it.
    pub fn needs_balance(self, written_leverage: Option<u32>) -> bool {
        matches!(self, Self::Share(_)) || written_leverage.is_none()
    }
}

/// The largest position `available` can open at `lev`, with `fee` of its value kept for fees,
/// in whole cents.
fn fits(available: f64, lev: u32, fee: f64) -> f64 {
    let lev = f64::from(lev);
    (available * lev / (1.0 + lev * fee) * 100.0).floor() / 100.0
}

/// Leverage and size for an open (see the module docs). `fee` is the share of the
/// position's value its fees take (Builder fee plus [`TAKER_FEE_ROOM`]).
///
/// A share of the balance (`lb`, `l10b`, `l10b50p`) uses that share as margin at the written
/// leverage, or 1x: the position is margin times leverage, with room kept for fees.
pub fn sizing(size: Size, written: Option<u32>, available: f64, venue_max: u32, fee: f64) -> Result<Sizing, String> {
    let max = venue_max.max(1);
    if let Some(l) = written
        && (l == 0 || l > max)
    {
        return Err(format!("{l}x is above this market's {max}x maximum"));
    }
    let usd = match size {
        Size::Usd(usd) => usd,
        Size::Share(pct) => {
            if available <= 0.0 {
                return Err("there is no available balance".into());
            }
            let lev = written.unwrap_or(1);
            let usd = fits(available * pct / 100.0, lev, fee);
            return Ok(Sizing { leverage: lev, usd, implied: false, shrunk: false, share: Some(pct) });
        }
    };
    if let Some(l) = written {
        return Ok(Sizing { leverage: l, usd, implied: false, shrunk: false, share: None });
    }
    if available <= 0.0 {
        return Err("there is no available balance".into());
    }
    let lev = if usd <= available { 1 } else { ((usd / available + 1e-9).floor() as u32).clamp(1, max) };
    let room = fits(available, lev, fee);
    Ok(Sizing { leverage: lev, usd: usd.min(room), implied: lev > 1, shrunk: room < usd, share: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::markets::tests::Listed;

    const CAT: Listed = Listed(&["BTC", "ETH"]);

    fn parse(t: &str) -> crate::command::Parsed {
        crate::command::parse(t, &CAT)
    }

    fn resolver() -> Resolver {
        Resolver { model: None }
    }

    #[test]
    fn leverage_is_one_x_when_the_size_fits_and_whole_multiples_above() {
        let fee = 0.002;
        let s = sizing(Size::Usd(100.0), None, 500.0, 100, fee).unwrap();
        assert_eq!((s.leverage, s.usd, s.implied, s.shrunk), (1, 100.0, false, false), "fits: 1x");
        let s = sizing(Size::Usd(1_900.0), None, 200.0, 100, fee).unwrap();
        assert_eq!((s.leverage, s.implied, s.shrunk), (9, true, true), "the owner's example: $1,900 on $200 is 9x");
        assert!(s.usd > 1_760.0 && s.usd < 1_800.0, "shrunk to what 9x of $200 opens with room for fees: {}", s.usd);
        let s = sizing(Size::Usd(2_000.0), None, 200.0, 100, 0.0).unwrap();
        assert_eq!((s.leverage, s.usd, s.shrunk), (10, 2_000.0, false), "an exact multiple with no fees opens whole");
        let s = sizing(Size::Usd(10_000.0), None, 200.0, 20, fee).unwrap();
        assert_eq!(s.leverage, 20, "capped by the market's maximum");
        assert!(s.usd < 4_000.0 && s.shrunk);
        let s = sizing(Size::Usd(200.0), None, 200.0, 100, fee).unwrap();
        assert_eq!((s.leverage, s.shrunk), (1, true), "the whole balance at 1x leaves room for fees");
        assert_eq!(sizing(Size::Usd(300.0), None, 200.0, 100, fee).unwrap().leverage, 1, "1.5 times the balance is still 1x, shrunk");
        let s = sizing(Size::Usd(1_000_000.0), Some(10), 1.0, 100, fee).unwrap();
        assert_eq!((s.leverage, s.usd), (10, 1_000_000.0), "written leverage and any size are taken as written");
        assert!(sizing(Size::Usd(10.0), Some(150), 100.0, 100, fee).unwrap_err().contains("100x maximum"));
        assert!(sizing(Size::Usd(10.0), None, 0.0, 100, fee).unwrap_err().contains("no available balance"));
    }

    #[test]
    fn the_whole_balance_or_a_share_of_it() {
        let fee = 0.002;
        let s = sizing(Size::of(None, None), None, 200.0, 100, fee).unwrap();
        assert_eq!((s.leverage, s.share), (1, Some(100.0)), "lb: everything at 1x");
        assert!(s.usd > 199.0 && s.usd < 200.0, "room left for fees: {}", s.usd);
        let s = sizing(Size::of(None, None), Some(10), 200.0, 100, fee).unwrap();
        assert_eq!(s.leverage, 10, "l10b: everything at 10x");
        assert!(s.usd > 1_960.0 && s.usd < 2_000.0, "{}", s.usd);
        let s = sizing(Size::of(None, Some(50.0)), Some(10), 200.0, 100, fee).unwrap();
        assert!(s.usd > 980.0 && s.usd < 1_000.0 && s.share == Some(50.0), "l10b50p: half at 10x: {}", s.usd);
        assert!(sizing(Size::of(None, None), Some(150), 200.0, 100, fee).unwrap_err().contains("100x maximum"));
        assert!(sizing(Size::of(None, None), None, 0.0, 100, fee).unwrap_err().contains("no available balance"));
        assert_eq!(Size::of(Some(50.0), None), Size::Usd(50.0));
        assert!(Size::of(None, None).needs_balance(Some(10)) && !Size::Usd(5.0).needs_balance(Some(10)) && Size::Usd(5.0).needs_balance(None));
    }

    #[tokio::test]
    async fn without_the_model_an_incomplete_post_is_refused() {
        let r = resolver();
        assert_eq!(r.intent(parse("btc 10$"), "btc 10$").await.unwrap_err(), "say long, short or close");
        assert!(r.intent(parse("long 10$"), "").await.unwrap_err().contains("name the market"));
        assert_eq!(r.intent(parse("long btc"), "").await.unwrap().usd, None, "no size: the whole balance");
        assert!(r.intent(parse("long btc 500000"), "").await.is_ok(), "no size cap");
        assert!(r.intent(parse("long btc eth 5"), "").await.unwrap_err().contains("two markets"));
        let i = r.intent(parse("close eth"), "").await.unwrap();
        assert_eq!((i.action, i.market, i.exchange, i.usd), (Action::Close, Market::new("ETH"), None, None));
        let i = r.intent(parse("long btc 10$ 3x"), "").await.unwrap();
        assert_eq!((i.exchange, i.leverage, i.usd), (None, Some(3), Some(10.0)));
        assert_eq!(r.intent(parse("long btc 10$ pd"), "").await.unwrap().exchange, Some(Exchange::PopDex));
        let i = r.intent(parse("l10b50"), "").await.unwrap();
        assert_eq!((i.action, i.market, i.leverage, i.usd), (Action::Long, Market::new("BTC"), Some(10), Some(50.0)), "turbo");
    }
}
