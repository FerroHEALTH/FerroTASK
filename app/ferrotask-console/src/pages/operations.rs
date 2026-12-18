// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The pages over the operator API's reads that show no instance.
//!
//! They draw (`docs/architecture.md` section 12) the deployments with the
//! automation policy in force, the acceptance and override rates per
//! artefact (section 10.5) and the audit of operator actions; the queues
//! are [`crate::pages::queues`].
//!
//! Each needs `admin-operator.r` and the operator role, which the server
//! checks on the operator's own token. No specification governs the
//! console's pages: our own design.

use axum::extract::Form;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::query::SIZE_KEY;
use ferrohealth_ui::table::model::Paging;
use ferrohealth_ui::table::view::{Body, Column, DataTable, Shape, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::{ActionGroup, action_button};
use ferrohealth_ui::view::action_menu::{Act, Action};
use ferrohealth_ui::view::button::{Variant, link_button};
use ferrohealth_ui::view::chart::proportion;
use ferrohealth_ui::view::dialog::{ConfirmForm, Confirmation, Stakes, confirm_dialog};
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::refusal::issue_list;
use ferrohealth_ui::view::state::{Mark, state};
use ferrohealth_ui::view::surface::{
    Container, Header, SectionHead, definitions, or_none, page_heading, panel_section,
};
use ferrohealth_ui::view::tabs::{Tab, binder};
use ferrohealth_ui::view::toast::Flash;
use ferrotask_operator_api::governance::{ArtefactRate, DeploymentSummary, OperatorAction};
use ferrotask_operator_api::settings::change::Current;
use ferrotask_operator_api::settings::schema::Automation;
use ferrotask_operator_api::settings::{Group, GroupValue, typed};
use ferrotask_operator_api::sort::{ActionKey, DeploymentKey, RateKey};
use http::StatusCode;

use crate::app::{Drawn, framed_page};
use crate::client::{CallError, Proposed, Violation};
use crate::locale::messages::Msg;
use crate::locale::{tr, tr_with};
use crate::pages::artefacts::kind_name;
use crate::pages::settings::refused_fields;
use crate::pages::{Done, Paged, done, flash, hidden, offset_pager, refused, submit};
use crate::paths::{AUDIT, AUTOMATION_SWITCH, DEPLOYMENTS, Page, RATES};
use crate::server::visit::Visit;

/// A page of the operations sub-navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    /// The work queues.
    Queues,
    /// The deployments and the automation policy.
    Deployments,
    /// The halts.
    Halts,
    /// The acceptance and override rates.
    Rates,
    /// The audit of operator actions.
    Audit,
}

impl Operation {
    /// Every page of the sub-navigation, in its order.
    const ALL: [Self; 5] = [
        Self::Queues,
        Self::Deployments,
        Self::Halts,
        Self::Rates,
        Self::Audit,
    ];

    /// The console's page.
    const fn page(self) -> Page {
        match self {
            Self::Queues => Page::Queues,
            Self::Deployments => Page::Deployments,
            Self::Halts => Page::Halts,
            Self::Rates => Page::Rates,
            Self::Audit => Page::Audit,
        }
    }

    /// The page's title and its tab's words.
    const fn title(self) -> Msg {
        match self {
            Self::Queues => Msg::Queues,
            Self::Deployments => Msg::Deployments,
            Self::Halts => Msg::Halts,
            Self::Rates => Msg::Rates,
            Self::Audit => Msg::Audit,
        }
    }
}

/// The operations page `current`: its heading with the line `lead` and the
/// page's `actions`, then the operations sub-navigation, the page's own tab
/// marked `aria-current`, joined to the panel of `sections`, each a
/// [`panel_section`].
pub(super) fn operations_sheet(
    locale: &Locale,
    current: Operation,
    (lead, actions): (String, ActionGroup),
    sections: Vec<Html>,
) -> Html {
    let heading = page_heading(
        locale,
        Header {
            title: tr(locale, current.title()).into(),
            subtitle: Some(lead.into()),
            ..Header::default()
        },
        actions,
    );
    let tabs = Operation::ALL
        .iter()
        .map(|operation| {
            let route = operation.page().route();
            Tab::new(route, route, tr(locale, operation.title()))
        })
        .collect();
    stack_at(
        Gap::Loose,
        heading.then(binder(
            locale,
            tr(locale, Msg::OperationsNavigation),
            tabs,
            current.page().route(),
            Container::PanelSections.wrap(Html::join(sections)),
        )),
    )
}

/// One part of an operations page's panel titled `title`, with `actions`
/// in its heading row.
pub(super) fn part(locale: &Locale, title: String, actions: Option<Html>, body: Html) -> Html {
    panel_section(
        locale,
        Some(SectionHead {
            title,
            count: None,
            actions,
        }),
        body,
    )
}

/// The part of an operations page that answers a refused post with
/// `notice`, above the others; nothing when no post was refused.
pub(super) fn refusal_part(locale: &Locale, notice: Option<Html>) -> Html {
    notice.map_or_else(Html::empty, |notice| panel_section(locale, None, notice))
}

/// The posted field that keeps the page size `paging` names when a
/// sortable header posts a new order.
fn size(paging: Paging) -> [(String, String); 1] {
    [(String::from(SIZE_KEY), paging.size.to_string())]
}

/// A count as text.
pub(super) fn count(value: i64) -> Html {
    Html::text(value.to_string())
}

/// A count that is a concern above zero, marked so.
pub(super) fn concern(value: i64) -> Html {
    let mark = if value > 0 { Mark::Warn } else { Mark::Ok };
    state(mark, value.to_string(), None)
}

/// The dialog that proposes turning `unattended_clinical` on.
const SWITCH_ON_DIALOG: &str = "automation-on";

/// `GET` and `POST /deployments`: the page of the deployments the pager
/// names in the order the sortable headers post, with the automation
/// policy in force and its switch.
pub async fn deployments(visit: Visit, Form(asked): Form<Paged>) -> Response {
    let shown = flash(&visit.guest);
    draw_deployments(&visit, &asked, &[], shown).await
}

/// Draws the deployments page at the page `asked` names, with the
/// `violations` of a refused switch or the flash `done` of the change
/// before it.
async fn draw_deployments(
    visit: &Visit,
    asked: &Paged,
    violations: &[Violation],
    done: Option<Flash>,
) -> Response {
    let locale = visit.locale();
    let (paging, offset) = asked.window();
    let sorted = asked.sorted::<DeploymentKey>();
    let client = visit.state().ferrotask();
    let page = match client
        .deployments(&visit.token, sorted.asked, offset, paging.size)
        .await
    {
        Ok(page) => page,
        Err(error) => return refused(visit, &error),
    };
    // NOTE: docs/architecture.md section 11.5: the policy is the `automation` setting, whose
    // own scope an operator may lack; that refusal leaves the deployments readable.
    let (policy, moves) = match client.settings(&visit.token).await {
        Ok(groups) => policy(locale, &groups),
        Err(CallError::Refused { status, .. }) if status == StatusCode::FORBIDDEN => (
            notice_text(
                Tone::Neutral,
                Announce::Status,
                tr(locale, Msg::PolicyForbidden),
            ),
            None,
        ),
        Err(error) => return refused(visit, &error),
    };
    let columns = [
        Column::text("deployment", tr(locale, Msg::ColumnDeployment)).sortable(),
        Column::text("version", tr(locale, Msg::ColumnVersion)),
        Column::text("definition", tr(locale, Msg::ColumnDefinition)).sortable(),
        Column::text("kind", tr(locale, Msg::ColumnKind)),
        Column::text("ceiling", tr(locale, Msg::ColumnCeiling)),
        Column::text("category", tr(locale, Msg::ColumnDataCategory)),
        Column::text("by", tr(locale, Msg::ColumnDeployedBy)),
        Column::text("time", tr(locale, Msg::ColumnTime)).sortable(),
    ];
    let caption = tr(locale, Msg::Deployments);
    let rows = page
        .deployments
        .iter()
        .map(|deployment| deployment_row(locale, &columns, deployment));
    let body = if page.deployments.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoDeployments)))
    } else {
        Body::Rows(Html::join(rows))
    };
    let pager = offset_pager(
        locale,
        (paging, page.deployments.len()),
        (Msg::DeploymentsPager, Msg::NounDeployments),
        ("deployments", DEPLOYMENTS),
        &sorted.fields,
    );
    let refusal = (!violations.is_empty()).then(|| {
        let issues = refused_fields(locale, violations);
        notice_text(Tone::Bad, Announce::Alert, tr(locale, Msg::SwitchRefused))
            .then(issue_list(locale, &issues))
    });
    let content = operations_sheet(
        locale,
        Operation::Deployments,
        (tr(locale, Msg::DeploymentsLead), ActionGroup::default()),
        vec![
            refusal_part(locale, refusal),
            part(locale, tr(locale, Msg::AutomationPolicy), moves, policy),
            panel_section(
                locale,
                None,
                data_table(
                    DataTable::new(&caption, &columns, body)
                        .with_shape(Shape::Wide)
                        .with_sorting(sorted.sorting(DEPLOYMENTS, &size(paging))),
                )
                .then(pager),
            ),
        ],
    );
    let drawn = Drawn::new(caption, content).with_flash(done);
    let drawn = if violations.is_empty() {
        drawn
    } else {
        drawn.with_status(StatusCode::UNPROCESSABLE_ENTITY)
    };
    framed_page(visit, drawn)
}

/// The automation policy in force, the deployment switch of the
/// `automation` group with what a change of it does, and the actions of
/// its heading row: the move the switch offers and the way to its settings
/// page.
fn policy(locale: &Locale, groups: &[Current]) -> (Html, Option<Html>) {
    let row = groups
        .iter()
        .find(|current| current.group == Group::Automation.name());
    let switch = row.map(|current| {
        (
            current.version,
            typed(Group::Automation, current.value.get()),
        )
    });
    let (shown, help, act) = match switch {
        Some((version, Ok(GroupValue::Automation(automation)))) => {
            if automation.unattended_clinical {
                (
                    state(Mark::Warn, tr(locale, Msg::SwitchOn), None),
                    Some(Msg::SwitchOffHelp),
                    switch_off(locale, version),
                )
            } else {
                (
                    state(Mark::Off, tr(locale, Msg::SwitchOff), None),
                    Some(Msg::SwitchOnHelp),
                    switch_on(locale, version),
                )
            }
        }
        _ => (
            state(Mark::Bad, tr(locale, Msg::ValueUnread), None),
            None,
            Html::empty(),
        ),
    };
    let mut facts = vec![(tr(locale, Msg::UnattendedClinical), shown)];
    if let Some(help) = help {
        facts.push((tr(locale, Msg::SwitchChange), Html::text(tr(locale, help))));
    }
    let actions = act.then(link_button(
        crate::paths::setting(Group::Automation.name()),
        Variant::Secondary,
        None,
        tr(locale, Msg::ShowSetting),
    ));
    (definitions(facts), Some(actions))
}

/// The fields a switch posts: the settings version the page read and the
/// state it asks for.
fn switch_fields(version: i64, wanted: Switch) -> Vec<(String, String)> {
    vec![
        (String::from("version"), version.to_string()),
        (
            String::from("unattended_clinical"),
            String::from(wanted.key()),
        ),
    ]
}

/// Turning the switch off: a change in the safe direction, one person's
/// act that takes effect at once (`docs/architecture.md` section 25.11).
fn switch_off(locale: &Locale, version: i64) -> Html {
    action_button(
        locale,
        Action::new(
            Some(Glyph::SHIELD_CHECK),
            tr(locale, Msg::SwitchTurnOff),
            Act::Post {
                action: String::from(AUTOMATION_SWITCH),
                fields: switch_fields(version, Switch::Off),
            },
        ),
        Variant::Primary,
    )
}

/// Turning the switch on: a proposal that takes effect once a clinical
/// approver approves it (`docs/architecture.md` sections 10.2 and 25.11),
/// asked in a confirmation.
fn switch_on(locale: &Locale, version: i64) -> Html {
    let fields = switch_fields(version, Switch::On)
        .iter()
        .map(|(name, value)| hidden(name, value))
        .collect::<Html>();
    action_button(
        locale,
        Action::new(
            Some(Glyph::PLAY),
            tr(locale, Msg::SwitchTurnOn),
            Act::Dialog(String::from(SWITCH_ON_DIALOG)),
        ),
        Variant::Secondary,
    )
    .then(confirm_dialog(
        locale,
        Confirmation {
            id: SWITCH_ON_DIALOG.into(),
            title: tr(locale, Msg::SwitchOnTitle).into(),
            message: tr(locale, Msg::SwitchOnMessage).into(),
        },
        Stakes::Danger,
        Some(ConfirmForm {
            action: String::from(AUTOMATION_SWITCH),
            fields,
        }),
        submit(Variant::Destructive, &tr(locale, Msg::SwitchPropose), None),
    ))
}

/// The state a switch post asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Switch {
    /// `unattended_clinical` on.
    On,
    /// `unattended_clinical` off.
    Off,
}

impl Switch {
    /// The value the switch's form posts.
    const fn key(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
        }
    }

    /// The state `posted` names, `None` for any other value.
    fn read(posted: &str) -> Option<Self> {
        [Self::On, Self::Off]
            .into_iter()
            .find(|switch| switch.key() == posted)
    }
}

/// What the switch's forms post.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Switching {
    /// The settings version of the `automation` group the page read.
    version: String,
    /// `on` or `off`.
    unattended_clinical: String,
}

/// `POST /deployments/automation`: asks for the switch state the form
/// names, against the settings version the page read.
///
/// The server decides the class of the change (`docs/architecture.md`
/// section 25.11): turning the switch off takes effect at once, turning it
/// on waits for a clinical approver.
pub async fn switch(visit: Visit, Form(switching): Form<Switching>) -> Response {
    let malformed = || {
        refused(
            &visit,
            &CallError::Refused {
                status: StatusCode::BAD_REQUEST,
                violations: Vec::new(),
                codes: Vec::new(),
            },
        )
    };
    let (Some(wanted), Ok(version)) = (
        Switch::read(&switching.unattended_clinical),
        switching.version.trim().parse::<i64>(),
    ) else {
        return malformed();
    };
    let value = GroupValue::Automation(Automation {
        unattended_clinical: wanted == Switch::On,
    });
    let Ok(value) = serde_json::value::to_raw_value(&value) else {
        return malformed();
    };
    match visit
        .state()
        .ferrotask()
        .propose(&visit.token, Group::Automation.name(), version, value)
        .await
    {
        Ok(Proposed::Applied) => done(DEPLOYMENTS, Done::Applied),
        Ok(Proposed::Waiting) => done(DEPLOYMENTS, Done::Proposed),
        Err(CallError::Refused { status, .. }) if status == StatusCode::PRECONDITION_FAILED => {
            done(DEPLOYMENTS, Done::Stale)
        }
        Err(CallError::Refused {
            status, violations, ..
        }) if status == StatusCode::UNPROCESSABLE_ENTITY => {
            draw_deployments(&visit, &Paged::default(), &violations, None).await
        }
        Err(error) => refused(&visit, &error),
    }
}

/// The row of one deployment.
fn deployment_row(locale: &Locale, columns: &[Column; 8], deployment: &DeploymentSummary) -> Html {
    let [_, version, definition, kind, ceiling, category, by, time] = columns;
    Html::raw(format!(
        "<tr>{}{}{}{}{}{}{}{}</tr>",
        title_cell(None, None, Html::text(&deployment.uid), None),
        cell(version, Html::text(deployment.version.to_string())),
        cell(definition, Html::text(&deployment.definition)),
        cell(
            kind,
            Html::text(tr(
                locale,
                kind_name(deployment.kind, &deployment.definition)
            ))
        ),
        cell(
            ceiling,
            or_none(
                locale,
                deployment.automation_ceiling.clone().unwrap_or_default()
            )
        ),
        cell(category, Html::text(&deployment.data_category)),
        cell(by, Html::text(&deployment.deployed_by)),
        cell(time, Html::text(&deployment.deployed_time)),
    ))
}

/// `GET` and `POST /rates`: the acceptance and override rates per decision
/// module, in the order the sortable headers post.
pub async fn rates(visit: Visit, Form(asked): Form<Paged>) -> Response {
    let locale = visit.locale();
    let sorted = asked.sorted::<RateKey>();
    let page = match visit
        .state()
        .ferrotask()
        .rates(&visit.token, sorted.asked)
        .await
    {
        Ok(page) => page,
        Err(error) => return refused(&visit, &error),
    };
    let columns = [
        Column::text("definition", tr(locale, Msg::ColumnDefinition)).sortable(),
        Column::text("hash", tr(locale, Msg::ColumnContentHash)),
        Column::text("cards", tr(locale, Msg::ColumnCards)).sortable(),
        Column::text("accepted", tr(locale, Msg::ColumnAccepted)).sortable(),
        Column::text("overridden", tr(locale, Msg::ColumnOverridden)).sortable(),
    ];
    let caption = tr(locale, Msg::Rates);
    let body = if page.artefacts.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoRates)))
    } else {
        Body::Rows(Html::join(
            page.artefacts
                .iter()
                .map(|rate| rate_row(locale, &columns, rate)),
        ))
    };
    let content = operations_sheet(
        locale,
        Operation::Rates,
        (tr(locale, Msg::RatesLead), ActionGroup::default()),
        vec![
            rates_chart(locale, &page.artefacts),
            panel_section(
                locale,
                None,
                data_table(
                    DataTable::new(&caption, &columns, body)
                        .with_shape(Shape::Wide)
                        .with_sorting(sorted.sorting(RATES, &[])),
                ),
            ),
        ],
    );
    framed_page(&visit, Drawn::new(caption, content))
}

/// The chart of the rates: each decision module's acceptance and override
/// rate as a bar beside its figure, whose table follows it on the page.
fn rates_chart(locale: &Locale, artefacts: &[ArtefactRate]) -> Html {
    if artefacts.is_empty() {
        return Html::empty();
    }
    let bars = |artefact: &ArtefactRate| {
        [
            (Msg::RateAcceptedBar, artefact.accepted),
            (Msg::RateOverriddenBar, artefact.overridden),
        ]
        .into_iter()
        .map(|(words, part)| {
            let figure = tr_with(
                locale,
                words,
                &[
                    ("count", part.to_string().as_str().into()),
                    ("value", artefact.cards.to_string().as_str().into()),
                ],
            );
            // NOTE: no specification governs this: our own design; a rate out of 0 to 100,
            // which no consistent count gives, is drawn at the nearer end beside its figure.
            let length = percent(part, artefact.cards).map_or(0, |whole| whole.clamp(0, 100));
            #[expect(
                clippy::expect_used,
                reason = "the length is clamped to 0 to 100 above, which every u8 holds"
            )]
            let length =
                u8::try_from(length).expect("a length clamped to 0 to 100 should fit a u8");
            Html::text(figure).then(proportion(length, None))
        })
        .collect::<Html>()
    };
    part(
        locale,
        tr(locale, Msg::RatesChart),
        None,
        definitions(
            artefacts
                .iter()
                .map(|artefact| (artefact.definition.clone(), bars(artefact)))
                .collect(),
        ),
    )
}

/// The whole percent `part` is of `cards`, `None` when no card was issued.
fn percent(part: i64, cards: i64) -> Option<i64> {
    part.checked_mul(100)?.checked_div(cards)
}

/// A rate with its count, marked as the rubber-stamping signal at 95 % and
/// over.
fn rate(locale: &Locale, part: i64, cards: i64) -> Html {
    match percent(part, cards) {
        // NOTE: docs/architecture.md section 10.5: a rate near 100 % is the rubber-stamping
        // signal; 95 % as the mark's threshold is no specification's: our own design.
        Some(whole) => state(
            if whole >= 95 {
                Mark::Warn
            } else {
                Mark::Neutral
            },
            tr_with(
                locale,
                Msg::RateOf,
                &[
                    ("count", part.to_string().as_str().into()),
                    ("value", whole.to_string().as_str().into()),
                ],
            ),
            None,
        ),
        None => or_none(locale, String::new()),
    }
}

/// The row of one artefact's rates.
fn rate_row(locale: &Locale, columns: &[Column; 5], artefact: &ArtefactRate) -> Html {
    let [_, hash, cards, accepted, overridden] = columns;
    Html::raw(format!(
        "<tr>{}{}{}{}{}</tr>",
        title_cell(None, None, Html::text(&artefact.definition), None),
        cell(hash, Html::text(&artefact.content_hash)),
        cell(cards, count(artefact.cards)),
        cell(accepted, rate(locale, artefact.accepted, artefact.cards)),
        cell(
            overridden,
            rate(locale, artefact.overridden, artefact.cards)
        ),
    ))
}

/// `GET` and `POST /audit`: the page of the operator actions the pager
/// names, newest first unless the sortable headers post another order.
pub async fn audit(visit: Visit, Form(asked): Form<Paged>) -> Response {
    let locale = visit.locale();
    let (paging, offset) = asked.window();
    let sorted = asked.sorted::<ActionKey>();
    let page = match visit
        .state()
        .ferrotask()
        .actions(&visit.token, sorted.asked, offset, paging.size)
        .await
    {
        Ok(page) => page,
        Err(error) => return refused(&visit, &error),
    };
    let columns = [
        Column::text("sequence", tr(locale, Msg::ColumnSequence)).sortable(),
        Column::text("time", tr(locale, Msg::ColumnTime)),
        Column::text("type", tr(locale, Msg::ColumnEntryType)),
        Column::text("signing_role", tr(locale, Msg::ColumnSigningRole)).sortable(),
        Column::text("actor", tr(locale, Msg::ColumnActor)),
        Column::text("step", tr(locale, Msg::ColumnStep)),
        Column::text("touched", tr(locale, Msg::ColumnTouched)),
    ];
    let caption = tr(locale, Msg::Audit);
    let body = if page.actions.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoActions)))
    } else {
        Body::Rows(Html::join(
            page.actions
                .iter()
                .map(|action| action_row(locale, &columns, action)),
        ))
    };
    let pager = offset_pager(
        locale,
        (paging, page.actions.len()),
        (Msg::AuditPager, Msg::NounActions),
        ("audit", AUDIT),
        &sorted.fields,
    );
    let content = operations_sheet(
        locale,
        Operation::Audit,
        (tr(locale, Msg::AuditLead), ActionGroup::default()),
        vec![panel_section(
            locale,
            None,
            data_table(
                DataTable::new(&caption, &columns, body)
                    .with_shape(Shape::Wide)
                    .with_sorting(sorted.sorting(AUDIT, &size(paging))),
            )
            .then(pager),
        )],
    );
    framed_page(&visit, Drawn::new(caption, content))
}

/// The row of one operator action.
fn action_row(locale: &Locale, columns: &[Column; 7], action: &OperatorAction) -> Html {
    let [_, time, entry_type, signing, actor, step, touched] = columns;
    let what = [
        (Msg::TouchedArtefact, &action.artefact),
        (Msg::TouchedDeployment, &action.deployment),
        (Msg::TouchedGroup, &action.group),
        (Msg::TouchedHalt, &action.scope),
    ]
    .into_iter()
    .filter_map(|(words, value)| {
        value
            .as_ref()
            .map(|value| tr_with(locale, words, &[("value", value.clone().into())]))
    })
    .collect::<Vec<_>>()
    .join(", ");
    Html::raw(format!(
        "<tr>{}{}{}{}{}{}{}</tr>",
        title_cell(None, None, Html::text(action.sequence.to_string()), None),
        cell(time, Html::text(&action.made_at)),
        cell(entry_type, Html::text(&action.entry_type)),
        cell(signing, Html::text(&action.signing_role)),
        cell(
            actor,
            or_none(locale, action.actor.clone().unwrap_or_default())
        ),
        cell(
            step,
            or_none(locale, action.step.clone().unwrap_or_default())
        ),
        cell(touched, or_none(locale, what)),
    ))
}
