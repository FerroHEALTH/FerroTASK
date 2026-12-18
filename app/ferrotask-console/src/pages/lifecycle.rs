// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An artefact's lifecycle on its page: the steps, the More menu and the
//! forms of the moves the console offers (`docs/architecture.md` section
//! 12).
//!
//! The state is the one the artefact's entity tag names (section 11.1). A
//! move that keeps the identifier, to `rejected` or from `published` to
//! `deprecated`, is `set_lifecycle_state` under `If-Match` on that tag. A
//! move that changes the identifier's version modifier is a new version
//! loaded under the new identifier, as the PROC 2.0.0 draft's "Versioning"
//! and the CDS 3.0.0 draft's "Lifecycle" require, and a release candidate
//! is published by uploading the version a trusted signer signed outside
//! FerroTASK. The server checks every move and its role (section 11.5);
//! the console draws a refusal with its code.

use axum::extract::Path;
use axum::response::Response;
use ferrohealth_ui::html::Html;
use ferrohealth_ui::i18n::Locale;
use ferrohealth_ui::icon::Glyph;
use ferrohealth_ui::tone::Tone;
use ferrohealth_ui::view::action_menu::{Act, Action, Item, Menu};
use ferrohealth_ui::view::button::Variant;
use ferrohealth_ui::view::dialog::{ConfirmForm, Confirmation, Stakes, confirm_dialog};
use ferrohealth_ui::view::form::Field;
use ferrohealth_ui::view::lifecycle::{Lifecycle, Step, StepState};
use ferrohealth_ui::view::notice::{Announce, notice_text};
use ferrohealth_ui::view::state::Mark;
use ferrohealth_ui::view::upload::{Sending, Upload, UploadWords, upload_field};
use ferrotask_operator_api::artefact::Artefact;
use ferrotask_operator_api::lifecycle::LifecycleState;
use ferrotask_operator_api::settings::schema::ArtefactKind;
use serde_json::value::RawValue;

use crate::locale::messages::Msg;
use crate::locale::tr;
use crate::pages::definition::{Refusal, answer, draw, field_error};
use crate::pages::{Done, Submitted, done, form, hidden, refused, submit, text_input};
use crate::paths::{ArtefactChange, ArtefactTab, artefact_change};
use crate::server::visit::Visit;

/// The words of `state`.
#[must_use]
pub const fn words(state: LifecycleState) -> Msg {
    match state {
        LifecycleState::Development => Msg::LifecycleDevelopment,
        LifecycleState::ReleaseCandidate => Msg::LifecycleReleaseCandidate,
        LifecycleState::Published => Msg::LifecyclePublished,
        LifecycleState::Deprecated => Msg::LifecycleDeprecated,
        LifecycleState::Rejected => Msg::LifecycleRejected,
    }
}

/// Returns `state` as a state mark (FerroUI F12): its shape, its colour and
/// its words.
#[must_use]
pub fn badge(locale: &Locale, state: LifecycleState) -> Html {
    let mark = match state {
        LifecycleState::Development | LifecycleState::ReleaseCandidate => Mark::Neutral,
        LifecycleState::Published => Mark::Ok,
        LifecycleState::Deprecated => Mark::Off,
        LifecycleState::Rejected => Mark::Bad,
    };
    ferrohealth_ui::view::state::state(mark, tr(locale, words(state)), None)
}

/// The lifecycle state the entity tag `tag` names, `"{id}::{hash}:{state}"`
/// (`docs/architecture.md` section 11.1), `None` for a tag of another form.
#[must_use]
pub fn tagged_state(tag: &str) -> Option<LifecycleState> {
    let inner = tag.strip_prefix('"')?.strip_suffix('"')?;
    let (_, version) = inner.rsplit_once("::")?;
    let (_, state) = version.rsplit_once(':')?;
    LifecycleState::named(state)
}

/// A move the console offers from a state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    /// `set_lifecycle_state` to the state, keeping the identifier.
    Set(LifecycleState),
    /// A new version in the state, under the identifier it requires.
    NewVersion(LifecycleState),
    /// The upload of the version a trusted signer published.
    Publish,
}

/// The moves the console offers from `from`.
#[must_use]
pub fn moves(from: LifecycleState) -> Vec<Move> {
    // NOTE: docs/architecture.md section 12: a signer publishes a release candidate,
    // so the console offers no move from `development` straight to `published`.
    match from {
        LifecycleState::Development => vec![
            Move::NewVersion(LifecycleState::ReleaseCandidate),
            Move::Set(LifecycleState::Rejected),
        ],
        LifecycleState::ReleaseCandidate => vec![
            Move::Publish,
            Move::NewVersion(LifecycleState::Development),
            Move::Set(LifecycleState::Rejected),
        ],
        LifecycleState::Published => vec![Move::Set(LifecycleState::Deprecated)],
        LifecycleState::Deprecated | LifecycleState::Rejected => Vec::new(),
    }
}

/// The version label the new version in `state` is offered under, from
/// the release part of `label`: the first `rc` or `beta` of that release.
#[must_use]
pub fn offered_label(label: &str, state: LifecycleState) -> String {
    let release = label.split_once('-').map_or(label, |(release, _)| release);
    match state {
        LifecycleState::ReleaseCandidate => format!("{release}-rc.1"),
        LifecycleState::Development => format!("{release}-beta.1"),
        LifecycleState::Published | LifecycleState::Deprecated | LifecycleState::Rejected => {
            release.to_owned()
        }
    }
}

/// The draft's JSON `definition` of an artefact of `kind` as a new version
/// under `id` in `state`: its identifier and lifecycle state replaced and
/// its `authentication` left out; `None` when it holds neither member.
#[expect(
    clippy::disallowed_types,
    reason = "the wire seam: the draft's JSON is edited as the server will read it"
)]
#[must_use]
pub fn versioned(
    definition: &str,
    kind: ArtefactKind,
    id: &str,
    state: LifecycleState,
) -> Option<Box<RawValue>> {
    let mut document: serde_json::Value = serde_json::from_str(definition).ok()?;
    let members = document.as_object_mut()?;
    // NOTE: PROC 2.0.0 draft, `WORK_PLAN.definition_id`, and CDS 3.0.0 draft,
    // `DECISION_MODULE.id`: each holds its identifier in `value`.
    let id_member = match kind {
        ArtefactKind::Tp => "definition_id",
        ArtefactKind::Cds => "id",
    };
    let identifier = members.get_mut(id_member)?.as_object_mut()?;
    identifier.get("value")?.as_str()?;
    identifier.insert(String::from("value"), serde_json::Value::from(id));
    let description = members.get_mut("description")?.as_object_mut()?;
    description.get("lifecycle_state")?.as_str()?;
    description.insert(
        String::from("lifecycle_state"),
        serde_json::Value::from(state.as_str()),
    );
    members.remove("authentication");
    serde_json::value::to_raw_value(&document).ok()
}

/// Returns the More menu of an artefact in `state` at the tag `tag`, and
/// the confirmation each of its items opens.
///
/// It holds only the moves `set_lifecycle_state` serves from the state, to
/// `rejected` or to `deprecated`, each a destructive item last (FerroUI
/// family rule 7). A retired artefact, one whose state did not read and one
/// in a state with no such move have no menu.
#[must_use]
pub fn more(
    locale: &Locale,
    id: &str,
    (state, tag): (Option<LifecycleState>, Option<&str>),
    retired: bool,
) -> (Option<Menu>, Html) {
    let (Some(state), Some(tag)) = (state, tag) else {
        return (None, Html::empty());
    };
    // NOTE: docs/architecture.md section 25.10: a retired artefact stays readable and
    // nothing new starts from it, so no lifecycle move is offered.
    if retired {
        return (None, Html::empty());
    }
    let set: Vec<LifecycleState> = moves(state)
        .into_iter()
        .filter_map(|offer| match offer {
            Move::Set(to) => Some(to),
            Move::NewVersion(_) | Move::Publish => None,
        })
        .collect();
    if set.is_empty() {
        return (None, Html::empty());
    }
    let items = set
        .iter()
        .map(|to| {
            Item::new(Action::new(
                Some(Glyph::BAN),
                tr(locale, set_words(*to).0),
                Act::Dialog(dialog_id(*to)),
            ))
        })
        .collect();
    let dialogs = Html::join(set.into_iter().map(|to| {
        let (words, question, message) = set_words(to);
        confirm_dialog(
            locale,
            Confirmation {
                id: dialog_id(to).into(),
                title: tr(locale, question).into(),
                message: tr(locale, message).into(),
            },
            Stakes::Danger,
            Some(ConfirmForm {
                action: artefact_change(id, ArtefactChange::Lifecycle),
                fields: hidden("state", to.as_str()).then(hidden("tag", tag)),
            }),
            submit(Variant::Destructive, &tr(locale, words), None),
        )
    }));
    let menu = Menu::new(
        "definition-more",
        tr(locale, Msg::DefinitionMore),
        Vec::new(),
    )
    .destructive(items);
    (Some(menu), dialogs)
}

/// The id of the confirmation of the move to `to`.
fn dialog_id(to: LifecycleState) -> String {
    format!("lifecycle-{}", to.as_str())
}

/// The words of the move to `to`, the question its confirmation asks and
/// what confirming does.
const fn set_words(to: LifecycleState) -> (Msg, Msg, Msg) {
    match to {
        LifecycleState::Rejected => (Msg::RejectVersion, Msg::RejectQuestion, Msg::RejectMessage),
        LifecycleState::Development
        | LifecycleState::ReleaseCandidate
        | LifecycleState::Published
        | LifecycleState::Deprecated => (
            Msg::DeprecateVersion,
            Msg::DeprecateQuestion,
            Msg::DeprecateMessage,
        ),
    }
}

/// The steps of the drafts' lifecycle with `state` current: the states
/// before it done and the ones after it waiting, or, for a rejected
/// artefact, every release step skipped and the rejection failed.
#[must_use]
pub fn steps(locale: &Locale, state: LifecycleState) -> Lifecycle {
    let line = [
        LifecycleState::Development,
        LifecycleState::ReleaseCandidate,
        LifecycleState::Published,
        LifecycleState::Deprecated,
    ];
    let at = line.iter().position(|each| *each == state);
    let mut steps: Vec<Step> = line
        .iter()
        .enumerate()
        .map(|(index, each)| {
            let standing = match at {
                None => StepState::Skipped,
                Some(at) if index < at => StepState::Done,
                Some(at) if index == at => StepState::Current,
                Some(_) => StepState::Waiting,
            };
            Step::new(standing, tr(locale, words(*each)), String::new())
        })
        .collect();
    let rejected = if state == LifecycleState::Rejected {
        StepState::Failed
    } else {
        StepState::Skipped
    };
    steps.push(Step::new(
        rejected,
        tr(locale, words(LifecycleState::Rejected)),
        String::new(),
    ));
    Lifecycle {
        label: tr(locale, Msg::LifecycleLabel),
        steps,
    }
}

/// Returns the form that loads the artefact `id` again as a new version in
/// `to`, its label offered from `artefact`'s or kept from a refused post.
#[must_use]
pub fn version_form(
    locale: &Locale,
    id: &str,
    (artefact, to): (&Artefact, LifecycleState),
    kept: Option<&Refusal>,
) -> Html {
    let field_id = format!("version-{}", to.as_str());
    let offered = offered_label(&artefact.version_label, to);
    let value = kept
        .and_then(|kept| kept.kept("version"))
        .unwrap_or(&offered);
    let words = if to == LifecycleState::ReleaseCandidate {
        Msg::LoadReleaseCandidate
    } else {
        Msg::LoadDevelopment
    };
    let error = field_error(locale, kept, (&field_id, "version"));
    let invalid = error.is_some();
    form(
        &artefact_change(id, ArtefactChange::Version),
        hidden("state", to.as_str())
            .then(
                Field::new(field_id.clone(), tr(locale, Msg::NewVersionLabel))
                    .help(tr(locale, Msg::NewVersionHelp))
                    .after(error.unwrap_or_else(Html::empty))
                    .view(text_input(&field_id, "version", value, (true, invalid))),
            )
            .then(submit(Variant::Primary, &tr(locale, words), None)),
    )
}

/// The largest signed version the publication field reads, in bytes.
const MAX_PUBLISHED_BYTES: u64 = 4 * 1024 * 1024;

/// The extensions of a signed version.
const PUBLISHED_KINDS: &[&str] = &[".json"];

/// Returns the publication of the release candidate `id`: the signer's step
/// and the upload of the version they signed, its refusal drawn on it.
#[must_use]
pub fn publication(locale: &Locale, id: &str, kept: Option<&Refusal>) -> Html {
    let upload = Upload {
        id: "published",
        label: tr(locale, Msg::PublishedVersion).into(),
        choose: tr(locale, Msg::ChoosePublished).into(),
        accept: PUBLISHED_KINDS,
        max_bytes: MAX_PUBLISHED_BYTES,
        placeholder: "{".into(),
        words: UploadWords::of(locale, PUBLISHED_KINDS, MAX_PUBLISHED_BYTES),
    };
    let text = kept
        .and_then(|kept| kept.kept("published-text"))
        .unwrap_or_default();
    let refused = kept
        .filter(|kept| kept.field == Some("published-text"))
        .map(|kept| tr(locale, kept.words));
    notice_text(
        Tone::Info,
        Announce::Status,
        tr(locale, Msg::PublicationLead),
    )
    .then(form(
        &artefact_change(id, ArtefactChange::Publication),
        upload_field(
            &upload,
            Sending {
                text,
                busy: false,
                refusal: refused.as_deref(),
            },
        )
        .then(submit(
            Variant::Primary,
            &tr(locale, Msg::LoadPublished),
            None,
        )),
    ))
}

/// What a lifecycle move posts.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Moving {
    /// The state to move to.
    state: String,
    /// The artefact's entity tag when the page was drawn.
    tag: String,
}

/// `POST /definitions/{id}/lifecycle`: moves the artefact to `rejected` or
/// `deprecated` under `If-Match` on the tag the page was drawn with.
pub async fn set_state(
    visit: Visit,
    Path(id): Path<String>,
    Submitted(moving): Submitted<Moving>,
) -> Response {
    let to = LifecycleState::named(&moving.state)
        .filter(|to| matches!(to, LifecycleState::Rejected | LifecycleState::Deprecated));
    let Some(to) = to else {
        return draw(
            &visit,
            &id,
            ArtefactTab::Overview,
            Some(Refusal::field("state", Msg::MoveUnknown)),
        )
        .await;
    };
    let result = visit
        .state()
        .ferrotask()
        .move_lifecycle(&visit.token, &id, &moving.tag, to.as_str())
        .await;
    answer(
        &visit,
        (&id, ArtefactTab::Overview),
        result.map(|()| Done::Moved),
        Msg::MoveRefused,
        Vec::new(),
    )
    .await
}

/// What a new version posts.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Versioning {
    /// The state of the new version.
    state: String,
    /// The version label of the new version.
    version: String,
}

/// Whether `label` can stand as a version label: one token of visible
/// ASCII, which the server then checks against the identifier grammar.
fn plain_label(label: &str) -> bool {
    !label.is_empty() && label.chars().all(|c| c.is_ascii_graphic())
}

/// `POST /definitions/{id}/version`: loads the artefact again as a new
/// version in `development` or `release_candidate`, under the identifier
/// whose version label the form names, and opens it.
pub async fn new_version(
    visit: Visit,
    Path(id): Path<String>,
    Submitted(versioning): Submitted<Versioning>,
) -> Response {
    let label = versioning.version.trim().to_owned();
    let kept = vec![("version", label.clone())];
    let to = LifecycleState::named(&versioning.state).filter(|to| {
        matches!(
            to,
            LifecycleState::Development | LifecycleState::ReleaseCandidate
        )
    });
    let Some(to) = to else {
        return draw(
            &visit,
            &id,
            ArtefactTab::Overview,
            Some(Refusal::field("state", Msg::MoveUnknown)),
        )
        .await;
    };
    if !plain_label(&label) {
        let refusal = Refusal::field("version", Msg::VersionLabelRequired).keeping(kept);
        return draw(&visit, &id, ArtefactTab::Overview, Some(refusal)).await;
    }
    let client = visit.state().ferrotask();
    let read = match client.tagged_definition(&visit.token, &id).await {
        Ok(tagged) => tagged.described,
        Err(error) => return refused(&visit, &error),
    };
    let artefact = &read.artefact;
    let new_id = artefact
        .declared_id
        .strip_suffix(artefact.version_label.as_str())
        .map(|prefix| format!("{prefix}{label}"));
    let body = new_id
        .as_deref()
        .and_then(|new_id| versioned(read.definition.get(), artefact.kind, new_id, to));
    let Some(body) = body else {
        let refusal = Refusal::field("version", Msg::DefinitionUnread).keeping(kept);
        return draw(&visit, &id, ArtefactTab::Overview, Some(refusal)).await;
    };
    match client.load(&visit.token, &body).await {
        Ok(loaded) => done(&crate::paths::artefact(&loaded), Done::Loaded),
        Err(error) => {
            answer(
                &visit,
                (&id, ArtefactTab::Overview),
                Err(error),
                Msg::VersionRefused,
                kept,
            )
            .await
        }
    }
}

/// What the publication posts.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Publishing {
    /// The signed published version, the draft's JSON.
    #[serde(rename = "published-text")]
    text: String,
}

/// `POST /definitions/{id}/publication`: loads the published version a
/// trusted signer made of the release candidate, and opens it.
pub async fn publish(
    visit: Visit,
    Path(id): Path<String>,
    Submitted(publishing): Submitted<Publishing>,
) -> Response {
    let kept = vec![("published-text", publishing.text.clone())];
    let Ok(body) = RawValue::from_string(publishing.text.clone()) else {
        let refusal = Refusal::field("published-text", Msg::ValueNotJson).keeping(kept);
        return draw(&visit, &id, ArtefactTab::Overview, Some(refusal)).await;
    };
    // NOTE: PROC 2.0.0 draft, "Approval and publication", and rule D9: the server
    // refuses a published version with no verified signature or no approval.
    match visit.state().ferrotask().load(&visit.token, &body).await {
        Ok(loaded) => done(&crate::paths::artefact(&loaded), Done::Loaded),
        Err(error) => {
            answer(
                &visit,
                (&id, ArtefactTab::Overview),
                Err(error),
                Msg::PublicationRefused,
                kept,
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use ferrotask_operator_api::lifecycle::LifecycleState;
    use ferrotask_operator_api::settings::schema::ArtefactKind;

    use super::{Move, moves, offered_label, tagged_state, versioned};

    #[test]
    fn a_tag_names_the_state_after_the_hash() {
        assert_eq!(
            Some(LifecycleState::ReleaseCandidate),
            tagged_state(
                "\"org.example::openEHR-PROC-WORK_PLAN.a.v1.0.0-rc.1::ab12:release_candidate\""
            )
        );
        assert_eq!(None, tagged_state("\"x::ab12:unknown\""));
        assert_eq!(None, tagged_state("x::ab12:published"));
        assert_eq!(None, tagged_state("\"no-version\""));
    }

    #[test]
    fn each_state_offers_the_moves_the_drafts_admit() {
        assert_eq!(
            vec![
                Move::NewVersion(LifecycleState::ReleaseCandidate),
                Move::Set(LifecycleState::Rejected)
            ],
            moves(LifecycleState::Development)
        );
        assert_eq!(
            vec![
                Move::Publish,
                Move::NewVersion(LifecycleState::Development),
                Move::Set(LifecycleState::Rejected)
            ],
            moves(LifecycleState::ReleaseCandidate)
        );
        assert_eq!(
            vec![Move::Set(LifecycleState::Deprecated)],
            moves(LifecycleState::Published)
        );
        assert_eq!(Vec::<Move>::new(), moves(LifecycleState::Deprecated));
        assert_eq!(Vec::<Move>::new(), moves(LifecycleState::Rejected));
    }

    #[test]
    fn a_new_version_is_offered_under_the_first_label_of_its_state() {
        assert_eq!(
            "1.2.0-rc.1",
            offered_label("1.2.0-alpha.3", LifecycleState::ReleaseCandidate)
        );
        assert_eq!(
            "1.2.0-beta.1",
            offered_label("1.2.0-rc.2", LifecycleState::Development)
        );
    }

    #[test]
    fn a_new_version_replaces_the_identifier_and_the_state() {
        let plan = r#"{"_type":"WORK_PLAN","definition_id":{"_type":"DEFINITION_ID","value":"org.example::openEHR-PROC-WORK_PLAN.a.v1.0.0-alpha"},"description":{"lifecycle_state":"development"}}"#;
        let new = versioned(
            plan,
            ArtefactKind::Tp,
            "org.example::openEHR-PROC-WORK_PLAN.a.v1.0.0-rc.1",
            LifecycleState::ReleaseCandidate,
        )
        .expect("the plan reads");
        assert!(new.get().contains("v1.0.0-rc.1"), "{}", new.get());
        assert!(new.get().contains("\"release_candidate\""), "{}", new.get());
        let module = r#"{"_type":"DECISION_MODULE","id":{"value":"org.example::m.v1.0.0-rc.1"},"description":{"lifecycle_state":"release_candidate"},"authentication":{"digest":"x"}}"#;
        let new = versioned(
            module,
            ArtefactKind::Cds,
            "org.example::m.v1.0.0-beta.1",
            LifecycleState::Development,
        )
        .expect("the module reads");
        assert!(new.get().contains("m.v1.0.0-beta.1"));
        assert!(
            !new.get().contains("authentication"),
            "no signature is kept"
        );
    }

    #[test]
    fn a_definition_with_no_identifier_or_state_is_not_versioned() {
        for broken in [
            "[]",
            r#"{"description":{"lifecycle_state":"development"}}"#,
            r#"{"id":{"value":"x"}}"#,
            r#"{"id":{"value":"x"},"description":{}}"#,
        ] {
            assert!(
                versioned(broken, ArtefactKind::Cds, "y", LifecycleState::Development).is_none(),
                "{broken}"
            );
        }
    }
}
