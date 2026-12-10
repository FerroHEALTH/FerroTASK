// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Writes a guideline in the published GDL2 JSON form the reader reads, with
//! every expression written by the grammar's printer.

#![expect(
    clippy::disallowed_types,
    reason = "the JSON form's wire seam: the document is built in serde_json's tree and rendered here, and no Value leaves this module"
)]

use std::collections::BTreeMap;

use openehr_cds::v2_0::expression::assertion::Assertion;
use openehr_cds::v2_0::guideline::data_binding::DataBinding;
use openehr_cds::v2_0::guideline::gdl2_resource_description::Gdl2ResourceDescription;
use openehr_cds::v2_0::guideline::guideline::Guideline;
use openehr_cds::v2_0::guideline::guideline_definition::GuidelineDefinition;
use openehr_cds::v2_0::guideline::rule::Rule;
use openehr_cds::v2_0::terminology::terminology::Terminology;
use serde_json::{Map, Value};

use crate::expression::print::{print_assignment, print_expression, print_statement};

/// A JSON object under construction.
#[derive(Default)]
struct Object(Map<String, Value>);

impl Object {
    fn put(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.0.insert(key.to_owned(), value.into());
        self
    }

    fn opt<T: Into<Value>>(self, key: &str, value: Option<T>) -> Self {
        match value {
            Some(v) => self.put(key, v),
            None => self,
        }
    }
}

impl From<Object> for Value {
    fn from(o: Object) -> Self {
        Value::Object(o.0)
    }
}

fn map<T>(m: &BTreeMap<String, T>, f: impl Fn(&T) -> Value) -> Value {
    Value::Object(m.iter().map(|(k, v)| (k.clone(), f(v))).collect())
}

fn texts(m: &BTreeMap<String, String>) -> Value {
    map(m, |s| Value::String(s.clone()))
}

fn strings(v: &[String]) -> Value {
    Value::Array(v.iter().cloned().map(Value::String).collect())
}

fn assertions(v: &[Assertion]) -> Value {
    Value::Array(
        v.iter()
            .map(|a| Value::String(print_expression(&a.expression)))
            .collect(),
    )
}

/// Writes `guideline` in the published GDL2 JSON form.
///
/// # Errors
///
/// Returns the `serde_json` error of an output template whose `object` text
/// is not JSON, which a guideline the reader produced never holds.
pub fn write_guideline(guideline: &Guideline) -> Result<String, serde_json::Error> {
    let g = guideline;
    let language = Object::default().put(
        "original_language",
        format!(
            "{}::{}",
            g.language.original_language.terminology_id.value,
            g.language.original_language.code_string
        ),
    );
    let translated_keywords = g.translated_keywords.as_ref().map(|t| {
        t.iter()
            .map(|k| {
                Object::default()
                    .put("language", k.language.clone())
                    .put("values", strings(&k.values))
                    .into()
            })
            .collect::<Vec<Value>>()
    });
    let translated_descriptions = g.translated_descriptions.as_ref().map(|t| {
        t.iter()
            .map(|k| {
                Object::default()
                    .put("language", k.language.clone())
                    .put("value", k.value.clone())
                    .into()
            })
            .collect::<Vec<Value>>()
    });
    let document = Object::default()
        .put("id", g.id.clone())
        .opt("gdl_version", g.gdl_version.clone())
        .put("concept", g.concept.clone())
        .put("language", language)
        .opt("description", g.description.as_ref().map(description))
        .put("definition", definition(&g.definition)?)
        .put("ontology", ontology(&g.ontology))
        .opt("uuid", g.uuid.clone())
        .opt("date", g.date.clone())
        .opt("tags", g.tags.as_deref().map(strings))
        .opt("keywords", g.keywords.as_deref().map(strings))
        .opt("translatedKeywords", translated_keywords)
        .opt("translatedDescriptions", translated_descriptions);
    serde_json::to_string_pretty(&Value::from(document))
}

fn description(d: &Gdl2ResourceDescription) -> Value {
    Object::default()
        .opt("original_author", d.original_author.as_ref().map(texts))
        .opt(
            "other_contributors",
            d.other_contributors.as_deref().map(strings),
        )
        .opt("lifecycle_state", d.lifecycle_state.clone())
        .opt("other_details", d.other_details.as_ref().map(texts))
        .put(
            "details",
            map(&d.details, |i| {
                Object::default()
                    .put("id", i.id.clone())
                    .opt("purpose", i.purpose.clone())
                    .opt("keywords", i.keywords.as_deref().map(strings))
                    .opt("use", i.use_.clone())
                    .opt("misuse", i.misuse.clone())
                    .opt("copyright", i.copyright.clone())
                    .into()
            }),
        )
        .into()
}

fn definition(d: &GuidelineDefinition) -> Result<Value, serde_json::Error> {
    let templates = match &d.templates {
        None => None,
        Some(templates) => {
            let mut out = Map::new();
            for (k, t) in templates {
                let object: Value = serde_json::from_str(&t.object)?;
                let template = Object::default()
                    .put("id", t.id.clone())
                    .opt("name", t.name.clone())
                    .put("model_id", t.model_id.clone())
                    .opt("template_id", t.template_id.clone())
                    .put("object", object);
                out.insert(k.clone(), template.into());
            }
            Some(Value::Object(out))
        }
    };
    Ok(Object::default()
        .opt(
            "data_bindings",
            d.data_bindings.as_ref().map(|b| map(b, data_binding)),
        )
        .opt(
            "pre_conditions",
            d.pre_conditions.as_deref().map(assertions),
        )
        .opt("rules", d.rules.as_ref().map(|r| map(r, rule)))
        .opt(
            "default_actions",
            d.default_actions.as_ref().map(|a| {
                a.iter()
                    .map(|a| Value::String(print_assignment(a)))
                    .collect::<Vec<_>>()
            }),
        )
        .opt("templates", templates)
        .into())
}

fn data_binding(b: &DataBinding) -> Value {
    let elements = b.elements.as_ref().map(|e| {
        map(e, |e| {
            Object::default()
                .put("id", e.id.clone())
                .put("path", e.path.clone())
                .opt("data_type", e.data_type.clone())
                .opt("allowed_values", e.allowed_values.as_deref().map(strings))
                .opt("units", e.units.as_deref().map(strings))
                .into()
        })
    });
    Object::default()
        .opt("id", b.id.clone())
        .put("model_id", b.model_id.clone())
        .opt("template_id", b.template_id.clone())
        .put("type", b.r#type.clone())
        .opt("elements", elements)
        .opt("predicates", b.predicates.as_deref().map(assertions))
        .into()
}

fn rule(r: &Rule) -> Value {
    Object::default()
        .put("id", r.id.clone())
        .opt("description", r.description.clone())
        .put("priority", r.priority)
        .opt("when", r.when.as_deref().map(assertions))
        .opt(
            "then",
            r.then.as_ref().map(|t| {
                t.iter()
                    .map(|s| Value::String(print_statement(s)))
                    .collect::<Vec<_>>()
            }),
        )
        .into()
}

fn ontology(o: &Terminology) -> Value {
    let definitions = map(&o.term_definitions, |t| {
        Object::default()
            .put("id", t.id.clone())
            .put(
                "terms",
                map(&t.terms, |t| {
                    Object::default()
                        .put("id", t.id.clone())
                        .put("text", t.text.clone())
                        .opt("description", t.description.clone())
                        .opt("other_items", t.other_items.as_ref().map(texts))
                        .into()
                }),
            )
            .into()
    });
    let bindings = o.term_bindings.as_ref().map(|b| {
        map(b, |b| {
            let codes = b.bindings.as_ref().map(|c| {
                map(c, |c| {
                    Object::default()
                        .opt("id", c.id.clone())
                        .opt("codes", c.codes.as_deref().map(strings))
                        .opt("termText", c.term_text.clone())
                        .opt("uri", c.uri.clone())
                        .into()
                })
            });
            Object::default()
                .put("id", b.id.clone())
                .opt("bindings", codes)
                .into()
        })
    });
    Object::default()
        .put("term_definitions", definitions)
        .opt("term_bindings", bindings)
        .into()
}
