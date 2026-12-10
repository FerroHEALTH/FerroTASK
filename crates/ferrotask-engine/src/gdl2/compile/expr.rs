// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Lowering one GDL2 expression of the generated model into the compiled
//! [`Expr`], resolving every variable and checking every type
//! (`docs/architecture.md` sections 5.2, 6.2.1, 6.6 and 6.8).

use std::collections::{BTreeMap, BTreeSet};

use openehr_cds::v2_0::expression::expression_item::ExpressionItem;
use openehr_cds::v2_0::expression::function_kind::FunctionKind;
use openehr_cds::v2_0::expression::operator_kind::OperatorKind;
use openehr_cds::v2_0::expression::variable::Variable;

use crate::gdl2::compile::fault::Fault;
use crate::gdl2::program::{
    Aggregate, Arithmetic, Constant, Expr, Function, Origin, Relation, Slots, VariableInfo,
};
use crate::gdl2::types::{Attribute, RmType, Ty};
use crate::terminology::mapping::LOCAL;

/// The code GDL2 writes `$currentDateTime` with.
pub(crate) const CURRENT_DATE_TIME: &str = "currentDateTime";

/// Where an expression stands, which decides what it may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// A pre-condition or a rule's `when`: an output or local variable must
    /// be assigned earlier (FerroTASK #138).
    Condition,
    /// The value of an assignment.
    Value,
}

/// What lowering knows of the guideline.
pub(crate) struct Scope<'a> {
    /// Every bound variable and every local variable.
    pub variables: &'a BTreeMap<String, VariableInfo>,
    /// The types each local variable holds so far in evaluation order.
    pub locals: &'a BTreeMap<String, Slots>,
    /// The output and local variables assigned so far in evaluation order.
    pub assigned: &'a BTreeSet<String>,
    /// The rule ids of the guideline.
    pub rules: &'a BTreeSet<String>,
    /// The gt-codes of the guideline's terminology.
    pub defined: &'a BTreeSet<String>,
}

/// The facts one lowering collects beside the expression.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// Every fault, in order.
    pub faults: Vec<Fault>,
    /// The bound gt-codes an `is_a` reaches.
    pub reached: BTreeSet<String>,
    /// The output and local variables a condition read before assignment.
    pub unassigned: BTreeSet<String>,
}

/// Lowers `item`; `None` when a fault is recorded in `found`.
pub(crate) fn lower(
    item: &ExpressionItem,
    place: Place,
    scope: &Scope<'_>,
    found: &mut Found,
) -> Option<(Expr, Ty)> {
    match item {
        ExpressionItem::BooleanConstant(c) => {
            Some(constant(Constant::Boolean(c.value), Ty::Boolean))
        }
        ExpressionItem::IntegerConstant(c) => {
            Some(constant(Constant::Integer(i64::from(c.value)), Ty::Integer))
        }
        // NOTE: FerroTASK #123, patched GDL2 §5.3.2.21: the reader converted the literal
        // once to the nearest binary64, which the program keeps.
        ExpressionItem::RealConstant(c) => Some(constant(Constant::Real(c.value), Ty::Real)),
        ExpressionItem::StringConstant(c) => {
            Some(constant(Constant::String(c.value.clone()), Ty::String))
        }
        ExpressionItem::DateTimeConstant(c) => Some(constant(
            Constant::DateTime(c.value.value.clone()),
            Ty::DateTime,
        )),
        ExpressionItem::DateConstant(c) => {
            Some(constant(Constant::Date(c.value.value.clone()), Ty::Date))
        }
        ExpressionItem::NullConstant(_) => Some((Expr::Null, Ty::Null)),
        ExpressionItem::CodePhraseConstant(c) => Some(constant(
            Constant::CodePhrase(c.value.clone()),
            Ty::CodePhrase,
        )),
        ExpressionItem::CodedTextConstant(c) => Some(constant(
            Constant::CodedText(c.value.clone()),
            Ty::CodePhrase,
        )),
        ExpressionItem::OrdinalConstant(c) => Some(constant(
            Constant::Ordinal(c.value.clone()),
            Ty::Rm(vec![RmType::DvOrdinal]),
        )),
        ExpressionItem::QuantityConstant(c) => Some(constant(
            Constant::Quantity(c.value.clone()),
            Ty::Rm(vec![RmType::DvQuantity]),
        )),
        ExpressionItem::Variable(variable) => read(variable, place, scope, found),
        ExpressionItem::UnaryOperator(unary) => {
            unary_operator(&unary.operator, &unary.operand, place, scope, found)
        }
        ExpressionItem::BinaryOperator(binary) => binary_operator(
            &binary.operator,
            &binary.left,
            &binary.right,
            place,
            scope,
            found,
        ),
        ExpressionItem::FunctionCall(call) => function_call(
            &call.function,
            call.items.as_deref().unwrap_or_default(),
            place,
            scope,
            found,
        ),
    }
}

fn constant(value: Constant, ty: Ty) -> (Expr, Ty) {
    (Expr::Constant { value }, ty)
}

/// Returns the type a constant holds.
pub(crate) fn constant_ty(constant: &Constant) -> Ty {
    match constant {
        Constant::Boolean(_) => Ty::Boolean,
        Constant::Integer(_) => Ty::Integer,
        Constant::Real(_) => Ty::Real,
        Constant::String(_) => Ty::String,
        Constant::DateTime(_) => Ty::DateTime,
        Constant::Date(_) => Ty::Date,
        Constant::CodePhrase(_) | Constant::CodedText(_) => Ty::CodePhrase,
        Constant::Ordinal(_) => Ty::Rm(vec![RmType::DvOrdinal]),
        Constant::Quantity(_) => Ty::Rm(vec![RmType::DvQuantity]),
    }
}

/// Resolves the attribute `name` of a variable whose value has `types`.
pub(crate) fn resolve_attribute(
    code: &str,
    name: &str,
    types: &[RmType],
    found: &mut Found,
) -> Option<(Attribute, Ty)> {
    let fault = || Fault::Attribute {
        code: code.to_owned(),
        attribute: name.to_owned(),
        types: Ty::Rm(types.to_vec()).to_string(),
    };
    let Some(attribute) = Attribute::from_name(name) else {
        found.faults.push(fault());
        return None;
    };
    let mut ty: Option<Ty> = None;
    for rm in types {
        match (rm.attribute(attribute), &ty) {
            (Some(t), None) => ty = Some(t),
            (Some(t), Some(seen)) if &t == seen => {}
            _ => {
                found.faults.push(fault());
                return None;
            }
        }
    }
    let Some(ty) = ty else {
        found.faults.push(fault());
        return None;
    };
    Some((attribute, ty))
}

fn read(
    variable: &Variable,
    place: Place,
    scope: &Scope<'_>,
    found: &mut Found,
) -> Option<(Expr, Ty)> {
    if variable.path.is_some() {
        found.faults.push(Fault::PathOperand);
        return None;
    }
    let attribute = variable.attribute.as_deref();
    if variable.code == CURRENT_DATE_TIME {
        let Some(name) = attribute else {
            return Some((Expr::CurrentDateTime { attribute: None }, Ty::DateTime));
        };
        let (attribute, ty) =
            resolve_attribute(&variable.code, name, &[RmType::DvDateTime], found)?;
        return Some((
            Expr::CurrentDateTime {
                attribute: Some(attribute),
            },
            ty,
        ));
    }
    let Some(info) = scope.variables.get(&variable.code) else {
        found.faults.push(Fault::UnknownVariable {
            code: variable.code.clone(),
        });
        return None;
    };
    if place == Place::Condition
        && !matches!(info.origin, Origin::Input { .. })
        && !scope.assigned.contains(&variable.code)
    {
        found.unassigned.insert(variable.code.clone());
    }
    let code = variable.code.clone();
    let (attribute, ty) = match (&info.origin, attribute) {
        (Origin::Internal, name) => {
            let slots = scope.locals.get(&code);
            let attribute = name.and_then(Attribute::from_name);
            let ty = match attribute {
                Some(a) => slots.and_then(|s| s.attributes.get(&a)).cloned(),
                None => slots.and_then(|s| s.whole.clone()),
            };
            if name.is_some() && attribute.is_none() {
                found.faults.push(Fault::Attribute {
                    code,
                    attribute: name.unwrap_or_default().to_owned(),
                    types: "local variable".to_owned(),
                });
                return None;
            }
            let Some(ty) = ty else {
                found.faults.push(Fault::LocalUntyped { code });
                return None;
            };
            (attribute, ty)
        }
        (_, Some(name)) => {
            let (attribute, ty) = resolve_attribute(&code, name, &info.types, found)?;
            (Some(attribute), ty)
        }
        (_, None) => (None, Ty::Rm(info.types.clone())),
    };
    Some((Expr::Variable { code, attribute }, ty))
}

fn boolean(
    operator: &str,
    item: &ExpressionItem,
    place: Place,
    scope: &Scope<'_>,
    found: &mut Found,
) -> Option<Expr> {
    let (expr, ty) = lower(item, place, scope, found)?;
    if ty != Ty::Boolean {
        found.faults.push(Fault::Operand {
            operator: operator.to_owned(),
            found: ty.to_string(),
        });
        return None;
    }
    Some(expr)
}

fn unary_operator(
    operator: &OperatorKind,
    operand: &ExpressionItem,
    place: Place,
    scope: &Scope<'_>,
    found: &mut Found,
) -> Option<(Expr, Ty)> {
    match operator {
        OperatorKind::Not => {
            let operand = boolean("!", operand, place, scope, found)?;
            Some((
                Expr::Not {
                    operand: Box::new(operand),
                },
                Ty::Boolean,
            ))
        }
        OperatorKind::Fired => {
            let ExpressionItem::Variable(rule) = operand else {
                found.faults.push(Fault::UnknownOperator {
                    operator: "fired".to_owned(),
                });
                return None;
            };
            if !scope.rules.contains(&rule.code) {
                found.faults.push(Fault::FiredUnknownRule {
                    code: rule.code.clone(),
                });
                return None;
            }
            Some((
                Expr::Fired {
                    rule: rule.code.clone(),
                },
                Ty::Boolean,
            ))
        }
        OperatorKind::UnaryMinus => {
            let (operand, ty) = lower(operand, place, scope, found)?;
            if !ty.is_numeric() && ty != Ty::Rm(vec![RmType::DvQuantity]) {
                found.faults.push(Fault::Operand {
                    operator: "-".to_owned(),
                    found: ty.to_string(),
                });
                return None;
            }
            Some((
                Expr::Negate {
                    operand: Box::new(operand),
                },
                ty,
            ))
        }
        OperatorKind::ForAll => {
            let inner = boolean("∀", operand, place, scope, found)?;
            let mut bindings = BTreeSet::new();
            mentioned_inputs(&inner, scope, &mut bindings);
            if bindings.len() != 1 {
                found.faults.push(Fault::ForAll {
                    bindings: bindings.into_iter().collect(),
                });
                return None;
            }
            let binding = bindings.into_iter().next().unwrap_or_default();
            Some((
                Expr::ForAll {
                    binding,
                    operand: Box::new(inner),
                },
                Ty::Boolean,
            ))
        }
        other => {
            found.faults.push(Fault::UnknownOperator {
                operator: other.as_str().to_owned(),
            });
            None
        }
    }
}

/// Collects the bindings of the input variables `expr` mentions.
fn mentioned_inputs(expr: &Expr, scope: &Scope<'_>, into: &mut BTreeSet<String>) {
    match expr {
        Expr::Variable { code, .. }
        | Expr::IsA { variable: code, .. }
        | Expr::Aggregate { variable: code, .. } => {
            if let Some(VariableInfo {
                origin: Origin::Input { binding },
                ..
            }) = scope.variables.get(code)
            {
                into.insert(binding.clone());
            }
        }
        Expr::Arithmetic { left, right, .. }
        | Expr::Relation { left, right, .. }
        | Expr::And { left, right }
        | Expr::Or { left, right } => {
            mentioned_inputs(left, scope, into);
            mentioned_inputs(right, scope, into);
        }
        Expr::Not { operand } | Expr::Negate { operand } | Expr::ForAll { operand, .. } => {
            mentioned_inputs(operand, scope, into);
        }
        Expr::Function { argument, .. } => mentioned_inputs(argument, scope, into),
        Expr::Constant { .. } | Expr::Null | Expr::CurrentDateTime { .. } | Expr::Fired { .. } => {}
    }
}

fn binary_operator(
    operator: &OperatorKind,
    left: &ExpressionItem,
    right: &ExpressionItem,
    place: Place,
    scope: &Scope<'_>,
    found: &mut Found,
) -> Option<(Expr, Ty)> {
    let arithmetic = match operator {
        OperatorKind::Addition => Some(Arithmetic::Add),
        OperatorKind::Subtraction => Some(Arithmetic::Subtract),
        OperatorKind::Multiplication => Some(Arithmetic::Multiply),
        OperatorKind::Division => Some(Arithmetic::Divide),
        OperatorKind::Exponent => Some(Arithmetic::Exponent),
        _ => None,
    };
    if let Some(arithmetic) = arithmetic {
        let l = lower(left, place, scope, found);
        let r = lower(right, place, scope, found);
        let ((left, lt), (right, rt)) = (l?, r?);
        for ty in [&lt, &rt] {
            if !ty.is_numeric() {
                found.faults.push(Fault::Operand {
                    operator: operator.as_str().to_owned(),
                    found: ty.to_string(),
                });
                return None;
            }
        }
        let integer = lt == Ty::Integer
            && rt == Ty::Integer
            && matches!(
                arithmetic,
                Arithmetic::Add | Arithmetic::Subtract | Arithmetic::Multiply
            );
        return Some((
            Expr::Arithmetic {
                operator: arithmetic,
                left: Box::new(left),
                right: Box::new(right),
            },
            if integer { Ty::Integer } else { Ty::Real },
        ));
    }
    let relation = match operator {
        OperatorKind::Equality => Some(Relation::Equal),
        OperatorKind::Inequality => Some(Relation::NotEqual),
        OperatorKind::LessThan => Some(Relation::Less),
        OperatorKind::GreaterThan => Some(Relation::Greater),
        OperatorKind::LessThanOrEqual => Some(Relation::LessOrEqual),
        OperatorKind::GreaterThanOrEqual => Some(Relation::GreaterOrEqual),
        _ => None,
    };
    if let Some(relation) = relation {
        let l = lower(left, place, scope, found);
        let r = lower(right, place, scope, found);
        let ((left, lt), (right, rt)) = (l?, r?);
        if !comparable(relation, &lt, &rt) {
            found.faults.push(Fault::Operand {
                operator: operator.as_str().to_owned(),
                found: format!("{lt} and {rt}"),
            });
            return None;
        }
        return Some((
            Expr::Relation {
                operator: relation,
                left: Box::new(left),
                right: Box::new(right),
            },
            Ty::Boolean,
        ));
    }
    match operator {
        OperatorKind::And | OperatorKind::Or => {
            let l = boolean(operator.as_str(), left, place, scope, found);
            let r = boolean(operator.as_str(), right, place, scope, found);
            let (left, right) = (Box::new(l?), Box::new(r?));
            Some((
                if *operator == OperatorKind::And {
                    Expr::And { left, right }
                } else {
                    Expr::Or { left, right }
                },
                Ty::Boolean,
            ))
        }
        OperatorKind::IsA | OperatorKind::IsNotA => {
            let (variable, bound) = is_a_operands(left, right, scope, found)?;
            found.reached.insert(bound.clone());
            Some((
                Expr::IsA {
                    variable,
                    bound,
                    negated: *operator == OperatorKind::IsNotA,
                },
                Ty::Boolean,
            ))
        }
        other => {
            found.faults.push(Fault::UnknownOperator {
                operator: other.as_str().to_owned(),
            });
            None
        }
    }
}

/// Checks the operands of an `is_a`: an input element of a text type on the
/// left, a code of the artefact's own terminology on the right. The input
/// rule lets every terminology call run with the read, before the rules
/// (our own design, `docs/architecture.md` section 6.1).
pub(crate) fn is_a_operands(
    left: &ExpressionItem,
    right: &ExpressionItem,
    scope: &Scope<'_>,
    found: &mut Found,
) -> Option<(String, String)> {
    let code = match right {
        ExpressionItem::CodePhraseConstant(c) => Some(&c.value),
        ExpressionItem::CodedTextConstant(c) => Some(&c.value.defining_code),
        _ => None,
    }
    .filter(|code| code.terminology_id.value == LOCAL && scope.defined.contains(&code.code_string));
    let tested = match left {
        ExpressionItem::Variable(variable)
            if variable.attribute.is_none() && variable.path.is_none() =>
        {
            scope
                .variables
                .get(&variable.code)
                .filter(|info| {
                    matches!(info.origin, Origin::Input { .. })
                        && !info.types.is_empty()
                        && info
                            .types
                            .iter()
                            .all(|t| matches!(t, RmType::DvText | RmType::DvCodedText))
                })
                .map(|_| variable.code.clone())
        }
        _ => None,
    };
    if let (Some(tested), Some(code)) = (tested, code) {
        Some((tested, code.code_string.clone()))
    } else {
        found.faults.push(Fault::IsAOperand);
        None
    }
}

/// Returns the primitive a whole data value compares as when the other
/// operand is that primitive.
fn natural(rm: RmType) -> Option<Ty> {
    match rm {
        RmType::DvBoolean => Some(Ty::Boolean),
        RmType::DvCount => Some(Ty::Integer),
        RmType::DvText | RmType::DvCodedText => Some(Ty::String),
        RmType::DvDateTime => Some(Ty::DateTime),
        RmType::DvDate => Some(Ty::Date),
        _ => None,
    }
}

/// Returns whether `relation` takes operands of types `left` and `right`.
pub(crate) fn comparable(relation: Relation, left: &Ty, right: &Ty) -> bool {
    let equality = matches!(relation, Relation::Equal | Relation::NotEqual);
    let as_primitive = |ty: &Ty| -> Option<Ty> {
        match ty {
            Ty::Rm(types) => {
                let mut naturals: Vec<_> = types.iter().map(|t| natural(*t)).collect();
                naturals.dedup();
                match naturals.as_slice() {
                    [Some(one)] => Some(one.clone()),
                    _ => None,
                }
            }
            other => Some(other.clone()),
        }
    };
    match (left, right) {
        (Ty::Null, _) | (_, Ty::Null) => equality,
        (Ty::Rm(l), Ty::Rm(r)) => {
            let all = |rm: RmType| l.iter().chain(r.iter()).all(|t| *t == rm);
            all(RmType::DvQuantity)
                || all(RmType::DvOrdinal)
                || l.iter()
                    .chain(r.iter())
                    .all(|t| matches!(t, RmType::DvDate | RmType::DvDateTime))
                || (equality && l == r)
        }
        (Ty::Rm(types), Ty::CodePhrase) | (Ty::CodePhrase, Ty::Rm(types)) => {
            equality
                && types
                    .iter()
                    .all(|t| matches!(t, RmType::DvText | RmType::DvCodedText))
        }
        _ => {
            let (Some(l), Some(r)) = (as_primitive(left), as_primitive(right)) else {
                return false;
            };
            if l.is_numeric() && r.is_numeric() {
                return true;
            }
            // NOTE: FerroTASK #335: a date compares with a date, and with a date and
            // time only at date precision.
            let temporal = |t: &Ty| matches!(t, Ty::Date | Ty::DateTime);
            if temporal(&l) && temporal(&r) {
                return true;
            }
            l == r && equality
        }
    }
}

fn function_call(
    function: &FunctionKind,
    items: &[ExpressionItem],
    place: Place,
    scope: &Scope<'_>,
    found: &mut Found,
) -> Option<(Expr, Ty)> {
    let unknown = |found: &mut Found| {
        found.faults.push(Fault::UnknownFunction {
            function: function.as_str().to_owned(),
        });
    };
    let [item] = items else {
        unknown(found);
        return None;
    };
    let aggregate = match function {
        FunctionKind::Count => Some(Aggregate::Count),
        FunctionKind::Sum => Some(Aggregate::Sum),
        FunctionKind::Max => Some(Aggregate::Max),
        FunctionKind::Min => Some(Aggregate::Min),
        _ => None,
    };
    if let Some(aggregate) = aggregate {
        return aggregate_call(aggregate, function, item, place, scope, found);
    }
    let function = match function {
        FunctionKind::Abs => Function::Abs,
        FunctionKind::Ceil => Function::Ceil,
        FunctionKind::Floor => Function::Floor,
        FunctionKind::Round => Function::Round,
        FunctionKind::Exp => Function::Exp,
        FunctionKind::Log => Function::Log,
        FunctionKind::Log10 => Function::Log10,
        FunctionKind::Log1p => Function::Log1p,
        FunctionKind::Sqrt => Function::Sqrt,
        FunctionKind::Sin => Function::Sin,
        FunctionKind::Cos => Function::Cos,
        _ => {
            unknown(found);
            return None;
        }
    };
    let (argument, ty) = lower(item, place, scope, found)?;
    if !ty.is_numeric() {
        unknown(found);
        return None;
    }
    let result = if function == Function::Round {
        Ty::Integer
    } else {
        Ty::Real
    };
    Some((
        Expr::Function {
            function,
            argument: Box::new(argument),
        },
        result,
    ))
}

fn aggregate_call(
    aggregate: Aggregate,
    function: &FunctionKind,
    item: &ExpressionItem,
    place: Place,
    scope: &Scope<'_>,
    found: &mut Found,
) -> Option<(Expr, Ty)> {
    let refuse = |found: &mut Found| {
        found.faults.push(Fault::AggregateOperand {
            function: function.as_str().to_owned(),
        });
    };
    let ExpressionItem::Variable(variable) = item else {
        refuse(found);
        return None;
    };
    let Some(info) = scope.variables.get(&variable.code) else {
        found.faults.push(Fault::UnknownVariable {
            code: variable.code.clone(),
        });
        return None;
    };
    if !matches!(info.origin, Origin::Input { .. }) {
        refuse(found);
        return None;
    }
    let (expr, ty) = read(variable, place, scope, found)?;
    let Expr::Variable { code, attribute } = expr else {
        refuse(found);
        return None;
    };
    let result = match aggregate {
        Aggregate::Count => Ty::Integer,
        Aggregate::Sum => match &ty {
            Ty::Integer | Ty::Real => ty.clone(),
            Ty::Rm(types) if types == &[RmType::DvCount] => Ty::Integer,
            Ty::Rm(types) if types == &[RmType::DvQuantity] => ty.clone(),
            _ => {
                refuse(found);
                return None;
            }
        },
        Aggregate::Max | Aggregate::Min => {
            if !comparable(Relation::Less, &ty, &ty) {
                refuse(found);
                return None;
            }
            ty.clone()
        }
    };
    Some((
        Expr::Aggregate {
            aggregate,
            variable: code,
            attribute,
        },
        result,
    ))
}

/// Returns the constant `item` writes, or `None` when it is no constant.
pub(crate) fn constant_of(item: &ExpressionItem) -> Option<Constant> {
    let scope = Scope {
        variables: &BTreeMap::new(),
        locals: &BTreeMap::new(),
        assigned: &BTreeSet::new(),
        rules: &BTreeSet::new(),
        defined: &BTreeSet::new(),
    };
    match lower(item, Place::Value, &scope, &mut Found::default()) {
        Some((Expr::Constant { value }, _)) => Some(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Found, resolve_attribute};
    use crate::gdl2::compile::fault::Fault;
    use crate::gdl2::types::{Attribute, RmType, Ty};

    #[test]
    fn an_attribute_resolves_against_the_bound_type() {
        let mut found = Found::default();
        assert_eq!(
            Some((Attribute::Magnitude, Ty::Real)),
            resolve_attribute("gt0010", "magnitude", &[RmType::DvQuantity], &mut found)
        );
        assert_eq!(Vec::<Fault>::new(), found.faults);
    }

    #[test]
    fn an_attribute_one_alternative_lacks_is_refused() {
        let mut found = Found::default();
        let alternatives = [RmType::DvText, RmType::DvCodedText];
        assert_eq!(
            None,
            resolve_attribute("gt0011", "code", &alternatives, &mut found)
        );
        assert_eq!(
            vec![Fault::Attribute {
                code: "gt0011".to_owned(),
                attribute: "code".to_owned(),
                types: "DV_TEXT|DV_CODED_TEXT".to_owned(),
            }],
            found.faults
        );
    }

    #[test]
    fn a_name_outside_the_vocabulary_is_refused() {
        let mut found = Found::default();
        assert_eq!(
            None,
            resolve_attribute("gt0010", "units", &[RmType::DvQuantity], &mut found)
        );
        assert_eq!(1, found.faults.len());
    }
}
