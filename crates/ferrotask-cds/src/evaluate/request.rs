// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Admitting an `EVALUATION_REQUEST`.
//!
//! CDS 3.0.0 draft master02, "Execution model", step 1, with the refusals
//! of master13, "Request refusals": the instant and zone, every supplied
//! input and parameter read by its declared type, the effective period and
//! the clinical use. `R-MODULE` is the caller's, which looks the module up.

use std::collections::BTreeMap;

use ferrotask_engine::expression::types::parse_type;
use jiff::ZonedDateTime;
use jiff::tz::TimeZone;
use openehr_cds::draft::cds_3_0::result::evaluation_request::EvaluationRequest;
use openehr_cds::draft::cds_3_0::result::named_value::NamedValue;
use openehr_lang::v1_1::el::ast::{ExprKind, parse_expression};
use openehr_lang::v1_1::el::types::ElType;
use openehr_lang::v1_1::el::value::ElValue;

use crate::check::expr::values::{Accepted, accepts, meets_constraint};
use crate::check::items;
use crate::evaluate::expr::literal_value;
use crate::evaluate::terminology::{Code, code};
use crate::evaluate::time;
use crate::evaluate::value::{State, canonical, from_canonical, rm_class, rm_object};
use crate::set::LoadedModule;
use ferrotask_operator_api::lifecycle::LifecycleState;

/// A request refusal of master13 the engine decides.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RequestRefusal {
    /// `R-INSTANT`: the instant has no offset, or its offset differs from
    /// the zone's at that instant.
    #[error("R-INSTANT: the instant has no offset, or not the zone's")]
    Instant,
    /// `R-ZONE`: the zone is no IANA time zone name.
    #[error("R-ZONE: the time zone is no IANA name")]
    Zone,
    /// `R-INPUT`: an undeclared input, or a value not of its type.
    #[error("R-INPUT: the input `{name}` is undeclared or not of its type")]
    Input {
        /// The input's name.
        name: String,
    },
    /// `R-PARAMETER`: an undeclared parameter, or a value that fails its
    /// type or constraint.
    #[error("R-PARAMETER: the parameter `{name}` is undeclared or refused")]
    Parameter {
        /// The parameter's name.
        name: String,
    },
    /// `R-EFFECTIVE`: the date of the instant lies outside the effective
    /// period.
    #[error("R-EFFECTIVE: the instant lies outside the effective period")]
    Effective,
    /// `R-NOT-CLINICAL`: a clinical request for a module not released for
    /// clinical use.
    #[error("R-NOT-CLINICAL: the module is not for clinical use")]
    NotClinical,
}

impl RequestRefusal {
    /// Returns the refusal code of master13.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Instant => "R-INSTANT",
            Self::Zone => "R-ZONE",
            Self::Input { .. } => "R-INPUT",
            Self::Parameter { .. } => "R-PARAMETER",
            Self::Effective => "R-EFFECTIVE",
            Self::NotClinical => "R-NOT-CLINICAL",
        }
    }
}

/// An admitted request: what the evaluation reads of it.
#[derive(Clone)]
pub struct Admitted {
    pub(crate) request: EvaluationRequest,
    pub(crate) now: ZonedDateTime,
    pub(crate) inputs: BTreeMap<String, State>,
    pub(crate) parameters: BTreeMap<String, ElValue>,
    pub(crate) in_force: Vec<NamedValue>,
}

impl std::fmt::Debug for Admitted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Admitted")
            .field(
                "module",
                &self.request.module.as_ref().map(|module| &module.value),
            )
            .field("inputs", &self.inputs.len())
            .finish_non_exhaustive()
    }
}

/// Admits `request` for `module` with the deployment's parameter values
/// `deployed`, which the request's own parameters override.
///
/// # Errors
///
/// Returns the first [`RequestRefusal`] in master13's order.
pub fn admit(
    module: &LoadedModule,
    request: EvaluationRequest,
    deployed: &BTreeMap<String, String>,
) -> Result<Admitted, RequestRefusal> {
    let zone = TimeZone::get(&request.time_zone).map_err(|_unread| RequestRefusal::Zone)?;
    let now = instant(&request.instant.value, &zone).ok_or(RequestRefusal::Instant)?;
    let definition = module.module();
    let mut inputs = BTreeMap::new();
    for supplied in items(&request.inputs) {
        let declared = items(&definition.inputs)
            .iter()
            .find(|input| input.name == supplied.name)
            .ok_or_else(|| RequestRefusal::Input {
                name: supplied.name.clone(),
            })?;
        let value = json_value(module, &declared.r#type, &supplied.value).ok_or_else(|| {
            RequestRefusal::Input {
                name: supplied.name.clone(),
            }
        })?;
        inputs.insert(supplied.name.clone(), State::Present(value));
    }
    let mut in_force = Vec::new();
    let mut parameters = BTreeMap::new();
    for supplied in items(&request.parameters) {
        if !items(&definition.parameters)
            .iter()
            .any(|p| p.name == supplied.name)
        {
            return Err(RequestRefusal::Parameter {
                name: supplied.name.clone(),
            });
        }
    }
    for parameter in items(&definition.parameters) {
        let refused = || RequestRefusal::Parameter {
            name: parameter.name.clone(),
        };
        let supplied = items(&request.parameters)
            .iter()
            .find(|p| p.name == parameter.name);
        let value = if let Some(supplied) = supplied {
            let value =
                json_value(module, &parameter.r#type, &supplied.value).ok_or_else(refused)?;
            if !meets_constraint(parameter, Some(value.clone())) {
                return Err(refused());
            }
            value
        } else {
            let text = deployed
                .get(&parameter.name)
                .unwrap_or(&parameter.default_value);
            if accepts(parameter, text) != Accepted::Yes {
                return Err(refused());
            }
            read_value(module, &parameter.r#type, text).ok_or_else(refused)?
        };
        let written = canonical(definition, &value, None).ok_or_else(refused)?;
        parameters.insert(parameter.name.clone(), value);
        in_force.push(NamedValue {
            name: parameter.name.clone(),
            value: written,
        });
    }
    if let Some(lifecycle) = definition.lifecycle.as_deref() {
        let today = now.date();
        let day = |d: &openehr_base::v1_3::foundation_types::time::iso8601_date::Iso8601Date| {
            d.value.parse::<jiff::civil::Date>().ok()
        };
        // NOTE: CDS 3.0.0 draft master03, LIFECYCLE_RECORD: both bounds are dates the content is valid on.
        let above = lifecycle
            .effective_from
            .as_deref()
            .is_none_or(|from| day(from).is_some_and(|from| today >= from));
        let below = lifecycle
            .effective_to
            .as_deref()
            .is_none_or(|to| day(to).is_some_and(|to| today <= to));
        if !(above && below) {
            return Err(RequestRefusal::Effective);
        }
    }
    let experimental = definition
        .lifecycle
        .as_ref()
        .is_some_and(|l| l.experimental);
    let unreleased = matches!(
        module.state(),
        LifecycleState::Development | LifecycleState::ReleaseCandidate
    );
    if request.clinical_use && (unreleased || experimental) {
        return Err(RequestRefusal::NotClinical);
    }
    Ok(Admitted {
        request,
        now,
        inputs,
        parameters,
        in_force,
    })
}

/// Reads the instant with its offset, which must be the zone's offset at
/// that instant (master05, "The time model").
fn instant(text: &str, zone: &TimeZone) -> Option<ZonedDateTime> {
    let offset = time::written_offset(text)?;
    let at: jiff::Timestamp = text.parse().ok()?;
    (zone.to_offset(at) == offset).then(|| at.to_zoned_datetime(zone.clone()))
}

/// Reads a `NAMED_VALUE.value`, canonical JSON (master10), as a value of
/// the declared type.
#[expect(
    clippy::disallowed_types,
    reason = "a NAMED_VALUE holds its value as canonical JSON (master10), the seam of the generated model"
)]
pub(crate) fn json_value(
    module: &LoadedModule,
    declared: &str,
    json: &serde_json::Value,
) -> Option<ElValue> {
    let ty = parse_type(declared).ok()?;
    let value = from_canonical(json, &ty)?;
    match ty {
        ElType::Model(_) => Some(value),
        _ => fits(module, &value, &ty).then_some(value),
    }
}

/// Reads a parameter's default or deployed value, an EL literal, or the
/// canonical JSON of an RM data value, as a value of the declared type.
pub(crate) fn read_value(module: &LoadedModule, declared: &str, text: &str) -> Option<ElValue> {
    let ty = parse_type(declared).ok()?;
    if let ElType::Model(class) = &ty {
        let json = serde_json::from_str(text).ok()?;
        let value = rm_object(&json)?;
        return openehr_rm::v1_2::model::is_a(rm_class(&value)?, class).then_some(value);
    }
    let expr = parse_expression(text).ok()?;
    let value = match &expr.kind {
        ExprKind::Literal(literal) => literal_value(literal),
        ExprKind::Structure(openehr_lang::v1_1::el::ElPrimitive::List(items)) => {
            ElValue::List(items.iter().map(literal_value).collect())
        }
        _ => return None,
    };
    fits(module, &value, &ty).then_some(value)
}

/// Whether a literal value is of the declared type.
fn fits(module: &LoadedModule, value: &ElValue, ty: &ElType) -> bool {
    match (ty, value) {
        (ElType::Boolean, ElValue::Boolean(_))
        | (ElType::Integer, ElValue::Integer(_))
        | (ElType::Integer64, ElValue::Integer(_) | ElValue::Integer64(_))
        | (
            ElType::Real | ElType::Double,
            ElValue::Integer(_) | ElValue::Integer64(_) | ElValue::Double(_),
        )
        | (ElType::String, ElValue::String(_))
        | (ElType::Duration, ElValue::Duration(_)) => true,
        (ElType::Date, ElValue::Date(text)) => time::date(text).is_some(),
        (ElType::DateTime, ElValue::DateTime(text)) => time::date_time(text).is_some(),
        (ElType::TerminologyCode, ElValue::TerminologyCode(_) | ElValue::Object(_)) => {
            matches!(code(module.module(), value), Some(Code::Coded(_)))
        }
        (ElType::List(item), ElValue::List(items)) => items.iter().all(|v| fits(module, v, item)),
        _ => false,
    }
}
