// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Builders for the GDL2 suite: a guideline on `openehr-cds`'s generated
//! model, an invented OPT 1.4, and a definition port over fixed OPTs. Every
//! archetype, template, code and value here is invented for the tests.

use std::collections::BTreeMap;

use ferrotask_engine::gdl2::compile::{Context, DefinitionPort, Source, compile};
use ferrotask_engine::gdl2::program::Program;
use ferrotask_engine::terminology::mapping::SystemMapping;
use ferrotask_testkit::terminology::FixtureTerminology;
use openehr_cds::v2_0::expression::assertion::Assertion;
use openehr_cds::v2_0::expression::assignment::Assignment;
use openehr_cds::v2_0::expression::binary_operator::BinaryOperator;
use openehr_cds::v2_0::expression::boolean_constant::BooleanConstant;
use openehr_cds::v2_0::expression::code_phrase_constant::CodePhraseConstant;
use openehr_cds::v2_0::expression::expression_item::ExpressionItem;
use openehr_cds::v2_0::expression::function_call::FunctionCall;
use openehr_cds::v2_0::expression::function_kind::FunctionKind;
use openehr_cds::v2_0::expression::integer_constant::IntegerConstant;
use openehr_cds::v2_0::expression::operator_kind::OperatorKind;
use openehr_cds::v2_0::expression::quantity_constant::QuantityConstant;
use openehr_cds::v2_0::expression::real_constant::RealConstant;
use openehr_cds::v2_0::expression::statement::Statement;
use openehr_cds::v2_0::expression::string_constant::StringConstant;
use openehr_cds::v2_0::expression::unary_operator::UnaryOperator;
use openehr_cds::v2_0::expression::use_template::UseTemplate;
use openehr_cds::v2_0::expression::variable::Variable;
use openehr_cds::v2_0::guideline::data_binding::DataBinding;
use openehr_cds::v2_0::guideline::gdl2_element::Gdl2Element;
use openehr_cds::v2_0::guideline::guideline::Guideline;
use openehr_cds::v2_0::guideline::guideline_definition::GuidelineDefinition;
use openehr_cds::v2_0::guideline::guideline_language::GuidelineLanguage;
use openehr_cds::v2_0::guideline::output_template::OutputTemplate;
use openehr_cds::v2_0::guideline::rule::Rule;
use openehr_cds::v2_0::terminology::term::Term;
use openehr_cds::v2_0::terminology::term_definitions::TermDefinitions;
use openehr_cds::v2_0::terminology::terminology::Terminology;
use openehr_rm::v1_1::data_types::quantity::dv_quantity::DvQuantity;
use openehr_rm::v1_1::data_types::text::code_phrase::CodePhrase;

/// The invented archetype every test binds.
pub(crate) const ARCHETYPE: &str = "openEHR-EHR-OBSERVATION.ferrotask_test.v1";
/// The invented template, named after its archetype as the corpus does.
pub(crate) const TEMPLATE: &str = "ferrotask_test";

/// The element paths of the invented OPT, by the RM types each admits.
pub(crate) const QUANTITY: &str = "/data[at0001]/events[at0002]/data[at0003]/items[at0004]";
pub(crate) const CODED: &str = "/data[at0001]/events[at0002]/data[at0003]/items[at0005]";
pub(crate) const BOOLEAN: &str = "/data[at0001]/events[at0002]/data[at0003]/items[at0006]";
pub(crate) const COUNT: &str = "/data[at0001]/events[at0002]/data[at0003]/items[at0007]";
pub(crate) const SCORE: &str = "/data[at0001]/events[at0002]/data[at0003]/items[at0008]";
pub(crate) const DATE: &str = "/data[at0001]/events[at0002]/data[at0003]/items[at0009]";
pub(crate) const DATE_TIME: &str = "/data[at0001]/events[at0002]/data[at0003]/items[at0010]";
pub(crate) const TEXT: &str = "/data[at0001]/events[at0002]/data[at0003]/items[at0011]";

const OCCURRENCES: &str = "<occurrences><lower_included>true</lower_included><upper_included>true</upper_included><lower_unbounded>false</lower_unbounded><upper_unbounded>false</upper_unbounded><lower>0</lower><upper>1</upper></occurrences>";
const EXISTENCE: &str = "<existence><lower_included>true</lower_included><upper_included>true</upper_included><lower_unbounded>false</lower_unbounded><upper_unbounded>false</upper_unbounded><lower>0</lower><upper>1</upper></existence>";

fn object(rm: &str, node: &str, attributes: &str) -> String {
    format!(
        "<children xsi:type=\"C_COMPLEX_OBJECT\"><rm_type_name>{rm}</rm_type_name>{OCCURRENCES}<node_id>{node}</node_id>{attributes}</children>"
    )
}

fn attribute(name: &str, children: &str) -> String {
    format!(
        "<attributes xsi:type=\"C_SINGLE_ATTRIBUTE\"><rm_attribute_name>{name}</rm_attribute_name>{EXISTENCE}{children}</attributes>"
    )
}

fn element(node: &str, types: &[&str]) -> String {
    let values: String = types.iter().map(|t| object(t, "", "")).collect();
    object("ELEMENT", node, &attribute("value", &values))
}

/// Returns the invented OPT: one observation whose item tree holds a
/// quantity, a coded or plain text, a Boolean, a count and a quantity score.
pub(crate) fn opt() -> String {
    let items = [
        element("at0004", &["DV_QUANTITY"]),
        element("at0005", &["DV_CODED_TEXT", "DV_TEXT"]),
        element("at0006", &["DV_BOOLEAN"]),
        element("at0007", &["DV_COUNT"]),
        element("at0008", &["DV_QUANTITY"]),
        element("at0009", &["DV_DATE"]),
        element("at0010", &["DV_DATE_TIME"]),
        element("at0011", &["DV_TEXT"]),
    ]
    .concat();
    let tree = attribute(
        "data",
        &object(
            "HISTORY",
            "at0001",
            &attribute(
                "events",
                &object(
                    "EVENT",
                    "at0002",
                    &attribute(
                        "data",
                        &object("ITEM_TREE", "at0003", &attribute("items", &items)),
                    ),
                ),
            ),
        ),
    );
    format!(
        "<?xml version=\"1.0\"?><template xmlns=\"http://schemas.openehr.org/v1\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"><language><terminology_id><value>ISO_639-1</value></terminology_id><code_string>en</code_string></language><template_id><value>{TEMPLATE}</value></template_id><concept>{TEMPLATE}</concept><definition><rm_type_name>OBSERVATION</rm_type_name>{OCCURRENCES}<node_id>at0000</node_id>{tree}<archetype_id><value>{ARCHETYPE}</value></archetype_id></definition></template>"
    )
}

/// A definition port over fixed OPTs, by template id.
#[derive(Debug, Clone)]
pub(crate) struct Definitions(pub(crate) BTreeMap<String, String>);

impl Default for Definitions {
    fn default() -> Self {
        Self(BTreeMap::from([(TEMPLATE.to_owned(), opt())]))
    }
}

/// The definition port has no such template.
#[derive(Debug, thiserror::Error)]
#[error("no template {0}")]
pub(crate) struct NoTemplate(pub(crate) String);

impl DefinitionPort for Definitions {
    type Error = NoTemplate;

    fn operational_template(
        &self,
        template_id: &str,
    ) -> impl Future<Output = Result<String, NoTemplate>> + Send {
        std::future::ready(
            self.0
                .get(template_id)
                .cloned()
                .ok_or_else(|| NoTemplate(template_id.to_owned())),
        )
    }
}

/// A variable mention.
pub(crate) fn var(code: &str) -> ExpressionItem {
    ExpressionItem::Variable(Variable {
        name: String::new(),
        code: code.to_owned(),
        attribute: None,
        path: None,
    })
}

/// An Integer constant.
pub(crate) fn int(value: i32) -> ExpressionItem {
    ExpressionItem::IntegerConstant(IntegerConstant {
        name: value.to_string(),
        value,
    })
}

/// A Real constant, the nearest binary64 to `name`.
pub(crate) fn real(name: &str) -> ExpressionItem {
    ExpressionItem::RealConstant(RealConstant {
        name: name.to_owned(),
        value: name.parse().unwrap(),
    })
}

/// A String constant.
pub(crate) fn string(value: &str) -> ExpressionItem {
    ExpressionItem::StringConstant(StringConstant {
        name: format!("'{value}'"),
        value: value.to_owned(),
    })
}

/// A Boolean constant.
pub(crate) fn boolean(value: bool) -> ExpressionItem {
    ExpressionItem::BooleanConstant(BooleanConstant {
        name: value.to_string(),
        value,
    })
}

/// A code phrase of `terminology`.
pub(crate) fn phrase(terminology: &str, code: &str) -> CodePhrase {
    CodePhrase {
        terminology_id:
            openehr_base::v1_2::base_types::identification::terminology_id::TerminologyId {
                value: terminology.to_owned(),
            },
        code_string: code.to_owned(),
        preferred_term: None,
    }
}

/// A code phrase constant of the artefact's own terminology.
pub(crate) fn local(code: &str) -> ExpressionItem {
    ExpressionItem::CodePhraseConstant(CodePhraseConstant {
        name: format!("local::{code}"),
        value: phrase("local", code),
    })
}

/// A quantity.
pub(crate) fn dv_quantity(magnitude: f64, units: &str) -> DvQuantity {
    DvQuantity {
        normal_status: None,
        normal_range: None,
        other_reference_ranges: None,
        magnitude_status: None,
        accuracy: None,
        accuracy_is_percent: None,
        magnitude,
        precision: None,
        units: units.to_owned(),
        units_system: None,
        units_display_name: None,
    }
}

/// A quantity constant.
pub(crate) fn quantity(magnitude: f64, units: &str) -> ExpressionItem {
    ExpressionItem::QuantityConstant(QuantityConstant {
        name: format!("{magnitude},{units}"),
        value: dv_quantity(magnitude, units),
    })
}

/// A binary operator.
pub(crate) fn bin(
    operator: OperatorKind,
    left: ExpressionItem,
    right: ExpressionItem,
) -> ExpressionItem {
    ExpressionItem::BinaryOperator(Box::new(BinaryOperator {
        operator,
        left: Box::new(left),
        right: Box::new(right),
    }))
}

/// A unary operator.
pub(crate) fn un(operator: OperatorKind, operand: ExpressionItem) -> ExpressionItem {
    ExpressionItem::UnaryOperator(Box::new(UnaryOperator {
        operator,
        operand: Box::new(operand),
    }))
}

/// A function call.
pub(crate) fn call(function: FunctionKind, items: Vec<ExpressionItem>) -> ExpressionItem {
    ExpressionItem::FunctionCall(FunctionCall {
        items: Some(items),
        function,
    })
}

/// An assertion.
pub(crate) fn assert(expression: ExpressionItem) -> Assertion {
    Assertion { expression }
}

/// An assignment to the whole of `code`.
pub(crate) fn assign(code: &str, expression: ExpressionItem) -> Assignment {
    Assignment {
        variable: Variable {
            name: String::new(),
            code: code.to_owned(),
            attribute: None,
            path: None,
        },
        expression,
    }
}

/// A builder of one guideline.
#[derive(Debug, Clone)]
pub(crate) struct Gdl {
    pub(crate) guideline: Guideline,
}

impl Gdl {
    /// Starts a guideline with no bindings and no rules.
    pub(crate) fn new() -> Self {
        Self {
            guideline: Guideline {
                language: GuidelineLanguage {
                    original_language: phrase("ISO_639-1", "en"),
                },
                description: None,
                id: "ferrotask_test.v1".to_owned(),
                gdl_version: Some("2.0".to_owned()),
                concept: "gt0000".to_owned(),
                definition: GuidelineDefinition {
                    data_bindings: None,
                    pre_conditions: None,
                    rules: None,
                    default_actions: None,
                    templates: None,
                    internal_variables: None,
                },
                ontology: Terminology {
                    term_definitions: BTreeMap::from([(
                        "en".to_owned(),
                        TermDefinitions {
                            id: "en".to_owned(),
                            terms: BTreeMap::new(),
                        },
                    )]),
                    term_bindings: None,
                },
                uuid: None,
                date: None,
                tags: None,
                keywords: None,
                translated_keywords: None,
                translated_descriptions: None,
            },
        }
        .define("gt0000")
    }

    /// Defines `code` in the terminology.
    pub(crate) fn define(mut self, code: &str) -> Self {
        if let Some(definitions) = self.guideline.ontology.term_definitions.get_mut("en") {
            definitions.terms.insert(
                code.to_owned(),
                Term {
                    id: code.to_owned(),
                    text: format!("text of {code}"),
                    description: None,
                    other_items: None,
                },
            );
        }
        self
    }

    /// Adds a binding of the invented template.
    pub(crate) fn binding(
        mut self,
        id: &str,
        kind: &str,
        elements: &[(&str, &str)],
        predicates: Vec<Assertion>,
    ) -> Self {
        let binding = DataBinding {
            id: Some(id.to_owned()),
            model_id: ARCHETYPE.to_owned(),
            template_id: Some(TEMPLATE.to_owned()),
            elements: Some(
                elements
                    .iter()
                    .map(|(code, path)| {
                        (
                            (*code).to_owned(),
                            Gdl2Element {
                                id: (*code).to_owned(),
                                path: (*path).to_owned(),
                                data_type: None,
                                allowed_values: None,
                                units: None,
                            },
                        )
                    })
                    .collect(),
            ),
            predicates: (!predicates.is_empty()).then_some(predicates),
            r#type: kind.to_owned(),
        };
        self.guideline
            .definition
            .data_bindings
            .get_or_insert_with(BTreeMap::new)
            .insert(id.to_owned(), binding);
        let mut this = self.define(id);
        for (code, _) in elements {
            this = this.define(code);
        }
        this
    }

    /// Adds an `INPUT` binding.
    pub(crate) fn input(self, id: &str, elements: &[(&str, &str)]) -> Self {
        self.binding(id, "INPUT", elements, Vec::new())
    }

    /// Adds an `OUTPUT` binding.
    pub(crate) fn output(self, id: &str, elements: &[(&str, &str)]) -> Self {
        self.binding(id, "OUTPUT", elements, Vec::new())
    }

    /// Adds a pre-condition.
    pub(crate) fn pre(mut self, expression: ExpressionItem) -> Self {
        self.guideline
            .definition
            .pre_conditions
            .get_or_insert_with(Vec::new)
            .push(assert(expression));
        self
    }

    /// Adds a default action.
    pub(crate) fn default_action(mut self, assignment: Assignment) -> Self {
        self.guideline
            .definition
            .default_actions
            .get_or_insert_with(Vec::new)
            .push(assignment);
        self
    }

    /// Adds a rule; `when` of `None` is a rule with no `when`.
    pub(crate) fn rule(
        mut self,
        id: &str,
        priority: i32,
        when: Option<Vec<ExpressionItem>>,
        then: Vec<Statement>,
    ) -> Self {
        self.guideline
            .definition
            .rules
            .get_or_insert_with(BTreeMap::new)
            .insert(
                id.to_owned(),
                Rule {
                    id: id.to_owned(),
                    when: when.map(|w| w.into_iter().map(assert).collect()),
                    then: Some(then),
                    priority,
                    description: None,
                },
            );
        self.define(id)
    }

    /// Adds an output template.
    pub(crate) fn template(mut self, id: &str, object: &str) -> Self {
        self.guideline
            .definition
            .templates
            .get_or_insert_with(BTreeMap::new)
            .insert(
                id.to_owned(),
                OutputTemplate {
                    id: id.to_owned(),
                    name: Some(format!("template {id}")),
                    model_id: "generic_model".to_owned(),
                    template_id: None,
                    object: object.to_owned(),
                },
            );
        self.define(id)
    }
}

/// A `then` assignment.
pub(crate) fn set(code: &str, expression: ExpressionItem) -> Statement {
    Statement::Assignment(assign(code, expression))
}

/// A `use_template` statement.
pub(crate) fn use_template(template: &str, assignments: Vec<Assignment>) -> Statement {
    Statement::UseTemplate(UseTemplate {
        template_id: template.to_owned(),
        assignments: (!assignments.is_empty()).then_some(assignments),
    })
}

/// The canonical bytes a test keys a guideline by.
pub(crate) fn canonical(gdl: &Gdl) -> Vec<u8> {
    format!("{:?}", gdl.guideline).into_bytes()
}

/// Compiles `gdl` against the invented OPT.
pub(crate) async fn compiled(
    gdl: &Gdl,
) -> Result<
    Program,
    ferrotask_engine::gdl2::compile::CompileError<
        NoTemplate,
        ferrotask_testkit::terminology::FixtureError,
    >,
> {
    compile_with(gdl, &Definitions::default()).await
}

/// Compiles `gdl` against `definitions`.
pub(crate) async fn compile_with(
    gdl: &Gdl,
    definitions: &Definitions,
) -> Result<
    Program,
    ferrotask_engine::gdl2::compile::CompileError<
        NoTemplate,
        ferrotask_testkit::terminology::FixtureError,
    >,
> {
    let bytes = canonical(gdl);
    let terminology = FixtureTerminology::new();
    compile(
        Source {
            canonical: &bytes,
            guideline: &gdl.guideline,
        },
        Context {
            definitions,
            terminology: &terminology,
            mapping: &SystemMapping::shipped(),
            translate: false,
        },
    )
    .await
}

/// A variable mention with an attribute (FerroTASK #321).
pub(crate) fn attr(code: &str, attribute: &str) -> ExpressionItem {
    ExpressionItem::Variable(Variable {
        name: String::new(),
        code: code.to_owned(),
        attribute: Some(attribute.to_owned()),
        path: None,
    })
}

/// A path operand of the binding `binding` (FerroTASK #321).
pub(crate) fn path(binding: &str, path: &str) -> ExpressionItem {
    ExpressionItem::Variable(Variable {
        name: String::new(),
        code: binding.to_owned(),
        attribute: None,
        path: Some(path.to_owned()),
    })
}

/// The literal `null` (FerroTASK #321).
pub(crate) fn null() -> ExpressionItem {
    ExpressionItem::NullConstant(openehr_cds::v2_0::expression::null_constant::NullConstant {})
}

/// A date constant (FerroTASK #335).
pub(crate) fn date(text: &str) -> ExpressionItem {
    ExpressionItem::DateConstant(openehr_cds::v2_0::expression::date_constant::DateConstant {
        name: text.to_owned(),
        value: openehr_base::v1_2::foundation_types::time::iso8601_date::Iso8601Date {
            value: text.to_owned(),
        },
    })
}

/// An assignment to one attribute of `code`.
pub(crate) fn set_attr(code: &str, attribute: &str, expression: ExpressionItem) -> Statement {
    Statement::Assignment(Assignment {
        variable: Variable {
            name: String::new(),
            code: code.to_owned(),
            attribute: Some(attribute.to_owned()),
            path: None,
        },
        expression,
    })
}

impl Gdl {
    /// Binds `codes` to `gt_code` under `terminology_id` (FerroTASK #323).
    pub(crate) fn term_binding(
        mut self,
        terminology_id: &str,
        gt_code: &str,
        codes: &[&str],
    ) -> Self {
        let binding = self
            .guideline
            .ontology
            .term_bindings
            .get_or_insert_with(BTreeMap::new)
            .entry(terminology_id.to_owned())
            .or_insert_with(
                || openehr_cds::v2_0::terminology::term_binding::TermBinding {
                    id: terminology_id.to_owned(),
                    bindings: None,
                },
            );
        binding.bindings.get_or_insert_with(BTreeMap::new).insert(
            gt_code.to_owned(),
            openehr_cds::v2_0::terminology::term_binding_codes::TermBindingCodes {
                id: Some(gt_code.to_owned()),
                codes: Some(codes.iter().map(|c| (*c).to_owned()).collect()),
                term_text: None,
                uri: None,
            },
        );
        self
    }

    /// Declares `unit` on the element `code` of the binding `binding`.
    pub(crate) fn unit(mut self, binding: &str, code: &str, unit: &str) -> Self {
        if let Some(element) = self
            .guideline
            .definition
            .data_bindings
            .as_mut()
            .and_then(|b| b.get_mut(binding))
            .and_then(|b| b.elements.as_mut())
            .and_then(|e| e.get_mut(code))
        {
            element.units = Some(vec![unit.to_owned()]);
        }
        self
    }
}

/// Compiles `gdl` against the invented OPT with `mapping`, classifying its
/// term bindings through `port`.
pub(crate) async fn compile_mapped(
    gdl: &Gdl,
    mapping: &SystemMapping,
    port: &FixtureTerminology,
) -> Result<
    Program,
    ferrotask_engine::gdl2::compile::CompileError<
        NoTemplate,
        ferrotask_testkit::terminology::FixtureError,
    >,
> {
    let bytes = canonical(gdl);
    compile(
        Source {
            canonical: &bytes,
            guideline: &gdl.guideline,
        },
        Context {
            definitions: &Definitions::default(),
            terminology: port,
            mapping,
            translate: false,
        },
    )
    .await
}
