// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The seeded CDR's documents read as the RM they state, and, behind
//! `FERROTASK_E2E=1`, a thousand compositions commit to the reference CDR.

use std::collections::BTreeSet;

use ferrotask_testkit::containers::{E2E_GATE, E2E_GATE_VALUE, cdr, e2e_enabled};
use ferrotask_testkit::seed::{
    COMPOSITION_ARCHETYPE, NOTE_ARCHETYPE, Plan, RM_VERSION, Seeder, TEMPLATE, TEMPLATE_ID, note,
    subject,
};
use openehr_rm::v1_2::composition::composition::Composition;

#[test]
fn a_note_reads_as_a_composition_of_the_seed_template() {
    let composition: Composition = serde_json::from_str(&note(61)).unwrap();
    let details = composition.archetype_details.as_ref().unwrap();
    assert_eq!(RM_VERSION, details.rm_version);
    assert_eq!(COMPOSITION_ARCHETYPE, details.archetype_id.value);
    assert_eq!(
        Some(TEMPLATE_ID),
        details.template_id.as_ref().map(|id| id.value.as_str())
    );
    let text = note(61);
    assert!(
        text.contains("2026-01-01T09:01:00Z"),
        "note 61 starts 61 minutes after the first"
    );
    assert!(text.contains("seeded note 61"));
    assert!(text.contains(NOTE_ARCHETYPE));
}

#[test]
fn the_template_states_the_ids_the_seed_commits_under() {
    assert!(TEMPLATE.contains(&format!("<value>{TEMPLATE_ID}</value>")));
    assert!(TEMPLATE.contains(&format!("<value>{COMPOSITION_ARCHETYPE}</value>")));
    assert!(TEMPLATE.contains(&format!("<value>{NOTE_ARCHETYPE}</value>")));
}

#[test]
fn each_subject_is_its_own_in_the_seed_namespace() {
    assert_ne!(subject(0), subject(1));
    assert_eq!("seeded-subject-7", subject(7).id());
}

#[tokio::test]
async fn the_seeder_commits_a_thousand_compositions_to_the_reference_cdr() {
    if !e2e_enabled() {
        eprintln!(
            "skipped the_seeder_commits_a_thousand_compositions_to_the_reference_cdr: set {E2E_GATE}={E2E_GATE_VALUE} to start the containers"
        );
        return;
    }
    let cdr = cdr().await.unwrap();
    let plan = Plan {
        ehrs: 10,
        compositions_per_ehr: 100,
        concurrency: 16,
    };
    let seeded = Seeder::new(cdr.base_url())
        .unwrap()
        .seed(&plan)
        .await
        .unwrap();
    eprintln!(
        "seeded {} compositions in {} EHRs in {:?}",
        seeded.compositions(),
        seeded.ehrs.len(),
        seeded.elapsed
    );
    assert_eq!(1000, seeded.compositions());
    let ehrs: BTreeSet<_> = seeded.ehrs.iter().map(|ehr| ehr.ehr_id.clone()).collect();
    assert_eq!(10, ehrs.len(), "one EHR per subject");
    let versions: BTreeSet<_> = seeded
        .ehrs
        .iter()
        .flat_map(|ehr| ehr.versions.iter().cloned())
        .collect();
    assert_eq!(1000, versions.len(), "one version per composition");
}
