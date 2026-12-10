// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! An ordered JSON tree and its pretty form, with members in insertion order
//! so a schema renders byte for byte the same on every run.

/// One JSON value whose objects keep their members in insertion order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Json {
    /// A string.
    Str(String),
    /// A non-negative integer.
    Int(u32),
    /// A Boolean.
    Bool(bool),
    /// An array.
    Arr(Vec<Json>),
    /// An object, its members in order.
    Obj(Vec<(String, Json)>),
}

impl Json {
    /// A string value.
    pub(crate) fn str(s: impl Into<String>) -> Self {
        Self::Str(s.into())
    }

    /// An array of strings.
    pub(crate) fn strs<S: AsRef<str>>(items: &[S]) -> Self {
        Self::Arr(items.iter().map(|s| Self::str(s.as_ref())).collect())
    }
}

/// An object under construction, members appended in order.
#[derive(Debug, Default)]
pub(crate) struct Obj(Vec<(String, Json)>);

impl Obj {
    /// An empty object.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Appends the member `key`.
    pub(crate) fn put(mut self, key: &str, value: Json) -> Self {
        self.0.push((key.to_owned(), value));
        self
    }

    /// Appends the member `key` when `value` is present.
    pub(crate) fn put_some(self, key: &str, value: Option<Json>) -> Self {
        match value {
            Some(v) => self.put(key, v),
            None => self,
        }
    }

    /// The finished object.
    pub(crate) fn done(self) -> Json {
        Json::Obj(self.0)
    }
}

/// Renders `value` with `indent` spaces per level and a final newline, in
/// the layout of Python's `json.dump(indent=n, ensure_ascii=False)`, the
/// layout the committed schemas have.
pub(crate) fn render(value: &Json, indent: usize) -> String {
    let mut out = String::new();
    write(&mut out, value, indent, 0);
    out.push('\n');
    out
}

fn write(out: &mut String, value: &Json, indent: usize, level: usize) {
    match value {
        Json::Str(s) => escape(out, s),
        Json::Int(n) => out.push_str(&n.to_string()),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Arr(items) if items.is_empty() => out.push_str("[]"),
        Json::Obj(members) if members.is_empty() => out.push_str("{}"),
        Json::Arr(items) => {
            out.push('[');
            for (k, item) in items.iter().enumerate() {
                out.push_str(if k == 0 { "\n" } else { ",\n" });
                pad(out, indent, level.saturating_add(1));
                write(out, item, indent, level.saturating_add(1));
            }
            out.push('\n');
            pad(out, indent, level);
            out.push(']');
        }
        Json::Obj(members) => {
            out.push('{');
            for (k, (key, item)) in members.iter().enumerate() {
                out.push_str(if k == 0 { "\n" } else { ",\n" });
                pad(out, indent, level.saturating_add(1));
                escape(out, key);
                out.push_str(": ");
                write(out, item, indent, level.saturating_add(1));
            }
            out.push('\n');
            pad(out, indent, level);
            out.push('}');
        }
    }
}

fn pad(out: &mut String, indent: usize, level: usize) {
    out.extend(std::iter::repeat_n(' ', indent.saturating_mul(level)));
}

fn escape(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if u32::from(c) < 0x20 => {
                out.push_str("\\u00");
                for nibble in [u32::from(c) >> 4, u32::from(c) & 0xf] {
                    out.extend(char::from_digit(nibble, 16));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::{Json, Obj, render};

    #[test]
    fn renders_the_python_layout() {
        let v = Obj::new()
            .put("a", Json::strs(&["x", "y"]))
            .put("b", Obj::new().done())
            .put("c", Json::Arr(vec![]))
            .put(
                "d",
                Obj::new()
                    .put("e", Json::Int(1))
                    .put("f", Json::Bool(true))
                    .done(),
            )
            .done();
        assert_eq!(
            render(&v, 2),
            "{\n  \"a\": [\n    \"x\",\n    \"y\"\n  ],\n  \"b\": {},\n  \"c\": [],\n  \"d\": {\n    \"e\": 1,\n    \"f\": true\n  }\n}\n",
            "the layout of json.dump(indent=2)"
        );
    }

    #[test]
    fn escapes_as_python_does_and_keeps_non_ascii() {
        let v = Json::str("a\"b\\c\nd\u{1}é≤");
        assert_eq!(
            render(&v, 4),
            "\"a\\\"b\\\\c\\nd\\u0001é≤\"\n",
            "ensure_ascii=False escaping"
        );
    }
}
