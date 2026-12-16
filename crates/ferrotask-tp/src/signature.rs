// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The signature check a published artefact meets, as a port.
//!
//! A detached signature is verified over an artefact's canonical bytes
//! under a key the deployment trusts for the signer's namespace (CDS 3.0.0
//! draft, master12, Digests and signatures; PROC 2.0.0 draft, "Approval and
//! publication"). The loader asks [`SignatureCheck`] and reports the
//! [`SignatureFault`] it answers; the keys and the cryptography live behind
//! the port, so the definition model carries no signature algorithm.

use openehr_cds::draft::cds_3_0::module::artefact_signature::ArtefactSignature;

/// The first of master12's three signature checks a signature fails, each
/// with its load code (master13, Load refusals).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SignatureFault {
    /// `L-SIGNATURE-SIGNER`: the deployment trusts no key of the
    /// signature's format for its signer namespace and `key_id`.
    Signer,
    /// `L-SIGNATURE-FORM`: the value is no signature of its format under an
    /// algorithm the trusted key admits.
    Form,
    /// `L-SIGNATURE`: a well-formed signature by a trusted key that does not
    /// verify over the canonical bytes, so made over another digest.
    Digest,
}

impl SignatureFault {
    /// Returns the load code as master13 writes it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Signer => "L-SIGNATURE-SIGNER",
            Self::Form => "L-SIGNATURE-FORM",
            Self::Digest => "L-SIGNATURE",
        }
    }
}

impl std::fmt::Display for SignatureFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Signer => "no trusted key of its signer and key id",
            Self::Form => "the value is no signature of its format",
            Self::Digest => "the signature does not verify over the canonical form",
        })
    }
}

/// The keys a deployment trusts to sign published artefacts.
pub trait SignatureCheck {
    /// Checks that `signature` verifies over `canonical` under a key
    /// trusted for the signer's namespace (master12, Digests and
    /// signatures).
    ///
    /// # Errors
    ///
    /// Returns the [`SignatureFault`] of the first check the signature
    /// fails.
    fn verify(&self, signature: &ArtefactSignature, canonical: &[u8])
    -> Result<(), SignatureFault>;
}

#[cfg(test)]
mod tests {
    use super::SignatureFault;

    #[test]
    fn each_fault_has_its_load_code() {
        assert_eq!("L-SIGNATURE-SIGNER", SignatureFault::Signer.code());
        assert_eq!("L-SIGNATURE-FORM", SignatureFault::Form.code());
        assert_eq!("L-SIGNATURE", SignatureFault::Digest.code());
    }
}
