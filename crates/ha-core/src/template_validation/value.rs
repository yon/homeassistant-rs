use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::rc::Rc;

use super::number::{Float, Integer};
use super::{DynamicValue, Input, RequestError};

/// Typed request data. `display` is diagnostic text only.
pub(super) struct Value<'a> {
    kind: Rc<Kind<'a>>,
    pub(super) display: &'a str,
    identity: Option<&'a str>,
}

#[derive(PartialEq)]
pub(super) enum Kind<'a> {
    Null,
    Bool(bool),
    Int(Integer),
    Float(Float),
    String(&'a str),
    List(Vec<Value<'a>>),
    Set(Vec<Value<'a>>),
    Dict(Vec<(Value<'a>, Value<'a>)>),
}

// Used by identity validation only. Python equality is implemented by same_as.
impl PartialEq for Value<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.identity == other.identity && self.kind == other.kind
    }
}

#[derive(Default)]
pub(super) struct Decoder<'a> {
    identities: HashMap<&'a str, Rc<Kind<'a>>>,
}

impl<'a> Decoder<'a> {
    pub(super) fn value(&mut self, input: &'a Input) -> Result<Value<'a>, RequestError> {
        let invalid = |kind| RequestError::Invalid(format!("malformed tagged {kind}"));
        let kind = match &input.value {
            DynamicValue::Bool(value) => Kind::Bool(*value),
            DynamicValue::Dict(items) => {
                let items = items
                    .iter()
                    .map(|(key, value)| Ok((self.value(key)?, self.value(value)?)))
                    .collect::<Result<Vec<_>, RequestError>>()?;
                check_keys(items.iter().map(|(key, _)| key), "dict key")?;
                Kind::Dict(items)
            }
            DynamicValue::Float(text) => {
                Kind::Float(Float::parse_wire(text).ok_or_else(|| invalid("float"))?)
            }
            DynamicValue::Int(text) => {
                Kind::Int(Integer::parse(text).ok_or_else(|| invalid("int"))?)
            }
            DynamicValue::List(items) => Kind::List(self.list(items)?),
            DynamicValue::Null => Kind::Null,
            DynamicValue::Set(items) => {
                let items = self.list(items)?;
                check_keys(items.iter(), "set member")?;
                Kind::Set(items)
            }
            DynamicValue::String(value) => Kind::String(value),
        };
        let identity = input.object_id.as_deref();
        let kind = Rc::new(kind);
        if let Some(token) = identity {
            let first = self
                .identities
                .entry(token)
                .or_insert_with(|| Rc::clone(&kind));
            if *first != kind {
                return Err(RequestError::Invalid(
                    "contradictory object identity".into(),
                ));
            }
        }
        Ok(Value {
            kind,
            display: &input.display,
            identity,
        })
    }

    pub(super) fn list(&mut self, items: &'a [Input]) -> Result<Vec<Value<'a>>, RequestError> {
        items.iter().map(|item| self.value(item)).collect()
    }
}

#[derive(PartialEq, Eq, Hash)]
enum HashKey<'a> {
    Null,
    Integer(Cow<'a, str>),
    Float(u64),
    Nan(&'a str),
    String(&'a str),
}

fn check_keys<'a>(
    items: impl ExactSizeIterator<Item = &'a Value<'a>>,
    role: &str,
) -> Result<(), RequestError> {
    let mut keys = HashSet::with_capacity(items.len());
    for value in items {
        let key = match value.kind() {
            // Python treats bools, integers and exactly equal floats as the same key.
            Kind::Bool(flag) => HashKey::Integer(if *flag { "1" } else { "0" }.into()),
            Kind::Dict(_) | Kind::List(_) | Kind::Set(_) => {
                return Err(RequestError::Invalid(format!("unhashable {role}")));
            }
            Kind::Float(float) => {
                let number = float.value();
                if number.is_nan() {
                    let Some(identity) = value.identity else {
                        continue; // Without a shared identity, NaNs are distinct keys.
                    };
                    HashKey::Nan(identity)
                } else if number.fract() == 0.0 {
                    HashKey::Integer(Integer::truncated(number).text().to_owned().into())
                } else {
                    HashKey::Float(number.to_bits())
                }
            }
            Kind::Int(value) => HashKey::Integer(value.text().into()),
            Kind::Null => HashKey::Null,
            Kind::String(text) => HashKey::String(text),
        };
        if !keys.insert(key) {
            return Err(RequestError::Invalid(format!("duplicate {role}")));
        }
    }
    Ok(())
}

impl<'a> Value<'a> {
    pub(super) fn kind(&self) -> &Kind<'a> {
        &self.kind
    }

    pub(super) fn python_text(&self) -> String {
        if let Kind::String(text) = self.kind() {
            return (*text).to_owned();
        }
        let mut text = String::new();
        self.write_repr(&mut text);
        text
    }

    fn write_repr(&self, text: &mut String) {
        match self.kind() {
            Kind::Bool(true) => text.push_str("True"),
            Kind::Bool(false) => text.push_str("False"),
            Kind::Dict(items) => {
                text.push('{');
                for (index, (key, value)) in items.iter().enumerate() {
                    if index != 0 {
                        text.push_str(", ");
                    }
                    key.write_repr(text);
                    text.push_str(": ");
                    value.write_repr(text);
                }
                text.push('}');
            }
            Kind::Float(value) => text.push_str(&value.python_text()),
            Kind::Int(value) => text.push_str(value.text()),
            Kind::List(items) => sequence(items, '[', ']', text),
            Kind::Null => text.push_str("None"),
            Kind::Set(items) if items.is_empty() => text.push_str("set()"),
            Kind::Set(items) => sequence(items, '{', '}', text),
            Kind::String(value) => quoted(value, text),
        }
    }

    pub(super) fn same_as(&self, other: &Self) -> bool {
        if self.identity.is_some() && self.identity == other.identity {
            return true;
        }
        match (self.kind(), other.kind()) {
            (Kind::Null, Kind::Null) => true,
            (Kind::String(lhs), Kind::String(rhs)) => lhs == rhs,
            (Kind::Bool(lhs), Kind::Bool(rhs)) => lhs == rhs,
            (Kind::Int(lhs), Kind::Int(rhs)) => lhs == rhs,
            (Kind::Float(lhs), Kind::Float(rhs)) => lhs.value() == rhs.value(),
            (Kind::Int(lhs), Kind::Float(rhs)) | (Kind::Float(rhs), Kind::Int(lhs)) => {
                lhs.compare_float(rhs.value()) == Some(Ordering::Equal)
            }
            (Kind::Int(lhs), Kind::Bool(rhs)) | (Kind::Bool(rhs), Kind::Int(lhs)) => {
                lhs.compare_float(f64::from(u8::from(*rhs))) == Some(Ordering::Equal)
            }
            (Kind::Float(lhs), Kind::Bool(rhs)) | (Kind::Bool(rhs), Kind::Float(lhs)) => {
                lhs.value() == f64::from(u8::from(*rhs))
            }
            (Kind::List(lhs), Kind::List(rhs)) => {
                lhs.len() == rhs.len() && lhs.iter().zip(rhs).all(|(lhs, rhs)| lhs.same_as(rhs))
            }
            (Kind::Set(lhs), Kind::Set(rhs)) => {
                lhs.len() == rhs.len()
                    && lhs
                        .iter()
                        .all(|item| rhs.iter().any(|other| item.same_as(other)))
            }
            (Kind::Dict(lhs), Kind::Dict(rhs)) => {
                lhs.len() == rhs.len()
                    && lhs.iter().all(|(key, value)| {
                        rhs.iter()
                            .find(|(other, _)| key.same_as(other))
                            .is_some_and(|(_, other)| value.same_as(other))
                    })
            }
            _ => false,
        }
    }
}

fn sequence(items: &[Value<'_>], open: char, close: char, text: &mut String) {
    text.push(open);
    for (index, item) in items.iter().enumerate() {
        if index != 0 {
            text.push_str(", ");
        }
        item.write_repr(text);
    }
    text.push(close);
}

fn quoted(value: &str, text: &mut String) {
    let quote = if value.contains('\'') && !value.contains('"') {
        '"'
    } else {
        '\''
    };
    text.push(quote);
    for ch in value.chars() {
        match ch {
            '\\' => text.push_str("\\\\"),
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            ch if ch == quote => {
                text.push('\\');
                text.push(ch);
            }
            ch if ch.is_ascii_control() || (!ch.is_ascii() && !printable(ch)) => {
                let code = u32::from(ch);
                let _ = match code {
                    0..=0xff => write!(text, "\\x{code:02x}"),
                    0x100..=0xffff => write!(text, "\\u{code:04x}"),
                    _ => write!(text, "\\U{code:08x}"),
                };
            }
            ch => text.push(ch),
        }
    }
    text.push(quote);
}

fn printable(ch: char) -> bool {
    // String debug formatting leaves combining marks intact after the first scalar.
    let mut value = String::from(" ");
    value.push(ch);
    value.escape_debug().count() == 2
}
