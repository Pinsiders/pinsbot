//! A mention in, at most one reply out. The executor turns a parsed command into engine and
//! store actions for the wallet the author linked, inside the caps that wallet set on the
//! site, and writes the reply (text, plus an image card for Report and Stats).
//!
//! What it never does: act for an account that is not linked, act on a muted account's
//! posts, reply more than once to a post, or start a session above the user's caps.

use std::sync::Arc;

use alloy_primitives::Address;
use pinmaker_engine::types::{MIN_TARGET_USD, Origin, SessionKind};
use pinmaker_engine::{EngineConfig, EngineHandle, SessionConfig, SessionMode, estimate};
use pinmaker_popdex::rpc::RpcClient;
use pinmaker_store::{SessionRecord, Store, XMention};
use serde_json::{Value, json};

use crate::cards::{self, ReportCard, StatsCard};
use crate::grammar::{Command, Market, ParseError, Range, Side, parse};
use crate::replies::{self, Started, TradeSent};

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;

/// A post that mentions the bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub tweet_id: String,
    pub author_id: String,
    pub author_handle: Option<String>,
    pub text: String,
    pub created_ms: i64,
    /// A repost of someone else's post: never this author's command.
    pub repost: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardOut {
    /// Stable id for the card (the post it answers), for the cabinet and `/api/x/cards`.
    pub id: String,
    pub png: Vec<u8>,
    pub alt: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub text: String,
    pub card: Option<CardOut>,
}

impl Reply {
    fn text(t: String) -> Self {
        Self { text: t, card: None }
    }
}

/// What happened to a mention, for the record.
#[derive(Debug, Clone, PartialEq)]
pub struct Handled {
    pub command: Option<String>,
    /// "done", "refused", "error", "ignored", "not_linked", "muted", "rate_limited"
    pub outcome: &'static str,
    pub wallet: Option<String>,
    pub reply: Option<Reply>,
}

impl Handled {
    fn ignored() -> Self {
        Self { command: None, outcome: "ignored", wallet: None, reply: None }
    }
}

#[derive(Debug, Clone)]
pub struct ExecutorConfig {
    pub bot_handle: String,
    /// Commands one account may send per hour; beyond it the bot stays silent.
    pub per_user_per_hour: usize,
    /// Share of fees that comes back through the referral, as PopDEX shows it now.
    pub cashback_rate: f64,
    pub usd_per_ticket: f64,
    /// Read every post and reply, but run only the commands that change nothing; the rest
    /// get a "would run" line (logged, never posted).
    pub dry_run: bool,
    /// Posts older than this are recorded and left alone (a restart or a pause never acts on
    /// old commands). 0: no limit (the simulator and tests).
    pub max_age_ms: i64,
}

pub struct Executor {
    pub engine: EngineHandle,
    pub store: Arc<dyn Store>,
    pub engine_config: Arc<EngineConfig>,
    /// PopDEX reads for MegaPop (tickets, epoch, pool). Optional in tests.
    pub rpc: Option<RpcClient>,
    pub cfg: ExecutorConfig,
}

fn market_of(symbol: &str) -> &str {
    match symbol {
        "TECH100USDT" => "US100",
        s => s.strip_suffix("USDT").unwrap_or(s),
    }
}

/// The Report card and its line, from a finished session's stats (stored, or the final
/// snapshot: both carry `totals` and `config`).
fn report_reply(handle: &str, mode: SessionMode, started_ms: i64, stopped_ms: i64, reason: &str, st: &Value, card_id: &str) -> Result<Reply, String> {
    let t = &st["totals"];
    let f = |k: &str| t[k].as_f64().unwrap_or(0.0);
    let market = if st["config"]["kind"].as_str() == Some("trades") {
        "Trades".to_string()
    } else {
        st["config"]["markets"][0].as_str().map_or("Session".to_string(), |s| market_of(s).to_string())
    };
    let card = ReportCard {
        handle: handle.to_string(),
        market,
        paper: mode == SessionMode::Paper,
        volume_usd: f("volume_usd"),
        fills: t["fills"].as_u64().unwrap_or(0),
        maker_share: f("maker_share"),
        fees_usd: f("fees_usd"),
        cashback_usd: f("cashback_usd"),
        total_cost_usd: -f("pnl_with_cashback_usd"),
        cost_per_million_usd: t["cost_per_million_usd"].as_f64(),
        tickets: f("tickets_est"),
        duration_ms: stopped_ms - started_ms,
        ended: ended_words(reason),
        finished_ms: stopped_ms,
    };
    let alt = replies::report_line(&card.market, card.volume_usd, card.total_cost_usd, card.cost_per_million_usd, &card.ended);
    let png = cards::render_png(&cards::report_svg(&card)).map_err(|e| e.to_string())?;
    Ok(Reply { text: alt.clone(), card: Some(CardOut { id: card_id.to_string(), png, alt }) })
}

fn ended_words(reason: &str) -> String {
    let r = reason.to_lowercase();
    if r.contains("target reached") {
        "target reached".into()
    } else if r.contains("loss limit") {
        "daily loss limit reached".into()
    } else if r.contains("user stop") || r.contains("from x") || r.contains("unlinked") {
        "you stopped it".into()
    } else if r.contains("positions closed") {
        "you closed your trades".into()
    } else if r.contains("restart") {
        "server restarted".into()
    } else if r.starts_with("risk") {
        "stopped for safety".into()
    } else {
        reason.chars().take(40).collect()
    }
}

impl Executor {
    async fn audit(&self, now: i64, wallet: Option<&str>, kind: &str, detail: Value) {
        if let Err(e) = self.store.audit(now, wallet, kind, &detail).await {
            tracing::error!("audit write failed: {e}");
        }
    }

    /// Commands this author sent in the last hour (claimed mentions), for the rate limit.
    async fn recent_commands(&self, author_id: &str, now: i64) -> usize {
        self.store.x_mentions_for(author_id, 200).await.map(|v| v.iter().filter(|m| now - m.received_ms < HOUR_MS && m.command.is_some()).count()).unwrap_or(0)
    }

    async fn told_to_link_recently(&self, author_id: &str, now: i64) -> bool {
        self.store.x_mentions_for(author_id, 50).await.map(|v| v.iter().any(|m| m.outcome == "not_linked" && now - m.received_ms < DAY_MS)).unwrap_or(false)
    }

    pub async fn handle(&self, m: &Mention, now: i64) -> Handled {
        if m.repost {
            return Handled::ignored();
        }
        if self.cfg.max_age_ms > 0 && m.created_ms > 0 && now - m.created_ms > self.cfg.max_age_ms {
            return Handled { command: None, outcome: "stale", wallet: None, reply: None };
        }
        let cmd = match parse(&m.text, &self.cfg.bot_handle) {
            Ok(c) => c,
            Err(ParseError::NotForUs | ParseError::Retweet) => return Handled::ignored(),
            Err(e) => {
                let link = self.store.x_link_by_user(&m.author_id).await.ok().flatten();
                if let Some(l) = &link
                    && self.store.x_settings(&l.wallet).await.map(|s| s.muted).unwrap_or(false)
                {
                    return Handled { command: None, outcome: "muted", wallet: Some(l.wallet.clone()), reply: None };
                }
                if self.recent_commands(&m.author_id, now).await >= self.cfg.per_user_per_hour {
                    return Handled { command: None, outcome: "rate_limited", wallet: None, reply: None };
                }
                return Handled {
                    command: Some(format!("unreadable: {e}")),
                    outcome: "refused",
                    wallet: link.map(|l| l.wallet),
                    reply: Some(Reply::text(replies::parse_failed(&e))),
                };
            }
        };
        let canon = cmd.to_string();
        if self.recent_commands(&m.author_id, now).await >= self.cfg.per_user_per_hour {
            return Handled { command: Some(canon), outcome: "rate_limited", wallet: None, reply: None };
        }

        // dry run: what changes something is described, not done (after the link checks
        // below, so an unlinked author gets the same reply as live)
        let dry =
            |wallet: Option<String>| Handled { command: Some(canon.clone()), outcome: "dry_run", wallet, reply: Some(Reply::text(replies::dry_run(&canon))) };
        if self.cfg.dry_run && matches!(cmd, Command::Link { .. }) {
            return dry(None);
        }

        if let Command::Link { code } = &cmd {
            let handle = m.author_handle.clone().unwrap_or_else(|| m.author_id.clone());
            return match self.store.x_redeem_code(code, &m.author_id, &handle, now).await {
                Ok(Some(link)) => {
                    self.audit(now, Some(&link.wallet), "x.linked", json!({"x_user_id": link.x_user_id, "handle": link.handle, "tweet": m.tweet_id})).await;
                    Handled { command: Some(canon), outcome: "done", wallet: Some(link.wallet), reply: Some(Reply::text(replies::linked())) }
                }
                Ok(None) => Handled { command: Some(canon), outcome: "refused", wallet: None, reply: Some(Reply::text(replies::link_failed())) },
                Err(e) => Handled { command: Some(canon), outcome: "error", wallet: None, reply: Some(Reply::text(replies::failed(&e.to_string()))) },
            };
        }

        let Some(link) = self.store.x_link_by_user(&m.author_id).await.ok().flatten() else {
            if self.told_to_link_recently(&m.author_id, now).await {
                return Handled { command: Some(canon), outcome: "not_linked", wallet: None, reply: None };
            }
            return Handled { command: Some(canon), outcome: "not_linked", wallet: None, reply: Some(Reply::text(replies::not_linked())) };
        };
        let wallet = link.wallet.clone();
        let mut settings = self.store.x_settings(&wallet).await.unwrap_or_default();
        if settings.muted && cmd != Command::Unmute {
            return Handled { command: Some(canon), outcome: "muted", wallet: Some(wallet), reply: None };
        }
        if self.cfg.dry_run && cmd.changes_state() {
            return dry(Some(wallet));
        }
        let done = |reply: Reply| Handled { command: Some(canon.clone()), outcome: "done", wallet: Some(wallet.clone()), reply: Some(reply) };
        let refused =
            |reply: String| Handled { command: Some(canon.clone()), outcome: "refused", wallet: Some(wallet.clone()), reply: Some(Reply::text(reply)) };

        let handled = match &cmd {
            Command::Link { .. } => unreachable!("handled above"),
            Command::Help => done(Reply::text(replies::help())),
            Command::Mute => {
                settings.muted = true;
                let _ = self.store.x_put_settings(&wallet, &settings, now).await;
                done(Reply::text(replies::muted()))
            }
            Command::Unmute => {
                settings.muted = false;
                let _ = self.store.x_put_settings(&wallet, &settings, now).await;
                done(Reply::text(replies::unmuted()))
            }
            Command::Unlink => {
                let _ = self.engine.stop(&wallet, "unlinked from X", true).await;
                let _ = self.store.x_unlink(&wallet).await;
                self.audit(now, Some(&wallet), "x.unlinked", json!({"x_user_id": link.x_user_id, "tweet": m.tweet_id})).await;
                done(Reply::text(replies::unlinked()))
            }
            Command::Volume { market, target_usd, order_usd, .. } => self.start_volume(&wallet, &settings, *market, *target_usd, *order_usd, now, &canon).await,
            Command::Stop => match self.engine.stop(&wallet, "stopped from X", true).await {
                Ok(_) => done(Reply::text(replies::stopping())),
                Err(pinmaker_engine::Error::NotFound(_)) => refused(replies::no_session()),
                Err(e) => Handled {
                    command: Some(canon.clone()),
                    outcome: "error",
                    wallet: Some(wallet.clone()),
                    reply: Some(Reply::text(replies::failed(&e.to_string()))),
                },
            },
            Command::Status => match self.engine.snapshot(&wallet).await.ok().flatten().filter(|s| !s.state.is_final()) {
                Some(s) if s.config.kind == SessionKind::Trades => {
                    let open: Vec<(&str, f64, f64)> = s
                        .markets
                        .iter()
                        .filter(|v| v.position.abs() > 1e-12)
                        .map(|v| (Market::from_symbol(&v.market).map_or(market_of(&v.market), |x| x.name()), v.position, v.position_usd))
                        .collect();
                    done(Reply::text(replies::trades_status(&open, s.totals.pnl_usd, s.totals.fees_usd, s.mode == SessionMode::Paper)))
                }
                Some(s) => {
                    let running = cards::duration(s.updated_ms - s.started_ms);
                    let cost = s.totals.markout_cost_per_million_usd.filter(|_| s.totals.fills >= 10);
                    let market = s.config.markets.first().map_or("Session", |m| market_of(m)).to_string();
                    done(Reply::text(replies::status(&market, s.totals.volume_usd, s.config.target_volume_usd, s.totals.fees_usd, cost, &running)))
                }
                None => refused(replies::no_session()),
            },
            Command::Stats { market, range, .. } => match self.stats_card(&wallet, &settings, &link.handle, *market, *range, m, now).await {
                Ok(reply) => done(reply),
                Err(e) => {
                    Handled { command: Some(canon.clone()), outcome: "error", wallet: Some(wallet.clone()), reply: Some(Reply::text(replies::failed(&e))) }
                }
            },
            Command::Report => match self.report_card(&wallet, &link.handle, m).await {
                Ok(Some(reply)) => done(reply),
                Ok(None) => refused(replies::no_report()),
                Err(e) => {
                    Handled { command: Some(canon.clone()), outcome: "error", wallet: Some(wallet.clone()), reply: Some(Reply::text(replies::failed(&e))) }
                }
            },
            Command::Tickets => {
                let paper = settings.mode == SessionMode::Paper;
                let (epoch, pool, draw) = self.megapop().await;
                let tickets = match (paper, &self.rpc, epoch) {
                    (false, Some(rpc), Some((e, _))) => match wallet.parse::<Address>() {
                        Ok(a) => rpc.megapop_tickets(e, a).await.ok().map(|t| t as f64),
                        Err(_) => None,
                    },
                    _ => {
                        let since = epoch.map_or(now - 7 * DAY_MS, |(_, start)| start);
                        let t = self.store.fill_totals(&wallet, since, Some(settings.mode), None).await.unwrap_or_default();
                        (t.volume_usd > 0.0).then(|| t.volume_usd / self.cfg.usd_per_ticket)
                    }
                };
                done(Reply::text(replies::tickets(tickets, paper, pool, draw.as_deref(), self.cfg.usd_per_ticket)))
            }
            Command::Trade { market, side, usd, leverage, .. } => self.trade(&wallet, &settings, *market, *side, *usd, *leverage, now, &canon).await,
            // closing is always allowed, even with trades turned off since
            Command::Close { market, .. } => match self.engine.close(&wallet, market.map(Market::symbol)).await {
                Ok(ack) => {
                    let list: Vec<(&str, f64)> = ack.closing.iter().map(|(m, q)| (Market::from_symbol(m).map_or(market_of(m), |x| x.name()), *q)).collect();
                    done(Reply::text(replies::closing(&list, ack.all)))
                }
                Err(pinmaker_engine::Error::NotFound(_)) => refused(replies::no_trades()),
                Err(pinmaker_engine::Error::Conflict(_)) => refused(replies::volume_not_trades()),
                Err(pinmaker_engine::Error::Invalid(msg)) if msg.contains("no position") => refused(replies::no_position(market.map_or("", Market::name))),
                Err(pinmaker_engine::Error::Invalid(msg)) => refused(replies::trade_refused(&msg)),
                Err(e) => Handled {
                    command: Some(canon.clone()),
                    outcome: "error",
                    wallet: Some(wallet.clone()),
                    reply: Some(Reply::text(replies::failed(&e.to_string()))),
                },
            },
        };
        if handled.outcome == "done" {
            self.audit(now, Some(&wallet), "x.command", json!({"command": canon, "tweet": m.tweet_id})).await;
        }
        handled
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_volume(
        &self,
        wallet: &str,
        s: &pinmaker_store::XSettings,
        market: Market,
        target_usd: u64,
        order_usd: Option<u64>,
        now: i64,
        canon: &str,
    ) -> Handled {
        let refused =
            |text: String| Handled { command: Some(canon.to_string()), outcome: "refused", wallet: Some(wallet.to_string()), reply: Some(Reply::text(text)) };
        let target = target_usd as f64;
        if target < MIN_TARGET_USD {
            return refused(replies::below_min(MIN_TARGET_USD));
        }
        if target > s.max_target_usd {
            return refused(replies::over_cap("per command", s.max_target_usd));
        }
        let today = now - now.rem_euclid(DAY_MS);
        let done_today = self.store.fill_totals(wallet, today, Some(s.mode), None).await.map(|t| t.volume_usd).unwrap_or(0.0);
        if done_today + target > s.daily_cap_usd {
            return refused(replies::over_cap("per day", s.daily_cap_usd));
        }
        let cfg = SessionConfig {
            markets: vec![market.symbol().to_string()],
            margin_usd: s.margin_usd,
            leverage: s.leverage,
            order_usd: order_usd.map_or(s.order_usd, |o| o as f64),
            daily_loss_limit_pct: s.loss_limit_pct,
            mode: s.mode,
            target_volume_usd: Some(target),
            origin: Origin::X,
            kind: SessionKind::Volume,
        };
        match self.engine.start(wallet, cfg.clone()).await {
            Ok(id) => {
                let est = estimate::estimate(&self.engine_config, &cfg, 0, now);
                let per_hour = est.volume_per_day_usd / 24.0;
                let est_hours = (per_hour > 0.0).then(|| target / per_hour);
                let est_cost = Some((est.cost_per_million_usd[0] * target / 1e6, est.cost_per_million_usd[1] * target / 1e6));
                let text = replies::started(&Started {
                    market,
                    target_usd,
                    paper: s.mode == SessionMode::Paper,
                    est_hours,
                    est_cost,
                    loss_limit_usd: cfg.max_loss_usd(),
                });
                tracing::info!("x: session {id} started for {wallet} ({canon})");
                Handled { command: Some(canon.to_string()), outcome: "done", wallet: Some(wallet.to_string()), reply: Some(Reply::text(text)) }
            }
            Err(pinmaker_engine::Error::Conflict(_)) => {
                let trades = self.engine.snapshot(wallet).await.ok().flatten().is_some_and(|s| s.config.kind == SessionKind::Trades && !s.state.is_final());
                refused(if trades { replies::trades_running() } else { replies::already_running() })
            }
            Err(pinmaker_engine::Error::Locked(_)) => refused(replies::live_locked()),
            Err(pinmaker_engine::Error::Invalid(msg)) => refused(replies::failed(&msg)),
            Err(e) => Handled {
                command: Some(canon.to_string()),
                outcome: "error",
                wallet: Some(wallet.to_string()),
                reply: Some(Reply::text(replies::failed(&e.to_string()))),
            },
        }
    }

    /// A market order inside the caps set on the site. The first trade opens the wallet's
    /// trades session (all four markets, quoting nothing, every risk check on).
    #[allow(clippy::too_many_arguments)]
    async fn trade(
        &self,
        wallet: &str,
        s: &pinmaker_store::XSettings,
        market: Market,
        side: Side,
        usd: u64,
        leverage: Option<u8>,
        now: i64,
        canon: &str,
    ) -> Handled {
        let refused =
            |text: String| Handled { command: Some(canon.to_string()), outcome: "refused", wallet: Some(wallet.to_string()), reply: Some(Reply::text(text)) };
        if !s.trades_enabled {
            return refused(replies::trades_off());
        }
        let usd = usd as f64;
        if usd > s.max_trade_usd {
            return refused(replies::over_cap("per trade", s.max_trade_usd));
        }
        let lev = leverage.unwrap_or(s.leverage);
        if lev == 0 || lev > s.leverage {
            return refused(replies::leverage_cap(s.leverage));
        }
        let today = now - now.rem_euclid(DAY_MS);
        let done_today = self.store.fill_totals(wallet, today, Some(s.mode), None).await.map(|t| t.volume_usd).unwrap_or(0.0);
        if done_today + usd > s.daily_cap_usd {
            return refused(replies::over_cap("per day", s.daily_cap_usd));
        }
        let cfg = SessionConfig {
            markets: Market::ALL.iter().map(|m| m.symbol().to_string()).collect(),
            margin_usd: s.margin_usd,
            leverage: s.leverage,
            order_usd: s.order_usd,
            daily_loss_limit_pct: s.loss_limit_pct,
            mode: s.mode,
            target_volume_usd: None,
            origin: Origin::X,
            kind: SessionKind::Trades,
        };
        let sign: i8 = if side == Side::Long { 1 } else { -1 };
        match self.engine.trade(wallet, cfg, market.symbol(), sign, usd, lev).await {
            Ok(ack) => {
                tracing::info!("x: trade in session {} for {wallet} ({canon})", ack.session_id);
                let text = replies::trade_sent(&TradeSent {
                    market,
                    long: sign > 0,
                    qty: ack.info.qty,
                    notional_usd: ack.info.notional,
                    leverage: lev,
                    paper: s.mode == SessionMode::Paper,
                });
                Handled { command: Some(canon.to_string()), outcome: "done", wallet: Some(wallet.to_string()), reply: Some(Reply::text(text)) }
            }
            Err(pinmaker_engine::Error::Conflict(_)) => refused(replies::volume_not_trades()),
            Err(pinmaker_engine::Error::Locked(_)) => refused(replies::live_locked()),
            Err(pinmaker_engine::Error::Invalid(msg)) => refused(replies::trade_refused(&msg)),
            Err(e) => Handled {
                command: Some(canon.to_string()),
                outcome: "error",
                wallet: Some(wallet.to_string()),
                reply: Some(Reply::text(replies::failed(&e.to_string()))),
            },
        }
    }

    /// Current MegaPop epoch (id and start), pool in USD and draw time words, best effort.
    async fn megapop(&self) -> (Option<(u16, i64)>, Option<f64>, Option<String>) {
        let Some(rpc) = &self.rpc else { return (None, None, None) };
        let Ok(epoch) = rpc.megapop_latest_epoch().await else { return (None, None, None) };
        let info = rpc.megapop_epoch(epoch).await.ok();
        let pool = rpc.megapop_pool(epoch).await.ok().and_then(|p| p.first().map(|x| x.totalAmount.to_string().parse::<f64>().unwrap_or(0.0) / 1e6));
        let start = info.as_ref().map_or(0, |i| i.startAtMs as i64);
        let draw = info.as_ref().map(|i| if i.drawAtMs > 0 { i.drawAtMs } else { i.endAtMs }).filter(|t| *t > 0).map(|t| cards::when(t as i64));
        (Some((epoch, start)), pool, draw)
    }

    #[allow(clippy::too_many_arguments)]
    async fn stats_card(
        &self,
        wallet: &str,
        s: &pinmaker_store::XSettings,
        handle: &str,
        market: Option<Market>,
        range: Option<Range>,
        m: &Mention,
        now: i64,
    ) -> Result<Reply, String> {
        let _ = range; // the card shows today, the week, the epoch and all time together
        let mk = market.map(Market::symbol);
        let (epoch, _, _) = self.megapop().await;
        let epoch_start = epoch.map_or(now - 7 * DAY_MS, |(_, start)| start);
        let tot = |since: i64| async move { self.store.fill_totals(wallet, since, Some(s.mode), mk).await.map_err(|e| e.to_string()) };
        let today = tot(now - now.rem_euclid(DAY_MS)).await?;
        let week = tot(now - 7 * DAY_MS).await?;
        let ep = tot(epoch_start).await?;
        let all = tot(0).await?;
        let paper = s.mode == SessionMode::Paper;
        let tickets = match (paper, &self.rpc, epoch) {
            (false, Some(rpc), Some((e, _))) => match wallet.parse::<Address>() {
                Ok(a) => rpc.megapop_tickets(e, a).await.map(|t| t as f64).unwrap_or(0.0),
                Err(_) => 0.0,
            },
            _ => ep.volume_usd / self.cfg.usd_per_ticket,
        };
        let cashback = all.fees_usd.max(0.0) * self.cfg.cashback_rate;
        let mo_cashback = all.markout_fees_usd.max(0.0) * self.cfg.cashback_rate;
        let cost_per_million =
            (all.markout_volume_usd > 0.0 && all.fills >= 10).then(|| (all.markout_fees_usd - mo_cashback - all.markout_usd) / all.markout_volume_usd * 1e6);
        let card = StatsCard {
            handle: handle.to_string(),
            paper,
            market: market.map(|x| x.name().to_string()),
            today_usd: today.volume_usd,
            week_usd: week.volume_usd,
            epoch_usd: ep.volume_usd,
            all_usd: all.volume_usd,
            fees_usd: all.fees_usd,
            cashback_usd: cashback,
            cost_per_million_usd: cost_per_million,
            fills: all.fills,
            tickets,
            per_ticket_usd: self.cfg.usd_per_ticket,
            vip_level: None,
            generated_ms: now,
        };
        let alt = replies::stats_line(ep.volume_usd, all.volume_usd, cost_per_million);
        let png = cards::render_png(&cards::stats_svg(&card)).map_err(|e| e.to_string())?;
        Ok(Reply { text: alt.clone(), card: Some(CardOut { id: m.tweet_id.clone(), png, alt }) })
    }

    async fn report_card(&self, wallet: &str, handle: &str, m: &Mention) -> Result<Option<Reply>, String> {
        let sessions: Vec<SessionRecord> = self.store.sessions(wallet, 10).await.map_err(|e| e.to_string())?;
        let Some(last) = sessions.into_iter().find(|s| s.stopped_ms.is_some() && s.stats.as_ref().is_some_and(|v| v.get("totals").is_some())) else {
            return Ok(None);
        };
        let stats = last.stats.unwrap_or(Value::Null);
        let stopped = last.stopped_ms.unwrap_or(last.started_ms);
        report_reply(handle, last.mode, last.started_ms, stopped, last.stop_reason.as_deref().unwrap_or(""), &stats, &m.tweet_id).map(Some)
    }

    /// The Report card for a session that just finished (sent by DM when the user asked for
    /// it), from the engine's final snapshot. The card id is `s{session}`.
    pub fn report_for_snapshot(&self, handle: &str, s: &pinmaker_engine::SessionSnapshot) -> Result<Reply, String> {
        let stats = serde_json::to_value(s).map_err(|e| e.to_string())?;
        report_reply(handle, s.mode, s.started_ms, s.updated_ms, &s.reason, &stats, &format!("s{}", s.id))
    }

    /// Record, act, record: a mention is claimed before anything happens, so a crash or a
    /// second worker never acts on it twice. Returns None when it was seen before; otherwise
    /// what happened and the stored record (to add the reply's id once it is posted).
    pub async fn process(&self, m: &Mention, now: i64) -> Option<(Handled, XMention)> {
        let claim = XMention {
            tweet_id: m.tweet_id.clone(),
            author_id: m.author_id.clone(),
            author_handle: m.author_handle.clone(),
            wallet: None,
            text: m.text.clone(),
            created_ms: m.created_ms,
            received_ms: now,
            command: None,
            outcome: "processing".into(),
            reply_text: None,
            reply_id: None,
            card: None,
        };
        match self.store.x_claim_mention(&claim).await {
            Ok(true) => {}
            Ok(false) => return None,
            Err(e) => {
                tracing::error!("x: could not claim mention {}: {e}", m.tweet_id);
                return None;
            }
        }
        let h = self.handle(m, now).await;
        let rec = XMention {
            wallet: h.wallet.clone(),
            command: h.command.clone(),
            outcome: h.outcome.to_string(),
            reply_text: h.reply.as_ref().map(|r| r.text.clone()),
            card: h.reply.as_ref().and_then(|r| r.card.as_ref().map(|c| c.id.clone())),
            ..claim
        };
        if let Err(e) = self.store.x_finish_mention(&m.tweet_id, &rec).await {
            tracing::error!("x: could not record mention {}: {e}", m.tweet_id);
        }
        Some((h, rec))
    }

    /// After a reply is posted, remember its id on the mention's record.
    pub async fn record_reply_id(&self, rec: &XMention, reply_id: &str) {
        let with_id = XMention { reply_id: Some(reply_id.to_string()), ..rec.clone() };
        if let Err(e) = self.store.x_finish_mention(&rec.tweet_id, &with_id).await {
            tracing::error!("x: could not record reply id for {}: {e}", rec.tweet_id);
        }
    }
}
