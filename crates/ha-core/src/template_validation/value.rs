use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt::Write;
use std::ops::Deref;
use std::rc::Rc;

use super::number::{Float, Integer};
use super::unicode::python_printable;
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
    Set(Indexed<'a, Value<'a>>),
    Dict(Indexed<'a, (Value<'a>, Value<'a>)>),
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
                Kind::Dict(Indexed::new(items, |(key, _)| key, "dict key")?)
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
                Kind::Set(Indexed::new(self.list(items)?, |item| item, "set member")?)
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

/// Checked keys address the original entries without changing snapshot order.
pub(super) struct Indexed<'a, T> {
    ordered: Vec<T>,
    keys: HashMap<HashKey<'a>, usize>,
}

impl<T> Deref for Indexed<'_, T> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        &self.ordered
    }
}

impl<T: PartialEq> PartialEq for Indexed<'_, T> {
    fn eq(&self, other: &Self) -> bool {
        // Repeated identity claims still require the same ordered snapshot.
        self.ordered == other.ordered
    }
}

impl<'a, T> Indexed<'a, T> {
    fn new(
        ordered: Vec<T>,
        key_of: impl Fn(&T) -> &Value<'a>,
        role: &str,
    ) -> Result<Self, RequestError> {
        let mut keys = HashMap::with_capacity(ordered.len());
        for (position, item) in ordered.iter().enumerate() {
            if HashKey::new(key_of(item), role)?
                .is_some_and(|key| keys.insert(key, position).is_some())
            {
                return Err(RequestError::Invalid(format!("duplicate {role}")));
            }
        }
        Ok(Self { ordered, keys })
    }

    fn same_entries(&self, other: &Self, mut entry_eq: impl FnMut(&T, &T) -> bool) -> bool {
        self.len() == other.len()
            // A NaN without an identity cannot match any entry in another snapshot.
            && self.keys.len() == self.len()
            && self.keys.iter().all(|(key, &left)| {
                key_probe(other.keys.get(key))
                    .is_some_and(|&right| entry_eq(&self[left], &other[right]))
            })
    }
}

impl<'a> HashKey<'a> {
    fn new(value: &Value<'a>, role: &str) -> Result<Option<Self>, RequestError> {
        Ok(Some(match value.kind() {
            // Python treats bools, integers and exactly equal floats as the same key.
            Kind::Bool(flag) => Self::Integer(if *flag { "1" } else { "0" }.into()),
            Kind::Dict(_) | Kind::List(_) | Kind::Set(_) => {
                return Err(RequestError::Invalid(format!("unhashable {role}")));
            }
            Kind::Float(float) => {
                let number = float.value();
                if number.is_nan() {
                    return Ok(value.identity.map(Self::Nan));
                } else if number.fract() == 0.0 {
                    Self::Integer(Integer::truncated(number).text().to_owned().into())
                } else {
                    Self::Float(number.to_bits())
                }
            }
            Kind::Int(value) => Self::Integer(value.text().to_owned().into()),
            Kind::Null => Self::Null,
            Kind::String(text) => Self::String(text),
        }))
    }
}

pub(super) fn key_probe<T>(result: T) -> T {
    #[cfg(test)]
    tests::record_probe();
    result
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
        #[cfg(test)]
        tests::record_probe();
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
            (Kind::Set(lhs), Kind::Set(rhs)) => lhs.same_entries(rhs, |_, _| true),
            (Kind::Dict(lhs), Kind::Dict(rhs)) => {
                lhs.same_entries(rhs, |(_, value), (_, other)| value.same_as(other))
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

/// Append the Python-style quoted representation of a string.
pub fn quoted(value: &str, text: &mut String) {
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
            ch if !python_printable(ch) => {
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

#[cfg(test)]
mod tests {
    use super::{Decoder, DynamicValue, Input};
    use crate::template_validation::{Decision, EnumRule, Output};
    use std::cell::Cell;

    thread_local! {
        static PROBES: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn record_probe() {
        PROBES.set(PROBES.get() + 1);
    }

    fn input(value: DynamicValue) -> Input {
        Input {
            value,
            display: String::new(),
            object_id: None,
        }
    }

    fn text(value: impl Into<String>) -> Input {
        input(DynamicValue::String(value.into()))
    }

    fn float(value: &str) -> Input {
        input(DynamicValue::Float(value.to_owned()))
    }

    fn nan(token: &str) -> Input {
        let mut value = float("nan");
        value.object_id = Some(token.into());
        value
    }

    #[test]
    fn matching_sets_bound_work_per_member_across_repeated_comparisons() {
        // Distinct snapshots with the same members in reverse order.
        const N: usize = 24;
        const REPEATS: usize = 4;
        let left = input(DynamicValue::Set(
            (0..N).map(|i| text(i.to_string())).collect(),
        ));
        let right = input(DynamicValue::Set(
            (0..N).rev().map(|i| text(i.to_string())).collect(),
        ));
        let mut decoder = Decoder::default();
        let left = decoder.value(&left).unwrap();
        let right = decoder.value(&right).unwrap();
        PROBES.set(0);
        for _ in 0..REPEATS {
            assert!(left.same_as(&right));
        }
        let probes = PROBES.get();
        assert!(
            (REPEATS * N..=REPEATS * (1 + N)).contains(&probes),
            "{probes} set probes"
        );
    }

    #[test]
    fn matching_dicts_bound_work_per_entry_across_repeated_comparisons() {
        const N: usize = 24;
        const REPEATS: usize = 4;
        let entry = |i: usize| (text(i.to_string()), text(format!("value {i}")));
        let left = input(DynamicValue::Dict((0..N).map(entry).collect()));
        let right = input(DynamicValue::Dict((0..N).rev().map(entry).collect()));
        let mut decoder = Decoder::default();
        let left = decoder.value(&left).unwrap();
        let right = decoder.value(&right).unwrap();
        PROBES.set(0);
        for _ in 0..REPEATS {
            assert!(left.same_as(&right));
        }
        // Include one recursive value comparison per entry.
        let probes = PROBES.get();
        assert!(
            (REPEATS * (1 + N)..=REPEATS * (1 + 2 * N)).contains(&probes),
            "{probes} dict probes"
        );
    }

    #[test]
    fn dict_equality_pairs_values_by_python_key_without_reordering_display() {
        let left = input(DynamicValue::Dict(vec![
            (input(DynamicValue::Bool(true)), text("one")),
            (text("z"), text("last")),
        ]));
        let right = input(DynamicValue::Dict(vec![
            (text("z"), text("last")),
            (float("1.0"), text("one")),
        ]));
        let swapped = input(DynamicValue::Dict(vec![
            (text("z"), text("one")),
            (float("1.0"), text("last")),
        ]));
        let mut decoder = Decoder::default();
        let left = decoder.value(&left).unwrap();
        let right = decoder.value(&right).unwrap();
        let swapped = decoder.value(&swapped).unwrap();
        assert!(left.same_as(&right));
        assert!(!left.same_as(&swapped));
        assert_eq!(left.python_text(), "{True: 'one', 'z': 'last'}");
        assert_eq!(right.python_text(), "{'z': 'last', 1.0: 'one'}");
    }

    #[test]
    fn set_equality_keeps_nan_identity_and_canonical_numeric_keys() {
        let left = input(DynamicValue::Set(vec![nan("same"), float("-0.0")]));
        let right = input(DynamicValue::Set(vec![
            input(DynamicValue::Int("0".into())),
            nan("same"),
        ]));
        let anonymous = input(DynamicValue::Set(vec![float("0.0"), float("nan")]));
        let mut decoder = Decoder::default();
        let left = decoder.value(&left).unwrap();
        let right = decoder.value(&right).unwrap();
        let anonymous = decoder.value(&anonymous).unwrap();
        assert!(left.same_as(&right));
        assert!(!left.same_as(&anonymous));
        assert!(!anonymous.same_as(&left));
        assert!(!anonymous.same_as(&anonymous));
        assert_eq!(left.python_text(), "{nan, -0.0}");
    }

    #[test]
    fn enum_lookup_bounds_work_by_catalog_size() {
        const N: usize = 24;
        let members: Vec<_> = (0..N).map(|i| format!("choice {i:02}")).collect();
        let deprecated = members[..N / 2].iter().rev().cloned().collect::<Vec<_>>();
        let input = text(" CHOICE 23 ");
        let input = Decoder::default().value(&input).unwrap();
        PROBES.set(0);
        let rule = EnumRule::new(&members, &deprecated, None, None).unwrap();
        assert!(
            matches!(rule.convert(&input), Decision::Keep(Output::EnumMember(member)) if member == "choice 23")
        );
        let probes = PROBES.get();
        assert!((N..=3 * N).contains(&probes), "{probes} enum probes");
    }
}
