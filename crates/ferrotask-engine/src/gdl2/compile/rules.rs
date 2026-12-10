// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The pre-conditions, default actions, rules and templates of a guideline,
//! compiled in evaluation order so the sequential `when` of patched GDL2
//! §5.2.2.3 is checked as it runs (FerroTASK #138, `docs/architecture.md`
//! sections 6.2 and 6.2.1).

use std::collections::{BTreeMap, BTreeSet};

use openehr_cds::v2_0::expression::assignment::Assignment;
use openehr_cds::v2_0::expression::statement::Statement as CdsStatement;
use openehr_cds::v2_0::guideline::guideline::Guideline;

use crate::gdl2::compile::bindings::Bound;
use crate::gdl2::compile::expr::{
    CURRENT_DATE_TIME, Found, Place, Scope, lower, resolve_attribute,
};
use crate::gdl2::compile::fault::{Diagnostic, Fault};
use crate::gdl2::program::{
    Assign, Expr, Origin, Rule, Segment, Slots, Statement, Template, VariableInfo,
};
use crate::gdl2::types::{Attribute, RmType, Ty};

/// What the rule compilation produces.
#[derive(Debug, Default)]
pub(crate) struct Compiled {
    pub variables: BTreeMap<String, VariableInfo>,
    pub locals: BTreeMap<String, Slots>,
    pub pre_conditions: Vec<Expr>,
    pub default_actions: Vec<Assign>,
    pub rules: Vec<Rule>,
    pub templates: BTreeMap<String, Template>,
    pub reached: BTreeSet<String>,
}

/// The state the compilation carries through evaluation order.
struct State<'a> {
    defined: &'a BTreeSet<String>,
    rules: BTreeSet<String>,
    templates: BTreeSet<String>,
    compiled: Compiled,
    assigned: BTreeSet<String>,
    diagnostics: &'a mut Vec<Diagnostic>,
}

impl State<'_> {
    fn refuse(&mut self, path: impl Into<String>, fault: Fault) {
        self.diagnostics.push(Diagnostic {
            path: path.into(),
            fault,
        });
    }

    /// Lowers one expression, moving its faults and facts into the state.
    fn lower(
        &mut self,
        item: &openehr_cds::v2_0::expression::expression_item::ExpressionItem,
        place: Place,
        path: &str,
        rule: &str,
    ) -> Option<(Expr, Ty)> {
        let mut found = Found::default();
        let scope = Scope {
            variables: &self.compiled.variables,
            locals: &self.compiled.locals,
            assigned: &self.assigned,
            rules: &self.rules,
            defined: self.defined,
        };
        let lowered = lower(item, place, &scope, &mut found);
        for fault in found.faults {
            self.refuse(path, fault);
        }
        for variable in found.unassigned {
            self.refuse(
                path,
                Fault::WhenReadsUnassigned {
                    rule: rule.to_owned(),
                    variable,
                },
            );
        }
        self.compiled.reached.extend(found.reached);
        lowered
    }

    /// Compiles an assertion list of a pre-condition or a `when`.
    fn assertions(
        &mut self,
        items: &[openehr_cds::v2_0::expression::assertion::Assertion],
        at: &str,
        rule: &str,
    ) -> Vec<Expr> {
        let mut out = Vec::new();
        for (index, assertion) in items.iter().enumerate() {
            let path = format!("{at}/{index}");
            match self.lower(&assertion.expression, Place::Condition, &path, rule) {
                Some((expr, Ty::Boolean)) => out.push(expr),
                Some((_, ty)) => self.refuse(
                    path,
                    Fault::NotBoolean {
                        found: ty.to_string(),
                    },
                ),
                None => {}
            }
        }
        out
    }

    /// Compiles one assignment; a template-local one sets no type of the
    /// program's variables.
    fn assign(
        &mut self,
        assignment: &Assignment,
        path: &str,
        rule: &str,
        template_local: bool,
    ) -> Option<(Assign, String)> {
        let code = assignment.variable.code.clone();
        let value = self.lower(&assignment.expression, Place::Value, path, rule);
        let name = assignment.variable.attribute.as_deref();
        let info = self.compiled.variables.get(&code).cloned();
        if let Some(VariableInfo {
            origin: Origin::Input { .. },
            ..
        }) = info
        {
            self.refuse(
                path,
                Fault::ThenAssignsInput {
                    rule: rule.to_owned(),
                    variable: code,
                },
            );
            return None;
        }
        let (value, found) = value?;
        if template_local {
            let attribute = name.and_then(Attribute::from_name);
            return Some((
                Assign {
                    variable: code.clone(),
                    attribute,
                    expression: value,
                },
                code,
            ));
        }
        let Some(info) = info else {
            self.refuse(path, Fault::UnknownVariable { code });
            return None;
        };
        let (attribute, expected) = match (&info.origin, name) {
            (Origin::Internal, name) => {
                let attribute = match name {
                    Some(n) => {
                        let Some(a) = Attribute::from_name(n) else {
                            self.refuse(
                                path,
                                Fault::Attribute {
                                    code,
                                    attribute: n.to_owned(),
                                    types: "local variable".to_owned(),
                                },
                            );
                            return None;
                        };
                        Some(a)
                    }
                    None => None,
                };
                let slots = self.compiled.locals.entry(code.clone()).or_default();
                let slot = match attribute {
                    Some(a) => slots.attributes.entry(a).or_insert_with(|| found.clone()),
                    None => slots.whole.get_or_insert_with(|| found.clone()),
                };
                (attribute, slot.clone())
            }
            (_, Some(n)) => {
                let mut faults = Found::default();
                let Some((a, ty)) = resolve_attribute(&code, n, &info.types, &mut faults) else {
                    for fault in faults.faults {
                        self.refuse(path, fault);
                    }
                    return None;
                };
                (Some(a), ty)
            }
            (_, None) => (None, Ty::Rm(info.types.clone())),
        };
        if !assignable(&expected, &found) {
            self.refuse(
                path,
                Fault::Assignment {
                    code,
                    expected: expected.to_string(),
                    found: found.to_string(),
                },
            );
            return None;
        }
        Some((
            Assign {
                variable: code.clone(),
                attribute,
                expression: value,
            },
            code,
        ))
    }
}

/// Returns whether a value of `found` may be assigned where `expected` is
/// held: the type itself, an Integer as a Real, or a whole data value from
/// the primitive its `value` or `magnitude` holds.
fn assignable(expected: &Ty, found: &Ty) -> bool {
    use crate::gdl2::types::RmType;
    if expected.accepts(found) {
        return true;
    }
    match (expected, found) {
        (Ty::Rm(types), Ty::Boolean) => types == &[RmType::DvBoolean],
        (Ty::Rm(types), Ty::Integer) => types == &[RmType::DvCount],
        (Ty::Rm(types), Ty::String) => types == &[RmType::DvText],
        (Ty::Rm(types), Ty::CodePhrase) => types
            .iter()
            .all(|t| matches!(t, RmType::DvText | RmType::DvCodedText)),
        _ => false,
    }
}

/// Returns the number of a gt-code, the tie-break of section 6.2.
pub(crate) fn gt_number(code: &str) -> Option<u64> {
    let digits = code.strip_prefix("gt")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Compiles the guideline's expressions over the bindings `bound`.
pub(crate) fn compile_rules(
    guideline: &Guideline,
    bound: &Bound,
    defined: &BTreeSet<String>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Compiled {
    let definition = &guideline.definition;
    let mut state = State {
        defined,
        rules: definition
            .rules
            .iter()
            .flatten()
            .map(|(k, _)| k.clone())
            .collect(),
        templates: definition
            .templates
            .iter()
            .flatten()
            .map(|(k, _)| k.clone())
            .collect(),
        compiled: Compiled {
            variables: bound.variables.clone(),
            reached: bound.reached.iter().cloned().collect(),
            ..Compiled::default()
        },
        assigned: BTreeSet::new(),
        diagnostics,
    };
    declare_locals(guideline, &mut state);
    check_defined(guideline, &mut state);

    state.compiled.pre_conditions = state.assertions(
        definition.pre_conditions.as_deref().unwrap_or_default(),
        "/definition/pre_conditions",
        "pre_conditions",
    );
    for (index, assignment) in definition.default_actions.iter().flatten().enumerate() {
        let path = format!("/definition/default_actions/{index}");
        if let Some((assign, code)) = state.assign(assignment, &path, "default_actions", false) {
            state.assigned.insert(code);
            state.compiled.default_actions.push(assign);
        }
    }

    let mut ordered = Vec::new();
    for (id, rule) in definition.rules.iter().flatten() {
        match gt_number(id) {
            Some(number) => ordered.push((rule.priority, number, id, rule)),
            None => state.refuse(
                format!("/definition/rules/{id}"),
                Fault::NotAGtCode { code: id.clone() },
            ),
        }
    }
    // NOTE: GDL2 §5.2.2.3, higher priority first; equal priorities by ascending
    // gt-code number, docs/architecture.md section 6.2 (our own design).
    ordered.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for (priority, _, id, rule) in ordered {
        let at = format!("/definition/rules/{id}");
        let when = rule
            .when
            .as_deref()
            .map(|when| state.assertions(when, &format!("{at}/when"), id));
        let mut then = Vec::new();
        let mut targets = Vec::new();
        for (index, statement) in rule.then.iter().flatten().enumerate() {
            let path = format!("{at}/then/{index}");
            match statement {
                CdsStatement::Assignment(assignment) => {
                    if let Some((assign, code)) = state.assign(assignment, &path, id, false) {
                        targets.push(code);
                        then.push(Statement::Assign(Box::new(assign)));
                    }
                }
                // NOTE: FerroTASK #231, patched GDL2 §5.2.2.3: a then holds assignments and
                // use_template statements, run in the order given.
                CdsStatement::UseTemplate(use_template) => {
                    if !state.templates.contains(&use_template.template_id) {
                        state.refuse(
                            path.clone(),
                            Fault::UnknownTemplate {
                                template: use_template.template_id.clone(),
                            },
                        );
                    }
                    let mut assignments = Vec::new();
                    for (i, assignment) in use_template.assignments.iter().flatten().enumerate() {
                        let path = format!("{path}/assignments/{i}");
                        if let Some((assign, _)) = state.assign(assignment, &path, id, true) {
                            assignments.push(assign);
                        }
                    }
                    then.push(Statement::UseTemplate {
                        template: use_template.template_id.clone(),
                        assignments,
                    });
                }
                CdsStatement::Assertion(_) => state.refuse(path, Fault::AssertionInThen),
            }
        }
        state.assigned.extend(targets);
        state.compiled.rules.push(Rule {
            id: id.clone(),
            priority,
            when,
            then,
        });
    }
    split_templates(guideline, &mut state);
    state.compiled
}

/// Splits every output template's object and checks each mention.
fn split_templates(guideline: &Guideline, state: &mut State<'_>) {
    for (id, template) in guideline.definition.templates.iter().flatten() {
        // NOTE: FerroTASK #335, patched GDL2 §5.2.2.6: the object is the text of a JSON
        // object, checked at load.
        #[expect(
            clippy::zero_sized_map_values,
            reason = "the map checks the object shape and reads no member value"
        )]
        let object: Result<BTreeMap<String, serde::de::IgnoredAny>, _> =
            serde_json::from_str(&template.object);
        if object.is_err() {
            state.refuse(
                format!("/definition/templates/{id}/object"),
                Fault::TemplateObject,
            );
        }
        let (segments, faults) = segments(&template.object);
        let at = format!("/definition/templates/{id}/object");
        for fault in faults {
            state.refuse(at.clone(), fault);
        }
        for segment in &segments {
            let Segment::Mention { code, attribute } = segment else {
                continue;
            };
            if !state.defined.contains(code) && code != CURRENT_DATE_TIME {
                state.refuse(at.clone(), Fault::UndefinedCode { code: code.clone() });
                continue;
            }
            let types = match (code.as_str(), state.compiled.variables.get(code)) {
                (CURRENT_DATE_TIME, _) => vec![RmType::DvDateTime],
                (_, Some(info)) if info.origin != Origin::Internal => info.types.clone(),
                _ => continue,
            };
            if let Some(attribute) = attribute {
                let mut found = Found::default();
                resolve_attribute(code, attribute.name(), &types, &mut found);
                for fault in found.faults {
                    state.refuse(at.clone(), fault);
                }
            }
        }
        state.compiled.templates.insert(
            id.clone(),
            Template {
                id: id.clone(),
                name: template.name.clone(),
                segments,
            },
        );
    }
}

/// Declares every local variable: those `internal_variables` lists and every
/// unbound target of a default action or a `then` assignment (GDL2 §4.3.5).
fn declare_locals(guideline: &Guideline, state: &mut State<'_>) {
    let definition = &guideline.definition;
    let listed = definition
        .internal_variables
        .iter()
        .flatten()
        .map(|variable| variable.code.clone());
    let assigned = definition
        .default_actions
        .iter()
        .flatten()
        .chain(
            definition
                .rules
                .iter()
                .flatten()
                .flat_map(|(_, rule)| rule.then.iter().flatten())
                .filter_map(|statement| match statement {
                    CdsStatement::Assignment(assignment) => Some(assignment),
                    _ => None,
                }),
        )
        .map(|assignment| assignment.variable.code.clone());
    for code in listed.chain(assigned).collect::<BTreeSet<_>>() {
        state
            .compiled
            .variables
            .entry(code)
            .or_insert_with(|| VariableInfo {
                origin: Origin::Internal,
                types: Vec::new(),
                path: None,
                unit: None,
            });
    }
}

/// Checks every gt-code the guideline uses against its terminology.
fn check_defined(guideline: &Guideline, state: &mut State<'_>) {
    let definition = &guideline.definition;
    let mut codes: Vec<(String, String)> = vec![("/concept".to_owned(), guideline.concept.clone())];
    for (id, binding) in definition.data_bindings.iter().flatten() {
        codes.push((format!("/definition/data_bindings/{id}"), id.clone()));
        for (code, _) in binding.elements.iter().flatten() {
            codes.push((
                format!("/definition/data_bindings/{id}/elements/{code}"),
                code.clone(),
            ));
        }
    }
    for id in &state.rules {
        codes.push((format!("/definition/rules/{id}"), id.clone()));
    }
    for id in &state.templates {
        codes.push((format!("/definition/templates/{id}"), id.clone()));
    }
    for (code, info) in &state.compiled.variables {
        if info.origin == Origin::Internal {
            codes.push(("/definition/internal_variables".to_owned(), code.clone()));
        }
    }
    for code in &state.compiled.reached {
        codes.push(("/ontology/term_bindings".to_owned(), code.clone()));
    }
    for (path, code) in codes {
        if !state.defined.contains(&code) {
            state.refuse(path, Fault::UndefinedCode { code });
        }
    }
}

/// Splits a template's object into text and `{$gtNNNN}` or
/// `{$gtNNNN.attribute}` mentions, once at load.
pub(crate) fn segments(object: &str) -> (Vec<Segment>, Vec<Fault>) {
    let mut segments = Vec::new();
    let mut faults = Vec::new();
    let mut rest = object;
    while let Some(start) = rest.find("{$") {
        let (before, tail) = rest.split_at(start);
        let Some(end) = tail.find('}') else {
            break;
        };
        let (mention, after) = tail.split_at(end + 1);
        let inner = mention
            .strip_prefix("{$")
            .and_then(|m| m.strip_suffix('}'))
            .unwrap_or_default();
        let (code, attribute) = match inner.split_once('.') {
            Some((code, name)) => (code, Attribute::from_name(name)),
            None => (inner, None),
        };
        let mentions = gt_number(code).is_some() || code == CURRENT_DATE_TIME;
        if let (true, Some((_, name)), None) = (mentions, inner.split_once('.'), attribute) {
            faults.push(Fault::Attribute {
                code: code.to_owned(),
                attribute: name.to_owned(),
                types: "template mention".to_owned(),
            });
        }
        if !mentions {
            segments.push(Segment::Text {
                text: format!("{before}{mention}"),
            });
        } else {
            if !before.is_empty() {
                segments.push(Segment::Text {
                    text: before.to_owned(),
                });
            }
            segments.push(Segment::Mention {
                code: code.to_owned(),
                attribute,
            });
        }
        rest = after;
    }
    if !rest.is_empty() {
        segments.push(Segment::Text {
            text: rest.to_owned(),
        });
    }
    (segments, faults)
}

#[cfg(test)]
mod tests {
    use super::{gt_number, segments};
    use crate::gdl2::program::Segment;
    use crate::gdl2::types::Attribute;

    #[test]
    fn a_gt_code_has_a_number_and_anything_else_none() {
        assert_eq!(Some(26), gt_number("gt0026"));
        assert_eq!(None, gt_number("at0026"));
        assert_eq!(None, gt_number("gt"));
        assert_eq!(None, gt_number("gt00x1"));
    }

    #[test]
    fn a_template_object_splits_into_text_and_mentions() {
        assert_eq!(
            vec![
                Segment::Text {
                    text: "{\"summary\":\"".to_owned()
                },
                Segment::Mention {
                    code: "gt0009".to_owned(),
                    attribute: None
                },
                Segment::Text {
                    text: "\",\"score\":".to_owned()
                },
                Segment::Mention {
                    code: "gt0030".to_owned(),
                    attribute: Some(Attribute::Magnitude)
                },
                Segment::Text {
                    text: "}".to_owned()
                },
            ],
            segments("{\"summary\":\"{$gt0009}\",\"score\":{$gt0030.magnitude}}").0
        );
    }
}
