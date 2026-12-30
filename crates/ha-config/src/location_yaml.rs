//! Preserve the stock implicit scalar types for native startup location values.

use serde_yaml::Value;
use std::collections::HashMap;
use yaml_rust2::{parser::Event, parser::Parser, scanner::TScalarStyle};

const FIELDS: [&str; 4] = ["radius", "elevation", "latitude", "longitude"];

#[derive(Clone, Copy)]
pub(crate) enum Scope {
    Other,
    Document,
    Section,
    Field,
}

impl Scope {
    pub(crate) fn child(self, key: &str) -> Self {
        match self {
            Self::Document if key == "homeassistant" => Self::Section,
            Self::Section if FIELDS.contains(&key) => Self::Field,
            _ => Self::Other,
        }
    }

    fn needs_syntax(self, value: &Value) -> bool {
        match self {
            Self::Document => string_field(value, "homeassistant")
                .is_some_and(|value| Self::Section.needs_syntax(value)),
            Self::Field => matches!(value, Value::String(_) | Value::Number(_)),
            Self::Other => false,
            Self::Section => FIELDS.iter().any(|field| {
                string_field(value, field).is_some_and(|value| Self::Field.needs_syntax(value))
            }),
        }
    }

    pub(crate) fn normalize(self, text: &str, value: &mut Value) -> Result<(), &'static str> {
        if self.needs_syntax(value) {
            Syntax::parse(text)?.apply(self, 0, value)?;
        }
        Ok(())
    }
}

fn string_field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Mapping(mapping) => mapping.get(key),
        _ => None,
    }
}

const MISALIGNED: &str = "could not match a YAML location value to its source";

// The event tape supplies only source shape and scalar style. serde_yaml remains
// the owner of values and mapping keys. Subtree ends let us skip unrelated values.
#[derive(Default)]
struct Syntax {
    nodes: Vec<(Event, usize)>,
    anchors: HashMap<usize, usize>,
}

impl Syntax {
    fn parse(text: &str) -> Result<Self, &'static str> {
        // The syntax parser expects the UTF-8 stream marker to be consumed.
        let mut parser = Parser::new_from_str(text.strip_prefix('\u{feff}').unwrap_or(text));
        let mut syntax = Self::default();
        let mut collections = Vec::<usize>::new();
        loop {
            let (event, _) = parser.next_token().map_err(|_| MISALIGNED)?;
            let index = syntax.nodes.len();
            let anchor = match &event {
                Event::DocumentEnd | Event::StreamEnd => break,
                Event::DocumentStart | Event::StreamStart => continue,
                Event::MappingEnd | Event::SequenceEnd => {
                    let start = collections.pop().ok_or(MISALIGNED)?;
                    syntax.nodes[start].1 = index + 1;
                    0
                }
                Event::MappingStart(anchor, _) | Event::SequenceStart(anchor, _) => {
                    collections.push(index);
                    *anchor
                }
                Event::Scalar(_, _, anchor, _) => *anchor,
                _ => 0,
            };
            if anchor != 0 {
                syntax.anchors.insert(anchor, index);
            }
            syntax.nodes.push((event, index + 1));
        }
        Ok(syntax)
    }

    fn resolve(&self, index: usize) -> Option<usize> {
        match &self.nodes.get(index)?.0 {
            Event::Alias(anchor) => self.anchors.get(anchor).copied(),
            _ => Some(index),
        }
    }

    fn field(&self, index: usize, key: &str) -> Option<usize> {
        let index = self.resolve(index)?;
        let (Event::MappingStart(_, _), end) = self.nodes.get(index)? else {
            return None;
        };
        let mut next_key = index + 1;
        while next_key < end - 1 {
            let value = self.nodes[next_key].1;
            let key_event = &self.nodes[self.resolve(next_key)?].0;
            if let Event::Scalar(text, _, _, tag) = key_event {
                if text == key
                    && tag.as_ref().map_or(true, |tag| {
                        // Verbatim tags carry the full URI in the suffix.
                        "tag:yaml.org,2002:str".strip_prefix(&tag.handle)
                            == Some(tag.suffix.as_str())
                    })
                {
                    return Some(value);
                }
            }
            next_key = self.nodes.get(value)?.1;
        }
        None
    }

    fn apply(&self, scope: Scope, index: usize, value: &mut Value) -> Result<(), &'static str> {
        match (scope, value) {
            (Scope::Document | Scope::Section, Value::Mapping(mapping)) => {
                let keys: &[&str] = match scope {
                    Scope::Document => &["homeassistant"],
                    _ => &FIELDS,
                };
                for &key in keys {
                    let child = scope.child(key);
                    if let Some(value) = mapping.get_mut(key) {
                        if child.needs_syntax(value) {
                            self.apply(child, self.field(index, key).ok_or(MISALIGNED)?, value)?;
                        }
                    }
                }
            }
            (Scope::Field, value) => {
                let event = &self.nodes[self.resolve(index).ok_or(MISALIGNED)?].0;
                if let Event::Scalar(text, TScalarStyle::Plain, _, None) = event {
                    normalize_plain(text, value)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn normalize_plain(text: &str, value: &mut Value) -> Result<(), &'static str> {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let negative = text.starts_with('-');
    if matches!(value, Value::Number(_)) {
        // serde_yaml resolves YAML 1.2 octal. Stock leaves this spelling as text.
        if let Some(digits) = unsigned.strip_prefix("0o") {
            if integer(digits, 8, negative).as_ref() != Some(&*value) {
                return Err(MISALIGNED);
            }
            *value = Value::String(text.to_owned());
        }
        return Ok(());
    }
    if !matches!(value, Value::String(decoded) if decoded == text) {
        return Err(MISALIGNED);
    }

    let boolean = match text {
        "yes" | "Yes" | "YES" | "on" | "On" | "ON" => Some(true),
        "no" | "No" | "NO" | "off" | "Off" | "OFF" => Some(false),
        _ => None,
    };
    if let Some(boolean) = boolean {
        *value = Value::Bool(boolean);
        return Ok(());
    }

    let (digits, radix) = if let Some(digits) = unsigned.strip_prefix("0b") {
        (digits, 2)
    } else if let Some(digits) = unsigned.strip_prefix("0x") {
        (digits, 16)
    } else if unsigned.starts_with('0') && unsigned.len() > 1 {
        (unsigned, 8)
    } else if unsigned.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        (unsigned, 10)
    } else {
        return Ok(());
    };
    if digits.is_empty()
        || !digits
            .chars()
            .all(|digit| digit == '_' || digit.is_digit(radix))
    {
        return Ok(());
    }
    let digits = digits.replace('_', "");
    *value = integer(&digits, radix, negative).ok_or("YAML location integer is out of range")?;
    Ok(())
}

fn integer(digits: &str, radix: u32, negative: bool) -> Option<Value> {
    let magnitude = u64::from_str_radix(digits, radix).ok()?;
    if negative {
        i64::try_from(-i128::from(magnitude)).ok().map(Value::from)
    } else {
        Some(Value::from(magnitude))
    }
}
