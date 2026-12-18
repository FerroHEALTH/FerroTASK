// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The load refusals of the CDS 3.0.0 draft (master13, Load refusals): one
//! code per check, each reported with the JSON pointer (RFC 6901) of the
//! member it concerns.

use std::fmt;

/// A load refusal code of master13, Load refusals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LoadCode {
    /// `L-JSON-MEMBER`: an unknown, `null` or empty member, or a missing or wrong `_type`.
    JsonMember,
    /// `L-JSON-SHAPE`: a member of the wrong shape, or a mandatory member missing.
    JsonShape,
    /// `L-LANG-VERSION`: a `language_version` the engine does not implement.
    LangVersion,
    /// `L-ID-GRAMMAR`: a `MODULE_ID` that does not match the `module-id` rule.
    IdGrammar,
    /// `L-ID-STATE`: a version modifier that does not fit the lifecycle state.
    IdState,
    /// `L-LIFECYCLE-REJECTED`: a `rejected` module.
    LifecycleRejected,
    /// `L-LIFECYCLE-TEXT`: `description.lifecycle_state` is not one of the five states.
    LifecycleText,
    /// `L-PUBLISHED`: a `published` module missing what publication requires.
    Published,
    /// `L-DIGEST`: `authentication.digest` does not match the canonical form.
    Digest,
    /// `L-SIGNATURE-SIGNER`: no signature verifies, and one names a signer
    /// and key the deployment does not trust.
    SignatureSigner,
    /// `L-SIGNATURE-FORM`: no signature verifies, and one by a trusted key is
    /// no signature of its format.
    SignatureForm,
    /// `L-SIGNATURE`: no signature verifies, and one well-formed signature by
    /// a trusted key was made over another digest.
    Signature,
    /// `L-NAME-GRAMMAR`: a name, alias or term code off the `name` rule.
    NameGrammar,
    /// `L-NAME-DUPLICATE`: a name that is not unique where it must be.
    NameDuplicate,
    /// `L-KIND`: the module breaks the invariant of its kind.
    Kind,
    /// `L-IMPORT-UNRESOLVED`: an import not loaded, or not at its manifest digest.
    ImportUnresolved,
    /// `L-IMPORT-CYCLE`: a cycle in the import graph.
    ImportCycle,
    /// `L-IMPORT-MODIFIER`: a released module importing a modified version.
    ImportModifier,
    /// `L-IMPORT-VISIBILITY`: an expression reading a private imported feature.
    ImportVisibility,
    /// `L-IMPORT-BINDING`: an input binding missing, unknown or ill-typed.
    ImportBinding,
    /// `L-MANIFEST`: an incomplete or disagreeing dependency manifest.
    Manifest,
    /// `L-EXPR-PARSE`: an expression that does not parse.
    ExprParse,
    /// `L-EXPR-PROFILE`: an expression using a construct the profile refuses.
    ExprProfile,
    /// `L-EXPR-NAME`: a name in an expression that resolves to nothing.
    ExprName,
    /// `L-EXPR-TYPE`: an expression that does not type-check.
    ExprType,
    /// `L-EXPR-CYCLE`: a definition or function that reaches itself.
    ExprCycle,
    /// `L-EXPR-TEMPORAL`: temporal arithmetic outside the profile.
    ExprTemporal,
    /// `L-EXPR-QUANTITY`: two quantities multiplied or divided.
    ExprQuantity,
    /// `L-EXPR-INTERVAL`: an excluded continuous bound given to a relation.
    ExprInterval,
    /// `L-DATA-ARCHETYPE`: an `archetype_id` of no RM entry class.
    DataArchetype,
    /// `L-DATA-PATH`: a path that does not resolve once to a data value.
    DataPath,
    /// `L-DATA-RMTYPE`: an `rm_type` that is not the constrained type or an ancestor.
    DataRmType,
    /// `L-DATA-EVENTS`: paths of one requirement naming different events nodes.
    DataEvents,
    /// `L-DATA-SHAPE`: a requirement breaking a data class invariant.
    DataShape,
    /// `L-INPUT`: an input whose requirement or type does not fit.
    Input,
    /// `L-PARAM`: a parameter default or deployed value off its type or constraint.
    Param,
    /// `L-TERM-TEXT`: a term code with no text in a language the module claims.
    TermText,
    /// `L-TERM-REF`: a code, value set or code system reference that names nothing.
    TermRef,
    /// `L-TERM-VERSION`: an unversioned reference in a `published` module.
    TermVersion,
    /// `L-TERM-IDS`: an `openehr_ids` value in two code system references.
    TermIds,
    /// `L-CARD-TEXT`: a card text off the placeholder rules.
    CardText,
    /// `L-TABLE-CELL`: an input entry off the `cell` rule or the input's type.
    TableCell,
    /// `L-TABLE-SHAPE`: a table breaking a `DECISION_TABLE` invariant.
    TableShape,
    /// `L-TABLE-OVERLAP`: overlapping rows a hit policy forbids.
    TableOverlap,
    /// `L-TABLE-INCOMPLETE`: a `complete` table with an unmatched combination.
    TableIncomplete,
    /// `L-TABLE-PRIORITY`: a `priority` table without full `priority_values`.
    TablePriority,
    /// `L-RULE`: shared priorities or names, or an emit naming nothing.
    Rule,
    /// `L-OUTPUT`: an output breaking an `OUTPUT_DEFINITION` invariant.
    Output,
    /// `L-ACTION`: an action breaking an `ACTION_DEFINITION` rule.
    Action,
    /// `L-CARD`: a card's suggestions or override reasons that do not resolve.
    Card,
    /// `L-EVIDENCE`: a citation naming no evidence reference.
    Evidence,
    /// `L-AUTOMATION`: a module breaking a load-time automation rule.
    Automation,
    /// `L-CEILING`: a deployment ceiling above the module's.
    Ceiling,
    /// `L-DEPRECATED`: a new deployment of a `deprecated` module.
    Deprecated,
    /// `L-DEPLOYMENT-MEMBER`: a deployment member that does not apply to
    /// the kind of definition deployed (FerroHEALTH governance profile).
    DeploymentMember,
}

impl LoadCode {
    /// Every code, in the order of master13's table.
    pub const ALL: [Self; 55] = [
        Self::JsonMember,
        Self::JsonShape,
        Self::LangVersion,
        Self::IdGrammar,
        Self::IdState,
        Self::LifecycleRejected,
        Self::LifecycleText,
        Self::Published,
        Self::Digest,
        Self::SignatureSigner,
        Self::SignatureForm,
        Self::Signature,
        Self::NameGrammar,
        Self::NameDuplicate,
        Self::Kind,
        Self::ImportUnresolved,
        Self::ImportCycle,
        Self::ImportModifier,
        Self::ImportVisibility,
        Self::ImportBinding,
        Self::Manifest,
        Self::ExprParse,
        Self::ExprProfile,
        Self::ExprName,
        Self::ExprType,
        Self::ExprCycle,
        Self::ExprTemporal,
        Self::ExprQuantity,
        Self::ExprInterval,
        Self::DataArchetype,
        Self::DataPath,
        Self::DataRmType,
        Self::DataEvents,
        Self::DataShape,
        Self::Input,
        Self::Param,
        Self::TermText,
        Self::TermRef,
        Self::TermVersion,
        Self::TermIds,
        Self::CardText,
        Self::TableCell,
        Self::TableShape,
        Self::TableOverlap,
        Self::TableIncomplete,
        Self::TablePriority,
        Self::Rule,
        Self::Output,
        Self::Action,
        Self::Card,
        Self::Evidence,
        Self::Automation,
        Self::Ceiling,
        Self::Deprecated,
        Self::DeploymentMember,
    ];

    /// Returns the code as master13 writes it, such as `L-JSON-MEMBER`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::JsonMember => "L-JSON-MEMBER",
            Self::JsonShape => "L-JSON-SHAPE",
            Self::LangVersion => "L-LANG-VERSION",
            Self::IdGrammar => "L-ID-GRAMMAR",
            Self::IdState => "L-ID-STATE",
            Self::LifecycleRejected => "L-LIFECYCLE-REJECTED",
            Self::LifecycleText => "L-LIFECYCLE-TEXT",
            Self::Published => "L-PUBLISHED",
            Self::Digest => "L-DIGEST",
            Self::SignatureSigner => "L-SIGNATURE-SIGNER",
            Self::SignatureForm => "L-SIGNATURE-FORM",
            Self::Signature => "L-SIGNATURE",
            Self::NameGrammar => "L-NAME-GRAMMAR",
            Self::NameDuplicate => "L-NAME-DUPLICATE",
            Self::Kind => "L-KIND",
            Self::ImportUnresolved => "L-IMPORT-UNRESOLVED",
            Self::ImportCycle => "L-IMPORT-CYCLE",
            Self::ImportModifier => "L-IMPORT-MODIFIER",
            Self::ImportVisibility => "L-IMPORT-VISIBILITY",
            Self::ImportBinding => "L-IMPORT-BINDING",
            Self::Manifest => "L-MANIFEST",
            Self::ExprParse => "L-EXPR-PARSE",
            Self::ExprProfile => "L-EXPR-PROFILE",
            Self::ExprName => "L-EXPR-NAME",
            Self::ExprType => "L-EXPR-TYPE",
            Self::ExprCycle => "L-EXPR-CYCLE",
            Self::ExprTemporal => "L-EXPR-TEMPORAL",
            Self::ExprQuantity => "L-EXPR-QUANTITY",
            Self::ExprInterval => "L-EXPR-INTERVAL",
            Self::DataArchetype => "L-DATA-ARCHETYPE",
            Self::DataPath => "L-DATA-PATH",
            Self::DataRmType => "L-DATA-RMTYPE",
            Self::DataEvents => "L-DATA-EVENTS",
            Self::DataShape => "L-DATA-SHAPE",
            Self::Input => "L-INPUT",
            Self::Param => "L-PARAM",
            Self::TermText => "L-TERM-TEXT",
            Self::TermRef => "L-TERM-REF",
            Self::TermVersion => "L-TERM-VERSION",
            Self::TermIds => "L-TERM-IDS",
            Self::CardText => "L-CARD-TEXT",
            Self::TableCell => "L-TABLE-CELL",
            Self::TableShape => "L-TABLE-SHAPE",
            Self::TableOverlap => "L-TABLE-OVERLAP",
            Self::TableIncomplete => "L-TABLE-INCOMPLETE",
            Self::TablePriority => "L-TABLE-PRIORITY",
            Self::Rule => "L-RULE",
            Self::Output => "L-OUTPUT",
            Self::Action => "L-ACTION",
            Self::Card => "L-CARD",
            Self::Evidence => "L-EVIDENCE",
            Self::Automation => "L-AUTOMATION",
            Self::Ceiling => "L-CEILING",
            Self::Deprecated => "L-DEPRECATED",
            Self::DeploymentMember => "L-DEPLOYMENT-MEMBER",
        }
    }
}

impl fmt::Display for LoadCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One failing load check: its code, the JSON pointer of the member it
/// concerns, and what was found.
///
/// The detail names members, names and codes of the module, never a value
/// a caller supplied at run time.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Refusal {
    /// The code of the check.
    pub code: LoadCode,
    /// The JSON pointer (RFC 6901) of the member the check concerns.
    pub pointer: String,
    /// What the check found.
    pub detail: String,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let pointer = if self.pointer.is_empty() {
            "/"
        } else {
            &self.pointer
        };
        write!(f, "{} at {pointer}: {}", self.code, self.detail)
    }
}

/// A refused module: every failing check, in pointer order. Nothing of a
/// refused module is loaded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the module is refused with {} failing check(s), the first {}", .refusals.len(), first(.refusals))]
pub struct LoadError {
    refusals: Vec<Refusal>,
}

fn first(refusals: &[Refusal]) -> String {
    refusals.first().map_or_default(ToString::to_string)
}

impl LoadError {
    /// Returns every failing check.
    #[must_use]
    pub fn refusals(&self) -> &[Refusal] {
        &self.refusals
    }

    /// Returns each failing check as its code and the line a problem
    /// body names it by: the code, the pointer and the detail.
    #[must_use]
    pub fn coded(&self) -> Vec<(String, String)> {
        self.refusals
            .iter()
            .map(|refusal| {
                (
                    refusal.code.to_string(),
                    format!("{} {}: {}", refusal.code, refusal.pointer, refusal.detail),
                )
            })
            .collect()
    }

    /// Returns whether a check with `code` failed.
    #[must_use]
    pub fn has(&self, code: LoadCode) -> bool {
        self.refusals.iter().any(|refusal| refusal.code == code)
    }
}

/// The refusals the checks of one load collect.
#[derive(Debug, Default)]
pub(crate) struct Findings {
    refusals: Vec<Refusal>,
}

impl Findings {
    /// Records a failing check.
    pub(crate) fn refuse(
        &mut self,
        code: LoadCode,
        pointer: impl Into<String>,
        detail: impl Into<String>,
    ) {
        self.refusals.push(Refusal {
            code,
            pointer: pointer.into(),
            detail: detail.into(),
        });
    }

    /// Returns whether no check has failed yet.
    pub(crate) fn is_clean(&self) -> bool {
        self.refusals.is_empty()
    }

    /// Keeps only the refusals with one of `codes`.
    pub(crate) fn keep(mut self, codes: &[LoadCode]) -> Self {
        self.refusals
            .retain(|refusal| codes.contains(&refusal.code));
        self
    }

    /// Ends a load that cannot go on: the error with every refusal.
    pub(crate) fn refused(mut self) -> LoadError {
        if self.refusals.is_empty() {
            self.refuse(LoadCode::JsonShape, "", "the module could not be read");
        }
        self.refusals.sort();
        self.refusals.dedup();
        LoadError {
            refusals: self.refusals,
        }
    }

    /// Ends the load: the error with every refusal, or `Ok` with none.
    pub(crate) fn finish(mut self) -> Result<(), LoadError> {
        if self.refusals.is_empty() {
            return Ok(());
        }
        self.refusals.sort();
        self.refusals.dedup();
        Err(LoadError {
            refusals: self.refusals,
        })
    }
}

/// Builds the JSON pointer of `member` below `parent`, escaping it by
/// RFC 6901 section 3.
pub(crate) fn pointer(parent: &str, member: impl fmt::Display) -> String {
    let member = member.to_string().replace('~', "~0").replace('/', "~1");
    format!("{parent}/{member}")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::LoadCode;

    #[test]
    fn every_code_of_master13_is_listed_once() {
        let names: BTreeSet<&str> = LoadCode::ALL.iter().map(|code| code.as_str()).collect();
        assert_eq!(names.len(), LoadCode::ALL.len());
        assert!(names.iter().all(|name| name.starts_with("L-")));
    }
}
