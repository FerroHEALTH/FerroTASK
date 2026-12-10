// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The text helpers both class-table readers share.

/// The tokens written between backticks whose every character satisfies
/// `allowed`, left to right, as the text holds them.
pub(crate) fn backticked(s: &str, allowed: impl Fn(char) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(open) = rest.find('`') {
        let after = rest.get(open.saturating_add(1)..).unwrap_or_default();
        let token: String = after.chars().take_while(|c| allowed(*c)).collect();
        let tail = after.get(token.len()..).unwrap_or_default();
        if !token.is_empty() && tail.starts_with('`') {
            out.push(token);
            rest = tail.get(1..).unwrap_or_default();
        } else {
            rest = after;
        }
    }
    out
}

/// True for a character of a lower-case feature name: `a` to `z` or `_`.
pub(crate) fn is_lower_name(c: char) -> bool {
    c.is_ascii_lowercase() || c == '_'
}

/// The text with every `<<...>>` cross reference removed.
fn without_xrefs(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(open) = rest.find("<<") {
        out.push_str(rest.get(..open).unwrap_or_default());
        let after = rest.get(open.saturating_add(2)..).unwrap_or_default();
        let close = after.find('>').unwrap_or(after.len());
        let tail = after.get(close..).unwrap_or_default();
        if let Some(next) = tail.strip_prefix(">>") {
            rest = next;
        } else {
            out.push('<');
            rest = rest.get(open.saturating_add(1)..).unwrap_or_default();
        }
    }
    out.push_str(rest);
    out
}

/// The text with every run of white space followed by `()`, spaces allowed
/// inside, removed: the empty argument list of a function reference.
fn without_empty_calls(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut k = 0;
    while let Some(&c) = chars.get(k) {
        if c.is_whitespace() {
            let mut j = k;
            while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                j = j.saturating_add(1);
            }
            if chars.get(j) == Some(&'(') {
                let mut m = j.saturating_add(1);
                while chars.get(m).is_some_and(|c| c.is_whitespace()) {
                    m = m.saturating_add(1);
                }
                if chars.get(m) == Some(&')') {
                    k = m.saturating_add(1);
                    continue;
                }
            }
        }
        out.push(c);
        k = k.saturating_add(1);
    }
    out
}

/// The first sentence of a table cell, the documentation a schema carries:
/// cross references and empty argument lists removed, then the text up to
/// the first full stop that ends the text or precedes white space.
pub(crate) fn first_sentence(cell: &str) -> String {
    let t = without_empty_calls(without_xrefs(cell).trim());
    let chars: Vec<(usize, char)> = t.char_indices().collect();
    for (k, &(pos, c)) in chars.iter().enumerate() {
        if k == 0 || c != '.' {
            continue;
        }
        let ends = chars
            .get(k.saturating_add(1))
            .is_none_or(|&(_, n)| n.is_whitespace());
        if ends {
            return t.get(..=pos).unwrap_or_default().trim().to_owned();
        }
    }
    t.trim().to_owned()
}

/// The text with every backtick removed.
pub(crate) fn without_backticks(s: &str) -> String {
    s.replace('`', "")
}

/// The argument of a one-parameter type `root<arg>`, when `t` is one.
pub(crate) fn type_argument<'a>(t: &'a str, root: &str) -> Option<&'a str> {
    t.strip_prefix(root)?
        .strip_prefix('<')?
        .strip_suffix('>')
        .filter(|a| !a.is_empty())
}

#[cfg(test)]
mod tests {
    use super::{backticked, first_sentence, is_lower_name, type_argument};

    #[test]
    fn takes_the_first_sentence() {
        assert_eq!(
            first_sentence("The kind (<<_x>>). More text."),
            "The kind.",
            "a cross reference and the empty call it leaves go, and the sentence ends at the first stop"
        );
        assert_eq!(
            first_sentence("Calls `f ()` now. Next."),
            "Calls `f` now.",
            "an empty call goes"
        );
        assert_eq!(
            first_sentence("v1.2.0 is kept"),
            "v1.2.0 is kept",
            "a stop inside a word ends nothing"
        );
    }

    #[test]
    fn finds_backticked_tokens() {
        assert_eq!(
            backticked("`a_b`, `C`, `d`", is_lower_name),
            vec!["a_b".to_owned(), "d".to_owned()],
            "only tokens of the allowed characters"
        );
    }

    #[test]
    fn reads_a_type_argument() {
        assert_eq!(
            type_argument("List<List<T>>", "List"),
            Some("List<T>"),
            "the outer argument"
        );
        assert_eq!(type_argument("String", "List"), None, "no argument");
    }
}
