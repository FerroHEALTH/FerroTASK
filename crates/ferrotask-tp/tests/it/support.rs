// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The worked example, edits of it, and the ports a load reaches.

#![expect(
    clippy::disallowed_types,
    reason = "a test edits the worked example's canonical JSON member by member"
)]

use std::collections::BTreeMap;
use std::sync::LazyLock;

use ferrotask_cds::trust::Keyring;
use ferrotask_engine::expression::proc::ProcExpressions;
use ferrotask_testkit::signer::Signer;
use ferrotask_tp::library::{Library, LoadError};
use ferrotask_tp::refusal::{Refusal, Rule};
use ferrotask_tp::source::ModuleSource;
use ferrotask_tp::template::Templates;
use openehr_cds::draft::cds_3_0::module::decision_module::DecisionModule;
use openehr_cds::draft::cds_3_0::module::module_kind::ModuleKind;
use serde_json::Value;

/// The publisher of the cases' published definitions, with a key made when
/// the suite runs.
pub(crate) static SIGNER: LazyLock<Signer> =
    LazyLock::new(|| Signer::new("org.example.hospital").expect("a signing key"));

/// The keys the cases trust: [`SIGNER`]'s alone.
pub(crate) static TRUST: LazyLock<Keyring> = LazyLock::new(|| SIGNER.keyring());

/// The PROC 2.0.0 draft's worked example.
pub(crate) const EXAMPLE: &[u8] =
    include_bytes!("../../../../conformance/tp-cases/bases/sepsis_screening.work_plan.json");

/// The CDS 3.0.0 draft's worked module the worked example calls.
const SCREEN_MODULE: &[u8] =
    include_bytes!("../../../../docs/drafts/cds/examples/sepsis_screen.module.json");

/// The CDS 3.0.0 draft's other worked module, whose required inputs no data
/// requirement fills.
const CHA2DS2_MODULE: &[u8] =
    include_bytes!("../../../../docs/drafts/cds/examples/cha2ds2_vasc.module.json");

/// The id the worked example's decision call names.
pub(crate) const SCREEN: &str = "org.example::sepsis_screen.v1.2.0";

/// A decision module set keyed by the ids a case loads.
#[derive(Debug, Default)]
pub(crate) struct Modules(BTreeMap<String, DecisionModule>);

impl Modules {
    /// The set the worked example needs: its screening module.
    pub(crate) fn example() -> Self {
        let mut modules = Self::default();
        modules.add(SCREEN, ModuleKind::Decision);
        modules
    }

    /// Loads the screening module under `id` with `kind`.
    pub(crate) fn add(&mut self, id: &str, kind: ModuleKind) {
        self.add_json(id, kind, Self::source("sepsis_screen"));
    }

    /// Returns the JSON form of the worked module `name`.
    pub(crate) fn source(name: &str) -> Value {
        let bytes = match name {
            "cha2ds2_vasc" => CHA2DS2_MODULE,
            _ => SCREEN_MODULE,
        };
        serde_json::from_slice(bytes).expect("the CDS example reads")
    }

    /// Loads `module` under `id` with `kind`.
    pub(crate) fn add_json(&mut self, id: &str, kind: ModuleKind, module: Value) {
        let mut module: DecisionModule =
            serde_json::from_value(module).expect("the CDS module reads");
        module.kind = kind;
        self.0.insert(id.to_owned(), module);
    }
}

impl ModuleSource for Modules {
    fn module(&self, id: &str) -> Option<&DecisionModule> {
        self.0.get(id)
    }
}

/// The worked example as JSON, to edit.
pub(crate) fn example() -> Value {
    serde_json::from_slice(EXAMPLE).expect("the example is JSON")
}

/// The member at the JSON pointer `pointer`.
pub(crate) fn at<'v>(value: &'v mut Value, pointer: &str) -> &'v mut Value {
    value
        .pointer_mut(pointer)
        .unwrap_or_else(|| panic!("the example has {pointer}"))
}

/// Validates `document` in `library` with `modules`, trusting `trust`.
pub(crate) fn validate_in(
    library: &Library,
    trust: &Keyring,
    modules: &Modules,
    document: &Value,
) -> Result<(), LoadError> {
    let bytes = serde_json::to_vec(document).expect("writes");
    library
        .validate(
            &bytes,
            modules,
            &ProcExpressions,
            &Templates::default(),
            trust,
        )
        .map(|_| ())
}

/// Validates `document` with the example's modules and no other definition.
pub(crate) fn validate(document: &Value) -> Result<(), LoadError> {
    validate_in(&Library::default(), &TRUST, &Modules::example(), document)
}

/// The refusals of `document`, which must be refused.
pub(crate) fn refusals(document: &Value) -> Vec<Refusal> {
    match validate(document) {
        Err(LoadError::Refused(refusals)) => refusals,
        other => panic!("expected refusals, got {other:?}"),
    }
}

/// Asserts that `document` is refused with exactly one refusal of `rule`,
/// at `path`, naming `invariant` when one is given.
pub(crate) fn assert_refused(document: &Value, rule: Rule, path: &str, invariant: Option<&str>) {
    let found = refusals(document);
    assert_eq!(found.len(), 1, "one refusal: {found:#?}");
    let refusal = &found[0];
    assert_eq!(refusal.rule(), rule, "the rule: {refusal}");
    assert_eq!(refusal.path, path, "the path: {refusal}");
    assert_eq!(refusal.invariant(), invariant, "the invariant: {refusal}");
}

/// Publishes `document` as an author's publishing step does: the state
/// `published`, the identifier without its version modifier, and an
/// `authentication` with the digest of its canonical form, a signature and
/// an approval of that digest (PROC 2.0.0 draft, "Approval and
/// publication"), signed by [`SIGNER`], whom [`library`] trusts.
pub(crate) fn publish(document: &mut Value) -> Result<(), String> {
    document["description"]["lifecycle_state"] = "published".into();
    let id = document["definition_id"]["value"]
        .as_str()
        .ok_or("the definition has no identifier")?;
    let version = id.rfind(".v").ok_or("the identifier names no version")?;
    let released = id
        .get(version..)
        .and_then(|tail| tail.find('-'))
        .and_then(|dash| id.get(..version + dash))
        .unwrap_or(id)
        .to_owned();
    document["definition_id"]["value"] = released.into();
    SIGNER.publish(document).map_err(|e| e.to_string())
}

/// The worked plan, published as [`publish`] does.
pub(crate) fn published() -> Value {
    let mut document = example();
    publish(&mut document).expect("the worked plan publishes");
    document
}

/// The engine moves of `document` with the example's modules and no other
/// definition, as the loader derives them.
pub(crate) fn moves(document: &Value) -> Vec<ferrotask_operator_api::artefact::Move> {
    moves_in(&Library::default(), document)
}

/// The engine moves of `document` with the example's modules and the
/// definitions of `library`, as the loader derives them.
pub(crate) fn moves_in(
    library: &Library,
    document: &Value,
) -> Vec<ferrotask_operator_api::artefact::Move> {
    let bytes = serde_json::to_vec(document).expect("writes");
    let definition = ferrotask_tp::read::read(&bytes).expect("the definition reads");
    ferrotask_tp::rules::moves(
        &definition,
        ferrotask_tp::rules::Ports {
            definitions: library,
            modules: &Modules::example(),
            expressions: &ProcExpressions,
            signatures: &*TRUST,
        },
    )
}
