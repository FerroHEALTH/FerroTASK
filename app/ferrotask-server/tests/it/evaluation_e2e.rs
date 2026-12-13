// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A CDS 3.0.0 decision module evaluated over the compositions the
//! reference CDR holds (`docs/architecture.md` section 16, end to end; CDS
//! 3.0.0 draft master10, "The evaluation service"): the module loads
//! against the template the CDR serves, its deployment registers the stored
//! query of its data requirement, and `evaluate` reads exactly the
//! evaluated EHR's committed notes through that query, keeps the result as
//! a sealed decision record and answers it through `get_result`. Each case
//! says it skipped and returns at once without `FERROTASK_E2E=1`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::{Future, ready};
use std::sync::Arc;

use ferrotask_cdr::adapter::ItsRestCdr;
use ferrotask_cds::artefact::Artefacts;
use ferrotask_cds::evaluate::terminology::{Answer, Question, TerminologyServer};
use ferrotask_cds::load::LoadContext;
use ferrotask_cds::set::{LoadedModule, ModuleSet};
use ferrotask_cds::trust::Keyring;
use ferrotask_engine::cdr::{CdrPort, EhrId, Template, TemplateId};
use ferrotask_server::deploy::{Deployer, Request};
use ferrotask_server::evaluation::{Deployed, Service, StoreResults};
use ferrotask_store::history;
use ferrotask_store::seal::{Kek, LookupKey, LookupKeys};
use ferrotask_testkit::containers::cdr;
use ferrotask_testkit::seed::{NOTE_ARCHETYPE, NOTE_TEXT_PATH, TEMPLATE_ID};
use ferrotask_tp::source::DefinitionSource;
use openehr_base::v1_3::base_types::identification::hier_object_id::HierObjectId;
use openehr_base::v1_3::foundation_types::time::iso8601_date_time::Iso8601DateTime;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::evaluation_status::EvaluationStatus;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use serde_json::value::RawValue;
use uuid::Uuid;

use crate::deploy_e2e::approve;
use crate::reference_cdr_e2e::{adapter, seeded};
use crate::settings_e2e::{admitted, deviates_on_ehrbase, stores};

const TEMPLATE_HASH: [u8; 32] = [0xe7; 32];

/// The notes each seeded EHR holds.
const NOTES: usize = 3;

/// A calculator module over the seeded notes: one data requirement on the
/// note archetype of the seed's template, and one output that counts them.
pub(crate) fn module() -> String {
    format!(
        r#"{{
  "_type": "DECISION_MODULE",
  "id": {{"_type": "MODULE_ID", "value": "org.ferrotask::e2e_notes.v0.1.0-alpha.1"}},
  "kind": "calculator",
  "lifecycle_state": "development",
  "language_version": "3.0.0-draft",
  "rm_release": "1.2.0",
  "original_language": {{"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"}},
  "description": {{
    "_type": "RESOURCE_DESCRIPTION",
    "original_author": {{"name": "FerroTASK test content"}},
    "lifecycle_state": "development",
    "details": [{{
      "_type": "RESOURCE_DESCRIPTION_ITEM",
      "language": {{"_type": "Terminology_code", "terminology_id": "ISO_639-1", "code_string": "en"}},
      "purpose": "Count the synthetic notes the end-to-end seed commits, for tests only.",
      "misuse": "Not for clinical use."
    }}]
  }},
  "lifecycle": {{"_type": "LIFECYCLE_RECORD", "experimental": true}},
  "intended_use": {{
    "_type": "INTENDED_USE",
    "population": "population_text",
    "intended_users": ["users_tests"],
    "automation_ceiling": "proposal"
  }},
  "data_requirements": [{{
    "_type": "DATA_REQUIREMENT",
    "name": "notes",
    "archetype_id": "{NOTE_ARCHETYPE}",
    "template_id": "{TEMPLATE_ID}",
    "elements": [{{"_type": "ELEMENT_BINDING", "name": "text", "path": "{NOTE_TEXT_PATH}", "rm_type": "DV_TEXT"}}],
    "cardinality": "many"
  }}],
  "outputs": [{{
    "_type": "OUTPUT_DEFINITION",
    "name": "note_count",
    "type": "Integer",
    "expression": "count(notes)",
    "action_class": "observation_note"
  }}],
  "terminology": {{
    "_type": "MODULE_TERMINOLOGY",
    "term_definitions": [{{
      "_type": "TERM_SET",
      "language": "en",
      "terms": [
        {{"_type": "TERM", "code": "notes", "text": "Seeded notes"}},
        {{"_type": "TERM", "code": "text", "text": "Note text"}},
        {{"_type": "TERM", "code": "note_count", "text": "Number of notes"}},
        {{"_type": "TERM", "code": "population_text", "text": "Synthetic test subjects"}},
        {{"_type": "TERM", "code": "users_tests", "text": "The end-to-end tests"}}
      ]
    }}]
  }},
  "dependencies": {{
    "_type": "DEPENDENCY_MANIFEST",
    "rm_release": "1.2.0",
    "artefacts": [
      {{"_type": "ARTEFACT_PIN", "kind": "archetype", "id": "{NOTE_ARCHETYPE}"}},
      {{"_type": "ARTEFACT_PIN", "kind": "operational_template", "id": "{TEMPLATE_ID}"}}
    ]
  }}
}}"#
    )
}

/// No Task Planning definition: the module activates no plan.
struct NoPlans;

impl DefinitionSource for NoPlans {
    fn definition(&self, _id: &str) -> Option<&ProcDefinition> {
        None
    }
}

/// A terminology server the module never asks: it uses no terminology
/// function, so any question is a failure of the test.
struct NoTerminology;

/// A question [`NoTerminology`] was asked.
#[derive(Debug)]
struct Asked;

impl fmt::Display for Asked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the module asked a terminology question")
    }
}

impl std::error::Error for Asked {}

impl TerminologyServer for NoTerminology {
    type Error = Asked;

    fn ask(&self, _question: &Question) -> impl Future<Output = Result<Answer, Asked>> + Send {
        ready(Err(Asked))
    }
}

fn lookup() -> LookupKeys {
    LookupKeys::new(vec![LookupKey::new("lookup-a", &[0x6c; 32]).unwrap()]).unwrap()
}

fn kek() -> Kek {
    Kek::new("kek-a", &[0x4b; 32]).unwrap()
}

/// Loads the module against the template the CDR serves.
async fn loaded(adapter: &ItsRestCdr) -> Arc<LoadedModule> {
    let Template::Adl14(xml) = adapter
        .template(&TemplateId::Adl14(TEMPLATE_ID.to_owned()))
        .await
        .unwrap()
    else {
        panic!("an ADL 1.4 template");
    };
    let artefacts = Artefacts::new([xml.into_bytes()]).unwrap();
    let context = LoadContext {
        keyring: &Keyring::default(),
        artefacts: &artefacts,
        definitions: &NoPlans,
    };
    ModuleSet::default().load(&module(), &context).unwrap()
}

/// A request to evaluate `module` for `ehr` now, for no clinical use.
fn request(module: &LoadedModule, ehr: &EhrId) -> EvaluationRequest {
    let instant: Iso8601DateTime = serde_json::from_str(
        r#"{"_type": "Iso8601_date_time", "value": "2026-12-11T10:00:00+01:00"}"#,
    )
    .unwrap();
    EvaluationRequest {
        module: module.module().id.clone(),
        subject: HierObjectId::new(ehr.as_str()).unwrap(),
        time_zone: "Europe/Amsterdam".to_owned(),
        inputs: None,
        parameters: None,
        clinical_use: false,
        requested_by: "e2e-clinician".to_owned(),
        requested_time: instant.clone(),
        instant,
        request_id: Some("e2e-evaluation".to_owned()),
        context: None,
    }
}

#[tokio::test]
async fn a_decision_module_evaluates_over_the_compositions_the_cdr_holds() {
    if !admitted("a_decision_module_evaluates_over_the_compositions_the_cdr_holds") {
        return;
    }
    // A deployment registers the requirement's stored query, whose name EHRbase
    // answers with the version appended (#655).
    deviates_on_ehrbase(
        &[655],
        "a_decision_module_evaluates_over_the_compositions_the_cdr_holds",
        async move {
            let cdr = cdr().await.unwrap();
            let seed = seeded(&cdr, 2, NOTES).await;
            let adapter = adapter(&cdr);
            let module = loaded(&adapter).await;
            let hash = module.content_hash();
            let stores = stores().await;
            approve(&stores, &hash, &TEMPLATE_HASH, "approved").await;
            let queries: Vec<_> = module
                .requirements()
                .iter()
                .map(|requirement| requirement.stored_query(&hash))
                .collect();
            let settings =
                RawValue::from_string(r#"{"hooks":["patient-view"]}"#.to_owned()).unwrap();
            Deployer::new(stores.application.clone(), stores.lane(&stores.application))
                .deploy(
                    &adapter,
                    &Request {
                        deployment: None,
                        artefact_hash: hash,
                        template_hashes: vec![TEMPLATE_HASH],
                        stored_queries: &queries,
                        watches: &[],
                        settings: &settings,
                        set_by: "deployer",
                    },
                )
                .await
                .unwrap();
            let mut service = Service::new(
                StoreResults::new(stores.application.pool().clone(), lookup(), kek()),
                "ferrotask e2e",
                "2026a",
            );
            service.serve(
                Arc::clone(&module),
                Deployed {
                    parameters: BTreeMap::new(),
                    data_category: "notes".to_owned(),
                },
            );
            let evaluated = &seed.ehrs[0];
            let uid = service
                .evaluate(
                    request(&module, &evaluated.ehr_id),
                    &adapter,
                    &NoTerminology,
                )
                .await
                .unwrap();
            let result = service.get_result(&uid, &adapter).await.unwrap();
            assert_eq!(EvaluationStatus::Completed, result.status, "{result:?}");
            let count = result
                .outputs
                .iter()
                .flatten()
                .find(|output| output.name == "note_count")
                .expect("the module's output");
            assert_eq!(
                Some(NOTES.to_string()),
                count.value,
                "the output counts the EHR's committed notes"
            );
            let read: BTreeSet<String> = result
                .inputs
                .iter()
                .flatten()
                .map(|input| {
                    input
                        .version_uid
                        .as_ref()
                        .expect("an input read from the CDR names its version")
                        .value()
                        .to_owned()
                })
                .collect();
            let committed: BTreeSet<String> = evaluated
                .versions
                .iter()
                .map(|version| version.as_str().to_owned())
                .collect();
            assert_eq!(
                committed, read,
                "the result names every note of the evaluated EHR and no other's"
            );
            let rows = history::rows(
                stores.application.pool(),
                Uuid::parse_str(uid.value()).unwrap(),
            )
            .await
            .unwrap();
            assert_eq!(1, rows.len(), "one decision record");
            assert!(rows[0].key_id.is_some(), "sealed under the subject's key");
        },
    )
    .await;
}
