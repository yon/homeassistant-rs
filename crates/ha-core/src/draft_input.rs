//! Raw JSON input for draft validation. Object order belongs to the source.

use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserializer, Serialize, Serializer};
use serde_json::Number;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

/// Draft fields in first occurrence order, with each key's last value.
#[derive(Debug, Clone)]
pub struct DraftObject<T = DraftInput> {
    entries: Vec<(String, T)>,
    // Slots point into the append-only entry order.
    slots: BTreeMap<String, usize>,
}

impl<T> DraftObject<T> {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            slots: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, key: String, value: T) {
        if let Some((_, current)) = self
            .slots
            .get(&key)
            .and_then(|&slot| self.entries.get_mut(slot))
        {
            *current = value;
        } else {
            self.slots.insert(key.clone(), self.entries.len());
            self.entries.push((key, value));
        }
    }

    pub fn get(&self, key: &str) -> Option<&T> {
        let &slot = self.slots.get(key)?;
        self.get_index(slot).map(|(_, value)| value)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.slots.contains_key(key)
    }

    pub fn get_index(&self, index: usize) -> Option<(&String, &T)> {
        self.entries.get(index).map(|(key, value)| (key, value))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &T)> {
        self.entries.iter().map(|(key, value)| (key, value))
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.iter().map(|(key, _)| key)
    }
}

impl<T, const N: usize> From<[(String, T); N]> for DraftObject<T> {
    fn from(entries: [(String, T); N]) -> Self {
        entries.into_iter().collect()
    }
}

impl<T> FromIterator<(String, T)> for DraftObject<T> {
    fn from_iter<I: IntoIterator<Item = (String, T)>>(entries: I) -> Self {
        let mut object = Self::new();
        for (key, value) in entries {
            object.insert(key, value);
        }
        object
    }
}

impl<T: Serialize> Serialize for DraftObject<T> {
    fn serialize<S: Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
        output.collect_map(self.iter())
    }
}

/// An unchecked draft. Use [`Self::from_json`] before the input becomes a
/// `serde_json::Value`, which may have lost object order or rounded an integer.
///
/// ```compile_fail,E0277
/// use ha_core::draft_input::DraftInput;
/// let _ = serde_json::from_value::<DraftInput>(serde_json::json!(42));
/// ```
#[derive(Debug, Clone, Serialize)]
#[serde(transparent)]
pub struct DraftInput(Node);

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
enum Node {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<DraftInput>),
    Object(DraftObject),
}

pub enum DraftKind<'a> {
    Null,
    Bool(bool),
    Number(&'a Number),
    String(&'a str),
    Array(&'a [DraftInput]),
    Object(&'a DraftObject),
}

impl DraftInput {
    pub const NULL: Self = Self(Node::Null);

    /// Reject integer tokens outside `i64::MIN..=u64::MAX` as unsupported draft
    /// data. Integer `-0` is zero; decimal and exponent forms round directly to
    /// finite `f64` values.
    pub fn from_json(source: &str) -> Result<Self, serde_json::Error> {
        let draft = Self::decode(source, source);
        if let Err(error) = &draft {
            if let Some(syntax) = retry_number_syntax(source, error) {
                return Self::decode(&syntax, source);
            }
        }
        draft
    }

    fn decode(syntax: &str, source: &str) -> Result<Self, serde_json::Error> {
        let mut numbers = DraftNumbers::new(number_spans(source).map(|span| &source[span]));
        let mut decoder = serde_json::Deserializer::from_str(syntax);
        let draft = NodeVisitor(&mut numbers)
            .deserialize(&mut decoder)
            .and_then(|draft| decoder.end().map(|()| draft));
        numbers.finish(draft)
    }

    pub fn kind(&self) -> DraftKind<'_> {
        match &self.0 {
            Node::Array(value) => DraftKind::Array(value),
            Node::Bool(value) => DraftKind::Bool(*value),
            Node::Null => DraftKind::Null,
            Node::Number(value) => DraftKind::Number(value),
            Node::Object(value) => DraftKind::Object(value),
            Node::String(value) => DraftKind::String(value),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        let DraftKind::String(value) = self.kind() else {
            return None;
        };
        Some(value)
    }

    pub fn as_object(&self) -> Option<&DraftObject> {
        let DraftKind::Object(value) = self.kind() else {
            return None;
        };
        Some(value)
    }

    pub fn as_array(&self) -> Option<&[Self]> {
        let DraftKind::Array(value) = self.kind() else {
            return None;
        };
        Some(value)
    }

    pub fn is_string(&self) -> bool {
        self.as_str().is_some()
    }

    pub fn is_array(&self) -> bool {
        self.as_array().is_some()
    }
}

// Borrow candidate number spans without parsing the JSON structure. Serde
// still checks strings, number syntax, object and array structure, and depth.
fn number_spans(source: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut bytes = source.bytes().enumerate().peekable();
    std::iter::from_fn(move || {
        while let Some((start, byte)) = bytes.next() {
            match byte {
                b'"' => {
                    while let Some((_, byte)) = bytes.next() {
                        match byte {
                            b'\\' => {
                                bytes.next();
                            }
                            b'"' => break,
                            _ => {}
                        }
                    }
                }
                b'-' | b'0'..=b'9' => {
                    while bytes
                        .next_if(|&(_, byte)| {
                            matches!(byte, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                        })
                        .is_some()
                    {}
                    let end = match bytes.peek() {
                        Some(&(end, b' ' | b'\t' | b'\n' | b'\r' | b',' | b']' | b'}')) => end,
                        Some(_) => continue,
                        None => source.len(),
                    };
                    return Some(start..end);
                }
                _ => {}
            }
        }
        None
    })
}

fn retry_number_syntax(source: &str, error: &serde_json::Error) -> Option<String> {
    if !error.is_syntax() {
        return None;
    }
    // Serde classifies numeric overflow as syntax. Check the token at its
    // byte position instead of depending on the wording of the error.
    let line_start = source
        .split_inclusive('\n')
        .take(error.line().checked_sub(1)?)
        .map(str::len)
        .sum::<usize>();
    let offset = line_start + error.column().checked_sub(1)?;
    let mut spans = number_spans(source).skip_while(|span| span.end <= offset);
    let first = spans.next()?;
    if !first.contains(&offset) || !needs_number_placeholder(&source[first.clone()]) {
        return None;
    }

    // Only the syntax decoder sees the placeholders. Preserve the byte
    // positions and float visits; DraftNumbers still reads the original tokens.
    let mut syntax = source.as_bytes().to_vec();
    let rest = spans.filter(|span| needs_number_placeholder(&source[span.clone()]));
    for span in std::iter::once(first).chain(rest) {
        let (float, padding) = syntax[span].split_at_mut(3);
        float.copy_from_slice(b"0.0");
        padding.fill(b' ');
    }
    // Each edit replaced ASCII number characters with ASCII.
    String::from_utf8(syntax).ok()
}

fn needs_number_placeholder(token: &str) -> bool {
    is_decimal(token)
        && serde_json::from_str::<Number>(token).is_err()
        && draft_decimal(token).is_some()
        // Validate the complete scalar without asking Serde to convert it.
        && serde_json::from_str::<IgnoredAny>(token).is_ok()
}

fn is_decimal(token: &str) -> bool {
    token.contains(['.', 'e', 'E'])
}

fn draft_decimal(token: &str) -> Option<Number> {
    token.parse::<f64>().ok().and_then(Number::from_f64)
}

fn is_wide_integer(token: &str) -> bool {
    let digits = token.strip_prefix('-').unwrap_or(token);
    if digits.len() < 19
        || digits.starts_with('0')
        || !digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    if token.starts_with('-') {
        token.parse::<i64>().is_err()
    } else {
        token.parse::<u64>().is_err()
    }
}

struct DraftNumbers<I> {
    tokens: I,
    wide_integer: bool,
    unverified_float: bool,
}

impl<'a, I: Iterator<Item = &'a str>> DraftNumbers<I> {
    fn new(tokens: I) -> Self {
        Self {
            tokens,
            wide_integer: false,
            unverified_float: false,
        }
    }

    fn next_float_visit(&mut self) -> Option<&'a str> {
        self.tokens.find(|token| {
            let wide = is_wide_integer(token);
            self.wide_integer |= wide;
            // Serde also sends out-of-range integers and integer -0 to visit_f64.
            wide || *token == "-0" || is_decimal(token)
        })
    }

    fn read_float_visit(&mut self) -> Node {
        let number = match self.next_float_visit() {
            Some(_) if self.wide_integer => {
                // The range guard rejects this draft even if Serde parses the token.
                None
            }
            Some("-0") => Some(0.into()),
            Some(token) => draft_decimal(token),
            None => None,
        };
        if let Some(number) = number {
            Node::Number(number)
        } else {
            // Let Serde finish checking syntax before surfacing a number error.
            self.unverified_float = true;
            Node::Null
        }
    }

    fn finish(
        mut self,
        draft: Result<DraftInput, serde_json::Error>,
    ) -> Result<DraftInput, serde_json::Error> {
        // Preserve the range guard even when Serde refuses a number before visiting it.
        let mut unconsumed = false;
        while !self.wide_integer && self.next_float_visit().is_some() {
            unconsumed = true;
        }
        if self.wide_integer {
            return Err(serde::de::Error::custom(
                "unsupported draft integer outside the 64-bit JSON integer range",
            ));
        }
        let draft = draft?;
        if unconsumed || self.unverified_float {
            return Err(serde::de::Error::custom(
                "could not verify draft float against its JSON token",
            ));
        }
        Ok(draft)
    }
}

// The private seed passes one number cursor through all visits in source order.
struct NodeVisitor<'a, I>(&'a mut DraftNumbers<I>);

impl<'de, 'a, I: Iterator<Item = &'a str>> DeserializeSeed<'de> for NodeVisitor<'_, I> {
    type Value = DraftInput;

    fn deserialize<D: Deserializer<'de>>(self, input: D) -> Result<DraftInput, D::Error> {
        input.deserialize_any(self).map(DraftInput)
    }
}

impl<'de, 'a, I: Iterator<Item = &'a str>> Visitor<'de> for NodeVisitor<'_, I> {
    type Value = Node;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a JSON draft value")
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Node, E> {
        Ok(Node::Null)
    }
    fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Node, E> {
        Ok(Node::Bool(value))
    }
    fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Node, E> {
        Ok(Node::Number(value.into()))
    }
    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Node, E> {
        Ok(Node::Number(value.into()))
    }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Node, E> {
        Ok(self.0.read_float_visit())
    }
    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Node, E> {
        self.visit_string(value.into())
    }
    fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Node, E> {
        Ok(Node::String(value))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut input: A) -> Result<Node, A::Error> {
        let mut children = Vec::new();
        while let Some(child) = input.next_element_seed(NodeVisitor(self.0))? {
            children.push(child);
        }
        Ok(Node::Array(children))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut input: A) -> Result<Node, A::Error> {
        let mut children = DraftObject::new();
        while let Some(key) = input.next_key()? {
            let child = input.next_value_seed(NodeVisitor(self.0))?;
            // Replacing a duplicate retains its first slot and last value.
            children.insert(key, child);
        }
        Ok(Node::Object(children))
    }
}
