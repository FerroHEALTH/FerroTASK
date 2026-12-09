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
use crate::gdl2::evaluate::{
    DataPort, ElementValue, Entry, EvalError, Evaluated, Evaluation, OutputData, Read,
    canonical_json, evaluate,
};
use crate::gdl2::program::{Program, ReadPlan};
use crate::terminology::TerminologyPort;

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
                let members = incoming
                    .keys()
                    .filter(|id| !done.contains(*id))
                    .map(|id| (*id).to_owned())
                    .collect();
                return Err(SetError::Cycle { members });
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
        let mut produced: BTreeMap<String, BTreeMap<String, Produced>> = BTreeMap::new();
        let mut results = Vec::new();
        for member in &self.members {
            let overlay = Overlay {
                data,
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
                        OutputData::Known(value) => Produced::Known(Box::new(ElementValue {
                            canonical: canonical_json(value),
                            value: Some((**value).clone()),
                            null_flavor: None,
                        })),
                        OutputData::Unknown { .. } => Produced::Unknown,
                    };
                    produced
                        .entry(binding.archetype_id.clone())
                        .or_default()
                        .insert(collected.path.clone(), value);
                }
            }
            results.push(evaluated);
        }
        Ok(results)
    }
}

/// An output an earlier member produced, by archetype and path.
#[derive(Debug, Clone)]
enum Produced {
    Known(Box<ElementValue>),
    Unknown,
}

/// The data port a member reads through: a binding whose archetype and
/// paths an earlier member produced reads those outputs in memory, and any
/// other binding reads the CDR.
struct Overlay<'a, D> {
    data: &'a D,
    produced: &'a BTreeMap<String, BTreeMap<String, Produced>>,
}

impl<D: DataPort + Sync> DataPort for Overlay<'_, D> {
    type Error = D::Error;

    fn read(
        &self,
        ehr_id: &str,
        plan: &ReadPlan,
    ) -> impl Future<Output = Result<Read, Self::Error>> + Send {
        let fed = self
            .produced
            .get(&plan.archetype_id)
            .filter(|paths| plan.select.iter().any(|path| paths.contains_key(path)));
        let in_memory = fed.map(|paths| {
            if plan
                .select
                .iter()
                .any(|path| matches!(paths.get(path), Some(Produced::Unknown)))
            {
                return Read::Unknown;
            }
            let elements = plan
                .select
                .iter()
                .filter_map(|path| match paths.get(path) {
                    Some(Produced::Known(value)) => Some((path.clone(), (**value).clone())),
                    _ => None,
                })
                .collect();
            Read::Entries(vec![Entry {
                composition_version_uid: String::new(),
                elements,
            }])
        });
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
