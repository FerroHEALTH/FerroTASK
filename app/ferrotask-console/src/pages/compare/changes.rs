// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The changes between two versions of a definition, each at its place.
//!
//! Both versions are read as the JSON the server serves them in, whatever
//! their kind, and walked together from the root. An object's members are
//! matched by name; an array's elements are matched by the `id` member each
//! carries, or the `name` when that is a string, where every element on
//! both sides carries a distinct one, and by position otherwise, so a plan
//! item added before another reads as one addition. A change of order among
//! the elements matched by key is a change of its own, since the order of a
//! sequential group's members is the order they run in. No specification
//! governs the comparison: our own design.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::value::RawValue;

/// One step of a change's place, from the definition's root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A member of an object, by its name.
    Member(String),
    /// An element of an array, by the `id` or `name` it carries.
    Keyed(String),
    /// An element of an array, by its position counted from one.
    Position(usize),
}

/// What happened at a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Only the later version holds the place.
    Added,
    /// Only the earlier version holds the place.
    Removed,
    /// Both hold the place with different values.
    Changed,
    /// Both hold the same elements of an array in another order.
    Reordered,
}

/// One change between two versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The place as a JSON pointer, into the later version unless only the
    /// earlier holds it.
    pub pointer: String,
    /// The place, step by step.
    pub place: Vec<Step>,
    /// What happened there.
    pub kind: Kind,
    /// The earlier value as compact JSON, `None` where it holds none; for a
    /// change of order, the keys in their earlier order.
    pub before: Option<String>,
    /// The later value as compact JSON, `None` where it holds none; for a
    /// change of order, the keys in their later order.
    pub after: Option<String>,
}

/// How many changes of each kind a comparison found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    /// The places only the later version holds.
    pub added: usize,
    /// The places only the earlier version holds.
    pub removed: usize,
    /// The places whose value or order changed.
    pub changed: usize,
}

impl Summary {
    /// The summary of `changes`.
    #[must_use]
    pub fn of(changes: &[Change]) -> Self {
        changes.iter().fold(Self::default(), |mut summary, change| {
            let count = match change.kind {
                Kind::Added => &mut summary.added,
                Kind::Removed => &mut summary.removed,
                Kind::Changed | Kind::Reordered => &mut summary.changed,
            };
            *count = count.saturating_add(1);
            summary
        })
    }
}

/// Returns every change from the definition `before` to `after`, in the
/// order of the later version's places, each removal after the places of
/// its array or object.
///
/// # Errors
///
/// Returns the reading error when either definition is not JSON.
#[expect(
    clippy::disallowed_types,
    reason = "the wire seam: the comparison reads both definitions as the JSON the server serves, of any kind"
)]
pub fn changes(before: &RawValue, after: &RawValue) -> Result<Vec<Change>, serde_json::Error> {
    let before: serde_json::Value = serde_json::from_str(before.get())?;
    let after: serde_json::Value = serde_json::from_str(after.get())?;
    let mut walk = Walk::default();
    walk.value(&before, &after)?;
    Ok(walk.changes)
}

/// The walk over two values, at the place it has reached.
#[derive(Debug, Default)]
struct Walk {
    /// The pointer of the place reached.
    pointer: String,
    /// The steps of the place reached.
    place: Vec<Step>,
    /// The changes found so far.
    changes: Vec<Change>,
}

#[expect(
    clippy::disallowed_types,
    reason = "the wire seam: the comparison reads both definitions as the JSON the server serves, of any kind"
)]
impl Walk {
    /// Compares `before` and `after` at the place reached.
    fn value(
        &mut self,
        before: &serde_json::Value,
        after: &serde_json::Value,
    ) -> Result<(), serde_json::Error> {
        use serde_json::Value;
        match (before, after) {
            (Value::Object(earlier), Value::Object(later)) => self.object(earlier, later),
            (Value::Array(earlier), Value::Array(later)) => self.array(earlier, later),
            _ if before == after => Ok(()),
            _ => self.record(
                self.pointer.clone(),
                Kind::Changed,
                (Some(before), Some(after)),
            ),
        }
    }

    /// Compares two objects member by member, in the order of their names.
    fn object(
        &mut self,
        before: &serde_json::Map<String, serde_json::Value>,
        after: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), serde_json::Error> {
        let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
        for name in names {
            let segment = escaped(name);
            self.enter(&segment, Step::Member(name.clone()));
            let result = match (before.get(name), after.get(name)) {
                (Some(earlier), Some(later)) => self.value(earlier, later),
                (earlier, later) => self.record(
                    self.pointer.clone(),
                    if later.is_some() {
                        Kind::Added
                    } else {
                        Kind::Removed
                    },
                    (earlier, later),
                ),
            };
            self.leave(segment.len());
            result?;
        }
        Ok(())
    }

    /// Compares two arrays by the key their elements carry, or by position
    /// when they carry none.
    fn array(
        &mut self,
        before: &[serde_json::Value],
        after: &[serde_json::Value],
    ) -> Result<(), serde_json::Error> {
        match ["id", "name"]
            .into_iter()
            .find_map(|member| keyed(before, member).zip(keyed(after, member)))
        {
            Some((earlier, later)) => self.by_key(before, after, (&earlier, &later)),
            None => self.by_position(before, after),
        }
    }

    /// Compares two arrays element by element at each position.
    fn by_position(
        &mut self,
        before: &[serde_json::Value],
        after: &[serde_json::Value],
    ) -> Result<(), serde_json::Error> {
        for index in 0..before.len().max(after.len()) {
            let segment = index.to_string();
            self.enter(&segment, Step::Position(index.saturating_add(1)));
            let result = match (before.get(index), after.get(index)) {
                (Some(earlier), Some(later)) => self.value(earlier, later),
                (earlier, later) => self.record(
                    self.pointer.clone(),
                    if later.is_some() {
                        Kind::Added
                    } else {
                        Kind::Removed
                    },
                    (earlier, later),
                ),
            };
            self.leave(segment.len());
            result?;
        }
        Ok(())
    }

    /// Compares two arrays whose elements carry the distinct keys
    /// `earlier` and `later`, position for position.
    fn by_key(
        &mut self,
        before: &[serde_json::Value],
        after: &[serde_json::Value],
        (earlier, later): (&[&str], &[&str]),
    ) -> Result<(), serde_json::Error> {
        let held: BTreeMap<&str, usize> = earlier
            .iter()
            .enumerate()
            .map(|(index, key)| (*key, index))
            .collect();
        let kept_after: Vec<&str> = later
            .iter()
            .copied()
            .filter(|key| held.contains_key(key))
            .collect();
        let kept_before: Vec<&str> = earlier
            .iter()
            .copied()
            .filter(|key| later.contains(key))
            .collect();
        if kept_before != kept_after {
            self.reorder(&kept_before, &kept_after);
        }
        for (index, (key, element)) in later.iter().zip(after).enumerate() {
            let segment = index.to_string();
            self.enter(&segment, Step::Keyed((*key).to_owned()));
            let result = match held.get(key).and_then(|at| before.get(*at)) {
                Some(earlier_element) => self.value(earlier_element, element),
                None => self.record(self.pointer.clone(), Kind::Added, (None, Some(element))),
            };
            self.leave(segment.len());
            result?;
        }
        for (index, (key, element)) in earlier.iter().zip(before).enumerate() {
            if later.contains(key) {
                continue;
            }
            let segment = index.to_string();
            self.enter(&segment, Step::Keyed((*key).to_owned()));
            let result = self.record(self.pointer.clone(), Kind::Removed, (Some(element), None));
            self.leave(segment.len());
            result?;
        }
        Ok(())
    }

    /// Records that the elements the keys name stand in another order.
    fn reorder(&mut self, before: &[&str], after: &[&str]) {
        self.changes.push(Change {
            pointer: self.pointer.clone(),
            place: self.place.clone(),
            kind: Kind::Reordered,
            before: Some(before.join(", ")),
            after: Some(after.join(", ")),
        });
    }

    /// Records a change of `kind` at `pointer` from the first value of
    /// `values` to the second.
    fn record(
        &mut self,
        pointer: String,
        kind: Kind,
        (before, after): (Option<&serde_json::Value>, Option<&serde_json::Value>),
    ) -> Result<(), serde_json::Error> {
        let before = before.map(serde_json::to_string).transpose()?;
        let after = after.map(serde_json::to_string).transpose()?;
        self.changes.push(Change {
            pointer,
            place: self.place.clone(),
            kind,
            before,
            after,
        });
        Ok(())
    }

    /// Steps into the child whose pointer segment is `segment`.
    fn enter(&mut self, segment: &str, step: Step) {
        self.pointer.push('/');
        self.pointer.push_str(segment);
        self.place.push(step);
    }

    /// Steps back out of the child whose pointer segment was `length` bytes
    /// long.
    fn leave(&mut self, length: usize) {
        let kept = self.pointer.len().saturating_sub(length.saturating_add(1));
        self.pointer.truncate(kept);
        self.place.pop();
    }
}

/// The keys `member` gives the elements of `items`, when every element is
/// an object whose `member` is a string and no two share one.
#[expect(
    clippy::disallowed_types,
    reason = "the wire seam: the comparison reads both definitions as the JSON the server serves, of any kind"
)]
fn keyed<'a>(items: &'a [serde_json::Value], member: &str) -> Option<Vec<&'a str>> {
    let keys = items
        .iter()
        .map(|item| item.as_object()?.get(member)?.as_str())
        .collect::<Option<Vec<&str>>>()?;
    let distinct: BTreeSet<&str> = keys.iter().copied().collect();
    (distinct.len() == keys.len()).then_some(keys)
}

/// The member name `name` as one segment of a JSON pointer.
// NOTE: RFC 6901 §3: `~` is written `~0` and `/` is written `~1` in a reference token.
fn escaped(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

#[cfg(test)]
mod tests {
    use serde_json::value::RawValue;

    use super::{Change, Kind, Step, Summary, changes};

    fn raw(text: &str) -> Box<RawValue> {
        RawValue::from_string(text.to_owned()).expect("the case is JSON")
    }

    fn compared(before: &str, after: &str) -> Vec<Change> {
        changes(&raw(before), &raw(after)).expect("both versions read")
    }

    #[test]
    fn a_definition_compared_with_itself_has_no_change() {
        let text = r#"{"id":"plan","items":[{"id":"a","n":1},{"id":"b","n":2}],"x":[1,2]}"#;
        assert_eq!(Vec::<Change>::new(), compared(text, text));
        assert_eq!(Summary::default(), Summary::of(&compared(text, text)));
    }

    #[test]
    fn a_changed_member_is_named_by_its_pointer_and_steps() {
        let found = compared(r#"{"a":{"b":1}}"#, r#"{"a":{"b":2}}"#);
        assert_eq!(
            vec![Change {
                pointer: String::from("/a/b"),
                place: vec![Step::Member("a".into()), Step::Member("b".into())],
                kind: Kind::Changed,
                before: Some(String::from("1")),
                after: Some(String::from("2")),
            }],
            found
        );
    }

    #[test]
    fn an_added_and_a_removed_member_carry_one_side_each() {
        let found = compared(r#"{"gone":"x"}"#, r#"{"new":[1]}"#);
        assert_eq!(2, found.len());
        assert_eq!(
            (Kind::Removed, Some("\"x\""), None),
            (
                found[0].kind,
                found[0].before.as_deref(),
                found[0].after.as_deref()
            )
        );
        assert_eq!(
            (Kind::Added, None, Some("[1]")),
            (
                found[1].kind,
                found[1].before.as_deref(),
                found[1].after.as_deref()
            )
        );
        assert_eq!(
            Summary {
                added: 1,
                removed: 1,
                changed: 0
            },
            Summary::of(&found)
        );
    }

    #[test]
    fn an_element_inserted_before_others_is_one_addition_by_its_id() {
        let found = compared(
            r#"[{"id":"b","n":2}]"#,
            r#"[{"id":"a","n":1},{"id":"b","n":2}]"#,
        );
        assert_eq!(1, found.len(), "{found:?}");
        assert_eq!(Kind::Added, found[0].kind);
        assert_eq!("/0", found[0].pointer);
        assert_eq!(vec![Step::Keyed("a".into())], found[0].place);
    }

    #[test]
    fn a_removed_element_is_named_at_its_earlier_position() {
        let found = compared(r#"[{"id":"a"},{"id":"b"}]"#, r#"[{"id":"b"}]"#);
        assert_eq!(1, found.len(), "{found:?}");
        assert_eq!(
            (Kind::Removed, "/0", vec![Step::Keyed("a".into())]),
            (
                found[0].kind,
                found[0].pointer.as_str(),
                found[0].place.clone()
            )
        );
    }

    #[test]
    fn a_change_inside_a_keyed_element_names_its_key_and_later_position() {
        let found = compared(
            r#"[{"id":"a","n":1},{"id":"b","n":2}]"#,
            r#"[{"id":"x"},{"id":"a","n":1},{"id":"b","n":3}]"#,
        );
        let changed = found
            .iter()
            .find(|change| change.kind == Kind::Changed)
            .expect("the change of b");
        assert_eq!("/2/n", changed.pointer);
        assert_eq!(
            vec![Step::Keyed("b".into()), Step::Member("n".into())],
            changed.place
        );
    }

    #[test]
    fn elements_matched_by_key_in_another_order_are_a_reorder() {
        let found = compared(r#"[{"id":"a"},{"id":"b"}]"#, r#"[{"id":"b"},{"id":"a"}]"#);
        assert_eq!(1, found.len(), "{found:?}");
        assert_eq!(Kind::Reordered, found[0].kind);
        assert_eq!(Some("a, b"), found[0].before.as_deref());
        assert_eq!(Some("b, a"), found[0].after.as_deref());
        assert_eq!(1, Summary::of(&found).changed);
    }

    #[test]
    fn elements_with_a_shared_key_are_compared_by_position() {
        let found = compared(
            r#"[{"id":"a","n":1},{"id":"a","n":2}]"#,
            r#"[{"id":"a","n":1}]"#,
        );
        assert_eq!(1, found.len(), "{found:?}");
        assert_eq!(
            (Kind::Removed, "/1", vec![Step::Position(2)]),
            (
                found[0].kind,
                found[0].pointer.as_str(),
                found[0].place.clone()
            )
        );
    }

    #[test]
    fn a_string_name_keys_elements_with_no_id() {
        let found = compared(r#"[{"name":"p","v":1}]"#, r#"[{"name":"p","v":2}]"#);
        assert_eq!(
            vec![Step::Keyed("p".into()), Step::Member("v".into())],
            found[0].place
        );
    }

    #[test]
    fn a_value_of_another_type_is_a_change() {
        let found = compared(r#"{"a":"1"}"#, r#"{"a":1}"#);
        assert_eq!(
            (Kind::Changed, Some("\"1\""), Some("1")),
            (
                found[0].kind,
                found[0].before.as_deref(),
                found[0].after.as_deref()
            )
        );
    }

    #[test]
    fn a_member_name_is_escaped_in_its_pointer() {
        let found = compared(r#"{"a/b~c":1}"#, r#"{"a/b~c":2}"#);
        assert_eq!("/a~1b~0c", found[0].pointer);
        assert_eq!(vec![Step::Member("a/b~c".into())], found[0].place);
    }

    #[test]
    fn a_changed_root_has_the_empty_pointer() {
        let found = compared("1", "2");
        assert_eq!(
            ("", Vec::<Step>::new()),
            (found[0].pointer.as_str(), found[0].place.clone())
        );
    }
}
