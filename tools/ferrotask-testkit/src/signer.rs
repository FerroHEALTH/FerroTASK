// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A publisher for test artefacts: an ML-DSA-65 key generated when the case
//! runs, the authentication a `published` artefact carries, and the keyring
//! that trusts the key.
//!
//! [`Signer::publish`] writes into an artefact's JSON form the digest of its
//! canonical form, a JWS signature over those bytes with a detached,
//! unencoded payload, and an approval of the digest (CDS 3.0.0 draft,
//! master12, Digests and signatures; PROC 2.0.0 draft, "Approval and
//! publication"). [`Signer::keyring`] trusts the key for the signer's
//! namespace.

use aws_lc_rs::error::Unspecified;
use aws_lc_rs::signature::{KeyPair as _, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ferrotask_cds::trust::{Keyring, MlDsa, TrustedKey};
use ferrotask_tp::canonical::{DigestAlgorithm, NotCanonicalisable, artefact_bytes};

/// The `kid` every test signer signs under.
pub const KID: &str = "ferrotask-test-key";

/// Why an artefact cannot be published.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SignError {
    /// The provider refused to generate the key or to sign.
    #[error("the ML-DSA provider refused")]
    Provider(#[source] Unspecified),
    /// The artefact has no canonical form.
    #[error("the artefact has no canonical form")]
    Canonical(#[source] NotCanonicalisable),
}

/// A signer namespace with its key.
pub struct Signer {
    namespace: String,
    pair: PqdsaKeyPair,
}

impl std::fmt::Debug for Signer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signer")
            .field("namespace", &self.namespace)
            .finish_non_exhaustive()
    }
}

impl Signer {
    /// A signer for `namespace` with a key generated now.
    ///
    /// # Errors
    ///
    /// [`SignError::Provider`] when the key cannot be generated.
    pub fn new(namespace: impl Into<String>) -> Result<Self, SignError> {
        Ok(Self {
            namespace: namespace.into(),
            pair: PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).map_err(SignError::Provider)?,
        })
    }

    /// Returns the keyring that trusts this signer's key for its namespace.
    #[must_use]
    pub fn keyring(&self) -> Keyring {
        Keyring::default().with_key(self.namespace.clone(), self.trusted())
    }

    /// Returns this signer's key as a keyring entry.
    #[must_use]
    pub fn trusted(&self) -> TrustedKey {
        TrustedKey::Jws {
            kid: KID.to_owned(),
            algorithm: MlDsa::MlDsa65,
            public: self.pair.public_key().as_ref().to_vec(),
        }
    }

    /// Returns the public key as the JSON Web Key of key type `AKP` a trust
    /// file holds (RFC 9964).
    #[must_use]
    pub fn jwk(&self) -> String {
        format!(
            r#"{{"kty":"AKP","alg":"ML-DSA-65","kid":"{KID}","pub":"{}"}}"#,
            URL_SAFE_NO_PAD.encode(self.pair.public_key().as_ref())
        )
    }

    /// Returns the JWS compact serialisation of a signature over
    /// `canonical`, its payload detached and unencoded (RFC 7515, RFC 7797).
    ///
    /// # Errors
    ///
    /// [`SignError::Provider`] when the provider refuses to sign.
    pub fn jws(&self, canonical: &[u8]) -> Result<String, SignError> {
        let header = URL_SAFE_NO_PAD.encode(format!(
            r#"{{"alg":"ML-DSA-65","kid":"{KID}","b64":false,"crit":["b64"]}}"#
        ));
        let mut input = header.as_bytes().to_vec();
        input.push(b'.');
        input.extend_from_slice(canonical);
        let mut raw = vec![0; ML_DSA_65_SIGNING.signature_len()];
        let length = self
            .pair
            .sign(&input, &mut raw)
            .map_err(SignError::Provider)?;
        raw.truncate(length);
        Ok(format!("{header}..{}", URL_SAFE_NO_PAD.encode(&raw)))
    }

    /// Writes into `artefact` the `authentication` a published artefact
    /// carries: the SHA-256 digest of its canonical form, this signer's
    /// signature over it and an approval of the digest.
    ///
    /// # Errors
    ///
    /// [`SignError::Canonical`] for a form that does not canonicalise and
    /// [`SignError::Provider`] when the provider refuses to sign.
    #[expect(
        clippy::disallowed_types,
        reason = "the artefact's JSON form is the wire seam its authentication is written into"
    )]
    pub fn publish(&self, artefact: &mut serde_json::Value) -> Result<(), SignError> {
        let canonical = artefact_bytes(artefact).map_err(SignError::Canonical)?;
        let digest = serde_json::json!({
            "_type": "CONTENT_DIGEST",
            "algorithm": "sha-256",
            "value": DigestAlgorithm::Sha256.hex(&canonical),
        });
        let stamp =
            serde_json::json!({"_type": "Iso8601_date_time", "value": "2027-01-01T00:00:00Z"});
        artefact["authentication"] = serde_json::json!({
            "_type": "ARTEFACT_AUTHENTICATION",
            "digest": digest,
            "signatures": [{
                "_type": "ARTEFACT_SIGNATURE",
                "format": "jws",
                "signer": self.namespace,
                "key_id": KID,
                "created": stamp,
                "value": self.jws(&canonical)?,
            }],
            "approvals": [{
                "_type": "ARTEFACT_APPROVAL",
                "approver": "example approver",
                "approved": stamp,
                "digest": digest,
            }],
        });
        Ok(())
    }
}
