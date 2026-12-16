// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The decision module over the seed's notes that the CDS Hooks suites and
//! the perf arm deploy, before it is signed.
//!
//! [`note_card`] is a published module whose one card fires when the EHR
//! holds a note and carries a suggestion of one `draft_entry` action (CDS
//! 3.0.0 draft master09). It is for clinical use, so a hook's evaluation
//! admits it (master13, `R-NOT-CLINICAL`). Its OPT pin carries the digest
//! of the template bytes the CDR serves, and a signer writes its
//! `authentication` (master12, "Digests and signatures").

#![expect(
    clippy::disallowed_types,
    reason = "the module is built on its JSON form, the wire the loader reads"
)]

use ferrotask_tp::canonical::DigestAlgorithm;
use serde_json::{Value, json};

use crate::seed::{NOTE_ARCHETYPE, NOTE_TEXT_PATH, TEMPLATE_ID};

/// The module's complete identifier.
pub const MODULE_ID: &str = "org.ferrotask::e2e_note_card.v1.0.0";

/// The signer namespace the module is published under.
pub const SIGNER: &str = "org.ferrotask";

/// The card's name.
pub const CARD: &str = "notes_card";

/// The suggestion's name.
pub const SUGGESTION: &str = "write_follow_up";

/// The action the suggestion carries.
pub const ACTION: &str = "follow_up_note";

/// A `TERM` of the module's terminology.
#[must_use]
pub fn term(code: &str, text: &str) -> Value {
    json!({"_type": "TERM", "code": code, "text": text})
}

/// The module, its OPT pin carrying the digest of `served`, the bytes the
/// CDR serves for the seed's template, before it is signed.
#[must_use]
pub fn note_card(served: &[u8]) -> Value {
    let language =
        json!({"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"});
    json!({
        "_type": "DECISION_MODULE",
        "id": {"_type": "MODULE_ID", "value": MODULE_ID},
        "kind": "decision",
        "language_version": "3.0.0-draft",
        "rm_release": "1.2.0",
        "original_language": language,
        "description": {
            "_type": "RESOURCE_DESCRIPTION",
            "original_author": {"name": "FerroTASK test content"},
            "lifecycle_state": "published",
            "details": [{
                "_type": "RESOURCE_DESCRIPTION_ITEM",
                "language": language,
                "purpose": "Show a card when the end-to-end seed's EHR holds a note, for tests only.",
                "misuse": "Not for any patient.",
                "other_details": {"title": "Notes"}
            }]
        },
        "lifecycle": {"_type": "LIFECYCLE_RECORD", "experimental": false},
        "population": "population_text",
        "intended_users": ["users_tests"],
        "automation_ceiling": "proposal",
        "data_requirements": [{
            "_type": "DATA_REQUIREMENT",
            "name": "notes",
            "archetype_id": NOTE_ARCHETYPE,
            "template_id": TEMPLATE_ID,
            "elements": [{"_type": "ELEMENT_BINDING", "name": "text", "path": NOTE_TEXT_PATH, "rm_type": "DV_TEXT"}],
            "cardinality": "many"
        }],
        "outputs": [{
            "_type": "OUTPUT_DEFINITION",
            "name": "note_count",
            "type": "Integer",
            "expression": "count(notes)",
            "action_class": "observation_note"
        }],
        "rule_sets": [{
            "_type": "RULE_SET",
            "name": "notes_rules",
            "policy": "first",
            "rules": [{
                "_type": "RULE",
                "name": "has_notes",
                "priority": 1,
                "condition": "note_count > 0",
                "emits": [CARD]
            }]
        }],
        "actions": [{
            "_type": "ACTION_DEFINITION",
            "name": ACTION,
            "kind": "draft_entry",
            "action_class": "observation_note",
            "rm_class": "EVALUATION",
            "template_id": TEMPLATE_ID
        }],
        "cards": [{
            "_type": "CARD_DEFINITION",
            "name": CARD,
            "summary": "card_summary",
            "detail": "card_detail",
            "indicator": "info",
            "source_label": "source_label",
            "suggestions": [{
                "_type": "SUGGESTION_DEFINITION",
                "name": SUGGESTION,
                "label": "suggestion_label",
                "recommended": true,
                "actions": [ACTION]
            }],
            "selection_behavior": "at_most_one"
        }],
        "test_cases": cases(),
        "terminology": terminology(),
        "dependencies": {
            "_type": "DEPENDENCY_MANIFEST",
            "rm_release": "1.2.0",
            "artefacts": [
                {"_type": "ARTEFACT_PIN", "kind": "archetype", "id": NOTE_ARCHETYPE},
                {
                    "_type": "ARTEFACT_PIN", "kind": "operational_template", "id": TEMPLATE_ID,
                    "digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha3-512", "value": DigestAlgorithm::Sha3_512.hex(served)}
                }
            ]
        }
    })
}

/// The module's one test suite, which a published module carries.
fn cases() -> Value {
    json!([{
        "_type": "TEST_CASE",
        "name": "no_notes",
        "description": "no_notes_text",
        "instant": {"_type": "Iso8601_date_time", "value": "2026-12-01T10:00:00+01:00"},
        "time_zone": "Europe/Amsterdam",
        "tzdb_version": "2026a",
        "clinical_use": false,
        "expected_status": "completed"
    }])
}

/// The module's term texts.
fn terminology() -> Value {
    json!({
        "_type": "MODULE_TERMINOLOGY",
        "term_definitions": [{
            "_type": "TERM_SET",
            "language": "en",
            "terms": [
                term("notes", "Seeded notes"),
                term("text", "Note text"),
                term("note_count", "Number of notes"),
                term("notes_rules", "Note rules"),
                term("has_notes", "The EHR holds a note"),
                term(ACTION, "A follow-up note"),
                term(CARD, "Notes card"),
                term("card_summary", "The record holds notes"),
                term("card_detail", "The record holds {note_count} notes."),
                term("source_label", "FerroTASK test content"),
                term("suggestion_label", "Write a follow-up note"),
                term("not_available", "not available"),
                term("population_text", "Synthetic test subjects"),
                term("users_tests", "The end-to-end tests"),
                term("no_notes", "No notes"),
                term("no_notes_text", "An EHR with no notes shows no card")
            ]
        }]
    })
}
