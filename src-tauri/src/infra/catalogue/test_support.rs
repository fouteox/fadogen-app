//! A signer of catalogues for the tests that serve their own.

use std::path::Path;

use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};
use russh::keys::ssh_key::{HashAlg, LineEnding, PrivateKey};

use super::{Catalogues, SCOPE};

/// The publication of catalogues, with a key drawn for the test.
#[derive(Clone)]
pub(crate) struct Publisher {
    key: PrivateKey,
}

impl Default for Publisher {
    fn default() -> Self {
        let mut seed = [0u8; 32];
        seed[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        seed[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        let key = KeypairData::from(Ed25519Keypair::from_seed(&seed));
        Self {
            key: PrivateKey::new(key, "").expect("a key"),
        }
    }
}

impl Publisher {
    /// The document that holds `catalogue` as `metadata-{name}.json`.
    pub(crate) fn seal(&self, name: &str, issued: u64, catalogue: &serde_json::Value) -> Vec<u8> {
        self.sign(
            SCOPE,
            &serde_json::json!({
                "name": format!("metadata-{name}.json"),
                "issued": issued,
                "catalogue": catalogue,
            })
            .to_string(),
        )
    }

    /// The document that holds `content`, signed for `scope`.
    pub(crate) fn sign(&self, scope: &str, content: &str) -> Vec<u8> {
        let signature = self
            .key
            .sign(scope, HashAlg::Sha512, content.as_bytes())
            .and_then(|signature| signature.to_pem(LineEnding::LF))
            .expect("a signature");
        serde_json::json!({ "signed": content, "signature": signature })
            .to_string()
            .into_bytes()
    }

    /// The catalogues of `base_url` this key signs, their dates kept below `root`.
    pub(crate) fn catalogues(&self, base_url: &str, root: &Path) -> Catalogues {
        Catalogues {
            base_url: base_url.to_string(),
            signers: vec![self.key.public_key().clone()],
            accepted: root.join("catalogues"),
        }
    }
}
