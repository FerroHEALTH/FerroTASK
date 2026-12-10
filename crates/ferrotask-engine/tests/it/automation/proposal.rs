// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A proposal and its confirmation (`docs/architecture.md` sections 7.8 and
//! 10.1).

use std::collections::BTreeSet;

use ferrotask_engine::automation::proposal::{ConfirmRefused, Confirmer, Proposal};

/// What a resume proposal shows: the tasks it cancels and makes available.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    cancels: BTreeSet<&'static str>,
    makes_available: BTreeSet<&'static str>,
}

fn shown(cancels: &[&'static str]) -> Shown {
    Shown {
        cancels: cancels.iter().copied().collect(),
        makes_available: BTreeSet::from(["task.review"]),
    }
}

fn proposal() -> Proposal<Shown> {
    Proposal {
        path: "/definition/task[2]/resume_action".to_owned(),
        effect: shown(&["task.draw"]),
    }
}

fn person() -> Confirmer {
    Confirmer::Person("practitioner-test-1".to_owned())
}

#[test]
fn a_person_confirms_the_effect_the_proposal_showed() {
    let confirmed = proposal()
        .confirm(person(), shown(&["task.draw"]))
        .expect("the confirmation holds");
    assert_eq!(confirmed.by(), "practitioner-test-1");
    assert_eq!(confirmed.effect(), &shown(&["task.draw"]));
}

#[test]
fn nothing_but_a_person_confirms_a_proposal() {
    assert_eq!(
        proposal().confirm(Confirmer::NonHuman, shown(&["task.draw"])),
        Err(ConfirmRefused::NotAPerson)
    );
}

#[test]
fn a_changed_effect_is_refused_with_the_new_one_which_may_be_confirmed() {
    let now = shown(&["task.draw", "task.label"]);
    let refused = proposal().confirm(person(), now.clone());
    assert_eq!(refused, Err(ConfirmRefused::Changed { now: now.clone() }));
    let again = Proposal {
        effect: now.clone(),
        ..proposal()
    };
    assert_eq!(again.confirm(person(), now.clone()).unwrap().effect(), &now);
}

#[test]
fn a_confirmation_debug_names_no_person() {
    let confirmed = proposal().confirm(person(), shown(&["task.draw"])).unwrap();
    let rendered = format!("{confirmed:?} {:?}", person());
    assert!(!rendered.contains("practitioner-test-1"), "{rendered}");
}
