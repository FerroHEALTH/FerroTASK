// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The keys a deployment trusts to sign modules, and signature checks.
//!
//! Keys are trusted by the namespace each signer publishes under (CDS 3.0.0
//! draft, master12, Digests and signatures), and a detached `openpgp` or
//! `jws` signature is verified over a module's canonical bytes.
//!
//! Which keys a deployment trusts is its configuration; a [`Keyring`] holds
//! them, and [`Keyring::verifies`] answers for one signature.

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
