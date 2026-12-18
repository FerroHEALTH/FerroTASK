// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The approval, the grants and their withdrawal on an artefact's page
//! (`docs/architecture.md` sections 10.2, 11.1 and 12).
//!
//! A draft artefact is approved by a person who confirms the action class
//! of every output and operation its load report names; an approved one is
//! granted for the `score` outputs of a module or the task priorities of a
//! work plan definition, with the controller's recorded basis; a grant in
//! force is withdrawn under `If-Match` on its tag; an approved one is
//! retired with its reason and risk reference and stays readable (section
//! 25.10). The server holds the second-person rule: the approver is no
//! author the artefact names, no uploader and no deployer, and holds the
//! clinical approver role (sections 10.2 and 11.5); the console draws its
//! refusal with its code.

pub mod cards;
pub mod posting;

use std::collections::BTreeMap;

use ferrotask_operator_api::artefact::{ApprovalRecord, Grant, Handling, LoadReport};
use ferrotask_operator_api::artefact_change::{Approve, ConfirmedOperation};

/// One action class an approver confirms: an output's or an operation's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirmation {
    /// The output `name` of class `class`.
    Output {
        /// The output's name.
        name: String,
        /// Its declared class.
        class: String,
    },
    /// The operation `service/operation` of class `class`.
    Operation {
        /// `SYSTEM_CALL.service`.
        service: String,
        /// `SYSTEM_CALL.operation`.
        operation: String,
        /// Its declared class.
        class: String,
    },
}

impl Confirmation {
    /// The value its chip posts.
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Self::Output { name, .. } => format!("output:{name}"),
            Self::Operation {
                service, operation, ..
            } => format!("operation:{service}/{operation}"),
        }
    }

    /// The words its chip shows: the element and its class.
    fn words(&self) -> String {
        match self {
            Self::Output { name, class } => format!("{name}: {class}"),
            Self::Operation {
                service,
                operation,
                class,
            } => format!("{service}/{operation}: {class}"),
        }
    }
}

/// Every class an approval confirms: each output and each dispatch to an
/// operation the load `report` names with its declared class.
#[must_use]
pub fn confirmations(report: &LoadReport) -> Vec<Confirmation> {
    let outputs = report.outputs.iter().filter_map(|handled| {
        Some(Confirmation::Output {
            name: handled.output.clone()?,
            class: handled.class.clone()?,
        })
    });
    let operations = report.dispatches.iter().filter_map(|handled| {
        let (service, operation) = handled.operation.as_deref()?.split_once('/')?;
        Some(Confirmation::Operation {
            service: service.to_owned(),
            operation: operation.to_owned(),
            class: handled.class.clone()?,
        })
    });
    outputs.chain(operations).collect()
}

/// The approval of `confirmed`, every class the report names, with its
/// reason and risk reference.
#[must_use]
pub fn approval(confirmed: &[Confirmation], reason: &str, risk_reference: &str) -> Approve {
    let mut outputs = BTreeMap::new();
    let mut operations = Vec::new();
    for each in confirmed {
        match each {
            Confirmation::Output { name, class } => {
                outputs.insert(name.clone(), class.clone());
            }
            Confirmation::Operation {
                service,
                operation,
                class,
            } => operations.push(ConfirmedOperation {
                service: service.clone(),
                operation: operation.clone(),
                class: class.clone(),
            }),
        }
    }
    Approve {
        outputs,
        operations,
        reason: reason.to_owned(),
        risk_reference: risk_reference.to_owned(),
    }
}

/// The outputs of a module a grant may cover: those the load `report`
/// hands to A2b (section 10.3).
#[must_use]
pub fn grantable(report: &LoadReport) -> Vec<String> {
    report
        .outputs
        .iter()
        .filter(|handled| handled.handling == Handling::Grantable)
        .filter_map(|handled| handled.output.clone())
        .collect()
}

/// The grants in force among `records`: each enabled grant no withdrawal
/// names.
#[must_use]
pub fn in_force(records: &[ApprovalRecord]) -> Vec<&Grant> {
    let withdrawn: Vec<&str> = records
        .iter()
        .filter_map(|record| match record {
            ApprovalRecord::Withdrawal(withdrawal) => withdrawal.withdraws.as_deref(),
            ApprovalRecord::Approval(_) | ApprovalRecord::Grant(_) => None,
        })
        .collect();
    records
        .iter()
        .filter_map(|record| match record {
            ApprovalRecord::Grant(grant)
                if grant.state == "enabled" && !withdrawn.contains(&grant.uid.as_str()) =>
            {
                Some(grant)
            }
            ApprovalRecord::Approval(_)
            | ApprovalRecord::Grant(_)
            | ApprovalRecord::Withdrawal(_) => None,
        })
        .collect()
}

/// The field of a retirement's reason, apart from the grant's on the same page.
const RETIREMENT_REASON: &str = "retirement_reason";

/// The field of a retirement's risk reference.
const RETIREMENT_RISK: &str = "retirement_risk_reference";

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::artefact::{ApprovalRecord, Grant, Handled, Handling, LoadReport};

    use super::{Confirmation, approval, confirmations, grantable, in_force};

    fn report() -> LoadReport {
        LoadReport {
            outputs: vec![
                Handled {
                    path: String::from("/outputs/0"),
                    output: Some(String::from("synthetic_score")),
                    class: Some(String::from("score")),
                    operation: None,
                    handling: Handling::Grantable,
                },
                Handled {
                    path: String::from("/outputs/1"),
                    output: Some(String::from("synthetic_order")),
                    class: Some(String::from("order")),
                    operation: None,
                    handling: Handling::Attended,
                },
            ],
            dispatches: vec![Handled {
                path: String::from("/items/0"),
                output: None,
                class: Some(String::from("logistics")),
                operation: Some(String::from("synthetic_service/notify")),
                handling: Handling::Logistics,
            }],
            a2b: vec![String::from("score")],
            refusals: Vec::new(),
            moves: Vec::new(),
        }
    }

    fn grant(uid: &str, state: &str, withdraws: Option<&str>) -> Grant {
        Grant {
            uid: uid.to_owned(),
            artefact: String::from("ab12"),
            state: state.to_owned(),
            withdraws: withdraws.map(str::to_owned),
            outputs: vec![String::from("synthetic_score")],
            tasks: Vec::new(),
            approver: String::from("synthetic-approver"),
            at: String::from("2026-12-01T11:00:00Z"),
            reason: String::from("synthetic"),
            risk_reference: String::from("RISK-1"),
            art22: String::from("law"),
            art9: String::from("substantial_public_interest"),
            measures_reference: String::from("M-1"),
            assessment_reference: String::from("A-1"),
            templates: Vec::new(),
        }
    }

    #[test]
    fn an_approval_confirms_every_output_and_operation_with_its_declared_class() {
        let named = confirmations(&report());
        assert_eq!(3, named.len());
        assert_eq!(
            Confirmation::Operation {
                service: String::from("synthetic_service"),
                operation: String::from("notify"),
                class: String::from("logistics"),
            },
            named[2]
        );
        let approve = approval(&named, "synthetic reason", "RISK-1");
        assert_eq!(
            Some(&String::from("order")),
            approve.outputs.get("synthetic_order")
        );
        assert_eq!(1, approve.operations.len());
    }

    #[test]
    fn only_the_outputs_the_report_hands_to_a2b_are_grantable() {
        assert_eq!(vec![String::from("synthetic_score")], grantable(&report()));
    }

    #[test]
    fn a_withdrawn_grant_is_not_in_force() {
        let records = vec![
            ApprovalRecord::Grant(grant("grant-1", "enabled", None)),
            ApprovalRecord::Grant(grant("grant-2", "enabled", None)),
            ApprovalRecord::Withdrawal(grant("grant-3", "withdrawn", Some("grant-1"))),
        ];
        let force: Vec<&str> = in_force(&records)
            .into_iter()
            .map(|grant| grant.uid.as_str())
            .collect();
        assert_eq!(vec!["grant-2"], force);
    }
}
