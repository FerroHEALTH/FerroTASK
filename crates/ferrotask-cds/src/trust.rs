// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The keys a deployment trusts to sign modules, and signature checks.
//!
//! Keys are trusted by the namespace each signer publishes under (CDS 3.0.0
//! draft, master12, Digests and signatures), and a detached `openpgp` or
//! `jws` signature is verified over a module's canonical bytes.
//!
//! Which keys a deployment trusts is its configuration; a [`Keyring`] holds
//! them, [`TrustedKey::from_jwk`] reads an ML-DSA key from its JSON Web Key,
//! and [`Keyring::verifies`] answers for one signature.

use std::collections::BTreeMap;

use aws_lc_rs::signature::{ML_DSA_44, ML_DSA_65, ML_DSA_87, UnparsedPublicKey};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ferrohealth_openpgp_pq::certificate::Certificate;
use ferrohealth_openpgp_pq::signature::read_all;
use openehr_cds::draft::cds_3_0::module::artefact_signature::ArtefactSignature;
use openehr_cds::draft::cds_3_0::module::signature_format::SignatureFormat;

/// An ML-DSA parameter set a JWS signature may use (RFC 9964).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MlDsa {
    /// `ML-DSA-44`.
    MlDsa44,
    /// `ML-DSA-65`.
    MlDsa65,
    /// `ML-DSA-87`.
    MlDsa87,
}

impl MlDsa {
    /// Reads a JWS `alg` value, or `None` for any algorithm but the three of
    /// RFC 9964.
    #[must_use]
    pub fn from_alg(alg: &str) -> Option<Self> {
        match alg {
            "ML-DSA-44" => Some(Self::MlDsa44),
            "ML-DSA-65" => Some(Self::MlDsa65),
            "ML-DSA-87" => Some(Self::MlDsa87),
            _ => None,
        }
    }

    /// The length of a public key of the parameter set (FIPS 204, Table 2).
    #[must_use]
    pub const fn public_key_len(self) -> usize {
        match self {
            Self::MlDsa44 => 1312,
            Self::MlDsa65 => 1952,
            Self::MlDsa87 => 2592,
        }
    }
}

/// One key a deployment trusts.
#[derive(Debug, Clone)]
pub enum TrustedKey {
    /// An `OpenPGP` version 6 certificate; `key_id` is its fingerprint in
    /// hexadecimal.
    OpenPgp(Box<Certificate>),
    /// An ML-DSA public key for JWS, named by its `kid`.
    Jws {
        /// The JWS `kid`.
        kid: String,
        /// The one algorithm the key verifies under.
        algorithm: MlDsa,
        /// The raw public key.
        public: Vec<u8>,
    },
}

/// Why a JSON Web Key does not read as an ML-DSA public key.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum JwkError {
    /// The text is no JSON object with exactly the members an `AKP` public
    /// key has.
    #[error("the key is no JSON Web Key with `kty`, `alg`, `kid` and `pub`")]
    Json(#[source] serde_json::Error),
    /// The key carries its private part, which a trust file never holds.
    #[error("the key carries a private part (`priv`)")]
    PrivateKey,
    /// `kty` is not `AKP`.
    #[error("`kty` {0:?} is not `AKP`")]
    KeyType(String),
    /// `alg` names no ML-DSA parameter set.
    #[error("`alg` {0:?} is no ML-DSA algorithm")]
    Algorithm(String),
    /// `pub` is no unpadded base64url text.
    #[error("`pub` is no unpadded base64url text")]
    Encoding(#[source] base64::DecodeError),
    /// `pub` has the wrong length for its parameter set.
    #[error("`pub` holds {found} bytes, where {alg} has {expected}")]
    Length {
        /// The `alg`.
        alg: String,
        /// The public key length of the parameter set (FIPS 204, Table 2).
        expected: usize,
        /// The length found.
        found: usize,
    },
}

/// An `AKP` JSON Web Key as a trust file holds it (RFC 9964): the public part
/// only.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Jwk {
    kty: String,
    alg: String,
    kid: String,
    #[serde(rename = "pub")]
    public: String,
    #[serde(rename = "priv")]
    private: Option<serde::de::IgnoredAny>,
}

impl TrustedKey {
    /// Reads an ML-DSA public key from a JSON Web Key of key type `AKP`
    /// (RFC 9964): `{"kty": "AKP", "alg": "ML-DSA-65", "kid": ..., "pub": ...}`,
    /// `pub` the raw public key in unpadded base64url. The key verifies JWS
    /// signatures whose `kid` is the key's `kid`.
    ///
    /// # Errors
    ///
    /// Returns [`JwkError`] for text that is no such key, for a key that
    /// carries its private part, and for a public key of the wrong length.
    pub fn from_jwk(text: &str) -> Result<Self, JwkError> {
        let jwk: Jwk = serde_json::from_str(text).map_err(JwkError::Json)?;
        if jwk.private.is_some() {
            return Err(JwkError::PrivateKey);
        }
        if jwk.kty != "AKP" {
            return Err(JwkError::KeyType(jwk.kty));
        }
        let Some(algorithm) = MlDsa::from_alg(&jwk.alg) else {
            return Err(JwkError::Algorithm(jwk.alg));
        };
        let public = URL_SAFE_NO_PAD
            .decode(&jwk.public)
            .map_err(JwkError::Encoding)?;
        let expected = algorithm.public_key_len();
        if public.len() != expected {
            return Err(JwkError::Length {
                alg: jwk.alg,
                expected,
                found: public.len(),
            });
        }
        Ok(Self::Jws {
            kid: jwk.kid,
            algorithm,
            public,
        })
    }
}

/// The keys a deployment trusts, by signer namespace.
#[derive(Debug, Clone, Default)]
pub struct Keyring {
    keys: BTreeMap<String, Vec<TrustedKey>>,
}

impl Keyring {
    /// Returns a keyring that trusts no key.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Trusts `key` for modules signed under `namespace`.
    #[must_use]
    pub fn with_key(mut self, namespace: impl Into<String>, key: TrustedKey) -> Self {
        self.keys.entry(namespace.into()).or_default().push(key);
        self
    }

    /// Returns whether `signature` verifies over `canonical` under a key this
    /// keyring trusts for the signer's namespace (master12, Digests and
    /// signatures).
    #[must_use]
    pub fn verifies(&self, signature: &ArtefactSignature, canonical: &[u8]) -> bool {
        let Some(keys) = self.keys.get(&signature.signer) else {
            return false;
        };
        keys.iter().any(|key| match (key, &signature.format) {
            (TrustedKey::OpenPgp(certificate), SignatureFormat::Openpgp) => {
                openpgp_verifies(certificate, signature, canonical)
            }
            (
                TrustedKey::Jws {
                    kid,
                    algorithm,
                    public,
                },
                SignatureFormat::Jws,
            ) => {
                *kid == signature.key_id
                    && jws_verifies(*algorithm, public, &signature.value, canonical)
            }
            _ => false,
        })
    }
}

/// An `OpenPGP` v6 signature packet of type 0x00 over `canonical`, by the
/// certificate whose fingerprint `key_id` names (master12; RFC 9580).
fn openpgp_verifies(
    certificate: &Certificate,
    signature: &ArtefactSignature,
    canonical: &[u8],
) -> bool {
    if hex::encode(certificate.fingerprint().as_bytes()) != signature.key_id.to_ascii_lowercase() {
        return false;
    }
    let Ok(bytes) = STANDARD.decode(&signature.value) else {
        return false;
    };
    let Ok(packets) = read_all(&bytes) else {
        return false;
    };
    let [packet] = packets.as_slice() else {
        return false;
    };
    certificate
        .verify(&packet.signature, canonical)
        .is_ok_and(|verification| verification.mode() == ferrohealth_openpgp_pq::mode::Mode::Binary)
}

/// The protected header members a module's JWS signature is read for; any
/// other member is left unread.
#[derive(Debug, serde::Deserialize)]
struct Protected {
    alg: String,
    b64: Option<bool>,
    crit: Option<Vec<String>>,
}

/// A JWS compact serialisation with a detached, unencoded payload (RFC 7515,
/// RFC 7797): the header names an ML-DSA `alg` and `"b64": false` among its
/// critical parameters, and the signature covers the encoded header, `.` and
/// the canonical bytes.
fn jws_verifies(algorithm: MlDsa, public: &[u8], value: &str, canonical: &[u8]) -> bool {
    let mut parts = value.split('.');
    let (Some(header), Some(""), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Ok(header_json) = URL_SAFE_NO_PAD.decode(header) else {
        return false;
    };
    let Ok(protected) = serde_json::from_slice::<Protected>(&header_json) else {
        return false;
    };
    let alg_ok = MlDsa::from_alg(&protected.alg) == Some(algorithm);
    let unencoded =
        protected.b64 == Some(false) && protected.crit.as_deref() == Some(&["b64".to_owned()][..]);
    let Ok(signature) = URL_SAFE_NO_PAD.decode(signature) else {
        return false;
    };
    let mut input = header.as_bytes().to_vec();
    input.push(b'.');
    input.extend_from_slice(canonical);
    let parameters = match algorithm {
        MlDsa::MlDsa44 => &ML_DSA_44,
        MlDsa::MlDsa65 => &ML_DSA_65,
        MlDsa::MlDsa87 => &ML_DSA_87,
    };
    alg_ok
        && unencoded
        && UnparsedPublicKey::new(parameters, public)
            .verify(&input, &signature)
            .is_ok()
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::signature::{KeyPair as _, ML_DSA_44_SIGNING, ML_DSA_65_SIGNING, PqdsaKeyPair};
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    use super::{JwkError, MlDsa, TrustedKey};

    /// The public JWK of a key generated for the case.
    fn jwk(alg: &str, extra: &str) -> (String, Vec<u8>) {
        let pair = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).expect("a key");
        let public = pair.public_key().as_ref().to_vec();
        let text = format!(
            r#"{{"kty":"AKP","alg":"{alg}","kid":"case-key","pub":"{}"{extra}}}"#,
            URL_SAFE_NO_PAD.encode(&public)
        );
        (text, public)
    }

    #[test]
    fn an_akp_public_key_reads_with_its_kid_and_algorithm() {
        let (text, public) = jwk("ML-DSA-65", "");
        match TrustedKey::from_jwk(&text).expect("reads") {
            TrustedKey::Jws {
                kid,
                algorithm,
                public: read,
            } => {
                assert_eq!("case-key", kid);
                assert_eq!(MlDsa::MlDsa65, algorithm);
                assert_eq!(public, read);
            }
            TrustedKey::OpenPgp(_) => panic!("a JWS key"),
        }
    }

    #[test]
    fn a_key_with_its_private_part_is_refused() {
        let (text, _) = jwk("ML-DSA-65", r#","priv":"AAAA""#);
        assert!(matches!(
            TrustedKey::from_jwk(&text),
            Err(JwkError::PrivateKey)
        ));
    }

    #[test]
    fn another_member_is_refused() {
        let (text, _) = jwk("ML-DSA-65", r#","use":"sig""#);
        assert!(matches!(
            TrustedKey::from_jwk(&text),
            Err(JwkError::Json(_))
        ));
    }

    #[test]
    fn another_key_type_or_algorithm_is_refused() {
        let (text, _) = jwk("ML-DSA-65", "");
        let okp = text.replace(r#""kty":"AKP""#, r#""kty":"OKP""#);
        assert!(matches!(
            TrustedKey::from_jwk(&okp),
            Err(JwkError::KeyType(kty)) if kty == "OKP"
        ));
        let (text, _) = jwk("EdDSA", "");
        assert!(matches!(
            TrustedKey::from_jwk(&text),
            Err(JwkError::Algorithm(alg)) if alg == "EdDSA"
        ));
    }

    #[test]
    fn a_public_key_of_another_parameter_set_is_refused() {
        let (text, _) = jwk("ML-DSA-44", "");
        assert!(matches!(
            TrustedKey::from_jwk(&text),
            Err(JwkError::Length {
                expected: 1312,
                found: 1952,
                ..
            })
        ));
        let pair = PqdsaKeyPair::generate(&ML_DSA_44_SIGNING).expect("a key");
        assert_eq!(
            MlDsa::MlDsa44.public_key_len(),
            pair.public_key().as_ref().len()
        );
    }

    #[test]
    fn a_padded_public_key_is_refused() {
        let (text, _) = jwk("ML-DSA-65", "");
        let padded = text.replace(r#""}"#, r#"=="}"#);
        assert!(matches!(
            TrustedKey::from_jwk(&padded),
            Err(JwkError::Encoding(_))
        ));
    }
}
