// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The compiled program of one guideline.
//!
//! It is parsed, resolved and type-checked once at load, immutable, and
//! keyed by the artefact's content hash and the hash of every OPT it
//! compiled against (`docs/architecture.md` section 6.8). Evaluation reads
//! it and never parses.
//!
//! The program is a serde value so the store keeps it by its key and a
//! restart loads it without the CDR (section 8.1).

use std::collections::BTreeMap;

use openehr_rm::v1_1::data_types::quantity::dv_ordinal::DvOrdinal;
use openehr_rm::v1_1::data_types::quantity::dv_quantity::DvQuantity;
use openehr_rm::v1_1::data_types::text::code_phrase::CodePhrase;
use openehr_rm::v1_1::data_types::text::dv_coded_text::DvCodedText;

use crate::gdl2::types::{Attribute, RmType, Ty};
use crate::terminology::compile::CompiledBindings;

/// A SHA-256 content hash, as lower-case hexadecimal.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct ContentHash(String);

impl ContentHash {
    /// Hashes `bytes` with SHA-256.
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        use sha2::Digest as _;
        let digest: [u8; 32] = sha2::Sha256::digest(bytes).into();
        Self(crate::decision::digest::hex_bytes::encode(&digest))
    }

    /// Returns the hash as lower-case hexadecimal.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The key of a compiled program: the artefact's content hash and the hash
/// of every OPT it compiled against, by template id. An approval and a grant
/// cover exactly this key (sections 6.8 and 10.2).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct ProgramKey {
    /// The SHA-256 of the artefact's canonical bytes.
    pub artefact: ContentHash,
    /// The SHA-256 of each OPT's bytes, by template id.
    pub templates: BTreeMap<String, ContentHash>,
}

/// Where a variable's value comes from.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Origin {
    /// An element of an `INPUT` data binding, read from the CDR.
    Input {
        /// The binding's gt-code.
        binding: String,
    },
    /// An element of an `OUTPUT` data binding, assigned by the guideline.
    Output {
        /// The binding's gt-code.
        binding: String,
    },
    /// A local variable (GDL2 §4.3.5).
    Internal,
}

/// One variable of the program.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VariableInfo {
    /// Where its value comes from.
    pub origin: Origin,
    /// The RM types its element admits, empty for a local variable.
    pub types: Vec<RmType>,
    /// The archetype path of its element, for a bound variable.
    pub path: Option<String>,
    /// The one unit its element declares, which an empty quantity `sum`
    /// takes (section 6.4).
    pub unit: Option<String>,
}

/// A constant, held at the value the compiler converted it to once.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum Constant {
    /// A Boolean.
    Boolean(bool),
    /// An Integer.
    Integer(i64),
    /// A Real, the nearest binary64 to the literal (FerroTASK #123).
    Real(f64),
    /// A String.
    String(String),
    /// A date and time, as its ISO 8601 text.
    DateTime(String),
    /// A date, as its ISO 8601 text (FerroTASK #335).
    Date(String),
    /// A code phrase.
    CodePhrase(CodePhrase),
    /// A coded text, which compares by its defining code.
    CodedText(DvCodedText),
    /// An ordinal.
    Ordinal(DvOrdinal),
    /// A quantity.
    Quantity(DvQuantity),
}

/// An arithmetic operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arithmetic {
    /// `+`.
    Add,
    /// `-`.
    Subtract,
    /// `*`.
    Multiply,
    /// `/`.
    Divide,
    /// `^`.
    Exponent,
}

/// A relational operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    /// `==`.
    Equal,
    /// `!=`.
    NotEqual,
    /// `<`.
    Less,
    /// `>`.
    Greater,
    /// `<=`.
    LessOrEqual,
    /// `>=`.
    GreaterOrEqual,
}

/// A one-argument function of `FUNCTION_KIND` (GDL2 §5.3.2.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Function {
    /// `abs`.
    Abs,
    /// `ceil`.
    Ceil,
    /// `floor`.
    Floor,
    /// `round`.
    Round,
    /// `exp`.
    Exp,
    /// `log`.
    Log,
    /// `log10`.
    Log10,
    /// `log1p`.
    Log1p,
    /// `sqrt`.
    Sqrt,
    /// `sin`.
    Sin,
    /// `cos`.
    Cos,
}

/// An aggregate of `FUNCTION_KIND` over a repeated element (section 6.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aggregate {
    /// `count`.
    Count,
    /// `sum`.
    Sum,
    /// `max`.
    Max,
    /// `min`.
    Min,
}

/// A compiled expression, every variable resolved and every type checked.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Expr {
    /// A constant.
    Constant {
        /// The value.
        value: Constant,
    },
    /// `null`.
    Null,
    /// A variable, whole or one attribute of it.
    Variable {
        /// The variable's gt-code.
        code: String,
        /// The attribute read, if any.
        attribute: Option<Attribute>,
    },
    /// `$currentDateTime`, the evaluation instant, whole or one attribute.
    CurrentDateTime {
        /// The attribute read, if any.
        attribute: Option<Attribute>,
    },
    /// An arithmetic operator.
    Arithmetic {
        /// The operator.
        operator: Arithmetic,
        /// The left operand.
        left: Box<Expr>,
        /// The right operand.
        right: Box<Expr>,
    },
    /// A relational operator.
    Relation {
        /// The operator.
        operator: Relation,
        /// The left operand.
        left: Box<Expr>,
        /// The right operand.
        right: Box<Expr>,
    },
    /// `&&`.
    And {
        /// The left operand.
        left: Box<Expr>,
        /// The right operand.
        right: Box<Expr>,
    },
    /// `||`.
    Or {
        /// The left operand.
        left: Box<Expr>,
        /// The right operand.
        right: Box<Expr>,
    },
    /// `!`.
    Not {
        /// The operand.
        operand: Box<Expr>,
    },
    /// Unary minus over an Integer, a Real or a quantity (FerroTASK #335).
    Negate {
        /// The operand.
        operand: Box<Expr>,
    },
    /// `is_a`, or `!is_a` when `negated`, against a gt-code's bindings.
    IsA {
        /// The tested variable's gt-code.
        variable: String,
        /// The bound gt-code.
        bound: String,
        /// Whether this is `!is_a`.
        negated: bool,
    },
    /// `fired($gtNNNN)` (FerroTASK #134).
    Fired {
        /// The rule's gt-code.
        rule: String,
    },
    /// `∀(...)` over the entries of one binding (section 6.6).
    ForAll {
        /// The binding whose entries it iterates.
        binding: String,
        /// The assertion evaluated per entry.
        operand: Box<Expr>,
    },
    /// A one-argument function.
    Function {
        /// The function.
        function: Function,
        /// The argument.
        argument: Box<Expr>,
    },
    /// An aggregate over a repeated input element.
    Aggregate {
        /// The aggregate.
        aggregate: Aggregate,
        /// The element's gt-code.
        variable: String,
        /// The attribute aggregated, if any.
        attribute: Option<Attribute>,
    },
}

/// An assignment, its target checked.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Assign {
    /// The target variable's gt-code.
    pub variable: String,
    /// The attribute assigned, if any.
    pub attribute: Option<Attribute>,
    /// The value.
    pub expression: Expr,
}

/// A statement of a rule's `then` (FerroTASK #231).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Statement {
    /// An assignment.
    Assign(Box<Assign>),
    /// A rendering of an output template.
    UseTemplate {
        /// The template's gt-code.
        template: String,
        /// The template-local assignments, in order.
        assignments: Vec<Assign>,
    },
}

/// One rule, in its place in the order of section 6.2.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Rule {
    /// The rule's gt-code.
    pub id: String,
    /// The priority.
    pub priority: i32,
    /// The `when` assertions; `None` for a rule with no `when`.
    pub when: Option<Vec<Expr>>,
    /// The `then` statements.
    pub then: Vec<Statement>,
}

/// One part of an output template's object.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Segment {
    /// Text kept as written.
    Text {
        /// The text.
        text: String,
    },
    /// A `{$gtNNNN}` mention, substituted with the variable's current value.
    Mention {
        /// The variable's gt-code.
        code: String,
        /// The attribute, if the mention names one.
        attribute: Option<Attribute>,
    },
}

/// An output template, its object split once at load.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Template {
    /// The template's gt-code.
    pub id: String,
    /// The template's name.
    pub name: Option<String>,
    /// The object, as text and mentions.
    pub segments: Vec<Segment>,
}

/// A data-binding predicate the CDR read applies, or one the engine applies
/// after the read.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Predicate {
    /// A comparison of the value at a path with a constant, in the read's
    /// `WHERE` clause.
    Compare {
        /// The archetype path.
        path: String,
        /// The operator.
        operator: Relation,
        /// The constant.
        constant: Box<Constant>,
    },
    /// An `is_a` or `!is_a` on the element at a path, never in the read: the
    /// engine tests each entry the read returned (sections 5.4 and 9.2).
    IsA {
        /// The archetype path of the tested element.
        path: String,
        /// The bound gt-code.
        bound: String,
        /// Whether this is `!is_a`.
        negated: bool,
    },
    /// `max(path)` or `min(path)`: the entry with the greatest or the least
    /// value at the path, ties broken by composition version uid (6.4).
    Extreme {
        /// The archetype path.
        path: String,
        /// `true` for `max`, `false` for `min`.
        greatest: bool,
    },
}

/// How an `INPUT` binding is read: what the CDR read selects and filters,
/// and what the engine applies to each entry after it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReadPlan {
    /// The archetype id.
    pub archetype_id: String,
    /// The template id.
    pub template_id: String,
    /// Every path the read selects: each bound element, and each element an
    /// `is_a` or `max` or `min` predicate reads.
    pub select: Vec<String>,
    /// The comparisons the read's `WHERE` clause holds.
    pub filter: Vec<Predicate>,
    /// The `is_a` predicates the engine tests per entry, in order.
    pub tested: Vec<Predicate>,
    /// The `max` or `min` predicate applied after the tests.
    pub extreme: Option<Predicate>,
}

/// A data binding.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Binding {
    /// The binding's gt-code.
    pub id: String,
    /// Whether it is an `INPUT` binding.
    pub input: bool,
    /// The archetype id.
    pub archetype_id: String,
    /// The template id.
    pub template_id: String,
    /// The element gt-codes, each with its path.
    pub elements: BTreeMap<String, String>,
    /// For an `INPUT` binding, how it is read.
    pub read: Option<ReadPlan>,
}

/// The types a local variable holds: whole, and per attribute assigned.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Slots {
    /// The type of the whole value, once a whole assignment sets it.
    pub whole: Option<Ty>,
    /// The type of each attribute an assignment sets.
    pub attributes: BTreeMap<Attribute, Ty>,
}

/// One guideline, compiled.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Program {
    /// The key.
    pub key: ProgramKey,
    /// The guideline id, such as `CKID_U25_EGFR.v0.1.0`.
    pub id: String,
    /// The engine version that compiled it.
    pub engine_version: String,
    /// The data bindings, by gt-code.
    pub bindings: BTreeMap<String, Binding>,
    /// Every variable, by gt-code.
    pub variables: BTreeMap<String, VariableInfo>,
    /// The type each local variable, whole or by attribute, holds.
    pub locals: BTreeMap<String, Slots>,
    /// The pre-conditions.
    pub pre_conditions: Vec<Expr>,
    /// The default actions, in declaration order.
    pub default_actions: Vec<Assign>,
    /// The rules, in evaluation order.
    pub rules: Vec<Rule>,
    /// The output templates, by gt-code.
    pub templates: BTreeMap<String, Template>,
    /// The classified term bindings every `is_a` reads.
    pub terminology: CompiledBindings,
}

impl Program {
    /// Returns the terminology mapping version the program compiled with.
    #[must_use]
    pub fn mapping_version(&self) -> &str {
        self.terminology.mapping_version()
    }
}
