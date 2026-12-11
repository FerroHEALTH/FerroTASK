// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The canonical form of a module and its digests.
//!
//! The canonical form (CDS 3.0.0 draft, master12, Canonical form) is the
//! JSON Canonicalization Scheme of RFC 8785 over the JSON form with the root
//! member `authentication` removed; its digest (Digests and signatures) is
//! SHA-256 or SHA3-512.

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

/// Returns the canonical bytes of a module's JSON form: RFC 8785 over the
/// form with the root member `authentication` removed.
///
/// # Errors
///
/// Returns [`NotCanonicalisable`] when the form holds a number that is no
/// integer, which master12 never admits in a module.
#[expect(
    clippy::disallowed_types,
    reason = "the JSON form of a module is the wire seam its canonical form is taken over (master12)"
)]
pub fn module_bytes(form: &serde_json::Value) -> Result<Vec<u8>, NotCanonicalisable> {
    let mut out = Vec::new();
    match form {
        serde_json::Value::Object(members) => {
            let kept: Vec<_> = members
                .iter()
                .filter(|(key, _)| *key != "authentication")
                .collect();
            write_object(&kept, &mut out)?;
        }
        other => write(other, &mut out)?,
    }
    Ok(out)
}

/// Returns the RFC 8785 bytes of `value`.
///
/// # Errors
///
/// Returns [`NotCanonicalisable`] when `value` holds a number that is no
/// integer.
#[expect(
    clippy::disallowed_types,
    reason = "the JSON form of a module is the wire seam its canonical form is taken over (master12)"
)]
pub fn jcs(value: &serde_json::Value) -> Result<Vec<u8>, NotCanonicalisable> {
    let mut out = Vec::new();
    write(value, &mut out)?;
    Ok(out)
}

/// A JSON number with a fraction or exponent, which a module never holds
/// (master12, JSON form) and so has no canonical form here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the JSON form holds a number that is no integer")]
pub struct NotCanonicalisable;

#[expect(
    clippy::disallowed_types,
    reason = "the JSON form of a module is the wire seam its canonical form is taken over (master12)"
)]
fn write(value: &serde_json::Value, out: &mut Vec<u8>) -> Result<(), NotCanonicalisable> {
    match value {
        serde_json::Value::Null => out.extend_from_slice(b"null"),
        serde_json::Value::Bool(true) => out.extend_from_slice(b"true"),
        serde_json::Value::Bool(false) => out.extend_from_slice(b"false"),
        serde_json::Value::Number(number) => {
            // NOTE: RFC 8785 section 3.2.2.3 serialises integers in the safe range as their decimal digits.
            let digits = number
                .as_i64()
                .map(|n| n.to_string())
                .or_else(|| number.as_u64().map(|n| n.to_string()))
                .ok_or(NotCanonicalisable)?;
            out.extend_from_slice(digits.as_bytes());
        }
        serde_json::Value::String(text) => write_string(text, out),
        serde_json::Value::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                write(item, out)?;
            }
            out.push(b']');
        }
        serde_json::Value::Object(members) => {
            let members: Vec<_> = members.iter().collect();
            write_object(&members, out)?;
        }
    }
    Ok(())
}

/// Writes members sorted by the UTF-16 code units of their names (RFC 8785
/// section 3.2.3).
#[expect(
    clippy::disallowed_types,
    reason = "the JSON form of a module is the wire seam its canonical form is taken over (master12)"
)]
fn write_object(
    members: &[(&String, &serde_json::Value)],
    out: &mut Vec<u8>,
) -> Result<(), NotCanonicalisable> {
    let mut sorted = members.to_vec();
    sorted.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
    out.push(b'{');
    for (index, (key, value)) in sorted.iter().enumerate() {
        if index > 0 {
            out.push(b',');
        }
        write_string(key, out);
        out.push(b':');
        write(value, out)?;
    }
    out.push(b'}');
    Ok(())
}

/// Writes a string by RFC 8785 section 3.2.2.2: `"` and `\` escaped, the
/// short escapes for the five control characters that have one, `\u00xx` in
/// lower case for the others, and every other character as itself.
fn write_string(text: &str, out: &mut Vec<u8>) {
    out.push(b'"');
    for c in text.chars() {
        match c {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\u{8}' => out.extend_from_slice(b"\\b"),
            '\u{c}' => out.extend_from_slice(b"\\f"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\r' => out.extend_from_slice(b"\\r"),
            '\t' => out.extend_from_slice(b"\\t"),
            c if u32::from(c) < 0x20 => {
                out.extend_from_slice(format!("\\u{:04x}", u32::from(c)).as_bytes());
            }
            c => {
                let mut buffer = [0; 4];
                out.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
            }
        }
    }
    out.push(b'"');
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{DigestAlgorithm, jcs, module_bytes};

    #[test]
    fn members_sort_by_utf16_and_strings_escape_by_rfc_8785() {
        let value =
            json!({"b": [1, true, null], "a": "x\u{1}\n\"é", "\u{20ac}": 1, "\u{1d11e}": 2});
        let bytes = jcs(&value).expect("integers only");
        assert_eq!(
            String::from_utf8(bytes).expect("utf-8"),
            "{\"a\":\"x\\u0001\\n\\\"é\",\"b\":[1,true,null],\"\u{20ac}\":1,\"\u{1d11e}\":2}"
        );
        assert!(jcs(&json!({"a": 1.5})).is_err());
    }

    #[test]
    fn the_module_form_drops_its_authentication() {
        let form = json!({"id": 1, "authentication": {"x": 1}});
        assert_eq!(module_bytes(&form).expect("integers"), b"{\"id\":1}");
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
