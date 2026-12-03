//! The X client against a stand-in for X's API that checks every OAuth signature the way X
//! does: mentions over two pages (oldest first, reposts and long posts recognised), the
//! field-name switch, image upload with alt text, replies, DMs, and the errors X sends.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use pinmaker_x::client::{MediaCategory, Since, XClient, XError};
use pinmaker_x::oauth1::{self, Credentials};
use serde_json::{Value, json};

fn creds() -> Credentials {
    Credentials { consumer_key: "ck".into(), consumer_secret: "cs".into(), token: "999-tok".into(), token_secret: "ts".into() }
}

#[derive(Default)]
struct Mock {
    base: String,
    calls: Vec<(String, Value)>,
    refuse_tweet_fields: bool,
}

type S = Arc<Mutex<Mock>>;

fn query_pairs(uri: &Uri) -> Vec<(String, String)> {
    uri.query()
        .unwrap_or("")
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (oauth1::decode(k).unwrap(), oauth1::decode(v).unwrap())
        })
        .collect()
}

/// The query and JSON body of a request whose signature checked out, or X's 401.
type Checked = Result<(Vec<(String, String)>, Value), Box<Response>>;

/// X's side of OAuth: recompute the signature over the method, URL and query.
fn checked(s: &S, method: &Method, uri: &Uri, headers: &HeaderMap, body: &Bytes) -> Checked {
    let mut m = s.lock().unwrap();
    let url = format!("{}{}", m.base, uri.path());
    let q = query_pairs(uri);
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
    if !oauth1::verify(&creds(), method.as_str(), &url, &q, auth) {
        return Err(Box::new((StatusCode::UNAUTHORIZED, r#"{"title":"Unauthorized","detail":"bad signature"}"#).into_response()));
    }
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    m.calls.push((format!("{method} {}", uri.path()), v.clone()));
    Ok((q, v))
}

async fn me(State(s): State<S>, method: Method, uri: Uri, h: HeaderMap, body: Bytes) -> Response {
    if let Err(r) = checked(&s, &method, &uri, &h, &body) {
        return *r;
    }
    axum::Json(json!({"data": {"id": "999", "username": "pinmaker"}})).into_response()
}

async fn mentions(State(s): State<S>, Path(id): Path<String>, method: Method, uri: Uri, h: HeaderMap, body: Bytes) -> Response {
    let q = match checked(&s, &method, &uri, &h, &body) {
        Ok((q, _)) => q,
        Err(r) => return *r,
    };
    let has = |k: &str| q.iter().any(|(a, _)| a == k);
    let val = |k: &str| q.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
    if id == "429" {
        let mut r = (StatusCode::TOO_MANY_REQUESTS, r#"{"title":"Too Many Requests"}"#).into_response();
        r.headers_mut().insert("x-rate-limit-reset", "1795692073".parse().unwrap());
        return r;
    }
    if s.lock().unwrap().refuse_tweet_fields && has("tweet.fields") {
        return (StatusCode::BAD_REQUEST, r#"{"errors":[{"message":"The query parameters [tweet.fields] is not one of [post.fields,expansions]"}]}"#)
            .into_response();
    }
    assert!(has("since_id") ^ has("start_time"), "{q:?}");
    assert_eq!(val("expansions").as_deref(), Some("author_id"));
    let users = json!([{"id": "111", "username": "alice", "name": "Alice"}, {"id": "222", "username": "bob", "name": "Bob"}]);
    let page = match val("pagination_token").as_deref() {
        None => json!({
            "data": [
                {"id": "1900000000000000105", "text": "@pinmaker stats", "author_id": "222", "created_at": "2026-11-26T11:21:15.000Z"},
                {"id": "1900000000000000104", "text": "@pinmaker vol btc 2k", "author_id": "111", "created_at": "2026-11-26T11:21:14.000Z"}
            ],
            "includes": {"users": users},
            "meta": {"result_count": 2, "newest_id": "1900000000000000105", "next_token": "p2"}
        }),
        Some("p2") => json!({
            "data": [
                {"id": "1900000000000000103", "text": "RT @alice: @pinmaker vol btc 2k", "author_id": "222", "created_at": "2026-11-26T11:21:13.000Z",
                 "referenced_posts": [{"type": "retweeted", "id": "1900000000000000099"}]},
                {"id": "1900000000000000102", "text": "@pinmaker a long post that X cut...", "author_id": "111", "created_at": "2026-11-26T11:21:12.000Z",
                 "note_tweet": {"text": "@pinmaker a long post that X cut, in full: status"}}
            ],
            "includes": {"users": users},
            "meta": {"result_count": 2}
        }),
        Some(other) => panic!("unknown page {other}"),
    };
    axum::Json(page).into_response()
}

async fn upload(State(s): State<S>, method: Method, uri: Uri, h: HeaderMap, body: Bytes) -> Response {
    let v = match checked(&s, &method, &uri, &h, &body) {
        Ok((_, v)) => v,
        Err(r) => return *r,
    };
    let bytes = base64::engine::general_purpose::STANDARD.decode(v["media"].as_str().unwrap()).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
    let id = if v["media_category"] == "dm_image" { "m-dm" } else { "m-post" };
    axum::Json(json!({"data": {"id": id, "media_key": format!("3_{id}"), "size": bytes.len()}})).into_response()
}

async fn ok_echo(State(s): State<S>, method: Method, uri: Uri, h: HeaderMap, body: Bytes) -> Response {
    let v = match checked(&s, &method, &uri, &h, &body) {
        Ok((_, v)) => v,
        Err(r) => return *r,
    };
    match uri.path() {
        "/2/media/metadata" => axum::Json(json!({"data": {"id": v["id"], "associated_metadata": {}}})).into_response(),
        "/2/tweets" => {
            if v["reply"]["in_reply_to_tweet_id"] == "1900000000000000403" {
                return (
                    StatusCode::FORBIDDEN,
                    r#"{"title":"Forbidden","detail":"Reply to this conversation is not allowed because you have not been mentioned"}"#,
                )
                    .into_response();
            }
            axum::Json(json!({"data": {"id": "1900000000000000900", "text": v["text"]}})).into_response()
        }
        _ => axum::Json(json!({"data": {"dm_conversation_id": "111-999", "dm_event_id": "e1"}})).into_response(),
    }
}

async fn mock() -> (XClient, S) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let state: S = Arc::new(Mutex::new(Mock { base: base.clone(), ..Default::default() }));
    let app = Router::new()
        .route("/2/users/me", get(me))
        .route("/2/users/{id}/mentions", get(mentions))
        .route("/2/media/upload", post(upload))
        .route("/2/media/metadata", post(ok_echo))
        .route("/2/tweets", post(ok_echo))
        .route("/2/dm_conversations/with/{id}/messages", post(ok_echo))
        .with_state(state.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (XClient::new(creds(), &base).unwrap(), state)
}

fn png() -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend([0u8; 64]);
    v
}

#[tokio::test]
async fn reads_mentions_oldest_first_across_pages() {
    let (c, _s) = mock().await;
    assert_eq!(c.me().await.unwrap(), ("999".to_string(), "pinmaker".to_string()));
    let b = c.mentions("999", &Since::Id("1900000000000000100".into()), 5).await.unwrap();
    assert!(!b.truncated);
    let ids: Vec<&str> = b.posts.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["1900000000000000102", "1900000000000000103", "1900000000000000104", "1900000000000000105"]);
    assert_eq!(b.posts[0].text, "@pinmaker a long post that X cut, in full: status", "a long post's full text");
    assert!(b.posts[1].repost && !b.posts[2].repost, "reposts are recognised under either field name");
    assert_eq!(b.posts[2].author_handle.as_deref(), Some("alice"));
    assert_eq!(b.posts[2].created_ms, 1_795_692_074_000);

    // one page allowed: the batch says more were waiting
    let b = c.mentions("999", &Since::Time(1_795_692_000_000), 1).await.unwrap();
    assert!(b.truncated && b.posts.len() == 2);
}

#[tokio::test]
async fn switches_field_names_once_when_x_refuses_them() {
    let (c, s) = mock().await;
    s.lock().unwrap().refuse_tweet_fields = true;
    let b = c.mentions("999", &Since::Id("1".into()), 5).await.unwrap();
    assert_eq!(b.posts.len(), 4);
    let calls = s.lock().unwrap().calls.len();
    c.mentions("999", &Since::Id("1".into()), 5).await.unwrap();
    assert_eq!(s.lock().unwrap().calls.len(), calls + 2, "the switch is remembered: two pages, no refused call");
}

#[tokio::test]
async fn replies_with_an_image_and_alt_text_and_sends_dms() {
    let (c, s) = mock().await;
    let media = c.upload_image(&png(), MediaCategory::PostImage).await.unwrap();
    assert_eq!(media, "m-post");
    c.set_alt_text(&media, &"a".repeat(1500)).await.unwrap();
    let id = c.reply("Your volume: $2,000 this epoch.", "1900000000000000104", std::slice::from_ref(&media)).await.unwrap();
    assert_eq!(id, "1900000000000000900");
    assert_eq!(c.upload_image(&png(), MediaCategory::DmImage).await.unwrap(), "m-dm");
    assert_eq!(c.dm("111", "Session report", Some("m-dm")).await.unwrap(), "e1");

    let calls = s.lock().unwrap().calls.clone();
    let body = |path: &str| calls.iter().find(|(p, _)| p == path).map(|(_, v)| v.clone()).unwrap();
    assert_eq!(body("POST /2/media/metadata")["metadata"]["alt_text"]["text"].as_str().unwrap().len(), 1000, "alt text is capped at X's 1000");
    let reply = body("POST /2/tweets");
    assert_eq!(reply["reply"]["in_reply_to_tweet_id"], "1900000000000000104");
    assert_eq!(reply["media"]["media_ids"], json!(["m-post"]));
    assert_eq!(body("POST /2/dm_conversations/with/111/messages"), json!({"text": "Session report", "attachments": [{"media_id": "m-dm"}]}));
}

#[tokio::test]
async fn maps_the_errors_x_sends() {
    let (c, _s) = mock().await;
    match c.reply("hi", "1900000000000000403", &[]).await {
        Err(XError::Forbidden(d)) => assert!(d.contains("not been mentioned"), "{d}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(c.mentions("429", &Since::Id("1".into()), 1).await, Err(XError::RateLimited { reset_ms: Some(1_795_692_073_000) }));
    let wrong = XClient::new(Credentials { token_secret: "nope".into(), ..creds() }, &_s.lock().unwrap().base).unwrap();
    assert!(matches!(wrong.me().await, Err(XError::Unauthorized(d)) if d == "bad signature"));
}

#[tokio::test]
async fn the_worker_source_and_sinks_on_x() {
    use pinmaker_x::{CardOut, DmSink, MentionSource, Reply, ReplySink, XApiDm, XApiReplier, XApiSource};
    let (c, s) = mock().await;
    let c = Arc::new(c);

    // first start (no cursor): a time window, not "everything"
    let mut src = XApiSource::new(c.clone(), "999", 15 * 60_000);
    let got = src.fetch(None).await.unwrap();
    assert_eq!(got.len(), 4);
    assert!(got[1].repost && got[1].text.starts_with("RT @alice"));
    assert_eq!(got[2].author_handle.as_deref(), Some("alice"));
    let first = s.lock().unwrap().calls.len();
    src.fetch(Some("1900000000000000100")).await.unwrap();
    assert_eq!(s.lock().unwrap().calls.len(), first + 2);

    // rate limited: paused until X's reset, without calling again
    let mut limited = XApiSource::new(c.clone(), "429", 60_000);
    assert!(limited.fetch(Some("1")).await.unwrap_err().contains("rate limited"));
    let n = s.lock().unwrap().calls.len();
    assert!(limited.fetch(Some("1")).await.unwrap().is_empty());
    assert_eq!(s.lock().unwrap().calls.len(), n, "no call while paused");

    let reply = Reply {
        text: "Your volume: $2,000 this epoch.".into(),
        card: Some(CardOut { id: "1900000000000000104".into(), png: png(), alt: "Your volume".into() }),
    };
    let id = XApiReplier { client: c.clone() }.reply("1900000000000000104", &reply).await.unwrap();
    assert_eq!(id.as_deref(), Some("1900000000000000900"));
    XApiDm { client: c.clone() }.dm("111", &reply).await.unwrap();
    let paths: Vec<String> = s.lock().unwrap().calls.iter().skip(n).map(|(p, _)| p.clone()).collect();
    assert_eq!(
        paths,
        [
            "POST /2/media/upload",
            "POST /2/media/metadata",
            "POST /2/tweets",
            "POST /2/media/upload",
            "POST /2/media/metadata",
            "POST /2/dm_conversations/with/111/messages"
        ]
    );
    let calls = s.lock().unwrap().calls.clone();
    assert_eq!(calls.last().unwrap().1["attachments"][0]["media_id"], "m-dm", "DM images are uploaded as dm_image");

    // a refused reply comes back as an error, and is not retried
    let err = XApiReplier { client: c.clone() }.reply("1900000000000000403", &Reply { text: "hi".into(), card: None }).await.unwrap_err();
    assert!(err.contains("not been mentioned"), "{err}");
}
