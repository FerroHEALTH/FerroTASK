// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The operator rules and conversions of CDS master04 ("The type
//! environment", "Quantities", "Text") that EL's own operator table does
//! not give, answered through `openehr-lang`'s `TypeEnv` hooks.

use openehr_lang::v1_1::el::ElOperator;
use openehr_lang::v1_1::el::types::{ElType, Operands};
use openehr_rm::v1_2::model;

fn is_model(ty: &ElType, name: &str) -> bool {
    matches!(ty, ElType::Model(m) if m == name)
}

/// The foundation type an RM temporal value compares as.
fn temporal(ty: &ElType) -> Option<ElType> {
    match ty {
        ElType::Date | ElType::DateTime | ElType::Time | ElType::Duration => Some(ty.clone()),
        ElType::Model(m) => match m.as_str() {
            "DV_DATE" => Some(ElType::Date),
            "DV_DATE_TIME" => Some(ElType::DateTime),
            "DV_TIME" => Some(ElType::Time),
            "DV_DURATION" => Some(ElType::Duration),
            _ => None,
        },
        _ => None,
    }
}

/// Whether two RM values of `left` and `right` are ordered against each
/// other: both `DV_ORDERED`, one conforming to the other.
fn ordered_models(left: &ElType, right: &ElType) -> bool {
    match (left, right) {
        (ElType::Model(l), ElType::Model(r)) => {
            model::is_a(l, "DV_ORDERED")
                && model::is_a(r, "DV_ORDERED")
                && (model::is_a(l, r) || model::is_a(r, l))
        }
        _ => false,
    }
}

/// The result of `operator` over `operands` where master04 types it and
/// EL's table does not, or replaces EL's result.
pub(super) fn operator(operator: ElOperator, operands: Operands<'_>) -> Option<ElType> {
    let Operands::Binary(left, right) = operands else {
        return None;
    };
    let quantity = (
        is_model(left, "DV_QUANTITY"),
        is_model(right, "DV_QUANTITY"),
    );
    match operator.function {
        // NOTE: CDS master04, "Quantities" and the type rules: quantities
        // compare after UCUM conversion, and RM ordered values and RM
        // temporal values compare with their own kind.
        "less_than" | "less_than_or_equal" | "greater_than" | "greater_than_or_equal" => {
            let temporal_pair = temporal(left)
                .zip(temporal(right))
                .is_some_and(|(l, r)| l == r);
            (quantity == (true, true) || temporal_pair || ordered_models(left, right))
                .then_some(ElType::Boolean)
        }
        // NOTE: CDS master04, "Quantities": addition and subtraction of
        // quantities give the first operand's unit.
        "add" | "subtract" => (quantity == (true, true)).then(|| left.clone()),
        // NOTE: CDS master04, "Quantities": a quantity scaled by a number
        // keeps its unit; a product of two quantities is refused at load.
        "multiply" => match quantity {
            (true, false) if right.numeric_rank().is_some() => Some(left.clone()),
            (false, true) if left.numeric_rank().is_some() => Some(right.clone()),
            _ => None,
        },
        "divide" => match quantity {
            (true, false) if right.numeric_rank().is_some() => Some(left.clone()),
            // NOTE: CDS master04, "The type environment": `/` on two
            // integers gives a `Real`.
            (false, false) if left.is_integral() && right.is_integral() => Some(ElType::Real),
            _ => None,
        },
        _ => None,
    }
}

/// The foundation type a value of `from` converts to where another type is
/// expected (CDS master04, "The type environment"): `DV_COUNT` to
/// `Integer64`, `DV_CODED_TEXT` and `CODE_PHRASE` to `Terminology_code`.
pub(super) fn conversion(from: &ElType) -> Option<ElType> {
    match from {
        ElType::Model(m) if m == "DV_COUNT" => Some(ElType::Integer64),
        ElType::Model(m) if m == "DV_CODED_TEXT" || m == "CODE_PHRASE" => {
            Some(ElType::TerminologyCode)
        }
        _ => None,
    }
}
