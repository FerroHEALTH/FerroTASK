// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The data the screenshots show: the drafts' worked examples as the
//! artefacts, executions of the example work plan over its own plan items,
//! and invented operations data, every name and id made up for the capture
//! and none of them a patient's.
//!
//! The example work plan is the PROC 2.0.0 draft's
//! `examples/sepsis_screening.work_plan.json`, and the modules are the CDS
//! 3.0.0 draft's `examples/sepsis_screen.module.json` and
//! `examples/cha2ds2_vasc.module.json`, read whole from `docs/drafts/`.

use ferrotask_operator_api::artefact::{
    Approval, ApprovalRecord, ApprovalState, Artefact, Described, Grant, Handled, Handling,
    LoadReport, Move, MoveKind,
};
use ferrotask_operator_api::execution::{
    ExecutionCounts, ExecutionPage, ExecutionSummary, ItemExecution, ItemKind, TaskPlanExecution,
    WorkPlanExecution,
};
use ferrotask_operator_api::governance::{
    ActionPage, ArtefactRate, CommitPointPage, CommitQueue, DeliveryQueue, DeploymentPage,
    DeploymentSummary, DispatchQueue, JournalQueue, OperatorAction, QueueReport, RatePage,
    SchedulerState, WaitingCommit, WaitingState,
};
use ferrotask_operator_api::halt::{Halts, HeldCommit};
use ferrotask_operator_api::history::{EventClass, HistoryEvent, HistoryPage};
use ferrotask_operator_api::paths::{OPERATOR, REST};
use ferrotask_operator_api::settings::GroupValue;
use ferrotask_operator_api::settings::schema::{ArtefactKind, Groups};
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::governance::json;

/// The PROC 2.0.0 draft's worked example work plan.
const WORK_PLAN_JSON: &str =
    include_str!("../../../../docs/drafts/proc/examples/sepsis_screening.work_plan.json");

/// The CDS 3.0.0 draft's worked sepsis screening module.
const SEPSIS_JSON: &str =
    include_str!("../../../../docs/drafts/cds/examples/sepsis_screen.module.json");

/// The CDS 3.0.0 draft's worked stroke risk module.
const STROKE_JSON: &str =
    include_str!("../../../../docs/drafts/cds/examples/cha2ds2_vasc.module.json");

/// The invented task definition the library shows, published.
const TASK_DEFINITION_JSON: &str = include_str!("../fixtures/library_task_definition.json");

/// The example work plan's identifier.
pub(crate) const WORK_PLAN: &str =
    "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v1.0.0-alpha";

/// The identifier of the published version of the example work plan before
/// it, which its comparison opens with.
pub(crate) const WORK_PLAN_EARLIER: &str =
    "org.example.hospital::openEHR-PROC-WORK_PLAN.sepsis_screening.v0.9.0";

/// The task definition's identifier.
pub(crate) const TASK_DEFINITION: &str =
    "org.example.hospital::openEHR-PROC-TASK_DEFINITION.take_blood_cultures.v1.0.0";

/// The sepsis screening module's identifier.
pub(crate) const SEPSIS: &str = "org.example::sepsis_screen.v1.2.0";

/// The stroke risk module's identifier.
pub(crate) const STROKE: &str = "org.example::cha2ds2_vasc.v1.0.0-rc.1";

/// The execution the instance pages show.
pub(crate) const EXECUTION: &str = "3f1d2c4b-0000-4000-8000-00000000e001";

/// The plan execution of [`EXECUTION`].
const PLAN_EXECUTION: &str = "3f1d2c4b-0000-4000-8000-00000000f001";

/// The settings group whose page is shown.
pub(crate) const SETTING: &str = "retention";

/// The content hash of each artefact, invented for the capture.
const HASHES: [(&str, &str); 5] = [
    (WORK_PLAN, "9c4e1f0a7b3d"),
    (WORK_PLAN_EARLIER, "4b7d20e91a6c"),
    (TASK_DEFINITION, "0f1e2d3c4b5a"),
    (SEPSIS, "51ab07c2e9f4"),
    (STROKE, "d2e8a63f10bc"),
];

/// The content hash of the artefact `id`.
fn hash(id: &str) -> String {
    HASHES
        .iter()
        .find(|(named, _)| *named == id)
        .map(|(_, hash)| (*hash).to_owned())
        .expect("an artefact of the seed")
}

/// `id` as one segment of a path, as the console writes it.
pub(crate) fn encoded(id: &str) -> String {
    url::form_urlencoded::byte_serialize(id.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// The listing of the artefact `id` of `kind` by `author`, in `state`.
fn artefact(id: &str, kind: ArtefactKind, author: &str, state: ApprovalState) -> Artefact {
    Artefact {
        content_hash: hash(id),
        kind,
        declared_id: id.to_owned(),
        version_label: id
            .rsplit_once(".v")
            .map_or("", |(_, version)| version)
            .to_owned(),
        authors: vec![author.to_owned()],
        approval_state: state,
        uploaded_at: String::from("2026-12-01T09:00:00Z"),
    }
}

/// Every artefact, as the definitions listing shows them.
fn artefacts() -> Vec<Artefact> {
    vec![
        artefact(
            WORK_PLAN_EARLIER,
            ArtefactKind::Tp,
            "FerroHEALTH example author",
            ApprovalState::Approved,
        ),
        artefact(
            WORK_PLAN,
            ArtefactKind::Tp,
            "FerroHEALTH example author",
            ApprovalState::Approved,
        ),
        artefact(
            TASK_DEFINITION,
            ArtefactKind::Tp,
            "Example Clinical Content Team",
            ApprovalState::Approved,
        ),
        artefact(
            SEPSIS,
            ArtefactKind::Cds,
            "FerroHEALTH example author",
            ApprovalState::Approved,
        ),
        artefact(
            STROKE,
            ArtefactKind::Cds,
            "Example Clinical Content Team",
            ApprovalState::Draft,
        ),
    ]
}

/// The published version of the example work plan before it: the same
/// plan under its own identifier with the screening plan named otherwise
/// and without its choice of what follows a likely sepsis.
#[expect(
    clippy::disallowed_types,
    reason = "the seed derives the earlier version from the example as the JSON the server serves"
)]
fn earlier_work_plan() -> String {
    let mut plan: serde_json::Value =
        serde_json::from_str(WORK_PLAN_JSON).expect("the example is JSON");
    plan["definition_id"]["value"] = serde_json::Value::from(WORK_PLAN_EARLIER);
    plan["description"]["lifecycle_state"] = serde_json::Value::from("published");
    plan["plans"][0]["name"]["value"] = serde_json::Value::from("Sepsis screening");
    plan["plans"][0]["body"]["members"]
        .as_array_mut()
        .expect("the example plan has members")
        .retain(|member| member["id"] != "if_likely");
    plan.to_string()
}

/// The artefact `id` with its definition `text`.
fn described(id: &str, text: &str) -> String {
    let listing = artefacts()
        .into_iter()
        .find(|artefact| artefact.declared_id == id)
        .expect("an artefact of the seed");
    json(&Described {
        artefact: listing,
        definition: serde_json::value::RawValue::from_string(text.to_owned())
            .expect("the example is JSON"),
    })
}

/// The approval of the artefact `id` by an invented approver, confirming
/// the action class of each output of its load report.
fn approval(id: &str, uid: &str, at: &str) -> ApprovalRecord {
    let action_classes = report(id)
        .outputs
        .into_iter()
        .filter_map(|handled| handled.output.zip(handled.class))
        .collect();
    ApprovalRecord::Approval(Approval {
        uid: uid.to_owned(),
        artefact: hash(id),
        state: String::from("approved"),
        approver: String::from("example-approver"),
        role: String::from("clinical_approver"),
        at: at.to_owned(),
        reason: String::from("Example approval for the screenshots"),
        risk_reference: String::from("RISK-2026-014"),
        action_classes,
        templates: Vec::new(),
    })
}

/// The approval and grant records of the artefact `id`.
fn records(id: &str) -> Vec<ApprovalRecord> {
    match id {
        SEPSIS => vec![
            approval(id, "11", "2026-12-02T10:00:00Z"),
            ApprovalRecord::Grant(Grant {
                uid: String::from("grant-3"),
                artefact: hash(id),
                state: String::from("enabled"),
                withdraws: None,
                outputs: vec![String::from("qsofa_score")],
                tasks: Vec::new(),
                approver: String::from("example-approver"),
                at: String::from("2026-12-02T11:00:00Z"),
                reason: String::from("Example grant for the screenshots"),
                risk_reference: String::from("RISK-2026-015"),
                art22: String::from("law"),
                art9: String::from("substantial_public_interest"),
                measures_reference: String::from("M-2026-07"),
                assessment_reference: String::from("DPIA-2026-03"),
                templates: Vec::new(),
            }),
        ],
        WORK_PLAN => vec![approval(id, "12", "2026-12-02T12:00:00Z")],
        _ => Vec::new(),
    }
}

/// One handled output of a load report.
fn output(index: usize, name: &str, class: &str, handling: Handling) -> Handled {
    Handled {
        path: format!("/outputs/{index}"),
        output: Some(name.to_owned()),
        class: Some(class.to_owned()),
        operation: None,
        handling,
    }
}

/// The automation policy's load report of the artefact `id`.
fn report(id: &str) -> LoadReport {
    let (outputs, a2b) = match id {
        SEPSIS => (
            vec![
                output(0, "qsofa_score", "score", Handling::Grantable),
                output(1, "sepsis_likely", "observation_note", Handling::Proposal),
            ],
            vec![String::from("qsofa_score")],
        ),
        STROKE => (
            vec![output(0, "cha2ds2_vasc", "score", Handling::Grantable)],
            vec![String::from("cha2ds2_vasc")],
        ),
        _ => (Vec::new(), Vec::new()),
    };
    // NOTE: PROC 2.0.0 draft, "Engine moves, confirmation and the never-list": the example's
    // choice reads the patient-derived `sepsis_likely`, so a person confirms it.
    let moves = if id == WORK_PLAN {
        vec![Move {
            path: String::from("/plans/0/body/members/1"),
            kind: MoveKind::Choice,
            confirmation: Some(String::from("required")),
            person_confirms: true,
            authorisation_lifts: false,
        }]
    } else {
        Vec::new()
    };
    LoadReport {
        outputs,
        dispatches: Vec::new(),
        a2b,
        refusals: Vec::new(),
        moves,
    }
}

/// One item execution of [`EXECUTION`].
fn item(kind: ItemKind, id: &str, state: &str, times: [Option<&str>; 3]) -> ItemExecution {
    let [available, start, end] = times.map(|time| time.map(str::to_owned));
    ItemExecution {
        kind,
        uid: format!("3f1d2c4b-{id}"),
        plan_execution: String::from(PLAN_EXECUTION),
        item_id: id.to_owned(),
        execution_number: 1,
        iteration: None,
        parent: None,
        retry_of: None,
        started_execution: None,
        state: state.to_owned(),
        available_time: available,
        earliest_start: None,
        due_time: None,
        start_time: start,
        end_time: end,
        priority: None,
        chosen_branch: None,
        added_items: Vec::new(),
    }
}

/// An execution of the example work plan: the screen done, sepsis judged
/// likely, the cultures taken and the first antibiotic dose due.
fn execution() -> WorkPlanExecution {
    let mut choice = item(
        ItemKind::GroupExecution,
        "if_likely",
        "completed",
        [None, None, Some("2026-12-16T08:04:00Z")],
    );
    choice.chosen_branch = Some(String::from("likely"));
    let mut antibiotic = item(
        ItemKind::TaskExecution,
        "first_antibiotic",
        "available",
        [Some("2026-12-16T08:22:00Z"), None, None],
    );
    antibiotic.due_time = Some(String::from("2026-12-16T09:22:00Z"));
    WorkPlanExecution {
        uid: String::from(EXECUTION),
        definition: String::from(WORK_PLAN),
        replaces: None,
        replaced_by: None,
        status: String::from("active"),
        created_time: String::from("2026-12-16T08:00:00Z"),
        activation_time: Some(String::from("2026-12-16T08:00:01Z")),
        timeline_origin: Some(String::from("2026-12-16T08:00:01Z")),
        termination_time: None,
        plans: vec![TaskPlanExecution {
            uid: String::from(PLAN_EXECUTION),
            work_plan_execution: String::from(EXECUTION),
            plan_id: String::from("screening"),
            execution_number: 1,
            started_by: None,
            status: String::from("active"),
            start_time: Some(String::from("2026-12-16T08:00:01Z")),
            end_time: None,
        }],
        items: vec![
            item(
                ItemKind::GroupExecution,
                "steps",
                "underway",
                [None, Some("2026-12-16T08:00:01Z"), None],
            ),
            item(
                ItemKind::TaskExecution,
                "screen",
                "completed",
                [
                    Some("2026-12-16T08:00:01Z"),
                    Some("2026-12-16T08:00:01Z"),
                    Some("2026-12-16T08:04:00Z"),
                ],
            ),
            choice,
            item(
                ItemKind::GroupExecution,
                "bundle",
                "underway",
                [None, Some("2026-12-16T08:04:00Z"), None],
            ),
            item(
                ItemKind::TaskExecution,
                "blood_cultures",
                "completed",
                [
                    Some("2026-12-16T08:04:00Z"),
                    Some("2026-12-16T08:10:00Z"),
                    Some("2026-12-16T08:22:00Z"),
                ],
            ),
            antibiotic,
        ],
        proposals: Vec::new(),
        holds: Vec::new(),
    }
}

/// The executions of the example work plan the listing shows.
fn executions() -> ExecutionPage {
    let summary = |uid: &str, status: &str, created: &str| ExecutionSummary {
        uid: uid.to_owned(),
        definition: String::from(WORK_PLAN),
        status: status.to_owned(),
        created_time: created.to_owned(),
    };
    ExecutionPage {
        executions: vec![
            summary(EXECUTION, "active", "2026-12-16T08:00:00Z"),
            summary(
                "3f1d2c4b-0000-4000-8000-00000000e002",
                "active",
                "2026-12-16T07:41:00Z",
            ),
            summary(
                "3f1d2c4b-0000-4000-8000-00000000e003",
                "suspended",
                "2026-12-16T06:15:00Z",
            ),
            summary(
                "3f1d2c4b-0000-4000-8000-00000000e004",
                "completed",
                "2026-12-15T22:30:00Z",
            ),
            summary(
                "3f1d2c4b-0000-4000-8000-00000000e005",
                "cancelled",
                "2026-12-15T19:05:00Z",
            ),
        ],
        continuation: None,
    }
}

/// The executions of the listing that need attention: the one whose first
/// antibiotic dose is overdue.
fn needing_attention() -> ExecutionPage {
    ExecutionPage {
        executions: executions()
            .executions
            .into_iter()
            .filter(|summary| summary.uid == EXECUTION)
            .collect(),
        continuation: None,
    }
}

/// The counts the listing's tabs show.
fn counts() -> ExecutionCounts {
    ExecutionCounts {
        measured_at: String::from("2026-12-16T09:40:00Z"),
        active: 2,
        attention: 1,
        ended: 0,
        ended_since: String::from("2026-12-16T00:00:00Z"),
    }
}

/// The history of [`EXECUTION`], with one erased event.
fn history() -> HistoryPage {
    let transition =
        |sequence: i64, verb: &str, time: &str, target: &str, state: &str| HistoryEvent {
            sequence,
            class: EventClass::TaskTransitionEvent,
            verb: Some(verb.to_owned()),
            time: Some(time.to_owned()),
            target: Some(target.to_owned()),
            state: Some(state.to_owned()),
            source: Some(String::from("system")),
            erased: false,
        };
    let mut events = vec![
        transition(1, "enable", "2026-12-16T08:00:01Z", "screen", "available"),
        transition(2, "commence", "2026-12-16T08:00:01Z", "screen", "underway"),
        HistoryEvent {
            sequence: 3,
            class: EventClass::DecisionEvent,
            verb: None,
            time: Some(String::from("2026-12-16T08:04:00Z")),
            target: Some(String::from("screen")),
            state: None,
            source: Some(String::from("system")),
            erased: false,
        },
        transition(4, "finish", "2026-12-16T08:04:00Z", "screen", "completed"),
        transition(
            5,
            "enable",
            "2026-12-16T08:04:00Z",
            "blood_cultures",
            "available",
        ),
        transition(
            6,
            "commence",
            "2026-12-16T08:10:00Z",
            "blood_cultures",
            "underway",
        ),
        HistoryEvent {
            sequence: 7,
            class: EventClass::RecordEvent,
            verb: None,
            time: None,
            target: None,
            state: None,
            source: None,
            erased: true,
        },
        transition(
            8,
            "finish",
            "2026-12-16T08:22:00Z",
            "blood_cultures",
            "completed",
        ),
    ];
    events.push(transition(
        9,
        "enable",
        "2026-12-16T08:22:00Z",
        "first_antibiotic",
        "available",
    ));
    HistoryPage { events }
}

/// The deployments, queues, rates and operator actions.
fn operations() -> (DeploymentPage, QueueReport, RatePage, ActionPage) {
    let deployment =
        |uid: &str, id: &str, kind: ArtefactKind, ceiling: Option<&str>| DeploymentSummary {
            uid: uid.to_owned(),
            version: 1,
            definition: id.to_owned(),
            kind,
            content_hash: hash(id),
            automation_ceiling: ceiling.map(str::to_owned),
            data_category: String::from("local|example"),
            deployed_by: String::from("example-deployer"),
            deployed_time: String::from("2026-12-03T09:00:00Z"),
        };
    let deployments = DeploymentPage {
        deployments: vec![
            deployment("ward-sepsis", WORK_PLAN, ArtefactKind::Tp, None),
            deployment("sepsis-screen", SEPSIS, ArtefactKind::Cds, Some("proposal")),
        ],
    };
    let queues = QueueReport {
        measured_at: String::from("2026-12-16T08:30:00Z"),
        commit_points: CommitQueue {
            intent: 2,
            commit_pending: 1,
            held: 1,
            next_attempt: Some(String::from("2026-12-16T08:35:00Z")),
        },
        dispatch: DispatchQueue {
            due: 3,
            held: 0,
            open: 4,
            cancellations_owed: 0,
        },
        deliveries: DeliveryQueue { failing: 0 },
        journal: JournalQueue { unpublished: 2 },
        scheduler: SchedulerState {
            armed: 12,
            overdue: 0,
            oldest_overdue: None,
            firing: 1,
        },
    };
    let rates = RatePage {
        artefacts: vec![
            ArtefactRate {
                definition: String::from(SEPSIS),
                content_hash: hash(SEPSIS),
                cards: 120,
                accepted: 103,
                overridden: 17,
            },
            ArtefactRate {
                definition: String::from(STROKE),
                content_hash: hash(STROKE),
                cards: 48,
                accepted: 45,
                overridden: 3,
            },
        ],
    };
    let action = |sequence: i64, entry: &str, at: &str, artefact: Option<&str>| OperatorAction {
        sequence,
        entry_type: entry.to_owned(),
        signing_role: String::from("application"),
        made_at: at.to_owned(),
        actor: Some(String::from("example-operator")),
        step: None,
        artefact: artefact.map(hash),
        deployment: None,
        group: None,
        scope: None,
    };
    let actions = ActionPage {
        actions: vec![
            action(31, "approval", "2026-12-02T10:00:00.000000Z", Some(SEPSIS)),
            action(32, "grant", "2026-12-02T11:00:00.000000Z", Some(SEPSIS)),
            action(
                33,
                "approval",
                "2026-12-02T12:00:00.000000Z",
                Some(WORK_PLAN),
            ),
        ],
    };
    (deployments, queues, rates, actions)
}

/// The commit points waiting on the CDR or an operator: one in `commit
/// pending` and the one the halts page shows held.
fn waiting() -> CommitPointPage {
    CommitPointPage {
        commit_points: vec![
            WaitingCommit {
                commit_id: String::from("3f1d2c4b-0000-4000-8000-0000000c0001"),
                state: WaitingState::CommitPending,
                artefact: hash(SEPSIS),
                template_id: String::from("example.sepsis_screen.v1"),
                attempts: 2,
                cdr_status: Some(503),
                refusal_class: Some(String::from("unavailable")),
                request_id: Some(String::from("example-request-0001")),
                next_attempt: Some(String::from("2026-12-16T08:35:00.000000Z")),
            },
            WaitingCommit {
                commit_id: String::from("3f1d2c4b-0000-4000-8000-0000000c0002"),
                state: WaitingState::Held,
                artefact: hash(SEPSIS),
                template_id: String::from("example.sepsis_screen.v1"),
                attempts: 1,
                cdr_status: Some(409),
                refusal_class: Some(String::from("conflict")),
                request_id: Some(String::from("example-request-0002")),
                next_attempt: None,
            },
        ],
    }
}

/// The halts in force: none global, one held commit point.
fn halts() -> Halts {
    Halts {
        global: false,
        safe_mode: false,
        artefacts: vec![String::from(STROKE)],
        held_commits: vec![HeldCommit {
            commit_id: String::from("3f1d2c4b-0000-4000-8000-0000000c0002"),
            artefact: hash(SEPSIS),
            template_id: String::from("example.sepsis_screen.v1"),
            cdr_status: Some(409),
            refusal_class: Some(String::from("conflict")),
            request_id: Some(String::from("example-request-0002")),
        }],
    }
}

/// Every settings group at its default, the operator role named.
fn settings() -> String {
    let mut groups = Groups::default();
    groups.roles.operator = Some(String::from("ferrotask-operator"));
    let current: Vec<String> = GroupValue::all(&groups)
        .iter()
        .map(|value| {
            format!(
                r#"{{"group":"{}","version":1,"schema_version":1,"value":{}}}"#,
                value.group().name(),
                json(value)
            )
        })
        .collect();
    format!("[{}]", current.join(","))
}

/// Mounts `body` as the answer to `GET route`.
async fn answer(server: &MockServer, route: String, body: String) {
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(server)
        .await;
}

/// Mounts every read the console's pages make on `server`.
///
/// A definition read carries the entity tag that names its content hash
/// and the lifecycle state its identifier's version modifier gives.
pub(crate) async fn mount(server: &MockServer) {
    let (deployments, queues, rates, actions) = operations();
    let reads = [
        (format!("{REST}/definition"), json(&artefacts())),
        (
            format!("{OPERATOR}/work_plan_execution"),
            json(&executions()),
        ),
        (
            format!("{OPERATOR}/work_plan_execution/{EXECUTION}"),
            json(&execution()),
        ),
        (
            format!("{OPERATOR}/work_plan_execution/{EXECUTION}/history"),
            json(&history()),
        ),
        (format!("{OPERATOR}/execution_count"), json(&counts())),
        (format!("{OPERATOR}/deployment"), json(&deployments)),
        (format!("{OPERATOR}/queue"), json(&queues)),
        (format!("{OPERATOR}/commit_point"), json(&waiting())),
        (format!("{OPERATOR}/acceptance_rate"), json(&rates)),
        (format!("{OPERATOR}/operator_action"), json(&actions)),
        (format!("{REST}/halt"), json(&halts())),
        (format!("{REST}/setting"), settings()),
        (format!("{REST}/change_request"), String::from("[]")),
    ];
    for (route, body) in reads {
        answer(server, route, body).await;
    }
    let only = |id: &str| -> String {
        json(
            &artefacts()
                .into_iter()
                .filter(|artefact| artefact.declared_id == id)
                .collect::<Vec<_>>(),
        )
    };
    Mock::given(method("GET"))
        .and(path(format!("{OPERATOR}/work_plan_execution")))
        .and(query_param("attention", "true"))
        .respond_with(ResponseTemplate::new(200).set_body_string(json(&needing_attention())))
        .with_priority(1)
        .mount(server)
        .await;
    for (filter, value, listed) in [
        ("class", "TASK_DEFINITION", only(TASK_DEFINITION)),
        ("dependency", TASK_DEFINITION, only(WORK_PLAN)),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("{REST}/definition")))
            .and(query_param(filter, value))
            .respond_with(ResponseTemplate::new(200).set_body_string(listed))
            .with_priority(1)
            .mount(server)
            .await;
    }
    let earlier = earlier_work_plan();
    for (id, text, state) in [
        (WORK_PLAN, WORK_PLAN_JSON, "development"),
        (WORK_PLAN_EARLIER, earlier.as_str(), "published"),
        (SEPSIS, SEPSIS_JSON, "published"),
        (TASK_DEFINITION, TASK_DEFINITION_JSON, "published"),
        (STROKE, STROKE_JSON, "release_candidate"),
    ] {
        let tag = format!("\"{id}::{}:{state}\"", hash(id));
        let route = format!("{REST}/definition/{}", encoded(id));
        answer(server, format!("{route}/approval"), json(&records(id))).await;
        Mock::given(method("GET"))
            .and(path(route.clone()))
            .and(query_param("view", "load_report"))
            .respond_with(ResponseTemplate::new(200).set_body_string(json(&report(id))))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path(route))
            .and(query_param_is_missing("view"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("etag", tag.as_str())
                    .set_body_string(described(id, text)),
            )
            .mount(server)
            .await;
    }
}
