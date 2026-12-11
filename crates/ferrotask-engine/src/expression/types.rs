// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A declared BMM type name read as the EL type it denotes.

use openehr_lang::v1_1::el::types::ElType;

/// Returns the EL type a BMM type name denotes, such as `Boolean`,
/// `Iso8601_date_time`, `DV_QUANTITY` or `List<DV_CODED_TEXT>`.
///
/// CDS master04, "The type environment": the EL names `Date`, `Date_time`,
/// `Time` and `Duration` denote the BASE `Iso8601_*` types, so both
/// spellings read as one type; every upper-case class name is a model type.
///
/// # Errors
///
/// [`TypeNameError`] when the text is no BMM type name: an empty name, a
/// generic with the wrong number of parameters, or unbalanced brackets.
pub fn parse_type(name: &str) -> Result<ElType, TypeNameError> {
    let mut reader = Reader { text: name, at: 0 };
    let ty = reader.ty()?;
    reader.skip_space();
    if reader.at == name.len() {
        Ok(ty)
    } else {
        Err(reader.error())
    }
}

/// A declared type that does not read as a BMM type name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{name}` is no BMM type name (at byte {at})")]
pub struct TypeNameError {
    /// The name as declared.
    pub name: String,
    /// The byte offset where reading stopped.
    pub at: usize,
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl Reader<'_> {
    fn error(&self) -> TypeNameError {
        TypeNameError {
            name: self.text.to_owned(),
            at: self.at,
        }
    }

    fn rest(&self) -> &str {
        self.text.get(self.at..).unwrap_or_default()
    }

    fn skip_space(&mut self) {
        let trimmed = self.rest().trim_start();
        self.at = self.text.len() - trimmed.len();
    }

    fn eat(&mut self, c: char) -> bool {
        self.skip_space();
        if self.rest().starts_with(c) {
            self.at += c.len_utf8();
            true
        } else {
            false
        }
    }

    fn ty(&mut self) -> Result<ElType, TypeNameError> {
        self.skip_space();
        let word: &str = {
            let rest = self.rest();
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            rest.get(..end).unwrap_or_default()
        };
        if word.is_empty() || !word.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return Err(self.error());
        }
        let word = word.to_owned();
        self.at += word.len();
        let mut params = Vec::new();
        if self.eat('<') {
            loop {
                params.push(self.ty()?);
                if self.eat(',') {
                    continue;
                }
                if self.eat('>') {
                    break;
                }
                return Err(self.error());
            }
        }
        self.build(&word, params)
    }

    fn build(&self, word: &str, mut params: Vec<ElType>) -> Result<ElType, TypeNameError> {
        let one = |params: &mut Vec<ElType>| match (params.pop(), params.is_empty()) {
            (Some(item), true) => Ok(Box::new(item)),
            _ => Err(self.error()),
        };
        let simple = |ty: ElType| {
            if params.is_empty() {
                Ok(ty)
            } else {
                Err(self.error())
            }
        };
        match word {
            "Any" => simple(ElType::Any),
            "Boolean" => simple(ElType::Boolean),
            "Integer" => simple(ElType::Integer),
            "Integer64" => simple(ElType::Integer64),
            "Real" => simple(ElType::Real),
            "Double" => simple(ElType::Double),
            "String" => simple(ElType::String),
            "Character" => simple(ElType::Character),
            "Date" | "Iso8601_date" => simple(ElType::Date),
            "Date_time" | "Iso8601_date_time" => simple(ElType::DateTime),
            "Time" | "Iso8601_time" => simple(ElType::Time),
            "Duration" | "Iso8601_duration" => simple(ElType::Duration),
            "Uri" => simple(ElType::Uri),
            "Terminology_code" => simple(ElType::TerminologyCode),
            "List" => Ok(ElType::List(one(&mut params)?)),
            "Set" => Ok(ElType::Set(one(&mut params)?)),
            "Array" => Ok(ElType::Array(one(&mut params)?)),
            "Interval" => Ok(ElType::Interval(one(&mut params)?)),
            "Hash" | "Map" => match (params.pop(), params.pop(), params.is_empty()) {
                (Some(value), Some(key), true) => Ok(ElType::Map(Box::new(key), Box::new(value))),
                _ => Err(self.error()),
            },
            model => simple(ElType::Model(model.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use openehr_lang::v1_1::el::types::ElType;

    use super::parse_type;

    #[test]
    fn foundation_names_and_their_base_spellings_read_as_one_type() {
        assert_eq!(parse_type("Iso8601_date_time"), Ok(ElType::DateTime));
        assert_eq!(parse_type("Date_time"), Ok(ElType::DateTime));
        assert_eq!(parse_type("Boolean"), Ok(ElType::Boolean));
    }

    #[test]
    fn generics_and_model_types_read() {
        assert_eq!(
            parse_type("List<DV_CODED_TEXT>"),
            Ok(ElType::List(Box::new(ElType::Model(
                "DV_CODED_TEXT".into()
            ))))
        );
        assert_eq!(
            parse_type("Hash<String, Integer>"),
            Ok(ElType::Map(
                Box::new(ElType::String),
                Box::new(ElType::Integer)
            ))
        );
    }

    #[test]
    fn malformed_names_are_refused() {
        for bad in [
            "",
            "List<",
            "List<A, B>",
            "Boolean<Integer>",
            "List<A>>",
            "1abc",
        ] {
            assert!(parse_type(bad).is_err(), "{bad:?} should be refused");
        }
    }
}
