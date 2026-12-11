// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Tasks, task definitions, performers and calls.

use openehr_base::v1_3::foundation_types::time::iso8601_duration::Iso8601Duration;
use openehr_proc::draft::proc_2_0::definition::call::Call;
use openehr_proc::draft::proc_2_0::definition::context_expression::ContextExpression;
use openehr_proc::draft::proc_2_0::definition::data_set_spec::DataSetSpec;
use openehr_proc::draft::proc_2_0::definition::decision_call::DecisionCall;
use openehr_proc::draft::proc_2_0::definition::exit_outcome::ExitOutcome;
use openehr_proc::draft::proc_2_0::definition::hand_off_task::HandOffTask;
use openehr_proc::draft::proc_2_0::definition::parameter_mapping::ParameterMapping;
use openehr_proc::draft::proc_2_0::definition::performer_spec::PerformerSpec;
use openehr_proc::draft::proc_2_0::definition::plan_item::PlanItem;
use openehr_proc::draft::proc_2_0::definition::proc_definition::ProcDefinition;
use openehr_proc::draft::proc_2_0::definition::system_call::SystemCall;
use openehr_proc::draft::proc_2_0::definition::task_action::TaskAction;
use openehr_proc::draft::proc_2_0::definition::task_definition::TaskDefinition;
use openehr_proc::draft::proc_2_0::definition::timeout_spec::TimeoutSpec;

use std::collections::BTreeSet;

use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;

use crate::id::DefinitionClass;
use crate::refusal::{DecisionCallFault, Fault};
use crate::rules::Checker;
use crate::rules::items::expression_type;

/// The attributes every `TASK` has.
struct TaskCommon<'t> {
    definition_ref: Option<&'t str>,
    input_map: Option<&'t Vec<ParameterMapping>>,
    performer: Option<&'t PerformerSpec>,
    focus: Option<&'t ContextExpression>,
    capture: Option<&'t DataSetSpec>,
    expected_duration: Option<&'t Iso8601Duration>,
    completes_on_exit: bool,
}

macro_rules! task_common {
    ($task:expr) => {
        TaskCommon {
            definition_ref: $task.definition_ref.as_ref().map(|d| d.value.as_str()),
            input_map: $task.input_map.as_ref(),
            performer: $task.performer.as_ref(),
            focus: $task.focus.as_deref(),
            capture: $task.capture.as_ref(),
            expected_duration: $task.expected_duration.as_deref(),
            completes_on_exit: $task
                .exit
                .as_deref()
                .is_some_and(|exit| exit.outcome == ExitOutcome::Completed),
        }
    };
}

fn task_common(item: &PlanItem) -> Option<(TaskCommon<'_>, &'static str)> {
    Some(match item {
        PlanItem::DecisionTask(t) => (task_common!(t), "DECISION_TASK"),
        PlanItem::ExternalRequestTask(t) => (task_common!(t), "EXTERNAL_REQUEST_TASK"),
        PlanItem::HandOffTask(t) => (task_common!(t), "HAND_OFF_TASK"),
        PlanItem::PerformableTask(t) => (task_common!(t), "PERFORMABLE_TASK"),
        PlanItem::SubPlanTask(t) => (task_common!(t), "SUB_PLAN_TASK"),
        PlanItem::SystemRequestTask(t) => (task_common!(t), "SYSTEM_REQUEST_TASK"),
        PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_) => return None,
    })
}

/// The concrete `TASK` classes a task definition may be for
/// (`TASK_DEFINITION.Inv_task_kind_valid`).
const DEFINABLE: &[&str] = &[
    "PERFORMABLE_TASK",
    "DECISION_TASK",
    "EXTERNAL_REQUEST_TASK",
    "SYSTEM_REQUEST_TASK",
];

impl Checker<'_> {
    /// Whether a task has its own patient focus: a `focus` of type
    /// `PARTY_REF` (PROC 2.0.0 draft, "Group subjects").
    pub(super) fn task_focus(item: &PlanItem) -> bool {
        task_common(item)
            .and_then(|(task, _)| task.focus)
            .is_some_and(|focus| expression_type(focus) == "PARTY_REF")
    }

    /// One task: the `TASK` invariants, its refinement of a task
    /// definition, and the invariants of its class.
    pub(super) fn task(&mut self, item: &PlanItem) {
        let Some((task, class)) = task_common(item) else {
            return;
        };
        let definition = task.definition_ref.and_then(|value| {
            self.at("definition_ref", |checker| {
                checker.at("value", |checker| {
                    checker.definition_ref(value, DefinitionClass::TaskDefinition)
                })
            })
        });
        let definition = definition.and_then(|found| match found {
            ProcDefinition::TaskDefinition(d) => Some(&**d),
            ProcDefinition::WorkPlan(_) => None,
        });
        if let Some(definition) = definition
            && definition.task_kind != class
        {
            self.refuse_at(
                "definition_ref",
                Fault::TaskKind {
                    expected: definition.task_kind.clone(),
                    found: class,
                },
            );
        }
        let hand_off_definition = matches!(
            item,
            PlanItem::HandOffTask(t) if t.target_definition.is_some()
        );
        if task.input_map.is_some() && task.definition_ref.is_none() && !hand_off_definition {
            self.invariant_at("input_map", "TASK", "Inv_input_map_needs_target");
        }
        if task.completes_on_exit {
            self.invariant_at("exit", "TASK", "Inv_no_completed_exit");
        }
        if let Some(input_map) = task.input_map {
            self.at("input_map", |checker| checker.mappings(input_map, false));
        }
        if let Some(performer) = task.performer {
            self.at("performer", |checker| checker.performer(performer));
        }
        if let Some(focus) = task.focus {
            self.at("focus", |checker| {
                checker.context_expression(focus, false);
            });
        }
        if let Some(duration) = task.expected_duration {
            self.duration("expected_duration", duration);
        }
        let capture = task
            .capture
            .or_else(|| definition.and_then(|d| d.capture.as_ref()));
        let resolved = definition.is_some() || task.definition_ref.is_none();
        self.task_class(item, definition, capture.is_some(), resolved);
    }

    /// The invariants of the task's class, over the attributes it takes
    /// from its definition.
    fn task_class(
        &mut self,
        item: &PlanItem,
        definition: Option<&TaskDefinition>,
        capture: bool,
        resolved: bool,
    ) {
        match item {
            PlanItem::PerformableTask(t) => {
                let action = t
                    .action
                    .as_deref()
                    .or_else(|| definition.and_then(|d| d.action.as_deref()));
                if let Some(TaskAction::EntryAction(entry)) = t.action.as_deref()
                    && let Some(activity) = &entry.activity
                {
                    self.at("action", |checker| {
                        checker.at("activity", |checker| {
                            checker.context_expression(activity, false);
                        });
                    });
                }
                self.commits(action.is_some() || capture);
            }
            PlanItem::DecisionTask(t) => {
                if capture {
                    self.invariant("DECISION_TASK", "Inv_no_ehr_commit");
                }
                if let Some(call) = &t.call {
                    self.at("call", |checker| checker.decision_call(call));
                }
                let from_definition = definition.and_then(|d| d.call.as_deref()).is_some();
                if resolved && t.call.is_none() && !from_definition {
                    self.invariant_at("call", "DECISION_TASK", "Inv_call_resolved");
                }
            }
            PlanItem::SystemRequestTask(t) => {
                let blocking = t.blocking.or_else(|| definition.and_then(|d| d.blocking));
                self.dispatch(resolved, blocking, t.callback_timeout.as_deref());
                if let Some(call) = &t.call {
                    self.at("call", |checker| checker.system_call(call));
                }
                let own_decision = matches!(t.call.as_deref(), Some(SystemCall::DecisionCall(_)));
                let definition_call = definition.and_then(|d| d.call.as_deref());
                let definition_decision = t.call.is_none()
                    && matches!(
                        definition_call,
                        Some(Call::SystemCall(SystemCall::DecisionCall(_)))
                    );
                if own_decision || definition_decision {
                    self.invariant_at("call", "SYSTEM_REQUEST_TASK", "Inv_not_decision");
                }
                if resolved && t.call.is_none() && definition_call.is_none() {
                    self.invariant_at("call", "SYSTEM_REQUEST_TASK", "Inv_call_resolved");
                }
                self.commits(capture);
            }
            PlanItem::ExternalRequestTask(t) => {
                let blocking = t.blocking.or_else(|| definition.and_then(|d| d.blocking));
                self.dispatch(resolved, blocking, t.callback_timeout.as_deref());
                let request_kind = t.request_kind.is_some()
                    || definition.is_some_and(|d| d.request_kind.is_some());
                if resolved && !request_kind {
                    self.invariant_at(
                        "request_kind",
                        "EXTERNAL_REQUEST_TASK",
                        "Inv_request_kind_resolved",
                    );
                }
                if let Some(recipient) = &t.recipient {
                    self.at("recipient", |checker| checker.performer(recipient));
                }
                if let Some(order) = &t.order {
                    self.at("order", |checker| {
                        checker.context_expression(order, false);
                    });
                }
                self.commits(capture);
            }
            PlanItem::HandOffTask(t) => {
                let blocking = t.blocking.or_else(|| definition.and_then(|d| d.blocking));
                self.dispatch(resolved, blocking, t.callback_timeout.as_deref());
                self.hand_off(t);
                self.commits(capture);
            }
            PlanItem::SubPlanTask(_) => self.commits(capture),
            PlanItem::TaskGroup(_) | PlanItem::ChoiceGroup(_) => {}
        }
    }

    /// The `HAND_OFF_TASK` invariants and its target definition (D5).
    fn hand_off(&mut self, t: &HandOffTask) {
        if t.target_plan.is_some() == t.target_definition.is_some() {
            self.invariant("HAND_OFF_TASK", "Inv_one_target");
        }
        if let Some(target) = &t.target_definition {
            let class = crate::id::definition_id(&target.value)
                .ok()
                .map(|p| p.class);
            if class == Some(DefinitionClass::TaskDefinition) {
                self.invariant_at(
                    "target_definition",
                    "HAND_OFF_TASK",
                    "Inv_definition_target_class",
                );
            } else {
                self.at("target_definition", |checker| {
                    checker.at("value", |checker| {
                        checker.definition_ref(&target.value, DefinitionClass::WorkPlan);
                    });
                });
            }
        }
        if let Some(to) = &t.to {
            self.at("to", |checker| checker.performer(to));
        }
    }

    /// `WORK_PLAN.Inv_group_commits_per_patient` for a task that commits.
    fn commits(&mut self, commits: bool) {
        if commits && self.group_subject && self.focused == 0 {
            self.invariant("WORK_PLAN", "Inv_group_commits_per_patient");
        }
    }

    /// The `DISPATCH_TASK` invariants over the resolved `blocking`.
    fn dispatch(&mut self, resolved: bool, blocking: Option<bool>, timeout: Option<&TimeoutSpec>) {
        if resolved && blocking.is_none() {
            self.invariant_at("blocking", "DISPATCH_TASK", "Inv_blocking_resolved");
        }
        if let Some(timeout) = timeout {
            if blocking == Some(false) {
                self.invariant_at("callback_timeout", "DISPATCH_TASK", "Inv_timeout_blocking");
            }
            self.at("callback_timeout", |checker| checker.timeout(timeout));
        }
    }

    /// `PERFORMER_SPEC.Inv_not_empty` and its `party` expression.
    pub(super) fn performer(&mut self, performer: &PerformerSpec) {
        let empty = performer.roles.is_none()
            && performer.function.is_none()
            && performer.location.is_none()
            && performer.organisation.is_none()
            && performer.party.is_none();
        if empty {
            self.invariant("PERFORMER_SPEC", "Inv_not_empty");
        }
        if let Some(party) = &performer.party {
            self.at("party", |checker| {
                checker.context_expression(party, false);
            });
        }
    }

    /// `PARAMETER_MAPPING.Inv_one_side` over each mapping, and the `CALL`
    /// invariants when `outputs` says which side the list binds.
    fn mappings(&mut self, mappings: &[ParameterMapping], outputs: bool) {
        for (index, mapping) in mappings.iter().enumerate() {
            self.at(index, |checker| {
                if mapping.expression.is_some() == mapping.variable.is_some() {
                    checker.invariant("PARAMETER_MAPPING", "Inv_one_side");
                }
                if let Some(expression) = &mapping.expression {
                    if outputs {
                        checker.invariant_at("expression", "CALL", "Inv_outputs_are_variables");
                    }
                    checker.at("expression", |checker| {
                        checker.context_expression(expression, false);
                    });
                }
                if let Some(variable) = &mapping.variable {
                    if !outputs {
                        checker.invariant_at("variable", "CALL", "Inv_inputs_are_expressions");
                    } else if !checker.variables.get(variable).is_some_and(|v| v.writable) {
                        checker.invariant_at("variable", "CALL", "Inv_outputs_are_variables");
                    }
                }
            });
        }
    }

    fn call_maps(
        &mut self,
        input: Option<&Vec<ParameterMapping>>,
        output: Option<&Vec<ParameterMapping>>,
    ) {
        if let Some(input) = input {
            self.at("input_map", |checker| checker.mappings(input, false));
        }
        if let Some(output) = output {
            self.at("output_map", |checker| checker.mappings(output, true));
        }
    }

    pub(super) fn call(&mut self, call: &Call) {
        match call {
            Call::QueryCall(query) => {
                self.call_maps(query.input_map.as_ref(), query.output_map.as_ref());
            }
            Call::SystemCall(system) => self.system_call(system),
        }
    }

    fn system_call(&mut self, call: &SystemCall) {
        match call {
            SystemCall::DecisionCall(decision) => self.decision_call(decision),
            SystemCall::SystemCall(system) => {
                self.call_maps(system.input_map.as_ref(), system.output_map.as_ref());
            }
        }
    }

    fn decision_call(&mut self, call: &DecisionCall) {
        if call.operation != "evaluate" {
            self.invariant_at("operation", "DECISION_CALL", "Inv_evaluate_operation");
        }
        self.at("module", |checker| checker.module_ref(&call.module, false));
        self.call_maps(call.input_map.as_ref(), call.output_map.as_ref());
        let modules = self.ports.modules;
        if let Some(module) = modules.module(&call.module.value) {
            self.decision_signature(call, module);
        }
    }

    /// The load-time checks 2 to 5 of "Decision calls": the call's maps and
    /// `result_variable` against the module's signature (D6).
    fn decision_signature(&mut self, call: &DecisionCall, module: &DecisionModule) {
        let inputs = module.inputs.as_deref().unwrap_or_default();
        let outputs = module.outputs.as_deref().unwrap_or_default();
        let conforms = |sub: &str, sup: &str| self.ports.expressions.conforms(sub, sup);
        let mut faults: Vec<(Vec<String>, DecisionCallFault)> = Vec::new();
        let mut bound = BTreeSet::new();
        for (index, mapping) in call.input_map.iter().flatten().enumerate() {
            let at =
                |member: &str| vec!["input_map".to_owned(), index.to_string(), member.to_owned()];
            bound.insert(mapping.parameter.as_str());
            match inputs.iter().find(|input| input.name == mapping.parameter) {
                None => faults.push((
                    at("parameter"),
                    DecisionCallFault::UnknownInput(mapping.parameter.clone()),
                )),
                Some(input) => {
                    if let Some(expression) = &mapping.expression {
                        let found = expression_type(expression);
                        if !conforms(found, &input.r#type) {
                            faults.push((
                                at("expression"),
                                DecisionCallFault::InputType {
                                    found: found.to_owned(),
                                    declared: input.r#type.clone(),
                                },
                            ));
                        }
                    }
                }
            }
        }
        for input in inputs {
            if input.min >= 1
                && input.data_requirement.is_none()
                && !bound.contains(input.name.as_str())
            {
                faults.push((Vec::new(), DecisionCallFault::Unbound(input.name.clone())));
            }
        }
        for (index, mapping) in call.output_map.iter().flatten().enumerate() {
            let at = |member: &str| {
                vec![
                    "output_map".to_owned(),
                    index.to_string(),
                    member.to_owned(),
                ]
            };
            match outputs
                .iter()
                .find(|output| output.name == mapping.parameter)
            {
                None => faults.push((
                    at("parameter"),
                    DecisionCallFault::UnknownOutput(mapping.parameter.clone()),
                )),
                Some(output) => {
                    let found = mapping
                        .variable
                        .as_ref()
                        .and_then(|name| self.variables.get(name))
                        .map(|variable| variable.ty.as_str());
                    if let Some(found) = found
                        && !conforms(found, &output.r#type)
                    {
                        faults.push((
                            at("variable"),
                            DecisionCallFault::OutputType {
                                found: found.to_owned(),
                                declared: output.r#type.clone(),
                            },
                        ));
                    }
                }
            }
        }
        if let Some(name) = &call.result_variable {
            let held = self
                .variables
                .get(name)
                .is_some_and(|variable| variable.local && variable.ty == "HIER_OBJECT_ID");
            if !held {
                faults.push((
                    vec!["result_variable".to_owned()],
                    DecisionCallFault::ResultVariable(name.clone()),
                ));
            }
        }
        for (path, fault) in faults {
            self.refuse_under(&path, Fault::DecisionCall(fault));
        }
    }

    /// The `TASK_DEFINITION` invariants and its expressions.
    pub(super) fn task_definition_body(&mut self, task: &TaskDefinition) {
        let kind = task.task_kind.as_str();
        if !DEFINABLE.contains(&kind) {
            self.invariant_at("task_kind", "TASK_DEFINITION", "Inv_task_kind_valid");
        }
        let call_valid = match task.call.as_deref() {
            None => true,
            Some(Call::SystemCall(SystemCall::DecisionCall(_))) => kind == "DECISION_TASK",
            Some(Call::SystemCall(SystemCall::SystemCall(_))) => kind == "SYSTEM_REQUEST_TASK",
            Some(Call::QueryCall(_)) => false,
        };
        if !call_valid {
            self.invariant_at("call", "TASK_DEFINITION", "Inv_call_kind");
        }
        if task.blocking.is_some()
            && !matches!(kind, "EXTERNAL_REQUEST_TASK" | "SYSTEM_REQUEST_TASK")
        {
            self.invariant_at("blocking", "TASK_DEFINITION", "Inv_blocking_kind");
        }
        if task.request_kind.is_some() && kind != "EXTERNAL_REQUEST_TASK" {
            self.invariant_at("request_kind", "TASK_DEFINITION", "Inv_request_kind_kind");
        }
        if let Some(performer) = &task.performer {
            self.at("performer", |checker| checker.performer(performer));
        }
        if let Some(TaskAction::EntryAction(entry)) = task.action.as_deref()
            && let Some(activity) = &entry.activity
        {
            self.at("action", |checker| {
                checker.at("activity", |checker| {
                    checker.context_expression(activity, false);
                });
            });
        }
        if let Some(preconditions) = &task.preconditions {
            self.at("preconditions", |checker| {
                for (index, precondition) in preconditions.iter().enumerate() {
                    checker.at(index, |checker| {
                        checker.boolean_expression(precondition);
                    });
                }
            });
        }
        if let Some(call) = &task.call {
            self.at("call", |checker| checker.call(call));
        }
        if let Some(duration) = &task.expected_duration {
            self.duration("expected_duration", duration);
        }
    }
}
