// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The refusal each executor failure answers, by the code the PROC 2.0.0
//! draft's "Errors and refusal codes" names for it.

use ferrotask_engine::arm::events::NotifyRefusal;
use ferrotask_engine::control::ControlError;
use ferrotask_engine::execution::{EndError, ReplaceError};
use ferrotask_engine::perform::TransitionRefusal;
use ferrotask_engine::phase::{CreateError, UpdateError};
use ferrotask_store::execution::ExecutionError;
use ferrotask_store::executor::ExecutorError;

use crate::api::error::{ApiError, proc};
use crate::api::not_found;

/// The refusal that answers an executor's failure: the draft's refusals by
/// their state, a stale row version as `412`, an unknown record as `404`,
/// anything else as the store's.
pub(crate) fn executor_error(error: ExecutorError) -> ApiError {
    match error {
        ExecutorError::Conflict { .. } | ExecutorError::Execution(ExecutionError::Conflict) => {
            ApiError::new(proc::STALE, "the record changed since it was read")
        }
        ExecutorError::Create(refusal) => create_refused(&refusal),
        ExecutorError::Execution(refusal @ ExecutionError::NotDeployed(_)) => {
            ApiError::new(proc::NOT_DEPLOYABLE, refusal.to_string())
        }
        ExecutorError::Execution(refusal @ ExecutionError::Artefact(_)) => {
            ApiError::new(proc::DEFINITION, refusal.to_string())
        }
        ExecutorError::Execution(
            refusal @ (ExecutionError::Ended(_) | ExecutionError::NotPlanned(_)),
        ) => ApiError::new(proc::STATE, refusal.to_string()),
        ExecutorError::Activate(refusal) => ApiError::new(proc::STATE, refusal.to_string()),
        ExecutorError::Origin(refusal) => ApiError::new(proc::PARAMETER, refusal.to_string()),
        ExecutorError::Transition(refusal) => transition_refused(&refusal),
        ExecutorError::Execution(ExecutionError::Unknown)
        | ExecutorError::NotATask
        | ExecutorError::NotInDefinition => not_found(),
        ExecutorError::Update(refusal @ UpdateError::NotPlanned(_)) => {
            ApiError::new(proc::STATE, refusal.to_string())
        }
        ExecutorError::Update(refusal) => ApiError::new(proc::PARAMETER, refusal.to_string()),
        ExecutorError::End(refusal) => end_refused(&refusal),
        ExecutorError::Replace(refusal) => match *refusal {
            ReplaceError::End(refusal) => end_refused(&refusal),
            refusal @ ReplaceError::ConceptDiffers => {
                ApiError::new(proc::CONCEPT, refusal.to_string())
            }
            ReplaceError::Parameter(refusal) => create_refused(&refusal),
            // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-DEFINITION answers a definition not loaded or not in a lifecycle state the operation admits.
            refusal @ (ReplaceError::NotLoaded | ReplaceError::NotUsable) => {
                ApiError::new(proc::DEFINITION, refusal.to_string())
            }
            // NOTE: no specification governs this: our own design; replacing an execution with the version it runs is a move its state refuses.
            refusal @ ReplaceError::SameVersion => ApiError::new(proc::STATE, refusal.to_string()),
            refusal => ApiError::new(proc::FAILED, refusal.to_string()),
        },
        ExecutorError::Execution(refusal @ ExecutionError::NotANewVersion) => {
            ApiError::new(proc::STATE, refusal.to_string())
        }
        ExecutorError::Control(refusal @ ControlError::NoRightToCorrect) => {
            ApiError::new(proc::RIGHT, refusal.to_string())
        }
        ExecutorError::Control(
            refusal @ (ControlError::NotActive(_)
            | ControlError::NotSuspended(_)
            | ControlError::InError),
        ) => ApiError::new(proc::STATE, refusal.to_string()),
        ExecutorError::Notify(refusal @ NotifyRefusal::NotAllowed) => {
            ApiError::new(proc::FROM, refusal.to_string())
        }
        ExecutorError::Retry(refusal) => ApiError::new(proc::RETRY, refusal.to_string()),
        ExecutorError::NoServiceIdentity => ApiError::new(
            proc::STATE,
            "no service identity is configured to attribute an engine-created record to",
        ),
        error => ApiError::store(&error),
    }
}

/// The draft's code for a refused transition.
fn transition_refused(refusal: &TransitionRefusal) -> ApiError {
    let code = match refusal {
        TransitionRefusal::Required => proc::REQUIRED,
        TransitionRefusal::NotOwner => proc::OWNER,
        TransitionRefusal::NotCorrector => proc::RIGHT,
        TransitionRefusal::EntriesNeedCommit => proc::COMMIT,
        TransitionRefusal::NoOverride | TransitionRefusal::NoReason => proc::PARAMETER,
        _ => proc::STATE,
    };
    ApiError::new(code, refusal.to_string())
}

/// The refusal of a creation, and of the new execution of a replacement:
/// each answers the code the PROC 2.0.0 draft's "Errors and refusal codes"
/// names for it.
fn create_refused(refusal: &CreateError) -> ApiError {
    let code = match refusal {
        // NOTE: FerroHEALTH governance profile, "Approvals, halts and settings": P-NOT-DEPLOYABLE answers a definition a halt holds.
        CreateError::Halted(_) => proc::NOT_DEPLOYABLE,
        // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-DEFINITION answers a definition not loaded or not in a lifecycle state the operation admits.
        CreateError::NotLoaded | CreateError::NotUsable => proc::DEFINITION,
        // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-SUBJECT answers a subject that does not match subject_kind or whose EHR cannot be resolved.
        CreateError::SubjectKind { .. } | CreateError::Ehr => proc::SUBJECT,
        // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-PARAMETER answers a parameter that is missing, unknown or ill-typed.
        CreateError::Unknown(_)
        | CreateError::Twice(_)
        | CreateError::IllTyped { .. }
        | CreateError::Missing(_) => proc::PARAMETER,
        // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": a history event the engine built and the model refuses is a failure in the service, P-FAILED.
        _ => proc::FAILED,
    };
    ApiError::new(code, refusal.to_string())
}

/// The refusal of an execution's end: one that has ended is refused in its
/// state, anything else is the store's.
fn end_refused(refusal: &EndError) -> ApiError {
    match refusal {
        EndError::Ended(_) => ApiError::new(proc::STATE, refusal.to_string()),
        refusal => ApiError::store(refusal),
    }
}

#[cfg(test)]
mod tests {
    use ferrotask_engine::execution::{EndError, ReplaceError};
    use ferrotask_engine::halt::Halted;
    use ferrotask_engine::history::EventRefusal;
    use ferrotask_engine::phase::CreateError;
    use ferrotask_store::executor::ExecutorError;
    use http::StatusCode;
    use openehr_proc::draft::proc_2_0::definition::subject_kind::SubjectKind;
    use openehr_proc::draft::proc_2_0::execution::execution_status::ExecutionStatus;

    use super::executor_error;

    // NOTE: PROC 2.0.0 draft, "Execution operations" and "Errors and refusal codes": a definition not loaded or not in published or release_candidate answers P-DEFINITION.
    #[test]
    fn a_creation_or_replacement_of_an_unusable_definition_answers_p_definition() {
        let cases: [fn() -> ExecutorError; 4] = [
            || ExecutorError::Create(CreateError::NotUsable),
            || ExecutorError::Create(CreateError::NotLoaded),
            || ExecutorError::Replace(Box::new(ReplaceError::NotUsable)),
            || ExecutorError::Replace(Box::new(ReplaceError::NotLoaded)),
        ];
        for error in cases {
            let text = error().to_string();
            let refused = executor_error(error());
            assert_eq!(
                ("P-DEFINITION", StatusCode::CONFLICT),
                (refused.codes()[0].code(), refused.status()),
                "{text}"
            );
        }
    }

    /// Asserts that `error` answers `code` with `status`.
    fn assert_answers(error: ExecutorError, (code, status): (&str, StatusCode)) {
        let text = error.to_string();
        let refused = executor_error(error);
        assert_eq!(
            (code, status),
            (refused.codes()[0].code(), refused.status()),
            "{text}"
        );
    }

    /// Asserts that `refusal` answers `code` with `status` as a creation
    /// and as the new execution of a replacement.
    fn assert_created(refusal: &CreateError, answer: (&str, StatusCode)) {
        assert_answers(ExecutorError::Create(refusal.clone()), answer);
        assert_answers(
            ExecutorError::Replace(Box::new(ReplaceError::Parameter(refusal.clone()))),
            answer,
        );
    }

    // NOTE: FerroHEALTH governance profile, "Approvals, halts and settings": a definition a halt holds answers P-NOT-DEPLOYABLE.
    #[test]
    fn a_creation_of_a_halted_definition_answers_p_not_deployable() {
        for halted in [Halted::Global, Halted::Artefact] {
            assert_created(
                &CreateError::Halted(halted),
                ("P-NOT-DEPLOYABLE", StatusCode::CONFLICT),
            );
        }
    }

    // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-SUBJECT answers a subject that does not match subject_kind.
    #[test]
    fn a_subject_of_another_kind_answers_p_subject() {
        assert_created(
            &CreateError::SubjectKind {
                given: SubjectKind::Group,
                expected: SubjectKind::Individual,
            },
            ("P-SUBJECT", StatusCode::UNPROCESSABLE_ENTITY),
        );
    }

    // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-SUBJECT answers a subject whose EHR cannot be resolved.
    #[test]
    fn a_subject_whose_ehr_does_not_fit_answers_p_subject() {
        assert_created(
            &CreateError::Ehr,
            ("P-SUBJECT", StatusCode::UNPROCESSABLE_ENTITY),
        );
    }

    // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-PARAMETER answers a parameter that is missing, unknown or ill-typed.
    #[test]
    fn an_unknown_parameter_answers_p_parameter() {
        assert_created(
            &CreateError::Unknown("invented_flag".to_owned()),
            ("P-PARAMETER", StatusCode::UNPROCESSABLE_ENTITY),
        );
    }

    #[test]
    fn a_parameter_supplied_twice_answers_p_parameter() {
        assert_created(
            &CreateError::Twice("invented_flag".to_owned()),
            ("P-PARAMETER", StatusCode::UNPROCESSABLE_ENTITY),
        );
    }

    #[test]
    fn an_ill_typed_parameter_answers_p_parameter() {
        assert_created(
            &CreateError::IllTyped {
                name: "invented_flag".to_owned(),
                expected: "Boolean".to_owned(),
                found: "Integer".to_owned(),
            },
            ("P-PARAMETER", StatusCode::UNPROCESSABLE_ENTITY),
        );
    }

    #[test]
    fn a_missing_mandatory_parameter_answers_p_parameter() {
        assert_created(
            &CreateError::Missing("invented_flag".to_owned()),
            ("P-PARAMETER", StatusCode::UNPROCESSABLE_ENTITY),
        );
    }

    // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": a history event the engine built and the model refuses is a failure in the service, P-FAILED.
    #[test]
    fn an_event_the_history_model_refuses_answers_p_failed() {
        assert_created(
            &CreateError::Event(EventRefusal::Proposal),
            ("P-FAILED", StatusCode::INTERNAL_SERVER_ERROR),
        );
    }

    // NOTE: PROC 2.0.0 draft, "Errors and refusal codes": P-CONCEPT answers a replacement whose definition is of another concept.
    #[test]
    fn a_replacement_of_another_concept_answers_p_concept() {
        assert_answers(
            ExecutorError::Replace(Box::new(ReplaceError::ConceptDiffers)),
            ("P-CONCEPT", StatusCode::CONFLICT),
        );
    }

    #[test]
    fn a_replacement_with_the_running_version_answers_p_state() {
        assert_answers(
            ExecutorError::Replace(Box::new(ReplaceError::SameVersion)),
            ("P-STATE", StatusCode::CONFLICT),
        );
    }

    // NOTE: PROC 2.0.0 draft, "Execution operations": an execution that has ended is refused in its state, P-STATE.
    #[test]
    fn a_replacement_of_an_ended_execution_answers_p_state() {
        assert_answers(
            ExecutorError::Replace(Box::new(ReplaceError::End(EndError::Ended(
                ExecutionStatus::Completed,
            )))),
            ("P-STATE", StatusCode::CONFLICT),
        );
    }
}
