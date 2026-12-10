// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Reads the published GDL2 JSON form onto `openehr-cds`'s generated model.
//!
//! The form is the one the patched GDL2 tables define (FerroTASK #323): it
//! carries no `_type` and writes every expression as a string, so the
//! canonical JSON codec `openehr-cds` generates does not read it. Every
//! member the patched model does not define is refused with its JSON
//! pointer, and so is every `id` unequal to the key that holds its entry
//! (`docs/architecture.md` section 4.3).

#![expect(
    clippy::disallowed_types,
    reason = "the JSON form's wire seam: the document is read once into serde_json's tree and walked here, and no Value leaves the reader"
)]

pub mod error;

mod document;
mod template_text;
mod walk;

use std::collections::BTreeMap;

use openehr_base::v1_2::base_types::identification::terminology_id::TerminologyId;
use openehr_cds::v2_0::expression::assertion::Assertion;
use openehr_cds::v2_0::expression::statement::Statement;
use openehr_cds::v2_0::guideline::data_binding::DataBinding;
use openehr_cds::v2_0::guideline::gdl2_element::Gdl2Element;
use openehr_cds::v2_0::guideline::gdl2_resource_description::Gdl2ResourceDescription;
use openehr_cds::v2_0::guideline::gdl2_resource_description_item::Gdl2ResourceDescriptionItem;
use openehr_cds::v2_0::guideline::guideline::Guideline;
use openehr_cds::v2_0::guideline::guideline_definition::GuidelineDefinition;
use openehr_cds::v2_0::guideline::guideline_language::GuidelineLanguage;
use openehr_cds::v2_0::guideline::output_template::OutputTemplate;
use openehr_cds::v2_0::guideline::rule::Rule;
use openehr_cds::v2_0::guideline::translated_description::TranslatedDescription;
use openehr_cds::v2_0::guideline::translated_keywords::TranslatedKeywords;
use openehr_cds::v2_0::terminology::term::Term;
use openehr_cds::v2_0::terminology::term_binding::TermBinding;
use openehr_cds::v2_0::terminology::term_binding_codes::TermBindingCodes;
use openehr_cds::v2_0::terminology::term_definitions::TermDefinitions;
use openehr_cds::v2_0::terminology::terminology::Terminology;
use openehr_rm::v1_1::data_types::text::code_phrase::CodePhrase;

use crate::expression::{parse_action, parse_assignment, parse_condition, parse_predicate};
use crate::read::document::Strict;
use crate::read::error::{ReadError, ReadErrorKind};
use crate::read::walk::{Object, Pointer, array, entries, integer, string, strings};

/// Reads one guideline from its published JSON form.
///
/// # Errors
///
/// Returns a [`ReadError`] with the JSON pointer of the first member the
/// patched GDL2 model refuses: text that is not JSON, an object holding a
/// member twice, an unknown or missing member, a value of the wrong JSON
/// type, an `id` unequal to its key, or an expression the grammar refuses.
pub fn read_guideline(json: &str) -> Result<Guideline, ReadError> {
    let Strict(value) = serde_json::from_str(json)
        .map_err(|e| ReadError::new(String::new(), ReadErrorKind::NotJson(e)))?;
    let objects = template_text::objects(json)
        .map_err(|e| ReadError::new(String::new(), ReadErrorKind::NotJson(e)))?;
    let mut o = Object::new(&value, Pointer::root())?;
    let id = o.required_string("id")?;
    let gdl_version = o.optional_string("gdl_version")?;
    let concept = o.required_string("concept")?;
    let (v, p) = o.required("language")?;
    let language = guideline_language(v, p)?;
    let description = o
        .optional("description")
        .map(|(v, p)| description(v, p))
        .transpose()?;
    let (v, p) = o.required("definition")?;
    let definition = guideline_definition(v, p, &objects)?;
    let (v, p) = o.required("ontology")?;
    let ontology = terminology(v, p)?;
    let uuid = o.optional_string("uuid")?;
    let date = o.optional_string("date")?;
    let tags = o.optional_strings("tags")?;
    let keywords = o.optional_strings("keywords")?;
    let translated_keywords = o
        .optional("translatedKeywords")
        .map(|(v, p)| list(v, &p, translated_keywords))
        .transpose()?;
    let translated_descriptions = o
        .optional("translatedDescriptions")
        .map(|(v, p)| list(v, &p, translated_description))
        .transpose()?;
    o.finish()?;
    Ok(Guideline {
        id,
        gdl_version,
        concept,
        language,
        description,
        definition,
        ontology,
        uuid,
        date,
        tags,
        keywords,
        translated_keywords,
        translated_descriptions,
    })
}

fn list<T>(
    value: &serde_json::Value,
    pointer: &Pointer,
    read: impl Fn(&serde_json::Value, Pointer) -> Result<T, ReadError>,
) -> Result<Vec<T>, ReadError> {
    array(value, pointer)?
        .iter()
        .enumerate()
        .map(|(i, v)| read(v, pointer.index(i)))
        .collect()
}

fn keyed<T>(
    value: &serde_json::Value,
    pointer: &Pointer,
    read: impl Fn(&str, &serde_json::Value, Pointer) -> Result<T, ReadError>,
) -> Result<BTreeMap<String, T>, ReadError> {
    entries(value, pointer)?
        .into_iter()
        .map(|(k, v, p)| read(k, v, p).map(|t| (k.to_owned(), t)))
        .collect()
}

fn string_map(
    value: &serde_json::Value,
    pointer: &Pointer,
) -> Result<BTreeMap<String, String>, ReadError> {
    keyed(value, pointer, |_, v, p| string(v, &p))
}

fn equal_to_key(id: &str, key: &str, pointer: &Pointer) -> Result<(), ReadError> {
    if id == key {
        Ok(())
    } else {
        Err(pointer.member("id").error(ReadErrorKind::IdUnequalToKey))
    }
}

fn code_phrase(text: &str, pointer: &Pointer) -> Result<CodePhrase, ReadError> {
    let Some((terminology, code)) = text.split_once("::") else {
        return Err(pointer.error(ReadErrorKind::NotACodePhrase));
    };
    if terminology.is_empty() || code.is_empty() {
        return Err(pointer.error(ReadErrorKind::NotACodePhrase));
    }
    Ok(CodePhrase {
        terminology_id: TerminologyId {
            value: terminology.to_owned(),
        },
        code_string: code.to_owned(),
        preferred_term: None,
    })
}

fn expression<T>(
    value: &serde_json::Value,
    pointer: &Pointer,
    parse: impl Fn(&str) -> Result<T, crate::expression::error::ExpressionError>,
) -> Result<T, ReadError> {
    let text = string(value, pointer)?;
    parse(&text).map_err(|e| pointer.error(ReadErrorKind::Expression(e)))
}

fn guideline_language(
    value: &serde_json::Value,
    pointer: Pointer,
) -> Result<GuidelineLanguage, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let (v, p) = o.required("original_language")?;
    let original_language = code_phrase(&string(v, &p)?, &p)?;
    o.finish()?;
    Ok(GuidelineLanguage { original_language })
}

fn description(
    value: &serde_json::Value,
    pointer: Pointer,
) -> Result<Gdl2ResourceDescription, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let original_author = o
        .optional("original_author")
        .map(|(v, p)| string_map(v, &p))
        .transpose()?;
    let other_contributors = o.optional_strings("other_contributors")?;
    let lifecycle_state = o.optional_string("lifecycle_state")?;
    let other_details = o
        .optional("other_details")
        .map(|(v, p)| string_map(v, &p))
        .transpose()?;
    let (v, p) = o.required("details")?;
    let details = keyed(v, &p, description_item)?;
    o.finish()?;
    Ok(Gdl2ResourceDescription {
        original_author,
        other_contributors,
        lifecycle_state,
        other_details,
        details,
    })
}

fn description_item(
    key: &str,
    value: &serde_json::Value,
    pointer: Pointer,
) -> Result<Gdl2ResourceDescriptionItem, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let id = o.required_string("id")?;
    equal_to_key(&id, key, o.pointer())?;
    let purpose = o.optional_string("purpose")?;
    let keywords = o.optional_strings("keywords")?;
    let use_ = o.optional_string("use")?;
    let misuse = o.optional_string("misuse")?;
    let copyright = o.optional_string("copyright")?;
    o.finish()?;
    Ok(Gdl2ResourceDescriptionItem {
        id,
        purpose,
        keywords,
        use_,
        misuse,
        copyright,
    })
}

fn translated_keywords(
    value: &serde_json::Value,
    pointer: Pointer,
) -> Result<TranslatedKeywords, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let language = o.required_string("language")?;
    let (v, p) = o.required("values")?;
    let values = strings(v, &p)?;
    o.finish()?;
    Ok(TranslatedKeywords { language, values })
}

fn translated_description(
    value: &serde_json::Value,
    pointer: Pointer,
) -> Result<TranslatedDescription, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let language = o.required_string("language")?;
    let value = o.required_string("value")?;
    o.finish()?;
    Ok(TranslatedDescription { language, value })
}

fn guideline_definition(
    value: &serde_json::Value,
    pointer: Pointer,
    objects: &BTreeMap<String, String>,
) -> Result<GuidelineDefinition, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let data_bindings = o
        .optional("data_bindings")
        .map(|(v, p)| keyed(v, &p, data_binding))
        .transpose()?;
    let pre_conditions = o
        .optional("pre_conditions")
        .map(|(v, p)| list(v, &p, |v, p| expression(v, &p, parse_condition)))
        .transpose()?;
    let rules = o
        .optional("rules")
        .map(|(v, p)| keyed(v, &p, rule))
        .transpose()?;
    let default_actions = o
        .optional("default_actions")
        .map(|(v, p)| list(v, &p, |v, p| expression(v, &p, parse_assignment)))
        .transpose()?;
    let templates = o
        .optional("templates")
        .map(|(v, p)| keyed(v, &p, |k, v, p| output_template(k, v, p, objects)))
        .transpose()?;
    o.finish()?;
    Ok(GuidelineDefinition {
        data_bindings,
        pre_conditions,
        rules,
        default_actions,
        templates,
        internal_variables: None,
    })
}

fn data_binding(
    key: &str,
    value: &serde_json::Value,
    pointer: Pointer,
) -> Result<DataBinding, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let id = o.optional_string("id")?;
    if let Some(id) = &id {
        equal_to_key(id, key, o.pointer())?;
    }
    let model_id = o.required_string("model_id")?;
    let template_id = o.optional_string("template_id")?;
    let elements = o
        .optional("elements")
        .map(|(v, p)| keyed(v, &p, element))
        .transpose()?;
    let predicates = o
        .optional("predicates")
        .map(|(v, p)| list(v, &p, |v, p| expression(v, &p, |t| parse_predicate(t, key))))
        .transpose()?;
    let r#type = o.required_string("type")?;
    o.finish()?;
    Ok(DataBinding {
        id,
        model_id,
        template_id,
        elements,
        predicates,
        r#type,
    })
}

fn element(
    key: &str,
    value: &serde_json::Value,
    pointer: Pointer,
) -> Result<Gdl2Element, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let id = o.required_string("id")?;
    equal_to_key(&id, key, o.pointer())?;
    let path = o.required_string("path")?;
    let data_type = o.optional_string("data_type")?;
    let allowed_values = o.optional_strings("allowed_values")?;
    let units = o.optional_strings("units")?;
    o.finish()?;
    Ok(Gdl2Element {
        id,
        path,
        data_type,
        allowed_values,
        units,
    })
}

fn rule(key: &str, value: &serde_json::Value, pointer: Pointer) -> Result<Rule, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let id = o.required_string("id")?;
    equal_to_key(&id, key, o.pointer())?;
    let description = o.optional_string("description")?;
    let when = o
        .optional("when")
        .map(|(v, p)| {
            list(v, &p, |v, p| {
                expression::<Assertion>(v, &p, parse_condition)
            })
        })
        .transpose()?;
    let then = o
        .optional("then")
        .map(|(v, p)| list(v, &p, |v, p| expression::<Statement>(v, &p, parse_action)))
        .transpose()?;
    let (v, p) = o.required("priority")?;
    let priority = integer(v, &p)?;
    o.finish()?;
    Ok(Rule {
        id,
        description,
        when,
        then,
        priority,
    })
}

fn output_template(
    key: &str,
    value: &serde_json::Value,
    pointer: Pointer,
    objects: &BTreeMap<String, String>,
) -> Result<OutputTemplate, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let id = o.required_string("id")?;
    equal_to_key(&id, key, o.pointer())?;
    let name = o.optional_string("name")?;
    let model_id = o.required_string("model_id")?;
    let template_id = o.optional_string("template_id")?;
    let (v, p) = o.required("object")?;
    if !v.is_object() {
        return Err(p.error(ReadErrorKind::NotAnObject));
    }
    let object = objects
        .get(key)
        .cloned()
        .ok_or_else(|| p.error(ReadErrorKind::MissingMember))?;
    o.finish()?;
    Ok(OutputTemplate {
        id,
        name,
        model_id,
        template_id,
        object,
    })
}

fn terminology(value: &serde_json::Value, pointer: Pointer) -> Result<Terminology, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let (v, p) = o.required("term_definitions")?;
    let term_definitions = keyed(v, &p, term_definitions)?;
    let term_bindings = o
        .optional("term_bindings")
        .map(|(v, p)| keyed(v, &p, term_binding))
        .transpose()?;
    o.finish()?;
    Ok(Terminology {
        term_definitions,
        term_bindings,
    })
}

fn term_definitions(
    key: &str,
    value: &serde_json::Value,
    pointer: Pointer,
) -> Result<TermDefinitions, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let id = o.required_string("id")?;
    equal_to_key(&id, key, o.pointer())?;
    let (v, p) = o.required("terms")?;
    let terms = keyed(v, &p, term)?;
    o.finish()?;
    Ok(TermDefinitions { id, terms })
}

fn term(key: &str, value: &serde_json::Value, pointer: Pointer) -> Result<Term, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let id = o.required_string("id")?;
    equal_to_key(&id, key, o.pointer())?;
    let text = o.required_string("text")?;
    let description = o.optional_string("description")?;
    let other_items = o
        .optional("other_items")
        .map(|(v, p)| string_map(v, &p))
        .transpose()?;
    o.finish()?;
    Ok(Term {
        id,
        text,
        description,
        other_items,
    })
}

fn term_binding(
    key: &str,
    value: &serde_json::Value,
    pointer: Pointer,
) -> Result<TermBinding, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let id = o.required_string("id")?;
    equal_to_key(&id, key, o.pointer())?;
    let bindings = o
        .optional("bindings")
        .map(|(v, p)| keyed(v, &p, term_binding_codes))
        .transpose()?;
    o.finish()?;
    Ok(TermBinding { id, bindings })
}

fn term_binding_codes(
    key: &str,
    value: &serde_json::Value,
    pointer: Pointer,
) -> Result<TermBindingCodes, ReadError> {
    let mut o = Object::new(value, pointer)?;
    let id = o.optional_string("id")?;
    if let Some(id) = &id {
        equal_to_key(id, key, o.pointer())?;
    }
    let codes = o.optional_strings("codes")?;
    let term_text = o.optional_string("termText")?;
    let uri = o.optional_string("uri")?;
    o.finish()?;
    Ok(TermBindingCodes {
        id,
        codes,
        term_text,
        uri,
    })
}
