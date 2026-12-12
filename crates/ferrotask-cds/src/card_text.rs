// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A card text read by the `card-text` rule of the CDS 3.0.0 draft's
//! grammar (masterA, "Card texts"): literal text, placeholders `{name}`,
//! and the escaped braces `{{` and `}}`, which render as one brace.

use ferrotask_tp::id::is_name;

/// One part of a card text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Segment {
    /// Text as it renders, each escaped brace already one brace.
    Text(String),
    /// A placeholder, by the name it holds.
    Placeholder(String),
}

/// Reads `text` by the `card-text` rule, left to right, so `{{` always
/// matches the escaped brace first.
///
/// # Errors
///
/// Why the text is no card text: a lone `}`, an unclosed `{`, or braces
/// around something that is no name.
pub(crate) fn segments(text: &str) -> Result<Vec<Segment>, String> {
    let mut found = Vec::new();
    let mut literal = String::new();
    let mut rest = text;
    while let Some(index) = rest.find(['{', '}']) {
        let (head, tail) = rest.split_at(index);
        literal.push_str(head);
        if let Some(after) = tail.strip_prefix("{{") {
            literal.push('{');
            rest = after;
            continue;
        }
        if let Some(after) = tail.strip_prefix("}}") {
            literal.push('}');
            rest = after;
            continue;
        }
        let Some(inner) = tail.strip_prefix('{') else {
            return Err("a card text holds a lone `}`".to_owned());
        };
        let Some((name, after)) = inner.split_once('}') else {
            return Err("a card text holds an unclosed `{`".to_owned());
        };
        if !is_name(name) {
            return Err(format!("`{{{name}}}` is no placeholder"));
        }
        if !literal.is_empty() {
            found.push(Segment::Text(std::mem::take(&mut literal)));
        }
        found.push(Segment::Placeholder(name.to_owned()));
        rest = after;
    }
    literal.push_str(rest);
    if !literal.is_empty() {
        found.push(Segment::Text(literal));
    }
    Ok(found)
}

/// Returns the placeholders of `text`, in order.
///
/// # Errors
///
/// As [`segments`].
pub(crate) fn placeholders(text: &str) -> Result<Vec<String>, String> {
    Ok(segments(text)?
        .into_iter()
        .filter_map(|segment| match segment {
            Segment::Placeholder(name) => Some(name),
            Segment::Text(_) => None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{Segment, placeholders, segments};

    #[test]
    fn escaped_braces_are_text_and_a_placeholder_is_a_name() {
        assert_eq!(
            Ok(vec![
                Segment::Text("Score ".to_owned()),
                Segment::Placeholder("score".to_owned()),
                Segment::Text(" of {name}".to_owned()),
            ]),
            segments("Score {score} of {{name}}")
        );
        assert_eq!(Ok(Vec::<String>::new()), placeholders("{{a}}"));
    }

    #[test]
    fn a_text_off_the_rule_is_refused() {
        assert!(segments("a } b").is_err());
        assert!(segments("a { b").is_err());
        assert!(segments("{not a name}").is_err());
    }
}
