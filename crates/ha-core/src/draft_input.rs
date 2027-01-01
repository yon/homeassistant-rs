//! Raw JSON input for draft validation. Object order belongs to the source.

use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Number;
use std::collections::BTreeMap;
use std::fmt;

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
    /// data. Decimal and exponent forms follow the JSON float contract.
    pub fn from_json(source: &str) -> Result<Self, serde_json::Error> {
        check_integer_range(source)?;
        serde_json::from_str::<DecodedDraft>(source).map(|decoded| decoded.0)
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

// Serde JSON can dispatch an out-of-range integer to visit_f64, where its
// original type and digits are gone. Check integer tokens on the input bytes.
// The actual decoder still owns JSON syntax, float parsing and nesting limits.
fn check_integer_range(source: &str) -> Result<(), serde_json::Error> {
    let mut bytes = source.bytes().enumerate().peekable();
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
                if is_wide_integer(&source[start..end]) {
                    return Err(serde::de::Error::custom(
                        "unsupported draft integer outside the 64-bit JSON integer range",
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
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

// Keep Deserialize private to the guarded entry point and its recursive visitor.
struct DecodedDraft(DraftInput);

impl<'de> Deserialize<'de> for DecodedDraft {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        input.deserialize_any(NodeVisitor).map(DraftInput).map(Self)
    }
}

struct NodeVisitor;

impl<'de> Visitor<'de> for NodeVisitor {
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
    fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Node, E> {
        Number::from_f64(value)
            .map(Node::Number)
            .ok_or_else(|| E::custom("expected a finite JSON number"))
    }
    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Node, E> {
        self.visit_string(value.into())
    }
    fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Node, E> {
        Ok(Node::String(value))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut input: A) -> Result<Node, A::Error> {
        let mut children = Vec::new();
        while let Some(DecodedDraft(child)) = input.next_element()? {
            children.push(child);
        }
        Ok(Node::Array(children))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut input: A) -> Result<Node, A::Error> {
        let mut children = DraftObject::new();
        while let Some((key, DecodedDraft(child))) = input.next_entry()? {
            // Replacing a duplicate retains its first slot and last value.
            children.insert(key, child);
        }
        Ok(Node::Object(children))
    }
}
