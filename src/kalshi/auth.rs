use anyhow::{anyhow, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use ed25519_dalek::{Signer as _, SigningKey};
use pkcs1::DecodeRsaPrivateKey;
use pkcs8::DecodePrivateKey;
use rand::rngs::OsRng;
use rsa::pss::BlindedSigningKey;
use rsa::signature::{RandomizedSigner, SignatureEncoding};
use rsa::RsaPrivateKey;
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAlgorithm {
    Ed25519,
    RsaPssSha256,
}

impl KeyAlgorithm {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ed25519 => "Ed25519",
            Self::RsaPssSha256 => "RSA-PSS-SHA256",
        }
    }
}

#[derive(Clone)]
enum InnerKey {
    Ed25519(SigningKey),
    Rsa(RsaPrivateKey),
}

#[derive(Clone)]
pub struct Signer {
    pub key_id: String,
    pub algorithm: KeyAlgorithm,
    inner: InnerKey,
}

impl Signer {
    /// Auto-detects Ed25519 (PKCS#8) or RSA (PKCS#8 or PKCS#1) PEM private keys.
    pub fn from_pem(key_id: impl Into<String>, pem: &str) -> Result<Self> {
        let key_id = key_id.into().trim().to_string();
        if key_id.is_empty() {
            return Err(anyhow!("Kalshi API Key ID is required"));
        }
        let pem = pem.trim();
        if pem.is_empty() {
            return Err(anyhow!("Kalshi private key PEM is empty"));
        }

        // Try Ed25519 PKCS#8 first
        if let Ok(ed_key) = SigningKey::from_pkcs8_pem(pem) {
            return Ok(Self {
                key_id,
                algorithm: KeyAlgorithm::Ed25519,
                inner: InnerKey::Ed25519(ed_key),
            });
        }

        // Try RSA PKCS#8
        if let Ok(rsa_key) = RsaPrivateKey::from_pkcs8_pem(pem) {
            return Ok(Self {
                key_id,
                algorithm: KeyAlgorithm::RsaPssSha256,
                inner: InnerKey::Rsa(rsa_key),
            });
        }

        // Try RSA PKCS#1 ("BEGIN RSA PRIVATE KEY")
        if let Ok(rsa_key) = RsaPrivateKey::from_pkcs1_pem(pem) {
            return Ok(Self {
                key_id,
                algorithm: KeyAlgorithm::RsaPssSha256,
                inner: InnerKey::Rsa(rsa_key),
            });
        }

        Err(anyhow!(
            "Failed to parse Kalshi PEM private key as Ed25519 (PKCS#8) or RSA (PKCS#8/PKCS#1)"
        ))
    }

    /// Signs `{ts_ms}{METHOD}{path_without_query}` per Kalshi auth spec.
    pub fn sign(&self, method: &str, path_with_optional_query: &str, ts_ms: i64) -> Result<String> {
        let path_no_query = path_with_optional_query
            .split('?')
            .next()
            .unwrap_or(path_with_optional_query);
        let msg = format!("{}{}{}", ts_ms, method.to_uppercase(), path_no_query);
        let sig_bytes: Vec<u8> = match &self.inner {
            InnerKey::Ed25519(sk) => sk.sign(msg.as_bytes()).to_bytes().to_vec(),
            InnerKey::Rsa(rsa_key) => {
                let signing_key = BlindedSigningKey::<Sha256>::new(rsa_key.clone());
                let mut rng = OsRng;
                signing_key
                    .sign_with_rng(&mut rng, msg.as_bytes())
                    .to_bytes()
                    .to_vec()
            }
        };
        Ok(BASE64.encode(sig_bytes))
    }

    pub fn auth_headers(&self, method: &str, full_path: &str) -> Result<(String, String, String)> {
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let sig = self.sign(method, full_path, ts_ms)?;
        Ok((self.key_id.clone(), ts_ms.to_string(), sig))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier};
    use pkcs8::{EncodePrivateKey, LineEnding};
    use rsa::pss::VerifyingKey;

    #[test]
    fn ed25519_signing_verifies() {
        let sk = SigningKey::from_bytes(&[42u8; 32]);
        let vk = sk.verifying_key();
        let pem = sk.to_pkcs8_pem(LineEnding::LF).unwrap();

        let signer = Signer::from_pem("test-key-ed", pem.as_str()).unwrap();
        assert_eq!(signer.algorithm, KeyAlgorithm::Ed25519);

        let ts = 1730000000000i64;
        let sig_b64 = signer
            .sign("GET", "/trade-api/v2/margin/balance?compute_available_balance=true", ts)
            .unwrap();
        let sig_bytes = BASE64.decode(sig_b64).unwrap();
        let sig = Signature::from_slice(&sig_bytes).unwrap();
        vk.verify(
            format!("{}GET/trade-api/v2/margin/balance", ts).as_bytes(),
            &sig,
        )
        .unwrap();
    }

    #[test]
    fn rsa_pss_signing_verifies() {
        let mut rng = OsRng;
        let rsa_key = RsaPrivateKey::new(&mut rng, 2048).unwrap();
        let pub_key = rsa_key.to_public_key();
        let pem = rsa_key.to_pkcs8_pem(LineEnding::LF).unwrap();

        let signer = Signer::from_pem("test-key-rsa", pem.as_str()).unwrap();
        assert_eq!(signer.algorithm, KeyAlgorithm::RsaPssSha256);

        let ts = 1730000000001i64;
        let sig_b64 = signer
            .sign("POST", "/trade-api/v2/margin/orders", ts)
            .unwrap();
        let sig_bytes = BASE64.decode(sig_b64).unwrap();
        let vk = VerifyingKey::<Sha256>::new(pub_key);
        let sig = rsa::pss::Signature::try_from(sig_bytes.as_slice()).unwrap();
        vk.verify(
            format!("{}POST/trade-api/v2/margin/orders", ts).as_bytes(),
            &sig,
        )
        .unwrap();
    }
}
