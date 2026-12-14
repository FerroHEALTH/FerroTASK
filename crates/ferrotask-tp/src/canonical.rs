// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The canonical form of an artefact, a decision module or a Task Planning
//! definition, and its digests.
//!
//! The canonical form (CDS 3.0.0 draft, master12, Canonical form; PROC
//! 2.0.0 draft, "Approval and publication") is the JSON Canonicalization
//! Scheme of RFC 8785 over the JSON form with the root member
//! `authentication` removed; its digest (Digests and signatures) is SHA-256
//! or SHA3-512.

use openehr_rm::v1_2::common::change_control::canonical_form_impl::{
    canonical_json, canonical_object,
};
use sha2::Digest as _;

/// A digest algorithm master12 admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DigestAlgorithm {
    /// `sha-256`, FIPS 180-4.
    Sha256,
    /// `sha3-512`, FIPS 202.
    Sha3_512,
}

impl DigestAlgorithm {
    /// Reads an algorithm name, or `None` for a name master12 does not admit.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "sha-256" => Some(Self::Sha256),
            "sha3-512" => Some(Self::Sha3_512),
            _ => None,
        }
    }

    /// Returns the name master12 gives the algorithm.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "sha-256",
            Self::Sha3_512 => "sha3-512",
        }
    }

    /// Returns the lower-case hexadecimal digest of `bytes`.
    #[must_use]
    pub fn hex(self, bytes: &[u8]) -> String {
        match self {
            Self::Sha256 => hex::encode(sha2::Sha256::digest(bytes)),
            Self::Sha3_512 => hex::encode(sha3::Sha3_512::digest(bytes)),
        }
    }
}

/// Returns whether `value` is the digest of `bytes` under the algorithm
/// `algorithm` names; `false` for an algorithm master12 does not admit.
#[must_use]
pub fn digest_matches(algorithm: &str, value: &str, bytes: &[u8]) -> bool {
    DigestAlgorithm::from_name(algorithm).is_some_and(|algorithm| algorithm.hex(bytes) == value)
}

/// Returns the canonical bytes of an artefact's JSON form: RFC 8785 over the
/// form with the root member `authentication` removed, written by the RFC
/// 8785 writer of `openehr-rm`.
///
/// # Errors
///
/// Returns [`NotCanonicalisable`] when the form holds a number with no finite
/// IEEE 754 double form, which RFC 8785 section 3.2.2.3 requires.
#[expect(
    clippy::disallowed_types,
    reason = "the JSON form of an artefact is the wire seam its canonical form is taken over (master12)"
)]
pub fn artefact_bytes(form: &serde_json::Value) -> Result<Vec<u8>, NotCanonicalisable> {
    let text = match form {
        serde_json::Value::Object(members) => canonical_object(
            members
                .iter()
                .filter(|(key, _)| *key != "authentication")
                .map(|(key, value)| (key.as_str(), value)),
        ),
        other => canonical_json(other),
    }
    .map_err(NotCanonicalisable)?;
    Ok(text.into_bytes())
}

/// Returns the RFC 8785 bytes of the root member `authentication` of an
/// artefact's JSON form, `None` when the form carries none.
///
/// The canonical form leaves the member out (master12, Canonical form), so a
/// store that keeps the canonical bytes keeps these beside them, and
/// [`signed_form`] joins the two into a form whose signature verifies.
///
/// # Errors
///
/// Returns [`NotCanonicalisable`] for a number with no finite IEEE 754 double
/// form.
#[expect(
    clippy::disallowed_types,
    reason = "the JSON form of an artefact is the wire seam its authentication is read from (master12)"
)]
pub fn authentication_bytes(
    form: &serde_json::Value,
) -> Result<Option<Vec<u8>>, NotCanonicalisable> {
    form.get("authentication").map(jcs_data).transpose()
}

/// Returns an artefact's JSON form from its canonical bytes and the RFC 8785
/// bytes of its `authentication` member, as [`authentication_bytes`] took
/// them: the canonical bytes alone when it carries none.
///
/// # Errors
///
/// Returns [`NoArtefactObject`] when `canonical` is no JSON object.
pub fn signed_form(
    canonical: &[u8],
    authentication: Option<&[u8]>,
) -> Result<Vec<u8>, NoArtefactObject> {
    let Some(authentication) = authentication else {
        return Ok(canonical.to_vec());
    };
    let Some((b'{', members)) = canonical.split_first() else {
        return Err(NoArtefactObject);
    };
    let mut form = Vec::with_capacity(canonical.len() + authentication.len() + 20);
    form.extend_from_slice(b"{\"authentication\":");
    form.extend_from_slice(authentication);
    if members != b"}" {
        form.push(b',');
    }
    form.extend_from_slice(members);
    Ok(form)
}

/// Canonical bytes that are no JSON object, which no module's are.
#[derive(Debug, thiserror::Error)]
#[error("the canonical bytes are no JSON object")]
pub struct NoArtefactObject;

/// Returns the RFC 8785 bytes of an RM value's canonical JSON, such as an
/// entry an evaluation records by digest (master10, `INPUT_RECORD.digest`).
///
/// # Errors
///
/// Returns [`NotCanonicalisable`] for a number with no finite IEEE 754 double
/// form.
#[expect(
    clippy::disallowed_types,
    reason = "an RM value's canonical JSON is the wire seam its digest is taken over (master10)"
)]
pub fn jcs_data(value: &serde_json::Value) -> Result<Vec<u8>, NotCanonicalisable> {
    Ok(canonical_json(value)
        .map_err(NotCanonicalisable)?
        .into_bytes())
}

/// A JSON number with no finite IEEE 754 double form, which RFC 8785 cannot
/// write.
#[derive(Debug, thiserror::Error)]
#[error("the JSON form has no RFC 8785 canonical form")]
pub struct NotCanonicalisable(#[source] serde_json::Error);

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{DigestAlgorithm, artefact_bytes, authentication_bytes, signed_form};

    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "the test's fixtures and wire assertions are JSON"
    )]
    fn members_sort_by_utf16_and_strings_escape_by_rfc_8785() {
        let value =
            json!({"b": [1, true, null], "a": "x\u{1}\n\"é", "\u{20ac}": 1, "\u{1d11e}": 2});
        let bytes = artefact_bytes(&value).expect("canonical");
        assert_eq!(
            String::from_utf8(bytes).expect("utf-8"),
            "{\"a\":\"x\\u0001\\n\\\"é\",\"b\":[1,true,null],\"\u{20ac}\":1,\"\u{1d11e}\":2}"
        );
    }

    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "the test's fixtures and wire assertions are JSON"
    )]
    fn a_real_is_written_as_its_ecmascript_number_form() {
        // NOTE: RFC 8785 section 3.2.2.3 writes every number as ECMAScript's Number-to-String does.
        let value = json!({"a": 1.5, "b": 22.0, "c": 1e21, "d": -0.000_001});
        let bytes = artefact_bytes(&value).expect("canonical");
        assert_eq!(
            String::from_utf8(bytes).expect("utf-8"),
            "{\"a\":1.5,\"b\":22,\"c\":1e+21,\"d\":-0.000001}"
        );
    }

    #[test]
    fn rm_data_numbers_take_the_ecmascript_form() {
        let bytes = super::jcs_data(&json!([1.5, 100.0, 1e21, 1e-7, 0.000_001, -0.0, 123.456]))
            .expect("finite");
        assert_eq!(
            String::from_utf8(bytes).expect("utf-8"),
            "[1.5,100,1e+21,1e-7,0.000001,0,123.456]"
        );
    }

    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "the test's fixtures and wire assertions are JSON"
    )]
    fn the_artefact_form_drops_its_authentication() {
        let form = json!({"id": 1, "authentication": {"x": 1}});
        assert_eq!(artefact_bytes(&form).expect("integers"), b"{\"id\":1}");
    }

    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "the signed form is read back as the JSON form it stands for"
    )]
    fn the_signed_form_joins_the_authentication_to_the_canonical_form() {
        let form = json!({"id": 1, "authentication": {"x": [1, 2]}});
        let canonical = artefact_bytes(&form).expect("integers");
        let authentication = authentication_bytes(&form).expect("integers");
        assert_eq!(authentication.as_deref(), Some(&b"{\"x\":[1,2]}"[..]));
        let signed = signed_form(&canonical, authentication.as_deref()).expect("an object");
        let read: serde_json::Value = serde_json::from_slice(&signed).expect("JSON");
        assert_eq!(read, form);
        assert_eq!(artefact_bytes(&read).expect("integers"), canonical);
        assert_eq!(
            signed_form(b"{}", Some(b"{}")).expect("an object"),
            b"{\"authentication\":{}}"
        );
        assert_eq!(signed_form(b"{}", None).expect("as is"), b"{}");
        assert!(signed_form(b"[]", Some(b"{}")).is_err());
    }

    #[test]
    fn both_algorithms_digest_to_lower_case_hex() {
        assert_eq!(
            DigestAlgorithm::Sha256.hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(DigestAlgorithm::Sha3_512.hex(b"abc").len(), 128);
    }
}
