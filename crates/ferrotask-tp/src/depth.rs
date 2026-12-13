// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The nesting bound and the strict form of a definition, checked over the
//! bytes before the typed read, with no recursion of its own.
//!
//! Task groups, choice branches and discretionary items nest plan items,
//! and the typed read takes stack in proportion to the nesting, so a deep
//! document would exhaust the reading thread's stack. No specification
//! governs the bound: our own design (`docs/architecture.md` section 4.3).
//! The strict form refuses `null` and `[]` (PROC 2.0.0 draft,
//! "Serialisation"), which the generated codec reads as absent.

/// The deepest JSON nesting a definition may have: the document
/// itself is level 1, and each object or array inside a member adds one.
pub const MAX_DEPTH: usize = 64;

/// One open container and where its scan stands.
enum Frame {
    /// An object, with the key of the member being read.
    Object(Option<String>),
    /// An array, with the index of the element being read.
    Array(usize),
}

/// What the scan refuses before the typed read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    /// A container deeper than [`MAX_DEPTH`].
    TooDeep,
    /// A `null`.
    Null,
    /// An empty list, `[]`.
    EmptyList,
}

/// Returns the first place the document breaks its shape, with its JSON
/// pointer: a container deeper than [`MAX_DEPTH`], a `null` or a `[]`;
/// `None` when it has none of them.
///
/// The scan reads only the structure: it skips string contents and leaves
/// every other defect of the document to the typed read.
pub(crate) fn scan(json: &[u8]) -> Option<(String, Shape)> {
    let mut stack: Vec<Frame> = Vec::new();
    let mut expecting_key = false;
    let mut i = 0;
    while let Some(&byte) = json.get(i) {
        match byte {
            b'"' => {
                let end = string_end(json, i);
                if expecting_key && let Some(Frame::Object(key)) = stack.last_mut() {
                    // NOTE: no specification governs this: our own design; a key that does not decode is left to the typed read, which refuses the document.
                    *key = json
                        .get(i..=end)
                        .and_then(|raw| serde_json::from_slice::<String>(raw).ok());
                    expecting_key = false;
                }
                i = end;
            }
            b'{' | b'[' => {
                if stack.len() >= MAX_DEPTH {
                    return Some((pointer(&stack), Shape::TooDeep));
                }
                let next = json
                    .get(i.saturating_add(1)..)
                    .and_then(|rest| rest.iter().find(|b| !b.is_ascii_whitespace()));
                if byte == b'[' && next == Some(&b']') {
                    return Some((pointer(&stack), Shape::EmptyList));
                }
                stack.push(if byte == b'{' {
                    Frame::Object(None)
                } else {
                    Frame::Array(0)
                });
                expecting_key = byte == b'{';
            }
            b'}' | b']' => {
                stack.pop();
                expecting_key = false;
            }
            b',' => match stack.last_mut() {
                Some(Frame::Object(_)) => expecting_key = true,
                Some(Frame::Array(index)) => *index = index.saturating_add(1),
                None => {}
            },
            b'n' => return Some((pointer(&stack), Shape::Null)),
            _ => {}
        }
        i = i.saturating_add(1);
    }
    None
}

/// The index of the quote that closes the string opening at `start`, or the
/// last index when the string does not close.
fn string_end(json: &[u8], start: usize) -> usize {
    let mut i = start.saturating_add(1);
    while let Some(&byte) = json.get(i) {
        match byte {
            b'\\' => i = i.saturating_add(2),
            b'"' => return i,
            _ => i = i.saturating_add(1),
        }
    }
    json.len().saturating_sub(1)
}

/// The RFC 6901 pointer of the place each open container is reading.
fn pointer(stack: &[Frame]) -> String {
    let mut out = String::new();
    for frame in stack {
        out.push('/');
        match frame {
            Frame::Object(key) => {
                out.push_str(
                    &key.as_deref()
                        .unwrap_or_default()
                        .replace('~', "~0")
                        .replace('/', "~1"),
                );
            }
            Frame::Array(index) => out.push_str(&index.to_string()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{MAX_DEPTH, Shape, scan};

    fn too_deep(json: &[u8]) -> Option<String> {
        scan(json)
            .filter(|(_, shape)| *shape == Shape::TooDeep)
            .map(|(pointer, _)| pointer)
    }

    fn nested(depth: usize) -> String {
        let mut s = String::new();
        for _ in 1..depth {
            s.push_str(r#"{"a": ["#);
        }
        s.push_str("{}");
        for _ in 1..depth {
            s.push_str("]}");
        }
        s
    }

    #[test]
    fn a_document_at_the_bound_passes_and_one_level_more_is_refused() {
        // Each `{"a": [` opens two levels, so build by levels directly.
        let at = "[".repeat(MAX_DEPTH) + &"]".repeat(MAX_DEPTH);
        assert_eq!(too_deep(at.as_bytes()), None, "the bound itself passes");
        let over = "[".repeat(MAX_DEPTH + 1) + &"]".repeat(MAX_DEPTH + 1);
        let pointer = too_deep(over.as_bytes()).expect("one level more is refused");
        assert_eq!(
            pointer,
            "/0".repeat(MAX_DEPTH),
            "the pointer names the container"
        );
    }

    #[test]
    fn the_pointer_names_keys_and_indices() {
        let pointer = too_deep(nested(MAX_DEPTH).as_bytes()).expect("too deep");
        assert!(pointer.starts_with("/a/0/a/0"), "{pointer}");
        let doc = r#"{"x": 1, "b~/c": [1, [2]]}"#;
        assert_eq!(scan(doc.as_bytes()), None, "a shallow document passes");
    }

    #[test]
    fn a_null_and_an_empty_list_are_refused_with_their_pointer() {
        assert_eq!(
            scan(br#"{"a": [1, {"b": null}]}"#),
            Some(("/a/1/b".to_owned(), Shape::Null))
        );
        assert_eq!(
            scan(br#"{"a": {"b": [ ]}}"#),
            Some(("/a/b".to_owned(), Shape::EmptyList))
        );
        assert_eq!(scan(br#"{"a": "null []"}"#), None, "strings are skipped");
    }

    #[test]
    fn brackets_inside_strings_do_not_count() {
        let doc = format!(r#"{{"k": "{}\"{}"}}"#, "[".repeat(200), "{".repeat(200));
        assert_eq!(
            too_deep(doc.as_bytes()),
            None,
            "string contents are skipped"
        );
    }
}
