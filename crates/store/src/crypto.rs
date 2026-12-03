//! Envelope encryption for agent keys (AES-256-GCM via ring).
//!
//! Each secret gets its own random 256-bit data key (DEK). The secret is sealed with the
//! DEK, and the DEK is sealed with the master key (KEK) from `PINMAKER_MASTER_KEY`. Both
//! seals bind associated data (wallet, agent address, role), so a sealed key copied onto
//! another row fails to open. Nothing here ever logs or formats key material.

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::{Zeroize, Zeroizing};

use crate::{Error, Result};

pub const MASTER_KEY_ENV: &str = "PINMAKER_MASTER_KEY";

/// A sealed secret as stored: `nonce || ciphertext || tag` for both layers.
#[derive(Clone, PartialEq, Eq)]
pub struct Sealed {
    pub kek_id: String,
    pub wrapped_dek: Vec<u8>,
    pub ciphertext: Vec<u8>,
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

fn aead_key(bytes: &[u8]) -> Result<LessSafeKey> {
    Ok(LessSafeKey::new(UnboundKey::new(&AES_256_GCM, bytes).map_err(|_| Error::Crypto("bad key length".into()))?))
}

fn seal_with(key: &LessSafeKey, rng: &SystemRandom, plain: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0u8; NONCE_LEN];
    rng.fill(&mut nonce).map_err(|_| Error::Crypto("rng failed".into()))?;
    let mut buf = plain.to_vec();
    key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad), &mut buf)
        .map_err(|_| Error::Crypto("seal failed".into()))?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&buf);
    buf.zeroize();
    Ok(out)
}

fn open_with(key: &LessSafeKey, sealed: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if sealed.len() < NONCE_LEN + AES_256_GCM.tag_len() {
        return Err(Error::Crypto("sealed value too short".into()));
    }
    let nonce: [u8; NONCE_LEN] = sealed[..NONCE_LEN].try_into().expect("nonce length");
    let mut buf = Zeroizing::new(sealed[NONCE_LEN..].to_vec());
    let n = key
        .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(aad), &mut buf)
        .map_err(|_| Error::Crypto("authentication failed (wrong key or tampered data)".into()))?
        .len();
    buf.truncate(n);
    Ok(buf)
}

impl MasterKey {
    /// 32 bytes; the id is a short fingerprint so rows record which key sealed them.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != 32 {
            return Err(Error::Crypto(format!("master key must be 32 bytes, got {}", bytes.len())));
        }
        let id = hex::encode(&digest(&SHA256, bytes).as_ref()[..4]);
        Ok(Self { id: format!("kek-{id}"), key: aead_key(bytes)?, rng: SystemRandom::new() })
    }

    /// `PINMAKER_MASTER_KEY`: 64 hex characters (generate with `openssl rand -hex 32`).
    pub fn from_hex(s: &str) -> Result<Self> {
        let mut bytes = Zeroizing::new(hex::decode(s.trim().trim_start_matches("0x")).map_err(|_| Error::Crypto("master key is not hex".into()))?);
        let k = Self::from_bytes(&bytes);
        bytes.zeroize();
        k
    }

    pub fn from_env() -> Result<Self> {
        let v = Zeroizing::new(std::env::var(MASTER_KEY_ENV).map_err(|_| Error::Crypto(format!("{MASTER_KEY_ENV} is not set")))?);
        Self::from_hex(&v)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn seal(&self, secret: &[u8], aad: &[u8]) -> Result<Sealed> {
        let mut dek = Zeroizing::new([0u8; 32]);
        self.rng.fill(dek.as_mut()).map_err(|_| Error::Crypto("rng failed".into()))?;
        let ciphertext = seal_with(&aead_key(dek.as_ref())?, &self.rng, secret, &[b"pinmaker/key/v1|", aad].concat())?;
        let wrapped_dek = seal_with(&self.key, &self.rng, dek.as_ref(), &[b"pinmaker/dek/v1|", aad].concat())?;
        Ok(Sealed { kek_id: self.id.clone(), wrapped_dek, ciphertext })
    }

    pub fn open(&self, s: &Sealed, aad: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if s.kek_id != self.id {
            return Err(Error::Crypto(format!("sealed with {}, this master key is {}", s.kek_id, self.id)));
        }
        let dek = open_with(&self.key, &s.wrapped_dek, &[b"pinmaker/dek/v1|", aad].concat())?;
        open_with(&aead_key(&dek)?, &s.ciphertext, &[b"pinmaker/key/v1|", aad].concat())
    }
}

/// Associated data that ties a sealed agent key to its row.
pub fn agent_aad(wallet: &str, agent: &str, role: &str) -> Vec<u8> {
    format!("{}|{}|{}", wallet.to_lowercase(), agent.to_lowercase(), role).into_bytes()
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    digest(&SHA256, data).as_ref().try_into().expect("sha256 is 32 bytes")
}

/// Random bytes from the OS (nonces, tokens).
pub fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    SystemRandom::new().fill(&mut b).map_err(|_| Error::Crypto("rng failed".into()))?;
    Ok(b)
}
