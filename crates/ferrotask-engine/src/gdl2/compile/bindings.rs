// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The data bindings: each element path resolved against its OPT, each
//! `INPUT` binding's predicates turned into the read plan, with an `is_a`
//! never in the read (`docs/architecture.md` sections 5.4, 6.8 and 9.2).

use std::collections::BTreeMap;

use openehr_cds::v2_0::expression::expression_item::ExpressionItem;
use openehr_cds::v2_0::expression::function_kind::FunctionKind;
use openehr_cds::v2_0::expression::operator_kind::OperatorKind;
use openehr_cds::v2_0::guideline::data_binding::DataBinding;
use openehr_cds::v2_0::guideline::guideline_definition::GuidelineDefinition;
use openehr_its::opt14::types::{CArchetypeRoot, OperationalTemplate};

use crate::gdl2::compile::expr::{comparable, constant_of, constant_ty};
use crate::gdl2::compile::fault::{Diagnostic, Fault};
use crate::gdl2::compile::opt::{find_root, resolve};
use crate::gdl2::program::{Binding, Origin, Predicate, ReadPlan, Relation, VariableInfo};
use crate::gdl2::types::{RmType, Ty};
use crate::terminology::mapping::LOCAL;

/// The bindings and the variables they bind.
#[derive(Debug, Default)]
pub(crate) struct Bound {
    /// The bindings, by gt-code.
    pub bindings: BTreeMap<String, Binding>,
    /// The bound variables, by gt-code.
    pub variables: BTreeMap<String, VariableInfo>,
    /// The bound gt-codes an `is_a` predicate reaches.
    pub reached: Vec<String>,
}

/// Resolves every binding of `definition` against `templates`.
pub(crate) fn bind(
    definition: &GuidelineDefinition,
    templates: &BTreeMap<String, OperationalTemplate>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Bound {
    let mut bound = Bound::default();
    for (id, binding) in definition.data_bindings.iter().flatten() {
        let at = format!("/definition/data_bindings/{id}");
        let input = match binding.r#type.as_str() {
            "INPUT" => true,
            "OUTPUT" => false,
            other => {
                diagnostics.push(Diagnostic {
                    path: format!("{at}/type"),
                    fault: Fault::BindingType {
                        binding: id.clone(),
                        found: other.to_owned(),
                    },
                });
                continue;
            }
        };
        let Some(template_id) = binding.template_id.clone() else {
            diagnostics.push(Diagnostic {
                path: at,
                fault: Fault::NoTemplate {
                    binding: id.clone(),
                },
            });
            continue;
        };
        let Some(template) = templates.get(&template_id) else {
            continue;
        };
        let Some(root) = find_root(template, &binding.model_id) else {
            diagnostics.push(Diagnostic {
                path: format!("{at}/model_id"),
                fault: Fault::UnknownArchetype {
                    archetype_id: binding.model_id.clone(),
                    template_id,
                },
            });
            continue;
        };
        let elements = bind_elements(id, input, binding, root, &mut bound, diagnostics);
        let read = if input {
            let operands = Operands {
                id,
                root,
                elements: &elements,
            };
            Some(read_plan(
                binding,
                &template_id,
                &operands,
                &mut bound,
                diagnostics,
            ))
        } else {
            if binding.predicates.as_ref().is_some_and(|p| !p.is_empty()) {
                diagnostics.push(Diagnostic {
                    path: format!("{at}/predicates"),
                    fault: Fault::Predicate,
                });
            }
            None
        };
        bound.bindings.insert(
            id.clone(),
            Binding {
                id: id.clone(),
                input,
                archetype_id: binding.model_id.clone(),
                template_id,
                elements,
                read,
            },
        );
    }
    bound
}

/// Builds the read plan of an `INPUT` binding from its predicates.
fn read_plan(
    binding: &DataBinding,
    template_id: &str,
    operands: &Operands<'_>,
    bound: &mut Bound,
    diagnostics: &mut Vec<Diagnostic>,
) -> ReadPlan {
    let mut plan = ReadPlan {
        archetype_id: binding.model_id.clone(),
        template_id: template_id.to_owned(),
        select: operands.elements.values().cloned().collect(),
        filter: Vec::new(),
        tested: Vec::new(),
        extreme: None,
    };
    for (index, predicate) in binding.predicates.iter().flatten().enumerate() {
        let at = format!(
            "/definition/data_bindings/{}/predicates/{index}",
            operands.id
        );
        let compiled = match predicate_of(&predicate.expression, operands) {
            Ok(compiled) => compiled,
            Err(fault) => {
                diagnostics.push(Diagnostic { path: at, fault });
                continue;
            }
        };
        let path = match &compiled {
            Predicate::Compare { path, .. }
            | Predicate::IsA { path, .. }
            | Predicate::Extreme { path, .. } => path.clone(),
        };
        if !plan.select.contains(&path) {
            plan.select.push(path);
        }
        match compiled {
            Predicate::Compare { .. } => plan.filter.push(compiled),
            Predicate::IsA {
                bound: ref code, ..
            } => {
                bound.reached.push(code.clone());
                plan.tested.push(compiled);
            }
            Predicate::Extreme { .. } if plan.extreme.is_some() => diagnostics.push(Diagnostic {
                path: at,
                fault: Fault::Predicate,
            }),
            Predicate::Extreme { .. } => plan.extreme = Some(compiled),
        }
    }
    plan
}

/// What a predicate operand may name: the binding's own elements, or a path
/// within its archetype.
struct Operands<'a> {
    id: &'a str,
    root: &'a CArchetypeRoot,
    elements: &'a BTreeMap<String, String>,
}

// NOTE: FerroTASK #45 and #321, patched GDL2 §5.2.2.4: a predicate takes a path
// within its own binding's archetype, and an is_a on one is tested after the read.
/// Returns the archetype path a predicate operand names and the RM types
/// the template admits there.
fn operand_path(
    item: &ExpressionItem,
    operands: &Operands<'_>,
) -> Result<(String, Vec<RmType>), Fault> {
    let ExpressionItem::Variable(variable) = item else {
        return Err(Fault::Predicate);
    };
    if variable.attribute.is_some() {
        return Err(Fault::Predicate);
    }
    let path = match &variable.path {
        Some(path) if variable.code == operands.id => path.clone(),
        Some(_) => return Err(Fault::PathOperand),
        None => operands
            .elements
            .get(&variable.code)
            .cloned()
            .ok_or(Fault::Predicate)?,
    };
    let types = resolve(operands.root, &path).map_err(|_unresolved| Fault::UnresolvedPath {
        element: variable.code.clone(),
    })?;
    Ok((path, types))
}

/// Reads one predicate: a comparison of an operand with a constant, an
/// `is_a` or `!is_a` of a text element against a local gt-code, or `max` or
/// `min` of an operand.
fn predicate_of(item: &ExpressionItem, operands: &Operands<'_>) -> Result<Predicate, Fault> {
    match item {
        ExpressionItem::FunctionCall(call) => {
            let greatest = match call.function {
                FunctionKind::Max => true,
                FunctionKind::Min => false,
                _ => return Err(Fault::Predicate),
            };
            let Some([operand]) = call.items.as_deref() else {
                return Err(Fault::Predicate);
            };
            let (path, types) = operand_path(operand, operands)?;
            if !comparable(Relation::Less, &Ty::Rm(types.clone()), &Ty::Rm(types)) {
                return Err(Fault::Predicate);
            }
            Ok(Predicate::Extreme { path, greatest })
        }
        ExpressionItem::BinaryOperator(binary) => {
            let (path, types) = operand_path(&binary.left, operands)?;
            if matches!(binary.operator, OperatorKind::IsA | OperatorKind::IsNotA) {
                let code = match binary.right.as_ref() {
                    ExpressionItem::CodePhraseConstant(c) => &c.value,
                    ExpressionItem::CodedTextConstant(c) => &c.value.defining_code,
                    _ => return Err(Fault::IsAOperand),
                };
                let text = types
                    .iter()
                    .all(|t| matches!(t, RmType::DvText | RmType::DvCodedText));
                if code.terminology_id.value != LOCAL || !text {
                    return Err(Fault::IsAOperand);
                }
                return Ok(Predicate::IsA {
                    path,
                    bound: code.code_string.clone(),
                    negated: binary.operator == OperatorKind::IsNotA,
                });
            }
            let operator = match binary.operator {
                OperatorKind::Equality => Relation::Equal,
                OperatorKind::Inequality => Relation::NotEqual,
                OperatorKind::LessThan => Relation::Less,
                OperatorKind::GreaterThan => Relation::Greater,
                OperatorKind::LessThanOrEqual => Relation::LessOrEqual,
                OperatorKind::GreaterThanOrEqual => Relation::GreaterOrEqual,
                _ => return Err(Fault::Predicate),
            };
            let constant = constant_of(&binary.right).ok_or(Fault::Predicate)?;
            if !comparable(operator, &Ty::Rm(types), &constant_ty(&constant)) {
                return Err(Fault::Predicate);
            }
            Ok(Predicate::Compare {
                path,
                operator,
                constant: Box::new(constant),
            })
        }
        _ => Err(Fault::Predicate),
    }
}

/// Resolves every element of one binding against its archetype root.
fn bind_elements(
    id: &str,
    input: bool,
    binding: &DataBinding,
    root: &CArchetypeRoot,
    bound: &mut Bound,
    diagnostics: &mut Vec<Diagnostic>,
) -> BTreeMap<String, String> {
    let at = format!("/definition/data_bindings/{id}");
    let mut elements = BTreeMap::new();
    for (code, element) in binding.elements.iter().flatten() {
        match resolve(root, &element.path) {
            Ok(types) => {
                elements.insert(code.clone(), element.path.clone());
                bound.variables.insert(
                    code.clone(),
                    VariableInfo {
                        origin: if input {
                            Origin::Input {
                                binding: id.to_owned(),
                            }
                        } else {
                            Origin::Output {
                                binding: id.to_owned(),
                            }
                        },
                        types,
                        path: Some(element.path.clone()),
                        unit: match element.units.as_deref() {
                            Some([unit]) => Some(unit.clone()),
                            _ => None,
                        },
                    },
                );
            }
            Err(_) => diagnostics.push(Diagnostic {
                path: format!("{at}/elements/{code}/path"),
                fault: Fault::UnresolvedPath {
                    element: code.clone(),
                },
            }),
        }
    }
    elements
}
