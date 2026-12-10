// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Guideline sets: chaining as GDL2 §3.5 requires, with the mechanism of
//! `docs/architecture.md` section 6.5 (our own design, FerroTASK #49).
//!
//! A member's `OUTPUT` element feeds another member's `INPUT` element of the
//! same archetype and path. The members run in the topological order of
//! those edges, ties broken by guideline id, and a cycle refuses the set.
//! A member whose pre-conditions fail produces no output and the set moves
//! on (GDL2 §4.3.2). Outputs pass in memory and are never committed to be
//! read back: an `INPUT` binding fed by an earlier member reads that
//! member's outputs in place of the CDR.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;

use crate::decision::ArtefactRef;
use crate::gdl2::evaluate::value::{self, Value};
use crate::gdl2::evaluate::{
    DataPort, ElementValue, Entry, EvalError, Evaluated, Evaluation, OutputData, Read,
    canonical_json, evaluate,
};
use crate::gdl2::program::{Predicate, Program, ReadPlan};
use crate::terminology::TerminologyPort;
use crate::terminology::evaluate::Truth;

/// One member of a set: its program and the artefact the record names.
#[derive(Debug, Clone)]
pub struct Member<'a> {
    /// The compiled program.
    pub program: &'a Program,
    /// The artefact.
    pub artefact: ArtefactRef,
}

/// A set refused at deployment.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SetError {
    /// The members' output-to-input edges form a cycle.
    #[error("the guideline set has a cycle through {}", members.join(", "))]
    Cycle {
        /// The guideline ids on the cycle, in id order.
        members: Vec<String>,
    },
    /// Two members carry the same guideline id.
    #[error("the guideline set names {id} twice")]
    Duplicate {
        /// The guideline id.
        id: String,
    },
}

/// A guideline set in its evaluation order.
#[derive(Debug, Clone)]
pub struct GuidelineSet<'a> {
    members: Vec<Member<'a>>,
}

/// The (archetype id, path) pairs a program's `OUTPUT` elements write.
fn writes(program: &Program) -> BTreeSet<(String, String)> {
    program
        .bindings
        .values()
        .filter(|b| !b.input)
        .flat_map(|b| {
            b.elements
                .values()
                .map(|p| (b.archetype_id.clone(), p.clone()))
        })
        .collect()
}

/// The (archetype id, path) pairs a program's `INPUT` elements read.
fn reads(program: &Program) -> BTreeSet<(String, String)> {
    program
        .bindings
        .values()
        .filter(|b| b.input)
        .flat_map(|b| {
            b.elements
                .values()
                .map(|p| (b.archetype_id.clone(), p.clone()))
        })
        .collect()
}

impl<'a> GuidelineSet<'a> {
    /// Orders `members` by their output-to-input edges, ties by guideline
    /// id. A member's outputs feeding its own inputs make no edge: inside one
    /// guideline section 6.2.1 governs.
    ///
    /// # Errors
    ///
    /// Returns [`SetError::Cycle`] naming the members on a cycle, and
    /// [`SetError::Duplicate`] for a guideline id named twice.
    pub fn new(members: Vec<Member<'a>>) -> Result<Self, SetError> {
        let mut by_id: BTreeMap<String, Member<'a>> = BTreeMap::new();
        for member in members {
            let id = member.program.id.clone();
            if by_id.insert(id.clone(), member).is_some() {
                return Err(SetError::Duplicate { id });
            }
        }
        let mut incoming: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (to, member) in &by_id {
            let needed = reads(member.program);
            let from: BTreeSet<&str> = by_id
                .iter()
                .filter(|(id, _)| *id != to)
                .filter(|(_, other)| !writes(other.program).is_disjoint(&needed))
                .map(|(id, _)| id.as_str())
                .collect();
            incoming.insert(to.as_str(), from);
        }
        let mut order = Vec::new();
        let mut done: BTreeSet<&str> = BTreeSet::new();
        while done.len() < incoming.len() {
            let next = incoming
                .iter()
                .find(|(id, from)| !done.contains(*id) && from.iter().all(|f| done.contains(f)))
                .map(|(id, _)| *id);
            let Some(next) = next else {
                return Err(SetError::Cycle {
                    members: on_cycle(&incoming, &done),
                });
            };
            done.insert(next);
            order.push(next.to_owned());
        }
        let members = order
            .into_iter()
            .filter_map(|id| by_id.remove(&id))
            .collect();
        Ok(Self { members })
    }

    /// Returns the guideline ids in evaluation order.
    #[must_use]
    pub fn order(&self) -> Vec<&str> {
        self.members.iter().map(|m| m.program.id.as_str()).collect()
    }

    /// Evaluates every member in order for one subject, each from the
    /// evaluation `template` with its own program and artefact.
    ///
    /// # Errors
    ///
    /// Returns the first member's [`EvalError`].
    pub async fn evaluate<D, T>(
        &self,
        template: &Evaluation<'_>,
        data: &D,
        terminology: &T,
    ) -> Result<Vec<Evaluated>, EvalError<D::Error, T::Error>>
    where
        D: DataPort + Sync,
        T: TerminologyPort + Sync,
    {
        let mut produced: BTreeMap<(String, String), Produced> = BTreeMap::new();
        let mut fed: BTreeSet<(String, String)> = BTreeSet::new();
        let mut results = Vec::new();
        for member in &self.members {
            let overlay = Overlay {
                data,
                fed: &fed,
                produced: &produced,
            };
            let evaluation = Evaluation {
                program: member.program,
                artefact: member.artefact.clone(),
                ..template.clone()
            };
            let evaluated = evaluate(evaluation, &overlay, terminology).await?;
            if evaluated.applies {
                for collected in &evaluated.outputs {
                    let Some(binding) = member
                        .program
                        .bindings
                        .values()
                        .find(|b| !b.input && b.elements.contains_key(&collected.element))
                    else {
                        continue;
                    };
                    let value = match &collected.data {
                        OutputData::Known(value) => Produced::Known {
                            producer: member.program.id.clone(),
                            element: Box::new(ElementValue {
                                canonical: canonical_json(value),
                                value: Some((**value).clone()),
                                null_flavor: None,
                            }),
                        },
                        OutputData::Unknown { .. } => Produced::Unknown,
                    };
                    produced.insert(
                        (binding.archetype_id.clone(), collected.path.clone()),
                        value,
                    );
                }
            }
            fed.extend(writes(member.program));
            results.push(evaluated);
        }
        Ok(results)
    }
}

/// An output an earlier member produced.
#[derive(Debug, Clone)]
enum Produced {
    /// A value, with the guideline that produced it.
    Known {
        producer: String,
        element: Box<ElementValue>,
    },
    /// An unknown output, passed on as unknown.
    Unknown,
}

/// The data port a member reads through. A binding whose archetype and
/// paths an earlier member writes reads memory only, never the CDR, applying
/// its read filter; any other binding reads the CDR (section 6.5).
struct Overlay<'a, D> {
    data: &'a D,
    fed: &'a BTreeSet<(String, String)>,
    produced: &'a BTreeMap<(String, String), Produced>,
}

impl<D> Overlay<'_, D> {
    /// Reads a fed binding from memory.
    fn in_memory(&self, plan: &ReadPlan) -> Read {
        let mut elements = BTreeMap::new();
        let mut producer = None;
        for path in &plan.select {
            match self
                .produced
                .get(&(plan.archetype_id.clone(), path.clone()))
            {
                Some(Produced::Unknown) => return Read::Unknown,
                Some(Produced::Known {
                    producer: by,
                    element,
                }) => {
                    producer.get_or_insert_with(|| by.clone());
                    elements.insert(path.clone(), (**element).clone());
                }
                None => {}
            }
        }
        let Some(producer) = producer else {
            return Read::Entries(Vec::new());
        };
        for predicate in &plan.filter {
            let Predicate::Compare {
                path,
                operator,
                constant,
            } = predicate
            else {
                continue;
            };
            let read = elements
                .get(path)
                .and_then(|e| e.value.clone())
                .map_or_else(
                    || Value::Absent(String::new()),
                    |v| Value::Data(Box::new(v)),
                );
            match value::relate(*operator, &read, &Value::of(constant)) {
                Truth::True => {}
                Truth::False => return Read::Entries(Vec::new()),
                Truth::Unknown => return Read::Unknown,
            }
        }
        Read::Entries(vec![Entry {
            composition_version_uid: format!("guideline-set:{producer}"),
            elements,
        }])
    }
}

impl<D: DataPort + Sync> DataPort for Overlay<'_, D> {
    type Error = D::Error;

    fn read(
        &self,
        ehr_id: &str,
        plan: &ReadPlan,
    ) -> impl Future<Output = Result<Read, Self::Error>> + Send {
        let fed = plan.select.iter().any(|path| {
            self.fed
                .contains(&(plan.archetype_id.clone(), path.clone()))
        });
        let in_memory = fed.then(|| self.in_memory(plan));
        let data = self.data;
        let ehr_id = ehr_id.to_owned();
        let plan = plan.clone();
        async move {
            match in_memory {
                Some(read) => Ok(read),
                None => data.read(&ehr_id, &plan).await,
            }
        }
    }
}

/// Returns the members not yet ordered that lie on a cycle: those that reach
/// themselves through the edges among the members not yet ordered.
fn on_cycle(incoming: &BTreeMap<&str, BTreeSet<&str>>, done: &BTreeSet<&str>) -> Vec<String> {
    let remaining: BTreeSet<&str> = incoming
        .keys()
        .copied()
        .filter(|id| !done.contains(id))
        .collect();
    let reaches_itself = |start: &str| {
        let mut seen = BTreeSet::new();
        let mut stack: Vec<&str> = incoming
            .get(start)
            .into_iter()
            .flatten()
            .copied()
            .filter(|id| remaining.contains(id))
            .collect();
        while let Some(id) = stack.pop() {
            if id == start {
                return true;
            }
            if seen.insert(id) {
                stack.extend(
                    incoming
                        .get(id)
                        .into_iter()
                        .flatten()
                        .copied()
                        .filter(|from| remaining.contains(from)),
                );
            }
        }
        false
    };
    remaining
        .iter()
        .filter(|id| reaches_itself(id))
        .map(|id| (*id).to_owned())
        .collect()
}
