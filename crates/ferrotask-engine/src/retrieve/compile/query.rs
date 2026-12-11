// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The query master06 "The compiled query" fixes, as an `openehr-query`
//! tree.

use openehr_query::ast::{
    ArchetypePredicate, ClassExprOperand, ColumnExpr, CompareOperand, ContainsConstraint,
    ContainsExpr, IdentifiedExpr, IdentifiedPath, ObjectPath, PathPart, PathPredicate,
    PathPredicateOperand, Primitive, SelectClause, SelectExpr, SelectQuery, StandardPredicate,
    Terminal, WhereExpr,
};
use openehr_query::lexer::CompOp;

use super::EHR_PARAMETER;

/// Builds the query master06 "The compiled query" fixes.
pub(super) fn build(rm_class: &str, archetype_id: &str, template_id: Option<&str>) -> SelectQuery {
    let parts = |names: &[&str]| ObjectPath {
        parts: names
            .iter()
            .map(|name| PathPart {
                name: (*name).to_owned(),
                predicate: None,
            })
            .collect(),
    };
    let path = |root: &str, names: &[&str]| {
        IdentifiedPath::new(
            root.to_owned(),
            None,
            (!names.is_empty()).then(|| parts(names)),
        )
    };
    let column = |root: &str, names: &[&str]| SelectExpr {
        column: ColumnExpr::Path(path(root, names)),
        alias: None,
    };
    let entry = ContainsExpr::Contained {
        operand: ClassExprOperand::Class {
            rm_type: rm_class.to_owned(),
            variable: Some("e".to_owned()),
            predicate: Some(PathPredicate::Archetype(ArchetypePredicate::Hrid(
                archetype_id.to_owned(),
            ))),
        },
        contains: None,
    };
    let composition = ContainsExpr::Contained {
        operand: ClassExprOperand::Class {
            rm_type: "COMPOSITION".to_owned(),
            variable: Some("c".to_owned()),
            predicate: None,
        },
        contains: Some(Box::new(ContainsConstraint {
            negated: false,
            expr: entry,
        })),
    };
    let ehr = ContainsExpr::Contained {
        operand: ClassExprOperand::Class {
            rm_type: "EHR".to_owned(),
            variable: Some("h".to_owned()),
            predicate: Some(PathPredicate::Standard(Box::new(StandardPredicate {
                path: parts(&["ehr_id", "value"]),
                op: CompOp::Eq,
                operand: PathPredicateOperand::Parameter(format!("${EHR_PARAMETER}")),
            }))),
        },
        contains: Some(Box::new(ContainsConstraint {
            negated: false,
            expr: composition,
        })),
    };
    let where_ = template_id.map(|template| {
        WhereExpr::identified(IdentifiedExpr::Compare {
            lhs: CompareOperand::Path(path("c", &["archetype_details", "template_id", "value"])),
            op: CompOp::Eq,
            rhs: Terminal::Primitive(Primitive::String(template.to_owned())),
        })
    });
    SelectQuery {
        select: SelectClause {
            distinct: false,
            top: None,
            columns: vec![
                column("c", &["uid", "value"]),
                column("c", &["context", "start_time"]),
                column("e", &[]),
            ],
        },
        from: ehr,
        where_,
        order_by: Vec::new(),
        limit: None,
    }
}
