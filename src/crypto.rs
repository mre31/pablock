//! Argon2id key derivation + XChaCha20-Poly1305 envelope encryption.

use argon2::{Algorithm, Argon2, Params};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit, OsRng, Payload as AeadPayload, rand_core::RngCore};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::{Error, Result};

pub const FORMAT: &str = "pablock-vault";
pub const VERSION: u32 = 1;
pub const CIPHER: &str = "xchacha20poly1305";
pub const KDF_ALG: &str = "argon2id";
pub const AAD: &[u8] = b"pablock-vault-v1";
pub const SALT_LEN: usize = 16;
pub const NONCE_LEN: usize = 24;
pub const KEY_LEN: usize = 32;

/// A derived 32-byte key, wiped from memory on drop.
pub type Key = Zeroizing<[u8; KEY_LEN]>;

/// Argon2id parameters, stored in the vault file so it stays self-describing.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct KdfParams {
    pub alg: String,
    /// base64 salt (16 bytes)
    pub salt: String,
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

impl KdfParams {
    /// Fresh parameters with a random salt. `PABLOCK_KDF_FAST=1` (tests only)
    /// selects cheap parameters.
    pub fn generate() -> KdfParams {
        let mut salt = [0u8; SALT_LEN];
        OsRng.fill_bytes(&mut salt);
        let fast = std::env::var("PABLOCK_KDF_FAST").is_ok_and(|v| v == "1");
        let (m_kib, t) = if fast { (1024, 1) } else { (65536, 3) };
        KdfParams { alg: KDF_ALG.into(), salt: B64.encode(salt), m_kib, t, p: 1 }
    }

    /// Derive the key for `password` with these parameters.
    pub fn derive(&self, password: &str) -> Result<Key> {
        if self.alg != KDF_ALG {
            return Err(Error::Corrupt(format!("unsupported kdf {}", self.alg)));
        }
        let salt = B64
            .decode(&self.salt)
            .map_err(|_| Error::Corrupt("bad salt encoding".into()))?;
        if salt.len() < 8 {
            return Err(Error::Corrupt("salt too short".into()));
        }
        let params = Params::new(self.m_kib, self.t, self.p, Some(KEY_LEN))
            .map_err(|e| Error::Corrupt(format!("bad kdf params: {e}")))?;
        let argon = Argon2::new(Algorithm::Argon2id, argon2::Version::V0x13, params);
        let mut key: Key = Zeroizing::new([0u8; KEY_LEN]);
        argon
            .hash_password_into(password.as_bytes(), &salt, key.as_mut())
            .map_err(|e| Error::Corrupt(format!("key derivation failed: {e}")))?;
        Ok(key)
    }
}

/// The outer (unencrypted) JSON document written to disk.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Envelope {
    pub format: String,
    pub version: u32,
    pub kdf: KdfParams,
    pub cipher: String,
    pub nonce: String,
    pub ct: String,
}

impl Envelope {
    pub fn parse(bytes: &[u8]) -> Result<Envelope> {
        let env: Envelope = serde_json::from_slice(bytes)
            .map_err(|e| Error::Corrupt(format!("unreadable vault file: {e}")))?;
        if env.format != FORMAT {
            return Err(Error::Corrupt(format!("not a pablock vault (format {:?})", env.format)));
        }
        if env.version != VERSION {
            return Err(Error::Corrupt(format!("unsupported vault version {}", env.version)));
        }
        if env.cipher != CIPHER {
            return Err(Error::Corrupt(format!("unsupported cipher {}", env.cipher)));
        }
        Ok(env)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = serde_json::to_vec_pretty(self).expect("envelope serializes");
        v.push(b'\n');
        v
    }
}

/// Encrypt `plaintext` with a fresh random nonce.
pub fn seal(key: &Key, kdf: &KdfParams, plaintext: &[u8]) -> Result<Envelope> {
    let cipher = XChaCha20Poly1305::new(key.as_ref().into());
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    let ct = cipher
        .encrypt(XNonce::from_slice(&nonce), AeadPayload { msg: plaintext, aad: AAD })
        .map_err(|_| Error::Corrupt("encryption failed".into()))?;
    Ok(Envelope {
        format: FORMAT.into(),
        version: VERSION,
        kdf: kdf.clone(),
        cipher: CIPHER.into(),
        nonce: B64.encode(nonce),
        ct: B64.encode(ct),
    })
}

/// Decrypt an envelope. Any authentication failure is reported as
/// [`Error::BadPassword`] (wrong key and tampering are indistinguishable).
pub fn open(key: &Key, env: &Envelope) -> Result<Zeroizing<Vec<u8>>> {
    let nonce = B64
        .decode(&env.nonce)
        .map_err(|_| Error::Corrupt("bad nonce encoding".into()))?;
    if nonce.len() != NONCE_LEN {
        return Err(Error::Corrupt("bad nonce length".into()));
    }
    let ct = B64.decode(&env.ct).map_err(|_| Error::Corrupt("bad ciphertext encoding".into()))?;
    let cipher = XChaCha20Poly1305::new(key.as_ref().into());
    let pt = cipher
        .decrypt(XNonce::from_slice(&nonce), AeadPayload { msg: &ct, aad: AAD })
        .map_err(|_| Error::BadPassword)?;
    Ok(Zeroizing::new(pt))
}
