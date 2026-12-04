//! Wallet sign-in (EIP-4361, "Sign-In with Ethereum") and stateless session tokens, from the
//! earlier codebase's API.
//!
//! The browser asks for a nonce, the wallet signs a SIWE message with `personal_sign`, and the
//! server checks the domain, the nonce (once, fresh), the times and the signature. The session
//! token is `wallet.expiry.hmac` under a server secret, sent back as an HttpOnly cookie.

use alloy_primitives::{Address, Signature};
use ring::hmac;

use crate::mentions::parse_time;

pub const NONCE_MAX_AGE_MS: i64 = 600_000;
pub const TOKEN_TTL_MS: i64 = 12 * 3_600_000;
pub const CLOCK_SKEW_MS: i64 = 300_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiweMessage {
    pub domain: String,
    pub address: String,
    pub uri: String,
    pub version: String,
    pub chain_id: u64,
    pub nonce: String,
    pub issued_at_ms: i64,
    pub expiration_ms: Option<i64>,
    pub not_before_ms: Option<i64>,
}

const HEADER: &str = " wants you to sign in with your Ethereum account:";

fn time_ms(s: &str) -> Result<i64, String> {
    parse_time(s.trim()).map(|secs| secs * 1000).ok_or_else(|| format!("bad timestamp {s:?} (use UTC, as toISOString writes it)"))
}

pub fn parse(msg: &str) -> Result<SiweMessage, String> {
    let mut lines = msg.lines();
    let first = lines.next().ok_or("empty message")?;
    let domain = first.strip_suffix(HEADER).ok_or("not a sign-in message")?;
    // EIP-4361 allows an optional scheme before the domain
    let domain = domain.split_once("://").map_or(domain, |(_, d)| d).to_string();
    let address = lines.next().ok_or("missing address")?.trim().to_string();
    let field = |key: &str| msg.lines().find_map(|l| l.strip_prefix(key).map(|v| v.trim().to_string()));
    let uri = field("URI: ").ok_or("missing URI")?;
    let version = field("Version: ").ok_or("missing Version")?;
    let chain_id = field("Chain ID: ").ok_or("missing Chain ID")?.parse().map_err(|_| "bad Chain ID")?;
    let nonce = field("Nonce: ").ok_or("missing Nonce")?;
    let issued_at_ms = time_ms(&field("Issued At: ").ok_or("missing Issued At")?)?;
    let expiration_ms = field("Expiration Time: ").map(|s| time_ms(&s)).transpose()?;
    let not_before_ms = field("Not Before: ").map(|s| time_ms(&s)).transpose()?;
    Ok(SiweMessage { domain, address, uri, version, chain_id, nonce, issued_at_ms, expiration_ms, not_before_ms })
}

/// Everything except the nonce (which the caller consumes). Returns the signer, lowercase.
pub fn verify(msg: &str, signature_hex: &str, expected_domain: &str, now_ms: i64) -> Result<(String, SiweMessage), String> {
    let m = parse(msg)?;
    if m.domain != expected_domain {
        return Err(format!("the message is for {:?}, this site is {expected_domain:?}", m.domain));
    }
    if m.version != "1" {
        return Err("unsupported SIWE version".into());
    }
    // the URI must be this site too, so a message signed for another page is never accepted
    let uri_host = m.uri.strip_prefix("https://").or_else(|| m.uri.strip_prefix("http://")).map(|r| r.split(['/', '?', '#']).next().unwrap_or(""));
    if uri_host != Some(expected_domain) {
        return Err(format!("the message's URI {:?} is not this site", m.uri));
    }
    if m.issued_at_ms > now_ms + CLOCK_SKEW_MS || now_ms - m.issued_at_ms > NONCE_MAX_AGE_MS {
        return Err("the message is too old or from the future".into());
    }
    if m.expiration_ms.is_some_and(|e| e <= now_ms) {
        return Err("the message has expired".into());
    }
    if m.not_before_ms.is_some_and(|t| t > now_ms + CLOCK_SKEW_MS) {
        return Err("the message is not valid yet".into());
    }
    let claimed: Address = m.address.parse().map_err(|_| "bad address in the message")?;
    let raw = hex::decode(signature_hex.trim().trim_start_matches("0x")).map_err(|_| "the signature is not hex")?;
    let sig = Signature::from_raw(&raw).map_err(|e| format!("bad signature: {e}"))?;
    let signer = sig.recover_address_from_msg(msg.as_bytes()).map_err(|e| format!("cannot recover the signer: {e}"))?;
    if signer != claimed {
        return Err("the signature does not match the address".into());
    }
    Ok((format!("{signer:#x}"), m))
}

pub struct TokenKey(hmac::Key);

impl TokenKey {
    pub fn new(secret: &[u8]) -> Self {
        Self(hmac::Key::new(hmac::HMAC_SHA256, secret))
    }

    pub fn issue(&self, wallet: &str, expires_ms: i64) -> String {
        let body = format!("{wallet}.{expires_ms}");
        format!("{body}.{}", hex::encode(hmac::sign(&self.0, body.as_bytes()).as_ref()))
    }

    /// The wallet, if the token is ours and not expired.
    pub fn verify(&self, token: &str, now_ms: i64) -> Option<String> {
        let (body, mac) = token.rsplit_once('.')?;
        let (wallet, exp) = body.split_once('.')?;
        hmac::verify(&self.0, body.as_bytes(), &hex::decode(mac).ok()?).ok()?;
        (exp.parse::<i64>().ok()? > now_ms).then(|| wallet.to_string())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use alloy_signer::SignerSync;
    use alloy_signer_local::PrivateKeySigner;

    pub fn message(domain: &str, address: &str, nonce: &str, issued: &str) -> String {
        format!(
            "{domain} wants you to sign in with your Ethereum account:\n{address}\n\nSign in to PINS.\n\nURI: http://{domain}\nVersion: 1\nChain ID: 1\nNonce: {nonce}\nIssued At: {issued}"
        )
    }

    #[test]
    fn parses_the_standard_layout() {
        let m = parse(&message("localhost:8080", "0x70997970C51812dc3A010C7d01b50e0d17dc79C8", "abc123", "2026-11-24T15:00:00.000Z")).unwrap();
        assert_eq!((m.domain.as_str(), m.chain_id, m.nonce.as_str()), ("localhost:8080", 1, "abc123"));
        assert_eq!(m.issued_at_ms, 1_795_532_400_000);
        assert!(parse("hello").is_err());
    }

    #[test]
    fn a_signed_message_verifies_only_for_its_domain_signer_and_time() {
        let key = PrivateKeySigner::random();
        let addr = format!("{:#x}", key.address());
        let now = 1_795_532_400_000;
        let msg = message("pin.example", &addr, "n1", "2026-11-24T15:00:00.000Z");
        let sig = hex::encode(key.sign_message_sync(msg.as_bytes()).unwrap().as_bytes());
        assert_eq!(verify(&msg, &sig, "pin.example", now).unwrap().0, addr);
        assert!(verify(&msg, &sig, "evil.example", now).is_err(), "another site's message");
        assert!(verify(&msg, &sig, "pin.example", now + NONCE_MAX_AGE_MS + 1).is_err(), "too old");
        let other = PrivateKeySigner::random();
        let forged = hex::encode(other.sign_message_sync(msg.as_bytes()).unwrap().as_bytes());
        assert!(verify(&msg, &forged, "pin.example", now).is_err(), "signed by someone else");
        let elsewhere = msg.replace("URI: http://pin.example", "URI: https://evil.example/login");
        let sig = hex::encode(key.sign_message_sync(elsewhere.as_bytes()).unwrap().as_bytes());
        assert!(verify(&elsewhere, &sig, "pin.example", now).unwrap_err().contains("not this site"), "the URI must be this site too");
        let https = msg.replace("URI: http://pin.example", "URI: https://pin.example/");
        let sig = hex::encode(key.sign_message_sync(https.as_bytes()).unwrap().as_bytes());
        assert!(verify(&https, &sig, "pin.example", now).is_ok());
    }

    #[test]
    fn tokens_are_bound_to_wallet_and_expiry() {
        let k = TokenKey::new(b"secret");
        let t = k.issue("0xabc", 2_000);
        assert_eq!(k.verify(&t, 1_000).as_deref(), Some("0xabc"));
        assert_eq!(k.verify(&t, 2_000), None, "expired");
        assert_eq!(k.verify(&t.replace("0xabc", "0xabd"), 1_000), None, "edited wallet");
        assert_eq!(k.verify(&t.replace(".2000.", ".9999."), 1_000), None, "edited expiry");
        assert_eq!(TokenKey::new(b"other").verify(&t, 1_000), None);
        assert_eq!(k.verify("garbage", 0), None);
    }
}
