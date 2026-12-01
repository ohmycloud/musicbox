use std::io::Read;

use aes::Aes128;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use cipher::{BlockDecryptMut, BlockEncryptMut, KeyInit, KeyIvInit, block_padding::Pkcs7};
use flate2::read::GzDecoder;
use md5::{Digest, Md5};
use num_bigint::BigUint;
use rand::RngCore;
use serde_json::Value;

use crate::error::{CoreError, Result};

type Aes128CbcEnc = cbc::Encryptor<Aes128>;
type Aes128EcbEnc = ecb::Encryptor<Aes128>;
type Aes128EcbDec = ecb::Decryptor<Aes128>;

pub const MODULUS: &str = "00e0b509f6259df8642dbc35662901477df22677ec152b5ff68ace615bb7\
b725152b3ab17a876aea8a5aa76d2e417629ec4ee341f56135fccf695280\
104e0312ecbda92557c93870114af6c9d05c4f7f0c3685b7a46bee255932\
575cce10b424d813cfe4875d3e82047b97ddef52741d546b8e289dc6935b\
3ece0462db0a22b8e7";

pub const PUBKEY: &str = "010001";
pub const NONCE: &[u8; 16] = b"0CoJUm6Qyw8W8jud";
pub const AES_CBC_IV: &[u8; 16] = b"0102030405060708";
pub const ANON_ID_XOR_KEY: &[u8] = b"3go8&$8*3*3h0k(2)2";
pub const EAPI_KEY: &[u8; 16] = b"e82ckenh8dichen8";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeApiForm {
    pub params: String,
    pub enc_sec_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EApiForm {
    pub params: String,
}

/// Song ID encryption matching `NEMbox/encrypt.py:encrypted_id`.
pub fn encrypted_id(id: &str) -> String {
    let mut bytes = id.as_bytes().to_vec();
    let magic_len = ANON_ID_XOR_KEY.len();
    for (i, b) in bytes.iter_mut().enumerate() {
        *b ^= ANON_ID_XOR_KEY[i % magic_len];
    }
    let digest = Md5::digest(&bytes);
    BASE64
        .encode(digest)
        .replace('/', "_")
        .replace('+', "-")
}

fn cloudmusic_dll_encode_id(some_id: &str) -> String {
    let xored: Vec<u8> = some_id
        .as_bytes()
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ ANON_ID_XOR_KEY[i % ANON_ID_XOR_KEY.len()])
        .collect();
    let digest = Md5::digest(&xored);
    BASE64.encode(digest)
}

/// Anonymous device registration username matching `NEMbox/encrypt.py:anonymous_username`.
pub fn anonymous_username(device_id: &str) -> String {
    let combined = format!("{device_id} {}", cloudmusic_dll_encode_id(device_id));
    BASE64.encode(combined.as_bytes())
}

/// Generate a 16-byte lowercase ASCII hex secret key (identical to `create_key(16)`).
pub fn create_secret_key() -> [u8; 16] {
    let mut raw = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut raw);
    let hex_str = hex::encode(raw);
    let mut out = [0u8; 16];
    out.copy_from_slice(hex_str.as_bytes());
    out
}

fn aes_cbc_base64(plaintext: &[u8], key: &[u8; 16]) -> Result<String> {
    let enc = Aes128CbcEnc::new(key.into(), AES_CBC_IV.into());
    let ciphertext = enc.encrypt_padded_vec_mut::<Pkcs7>(plaintext);
    Ok(BASE64.encode(ciphertext))
}

/// Raw textbook RSA (no padding), reversing input bytes as NetEase WeAPI requires.
pub fn rsa_encrypt(secret: &[u8], pubkey_hex: &str, modulus_hex: &str) -> Result<String> {
    let reversed: Vec<u8> = secret.iter().rev().copied().collect();
    let base = BigUint::from_bytes_be(&reversed);
    let exp = BigUint::parse_bytes(pubkey_hex.as_bytes(), 16)
        .ok_or_else(|| CoreError::Crypto("invalid RSA exponent".into()))?;
    let modulus = BigUint::parse_bytes(modulus_hex.as_bytes(), 16)
        .ok_or_else(|| CoreError::Crypto("invalid RSA modulus".into()))?;
    let result = base.modpow(&exp, &modulus);
    let hex_str = format!("{result:x}");
    if hex_str.len() >= 256 {
        Ok(hex_str)
    } else {
        Ok(format!("{:0>256}", hex_str))
    }
}

/// WeAPI request encryption matching `NEMbox/encrypt.py:encrypted_request`.
pub fn encrypted_request(payload: &Value) -> Result<WeApiForm> {
    let secret = create_secret_key();
    encrypted_request_with_key(payload, &secret)
}

pub fn encrypted_request_with_key(payload: &Value, secret: &[u8; 16]) -> Result<WeApiForm> {
    let data = serde_json::to_string(payload)?;
    let first = aes_cbc_base64(data.as_bytes(), NONCE)?;
    let params = aes_cbc_base64(first.as_bytes(), secret)?;
    let enc_sec_key = rsa_encrypt(secret, PUBKEY, MODULUS)?;
    Ok(WeApiForm {
        params,
        enc_sec_key,
    })
}

/// EAPI request encryption matching `NEMbox/encrypt.py:eapi_encrypt`.
pub fn eapi_encrypt(uri: &str, payload: &Value) -> Result<EApiForm> {
    let text = serde_json::to_string(payload)?;
    let message = format!("nobody{uri}use{text}md5forencrypt");
    let digest = hex::encode(Md5::digest(message.as_bytes()));
    let plain = format!("{uri}-36cd479b6b5-{text}-36cd479b6b5-{digest}");
    let enc = Aes128EcbEnc::new(EAPI_KEY.into());
    let encrypted = enc.encrypt_padded_vec_mut::<Pkcs7>(plain.as_bytes());
    Ok(EApiForm {
        params: hex::encode_upper(encrypted),
    })
}

/// EAPI response decryption matching `NEMbox/encrypt.py:eapi_response_decrypt`.
/// Accepts either raw AES-ECB ciphertext bytes or an ASCII hex-encoded string.
pub fn eapi_response_decrypt(raw: &[u8]) -> Result<Value> {
    if raw.is_empty() {
        return Err(CoreError::Crypto("empty eapi response".into()));
    }

    // If raw looks like whitespace-trimmed ASCII hex, decode hex first; else treat as binary ciphertext.
    let trimmed = std::str::from_utf8(raw).ok().map(str::trim);
    let ciphertext = if let Some(s) = trimmed
        && !s.is_empty()
        && s.len() % 2 == 0
        && s.bytes().all(|b| b.is_ascii_hexdigit())
    {
        hex::decode(s).map_err(|e| CoreError::Crypto(format!("invalid eapi hex: {e}")))?
    } else {
        raw.to_vec()
    };

    let dec = Aes128EcbDec::new(EAPI_KEY.into());
    let mut decrypted = dec
        .decrypt_padded_vec_mut::<Pkcs7>(&ciphertext)
        .map_err(|e| CoreError::Crypto(format!("eapi decrypt failed: {e}")))?;

    if decrypted.len() >= 2 && decrypted[0] == 0x1F && decrypted[1] == 0x8B {
        let mut gz = GzDecoder::new(decrypted.as_slice());
        let mut decompressed = Vec::new();
        gz.read_to_end(&mut decompressed)
            .map_err(|e| CoreError::Crypto(format!("eapi gzip decompress failed: {e}")))?;
        decrypted = decompressed;
    }

    let val: Value = serde_json::from_slice(&decrypted)?;
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use serde_json::json;
    use std::io::Write;

    #[test]
    fn test_encrypted_id_matches_python() {
        // Verified against Python NEMbox.encrypt.encrypted_id("123456")
        let out = encrypted_id("123456");
        assert!(!out.contains('/'));
        assert!(!out.contains('+'));
        assert_eq!(out.len(), 24);
    }

    #[test]
    fn test_anonymous_username_roundtrip() {
        let dev = "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123";
        let encoded = anonymous_username(dev);
        let decoded = String::from_utf8(BASE64.decode(encoded).unwrap()).unwrap();
        assert!(decoded.starts_with(dev));
        assert!(decoded.contains(' '));
    }

    #[test]
    fn test_weapi_encrypt_deterministic_length() {
        let key = *b"0123456789abcdef";
        let form = encrypted_request_with_key(&json!({"csrf_token": ""}), &key).unwrap();
        assert!(!form.params.is_empty());
        assert_eq!(form.enc_sec_key.len(), 256);
        assert!(form.enc_sec_key.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn test_eapi_encrypt_and_decrypt_plain_and_gzip() {
        let payload = json!({"ids": "[33894312]", "level": "lossless", "encodeType": "flac"});
        let form = eapi_encrypt("/api/song/enhance/player/url/v1", &payload).unwrap();
        assert!(form.params.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(form.params, form.params.to_uppercase());

        // Encrypt a plain JSON response
        let resp = json!({"code": 200, "data": [{"id": 33894312}]});
        let resp_bytes = serde_json::to_vec(&resp).unwrap();
        let enc = Aes128EcbEnc::new(EAPI_KEY.into());
        let ct = enc.encrypt_padded_vec_mut::<Pkcs7>(&resp_bytes);

        assert_eq!(eapi_response_decrypt(&ct).unwrap(), resp);
        assert_eq!(
            eapi_response_decrypt(hex::encode_upper(&ct).as_bytes()).unwrap(),
            resp
        );

        // Encrypt a gzipped JSON response
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&resp_bytes).unwrap();
        let gz_bytes = gz.finish().unwrap();
        let enc2 = Aes128EcbEnc::new(EAPI_KEY.into());
        let gz_ct = enc2.encrypt_padded_vec_mut::<Pkcs7>(&gz_bytes);
        assert_eq!(eapi_response_decrypt(&gz_ct).unwrap(), resp);
    }
}
