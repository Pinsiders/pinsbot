//! Read-only live probe against PopDEX mainnet: REST, JSON-RPC, MegaPop, and 30 s of
//! market and account WebSocket feeds. Uses no keys and signs nothing.
//!
//!     cargo run -p pinmaker-popdex --example probe

use std::collections::HashMap;
use std::time::{Duration, Instant};

use alloy_primitives::{Address, U256};
use pinmaker_popdex::calls;
use pinmaker_popdex::feeds::{AccountEvent, MarketEvent, spawn_account_feed, spawn_market_feeds};
use pinmaker_popdex::rest::{RestClient, shared_budget};
use pinmaker_popdex::rpc::{RpcClient, SendGate};
use pinmaker_popdex::{Network, ws};

const MARKETS: [&str; 4] = ["BTCUSDT", "ETHUSDT", "US500USDT", "TECH100USDT"];

fn usdt(v: U256) -> f64 {
    v.to_string().parse::<f64>().unwrap_or(0.0) / 1e6 // settlement token qty decimals
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let net = Network::Mainnet;
    let budget = shared_budget(700);
    let rest = RestClient::new(net, budget.clone())?;
    let rpc = RpcClient::new(net, budget.clone(), SendGate::locked(net))?;

    let t0 = ws::now_ms();
    let server = rest.server_time_ms().await?;
    println!("server time offset vs local: {:+} ms (includes one-way latency)", server - t0);

    let symbols = rest.symbols().await?;
    for s in symbols.iter().filter(|s| MARKETS.contains(&s.symbol.as_str())) {
        println!("  {} id {} tick {} lot {} min notional {} status {}", s.symbol, s.symbol_id, s.tick_size, s.lot_size, s.min_notional, s.status);
    }
    let fees = rest.fee_rates("BTCUSDT").await?;
    let vip0 = &fees[0]["feeRates"][0];
    println!("fee VIP 0: maker {} taker {}", vip0["makerFeeRate"], vip0["takerFeeRate"]);
    match rest.referral_code("PINSIDER").await {
        Ok(v) => println!("referral code PINSIDER: {v}"),
        Err(e) => println!("referral code PINSIDER: {e}"),
    }

    println!("block {} gas price {}", rpc.block_number().await?, rpc.gas_price().await?);
    let probe_user: Address = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8".parse()?; // public test address
    let call = calls::cancel_all(probe_user, 0);
    match rpc.estimate_gas(probe_user, call.to, &call.data).await {
        Ok(g) => println!("estimateGas(cancelAllOrders) = {g}"),
        Err(e) => println!("estimateGas(cancelAllOrders): {e}"),
    }

    let epoch = rpc.megapop_latest_epoch().await?;
    let info = rpc.megapop_epoch(epoch).await?;
    let pool = rpc.megapop_pool(epoch).await?;
    println!(
        "MegaPop epoch {epoch}: status {} ticket threshold ${:.0} cap {} pool ${:.0} tickets for test address {}",
        info.status,
        info.config.ticketThreshold.to_string().parse::<f64>().unwrap_or(0.0) / 1e18,
        info.config.ticketCap,
        pool.first().map_or(0.0, |p| usdt(p.totalAmount)),
        rpc.megapop_tickets(epoch, probe_user).await?
    );
    println!("REST/RPC weight used (server-reported): {:?}", budget.lock().unwrap().last_used);

    println!("\nfeeds for 30 s ...");
    let markets: Vec<String> = MARKETS.iter().map(|s| s.to_string()).collect();
    let mut mrx = spawn_market_feeds(net, &markets);
    let mut arx = spawn_account_feed(net, &[probe_user])?;
    let mut counts: HashMap<String, [u32; 5]> = HashMap::new();
    let mut lat: Vec<i64> = vec![];
    let mut acct = 0;
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(end.into()) => break,
            Some(e) = mrx.recv() => {
                let (m, i) = match &e {
                    MarketEvent::Book { market, recv_ms, block_ts_ms, .. } => {
                        if let Some(b) = block_ts_ms { lat.push(recv_ms - b); }
                        (market, 0)
                    }
                    MarketEvent::Trade { market, .. } => (market, 1),
                    MarketEvent::Ticker { market, .. } => (market, 2),
                    MarketEvent::Resync { market, reason } => { println!("  resync {market}: {reason}"); (market, 3) }
                    MarketEvent::Status { market, connected, detail } => { println!("  {market} connected={connected} {detail}"); (market, 4) }
                };
                counts.entry(m.clone()).or_default()[i] += 1;
            }
            Some(e) = arx.recv() => {
                acct += 1;
                if let AccountEvent::Status { connected, detail } = e { println!("  account feed connected={connected} {detail}"); }
            }
        }
    }
    for m in MARKETS {
        let c = counts.get(m).copied().unwrap_or_default();
        println!("  {m}: top-of-book changes {} trades {} tickers {} resyncs {}", c[0], c[1], c[2], c[3]);
    }
    lat.sort_unstable();
    if !lat.is_empty() {
        println!("  block time -> local receive (raw local clock): p50 {} ms p90 {} ms", lat[lat.len() / 2], lat[lat.len() * 9 / 10]);
    }
    println!("  account events: {acct}");
    Ok(())
}
