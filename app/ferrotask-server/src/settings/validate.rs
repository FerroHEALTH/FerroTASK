// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Validation before storage: types first, then ranges and
//! cross-references, every failing field path at once
//! (`docs/architecture.md` section 25.11). No specification governs this:
//! our own design.

use std::collections::{BTreeMap, BTreeSet};

use ferrotask_engine::system_call::{BuiltIn, Operation, SystemCatalogue};
use ferrotask_engine::terminology::mapping::{
    MappingError, PrefixFault, SystemEntry, SystemMapping,
};

use crate::settings::schema::{
    Cdr, CdsClient, Groups, Journal, Limits, Locale, Retention, Roles, System, THREE_YEARS_DAYS,
    Terminology,
};
use crate::settings::{Group, GroupValue};

/// One failing field: its path in the group's value and the rule it
/// breaks. Never the value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{path} must be {rule}")]
pub struct FieldError {
    /// The path, such as `cds_clients[0].iss`.
    pub path: String,
    /// The rule the value breaks.
    pub rule: &'static str,
}

/// A value the schema refuses, with every failing field.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the {group} settings are refused at {}", .errors.iter().map(|e| e.path.as_str()).collect::<Vec<_>>().join(", "))]
pub struct Invalid {
    /// The group.
    pub group: Group,
    /// Every failing field.
    pub errors: Vec<FieldError>,
}

/// What a value is checked against besides itself.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// The bootstrap administrator claim, which no runtime role may share.
    pub administrator_claim: &'a str,
    /// Whether the CDR declares that it binds a system caller by every
    /// restriction (section 11.3), which `unattended_clinical` needs.
    pub cdr_binds_system_caller: bool,
}

/// Reads `json` as the value of `group` and validates it.
///
/// # Errors
///
/// Returns [`Invalid`] with the path of a type error, or with every field
/// a range or cross-reference check refuses.
pub fn parse(group: Group, json: &str, context: &Context<'_>) -> Result<GroupValue, Invalid> {
    let value = typed(group, json).map_err(|error| Invalid {
        group,
        errors: vec![error],
    })?;
    validate(&value, context)?;
    Ok(value)
}

/// Reads `json` as a `T`, naming the path of the first field that does not
/// read.
fn read<T: serde::de::DeserializeOwned>(json: &str) -> Result<T, FieldError> {
    let mut deserializer = serde_json::Deserializer::from_str(json);
    serde_path_to_error::deserialize(&mut deserializer).map_err(|error| FieldError {
        path: error.path().to_string(),
        rule: "the field has the wrong type, is unknown or is missing",
    })
}

/// Reads `json` as the typed value of `group`, with no range check.
///
/// # Errors
///
/// Returns the [`FieldError`] of the first field that does not read.
pub fn typed(group: Group, json: &str) -> Result<GroupValue, FieldError> {
    Ok(match group {
        Group::Terminology => GroupValue::Terminology(read(json)?),
        Group::DecisionRecord => GroupValue::DecisionRecord(read(json)?),
        Group::Automation => GroupValue::Automation(read(json)?),
        Group::Retention => GroupValue::Retention(read(json)?),
        Group::Journal => GroupValue::Journal(read(json)?),
        Group::CdsClients => GroupValue::CdsClients(read(json)?),
        Group::Cdr => GroupValue::Cdr(read(json)?),
        Group::Systems => GroupValue::Systems(read(json)?),
        Group::Limits => GroupValue::Limits(read(json)?),
        Group::Locale => GroupValue::Locale(read(json)?),
        Group::Roles => GroupValue::Roles(read(json)?),
    })
}

/// Reads `json` as the `retention` group and validates it; the group's
/// checks read nothing beside the value, so the retention role needs no
/// [`Context`].
///
/// # Errors
///
/// Returns [`Invalid`] with the path of a type error, or with every field
/// the checks refuse.
pub fn retention_value(json: &str) -> Result<Retention, Invalid> {
    let invalid = |errors| Invalid {
        group: Group::Retention,
        errors,
    };
    let value: Retention = read(json).map_err(|error| invalid(vec![error]))?;
    let mut errors = Vec::new();
    retention(&value, &mut |path, rule| {
        errors.push(FieldError { path, rule });
    });
    if errors.is_empty() {
        Ok(value)
    } else {
        Err(invalid(errors))
    }
}

/// Checks the ranges and cross-references of a typed value.
///
/// # Errors
///
/// Returns [`Invalid`] with every failing field.
pub fn validate(value: &GroupValue, context: &Context<'_>) -> Result<(), Invalid> {
    let mut errors = Vec::new();
    let mut fail = |path: String, rule: &'static str| errors.push(FieldError { path, rule });
    match value {
        GroupValue::Terminology(v) => terminology(v, &mut fail),
        GroupValue::DecisionRecord(_) => {}
        GroupValue::Automation(v) => {
            if v.unattended_clinical && !context.cdr_binds_system_caller {
                fail(
                    "unattended_clinical".to_owned(),
                    "the CDR does not declare that it binds a system caller by every restriction",
                );
            }
        }
        GroupValue::Retention(v) => retention(v, &mut fail),
        GroupValue::Journal(Journal {
            publish_interval_seconds,
            segment_interval_months,
        }) => {
            if !(1..=3600).contains(publish_interval_seconds) {
                fail(
                    "publish_interval_seconds".to_owned(),
                    "between 1 and 3600 seconds",
                );
            }
            if !(1..=12).contains(segment_interval_months) {
                fail(
                    "segment_interval_months".to_owned(),
                    "between 1 and 12 months",
                );
            }
        }
        GroupValue::CdsClients(v) => cds_clients(v, &mut fail),
        GroupValue::Cdr(v) => cdr(v, &mut fail),
        GroupValue::Systems(v) => systems(v, &mut fail),
        GroupValue::Limits(Limits {
            per_cds_client,
            per_api_client,
        }) => {
            for (path, n) in [
                ("per_cds_client", per_cds_client),
                ("per_api_client", per_api_client),
            ] {
                if *n == 0 {
                    fail(path.to_owned(), "at least 1");
                }
            }
        }
        GroupValue::Locale(v) => locale(v, &mut fail),
        GroupValue::Roles(v) => roles(v, context, &mut fail),
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(Invalid {
            group: value.group(),
            errors,
        })
    }
}

/// Validates every group of a settings document, for an offline check.
///
/// # Errors
///
/// Returns every [`Invalid`] group.
pub fn validate_all(groups: &Groups, context: &Context<'_>) -> Result<(), Vec<Invalid>> {
    let refused: Vec<Invalid> = GroupValue::all(groups)
        .iter()
        .filter_map(|value| validate(value, context).err())
        .collect();
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused)
    }
}

/// Returns the engine mapping a `terminology` value resolves to.
///
/// # Errors
///
/// Returns the engine's [`MappingError`].
pub fn mapping(value: &Terminology) -> Result<SystemMapping, MappingError> {
    let entries: BTreeMap<String, SystemEntry> = value
        .systems
        .iter()
        .map(|entry| {
            let system = entry
                .code_prefixes
                .iter()
                .fold(SystemEntry::new(entry.uri.clone()), |system, prefix| {
                    system.with_code_prefix(prefix.clone())
                });
            (entry.id.clone(), system)
        })
        .collect();
    SystemMapping::deployed(value.version.as_deref(), entries)
}

/// Returns the catalogue of the operations a validated `systems` value
/// declares, which a `SYSTEM_CALL` is checked against at load.
#[must_use]
pub fn catalogue(value: &[System]) -> SystemCatalogue {
    SystemCatalogue::new(
        value
            .iter()
            .map(|system| (system.name.as_str(), system.operations.as_slice())),
    )
}

fn terminology(value: &Terminology, fail: &mut impl FnMut(String, &'static str)) {
    if let Some(server) = &value.server {
        if !is_https(&server.url) {
            fail("server.url".to_owned(), "an https URL");
        }
        if server.fhir_version != "R4" {
            fail(
                "server.fhir_version".to_owned(),
                "R4, the release FerroTASK speaks",
            );
        }
    }
    let mut seen = BTreeSet::new();
    for (index, entry) in value.systems.iter().enumerate() {
        if entry.id.is_empty() {
            fail(format!("systems[{index}].id"), "a terminology id");
        } else if !seen.insert(entry.id.as_str()) {
            fail(
                format!("systems[{index}].id"),
                "a terminology id spelled once",
            );
        }
        if entry.uri.is_empty() {
            fail(format!("systems[{index}].uri"), "a system URI");
        }
    }
    let Err(error) = mapping(value) else {
        return;
    };
    let prefix_path = |id: &str, index: usize| {
        value
            .systems
            .iter()
            .position(|entry| entry.id == id)
            .map_or_else(
                || "systems".to_owned(),
                |entry| format!("systems[{entry}].code_prefixes[{index}]"),
            )
    };
    match error {
        MappingError::Unversioned => fail(
            "version".to_owned(),
            "a mapping with entries names its own version, and a version needs an entry",
        ),
        MappingError::ShippedVersion => {
            fail(
                "version".to_owned(),
                "a changed mapping cannot carry the shipped version",
            );
        }
        MappingError::Local => fail(
            "systems".to_owned(),
            "local names the artefact's own terminology and is not mapped",
        ),
        MappingError::CodePrefix { id, index, fault } => fail(
            prefix_path(&id, index),
            match fault {
                PrefixFault::Empty => "a non-empty code URI prefix",
                PrefixFault::NotUri => "an absolute http, https or urn URI",
                PrefixFault::CoversSystem => "a code URI prefix the system URI does not start with",
                PrefixFault::ValueSetForm => "a code URI prefix that is not a value set URI form",
            },
        ),
        MappingError::CodePrefixOverlap { id, index, .. } => fail(
            prefix_path(&id, index),
            "a code URI prefix that overlaps no prefix of another system",
        ),
        // The `systems[i].uri` check above names this field.
        MappingError::EmptyUri { .. } => {}
    }
}

fn retention(value: &Retention, fail: &mut impl FnMut(String, &'static str)) {
    if value.floor_days == 0 {
        fail("floor_days".to_owned(), "at least 1 day");
    }
    if value.floor_days < THREE_YEARS_DAYS
        && value.floor_assessment.as_deref().is_none_or(str::is_empty)
    {
        fail(
            "floor_assessment".to_owned(),
            "a floor under three years records the controller's Art 5(1)(e) assessment",
        );
    }
    if value.backup_horizon_days == 0 {
        fail("backup_horizon_days".to_owned(), "at least 1 day");
    }
    let period = |path: String, days: u32, fail: &mut dyn FnMut(String, &'static str)| {
        if days < value.floor_days {
            fail(path.clone(), "at or above the floor");
        }
        // NOTE: docs/architecture.md section 8.5; a period under the backup horizon would delete history a restore still brings back.
        if days < value.backup_horizon_days {
            fail(path, "at or above the backup horizon");
        }
    };
    period("default_days".to_owned(), value.default_days, fail);
    let mut seen = BTreeSet::new();
    for (index, entry) in value.periods.iter().enumerate() {
        if entry.table_group.is_none()
            && entry.artefact_kind.is_none()
            && entry.data_category.is_none()
        {
            fail(
                format!("periods[{index}]"),
                "a table group, artefact kind or data category",
            );
        }
        if entry.data_category.as_deref().is_some_and(str::is_empty) {
            fail(format!("periods[{index}].data_category"), "a data category");
        }
        if !seen.insert((
            entry.table_group,
            entry.artefact_kind,
            entry.data_category.as_deref(),
        )) {
            fail(format!("periods[{index}]"), "a scope no other period names");
        }
        period(format!("periods[{index}].days"), entry.days, fail);
    }
}

fn cds_clients(value: &[CdsClient], fail: &mut impl FnMut(String, &'static str)) {
    let mut seen = BTreeSet::new();
    for (index, client) in value.iter().enumerate() {
        if !is_https(&client.iss) {
            fail(format!("[{index}].iss"), "an https URL");
        } else if !seen.insert(client.iss.as_str()) {
            fail(format!("[{index}].iss"), "each client once");
        }
        for (k, jku) in client.jku.iter().enumerate() {
            if !is_https(jku) {
                fail(format!("[{index}].jku[{k}]"), "an https URL");
            }
        }
        if client.clock_tolerance_seconds > 300 {
            fail(
                format!("[{index}].clock_tolerance_seconds"),
                "at most 300 seconds",
            );
        }
        if client
            .language
            .as_deref()
            .is_some_and(|tag| !is_language_tag(tag))
        {
            fail(format!("[{index}].language"), "a BCP 47 language tag");
        }
    }
}

fn cdr(value: &Cdr, fail: &mut impl FnMut(String, &'static str)) {
    if value.base_url.as_deref().is_some_and(|url| !is_https(url)) {
        fail("base_url".to_owned(), "an https URL");
    }
    for (path, n) in [
        (
            "capability_interval_seconds",
            value.capability_interval_seconds,
        ),
        ("poll_interval_seconds", value.poll_interval_seconds),
        ("poll_in_flight", value.poll_in_flight),
        (
            "commit_retry_initial_seconds",
            value.commit_retry_initial_seconds,
        ),
        ("commit_retry_cap_seconds", value.commit_retry_cap_seconds),
        ("commit_attempts", value.commit_attempts),
    ] {
        if n == 0 {
            fail(path.to_owned(), "at least 1");
        }
    }
    if value.commit_retry_cap_seconds < value.commit_retry_initial_seconds {
        fail(
            "commit_retry_cap_seconds".to_owned(),
            "at least commit_retry_initial_seconds",
        );
    }
    // NOTE: RFC 6749 §3.3; an onward grant never asks for offline_access (RFC 8693 §2.2.1, no refresh token).
    for (index, scope) in value.scope_ceiling.iter().enumerate() {
        if !ferrohealth_smart::scope::is_scope_token(scope) || scope == "offline_access" {
            fail(
                format!("scope_ceiling[{index}]"),
                "an RFC 6749 scope token other than offline_access",
            );
        }
    }
    // NOTE: FerroEHR book, "Naming the readers": a reader name matches
    // ^[a-z][a-z0-9-]{0,62}$.
    if value
        .change_feed_reader
        .as_deref()
        .is_some_and(|reader| ferrotask_cdr::feed::Reader::new(reader).is_err())
    {
        fail(
            "change_feed_reader".to_owned(),
            "a reader name matching ^[a-z][a-z0-9-]{0,62}$",
        );
    }
}

fn systems(value: &[System], fail: &mut impl FnMut(String, &'static str)) {
    let mut seen = BTreeSet::new();
    for (index, system) in value.iter().enumerate() {
        if system.name.is_empty() {
            fail(format!("[{index}].name"), "a name");
        } else if BuiltIn::named(&system.name).is_some() {
            fail(format!("[{index}].name"), "a name no built-in system has");
        } else if !seen.insert(system.name.as_str()) {
            fail(format!("[{index}].name"), "each system once");
        }
        if !is_https(&system.endpoint) {
            fail(format!("[{index}].endpoint"), "an https URL");
        }
        operations(&system.operations, &format!("[{index}]"), fail);
    }
}

fn operations(value: &[Operation], at: &str, fail: &mut impl FnMut(String, &'static str)) {
    let mut seen = BTreeSet::new();
    for (index, operation) in value.iter().enumerate() {
        let at = format!("{at}.operations[{index}]");
        if operation.name.is_empty() {
            fail(format!("{at}.name"), "a name");
        } else if !seen.insert(operation.name.as_str()) {
            fail(format!("{at}.name"), "each operation of a system once");
        }
        let mut parameters = BTreeSet::new();
        for (index, parameter) in operation.parameters.iter().enumerate() {
            if parameter.name.is_empty() {
                fail(format!("{at}.parameters[{index}].name"), "a name");
            } else if !parameters.insert(parameter.name.as_str()) {
                fail(
                    format!("{at}.parameters[{index}].name"),
                    "each parameter of an operation once",
                );
            }
        }
    }
}

fn locale(value: &Locale, fail: &mut impl FnMut(String, &'static str)) {
    if value
        .default_language
        .as_deref()
        .is_some_and(|tag| !is_language_tag(tag))
    {
        fail("default_language".to_owned(), "a BCP 47 language tag");
    }
    if value
        .time_zone
        .as_deref()
        .is_some_and(|zone| jiff::tz::TimeZone::get(zone).is_err())
    {
        fail(
            "time_zone".to_owned(),
            "an IANA time zone of the pinned tz database",
        );
    }
}

fn roles(value: &Roles, context: &Context<'_>, fail: &mut impl FnMut(String, &'static str)) {
    let mut claims: BTreeMap<&str, &str> =
        BTreeMap::from([(context.administrator_claim, "administrator")]);
    for (path, claim) in [
        ("clinical_approver", &value.clinical_approver),
        ("privacy_officer", &value.privacy_officer),
        ("operator", &value.operator),
        ("reviewer", &value.reviewer),
    ] {
        let Some(claim) = claim.as_deref() else {
            continue;
        };
        if claim.is_empty() {
            fail(path.to_owned(), "a role claim");
        } else if claims.insert(claim, path).is_some() {
            fail(path.to_owned(), "a role claim no other role shares");
        }
    }
    for (index, author) in value.authors.iter().enumerate() {
        if author.is_empty() {
            fail(format!("authors[{index}]"), "a subject");
        }
    }
}

/// Returns whether `url` is an absolute `https` URL with a host.
fn is_https(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| url.scheme() == "https" && url.host().is_some())
}

/// Returns whether `tag` is a well-formed BCP 47 language tag.
fn is_language_tag(tag: &str) -> bool {
    oxilangtag::LanguageTag::parse(tag).is_ok()
}
