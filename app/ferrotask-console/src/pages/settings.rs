// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The runtime settings of `docs/architecture.md` section 25.11: each group
//! with its version and whether it holds its default, and the forms that
//! propose, approve, refuse and withdraw a change.
//!
//! A proposal that changes state answers `303 See Other` with its outcome.
//! A refused proposal answers its own post with the group's page, the value
//! as it was posted and every failing field path the server named, never
//! the server's body (section 12). At first start, while the `roles` group
//! names no operator claim, the overview offers the form that names it.
//! The server checks each step's scope and role (sections 11.5 and 25.11);
//! the console draws a refusal as the forbidden page. No specification
//! governs the console's pages: our own design.

use axum::extract::{Form, Path};
use axum::response::Response;
use ferrohealth_ui::highlight::Language;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::table::view::{Body, Column, DataTable, cell, data_table, title_cell};
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action::ActionGroup;
use ferrohealth_ui::view::button::Variant;
use ferrohealth_ui::view::code::{Code, code_viewer};
use ferrohealth_ui::view::form::{Field, TEXTAREA};
use ferrohealth_ui::view::layout::{Gap, stack_at};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::refusal::{Issue, Severity, issue_list};
use ferrohealth_ui::view::state::{Mark, state};
use ferrohealth_ui::view::surface::{Crumb, Header, card, definitions, or_none, page_heading};
use ferrotask_operator_api::settings::change::{Current, Decided, Outcome, SettingChange};
use ferrotask_operator_api::settings::rights::Class;
use ferrotask_operator_api::settings::{Group, GroupValue, typed};
use http::StatusCode;
use serde_json::value::RawValue;

use crate::app::{Drawn, framed_page};
use crate::client::{CallError, MAX_FETCH, Proposed, Violation};
use crate::locale::messages::Msg;
use crate::locale::{tr, tr_with};
use crate::pages::{Done, done, flash, form, hidden, outcome, refused, submit, text_input};
use crate::paths::{OPERATOR_ROLE, SETTINGS, decision, setting, withdraw};
use crate::server::visit::Visit;

/// Whether `current` holds its group's default; `None` for a group whose
/// value does not read as its schema.
fn holds_default(group: Group, current: &Current) -> Option<bool> {
    typed(group, current.value.get())
        .ok()
        .map(|value| value == group.default_value())
}

/// The mark and the words of whether a group holds its default.
fn default_state(locale: &Locale, holds: Option<bool>) -> Html {
    match holds {
        Some(true) => state(Mark::Ok, tr(locale, Msg::HoldsDefault), None),
        Some(false) => state(Mark::Neutral, tr(locale, Msg::ChangedFromDefault), None),
        None => state(Mark::Bad, tr(locale, Msg::ValueUnread), None),
    }
}

/// Whether no role names an operator yet: the `roles` group reads and names
/// no operator claim, the state of a first start.
fn names_no_operator(groups: &[Current]) -> bool {
    groups
        .iter()
        .find(|current| current.group == Group::Roles.name())
        .is_some_and(|current| {
            matches!(
                typed(Group::Roles, current.value.get()),
                Ok(GroupValue::Roles(roles)) if roles.operator.is_none()
            )
        })
}

/// The settings groups and the open change requests, read with the
/// operator's token, or the page that answers a refused read.
async fn read(visit: &Visit) -> Result<(Vec<Current>, Vec<SettingChange>), Response> {
    let client = visit.state().ferrotask();
    let groups = client
        .settings(&visit.token)
        .await
        .map_err(|error| refused(visit, &error))?;
    let changes = client
        .change_requests(&visit.token)
        .await
        .map_err(|error| refused(visit, &error))?;
    Ok((groups, changes))
}

/// `GET /settings`: every group with its version and whether it holds its
/// default, the open change requests, and at first start the form that
/// names the operator role.
pub async fn overview(visit: Visit) -> Response {
    let locale = visit.locale();
    let (groups, changes) = match read(&visit).await {
        Ok(read) => read,
        Err(answer) => return answer,
    };
    let heading = page_heading(
        locale,
        Header {
            title: tr(locale, Msg::Settings).into(),
            subtitle: Some(tr(locale, Msg::SettingsLead).into()),
            ..Header::default()
        },
        ActionGroup::default(),
    );
    let first_start = if names_no_operator(&groups) {
        first_start(locale)
    } else {
        Html::empty()
    };
    let content = stack_at(
        Gap::Loose,
        heading
            .then(first_start)
            .then(groups_table(locale, &groups, &changes))
            .then(changes_table(locale, &changes))
            .then(rights(locale)),
    );
    framed_page(
        &visit,
        Drawn::new(tr(locale, Msg::Settings), content).with_flash(flash(&visit.guest)),
    )
}

/// How a change of `class` takes effect, and the groups and changes it
/// holds.
const fn class_words(class: Class) -> (Msg, Msg) {
    match class {
        Class::SafeDirection => (Msg::RightsSafeName, Msg::RightsSafe),
        Class::Operational => (Msg::RightsOperationalName, Msg::RightsOperational),
        Class::Security => (Msg::RightsSecurityName, Msg::RightsSecurity),
        Class::ClinicalSafety => (Msg::RightsClinicalName, Msg::RightsClinical),
        Class::UnattendedOn => (Msg::RightsUnattendedName, Msg::RightsUnattended),
        Class::Privacy => (Msg::RightsPrivacyName, Msg::RightsPrivacy),
    }
}

/// Who may change what (`docs/architecture.md` section 25.11): each class
/// of change the server decides, how it takes effect and the groups and
/// changes it holds.
fn rights(locale: &Locale) -> Html {
    card(
        tr(locale, Msg::SettingsRights),
        definitions(
            Class::ALL
                .into_iter()
                .map(class_words)
                .map(|(name, holds)| (tr(locale, name), Html::text(tr(locale, holds))))
                .collect(),
        )
        .then(Html::text(tr(locale, Msg::RightsNote))),
    )
}

/// The first-start card: the form that names the claim of the operator
/// role, a change of the `roles` group.
fn first_start(locale: &Locale) -> Html {
    let field = Field::new("claim", tr(locale, Msg::OperatorClaim))
        .help(tr(locale, Msg::OperatorClaimHelp))
        .view(text_input("claim", "claim", "", true));
    card(
        tr(locale, Msg::FirstStart),
        notice_text(
            Tone::Info,
            Announce::Status,
            tr(locale, Msg::FirstStartLead),
        )
        .then(form(
            OPERATOR_ROLE,
            field.then(submit(
                Variant::Primary,
                &tr(locale, Msg::ProposeChange),
                None,
            )),
        )),
    )
}

/// The table of every group.
fn groups_table(locale: &Locale, groups: &[Current], changes: &[SettingChange]) -> Html {
    let columns = [
        Column::text("group", tr(locale, Msg::ColumnGroup)),
        Column::text("version", tr(locale, Msg::ColumnVersion)),
        Column::text("default", tr(locale, Msg::ColumnDefault)),
        Column::text("open", tr(locale, Msg::ColumnOpenRequests)),
    ];
    let [_, version, default, open] = &columns;
    let rows = Group::ALL.iter().map(|group| {
        let current = groups.iter().find(|current| current.group == group.name());
        let waiting = changes
            .iter()
            .filter(|change| change.group == group.name())
            .count();
        Html::raw(format!(
            "<tr>{}{}{}{}</tr>",
            title_cell(
                None,
                Some(&setting(group.name())),
                Html::text(group.name()),
                None
            ),
            cell(
                version,
                current.map_or_else(
                    || or_none(locale, String::new()),
                    |current| Html::text(current.version.to_string())
                )
            ),
            cell(
                default,
                current.map_or_else(
                    || or_none(locale, String::new()),
                    |current| default_state(locale, holds_default(*group, current))
                )
            ),
            cell(open, Html::text(waiting.to_string())),
        ))
    });
    let caption = tr(locale, Msg::SettingsGroups);
    data_table(DataTable::new(
        &caption,
        &columns,
        Body::Rows(Html::join(rows)),
    ))
}

/// The table of the open change requests.
fn changes_table(locale: &Locale, changes: &[SettingChange]) -> Html {
    let columns = [
        Column::text("uid", tr(locale, Msg::ColumnChangeRequest)),
        Column::text("group", tr(locale, Msg::ColumnGroup)),
        Column::text("replaces", tr(locale, Msg::ColumnReplaces)),
        Column::text("proposer", tr(locale, Msg::ColumnProposer)),
    ];
    let [_, group, replaces, proposer] = &columns;
    let rows = changes.iter().map(|change| {
        Html::raw(format!(
            "<tr>{}{}{}{}</tr>",
            title_cell(
                None,
                Some(&setting(&change.group)),
                Html::text(change.uid.to_string()),
                None
            ),
            cell(group, Html::text(&change.group)),
            cell(
                replaces,
                or_none(locale, change.replaces.map_or_default(|v| v.to_string()))
            ),
            cell(proposer, Html::text(&change.proposer)),
        ))
    });
    let body = if changes.is_empty() {
        Body::Empty(Html::text(tr(locale, Msg::NoChangeRequests)))
    } else {
        Body::Rows(Html::join(rows))
    };
    let caption = tr(locale, Msg::ChangeRequests);
    let partial = partial(locale, changes.len());
    data_table(DataTable::new(&caption, &columns, body)).then(partial)
}

/// The note that a list holds only the first page the console asked for.
fn partial(locale: &Locale, held: usize) -> Html {
    if u32::try_from(held).is_ok_and(|held| held >= MAX_FETCH) {
        notice_text(
            Tone::Warn,
            Announce::Status,
            tr_with(locale, Msg::FirstOnly, &[("count", MAX_FETCH.into())]),
        )
    } else {
        Html::empty()
    }
}

/// What the group's propose form posts.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Proposing {
    /// The settings version the value replaces.
    version: String,
    /// The value, as JSON.
    value: String,
}

/// The page of one group as it is drawn: after a `GET`, or answering a
/// refused proposal with what was posted and the failing fields.
struct Answering<'a> {
    /// The value the form shows, the current value's when nothing was
    /// posted.
    posted: Option<&'a str>,
    /// The failing fields of a refused proposal.
    violations: &'a [Violation],
}

/// `GET /settings/{group}`: the group's value, its version, whether it holds
/// its default, the propose form and its open change requests.
pub async fn group(visit: Visit, Path(name): Path<String>) -> Response {
    let Some(group) = Group::named(&name) else {
        return crate::pages::not_found(Ok(visit)).await;
    };
    draw_group(
        &visit,
        group,
        &Answering {
            posted: None,
            violations: &[],
        },
        None,
    )
    .await
}

/// `POST /settings/{group}`: proposes the posted value, answering a refused
/// proposal with the page, the posted value and the failing field paths.
pub async fn propose(
    visit: Visit,
    Path(name): Path<String>,
    Form(proposing): Form<Proposing>,
) -> Response {
    let Some(group) = Group::named(&name) else {
        return crate::pages::not_found(Ok(visit)).await;
    };
    let refuse = |violations: Vec<Violation>| {
        let visit = &visit;
        let posted = proposing.value.as_str();
        async move {
            draw_group(
                visit,
                group,
                &Answering {
                    posted: Some(posted),
                    violations: &violations,
                },
                Some(StatusCode::UNPROCESSABLE_ENTITY),
            )
            .await
        }
    };
    let Ok(version) = proposing.version.trim().parse::<i64>() else {
        return refuse(vec![Violation {
            rule: tr(visit.locale(), Msg::VersionUnread),
            path: String::from("version"),
        }])
        .await;
    };
    let Ok(value) = RawValue::from_string(proposing.value.clone()) else {
        return refuse(vec![Violation {
            rule: tr(visit.locale(), Msg::ValueNotJson),
            path: String::from("."),
        }])
        .await;
    };
    match visit
        .state()
        .ferrotask()
        .propose(&visit.token, group.name(), version, value)
        .await
    {
        Ok(Proposed::Applied) => done(&setting(group.name()), Done::Applied),
        Ok(Proposed::Waiting) => done(&setting(group.name()), Done::Proposed),
        Err(CallError::Refused { status, .. }) if status == StatusCode::PRECONDITION_FAILED => {
            done(&setting(group.name()), Done::Stale)
        }
        Err(CallError::Refused {
            status, violations, ..
        }) if status == StatusCode::UNPROCESSABLE_ENTITY || status == StatusCode::BAD_REQUEST => {
            refuse(violations).await
        }
        Err(error) => refused(&visit, &error),
    }
}

/// Draws the page of `group` as `answering` says, answered with `status`
/// when it answers a refused proposal.
async fn draw_group(
    visit: &Visit,
    group: Group,
    answering: &Answering<'_>,
    status: Option<StatusCode>,
) -> Response {
    let locale = visit.locale();
    let (groups, changes) = match read(visit).await {
        Ok(read) => read,
        Err(answer) => return answer,
    };
    let Some(current) = groups.iter().find(|current| current.group == group.name()) else {
        return crate::pages::not_found(Ok(visit.clone())).await;
    };
    let heading = page_heading(
        locale,
        Header {
            title: group.name().to_owned().into(),
            subtitle: Some(tr(locale, Msg::GroupLead).into()),
            crumbs: vec![Crumb::new(tr(locale, Msg::Settings), SETTINGS)],
            mono: true,
            ..Header::default()
        },
        ActionGroup::default(),
    );
    let facts = definitions(vec![
        (
            tr(locale, Msg::ColumnVersion),
            Html::text(current.version.to_string()),
        ),
        (
            tr(locale, Msg::SchemaVersion),
            Html::text(current.schema_version.to_string()),
        ),
        (
            tr(locale, Msg::ColumnDefault),
            default_state(locale, holds_default(group, current)),
        ),
    ]);
    let shown = code_viewer(
        locale,
        None,
        &Code {
            label: tr(locale, Msg::CurrentValue),
            language: Language::Json,
            text: pretty(group, current.value.get()),
            ids: None,
            current: None,
            diagnostics: Vec::new(),
        },
    );
    let open: Vec<&SettingChange> = changes
        .iter()
        .filter(|change| change.group == group.name())
        .collect();
    let requests = if open.is_empty() {
        card(
            tr(locale, Msg::ChangeRequests),
            Html::text(tr(locale, Msg::NoChangeRequests)),
        )
    } else {
        Html::join(
            open.iter()
                .map(|change| request_card(locale, group, change)),
        )
    };
    let content = stack_at(
        Gap::Loose,
        heading
            .then(card(tr(locale, Msg::CurrentValue), facts.then(shown)))
            .then(propose_card(locale, group, current, answering))
            .then(requests),
    );
    let drawn = Drawn::new(group.name().to_owned(), content).with_flash(flash(&visit.guest));
    let drawn = match status {
        Some(status) => drawn.with_status(status),
        None => drawn,
    };
    framed_page(visit, drawn)
}

/// `json` pretty-printed as its group's typed value, or as it stands when
/// it does not read as one.
fn pretty(group: Group, json: &str) -> String {
    // NOTE: no specification governs this: our own design; a value that does not read
    // as its schema is shown as the server sent it, beside its mark saying so.
    typed(group, json)
        .ok()
        .and_then(|value| serde_json::to_string_pretty(&value).ok())
        .unwrap_or_else(|| json.to_owned())
}

/// The issues of a settings refusal: each failing field with the rule it
/// breaks, in the server's order.
pub(super) fn refused_fields(locale: &Locale, violations: &[Violation]) -> Vec<Issue> {
    violations
        .iter()
        .map(|violation| {
            Issue::new(Severity::Error, tr(locale, Msg::FieldRefused))
                .text(violation.rule.clone())
                .place(violation.path.clone())
        })
        .collect()
}

/// The propose form of `group`: the value to replace `current`'s with,
/// and the failing fields of a refused proposal above it.
fn propose_card(
    locale: &Locale,
    group: Group,
    current: &Current,
    answering: &Answering<'_>,
) -> Html {
    let text = answering
        .posted
        .map_or_else(|| pretty(group, current.value.get()), str::to_owned);
    let issues = refused_fields(locale, answering.violations);
    let refusal = if answering.posted.is_some() {
        notice_text(Tone::Bad, Announce::Alert, tr(locale, Msg::ProposalRefused))
            .then(issue_list(locale, &issues))
    } else {
        Html::empty()
    };
    let textarea = Html::raw(format!(
        "<textarea id=\"value\" name=\"value\" class=\"{TEXTAREA}\" rows=\"16\" spellcheck=\"false\">{}</textarea>",
        Html::text(&text)
    ));
    let body = hidden("version", &current.version.to_string())
        .then(
            Field::new("value", tr(locale, Msg::ProposedValue))
                .help(tr(locale, Msg::ProposedValueHelp))
                .view(textarea),
        )
        .then(submit(
            Variant::Primary,
            &tr(locale, Msg::ProposeChange),
            None,
        ));
    card(
        tr(locale, Msg::ProposeTitle),
        refusal.then(form(&setting(group.name()), body)),
    )
}

/// The card of one open change request: who proposed it, what it replaces,
/// the value, and the forms that approve, refuse or withdraw it.
fn request_card(locale: &Locale, group: Group, change: &SettingChange) -> Html {
    let facts = definitions(vec![
        (
            tr(locale, Msg::ColumnProposer),
            Html::text(&change.proposer),
        ),
        (
            tr(locale, Msg::ColumnReplaces),
            or_none(locale, change.replaces.map_or_default(|v| v.to_string())),
        ),
    ]);
    let value = code_viewer(
        locale,
        None,
        &Code {
            label: tr(locale, Msg::ProposedValue),
            language: Language::Json,
            text: pretty(group, change.value.get()),
            ids: None,
            current: None,
            diagnostics: Vec::new(),
        },
    );
    let decide = form(
        &decision(change.uid),
        submit(
            Variant::Primary,
            &tr(locale, Msg::Approve),
            Some(("state", "approved")),
        )
        .then(submit(
            Variant::Danger,
            &tr(locale, Msg::Refuse),
            Some(("state", "refused")),
        )),
    );
    let back = form(
        &withdraw(change.uid),
        submit(Variant::Secondary, &tr(locale, Msg::Withdraw), None),
    );
    card(
        tr_with(
            locale,
            Msg::ChangeRequestTitle,
            &[("uid", change.uid.to_string().into())],
        ),
        facts.then(value).then(decide).then(back),
    )
}

/// What a decision's form posts: the state its pressed button names.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Deciding {
    /// `approved` or `refused`.
    state: String,
}

/// The group of the open change request `uid`, read again so the redirect
/// lands on its page.
async fn group_of(visit: &Visit, uid: i64) -> Option<String> {
    visit
        .state()
        .ferrotask()
        .change_requests(&visit.token)
        .await
        .ok()?
        .into_iter()
        .find(|change| change.uid == uid)
        .map(|change| change.group)
}

/// `POST /change-requests/{uid}/decision`: approves or refuses a change
/// request, which the server refuses to its proposer.
pub async fn decide(
    visit: Visit,
    Path(uid): Path<i64>,
    Form(deciding): Form<Deciding>,
) -> Response {
    let state = match deciding.state.as_str() {
        "approved" => Decided::Approved,
        "refused" => Decided::Refused,
        _ => {
            return refused(
                &visit,
                &CallError::Refused {
                    status: StatusCode::BAD_REQUEST,
                    violations: Vec::new(),
                    codes: Vec::new(),
                },
            );
        }
    };
    let page = group_of(&visit, uid)
        .await
        .map_or_else(|| String::from(SETTINGS), |group| setting(&group));
    let result = visit
        .state()
        .ferrotask()
        .decide(&visit.token, uid, state)
        .await
        .map(|decided| match decided {
            Outcome::Approved { .. } => Done::Approved,
            Outcome::Refused => Done::Refused,
        });
    outcome(&visit, &page, result)
}

/// `POST /change-requests/{uid}/withdraw`: withdraws a change request,
/// which the server allows its proposer alone.
pub async fn withdraw_request(visit: Visit, Path(uid): Path<i64>) -> Response {
    let page = group_of(&visit, uid)
        .await
        .map_or_else(|| String::from(SETTINGS), |group| setting(&group));
    let result = visit.state().ferrotask().withdraw(&visit.token, uid).await;
    outcome(&visit, &page, result.map(|()| Done::Withdrawn))
}

/// What the first-start form posts.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Naming {
    /// The claim that names an operator.
    claim: String,
}

/// `POST /settings/roles/operator`: proposes the `roles` group with the
/// posted claim as its operator role, at first start.
pub async fn name_operator(visit: Visit, Form(naming): Form<Naming>) -> Response {
    let (groups, _) = match read(&visit).await {
        Ok(read) => read,
        Err(answer) => return answer,
    };
    let page = setting(Group::Roles.name());
    let Some(current) = groups
        .iter()
        .find(|current| current.group == Group::Roles.name())
    else {
        return crate::pages::not_found(Ok(visit)).await;
    };
    let Ok(GroupValue::Roles(roles)) = typed(Group::Roles, current.value.get()) else {
        return draw_roles_refusal(&visit, &pretty(Group::Roles, current.value.get()), ".").await;
    };
    let claim = naming.claim.trim();
    if claim.is_empty() {
        return draw_roles_refusal(
            &visit,
            &pretty(Group::Roles, current.value.get()),
            "operator",
        )
        .await;
    }
    let named = ferrotask_operator_api::settings::schema::Roles {
        operator: Some(claim.to_owned()),
        ..roles
    };
    let Ok(value) = serde_json::value::to_raw_value(&named) else {
        return draw_roles_refusal(
            &visit,
            &pretty(Group::Roles, current.value.get()),
            "operator",
        )
        .await;
    };
    match visit
        .state()
        .ferrotask()
        .propose(&visit.token, Group::Roles.name(), current.version, value)
        .await
    {
        Ok(Proposed::Applied) => done(&page, Done::Applied),
        Ok(Proposed::Waiting) => done(&page, Done::Proposed),
        Err(CallError::Refused { status, .. }) if status == StatusCode::PRECONDITION_FAILED => {
            done(SETTINGS, Done::Stale)
        }
        Err(CallError::Refused {
            status, violations, ..
        }) if status == StatusCode::UNPROCESSABLE_ENTITY => {
            let posted = serde_json::to_string_pretty(&named).unwrap_or_default();
            draw_group(
                &visit,
                Group::Roles,
                &Answering {
                    posted: Some(&posted),
                    violations: &violations,
                },
                Some(StatusCode::UNPROCESSABLE_ENTITY),
            )
            .await
        }
        Err(error) => refused(&visit, &error),
    }
}

/// Answers a first-start form whose claim the console cannot propose: the
/// `roles` page with its current value `posted` and the failing field.
async fn draw_roles_refusal(visit: &Visit, posted: &str, path: &str) -> Response {
    let violations = [Violation {
        rule: tr(visit.locale(), Msg::ClaimRequired),
        path: path.to_owned(),
    }];
    draw_group(
        visit,
        Group::Roles,
        &Answering {
            posted: Some(posted),
            violations: &violations,
        },
        Some(StatusCode::UNPROCESSABLE_ENTITY),
    )
    .await
}
