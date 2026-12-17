// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The one JSON form of a BASE `Terminology_code`, which both drafts share
//! (CDS 3.0.0 draft, master12, "Terminology codes" and "URIs"; PROC 2.0.0
//! draft, "Serialisation").
//!
//! A `Terminology_code` is an object of the BASE class (BASE Foundation
//! Types §7.2.2) with `_type` `Terminology_code`, never a `CODE_PHRASE`. Its
//! `terminology_id` is a terminology name with no white space and no
//! version part, and its `uri`, when present, matches the RFC 3986 `URI`
//! rule.

use openehr_base::v1_3::foundation_types::terminology::terminology_code::TerminologyCode;
use serde::Deserialize as _;

/// The class name a `Terminology_code` carries in `_type`.
pub const CLASS: &str = "Terminology_code";

/// Why a JSON value is no `Terminology_code` in its one form.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum CodeFault {
    /// The value is no object, or its `_type` is missing or names another
    /// class, such as `CODE_PHRASE`.
    #[error("the value is no object with `_type` Terminology_code")]
    NotTheClass,
    /// A member is unknown to the class, `null`, of the wrong shape, or a
    /// mandatory member is missing.
    #[error("a member of the Terminology_code is not of its class")]
    Member(#[source] Option<std::sync::Arc<serde_json::Error>>),
    /// `terminology_id` is empty, holds white space or a version part.
    #[error("terminology_id is no terminology name with no white space and no version part")]
    TerminologyName,
    /// `uri` does not match the RFC 3986 `URI` rule.
    #[error("uri is no RFC 3986 URI")]
    Uri,
}

/// Whether `text` is a BASE `Uri`: a string matching the `URI` rule of
/// RFC 3986 §3 (CDS 3.0.0 draft, master12, "URIs").
#[must_use]
pub fn is_uri(text: &str) -> bool {
    fluent_uri::Uri::parse(text).is_ok()
}

/// Checks the members of a read `Terminology_code` against the rules its
/// type alone does not hold.
///
/// # Errors
///
/// [`CodeFault::TerminologyName`] when `terminology_id` is empty or holds
/// white space or a parenthesised version, and [`CodeFault::Uri`] when
/// `uri` is no RFC 3986 URI.
pub fn check(code: &TerminologyCode) -> Result<(), CodeFault> {
    // NOTE: CDS 3.0.0 draft master12, Terminology codes: the version goes in terminology_version, never in the name.
    let id = &code.terminology_id;
    if id.is_empty() || id.contains(char::is_whitespace) || id.contains(['(', ')']) {
        return Err(CodeFault::TerminologyName);
    }
    match &code.uri {
        Some(uri) if !is_uri(uri) => Err(CodeFault::Uri),
        _ => Ok(()),
    }
}

/// Reads `json` as a `Terminology_code` in its one form.
///
/// # Errors
///
/// [`CodeFault::NotTheClass`] when `json` is no object with `_type`
/// `Terminology_code`, [`CodeFault::Member`] when a member is unknown,
/// `null`, missing or of the wrong shape, and the faults of [`check`].
#[expect(
    clippy::disallowed_types,
    reason = "a value slot holds its value as canonical JSON, the seam a Terminology_code is read from"
)]
pub fn read(json: &serde_json::Value) -> Result<TerminologyCode, CodeFault> {
    let members = json.as_object().ok_or(CodeFault::NotTheClass)?;
    if members.get("_type").and_then(serde_json::Value::as_str) != Some(CLASS) {
        return Err(CodeFault::NotTheClass);
    }
    if members.values().any(serde_json::Value::is_null) {
        return Err(CodeFault::Member(None));
    }
    let code = TerminologyCode::deserialize(json)
        .map_err(|error| CodeFault::Member(Some(std::sync::Arc::new(error))))?;
    check(&code)?;
    Ok(code)
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_types,
        reason = "the tests write each code as the JSON a value slot holds"
    )]

    use serde_json::json;

    use super::{CodeFault, read};

    #[test]
    fn the_class_form_reads_with_its_optional_members() {
        let code = read(&json!({
            "_type": "Terminology_code",
            "terminology_id": "SNOMED-CT",
            "terminology_version": "20260101",
            "code_string": "49436004",
            "uri": "http://snomed.info/id/49436004"
        }))
        .unwrap();
        assert_eq!(code.terminology_id, "SNOMED-CT");
        assert_eq!(code.terminology_version.as_deref(), Some("20260101"));
        assert_eq!(code.uri.as_deref(), Some("http://snomed.info/id/49436004"));
    }

    #[test]
    fn a_code_phrase_is_refused() {
        let phrase = json!({
            "_type": "CODE_PHRASE",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "openehr"},
            "code_string": "stat"
        });
        assert!(matches!(read(&phrase), Err(CodeFault::NotTheClass)));
    }

    #[test]
    fn a_code_with_no_type_is_refused() {
        let bare = json!({"terminology_id": "openehr", "code_string": "stat"});
        assert!(matches!(read(&bare), Err(CodeFault::NotTheClass)));
    }

    #[test]
    fn a_terminology_id_object_is_refused() {
        let nested = json!({
            "_type": "Terminology_code",
            "terminology_id": {"_type": "TERMINOLOGY_ID", "value": "openehr"},
            "code_string": "stat"
        });
        assert!(matches!(read(&nested), Err(CodeFault::Member(_))));
    }

    #[test]
    fn an_unknown_or_null_member_is_refused() {
        for code in [
            json!({"_type": "Terminology_code", "terminology_id": "openehr", "code_string": "stat", "preferred_term": "Stat"}),
            json!({"_type": "Terminology_code", "terminology_id": "openehr", "code_string": "stat", "uri": null}),
            json!({"_type": "Terminology_code", "terminology_id": "openehr"}),
        ] {
            assert!(matches!(read(&code), Err(CodeFault::Member(_))), "{code}");
        }
    }

    #[test]
    fn a_terminology_name_with_a_version_or_a_space_is_refused() {
        for id in ["SNOMED-CT(20260101)", "SNOMED CT", ""] {
            let code =
                json!({"_type": "Terminology_code", "terminology_id": id, "code_string": "1"});
            assert!(
                matches!(read(&code), Err(CodeFault::TerminologyName)),
                "{id}"
            );
        }
    }

    #[test]
    fn a_uri_that_breaks_rfc_3986_is_refused() {
        for uri in [
            "http://hl7.org/fhir/administrative-gender|male",
            "no scheme",
            "/relative",
        ] {
            let code = json!({
                "_type": "Terminology_code",
                "terminology_id": "administrative_gender",
                "code_string": "male",
                "uri": uri
            });
            assert!(matches!(read(&code), Err(CodeFault::Uri)), "{uri}");
        }
    }
}
