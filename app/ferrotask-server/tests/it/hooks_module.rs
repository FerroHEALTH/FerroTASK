// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The decision module the CDS Hooks suites deploy: a published module over
//! the end-to-end seed's notes, signed with an ML-DSA-65 detached JWS (CDS
//! 3.0.0 draft master12, "Digests and signatures"), whose one card fires
//! when the EHR holds a note and carries a suggestion of one `draft_entry`
//! action (master09). It is for clinical use, so a hook's evaluation
//! admits it (master13, `R-NOT-CLINICAL`). [`uploaded`] stores a module
//! as the upload route stores it.

#![expect(
    clippy::disallowed_types,
    reason = "the suite builds the module on its JSON form"
)]

use aws_lc_rs::signature::{KeyPair as _, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::canonical::{DigestAlgorithm, module_bytes};
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::set::ModuleSet;
use ferrotask_cds::trust::{Keyring, MlDsa, TrustedKey};
use ferrotask_store::history::ArtefactKind;
use ferrotask_store::upload::{TemplateFormat, Upload, UploadedTemplate, upload};
use ferrotask_testkit::seed::{NOTE_ARCHETYPE, NOTE_TEXT_PATH, TEMPLATE_ID};
use ferrotask_tp::source::DefinitionSource;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde_json::{Value, json};

use crate::deploy_e2e::run;
use crate::settings_e2e::Stores;

/// The module's complete identifier.
pub(crate) const MODULE_ID: &str = "org.ferrotask::e2e_note_card.v1.0.0";

/// The signer namespace the module is published under.
pub(crate) const SIGNER: &str = "org.ferrotask";

/// The card's name.
pub(crate) const CARD: &str = "notes_card";

/// The suggestion's name.
pub(crate) const SUGGESTION: &str = "write_follow_up";

/// The action the suggestion carries.
pub(crate) const ACTION: &str = "follow_up_note";

/// The key id of the module's signature.
const KID: &str = "e2e-content-1";

fn term(code: &str, text: &str) -> Value {
    json!({"_type": "TERM", "code": code, "text": text})
}

/// The module, its OPT pin carrying the digest of `served`, the bytes the
/// CDR serves for the seed's template, before it is signed.
fn unsigned(served: &[u8]) -> Value {
    let language =
        json!({"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"});
    json!({
        "_type": "DECISION_MODULE",
        "id": {"_type": "MODULE_ID", "value": MODULE_ID},
        "kind": "decision",
        "lifecycle_state": "published",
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
        "lifecycle": {
            "_type": "LIFECYCLE_RECORD",
            "experimental": false,
            "approval_date": {"_type": "Iso8601_date", "value": "2026-12-01"}
        },
        "intended_use": {
            "_type": "INTENDED_USE",
            "population": "population_text",
            "intended_users": ["users_tests"],
            "automation_ceiling": "proposal"
        },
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
            "source": {"_type": "CARD_SOURCE", "label": "source_label"},
            "suggestions": [{
                "_type": "SUGGESTION_DEFINITION",
                "name": SUGGESTION,
                "label": "suggestion_label",
                "recommended": true,
                "actions": [ACTION]
            }],
            "selection_behavior": "at_most_one"
        }],
        "test_suites": suites(),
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
fn suites() -> Value {
    json!([{
        "_type": "TEST_SUITE",
        "name": "notes_suite",
        "cases": [{
            "_type": "TEST_CASE",
            "name": "no_notes",
            "description": "no_notes_text",
            "instant": {"_type": "Iso8601_date_time", "value": "2026-12-01T10:00:00+01:00"},
            "time_zone": "Europe/Amsterdam",
            "tzdb_version": "2026a",
            "clinical_use": false,
            "expected_status": "completed"
        }]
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
                term("notes_suite", "The notes suite"),
                term("no_notes", "No notes"),
                term("no_notes_text", "An EHR with no notes shows no card")
            ]
        }]
    })
}

/// The complete identifier of the A2b variant of the module.
pub(crate) const PRIORITY_MODULE_ID: &str = "org.ferrotask::e2e_note_priority.v1.0.0";

/// The A2b output of the variant.
pub(crate) const PRIORITY_OUTPUT: &str = "review_priority";

/// The variant's A2b `score` output, committed as the seed's note.
pub(crate) const SCORE_OUTPUT: &str = "note_summary";

/// The text the variant's `score` output writes.
pub(crate) const SCORE_TEXT: &str = "notes held";

/// Makes `module` the A2b variant: a ceiling of `unattended_derived`, a
/// `worklist_priority` output that names the openEHR `task priority` code
/// `urgent` when the EHR holds a note, from a decision table, and a `score`
/// output written as the text of a new note (CDS 3.0.0 draft master03,
/// master08, master09).
pub(crate) fn a2b(module: &mut Value) {
    module["id"]["value"] = PRIORITY_MODULE_ID.into();
    module["intended_use"]["automation_ceiling"] = "unattended_derived".into();
    module["decision_tables"] = json!([{
        "_type": "DECISION_TABLE",
        "name": "priority_table",
        "inputs": [{"_type": "TABLE_INPUT", "name": "held_notes", "expression": "note_count"}],
        "outputs": [{"_type": "TABLE_OUTPUT", "name": "level", "type": "Terminology_code"}],
        "hit_policy": "unique",
        "complete": false,
        "rows": [{"_type": "TABLE_ROW", "name": "has_notes_row", "input_entries": [">= 1"], "output_entries": ["#urgent_review"]}]
    }]);
    module["outputs"].as_array_mut().unwrap().push(json!({
        "_type": "OUTPUT_DEFINITION",
        "name": PRIORITY_OUTPUT,
        "type": "Terminology_code",
        "expression": "priority_table.level",
        "action_class": "worklist_priority"
    }));
    module["outputs"].as_array_mut().unwrap().push(json!({
        "_type": "OUTPUT_DEFINITION",
        "name": SCORE_OUTPUT,
        "type": "String",
        "expression": format!("{SCORE_TEXT:?}"),
        "action_class": "score",
        "rm_class": "EVALUATION",
        "target": {
            "_type": "OUTPUT_TARGET",
            "template_id": TEMPLATE_ID,
            "path": format!("/content[{NOTE_ARCHETYPE}]{NOTE_TEXT_PATH}")
        }
    }));
    module["terminology"]["code_systems"] = json!([{
        "_type": "CODE_SYSTEM_REF", "name": "openehr_terms",
        "system": "https://specifications.openehr.org/releases/TERM/latest", "version": "3.1.0", "openehr_ids": ["openehr"]
    }]);
    module["terminology"]["codes"] = json!([{
        "_type": "CODE_REF", "name": "urgent_review", "system": "openehr_terms", "code": "urgent"
    }]);
    let terms = module["terminology"]["term_definitions"][0]["terms"]
        .as_array_mut()
        .unwrap();
    for (code, text) in [
        ("priority_table", "Priority table"),
        ("held_notes", "Notes held"),
        ("level", "Priority level"),
        ("has_notes_row", "The EHR holds notes"),
        (PRIORITY_OUTPUT, "Review priority"),
        (SCORE_OUTPUT, "Note summary"),
        ("urgent_review", "Urgent review"),
        ("openehr_terms", "openEHR terminology"),
    ] {
        terms.push(term(code, text));
    }
}

/// A published module and the keyring that trusts its signature.
pub(crate) struct Signed {
    /// The module's JSON text.
    pub(crate) text: String,
    /// The keys that verify its signature.
    pub(crate) keyring: Keyring,
    /// The signing key's public half as the JSON Web Key of key type `AKP`
    /// a `[[keys.module_trust]]` file holds (RFC 9964).
    pub(crate) jwk: String,
}

/// Returns the module pinned to `served`, signed with a fresh ML-DSA-65
/// key, and the keyring that trusts that key for [`SIGNER`].
pub(crate) fn signed(served: &[u8], change: impl FnOnce(&mut Value)) -> Signed {
    let mut module = unsigned(served);
    change(&mut module);
    let canonical = module_bytes(&module).unwrap();
    let pair = PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap();
    let header = URL_SAFE_NO_PAD.encode(format!(
        r#"{{"alg":"ML-DSA-65","kid":"{KID}","b64":false,"crit":["b64"]}}"#
    ));
    let mut input = header.as_bytes().to_vec();
    input.push(b'.');
    input.extend_from_slice(&canonical);
    let mut raw = vec![0; ML_DSA_65_SIGNING.signature_len()];
    let length = pair.sign(&input, &mut raw).unwrap();
    raw.truncate(length);
    module["authentication"] = json!({
        "_type": "MODULE_AUTHENTICATION",
        "digest": {"_type": "CONTENT_DIGEST", "algorithm": "sha-256", "value": DigestAlgorithm::Sha256.hex(&canonical)},
        "signatures": [{
            "_type": "ARTEFACT_SIGNATURE",
            "format": "jws",
            "signer": SIGNER,
            "key_id": KID,
            "created": {"_type": "Iso8601_date_time", "value": "2026-12-01T10:00:00Z"},
            "value": format!("{header}..{}", URL_SAFE_NO_PAD.encode(&raw))
        }]
    });
    let keyring = Keyring::default().with_key(
        SIGNER,
        TrustedKey::Jws {
            kid: KID.to_owned(),
            algorithm: MlDsa::MlDsa65,
            public: pair.public_key().as_ref().to_vec(),
        },
    );
    let jwk = json!({
        "kty": "AKP",
        "alg": "ML-DSA-65",
        "kid": KID,
        "pub": URL_SAFE_NO_PAD.encode(pair.public_key().as_ref())
    })
    .to_string();
    Signed {
        text: module.to_string(),
        keyring,
        jwk,
    }
}

/// No Task Planning definition: the module activates no plan.
pub(crate) struct NoPlans;

impl DefinitionSource for NoPlans {
    fn definition(&self, _id: &str) -> Option<&ProcDefinition> {
        None
    }
}

/// Stores the module `text` with the OPT `template` it compiled against as
/// the upload route stores it, approved, and returns its content hash and
/// the template's.
pub(crate) async fn uploaded(
    stores: &Stores,
    (text, declared_id): (&str, &str),
    keyring: &Keyring,
    template: &[u8],
) -> ([u8; 32], [u8; 32]) {
    let artefacts = Artefacts::new([template.to_vec()]).unwrap();
    let context = LoadContext {
        keyring,
        artefacts: &artefacts,
        definitions: &NoPlans,
    };
    let module = ModuleSet::default().load(text, &context).unwrap();
    assert_eq!(declared_id, module.module().id.value);
    let (major, minor, patch) = module.id().version.release;
    let lane = stores.lane(&stores.application);
    let mut tx = stores.application.pool().begin().await.unwrap();
    let hash = upload(
        &mut tx,
        lane.signer(),
        lane.view(),
        &Upload {
            kind: ArtefactKind::Cds,
            declared_id,
            version_label: &format!("{major}.{minor}.{patch}"),
            canonical: module.canonical(),
            authentication: module.authentication(),
            authors: &["author".to_owned()],
            uploader: "uploader",
            templates: &[UploadedTemplate {
                template_id: TEMPLATE_ID,
                format: TemplateFormat::Adl14,
                content: template,
            }],
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(module.content_hash(), hash);
    let template_hash: [u8; 32] = hex::decode(DigestAlgorithm::Sha256.hex(template))
        .unwrap()
        .try_into()
        .unwrap();
    let (artefact, opt) = (hex::encode(hash), hex::encode(template_hash));
    let parsed: Value = serde_json::from_str(text).unwrap();
    let classes: serde_json::Map<String, Value> = ["outputs", "actions"]
        .into_iter()
        .flat_map(|list| parsed[list].as_array().cloned().unwrap_or_default())
        .map(|item| {
            (
                item["name"].as_str().unwrap().to_owned(),
                item["action_class"].clone(),
            )
        })
        .collect();
    let classes = Value::Object(classes).to_string().replace('\'', "''");
    run(
        &stores.owner,
        format!(
            "INSERT INTO approval (artefact_hash, state, approver, approver_role, reason, risk_reference, action_classes, journal_entry, template_hashes) \
             VALUES (decode('{artefact}', 'hex'), 'approved', 'approver', 'clinical-approver', 'ok', 'risk-1', '{classes}', decode(repeat('ee', 32), 'hex'), ARRAY[decode('{opt}', 'hex')])"
        ),
    )
    .await;
    (hash, template_hash)
}

#[cfg(test)]
mod tests {
    use ferrotask_cds::artefact::Artefacts;
    use ferrotask_cds::load::LoadContext;
    use ferrotask_cds::set::ModuleSet;
    use ferrotask_testkit::seed::TEMPLATE;
    use ferrotask_tp::source::DefinitionSource;
    use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;

    use super::signed;

    struct NoPlans;

    impl DefinitionSource for NoPlans {
        fn definition(&self, _id: &str) -> Option<&ProcDefinition> {
            None
        }
    }

    #[test]
    fn the_a2b_variant_loads_under_its_signature() {
        let module = signed(TEMPLATE.as_bytes(), super::a2b);
        let artefacts = Artefacts::new([TEMPLATE.as_bytes().to_vec()]).unwrap();
        let context = LoadContext {
            keyring: &module.keyring,
            artefacts: &artefacts,
            definitions: &NoPlans,
        };
        if let Err(failure) = ModuleSet::default().load(&module.text, &context) {
            panic!("{failure:?}");
        }
    }

    #[test]
    fn the_suites_module_loads_under_its_signature() {
        let module = signed(TEMPLATE.as_bytes(), |_| {});
        let artefacts = Artefacts::new([TEMPLATE.as_bytes().to_vec()]).unwrap();
        let context = LoadContext {
            keyring: &module.keyring,
            artefacts: &artefacts,
            definitions: &NoPlans,
        };
        if let Err(failure) = ModuleSet::default().load(&module.text, &context) {
            panic!("{failure:?}");
        }
    }
}
