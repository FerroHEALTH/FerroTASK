// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The diagnostics a load reports: every one at once, each with its JSON
//! path, and none carrying a clinical value.

use crate::terminology::compile::Refusal;

/// One reason a guideline is refused at load, with the JSON path of the
/// member it concerns.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{path}: {fault}")]
pub struct Diagnostic {
    /// The JSON path, such as `/definition/rules/gt0005/when/0`.
    pub path: String,
    /// What is wrong.
    pub fault: Fault,
}

/// What a diagnostic finds.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Fault {
    /// The canonical bytes exceed the upload limit of 1 MiB.
    #[error("the artefact is {bytes} bytes, over the 1 MiB limit")]
    TooLarge {
        /// The size.
        bytes: usize,
    },
    /// A data binding names no template, so no OPT resolves its paths.
    #[error("the binding {binding} names no template_id")]
    NoTemplate {
        /// The binding's gt-code.
        binding: String,
    },
    /// A data binding's type is neither `INPUT` nor `OUTPUT`.
    #[error("the binding {binding} has the type {found:?}")]
    BindingType {
        /// The binding's gt-code.
        binding: String,
        /// The type as written.
        found: String,
    },
    /// The OPT the CDR served for a template id is no OPT 1.4.
    #[error("the OPT of the template {template_id} does not read")]
    TemplateUnreadable {
        /// The template id.
        template_id: String,
    },
    /// The OPT holds no archetype root for the binding's `model_id`.
    #[error("the template {template_id} holds no archetype {archetype_id}")]
    UnknownArchetype {
        /// The archetype id.
        archetype_id: String,
        /// The template id.
        template_id: String,
    },
    /// An element path names no node of the archetype in the OPT.
    #[error("the path of {element} resolves to no data value in the template")]
    UnresolvedPath {
        /// The element's gt-code.
        element: String,
    },
    /// A gt-code has no term definition in the original language.
    #[error("{code} has no term definition")]
    UndefinedCode {
        /// The code.
        code: String,
    },
    /// A variable is neither bound nor a local variable.
    #[error("{code} names no variable")]
    UnknownVariable {
        /// The code.
        code: String,
    },
    /// A local variable is read before any assignment in evaluation order
    /// sets it, so its type is unknown and it could only read absent.
    #[error("the local variable {code} is read before anything assigns it")]
    LocalUntyped {
        /// The code.
        code: String,
    },
    /// An attribute is not in the closed set of the variable's RM type.
    #[error("{attribute} is no attribute of {code}, a {types}")]
    Attribute {
        /// The variable's gt-code.
        code: String,
        /// The attribute as written.
        attribute: String,
        /// The variable's RM types.
        types: String,
    },
    /// An operand has a type the operator does not take.
    #[error("the operator {operator} takes no {found}")]
    Operand {
        /// The operator.
        operator: String,
        /// The type found.
        found: String,
    },
    /// An assignment's value has another type than its target.
    #[error("{code} holds {expected} and is assigned {found}")]
    Assignment {
        /// The target's gt-code.
        code: String,
        /// The target's type.
        expected: String,
        /// The value's type.
        found: String,
    },
    /// An assertion is not Boolean (GDL2 §5.3.2.20 `Inv_expression_type`).
    #[error("the assertion is {found}, not Boolean")]
    NotBoolean {
        /// The type found.
        found: String,
    },
    /// An operator outside the patched `OPERATOR_KIND`, or one in the wrong
    /// position.
    #[error("{operator} is no operator here")]
    UnknownOperator {
        /// The operator.
        operator: String,
    },
    /// A function outside `FUNCTION_KIND`, or with the wrong arguments.
    #[error("{function} takes one argument of the kind it reads")]
    UnknownFunction {
        /// The function.
        function: String,
    },
    /// An aggregate whose argument is no input element.
    #[error("{function} aggregates an input element only")]
    AggregateOperand {
        /// The function.
        function: String,
    },
    /// `∀` that mentions elements of several bindings, or of none
    /// (`docs/architecture.md` section 6.6).
    #[error("∀ mentions the elements of {} binding(s), and takes one", bindings.len())]
    ForAll {
        /// The bindings mentioned.
        bindings: Vec<String>,
    },
    /// `fired()` names no rule of the guideline (FerroTASK #134).
    #[error("fired() names {code}, no rule of the guideline")]
    FiredUnknownRule {
        /// The code.
        code: String,
    },
    /// `is_a` whose left operand is no input text element or whose right
    /// operand is no local gt-code.
    #[error("is_a tests an input text element against a local gt-code")]
    IsAOperand,
    /// A `when` or pre-condition reads an output or local variable that no
    /// earlier assignment sets (FerroTASK #138).
    #[error("WhenReadsUnassigned: {variable} is read before anything assigns it")]
    WhenReadsUnassigned {
        /// The rule's gt-code, or `pre_conditions`.
        rule: String,
        /// The variable's gt-code.
        variable: String,
    },
    /// A statement assigns an `INPUT`-bound variable (FerroTASK #138).
    #[error("ThenAssignsInput: {variable} is an input variable")]
    ThenAssignsInput {
        /// The rule's gt-code, or `default_actions`.
        rule: String,
        /// The variable's gt-code.
        variable: String,
    },
    /// A `then` holds an assertion; it holds assignments and `use_template`
    /// only (FerroTASK #231).
    #[error("a then statement is an assignment or a use_template")]
    AssertionInThen,
    /// `use_template` names no template of the guideline (FerroTASK #231).
    #[error("use_template names {template}, no template of the guideline")]
    UnknownTemplate {
        /// The code.
        template: String,
    },
    /// A path operand outside a data binding's predicates, or one that names
    /// another binding (FerroTASK #321).
    #[error("a path operand stands only in its own binding's predicates")]
    PathOperand,
    /// An output template's object is no JSON object (FerroTASK #335).
    #[error("the template object is no JSON object")]
    TemplateObject,
    /// An `is_a` reaches a gt-code the term bindings bind under no
    /// terminology, so it could only ever read unknown (section 5.4).
    #[error("is_a reaches {code}, which no term binding binds")]
    IsAWithoutBinding {
        /// The gt-code.
        code: String,
    },
    /// A data-binding predicate of a form the engine does not read.
    #[error("the predicate is no comparison, is_a, max or min over the binding")]
    Predicate,
    /// A rule id is no gt-code.
    #[error("{code} is no gt-code")]
    NotAGtCode {
        /// The id.
        code: String,
    },
    /// A term binding the terminology classification refuses (section 5.4).
    #[error("{0}")]
    Terminology(Refusal),
}
