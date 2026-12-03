//! Store rules on both backends. Postgres runs when `PINMAKER_TEST_DATABASE_URL` is set
//! (each run uses a fresh schema), otherwise only the in-memory backend is tested.

use pinmaker_store::crypto::{MasterKey, agent_aad};
use pinmaker_store::{AgentRecord, AgentRole, AgentStatus, Error, FillRecord, MemStore, PgStore, SessionMode, Store, XMention, XSettings, verify_audit_chain};
use serde_json::json;

const W: &str = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8";
const W2: &str = "0x3c44cdddb6a900fa2b585dd299e03d12fa4293bc";

fn mk() -> MasterKey {
    MasterKey::from_hex(&"11".repeat(32)).unwrap()
}

fn agent(mk: &MasterKey, address: &str, wallet: &str, role: AgentRole, status: AgentStatus) -> AgentRecord {
    let sealed = mk.seal(&[7u8; 32], &agent_aad(wallet, address, role.as_str())).unwrap();
    AgentRecord { address: address.into(), wallet: wallet.into(), role, status, sealed, expires_at_ms: 1_000, created_ms: 1, updated_ms: 1 }
}

#[test]
fn envelope_encryption_round_trips_and_binds_its_row() {
    let k = mk();
    let aad = agent_aad(W, "0xabc", "trading");
    let s = k.seal(b"secret key bytes", &aad).unwrap();
    assert_eq!(k.open(&s, &aad).unwrap().as_slice(), b"secret key bytes");
    // fresh nonce and data key every time
    assert_ne!(k.seal(b"secret key bytes", &aad).unwrap().ciphertext, s.ciphertext);
    // another row's associated data, a flipped bit, or another master key all fail
    assert!(k.open(&s, &agent_aad(W2, "0xabc", "trading")).is_err());
    assert!(k.open(&s, &agent_aad(W, "0xabc", "safety")).is_err());
    let mut bad = s.clone();
    bad.ciphertext[20] ^= 1;
    assert!(k.open(&bad, &aad).is_err());
    let other = MasterKey::from_hex(&"22".repeat(32)).unwrap();
    assert!(matches!(other.open(&s, &aad), Err(Error::Crypto(m)) if m.contains("sealed with")));
    let mut same_id = s.clone();
    same_id.kek_id = other.id().to_string();
    assert!(other.open(&same_id, &aad).is_err());
    // no key material in debug output
    assert!(!format!("{k:?}{s:?}").contains("1111"));
    assert!(MasterKey::from_hex("abcd").is_err());
}

async fn exercise(store: &dyn Store) {
    let k = mk();
    store.upsert_user(W, 10).await.unwrap();
    store.upsert_user(W2, 10).await.unwrap();

    // agents: one live per role per wallet
    store.insert_agent(&agent(&k, "0xa1", W, AgentRole::Trading, AgentStatus::Pending)).await.unwrap();
    store.insert_agent(&agent(&k, "0xa2", W, AgentRole::Safety, AgentStatus::Pending)).await.unwrap();
    let dup = store.insert_agent(&agent(&k, "0xa3", W, AgentRole::Trading, AgentStatus::Pending)).await;
    assert!(matches!(dup, Err(Error::Conflict(_))), "{dup:?}");
    store.set_agent_status("0xa1", AgentStatus::Revoked, None, 20).await.unwrap();
    store.insert_agent(&agent(&k, "0xa3", W, AgentRole::Trading, AgentStatus::Pending)).await.unwrap();
    store.set_agent_status("0xa3", AgentStatus::Active, Some(9_999), 21).await.unwrap();
    let agents = store.agents(W).await.unwrap();
    assert_eq!(agents.len(), 3);
    let a3 = agents.iter().find(|a| a.address == "0xa3").unwrap();
    assert_eq!((a3.status, a3.expires_at_ms), (AgentStatus::Active, 9_999));
    assert_eq!(k.open(&a3.sealed, &a3.aad()).unwrap().as_slice(), &[7u8; 32]);
    assert!(matches!(store.set_agent_status("0xnone", AgentStatus::Active, None, 1).await, Err(Error::NotFound(_))));

    // sessions: one running per wallet
    let id = store.create_session(W, SessionMode::Paper, &json!({"markets": ["BTCUSDT"]}), 100).await.unwrap();
    assert!(matches!(store.create_session(W, SessionMode::Paper, &json!({}), 101).await, Err(Error::Conflict(_))));
    let id2 = store.create_session(W2, SessionMode::Live, &json!({}), 102).await.unwrap();
    store.set_session_state(id, "quoting").await.unwrap();
    assert_eq!(store.running_sessions().await.unwrap().len(), 2);
    store.finish_session(id, 200, "stopped", "user stop", &json!({"volume": 1250.5})).await.unwrap();
    let s = store.session(id).await.unwrap();
    assert_eq!((s.state.as_str(), s.stopped_ms, s.stats.unwrap()["volume"].as_f64()), ("stopped", Some(200), Some(1250.5)));
    assert_eq!(s.config["markets"][0], "BTCUSDT");
    assert_eq!(store.running_sessions().await.unwrap().iter().map(|s| s.id).collect::<Vec<_>>(), vec![id2]);
    store.create_session(W, SessionMode::Paper, &json!({}), 300).await.unwrap(); // allowed again after stop
    assert_eq!(store.sessions(W, 10).await.unwrap().len(), 2);

    // fills: idempotent on exec id
    let f = FillRecord {
        session_id: id,
        exec_id: "131".into(),
        wallet: W.into(),
        market: "BTCUSDT".into(),
        side: -1,
        px: 61_000.0,
        qty: 0.0004,
        fee: 0.00244,
        maker: true,
        ts_ms: 150,
        mid: Some(61_000.5),
        markout_5s: None,
    };
    assert!(store.insert_fill(&f).await.unwrap());
    assert!(!store.insert_fill(&f).await.unwrap());
    store.set_markout(id, "131", -0.0012).await.unwrap();
    let fills = store.fills(W, 0, 10).await.unwrap();
    assert_eq!((fills.len(), fills[0].side, fills[0].markout_5s), (1, -1, Some(-0.0012)));
    assert!(store.fills(W, 151, 10).await.unwrap().is_empty());

    // nonces: once, and only while fresh
    store.issue_nonce("n1", 1_000).await.unwrap();
    store.issue_nonce("n2", 1_000).await.unwrap();
    assert!(store.consume_nonce("n1", 1_500, 600_000).await.unwrap());
    assert!(!store.consume_nonce("n1", 1_600, 600_000).await.unwrap());
    assert!(!store.consume_nonce("n2", 700_000, 600_000).await.unwrap());
    assert!(!store.consume_nonce("missing", 1_000, 600_000).await.unwrap());

    // audit: hash chain verifies, and any edit breaks it
    for i in 0..5 {
        store.audit(1_000 + i, Some(W), "tx.sent", &json!({"i": i, "kind": "place"})).await.unwrap();
    }
    store.audit(2_000, None, "engine.start", &json!({"network": "testnet"})).await.unwrap();
    let all = store.audit_all().await.unwrap();
    assert_eq!(verify_audit_chain(&all), Ok(6));
    let mut tampered = all.clone();
    tampered[2].detail = r#"{"i":2,"kind":"cancel"}"#.into();
    assert_eq!(verify_audit_chain(&tampered), Err(3));
    let mut dropped = all.clone();
    dropped.remove(1);
    assert_eq!(verify_audit_chain(&dropped), Err(3));
    assert_eq!(store.audit_for(W, 3).await.unwrap().iter().map(|e| e.seq).collect::<Vec<_>>(), vec![5, 4, 3]);
}

async fn exercise_x(store: &dyn Store) {
    const W3: &str = "0x90f79bf6eb2c4f870365e785982e1f101e93b906";
    store.upsert_user(W3, 10).await.unwrap();

    // a code links once, only while fresh
    store.x_issue_code("PM7K4Q", W, 1_000, 900_000).await.unwrap();
    store.x_issue_code("PMOLD1", W, 1_000, 900_000).await.unwrap();
    assert!(store.x_redeem_code("PMOLD1", "111", "alice", 1_000 + 900_001).await.unwrap().is_none(), "expired");
    let link = store.x_redeem_code("PM7K4Q", "111", "alice", 2_000).await.unwrap().unwrap();
    assert_eq!((link.wallet.as_str(), link.handle.as_str()), (W, "alice"));
    assert!(store.x_redeem_code("PM7K4Q", "222", "mallory", 2_001).await.unwrap().is_none(), "used");
    assert!(store.x_redeem_code("NOPE", "222", "mallory", 2_001).await.unwrap().is_none());
    assert_eq!(store.x_link_by_user("111").await.unwrap().unwrap().wallet, W);
    assert_eq!(store.x_link_by_wallet(W).await.unwrap().unwrap().x_user_id, "111");

    // relinking replaces the older link on either side: one X per wallet, one wallet per X
    store.x_issue_code("PMW3AB", W3, 3_000, 900_000).await.unwrap();
    store.x_redeem_code("PMW3AB", "111", "alice", 3_001).await.unwrap().unwrap();
    assert!(store.x_link_by_wallet(W).await.unwrap().is_none(), "the X account moved to W3");
    assert_eq!(store.x_link_by_user("111").await.unwrap().unwrap().wallet, W3);
    assert!(store.x_unlink(W3).await.unwrap());
    assert!(!store.x_unlink(W3).await.unwrap());
    assert!(store.x_link_by_user("111").await.unwrap().is_none());

    // settings round-trip, with defaults when unset
    assert_eq!(store.x_settings(W).await.unwrap(), XSettings::default());
    let s = XSettings { max_target_usd: 20_000.0, muted: true, ..XSettings::default() };
    store.x_put_settings(W, &s, 4_000).await.unwrap();
    assert_eq!(store.x_settings(W).await.unwrap(), s);

    // a mention is claimed once, then finished; never acted on twice
    let m = XMention {
        tweet_id: "1900000000000000001".into(),
        author_id: "111".into(),
        author_handle: Some("alice".into()),
        wallet: None,
        text: "@pinmaker vol btc 50k".into(),
        created_ms: 5_000,
        received_ms: 5_100,
        command: None,
        outcome: "processing".into(),
        reply_text: None,
        reply_id: None,
        card: None,
    };
    assert!(store.x_claim_mention(&m).await.unwrap());
    assert!(!store.x_claim_mention(&m).await.unwrap());
    let done = XMention {
        wallet: Some(W.into()),
        command: Some("volume btc 50000".into()),
        outcome: "done".into(),
        reply_text: Some("Started".into()),
        reply_id: Some("1900000000000000002".into()),
        ..m.clone()
    };
    store.x_finish_mention(&m.tweet_id, &done).await.unwrap();
    let seen = store.x_mentions_for("111", 10).await.unwrap();
    assert_eq!((seen.len(), seen[0].outcome.as_str(), seen[0].reply_id.as_deref()), (1, "done", Some("1900000000000000002")));

    // usage for the spend guard: every mention read, replies posted, posted replies with a card
    let carded = XMention { tweet_id: "1900000000000000003".into(), received_ms: 6_000, reply_id: Some("r3".into()), card: Some("c3".into()), ..done.clone() };
    let unposted = XMention { tweet_id: "1900000000000000004".into(), received_ms: 7_000, reply_id: None, card: Some("c4".into()), ..done.clone() };
    for x in [&carded, &unposted] {
        assert!(store.x_claim_mention(x).await.unwrap());
        store.x_finish_mention(&x.tweet_id, x).await.unwrap();
    }
    assert_eq!(store.x_usage(0).await.unwrap(), pinmaker_store::XUsage { mentions: 3, replies: 2, cards: 1 });
    assert_eq!(store.x_usage(6_000).await.unwrap(), pinmaker_store::XUsage { mentions: 2, replies: 1, cards: 1 });

    assert_eq!(store.x_cursor().await.unwrap(), None);
    store.x_set_cursor("1900000000000000001").await.unwrap();
    store.x_set_cursor("1900000000000000009").await.unwrap();
    assert_eq!(store.x_cursor().await.unwrap().as_deref(), Some("1900000000000000009"));

    // fill totals: one maker fill with a markout, recorded in exercise()
    let t = store.fill_totals(W, 0, None, None).await.unwrap();
    assert_eq!(t.fills, 1);
    assert!((t.volume_usd - 61_000.0 * 0.0004).abs() < 1e-9 && (t.maker_volume_usd - t.volume_usd).abs() < 1e-9);
    assert!((t.markout_usd + 0.0012).abs() < 1e-12 && (t.fees_usd - 0.00244).abs() < 1e-12);
    assert_eq!(store.fill_totals(W, 151, None, None).await.unwrap().fills, 0);
    // the fill came from a paper session: it counts as paper and never as live
    assert_eq!(store.fill_totals(W, 0, Some(SessionMode::Paper), None).await.unwrap().fills, 1);
    assert_eq!(store.fill_totals(W, 0, Some(SessionMode::Live), None).await.unwrap().fills, 0);
    assert_eq!(store.fill_totals(W, 0, None, Some("BTCUSDT")).await.unwrap().fills, 1);
    assert_eq!(store.fill_totals(W, 0, None, Some("ETHUSDT")).await.unwrap().fills, 0);
}

#[tokio::test]
async fn mem_store_rules() {
    let s = MemStore::new();
    exercise(&s).await;
    exercise_x(&s).await;
}

#[tokio::test]
async fn postgres_store_rules() {
    let Ok(base) = std::env::var("PINMAKER_TEST_DATABASE_URL") else {
        eprintln!("PINMAKER_TEST_DATABASE_URL not set: skipping the Postgres backend");
        return;
    };
    // a fresh schema per run, so migrations and the append-only triggers are exercised too
    let admin = sqlx::PgPool::connect(&base).await.unwrap();
    let schema = format!("pm_test_{}", std::process::id());
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA IF EXISTS {schema} CASCADE"))).execute(&admin).await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {schema}"))).execute(&admin).await.unwrap();
    let sep = if base.contains('?') { '&' } else { '?' };
    let url = format!("{base}{sep}options=-c%20search_path%3D{schema}");
    let store = PgStore::connect(&url).await.unwrap();
    exercise(&store).await;
    exercise_x(&store).await;

    // the database itself refuses to rewrite history
    for sql in ["UPDATE audit_log SET kind = 'x' WHERE seq = 1", "DELETE FROM audit_log WHERE seq = 1", "TRUNCATE audit_log"] {
        let err = sqlx::query(sql).execute(store.pool()).await.unwrap_err();
        assert!(err.to_string().contains("append-only"), "{sql}: {err}");
    }
    assert_eq!(verify_audit_chain(&store.audit_all().await.unwrap()), Ok(6));
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE"))).execute(&admin).await.unwrap();
}
