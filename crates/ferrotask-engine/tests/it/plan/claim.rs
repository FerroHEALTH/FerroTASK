// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Activation waits for the principal performer's claim, and the window
//! holds back an unclaimed task plan (TP §8.2.1, §8.2.2;
//! `docs/architecture.md` section 7.7).

use ferrotask_engine::plan::claim::{ClaimError, Claims, Performer};
use ferrotask_engine::plan::instance::{PlanError, PlanInstance};
use jiff::{SignedDuration, Timestamp};

use super::fixture::{after, group, hash, instant, moment_wait, task, terms, work_plan_of};

/// Two task plans: the first opens at activation, the second waits for a
/// moment a day on.
fn two_task_plans() -> PlanInstance {
    let now = group("at0001", &[task("at0002", "")], "");
    let tomorrow = group("at0003", &[task("at0004", &moment_wait("P1D", None))], "");
    PlanInstance::materialise(hash(), work_plan_of(&[now, tomorrow]), &terms(), start()).unwrap()
}

fn start() -> Timestamp {
    instant("2026-06-01T08:00:00Z")
}

fn minutes(at: Timestamp, minutes: i64) -> Timestamp {
    at.checked_add(SignedDuration::from_mins(minutes)).unwrap()
}

fn nurse() -> Performer {
    Performer::new("nurse")
}

#[test]
fn activation_without_the_claims_is_refused_naming_each_task_plan() {
    let mut instance = two_task_plans();
    let refused = instance.activate(&terms(), start(), &Claims::default());
    assert!(
        matches!(&refused, Err(PlanError::AwaitingClaims { task_plans }) if task_plans == &[0]),
        "the first task plan has a task in the window and no claim: {refused:?}"
    );
    assert!(
        instance.activation().is_none(),
        "a refused activation leaves the instance materialised"
    );
}

#[test]
fn a_task_plan_with_no_task_in_the_first_window_needs_no_claim_to_activate() {
    let mut instance = two_task_plans();
    let mut claims = Claims::default();
    claims
        .claim(0, nurse(), start(), terms().inactivity)
        .unwrap();
    assert!(
        instance.activate(&terms(), start(), &claims).is_ok(),
        "the second task plan opens a day on, past the twelve-hour window"
    );
}

#[test]
fn window_advance_holds_back_an_unclaimed_task_plan_and_a_claim_releases_it() {
    let mut instance = two_task_plans();
    let mut claims = Claims::default();
    claims
        .claim(0, nurse(), start(), terms().inactivity)
        .unwrap();
    instance.activate(&terms(), start(), &claims).unwrap();
    assert_eq!(
        Some(Vec::<u32>::new()),
        instance.held_back(&terms(), &claims, start()).ok(),
        "nothing is held back at activation"
    );
    let later = after(start(), 18);
    instance.advance(&terms(), later).unwrap();
    claims.claim(0, nurse(), later, terms().inactivity).unwrap();
    assert_eq!(
        Some(vec![1]),
        instance.held_back(&terms(), &claims, later).ok(),
        "the window reaches the second task plan, whose principal performer has not claimed it"
    );
    claims
        .claim(1, Performer::new("physician"), later, terms().inactivity)
        .unwrap();
    assert_eq!(
        Some(Vec::<u32>::new()),
        instance.held_back(&terms(), &claims, later).ok(),
        "the claim releases it"
    );
}

#[test]
fn a_de_allocation_restores_the_hold() {
    let mut instance = two_task_plans();
    let mut claims = Claims::default();
    claims
        .claim(0, nurse(), start(), terms().inactivity)
        .unwrap();
    instance.activate(&terms(), start(), &claims).unwrap();
    claims.release(0, &nurse()).unwrap();
    assert_eq!(
        Some(vec![0]),
        instance.held_back(&terms(), &claims, start()).ok(),
        "closing the worklist client is a de-allocation (TP §8.2.2)"
    );
}

#[test]
fn a_claim_that_is_not_renewed_lapses_as_a_de_allocation() {
    let mut instance = two_task_plans();
    let mut claims = Claims::default();
    claims
        .claim(0, nurse(), start(), terms().inactivity)
        .unwrap();
    instance.activate(&terms(), start(), &claims).unwrap();
    claims
        .renew(0, &nurse(), minutes(start(), 25), terms().inactivity)
        .unwrap();
    assert_eq!(
        Some(Vec::<u32>::new()),
        instance
            .held_back(&terms(), &claims, minutes(start(), 50))
            .ok(),
        "renewed within the thirty-minute inactivity time, the claim is live"
    );
    assert_eq!(
        Some(vec![0]),
        instance
            .held_back(&terms(), &claims, minutes(start(), 55))
            .ok(),
        "thirty minutes after the last renewal the claim has lapsed"
    );
    assert_eq!(
        Err(ClaimError::NotClaimed { task_plan: 0 }),
        claims.renew(0, &nurse(), minutes(start(), 56), terms().inactivity),
        "a lapsed claim is not renewed; the performer claims again"
    );
}

#[test]
fn a_live_claim_of_another_performer_is_refused() {
    let mut claims = Claims::default();
    claims
        .claim(0, nurse(), start(), terms().inactivity)
        .unwrap();
    assert_eq!(
        Err(ClaimError::ClaimedByAnother { task_plan: 0 }),
        claims.claim(
            0,
            Performer::new("physician"),
            minutes(start(), 1),
            terms().inactivity
        ),
        "one principal performer at a time"
    );
    assert!(
        claims
            .claim(
                0,
                Performer::new("physician"),
                minutes(start(), 31),
                terms().inactivity
            )
            .is_ok(),
        "once the first claim lapses, another performer claims"
    );
}

#[test]
fn held_back_before_activation_is_refused() {
    let instance = two_task_plans();
    assert!(
        matches!(
            instance.held_back(&terms(), &Claims::default(), start()),
            Err(PlanError::NotActive)
        ),
        "nothing is held back before the window opens"
    );
}
