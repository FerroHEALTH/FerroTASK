// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Guideline sets (`docs/architecture.md` section 6.5, FerroTASK #49):
//! members in the order of their output-to-input edges, a cycle refused,
//! outputs passed in memory, a member that does not apply skipped, and no
//! guideline outside a set seeing another's outputs.

use std::future::Future;
use std::sync::Mutex;

use ferrotask_engine::decision::digest::{DigestKey, KeyRing};
use ferrotask_engine::decision::{
    Actor, ArtefactRef, Automation, AutomationClass, Outcome, Snapshots,
};
use ferrotask_engine::gdl2::evaluate::{DataPort, Evaluated, Evaluation, Read, evaluate};
use ferrotask_engine::gdl2::program::{Program, ReadPlan};
use ferrotask_engine::gdl2::set::{GuidelineSet, Member, SetError};
use ferrotask_engine::halt::Halts;
use ferrotask_testkit::terminology::FixtureTerminology;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use openehr_cds::v2_0::expression::operator_kind::OperatorKind;

use crate::gdl2::build::{
    BOOLEAN, Gdl, QUANTITY, SCORE, bin, boolean, compiled, quantity, set, var,
};

/// A CDR that holds nothing and counts its reads.
#[derive(Debug, Default)]
struct Empty(Mutex<usize>);

#[derive(Debug, thiserror::Error)]
#[error("the fixture read failed")]
struct ReadFailed;

impl DataPort for Empty {
    type Error = ReadFailed;

    fn read(
        &self,
        _ehr_id: &str,
        _plan: &ReadPlan,
    ) -> impl Future<Output = Result<Read, ReadFailed>> + Send {
        *self.0.lock().unwrap() += 1;
        std::future::ready(Ok(Read::Entries(Vec::new())))
    }
}

fn named(mut gdl: Gdl, id: &str) -> Gdl {
    gdl.guideline.id = id.to_owned();
    gdl
}

/// A guideline that writes the score.
fn producer(id: &str) -> Gdl {
    named(
        Gdl::new().output("gt0002", &[("gt0020", SCORE)]).rule(
            "gt0100",
            1,
            None,
            vec![set("gt0020", quantity(7.0, "g"))],
        ),
        id,
    )
}

/// A guideline that reads the score and writes the quantity.
fn consumer(id: &str) -> Gdl {
    named(
        Gdl::new()
            .input("gt0001", &[("gt0050", SCORE)])
            .output("gt0002", &[("gt0020", QUANTITY)])
            .rule(
                "gt0100",
                1,
                Some(vec![bin(
                    OperatorKind::GreaterThan,
                    var("gt0050"),
                    quantity(5.0, "g"),
                )]),
                vec![set("gt0020", quantity(1.0, "g"))],
            ),
        id,
    )
}

fn member(program: &Program) -> Member<'_> {
    Member {
        program,
        artefact: ArtefactRef {
            id: program.id.clone(),
            version_label: "v1".to_owned(),
            content_hash: program.key.artefact.as_str().to_owned(),
        },
    }
}

fn template<'a>(
    program: &'a Program,
    keys: &'a KeyRing,
    instant: &'a jiff::ZonedDateTime,
) -> Evaluation<'a> {
    Evaluation {
        program,
        artefact: member(program).artefact,
        ehr_id: "ehr-under-test",
        instant,
        keys,
        snapshots: Snapshots::Off,
        automation: Automation {
            class: AutomationClass::A2a,
            grant: None,
        },
        actor: Actor::Process {
            process: "test".to_owned(),
            approver: "approver".to_owned(),
        },
        halts: &NO_HALTS,
    }
}

fn rule(evaluated: &Evaluated) -> Outcome {
    evaluated
        .record
        .rules
        .iter()
        .find(|r| r.rule == "gt0100")
        .unwrap()
        .outcome
}

#[tokio::test]
async fn a_set_orders_its_members_by_their_edges_then_by_id() {
    let b = compiled(&consumer("a_consumer.v1")).await.unwrap();
    let a = compiled(&producer("z_producer.v1")).await.unwrap();
    let c = compiled(&producer("m_other.v1")).await.unwrap();
    let set = GuidelineSet::new(vec![member(&b), member(&a), member(&c)]).unwrap();
    assert_eq!(
        vec!["m_other.v1", "z_producer.v1", "a_consumer.v1"],
        set.order()
    );
}

#[tokio::test]
async fn a_cycle_refuses_the_set_and_names_it() {
    let one = named(
        Gdl::new()
            .input("gt0001", &[("gt0050", SCORE)])
            .output("gt0002", &[("gt0020", BOOLEAN)]),
        "one.v1",
    );
    let two = named(
        Gdl::new()
            .input("gt0001", &[("gt0050", BOOLEAN)])
            .output("gt0002", &[("gt0020", SCORE)]),
        "two.v1",
    );
    let (one, two) = (compiled(&one).await.unwrap(), compiled(&two).await.unwrap());
    assert_eq!(
        Err(SetError::Cycle {
            members: vec!["one.v1".to_owned(), "two.v1".to_owned()]
        }),
        GuidelineSet::new(vec![member(&one), member(&two)]).map(|s| s.order().len())
    );
}

#[tokio::test]
async fn an_output_passes_in_memory_to_the_next_member() {
    let a = compiled(&producer("a.v1")).await.unwrap();
    let b = compiled(&consumer("b.v1")).await.unwrap();
    let set = GuidelineSet::new(vec![member(&b), member(&a)]).unwrap();
    let keys = KeyRing::new(DigestKey::new("k1", &[7u8; 32]).unwrap());
    let instant = Timestamp::from_second(1_765_324_800)
        .unwrap()
        .to_zoned_datetime(TimeZone::UTC);
    let cdr = Empty::default();
    let results = set
        .evaluate(
            &template(&a, &keys, &instant),
            &cdr,
            &FixtureTerminology::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        Outcome::Fired,
        rule(&results[1]),
        "the consumer read the producer's score"
    );
    assert_eq!(
        0,
        *cdr.0.lock().unwrap(),
        "nothing was read back from the CDR"
    );
}

#[tokio::test]
async fn a_member_that_does_not_apply_produces_nothing_and_the_set_moves_on() {
    let a = named(
        Gdl::new()
            .output("gt0002", &[("gt0020", SCORE)])
            .input("gt0003", &[("gt0030", BOOLEAN)])
            .pre(bin(OperatorKind::Equality, var("gt0030"), boolean(true)))
            .rule("gt0100", 1, None, vec![set("gt0020", quantity(7.0, "g"))]),
        "a.v1",
    );
    let a = compiled(&a).await.unwrap();
    let b = compiled(&consumer("b.v1")).await.unwrap();
    let set = GuidelineSet::new(vec![member(&a), member(&b)]).unwrap();
    let keys = KeyRing::new(DigestKey::new("k1", &[7u8; 32]).unwrap());
    let instant = Timestamp::from_second(1_765_324_800)
        .unwrap()
        .to_zoned_datetime(TimeZone::UTC);
    let results = set
        .evaluate(
            &template(&a, &keys, &instant),
            &Empty::default(),
            &FixtureTerminology::new(),
        )
        .await
        .unwrap();
    assert_eq!(2, results.len());
    assert!(!results[0].applies);
    assert_eq!(Outcome::Unknown, rule(&results[1]), "the score is absent");
}

#[tokio::test]
async fn a_guideline_outside_a_set_never_sees_another_s_outputs() {
    let b = compiled(&consumer("b.v1")).await.unwrap();
    let keys = KeyRing::new(DigestKey::new("k1", &[7u8; 32]).unwrap());
    let instant = Timestamp::from_second(1_765_324_800)
        .unwrap()
        .to_zoned_datetime(TimeZone::UTC);
    let alone = evaluate(
        template(&b, &keys, &instant),
        &Empty::default(),
        &FixtureTerminology::new(),
    )
    .await
    .unwrap();
    assert_eq!(Outcome::Unknown, rule(&alone));
}

#[tokio::test]
async fn a_fed_binding_applies_its_read_filter_in_memory() {
    let a = compiled(&producer("a.v1")).await.unwrap();
    let b = named(
        Gdl::new()
            .binding(
                "gt0001",
                "INPUT",
                &[("gt0050", SCORE)],
                vec![crate::gdl2::build::assert(bin(
                    OperatorKind::GreaterThan,
                    var("gt0050"),
                    quantity(10.0, "g"),
                ))],
            )
            .rule(
                "gt0100",
                1,
                Some(vec![bin(
                    OperatorKind::GreaterThan,
                    var("gt0050"),
                    quantity(5.0, "g"),
                )]),
                vec![],
            ),
        "b.v1",
    );
    let b = compiled(&b).await.unwrap();
    let set = GuidelineSet::new(vec![member(&a), member(&b)]).unwrap();
    let keys = KeyRing::new(DigestKey::new("k1", &[7u8; 32]).unwrap());
    let instant = Timestamp::from_second(1_765_324_800)
        .unwrap()
        .to_zoned_datetime(TimeZone::UTC);
    let results = set
        .evaluate(
            &template(&a, &keys, &instant),
            &Empty::default(),
            &FixtureTerminology::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        Outcome::Unknown,
        rule(&results[1]),
        "7 g fails the > 10 g filter, so absent"
    );
}

#[tokio::test]
async fn a_fed_binding_never_reads_the_cdr_even_when_its_producer_does_not_apply() {
    let a = named(
        Gdl::new()
            .output("gt0002", &[("gt0020", SCORE)])
            .pre(boolean(false))
            .rule("gt0100", 1, None, vec![set("gt0020", quantity(7.0, "g"))]),
        "a.v1",
    );
    let a = compiled(&a).await.unwrap();
    let b = compiled(&consumer("b.v1")).await.unwrap();
    let set = GuidelineSet::new(vec![member(&a), member(&b)]).unwrap();
    let keys = KeyRing::new(DigestKey::new("k1", &[7u8; 32]).unwrap());
    let instant = Timestamp::from_second(1_765_324_800)
        .unwrap()
        .to_zoned_datetime(TimeZone::UTC);
    let cdr = Empty::default();
    set.evaluate(
        &template(&a, &keys, &instant),
        &cdr,
        &FixtureTerminology::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        0,
        *cdr.0.lock().unwrap(),
        "one binding, read from memory only"
    );
}

#[tokio::test]
async fn a_cycle_names_only_its_own_members() {
    let one = named(
        Gdl::new()
            .input("gt0001", &[("gt0050", SCORE)])
            .output("gt0002", &[("gt0020", BOOLEAN)]),
        "one.v1",
    );
    let two = named(
        Gdl::new()
            .input("gt0001", &[("gt0050", BOOLEAN)])
            .output("gt0002", &[("gt0020", SCORE)]),
        "two.v1",
    );
    let downstream = named(
        Gdl::new().input("gt0001", &[("gt0050", BOOLEAN)]),
        "three.v1",
    );
    let (one, two, downstream) = (
        compiled(&one).await.unwrap(),
        compiled(&two).await.unwrap(),
        compiled(&downstream).await.unwrap(),
    );
    assert_eq!(
        Err(SetError::Cycle {
            members: vec!["one.v1".to_owned(), "two.v1".to_owned()]
        }),
        GuidelineSet::new(vec![member(&one), member(&two), member(&downstream)])
            .map(|s| s.order().len())
    );
}

/// No switch is on.
static NO_HALTS: Halts = Halts::none();
