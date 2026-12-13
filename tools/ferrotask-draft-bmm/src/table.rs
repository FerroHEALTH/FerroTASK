// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The class table and the enumeration table both drafts write, and the
//! schema objects read from them.
//!
//! A class table opens with `4+h|*NAME*`, optionally followed by
//! `(abstract)` and `, inherits` its ancestors, then a `4+|` description, an
//! attribute row `` |`name` |`Type` |1..1 |Meaning `` per attribute, and the
//! `4+h|Functions` and `4+h|Invariants` sections. An enumeration table opens
//! with `2+h|*NAME* enumeration`, then a `2+|` description and one row per
//! item, `` |`item` |Meaning ``, or one `` 2+|`a`, `b` `` row of items.

use crate::bmm::{self, ClassParts, Generics, upsert};
use crate::json::{Json, Obj};
use crate::text::{backticked, first_sentence, without_backticks};

/// What differs between the two drafts' schemas.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Flavour {
    /// The generic roots a property may have besides `List`.
    pub(crate) generics: Generics,
    /// Whether a function's generic parameters and result are written as
    /// such, with a type parameter `T` widened to its constraint.
    pub(crate) generic_functions: bool,
}

/// True for a character of a feature name: `a` to `z`, a digit or `_`.
pub(crate) fn is_name(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'
}

fn is_class_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// A class table's header line, `4+h|*NAME*` and what follows it.
pub(crate) fn class_header(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("4+h|*")?;
    let (name, after) = rest.split_once('*')?;
    is_class_name(name).then_some((name, after))
}

/// An enumeration table's header line, `2+h|*NAME* enumeration`.
pub(crate) fn enumeration_header(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("2+h|*")?;
    let name = rest.strip_suffix("* enumeration")?;
    is_class_name(name).then_some(name)
}

/// The lines of the table whose header is at `at`, up to its closing `|===`,
/// the header excluded.
pub(crate) fn body<'a>(lines: &'a [&'a str], at: usize) -> &'a [&'a str] {
    let start = at.saturating_add(1);
    let end = lines
        .iter()
        .skip(start)
        .position(|l| l.starts_with("|==="))
        .map_or(lines.len(), |k| start.saturating_add(k));
    lines.get(start..end).unwrap_or_default()
}

/// Why an enumeration table could not be read.
#[derive(Debug, thiserror::Error)]
pub(crate) enum EnumerationError {
    /// A row holds no item, or an item that is neither a feature name nor
    /// a class name.
    #[error("the row `{0}` holds no item the reader can read")]
    Row(String),
    /// The table lists no item.
    #[error("the table lists no item")]
    Empty,
}

/// True for an enumeration item: a feature name such as `draft_entry`, or
/// a class name such as `ADMIN_ENTRY`.
fn is_item(token: &str) -> bool {
    !token.is_empty() && (token.chars().all(is_name) || is_class_name(token))
}

/// The item of a cell that holds one backticked item and nothing else.
fn item(cell: &str) -> Option<String> {
    let token = cell.trim().strip_prefix('`')?.strip_suffix('`')?;
    is_item(token).then(|| token.to_owned())
}

/// The items of one table row: `` |`item` |Meaning `` or `` 2+|`a`, `b` ``.
fn row_items(line: &str) -> Result<Vec<String>, EnumerationError> {
    let unread = || EnumerationError::Row(line.to_owned());
    if let Some(list) = line.strip_prefix("2+|") {
        return list
            .split(',')
            .map(|cell| item(cell).ok_or_else(unread))
            .collect();
    }
    let rest = line.strip_prefix('|').ok_or_else(unread)?;
    let first = rest.split(" |").next().unwrap_or_default();
    item(first).map(|i| vec![i]).ok_or_else(unread)
}

/// One enumeration from its table body, which ends at the next
/// enumeration header when one table holds several.
///
/// # Errors
/// Returns an error when a row after the description holds no item the
/// reader can read, or when the table lists no item.
pub(crate) fn enumeration(name: &str, block: &[&str]) -> Result<Json, EnumerationError> {
    let end = block
        .iter()
        .position(|l| enumeration_header(l).is_some())
        .unwrap_or(block.len());
    let block = block.get(..end).unwrap_or_default();
    let doc = block
        .first()
        .and_then(|l| l.strip_prefix("2+|"))
        .map(first_sentence)
        .unwrap_or_default();
    let mut items = Vec::new();
    for line in block.iter().skip(1).filter(|l| !l.trim().is_empty()) {
        items.extend(row_items(line)?);
    }
    if items.is_empty() {
        return Err(EnumerationError::Empty);
    }
    Ok(bmm::enumeration(name, doc, &items))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Attributes,
    Functions,
    Invariants,
}

/// One class definition from its header remainder and its table body.
pub(crate) fn class(name: &str, header_rest: &str, block: &[&str], flavour: Flavour) -> Json {
    let mut parts = ClassParts {
        name: name.to_owned(),
        ..ClassParts::default()
    };
    parts.is_abstract = header_rest.contains("(abstract)");
    if let Some((_, after)) = header_rest.split_once("inherits") {
        parts.ancestors = backticked(after, |c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '<' | '>')
        });
    }
    if let Some(desc) = block.first().and_then(|l| l.strip_prefix("4+|")) {
        parts.documentation = first_sentence(desc);
    }
    let mut section = Section::Attributes;
    for line in block.iter().skip(1) {
        if line.starts_with("4+h|Functions") {
            section = Section::Functions;
            continue;
        }
        if line.starts_with("4+h|Invariants") {
            section = Section::Invariants;
            continue;
        }
        if section == Section::Invariants {
            if let Some((inv, text)) = invariant(line) {
                upsert(&mut parts.invariants, &inv, Json::str(text));
            }
            continue;
        }
        if !line.starts_with("|`") {
            continue;
        }
        let cells: Vec<&str> = line.split(" |").collect();
        let (Some(head), Some(ty), Some(card), Some(_)) =
            (cells.first(), cells.get(1), cells.get(2), cells.get(3))
        else {
            continue;
        };
        let head = head.get(1..).unwrap_or_default();
        let ty = ty.trim().trim_matches('`');
        let card = card.trim();
        let doc = first_sentence(&cells.get(3..).unwrap_or_default().join(" |"));
        match section {
            Section::Attributes => {
                if let Some(attr) = attribute_name(head) {
                    let p = bmm::property(attr, &widen(ty, flavour), card, doc, flavour.generics);
                    upsert(&mut parts.properties, attr, p);
                }
            }
            Section::Functions => {
                if let Some((f, params)) = function_head(head) {
                    let def = function(f, params, &widen(ty, flavour), card, doc, flavour);
                    upsert(&mut parts.functions, f, def);
                }
            }
            Section::Invariants => {}
        }
    }
    parts.into_json()
}

/// A type with its type parameter widened to its constraint, where the
/// flavour writes generic functions.
fn widen(t: &str, flavour: Flavour) -> String {
    let t = t.trim().trim_matches('`');
    if !flavour.generic_functions {
        return t.to_owned();
    }
    if t == "T" {
        return "Any".to_owned();
    }
    t.replace("Interval<T>", "Interval<Ordered>")
        .replace("List<T>", "List<Any>")
}

/// The name in an attribute cell `` `name` ``; `None` for an inherited row.
fn attribute_name(head: &str) -> Option<&str> {
    let name = head.strip_prefix('`')?.strip_suffix('`')?;
    (!name.is_empty() && name.chars().all(is_name)).then_some(name)
}

/// The name and the parameter text of a function cell `` `name` (params) ``.
fn function_head(head: &str) -> Option<(&str, &str)> {
    let rest = head.strip_prefix('`')?;
    let (name, rest) = rest.split_once('`')?;
    let params = rest.strip_prefix(" (")?.strip_suffix(')')?;
    (!name.is_empty() && name.chars().all(is_name)).then_some((name, params))
}

/// The parameters of a function cell such as ``a, b: `T`, c: `U` ``, in
/// order, each with its type.
fn parameters(params: &str) -> Vec<(String, String)> {
    let chars: Vec<char> = params.chars().collect();
    let mut out = Vec::new();
    let mut p = 0;
    while p < chars.len() {
        if let Some((names, ty, end)) = parameter_group(&chars, p) {
            out.extend(names.into_iter().map(|n| (n, ty.clone())));
            p = end;
        } else {
            p = p.saturating_add(1);
        }
    }
    out
}

/// One group such as ``a, b: `T` `` starting at `p`: its names, its type
/// and the index after its closing backtick.
fn parameter_group(chars: &[char], p: usize) -> Option<(Vec<String>, String, usize)> {
    let mut names = Vec::new();
    let mut k = p;
    loop {
        let start = k;
        while chars.get(k).copied().is_some_and(is_name) {
            k = k.saturating_add(1);
        }
        if k == start {
            return None;
        }
        names.push(chars.get(start..k)?.iter().collect::<String>());
        let rest: String = chars.get(k..)?.iter().take(3).collect();
        if rest == ": `" {
            k = k.saturating_add(3);
            break;
        }
        if rest.starts_with(", ") {
            k = k.saturating_add(2);
            continue;
        }
        return None;
    }
    let start = k;
    while chars.get(k).is_some_and(|c| *c != '`') {
        k = k.saturating_add(1);
    }
    if k == start || chars.get(k) != Some(&'`') {
        return None;
    }
    let ty: String = chars.get(start..k)?.iter().collect();
    Some((names, ty, k.saturating_add(1)))
}

/// One function definition.
fn function(name: &str, params: &str, ty: &str, card: &str, doc: String, flavour: Flavour) -> Json {
    let ps = parameters(params);
    let mut members: Vec<(String, Json)> = Vec::new();
    for (n, t) in &ps {
        let t = widen(t, flavour);
        upsert(
            &mut members,
            n,
            bmm::parameter(n, &t, flavour.generic_functions),
        );
    }
    Obj::default()
        .put("name", Json::str(name))
        .put("documentation", Json::str(doc))
        .put_some(
            "parameters",
            (!members.is_empty()).then_some(Json::Obj(members)),
        )
        .put("result", bmm::result_type(ty, flavour.generic_functions))
        .put_some("is_nullable", (card == "0..1").then_some(Json::Bool(true)))
        .done()
}

/// An invariant row `` 4+|`Inv_name`: text ``.
fn invariant(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("4+|`")?;
    let (name, text) = rest.split_once("`: ")?;
    let suffix = name.strip_prefix("Inv_")?;
    (!suffix.is_empty() && suffix.chars().all(is_name))
        .then(|| (name.to_owned(), without_backticks(text).trim().to_owned()))
}

#[cfg(test)]
mod tests {
    use super::{EnumerationError, enumeration};
    use crate::json::render;

    fn items(block: &[&str]) -> Result<String, EnumerationError> {
        enumeration("E", block).map(|j| render(&j, 0))
    }

    #[test]
    fn keeps_upper_case_items() {
        let json = items(&[
            "2+|The RM entry classes.",
            "|`OBSERVATION` |`OBSERVATION`.",
            "|`ADMIN_ENTRY` |`ADMIN_ENTRY`.",
        ])
        .expect("upper-case items should read");
        assert!(
            json.contains("\"OBSERVATION\"") && json.contains("\"ADMIN_ENTRY\""),
            "both class-name items are kept: {json}"
        );
    }

    #[test]
    fn reads_rows_and_lists() {
        let rows = items(&[
            "2+|Kinds.",
            "|`draft_entry` |A draft.",
            "",
            "|`plan_activation` |A plan.",
        ])
        .expect("feature-name rows should read");
        assert!(rows.contains("\"draft_entry\"") && rows.contains("\"plan_activation\""));
        let list =
            items(&["2+|Kinds.", "2+|`individual`, `group`"]).expect("a list row should read");
        assert!(list.contains("\"individual\"") && list.contains("\"group\""));
    }

    #[test]
    fn refuses_an_unread_row_and_an_empty_table() {
        assert!(
            matches!(
                items(&["2+|Kinds.", "|`Mixed_Case` |No."]),
                Err(EnumerationError::Row(_))
            ),
            "a mixed-case item is refused"
        );
        assert!(
            matches!(
                items(&["2+|Kinds.", "|plain |No."]),
                Err(EnumerationError::Row(_))
            ),
            "a cell without backticks is refused"
        );
        assert!(
            matches!(
                items(&["2+|Kinds.", "2+|`a`, b"]),
                Err(EnumerationError::Row(_))
            ),
            "a list with an unread item is refused"
        );
        assert!(
            matches!(items(&["2+|Kinds."]), Err(EnumerationError::Empty)),
            "a table with no item is refused"
        );
    }
}
