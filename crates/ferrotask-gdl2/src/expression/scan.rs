// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The lexical half of the GDL2 expression grammar.
//!
//! The scanner is driven by the parser: [`Scanner::operand`] reads a token
//! where an operand may start, where `/` opens an archetype path, and
//! [`Scanner::operator`] reads one where an operator or a closing token is
//! due. No specification governs the spelling of a token: FerroTASK's own
//! design, from the GDL1 `JavaCC` rules the text keeps as prior art and the
//! corpus (`docs/architecture.md` section 5.2).

use crate::expression::error::{ExpressionError, ExpressionErrorKind};

/// One token, borrowing its text from the expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    /// `$gtNNNN` or `$currentDateTime`, with its `|label|` and `.attribute`.
    Variable {
        code: &'a str,
        label: Option<&'a str>,
        attribute: Option<&'a str>,
    },
    /// An archetype path, with its `.attribute`.
    Path {
        path: &'a str,
        attribute: Option<&'a str>,
    },
    /// A number as written: digits, with an optional fraction and exponent.
    Number(&'a str),
    /// `magnitude,units`.
    Quantity { magnitude: &'a str, units: &'a str },
    /// `value|terminology::code|text|`, the value optionally negative.
    Ordinal {
        value: &'a str,
        terminology: &'a str,
        code: &'a str,
        text: &'a str,
    },
    /// `terminology::code`, with an optional `|text|`.
    Code {
        terminology: &'a str,
        code: &'a str,
        text: Option<&'a str>,
    },
    /// `'...'`, the contents between the quotes as written.
    Text(&'a str),
    /// `(YYYY-MM-DD)`, the date between the parentheses.
    Date(&'a str),
    /// `(YYYY-MM-DDThh:mm...)`, the date-time between the parentheses.
    DateTime(&'a str),
    /// A name: a keyword or a function.
    Name(&'a str),
    /// An operator or a delimiter.
    Symbol(Symbol),
    /// The end of the expression.
    End,
}

/// The operator and delimiter symbols.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Symbol {
    Or,
    And,
    Equal,
    NotEqual,
    LessEqual,
    GreaterEqual,
    Less,
    Greater,
    Assign,
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Not,
    IsNotA,
    ForAll,
    Open,
    Close,
    Comma,
    Semicolon,
}

/// A token with the byte offset it starts at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Spanned<'a> {
    pub(crate) token: Token<'a>,
    pub(crate) at: usize,
}

/// A cursor over one expression.
#[derive(Debug, Clone)]
pub(crate) struct Scanner<'a> {
    text: &'a str,
    at: usize,
}

/// The text of `s` after its first `n` bytes, which the caller has checked
/// are ASCII.
fn tail(s: &str, n: usize) -> &str {
    s.get(n..).unwrap_or_default()
}

fn starts_with_digit(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_digit())
}

impl<'a> Scanner<'a> {
    /// Creates a scanner at the start of `text`.
    pub(crate) fn new(text: &'a str) -> Self {
        Self { text, at: 0 }
    }

    /// The byte offset of the next unread character.
    pub(crate) fn offset(&self) -> usize {
        self.at
    }

    /// Moves the cursor back to `at`, a position an earlier read returned.
    pub(crate) fn rewind(&mut self, at: usize) {
        self.at = at;
    }

    fn rest(&self) -> &'a str {
        tail(self.text, self.at)
    }

    fn skip_space(&mut self) {
        let rest = self.rest();
        self.at += rest.len() - rest.trim_start().len();
    }

    fn error(at: usize, kind: ExpressionErrorKind) -> ExpressionError {
        ExpressionError::new(at, kind)
    }

    /// Reads the next token where an operand may start.
    pub(crate) fn operand(&mut self) -> Result<Spanned<'a>, ExpressionError> {
        self.skip_space();
        let at = self.at;
        let rest = self.rest();
        let Some(first) = rest.chars().next() else {
            return Ok(Spanned {
                token: Token::End,
                at,
            });
        };
        let token = match first {
            '$' => self.variable()?,
            '/' => self.path()?,
            '\'' => self.text_constant()?,
            '0'..='9' => self.number()?,
            '-' if is_negative_ordinal(rest) => {
                self.at += 1;
                self.ordinal_after_sign(at)?
            }
            '(' if is_date_start(rest) => self.date()?,
            c if c.is_ascii_alphabetic() || c == '_' => self.name_or_code()?,
            _ => return self.symbol(at),
        };
        Ok(Spanned { token, at })
    }

    /// Reads the next token where an operator or a closing token is due.
    pub(crate) fn operator(&mut self) -> Result<Spanned<'a>, ExpressionError> {
        self.skip_space();
        let at = self.at;
        match self.rest().chars().next() {
            None => Ok(Spanned {
                token: Token::End,
                at,
            }),
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let token = Token::Name(self.take_while(is_name_char));
                Ok(Spanned { token, at })
            }
            Some(_) => self.symbol(at),
        }
    }

    fn symbol(&mut self, at: usize) -> Result<Spanned<'a>, ExpressionError> {
        let rest = self.rest();
        let two = [
            ("||", Symbol::Or),
            ("&&", Symbol::And),
            ("==", Symbol::Equal),
            ("!=", Symbol::NotEqual),
            ("<=", Symbol::LessEqual),
            (">=", Symbol::GreaterEqual),
        ];
        let (symbol, len) = if rest.starts_with("!is_a") && !tail(rest, 5).starts_with(is_name_char)
        {
            (Symbol::IsNotA, 5)
        } else if let Some((_, s)) = two.iter().find(|(p, _)| rest.starts_with(p)) {
            (*s, 2)
        } else {
            let Some(c) = rest.chars().next() else {
                return Err(Self::error(at, ExpressionErrorKind::UnexpectedEnd));
            };
            let symbol = match c {
                '<' => Symbol::Less,
                '>' => Symbol::Greater,
                '=' => Symbol::Assign,
                '+' => Symbol::Plus,
                '-' => Symbol::Minus,
                '*' => Symbol::Star,
                '/' => Symbol::Slash,
                '^' => Symbol::Caret,
                '!' => Symbol::Not,
                '∀' => Symbol::ForAll,
                '(' => Symbol::Open,
                ')' => Symbol::Close,
                ',' => Symbol::Comma,
                ';' => Symbol::Semicolon,
                c => return Err(Self::error(at, ExpressionErrorKind::UnexpectedCharacter(c))),
            };
            (symbol, c.len_utf8())
        };
        self.at += len;
        Ok(Spanned {
            token: Token::Symbol(symbol),
            at,
        })
    }

    fn take_while(&mut self, keep: impl Fn(char) -> bool) -> &'a str {
        let rest = self.rest();
        let len = rest.find(|c: char| !keep(c)).unwrap_or(rest.len());
        self.at += len;
        rest.get(..len).unwrap_or_default()
    }

    fn label(&mut self) -> Result<Option<&'a str>, ExpressionError> {
        let Some(body) = self.rest().strip_prefix('|') else {
            return Ok(None);
        };
        let Some(end) = body.find('|') else {
            return Err(Self::error(self.at, ExpressionErrorKind::UnclosedLabel));
        };
        self.at += end + 2;
        Ok(body.get(..end))
    }

    fn attribute(&mut self) -> Result<Option<&'a str>, ExpressionError> {
        if !self.rest().starts_with('.') {
            return Ok(None);
        }
        let at = self.at;
        self.at += 1;
        let name = self.take_while(is_name_char);
        if !name.starts_with(|c: char| c.is_ascii_lowercase()) {
            return Err(Self::error(at, ExpressionErrorKind::InvalidAttribute));
        }
        Ok(Some(name))
    }

    fn variable(&mut self) -> Result<Token<'a>, ExpressionError> {
        let at = self.at;
        self.at += 1;
        let code = self.take_while(|c| c.is_ascii_alphanumeric());
        let gt_code = code
            .strip_prefix("gt")
            .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()));
        if !gt_code && code != "currentDateTime" {
            return Err(Self::error(at, ExpressionErrorKind::InvalidVariable));
        }
        let label = self.label()?;
        let attribute = self.attribute()?;
        Ok(Token::Variable {
            code,
            label,
            attribute,
        })
    }

    fn path(&mut self) -> Result<Token<'a>, ExpressionError> {
        let at = self.at;
        let rest = self.rest();
        let mut len = 0;
        let mut open = false;
        for c in rest.chars() {
            let keep = match c {
                '[' if !open => {
                    open = true;
                    true
                }
                ']' if open => {
                    open = false;
                    true
                }
                c if open => c != '[',
                c => c == '/' || is_name_char(c),
            };
            if !keep {
                break;
            }
            len += c.len_utf8();
        }
        let path = rest.get(..len).unwrap_or_default();
        let segments_named = path
            .split('/')
            .skip(1)
            .all(|s| s.starts_with(|c: char| c.is_ascii_alphabetic()));
        if open || path.len() < 2 || !segments_named {
            return Err(Self::error(at, ExpressionErrorKind::InvalidPath));
        }
        self.at += len;
        let attribute = self.attribute()?;
        Ok(Token::Path { path, attribute })
    }

    fn text_constant(&mut self) -> Result<Token<'a>, ExpressionError> {
        let at = self.at;
        let body = tail(self.rest(), 1);
        let Some(end) = body.find('\'') else {
            return Err(Self::error(at, ExpressionErrorKind::UnclosedText));
        };
        self.at += end + 2;
        Ok(Token::Text(body.get(..end).unwrap_or_default()))
    }

    /// Reads `,units` right after a closing parenthesis, the units of a
    /// negated quantity.
    pub(crate) fn units(&mut self) -> Option<&'a str> {
        let rest = self.rest();
        if !(rest.starts_with(',') && tail(rest, 1).starts_with(is_unit_start)) {
            return None;
        }
        self.at += 1;
        Some(self.take_while(is_unit_char))
    }

    // NOTE: FerroTASK #123, GDL2 §5.3.2 REAL_CONSTANT: digits, a point, digits
    // and an optional exponent of E or e, an optional sign and digits.
    fn number(&mut self) -> Result<Token<'a>, ExpressionError> {
        let start = self.at;
        self.take_while(|c| c.is_ascii_digit());
        let rest = self.rest();
        if rest.starts_with('.') && starts_with_digit(tail(rest, 1)) {
            self.at += 1;
            self.take_while(|c| c.is_ascii_digit());
            let rest = self.rest();
            if rest.starts_with(['e', 'E']) {
                let sign = usize::from(tail(rest, 1).starts_with(['+', '-']));
                if starts_with_digit(tail(rest, 1 + sign)) {
                    self.at += 1 + sign;
                    self.take_while(|c| c.is_ascii_digit());
                }
            }
        }
        let number = self.text.get(start..self.at).unwrap_or_default();
        let rest = self.rest();
        if rest.starts_with(',') && tail(rest, 1).starts_with(is_unit_start) {
            self.at += 1;
            let units = self.take_while(is_unit_char);
            return Ok(Token::Quantity {
                magnitude: number,
                units,
            });
        }
        if !number.contains('.') && rest.starts_with('|') {
            let save = self.at;
            if let Some(token) = self.ordinal_tail(number)? {
                return Ok(token);
            }
            self.at = save;
        }
        Ok(Token::Number(number))
    }

    fn ordinal_after_sign(&mut self, start: usize) -> Result<Token<'a>, ExpressionError> {
        self.take_while(|c| c.is_ascii_digit());
        let value = self.text.get(start..self.at).unwrap_or_default();
        match self.ordinal_tail(value)? {
            Some(token) => Ok(token),
            None => Err(Self::error(start, ExpressionErrorKind::UnexpectedToken)),
        }
    }

    fn ordinal_tail(&mut self, value: &'a str) -> Result<Option<Token<'a>>, ExpressionError> {
        self.at += 1;
        let Some((terminology, code)) = self.code_phrase() else {
            return Ok(None);
        };
        Ok(self.label()?.map(|text| Token::Ordinal {
            value,
            terminology,
            code,
            text,
        }))
    }

    fn code_phrase(&mut self) -> Option<(&'a str, &'a str)> {
        let rest = self.rest();
        let sep = rest.find("::")?;
        let terminology = rest.get(..sep)?;
        if terminology.is_empty() || !terminology.chars().all(is_code_char) {
            return None;
        }
        let after = tail(rest, sep + 2);
        let len = after
            .find(|c: char| !is_code_char(c))
            .unwrap_or(after.len());
        if len == 0 {
            return None;
        }
        self.at += sep + 2 + len;
        Some((terminology, after.get(..len)?))
    }

    fn name_or_code(&mut self) -> Result<Token<'a>, ExpressionError> {
        if let Some((terminology, code)) = self.code_phrase() {
            let text = self.label()?;
            return Ok(Token::Code {
                terminology,
                code,
                text,
            });
        }
        Ok(Token::Name(self.take_while(is_name_char)))
    }

    fn date(&mut self) -> Result<Token<'a>, ExpressionError> {
        let at = self.at;
        let body = tail(self.rest(), 1);
        let Some(end) = body.find(')') else {
            return Err(Self::error(at, ExpressionErrorKind::InvalidDateTime));
        };
        self.at += end + 2;
        let text = body.get(..end).unwrap_or_default();
        Ok(if text.len() == 10 {
            Token::Date(text)
        } else {
            Token::DateTime(text)
        })
    }
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_negative_ordinal(rest: &str) -> bool {
    let digits = tail(rest, 1);
    let len = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    len > 0 && tail(digits, len).starts_with('|') && tail(digits, len + 1).contains("::")
}

fn is_date_start(rest: &str) -> bool {
    let b = rest.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    (1..5).all(digit) && b.get(5) == Some(&b'-') && digit(6) && digit(7) && b.get(8) == Some(&b'-')
}

fn is_unit_start(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, 'µ' | 'μ' | '°' | '%' | '*' | '[' | '/' | '{')
}

fn is_unit_char(c: char) -> bool {
    is_unit_start(c) || matches!(c, ']' | '.' | '}' | '_' | '³' | '\'')
}

fn is_code_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}
