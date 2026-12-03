//! OAuth 1.0a user-context signing (HMAC-SHA1), as X's API takes it for a bot account's own
//! keys. The four secrets come from the environment and never leave this process; the tokens
//! do not expire, which suits a server bot.
//!
//! Only the query string is signed. This client sends JSON bodies, and OAuth 1.0a signs a body
//! only when it is form-encoded.

use std::collections::BTreeMap;
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};

#[derive(Clone)]
pub struct Credentials {
    pub consumer_key: String,
    pub consumer_secret: String,
    pub token: String,
    pub token_secret: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials").field("consumer_key", &self.consumer_key).field("token", &"<redacted>").finish_non_exhaustive()
    }
}

impl Credentials {
    /// `X_API_KEY`, `X_API_SECRET`, `X_ACCESS_TOKEN`, `X_ACCESS_SECRET`.
    pub fn from_env() -> Result<Self, String> {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty()).ok_or_else(|| format!("{k} is not set"));
        Ok(Self {
            consumer_key: get("X_API_KEY")?,
            consumer_secret: get("X_API_SECRET")?,
            token: get("X_ACCESS_TOKEN")?,
            token_secret: get("X_ACCESS_SECRET")?,
        })
    }
}

/// RFC 3986 percent-encoding, as OAuth 1.0a requires: everything except `A-Z a-z 0-9 - . _ ~`.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `METHOD&url&params`, with the parameters encoded, sorted and joined.
pub fn signature_base(method: &str, url: &str, params: &[(String, String)]) -> String {
    let mut enc: Vec<(String, String)> = params.iter().map(|(k, v)| (encode(k), encode(v))).collect();
    enc.sort();
    let joined = enc.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
    format!("{}&{}&{}", method.to_ascii_uppercase(), encode(url), encode(&joined))
}

pub fn sign(base: &str, consumer_secret: &str, token_secret: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, format!("{}&{}", encode(consumer_secret), encode(token_secret)).as_bytes());
    B64.encode(hmac::sign(&key, base.as_bytes()).as_ref())
}

/// The `Authorization` header for one request. `url` is without its query string; `query`
/// holds the query parameters exactly as they are sent.
pub fn authorization(c: &Credentials, method: &str, url: &str, query: &[(String, String)], nonce: &str, timestamp: i64) -> String {
    let ts = timestamp.to_string();
    let oauth: [(&str, &str); 6] = [
        ("oauth_consumer_key", &c.consumer_key),
        ("oauth_nonce", nonce),
        ("oauth_signature_method", "HMAC-SHA1"),
        ("oauth_timestamp", &ts),
        ("oauth_token", &c.token),
        ("oauth_version", "1.0"),
    ];
    let mut all: Vec<(String, String)> = query.to_vec();
    all.extend(oauth.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let sig = sign(&signature_base(method, url, &all), &c.consumer_secret, &c.token_secret);
    let mut parts: Vec<String> = oauth.iter().map(|(k, v)| format!("{k}=\"{}\"", encode(v))).collect();
    parts.push(format!("oauth_signature=\"{}\"", encode(&sig)));
    format!("OAuth {}", parts.join(", "))
}

/// A fresh nonce: 16 random bytes, hex.
pub fn nonce() -> String {
    let mut b = [0u8; 16];
    // the system RNG does not fail in practice; a zero nonce would only be refused by X
    let _ = SystemRandom::new().fill(&mut b);
    hex::encode(b)
}

/// Percent-decoding (the inverse of [`encode`]); None for broken escapes or non-UTF-8.
pub fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The `oauth_*` fields of an `Authorization: OAuth ...` header (decoded), for checking a
/// signature the way X does (tests, and a mock of X's API).
pub fn parse_authorization(header: &str) -> Option<BTreeMap<String, String>> {
    let rest = header.strip_prefix("OAuth ")?;
    let mut out = BTreeMap::new();
    for part in rest.split(',') {
        let (k, v) = part.trim().split_once('=')?;
        out.insert(k.to_string(), decode(v.trim_matches('"'))?);
    }
    Some(out)
}

/// Recomputes the signature of a request from its header and query, as X would.
pub fn verify(c: &Credentials, method: &str, url: &str, query: &[(String, String)], header: &str) -> bool {
    let Some(h) = parse_authorization(header) else { return false };
    let Some(given) = h.get("oauth_signature") else { return false };
    if h.get("oauth_consumer_key") != Some(&c.consumer_key) || h.get("oauth_token") != Some(&c.token) {
        return false;
    }
    let mut all: Vec<(String, String)> = query.to_vec();
    all.extend(h.iter().filter(|(k, _)| k.as_str() != "oauth_signature").map(|(k, v)| (k.clone(), v.clone())));
    &sign(&signature_base(method, url, &all), &c.consumer_secret, &c.token_secret) == given
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(k: &str, v: &str) -> (String, String) {
        (k.to_string(), v.to_string())
    }

    /// X's documented example ("Creating a signature"), checked independently with Python's
    /// hmac before it was written down here.
    #[test]
    fn matches_the_documented_signature() {
        let params = vec![
            p("status", "Hello Ladies + Gentlemen, a signed OAuth request!"),
            p("include_entities", "true"),
            p("oauth_consumer_key", "xvz1evFS4wEEPTGEFPHBog"),
            p("oauth_nonce", "kYjzVBB8Y0ZFabxSWbWovY3uYSQ2pTgmZeNu2VS4cg"),
            p("oauth_signature_method", "HMAC-SHA1"),
            p("oauth_timestamp", "1318622958"),
            p("oauth_token", "370773112-GmHxMAgYyLbNEtIKZeRNFsMKPR9EyMZeS9weJAEb"),
            p("oauth_version", "1.0"),
        ];
        let base = signature_base("post", "https://api.twitter.com/1.1/statuses/update.json", &params);
        assert!(base.starts_with("POST&https%3A%2F%2Fapi.twitter.com%2F1.1%2Fstatuses%2Fupdate.json&include_entities%3Dtrue%26oauth_consumer_key"));
        assert!(base.ends_with("status%3DHello%2520Ladies%2520%252B%2520Gentlemen%252C%2520a%2520signed%2520OAuth%2520request%2521"));
        assert_eq!(sign(&base, "kAcSOqF21Fu85e7zjz7ZN2U4ZRhfV3WpwPAoE3Z7kBw", "LswwdoUaIvS8ltyTt5jkRh4J50vUPVVHtR2YPi5kE"), "hCtSmYh+iHYCEqBWrE7C7hYmtUk=");
    }

    #[test]
    fn the_header_carries_a_signature_that_verifies() {
        let c = Credentials {
            consumer_key: "xvz1evFS4wEEPTGEFPHBog".into(),
            consumer_secret: "kAcSOqF21Fu85e7zjz7ZN2U4ZRhfV3WpwPAoE3Z7kBw".into(),
            token: "370773112-GmHxMAgYyLbNEtIKZeRNFsMKPR9EyMZeS9weJAEb".into(),
            token_secret: "LswwdoUaIvS8ltyTt5jkRh4J50vUPVVHtR2YPi5kE".into(),
        };
        let query = vec![p("status", "Hello Ladies + Gentlemen, a signed OAuth request!"), p("include_entities", "true")];
        let h =
            authorization(&c, "POST", "https://api.twitter.com/1.1/statuses/update.json", &query, "kYjzVBB8Y0ZFabxSWbWovY3uYSQ2pTgmZeNu2VS4cg", 1_318_622_958);
        assert!(h.contains("oauth_signature=\"hCtSmYh%2BiHYCEqBWrE7C7hYmtUk%3D\""), "{h}");
        assert!(verify(&c, "POST", "https://api.twitter.com/1.1/statuses/update.json", &query, &h));
        assert!(!verify(&c, "GET", "https://api.twitter.com/1.1/statuses/update.json", &query, &h), "the method is signed");
        assert!(!verify(&c, "POST", "https://api.twitter.com/1.1/statuses/update.json", &[p("include_entities", "false")], &h), "the query is signed");
        assert!(!format!("{c:?}").contains("LswwdoU"), "secrets never print");
        assert_eq!(nonce().len(), 32);
        assert_ne!(nonce(), nonce());
    }

    #[test]
    fn encoding_follows_rfc_3986() {
        assert_eq!(encode("a-b.c_d~e"), "a-b.c_d~e");
        assert_eq!(encode("a b+c,d:é"), "a%20b%2Bc%2Cd%3A%C3%A9");
        assert_eq!(decode("a%20b%2Bc").as_deref(), Some("a b+c"));
    }
}
