//! ChaCha20-Poly1305 加密（AEAD）：key = SHA-256(domain || salt)，salt/nonce 随机并写入 config。

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use sha2::{Digest, Sha256};

const KEY_DOMAIN: &[u8] = b"WebWrap-rust/v1/key";
const AAD: &[u8] = b"WebWrap-rust/v1";

pub fn derive_key(salt: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(KEY_DOMAIN);
    h.update(salt);
    h.finalize().into()
}

pub fn encrypt(data: &[u8], key32: &[u8; 32], nonce12: &[u8; 12]) -> Result<Vec<u8>, String> {
    let cipher = ChaCha20Poly1305::new_from_slice(key32).map_err(|e| format!("密钥初始化失败: {e}"))?;
    cipher
        .encrypt(&Nonce::from(*nonce12), Payload { msg: data, aad: AAD })
        .map_err(|_| "加密失败".to_string())
}

pub fn decrypt(data: &[u8], key32: &[u8; 32], nonce12: &[u8; 12]) -> Result<Vec<u8>, String> {
    let cipher = ChaCha20Poly1305::new_from_slice(key32).map_err(|e| format!("密钥初始化失败: {e}"))?;
    cipher
        .decrypt(&Nonce::from(*nonce12), Payload { msg: data, aad: AAD })
        .map_err(|_| "解密失败（载荷损坏或被篡改）".to_string())
}

pub fn b64_encode(b: &[u8]) -> String {
    B64.encode(b)
}

pub fn b64_decode(s: &str) -> Result<Vec<u8>, String> {
    B64.decode(s).map_err(|e| format!("base64 解码失败: {e}"))
}

/// 按配置解密 zip 载荷（enc=false 时原样返回）
pub fn maybe_decrypt(zip: &[u8], cfg: &crate::payload::WrapConfig) -> Result<Vec<u8>, String> {
    if !cfg.enc {
        return Ok(zip.to_vec());
    }
    if cfg.salt.is_empty() || cfg.nonce.is_empty() {
        return Err("配置缺少 salt/nonce".into());
    }
    let salt = b64_decode(&cfg.salt)?;
    let nonce_raw = b64_decode(&cfg.nonce)?;
    if nonce_raw.len() != 12 {
        return Err("nonce 长度非法".into());
    }
    let key = derive_key(&salt);
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&nonce_raw);
    decrypt(zip, &key, &nonce)
}
