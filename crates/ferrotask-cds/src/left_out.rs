// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! What an evaluation left out of what its module asked for, and the card
//! that says so.
//!
//! The retrieve passes over an entry in a version that is not complete and
//! an entry about another person (CDS 3.0.0 draft master06, "Candidates,
//! rows and the anchor"). An unknown value satisfies no condition, so a
//! rule that read nothing else is silent, and an answer without a card
//! would read as nothing to report. [`LeftOut::card`] answers that with one
//! CDS Hooks card of indicator `info`: counts and kinds, and no clinical
//! value. No specification governs what the card says: our own design
//! (`docs/architecture.md` section 11.2).

use std::collections::BTreeSet;

use ferrotask_cds_hooks::response::{Card, Indicator, Source};
use openehr_cds::draft::cds_3_0::result::evaluation_result::EvaluationResult;

/// The entries left out, each by its document and its position there, and
/// the names that stayed without a value because of it.
///
/// Two requirements that ask for one entry leave it out once. The type has
/// no `Debug`, since it holds the identifiers of a patient's documents.
#[derive(Default)]
pub(crate) struct Gathered {
    /// The entries in a version that is not complete.
    pub(crate) unfinished: BTreeSet<(String, u32)>,
    /// The entries in an inactive version.
    pub(crate) inactive: BTreeSet<(String, u32)>,
    /// The entries about another person than the subject of the EHR, where
    /// the subject has no finished entry of their own.
    pub(crate) other_subject: BTreeSet<(String, u32)>,
    /// The data requirements left without a present value while an
    /// unfinished or inactive entry of theirs was left out, and the inputs
    /// they fill.
    pub(crate) unread: BTreeSet<String>,
}

impl Gathered {
    /// Whether an entry was left out that, once finished or active, could
    /// give the patient a value.
    pub(crate) fn withholds(&self) -> bool {
        !self.unfinished.is_empty() || !self.inactive.is_empty()
    }

    /// Adds what `other` gathered.
    pub(crate) fn extend(&mut self, other: Self) {
        self.unfinished.extend(other.unfinished);
        self.inactive.extend(other.inactive);
        self.other_subject.extend(other.other_subject);
        self.unread.extend(other.unread);
    }

    /// Returns the counts of what was left out of the evaluation that gave
    /// `result`.
    pub(crate) fn of(&self, result: &EvaluationResult) -> LeftOut {
        LeftOut {
            unfinished: documents(&self.unfinished),
            inactive: documents(&self.inactive),
            other_subject: self.other_subject.len(),
            undecided: self.silenced(result),
        }
    }

    /// Whether `result` states an input, a condition, a rule or an output
    /// that stayed without an answer because of an unread name.
    fn silenced(&self, result: &EvaluationResult) -> bool {
        // NOTE: CDS draft master10, `reasons`: a name read through an import carries the import's alias before a dot.
        let unread = |name: &String| {
            self.unread
                .contains(name.rsplit('.').next().unwrap_or(name.as_str()))
        };
        let named = |reasons: &Option<Vec<String>>| reasons.iter().flatten().any(unread);
        result.unmet_requirements.iter().flatten().any(unread)
            || result
                .applicability
                .iter()
                .flatten()
                .any(|condition| named(&condition.reasons))
            || result
                .rule_outcomes
                .iter()
                .flatten()
                .any(|rule| named(&rule.reasons))
            || result
                .outputs
                .iter()
                .flatten()
                .any(|output| named(&output.reasons))
    }
}

/// The number of documents `entries` lie in.
fn documents(entries: &BTreeSet<(String, u32)>) -> usize {
    entries
        .iter()
        .map(|(document, _)| document)
        .collect::<BTreeSet<_>>()
        .len()
}

/// How much an evaluation left out of what its module asked for, by kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeftOut {
    /// The documents with a version that is not complete: incomplete,
    /// abandoned, or in another state or none.
    pub unfinished: usize,
    /// The documents in an inactive version.
    pub inactive: usize,
    /// The entries about another person than the subject of the EHR, where
    /// the subject has no finished entry of their own.
    pub other_subject: usize,
    /// Whether an input, a condition, a rule or an output stayed without an
    /// answer because of it.
    pub undecided: bool,
}

/// The languages the card has words in.
#[derive(Clone, Copy)]
enum Words {
    English,
    Dutch,
}

impl Words {
    /// The words of the language tag `language`: Dutch for `nl` with any
    /// subtag, and English for every other.
    fn of(language: &str) -> Self {
        match language.split('-').next() {
            Some(primary) if primary.eq_ignore_ascii_case("nl") => Self::Dutch,
            _ => Self::English,
        }
    }

    /// What was left out, one part per kind that has a count.
    fn parts(self, left: &LeftOut) -> Vec<String> {
        let nouns = match self {
            Self::English => [
                ["unfinished document", "unfinished documents"],
                ["inactive document", "inactive documents"],
                ["entry about somebody else", "entries about somebody else"],
            ],
            Self::Dutch => [
                ["onvoltooid document", "onvoltooide documenten"],
                ["inactief document", "inactieve documenten"],
                [
                    "registratie over iemand anders",
                    "registraties over iemand anders",
                ],
            ],
        };
        [left.unfinished, left.inactive, left.other_subject]
            .into_iter()
            .zip(nouns)
            .filter(|(count, _)| *count > 0)
            .map(|(count, [one, many])| format!("{count} {}", if count == 1 { one } else { many }))
            .collect()
    }

    /// The sentence that `parts` were not used, `single` for one thing.
    fn sentence(self, parts: &[String], single: bool) -> String {
        let and = match self {
            Self::English => " and ",
            Self::Dutch => " en ",
        };
        let list = match parts.split_last() {
            Some((last, before)) if !before.is_empty() => {
                format!("{}{and}{last}", before.join(", "))
            }
            _ => parts.concat(),
        };
        match (self, single) {
            (Self::English, true) => format!("{list} was not used"),
            (Self::English, false) => format!("{list} were not used"),
            (Self::Dutch, true) => format!("{list} is niet gebruikt"),
            (Self::Dutch, false) => format!("{list} zijn niet gebruikt"),
        }
    }

    /// What the module could not say: nothing at all, or a part of it when
    /// it gave another card.
    const fn silent(self, given: bool) -> &'static str {
        match (self, given) {
            (Self::English, false) => "No advice could be given: ",
            (Self::English, true) => "Some rules gave no advice: ",
            (Self::Dutch, false) => "Geen advies mogelijk: ",
            (Self::Dutch, true) => "Deels geen advies: ",
        }
    }

    /// Which entries an evaluation reads.
    const fn detail(self) -> &'static str {
        match self {
            Self::English => "Only finished documents about the patient are used.",
            Self::Dutch => "Alleen voltooide documenten over de patiënt worden gebruikt.",
        }
    }
}

impl LeftOut {
    /// Returns the card that says what was left out, in `language`, with
    /// the module's title `source` as its source; `None` when nothing was
    /// left out. `given` is whether the call answers another card.
    ///
    /// It carries no `uuid`: feedback answers a card a module emitted.
    #[must_use]
    pub fn card(&self, source: String, language: &str, given: bool) -> Option<Card> {
        let words = Words::of(language);
        let parts = words.parts(self);
        if parts.is_empty() {
            return None;
        }
        let single = [self.unfinished, self.inactive, self.other_subject]
            .into_iter()
            .fold(0_usize, usize::saturating_add)
            == 1;
        let silent = if self.undecided {
            words.silent(given)
        } else {
            ""
        };
        // NOTE: CDS Hooks 2.0.1, Card Attributes: `summary` is one sentence under 140 characters, `source` is required and `uuid` optional.
        Some(Card {
            uuid: None,
            summary: format!("{silent}{}", words.sentence(&parts, single)),
            detail: Some(words.detail().to_owned()),
            indicator: Indicator::Info,
            source: Source {
                label: source,
                url: None,
            },
            suggestions: Vec::new(),
            selection_behavior: None,
            override_reasons: Vec::new(),
            links: Vec::new(),
        })
    }
}
