// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Throwaway TLS material for the container harness: a certificate
//! authority per run, a server certificate it signs for the names a client
//! verifies, and a second authority that signs nothing.
//!
//! The keys are generated in memory when a harness starts, so no key is ever
//! committed, and the authority's key is dropped once the server certificate
//! is signed.
//!
//! No specification governs the harness: our own design, after FerroPIX's.

use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose,
};

/// The certificates and the key one TLS-only PostgreSQL is started with.
#[derive(Clone)]
pub struct TlsMaterial {
    /// The PEM certificate of the authority that signed the server's.
    ca: String,
    /// The PEM certificate of an authority that signed nothing.
    stranger: String,
    /// The PEM server certificate.
    server_certificate: String,
    /// The PEM PKCS#8 server key.
    server_key: String,
}

impl std::fmt::Debug for TlsMaterial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsMaterial").finish_non_exhaustive()
    }
}

impl TlsMaterial {
    /// Generates an authority, a server certificate it signs for `names`
    /// (DNS names, or IP addresses in their text form), and an unrelated
    /// authority.
    ///
    /// # Errors
    ///
    /// Returns the [`rcgen::Error`] of a key or certificate that cannot be
    /// made, a name that is neither a DNS name nor an IP address among them.
    pub fn generate(names: &[&str]) -> Result<Self, rcgen::Error> {
        let authority = authority("FerroTASK test authority")?;
        let stranger = authority_certificate("FerroTASK test stranger")?;
        let mut params = CertificateParams::new(
            names
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>(),
        )?;
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params
            .distinguished_name
            .push(DnType::CommonName, "FerroTASK test server");
        let key = KeyPair::generate()?;
        let certificate = params.signed_by(&key, &authority)?;
        Ok(Self {
            ca: authority.pem(),
            stranger,
            server_certificate: certificate.pem(),
            server_key: key.serialize_pem(),
        })
    }

    /// Returns the PEM certificate of the authority the server certificate
    /// chains to, the `sslrootcert` a verifying client names.
    #[must_use]
    pub fn ca(&self) -> &str {
        &self.ca
    }

    /// Returns the PEM certificate of an authority that signed nothing the
    /// server presents, for a test that expects verification to fail.
    #[must_use]
    pub fn stranger_ca(&self) -> &str {
        &self.stranger
    }

    /// Returns the PEM server certificate.
    #[must_use]
    pub fn server_certificate(&self) -> &str {
        &self.server_certificate
    }

    /// Returns the PEM server key.
    #[must_use]
    pub fn server_key(&self) -> &str {
        &self.server_key
    }
}

/// Returns a self-signed authority named `name`, able to sign.
fn authority(name: &str) -> Result<CertifiedIssuer<'static, KeyPair>, rcgen::Error> {
    let mut params = CertificateParams::new(Vec::<String>::new())?;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    params.distinguished_name.push(DnType::CommonName, name);
    CertifiedIssuer::self_signed(params, KeyPair::generate()?)
}

/// Returns the PEM certificate of a self-signed authority named `name`,
/// whose key is dropped.
fn authority_certificate(name: &str) -> Result<String, rcgen::Error> {
    authority(name).map(|issuer| issuer.pem())
}

#[cfg(test)]
mod tests {
    use super::TlsMaterial;

    #[test]
    fn the_material_is_pem() {
        let material = TlsMaterial::generate(&["localhost", "127.0.0.1"]).unwrap();
        for (what, pem) in [
            ("authority", material.ca()),
            ("stranger", material.stranger_ca()),
            ("server certificate", material.server_certificate()),
        ] {
            assert!(
                pem.starts_with("-----BEGIN CERTIFICATE-----"),
                "the {what} is a PEM certificate"
            );
        }
        assert!(
            material
                .server_key()
                .starts_with("-----BEGIN PRIVATE KEY-----"),
            "the server key is PEM PKCS#8"
        );
        assert_ne!(
            material.ca(),
            material.stranger_ca(),
            "the stranger is another authority"
        );
    }

    #[test]
    fn the_debug_form_carries_no_key() {
        let material = TlsMaterial::generate(&["localhost"]).unwrap();
        let rendered = format!("{material:?}");
        assert!(!rendered.contains("PRIVATE KEY"), "{rendered}");
    }
}
