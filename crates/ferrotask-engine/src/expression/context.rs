// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The functions of `DECISION_CONTEXT` (CDS master04, "The type
//! environment"), typed from `openehr-cds`'s generated class table.
//!
//! The schema writes the temporal functions with BASE `Temporal` and the
//! container and interval functions with `Any` and `Ordered`, since `P_BMM`
//! has no overloading. master04 gives the rules the checker applies: a
//! `Temporal` parameter admits `Iso8601_date`, `Iso8601_date_time`,
//! `DV_DATE` and `DV_DATE_TIME`, a `Temporal` result has the type of the
//! first temporal argument, and `List<T>`, `Interval<T>` and a result `T`
//! are generic over the argument's item type.

use openehr_cds::draft::cds_3_0::model::TABLE as CDS_TABLE;
use openehr_lang::v1_1::el::check::conforms;
use openehr_lang::v1_1::el::types::{ElType, TypeEnv};
use openehr_rm::v1_2::model::{RmFunction, RmTypeRef};

use crate::expression::types::parse_type;

/// The function `name` of `DECISION_CONTEXT`, if it has one.
pub(super) fn function(name: &str) -> Option<&'static RmFunction> {
    CDS_TABLE
        .classes
        .iter()
        .find(|class| class.name == "DECISION_CONTEXT")?
        .function(name)
}

/// Whether `ty` is one of the types a `Temporal` parameter admits.
fn is_temporal(ty: &ElType) -> bool {
    matches!(ty, ElType::Date | ElType::DateTime)
        || matches!(ty, ElType::Model(m) if m == "DV_DATE" || m == "DV_DATE_TIME")
}

/// The written form of a schema type reference, such as `Interval<Ordered>`.
fn written(reference: &RmTypeRef) -> String {
    if reference.params.is_empty() {
        return reference.name.to_owned();
    }
    let params: Vec<String> = reference.params.iter().map(written).collect();
    format!("{}<{}>", reference.name, params.join(", "))
}

/// Whether an argument of type `arg` is admitted by the parameter type
/// `parameter`.
fn admits(parameter: &RmTypeRef, arg: &ElType, env: &impl TypeEnv) -> bool {
    match (parameter.name, parameter.params) {
        ("Temporal", []) => is_temporal(arg),
        ("Any", []) => true,
        ("Ordered", []) => arg.is_ordered() || is_temporal(arg),
        ("Interval", [_]) => matches!(arg, ElType::Interval(_)),
        _ => parse_type(&written(parameter)).is_ok_and(|ty| conforms(arg, &ty, env)),
    }
}

/// The result type of the call `name(args)`, or `None` when `name` is no
/// function of `DECISION_CONTEXT` or the arguments do not fit it.
pub(super) fn call(name: &str, args: &[ElType], env: &impl TypeEnv) -> Option<ElType> {
    let found = function(name)?;
    let fits = found.parameters.len() == args.len()
        && found
            .parameters
            .iter()
            .zip(args)
            .all(|(parameter, arg)| admits(&parameter.param_type, arg, env));
    if !fits {
        return None;
    }
    match (found.result.name, found.result.params) {
        ("Temporal", []) => args.iter().find(|arg| is_temporal(arg)).cloned(),
        // NOTE: CDS master04, "The type environment": a result `T` widened
        // to `Any` is the item type of the container argument.
        ("Any", []) => args.first()?.item_type().cloned(),
        _ => parse_type(&written(&found.result)).ok(),
    }
}
