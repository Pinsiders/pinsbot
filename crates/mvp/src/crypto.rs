//! Envelope encryption for the agent keys this server holds (AES-256-GCM via ring), from the
//! earlier codebase's store.
//!
//! - Each secret gets its own random 256-bit data key (DEK). The secret is sealed with the
//!   DEK, and the DEK is sealed with the master key (KEK) from `MVP_MASTER_KEY`.
//! - Both seals bind associated data (wallet, agent address, role), so a sealed key copied
//!   onto another user fails to open.
//! - Nothing here ever logs or formats key material; buffers holding it are zeroized.

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

/// A sealed secret as stored: `nonce || ciphertext || tag` for both layers, hex in JSON.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sealed {
    pub kek_id: String,
    #[serde(with = "hex_bytes")]
    pub wrapped_dek: Vec<u8>,
    #[serde(with = "hex_bytes")]
    pub ciphertext: Vec<u8>,
}

mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        hex::decode(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

impl std::fmt::Debug for Sealed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sealed").field("kek_id", &self.kek_id).field("bytes", &(self.wrapped_dek.len() + self.ciphertext.len())).finish()
    }
}

pub struct MasterKey {
    id: String,
    key: LessSafeKey,
    rng: SystemRandom,
}

impl std::fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MasterKey").field("id", &self.id).finish_non_exhaustive()
    }
}

fn aead_key(bytes: &[u8]) -> Result<LessSafeKey, String> {
    Ok(LessSafeKey::new(UnboundKey::new(&AES_256_GCM, bytes).map_err(|_| "bad key length".to_string())?))
}

fn seal_with(key: &LessSafeKey, rng: &SystemRandom, plain: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
    let mut nonce = [0u8; NONCE_LEN];
    rng.fill(&mut nonce).map_err(|_| "rng failed".to_string())?;
    let mut buf = Zeroizing::new(plain.to_vec());
    key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad), &mut *buf).map_err(|_| "seal failed".to_string())?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&buf);
    Ok(out)
}

fn open_with(key: &LessSafeKey, sealed: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    if sealed.len() < NONCE_LEN + AES_256_GCM.tag_len() {
        return Err("sealed value too short".into());
    }
    let nonce: [u8; NONCE_LEN] = sealed[..NONCE_LEN].try_into().map_err(|_| "bad nonce".to_string())?;
    let mut buf = Zeroizing::new(sealed[NONCE_LEN..].to_vec());
    let n = key
        .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(aad), &mut buf)
        .map_err(|_| "authentication failed (wrong key or tampered data)".to_string())?
        .len();
    buf.truncate(n);
    Ok(buf)
}

impl MasterKey {
    /// 32 bytes; the id is a short fingerprint so records show which key sealed them.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() != 32 {
            return Err(format!("the master key must be 32 bytes, got {}", bytes.len()));
        }
        let id = hex::encode(&digest(&SHA256, bytes).as_ref()[..4]);
        Ok(Self { id: format!("kek-{id}"), key: aead_key(bytes)?, rng: SystemRandom::new() })
    }

    /// 64 hex characters (generate with `openssl rand -hex 32`).
    pub fn from_hex(s: &str) -> Result<Self, String> {
        let bytes = Zeroizing::new(hex::decode(s.trim().trim_start_matches("0x")).map_err(|_| "the master key is not hex".to_string())?);
        Self::from_bytes(&bytes)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn seal(&self, secret: &[u8], aad: &[u8]) -> Result<Sealed, String> {
        let mut dek = Zeroizing::new([0u8; 32]);
        self.rng.fill(dek.as_mut()).map_err(|_| "rng failed".to_string())?;
        let ciphertext = seal_with(&aead_key(dek.as_ref())?, &self.rng, secret, &[b"pinmaker/key/v1|", aad].concat())?;
        let wrapped_dek = seal_with(&self.key, &self.rng, dek.as_ref(), &[b"pinmaker/dek/v1|", aad].concat())?;
        dek.zeroize();
        Ok(Sealed { kek_id: self.id.clone(), wrapped_dek, ciphertext })
    }

    pub fn open(&self, s: &Sealed, aad: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
        if s.kek_id != self.id {
            return Err(format!("sealed with {}, this master key is {}", s.kek_id, self.id));
        }
        let dek = open_with(&self.key, &s.wrapped_dek, &[b"pinmaker/dek/v1|", aad].concat())?;
        open_with(&aead_key(&dek)?, &s.ciphertext, &[b"pinmaker/key/v1|", aad].concat())
    }
}

/// Associated data that ties a sealed agent key to its user and address.
pub fn agent_aad(wallet: &str, agent: &str, role: &str) -> Vec<u8> {
    format!("{}|{}|{}", wallet.to_lowercase(), agent.to_lowercase(), role).into_bytes()
}

/// Random bytes from the OS (nonces, codes, session secrets).
pub fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0u8; N];
    SystemRandom::new().fill(&mut b).map_err(|_| "rng failed".to_string())?;
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(b: u8) -> MasterKey {
        MasterKey::from_bytes(&[b; 32]).unwrap()
    }

    #[test]
    fn seals_open_only_with_the_same_key_and_row() {
        let k = key(7);
        let aad = agent_aad("0xAbc", "0xDef", "trading");
        let s = k.seal(b"secret key bytes", &aad).unwrap();
        assert_eq!(k.open(&s, &aad).unwrap().as_slice(), b"secret key bytes");
        assert_eq!(k.open(&s, &agent_aad("0xabc", "0xdef", "trading")).unwrap().as_slice(), b"secret key bytes", "addresses compare lowercase");
        assert!(k.open(&s, &agent_aad("0xabc", "0xdef", "safety")).is_err(), "another role");
        assert!(k.open(&s, &agent_aad("0xabd", "0xdef", "trading")).is_err(), "another wallet");
        assert!(key(8).open(&s, &aad).is_err(), "another master key");
        let mut t = s.clone();
        t.ciphertext[20] ^= 1;
        assert!(k.open(&t, &aad).is_err(), "tampered");
        assert!(!format!("{s:?}").contains(&hex::encode(&s.ciphertext)), "debug output never shows the bytes");
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Sealed>(&json).unwrap(), s);
    }

    #[test]
    fn master_keys_are_exactly_32_bytes_of_hex() {
        assert!(MasterKey::from_hex(&"ab".repeat(32)).is_ok());
        assert!(MasterKey::from_hex(&"ab".repeat(31)).is_err());
        assert!(MasterKey::from_hex("not hex").is_err());
        assert_ne!(key(1).id(), key(2).id());
    }
}
