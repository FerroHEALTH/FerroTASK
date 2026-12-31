// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The query master06 "The compiled query" fixes, as an `openehr-query`
//! tree.

use openehr_query::ast::{
    ArchetypePredicate, ClassExprOperand, ColumnExpr, CompareOperand, ContainsConstraint,
    ContainsExpr, IdentifiedExpr, IdentifiedPath, NodePredicate, ObjectPath, OrderByExpr, PathPart,
    PathPredicate, PathPredicateOperand, Primitive, SelectClause, SelectExpr, SelectQuery,
    StandardPredicate, Terminal, VersionPredicate, WhereExpr,
};
use openehr_query::lexer::CompOp;

use super::{BEFORE_PARAMETER, EHR_PARAMETER, FROM_PARAMETER, TimePredicate};

/// Builds the query master06 "The compiled query" fixes, with the time
/// predicate when the requirement has one, below the entry's events node
/// `events` for rows per event.
pub(super) fn build(
    rm_class: &str,
    archetype_id: &str,
    template_id: Option<&str>,
    (time, events): (Option<&TimePredicate>, Option<&str>),
) -> SelectQuery {
    let parts = |names: &[&str]| ObjectPath {
        parts: names
            .iter()
            .map(|name| PathPart {
                name: (*name).to_owned(),
                predicate: None,
            })
            .collect(),
    };
    let path =
        |root: &str, names: &[&str]| IdentifiedPath::new(root.to_owned(), None, Some(parts(names)));
    // NOTE: CDS 3.0.0 draft master06, The time predicate: rows per event compare `v/time/value` below `CONTAINS EVENT v`.
    let event = time
        .filter(|time| time.root() == "v")
        .and(events)
        .map(|events| ContainsConstraint {
            negated: false,
            expr: ContainsExpr::Contained {
                operand: ClassExprOperand::Class {
                    rm_type: "EVENT".to_owned(),
                    variable: Some("v".to_owned()),
                    predicate: node_id(events).map(code),
                },
                contains: None,
            },
        });
    let entry = ContainsExpr::Contained {
        operand: ClassExprOperand::Class {
            rm_type: rm_class.to_owned(),
            variable: Some("e".to_owned()),
            predicate: Some(PathPredicate::Archetype(ArchetypePredicate::Hrid(
                archetype_id.to_owned(),
            ))),
        },
        contains: event.map(Box::new),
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
    // NOTE: CDS 3.0.0 draft master06, The compiled query: every version is asked, so a finished one is found below a draft without the entry.
    let version = ContainsExpr::Contained {
        operand: ClassExprOperand::Version {
            variable: Some("o".to_owned()),
            predicate: Some(VersionPredicate::All),
        },
        contains: Some(Box::new(ContainsConstraint {
            negated: false,
            expr: composition,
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
            expr: version,
        })),
    };
    let where_ = where_clause(template_id, time);
    SelectQuery {
        select: SelectClause {
            distinct: true,
            top: None,
            columns: vec![SelectExpr {
                column: ColumnExpr::Path(path("c", &["uid", "value"])),
                alias: None,
            }],
        },
        from: ehr,
        where_,
        // NOTE: CDS 3.0.0 draft master06, Paging: the engine's one order, by the composition's version identifier.
        order_by: vec![OrderByExpr {
            path: path("c", &["uid", "value"]),
            order: None,
        }],
        limit: None,
    }
}

/// The archetype node id the last segment of `events` names, such as
/// `at0002` of `/data[at0001]/events[at0002]`.
fn node_id(events: &str) -> Option<&str> {
    let last = events.rsplit('/').next()?;
    last.split_once('[')?.1.strip_suffix(']')
}

/// The node predicate naming the archetype node `id`.
fn code(id: &str) -> PathPredicate {
    PathPredicate::Node(Box::new(NodePredicate::Code {
        code: id.to_owned(),
        name: None,
    }))
}

/// One path segment, `name` or `name[code]`.
fn part(segment: &str) -> PathPart {
    match segment.split_once('[') {
        Some((name, rest)) => PathPart {
            name: name.to_owned(),
            predicate: rest.strip_suffix(']').map(code),
        },
        None => PathPart {
            name: segment.to_owned(),
            predicate: None,
        },
    }
}

/// The `WHERE` clause: the template's identifier and the time predicate's
/// comparisons, `None` when there is neither.
fn where_clause(template_id: Option<&str>, time: Option<&TimePredicate>) -> Option<WhereExpr> {
    let compare = |root: &str, parts: Vec<PathPart>, op: CompOp, rhs: Terminal| {
        WhereExpr::identified(IdentifiedExpr::Compare {
            lhs: CompareOperand::Path(IdentifiedPath::new(
                root.to_owned(),
                None,
                Some(ObjectPath { parts }),
            )),
            op,
            rhs,
        })
    };
    let mut conditions: Vec<WhereExpr> = template_id
        .map(|template| {
            compare(
                "c",
                ["archetype_details", "template_id", "value"]
                    .iter()
                    .map(|segment| part(segment))
                    .collect(),
                CompOp::Eq,
                Terminal::Primitive(Primitive::String(template.to_owned())),
            )
        })
        .into_iter()
        .collect();
    if let Some(time) = time {
        let bounds = [
            (time.lower(), CompOp::Ge, FROM_PARAMETER),
            (time.upper(), CompOp::Lt, BEFORE_PARAMETER),
        ];
        for (_, op, parameter) in bounds.into_iter().filter(|(compared, ..)| *compared) {
            conditions.push(compare(
                time.root(),
                time.path().split('/').map(part).collect(),
                op,
                Terminal::Parameter(format!("${parameter}")),
            ));
        }
    }
    conditions
        .into_iter()
        .reduce(|all, next| WhereExpr::And(Box::new(all), Box::new(next)))
}
