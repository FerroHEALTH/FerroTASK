// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A strict walk over a JSON document: every member a reader does not take
//! is refused with its JSON pointer.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::read::error::{ReadError, ReadErrorKind};

/// A JSON pointer under construction.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Pointer(String);

impl Pointer {
    pub(crate) fn root() -> Self {
        Self::default()
    }

    pub(crate) fn member(&self, key: &str) -> Self {
        let escaped = key.replace('~', "~0").replace('/', "~1");
        Self(format!("{}/{escaped}", self.0))
    }

    pub(crate) fn index(&self, index: usize) -> Self {
        Self(format!("{}/{index}", self.0))
    }

    pub(crate) fn error(&self, kind: ReadErrorKind) -> ReadError {
        ReadError::new(self.0.clone(), kind)
    }
}

/// An object whose members are taken one by one, refusing the rest.
#[derive(Debug)]
pub(crate) struct Object<'a> {
    map: &'a Map<String, Value>,
    pointer: Pointer,
    taken: BTreeSet<&'a str>,
}

impl<'a> Object<'a> {
    pub(crate) fn new(value: &'a Value, pointer: Pointer) -> Result<Self, ReadError> {
        let Value::Object(map) = value else {
            return Err(pointer.error(ReadErrorKind::NotAnObject));
        };
        Ok(Self {
            map,
            pointer,
            taken: BTreeSet::new(),
        })
    }

    pub(crate) fn pointer(&self) -> &Pointer {
        &self.pointer
    }

    fn take(&mut self, key: &'static str) -> Option<&'a Value> {
        let (k, v) = self.map.get_key_value(key)?;
        self.taken.insert(k.as_str());
        Some(v)
    }

    /// A member that must be present.
    pub(crate) fn required(
        &mut self,
        key: &'static str,
    ) -> Result<(&'a Value, Pointer), ReadError> {
        let pointer = self.pointer.member(key);
        match self.take(key) {
            Some(v) => Ok((v, pointer)),
            None => Err(pointer.error(ReadErrorKind::MissingMember)),
        }
    }

    /// A member that may be absent.
    pub(crate) fn optional(&mut self, key: &'static str) -> Option<(&'a Value, Pointer)> {
        let pointer = self.pointer.member(key);
        self.take(key).map(|v| (v, pointer))
    }

    pub(crate) fn required_string(&mut self, key: &'static str) -> Result<String, ReadError> {
        let (v, p) = self.required(key)?;
        string(v, &p)
    }

    pub(crate) fn optional_string(
        &mut self,
        key: &'static str,
    ) -> Result<Option<String>, ReadError> {
        self.optional(key).map(|(v, p)| string(v, &p)).transpose()
    }

    pub(crate) fn optional_strings(
        &mut self,
        key: &'static str,
    ) -> Result<Option<Vec<String>>, ReadError> {
        self.optional(key).map(|(v, p)| strings(v, &p)).transpose()
    }

    /// Refuses every member that was not taken.
    pub(crate) fn finish(self) -> Result<(), ReadError> {
        match self.map.keys().find(|k| !self.taken.contains(k.as_str())) {
            Some(k) => Err(self.pointer.member(k).error(ReadErrorKind::UnknownMember)),
            None => Ok(()),
        }
    }
}

pub(crate) fn string(value: &Value, pointer: &Pointer) -> Result<String, ReadError> {
    match value {
        Value::String(s) => Ok(s.clone()),
        _ => Err(pointer.error(ReadErrorKind::NotAString)),
    }
}

pub(crate) fn strings(value: &Value, pointer: &Pointer) -> Result<Vec<String>, ReadError> {
    array(value, pointer)?
        .iter()
        .enumerate()
        .map(|(i, v)| string(v, &pointer.index(i)))
        .collect()
}

pub(crate) fn array<'a>(value: &'a Value, pointer: &Pointer) -> Result<&'a [Value], ReadError> {
    match value {
        Value::Array(a) => Ok(a),
        _ => Err(pointer.error(ReadErrorKind::NotAnArray)),
    }
}

/// The members of an object used as a map, each with its pointer.
pub(crate) fn entries<'a>(
    value: &'a Value,
    pointer: &Pointer,
) -> Result<Vec<(&'a str, &'a Value, Pointer)>, ReadError> {
    let Value::Object(map) = value else {
        return Err(pointer.error(ReadErrorKind::NotAnObject));
    };
    Ok(map
        .iter()
        .map(|(k, v)| (k.as_str(), v, pointer.member(k)))
        .collect())
}

pub(crate) fn integer(value: &Value, pointer: &Pointer) -> Result<i32, ReadError> {
    value
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| pointer.error(ReadErrorKind::NotAnInteger))
}
