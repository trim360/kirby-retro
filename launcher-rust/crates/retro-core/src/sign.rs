//! Signature Ed25519 du manifeste. La clé publique est compilée dans le launcher ;
//! la clé privée ne quitte jamais la machine de publication.

use crate::error::{Error, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::{Signature, VerifyingKey};

/// Clé publique (base64, 32 octets) : générée par `retro-publish keygen`.
pub const PUBLIC_KEY_B64: &str = include_str!("manifest_key.pub");

fn decode<const N: usize>(text: &str, what: &str) -> Result<[u8; N]> {
    let bytes = STANDARD.decode(text.trim()).map_err(|_| Error::Signature(format!("{what} illisible")))?;
    bytes.try_into().map_err(|_| Error::Signature(format!("{what} de taille inattendue")))
}

/// Vérifie `signature_b64` sur les octets exacts du manifeste.
pub fn verify_with(message: &[u8], signature_b64: &str, public_key_b64: &str) -> Result<()> {
    let key = VerifyingKey::from_bytes(&decode::<32>(public_key_b64, "clé publique")?).map_err(|e| Error::Signature(e.to_string()))?;
    let signature = Signature::from_bytes(&decode::<64>(signature_b64, "signature")?);
    key.verify_strict(message, &signature).map_err(|_| Error::Signature("le manifeste n'a pas été signé avec la clé de Retro".into()))
}

pub fn verify(message: &[u8], signature_b64: &str) -> Result<()> {
    verify_with(message, signature_b64, PUBLIC_KEY_B64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn keypair() -> (SigningKey, String) {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let public = STANDARD.encode(key.verifying_key().to_bytes());
        (key, public)
    }

    #[test]
    fn accepts_a_genuine_signature_and_rejects_tampering() {
        let (key, public) = keypair();
        let message = br#"{"schema":1}"#;
        let signature = STANDARD.encode(key.sign(message).to_bytes());
        verify_with(message, &signature, &public).unwrap();
        assert!(verify_with(br#"{"schema":2}"#, &signature, &public).is_err());
        let other = STANDARD.encode(SigningKey::from_bytes(&[9u8; 32]).verifying_key().to_bytes());
        assert!(verify_with(message, &signature, &other).is_err());
        assert!(verify_with(message, "not base64!!", &public).is_err());
        assert!(verify_with(message, "AAAA", &public).is_err());
    }
}
