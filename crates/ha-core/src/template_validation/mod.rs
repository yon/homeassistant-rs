//! Typed boundary for Home Assistant template validation decisions.

use crate::{EntityId, STATE_UNAVAILABLE, STATE_UNKNOWN};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashMap;
use thiserror::Error;

mod number;
#[cfg(test)]
mod tests;
mod unicode;
mod value;

pub(crate) use number::python_float_text;
pub(crate) use unicode::decimal_digit;
pub use unicode::python_whitespace;
pub(crate) use value::quoted as write_python_quoted;

use number::{parse_numeric_text, Integer, NumberRule};
use unicode::nfkc_url_delimiter;
use value::{key_probe, Decoder, Kind, Value};

/// Formats a JSON number with Python's spelling, preserving integer precision.
pub fn python_json_number_text(number: &serde_json::Number) -> String {
    match number.as_f64() {
        Some(value) if number.is_f64() && value.is_finite() => python_float_text(value),
        _ => number.to_string(),
    }
}

const ON: [&str; 5] = ["1", "true", "yes", "on", "enable"];
const OFF: [&str; 5] = ["0", "false", "no", "off", "disable"];

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Validate {
        target: Target,
        validator: Validator,
        input: Input,
        #[serde(default)]
        none_on_unknown_unavailable: bool,
    },
    Identifier {
        kind: IdentifierKind,
        platform: Platform,
        config: EntityConfig,
        #[serde(default)]
        section_unique_id: Option<String>,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    Assigned {
        entity_id: EntityId,
        attribute: String,
    },
    Preview {
        name: String,
        attribute: String,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Validator {
    Enum {
        members: Vec<String>,
        #[serde(default)]
        deprecated: Vec<String>,
        #[serde(default)]
        on: Option<String>,
        #[serde(default)]
        off: Option<String>,
    },
    Boolean {
        #[serde(default)]
        as_true: Vec<String>,
        #[serde(default)]
        as_false: Vec<String>,
    },
    Number {
        return_type: NumberKind,
        #[serde(default)]
        bounds: Bounds,
    },
    ListOfStrings {
        #[serde(default)]
        none_on_empty: bool,
    },
    ItemInList {
        #[serde(deserialize_with = "required_snapshot")]
        items: Option<Vec<Input>>,
        #[serde(default)]
        items_attribute: Option<String>,
        #[serde(default)]
        stringify_result: bool,
    },
    Url,
    String,
}

fn required_snapshot<'de, D>(deserializer: D) -> Result<Option<Vec<Input>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::deserialize(deserializer)
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NumberKind {
    Int,
    Float,
}

/// A numeric limit. Bare signed and unsigned integers retain their native precision.
/// A canonical decimal string represents an exact integer of any size.
/// Floats require `{"float":"..."}` to preserve their value through JSON.
#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "WireBound")]
pub enum Bound {
    Signed(i64),
    Unsigned(u64),
    Decimal(DecimalBound),
    Float(f64),
}

/// A checked, canonical decimal integer used as a numeric limit.
#[derive(Clone, Debug)]
pub struct DecimalBound(Integer);

#[derive(Deserialize)]
#[serde(untagged)]
enum WireBound {
    Signed(i64),
    Unsigned(u64),
    Decimal(String),
    ExplicitFloat(ExplicitFloat),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ExplicitFloat {
    float: String,
}

impl TryFrom<WireBound> for Bound {
    type Error = &'static str;

    fn try_from(wire: WireBound) -> Result<Self, Self::Error> {
        match wire {
            WireBound::Decimal(text) => Integer::parse(&text)
                .filter(|integer| integer.text() == text)
                .map(|integer| Self::Decimal(DecimalBound(integer)))
                .ok_or("numeric bound requires a canonical decimal integer"),
            WireBound::ExplicitFloat(ExplicitFloat { float }) => float
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .map(Self::Float)
                .ok_or("explicit numeric bound requires a finite float"),
            WireBound::Signed(value) => Ok(Self::Signed(value)),
            WireBound::Unsigned(value) => Ok(Self::Unsigned(value)),
        }
    }
}

impl Serialize for Bound {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Decimal(DecimalBound(value)) => serializer.serialize_str(value.text()),
            Self::Float(value) if !value.is_finite() => {
                Err(serde::ser::Error::custom("numeric bound must be finite"))
            }
            Self::Float(value) => ExplicitFloat {
                float: format!("{value:?}"),
            }
            .serialize(serializer),
            Self::Signed(value) => serializer.serialize_i64(*value),
            Self::Unsigned(value) => serializer.serialize_u64(*value),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Bounds {
    #[default]
    Unbounded,
    Minimum {
        min: Bound,
    },
    Maximum {
        max: Bound,
    },
    Inclusive {
        min: Bound,
        max: Bound,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub value: DynamicValue,
    pub display: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum DynamicValue {
    Null,
    Bool(bool),
    Int(String),
    Float(String),
    String(String),
    List(Vec<Input>),
    Set(Vec<Input>),
    Dict(Vec<(Input, Input)>),
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentifierKind {
    Display,
    Repair,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    AlarmControlPanel,
    BinarySensor,
    Button,
    Climate,
    Cover,
    DeviceTracker,
    Event,
    Fan,
    Image,
    Light,
    Lock,
    MediaPlayer,
    Number,
    Select,
    Sensor,
    Switch,
    Update,
    Vacuum,
    WaterHeater,
    Weather,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EntityConfig {
    pub template_name: Option<String>,
    pub default_entity_id: Option<EntityId>,
    pub unique_id: Option<String>,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Output {
    Null,
    Bool(bool),
    Int(String),
    Float(String),
    String(String),
    Strings(Vec<String>),
    EnumMember(String),
    Input,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub result: Output,
    pub diagnostic: Option<String>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RequestError {
    #[error("invalid template validator request: {0}")]
    Invalid(String),
    #[error("int too large to convert to float")]
    IntegerToFloatOverflow,
}

struct EnumRule<'a> {
    members: &'a [String],
    catalog: HashMap<&'a str, bool>,
    on: Option<&'a str>,
    off: Option<&'a str>,
}

impl<'a> EnumRule<'a> {
    fn new(
        members: &'a [String],
        deprecated: &[String],
        on: Option<&str>,
        off: Option<&str>,
    ) -> Result<Self, RequestError> {
        let invalid = || RequestError::Invalid("invalid enum member catalog or mapping".into());
        let mut catalog = HashMap::with_capacity(members.len());
        for member in members {
            if key_probe(catalog.insert(member.as_str(), true)).is_some() {
                return Err(invalid());
            }
        }
        for member in deprecated {
            *key_probe(catalog.get_mut(member.as_str())).ok_or_else(invalid)? = false;
        }
        let find = |label: Option<&str>| {
            label
                .map(|label| {
                    key_probe(catalog.get_key_value(label))
                        .map(|(&member, _)| member)
                        .ok_or_else(invalid)
                })
                .transpose()
        };
        let on = find(on)?.filter(|member| !member.is_empty());
        let off = find(off)?.filter(|member| !member.is_empty());
        Ok(Self {
            members,
            catalog,
            on,
            off,
        })
    }

    fn convert(&self, input: &Value<'_>) -> Decision {
        if let Kind::String(text) = input.kind() {
            let normalized = normalized(text);
            if let Some(&true) = key_probe(self.catalog.get(normalized.as_str())) {
                return Decision::Keep(Output::EnumMember(normalized));
            }
        }
        let mapping = match boolean(input, &[], &[]) {
            Some(true) => self.on,
            Some(false) => self.off,
            None => None,
        };
        if let Some(member) = mapping {
            return Decision::Keep(Output::EnumMember(member.to_owned()));
        }
        let expected = self
            .members
            .iter()
            .map(String::as_str)
            .filter(|member| key_probe(self.catalog.get(member)).copied() == Some(true))
            .chain(self.on.into_iter().flat_map(|_| ON))
            .chain(self.off.into_iter().flat_map(|_| OFF));
        Decision::Reject(one_of(expected))
    }
}

enum Rule<'a> {
    Enum(EnumRule<'a>),
    Boolean {
        as_true: &'a [String],
        as_false: &'a [String],
    },
    Number(NumberRule),
    ListOfStrings {
        none_on_empty: bool,
    },
    ItemInList {
        items: Vec<Value<'a>>,
        items_attribute: Option<&'a str>,
        stringify_result: bool,
    },
    Url,
    String,
}

impl<'a> Rule<'a> {
    fn new(validator: &'a Validator, decoder: &mut Decoder<'a>) -> Result<Self, RequestError> {
        Ok(match validator {
            Validator::Boolean { as_true, as_false } => Self::Boolean { as_true, as_false },
            Validator::Enum {
                members,
                deprecated,
                on,
                off,
            } => Self::Enum(EnumRule::new(
                members,
                deprecated,
                on.as_deref(),
                off.as_deref(),
            )?),
            Validator::ItemInList {
                items,
                items_attribute,
                stringify_result,
            } => Self::ItemInList {
                items: decoder.list(items.as_deref().unwrap_or_default())?,
                items_attribute: items_attribute.as_deref(),
                stringify_result: *stringify_result,
            },
            Validator::ListOfStrings { none_on_empty } => Self::ListOfStrings {
                none_on_empty: *none_on_empty,
            },
            Validator::Number {
                return_type,
                bounds,
            } => Self::Number(NumberRule::new(*return_type, bounds)?),
            Validator::String => Self::String,
            Validator::Url => Self::Url,
        })
    }

    fn convert(self, input: &Value<'_>) -> Result<Decision, RequestError> {
        Ok(match self {
            Self::Boolean { as_true, as_false } => boolean(input, as_true, as_false).map_or_else(
                || {
                    Decision::Reject(one_of(
                        ON.into_iter()
                            .chain(OFF)
                            .chain(as_true.iter().chain(as_false).map(String::as_str)),
                    ))
                },
                |value| Decision::Keep(Output::Bool(value)),
            ),
            Self::Enum(rule) => rule.convert(input),
            Self::ItemInList {
                items,
                items_attribute,
                stringify_result,
            } => {
                if items.is_empty() {
                    return Ok(items_attribute
                        .filter(|name| !name.is_empty())
                        .map_or(Decision::Keep(Output::Null), |name| {
                            Decision::Reject(format!("{name} is empty"))
                        }));
                }
                if stringify_result {
                    let result = input.python_text();
                    if items
                        .iter()
                        .any(|item| matches!(item.kind(), Kind::String(text) if *text == result))
                    {
                        return Ok(Decision::Keep(Output::String(result)));
                    }
                } else if items.iter().any(|item| item.same_as(input)) {
                    return Ok(Decision::Keep(Output::Input));
                }
                Decision::Reject(one_of(items.iter().map(|item| item.display)))
            }
            Self::ListOfStrings { none_on_empty } => list_of_strings(input, none_on_empty),
            Self::Number(rule) => validate_number(&rule, input)?,
            Self::String => stringify(input),
            Self::Url => {
                let result = if let Kind::String(text) = input.kind() {
                    url(text)?
                } else {
                    None
                };
                result.map_or_else(
                    || Decision::Reject("expected a url".into()),
                    |value| Decision::Keep(Output::String(value.to_owned())),
                )
            }
        })
    }
}

fn list_of_strings(input: &Value<'_>, none_on_empty: bool) -> Decision {
    match input.kind() {
        Kind::List(items) if items.is_empty() && none_on_empty => Decision::Keep(Output::Null),
        Kind::List(items) => Decision::Keep(Output::Strings(
            items.iter().map(Value::python_text).collect(),
        )),
        _ => Decision::Reject("expected a list of strings".into()),
    }
}

fn validate_number(rule: &NumberRule, input: &Value<'_>) -> Result<Decision, RequestError> {
    let result = match input.kind() {
        Kind::Float(value) => rule.float(value.value()),
        Kind::Int(value) => rule.integer(value)?,
        Kind::String(text) => parse_numeric_text(text).and_then(|value| rule.float(value)),
        _ => None,
    };
    Ok(result.map_or_else(|| Decision::Reject(rule.expected()), Decision::Keep))
}

fn stringify(input: &Value<'_>) -> Decision {
    match input.kind() {
        Kind::List(_) | Kind::Dict(_) => Decision::Reject("expected a string".into()),
        _ => Decision::Keep(Output::String(input.python_text())),
    }
}

enum Decision {
    Keep(Output),
    Reject(String),
}

fn one_of<'a>(expected: impl Iterator<Item = &'a str>) -> String {
    format!(
        "expected one of {}",
        expected.collect::<Vec<_>>().join(", ")
    )
}

fn normalized(text: &str) -> String {
    text.to_lowercase()
        .trim_matches(python_whitespace)
        .to_owned()
}

fn boolean(input: &Value<'_>, as_true: &[String], as_false: &[String]) -> Option<bool> {
    match input.kind() {
        Kind::Bool(value) => Some(*value),
        Kind::Float(value) => Some(value.value() != 0.0),
        Kind::Int(value) => Some(!value.is_zero()),
        Kind::String(text) => {
            let text = normalized(text);
            if as_true.contains(&text) {
                Some(true)
            } else if as_false.contains(&text) {
                Some(false)
            } else if ON.contains(&text.as_str()) {
                Some(true)
            } else if OFF.contains(&text.as_str()) {
                Some(false)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn url(text: &str) -> Result<Option<&str>, RequestError> {
    let text = text.trim_matches(python_whitespace);
    if text.bytes().any(|b| b.is_ascii_control()) {
        return Ok(None);
    }
    let (scheme, rest) = text
        .split_once(':')
        .filter(|(scheme, _)| valid_url_scheme(scheme))
        .unwrap_or(("", text));
    let Some(rest) = rest.strip_prefix("//") else {
        return Ok(None);
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();

    // Stock parses the authority before applying the allowed-scheme and port rules.
    let (host, port) = parse_url_authority(authority)?;
    if authority.chars().any(nfkc_url_delimiter) {
        return Err(RequestError::Invalid(
            "URL authority contains invalid characters under NFKC normalization".into(),
        ));
    }
    let allowed_scheme =
        scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http");
    Ok((allowed_scheme
        && !authority.is_empty()
        && !host.chars().any(python_whitespace)
        && (port.is_empty()
            || (port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok())))
    .then_some(text))
}

fn valid_url_scheme(scheme: &str) -> bool {
    let mut bytes = scheme.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn parse_url_authority(authority: &str) -> Result<(&str, &str), RequestError> {
    let invalid_bracketed_host =
        || RequestError::Invalid("URL authority contains an invalid bracketed host".into());
    // Stock checks bracket presence in the whole authority, including userinfo.
    let has_open_bracket = authority.contains('[');
    if has_open_bracket != authority.contains(']') {
        return Err(invalid_bracketed_host());
    }
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let (host, port) = if let Some((before_bracket, bracketed)) = host_port.split_once('[') {
        if !before_bracket.is_empty() {
            return Err(invalid_bracketed_host());
        }
        // Like str.partition, keep the entire hostname when the closing bracket
        // was found only in userinfo.
        let (host, suffix) = bracketed.split_once(']').unwrap_or((bracketed, ""));
        let port = suffix
            .strip_prefix(':')
            .or_else(|| suffix.is_empty().then_some(""))
            .ok_or_else(invalid_bracketed_host)?;
        (host, port)
    } else {
        host_port.split_once(':').unwrap_or((host_port, ""))
    };
    if has_open_bracket && !valid_bracketed_host(host) {
        return Err(invalid_bracketed_host());
    }
    Ok((host, port))
}

fn valid_bracketed_host(host: &str) -> bool {
    if let Some(future) = host.strip_prefix(['v', 'V']) {
        return future.split_once('.').is_some_and(|(version, address)| {
            !version.is_empty()
                && version.bytes().all(|b| b.is_ascii_hexdigit())
                && !address.is_empty()
        });
    }
    host.parse::<std::net::Ipv6Addr>().is_ok()
        || host.split_once('%').is_some_and(|(ip, zone)| {
            !zone.is_empty() && !zone.contains('%') && ip.parse::<std::net::Ipv6Addr>().is_ok()
        })
}

impl Platform {
    fn default_name(&self) -> &'static str {
        match self {
            Self::AlarmControlPanel => "Template Alarm Control Panel",
            Self::BinarySensor => "Template Binary Sensor",
            Self::Button => "Template Button",
            Self::Climate => "Template Climate",
            Self::Cover => "Template Cover",
            Self::DeviceTracker => "Template Device Tracker",
            Self::Event => "Template Event",
            Self::Fan => "Template Fan",
            Self::Image => "Template Image",
            Self::Light => "Template Light",
            Self::Lock => "Template Lock",
            Self::MediaPlayer => "Template Media Player",
            Self::Number => "Template Number",
            Self::Select => "Template Select",
            Self::Sensor => "Template Sensor",
            Self::Switch => "Template Switch",
            Self::Update => "Template Update",
            Self::Vacuum => "Template Vacuum",
            Self::WaterHeater => "Template Water Heater",
            Self::Weather => "Template Weather",
        }
    }
}

fn identifier(
    kind: IdentifierKind,
    platform: Platform,
    config: EntityConfig,
    section: Option<String>,
) -> Result<String, RequestError> {
    let default = platform.default_name();
    let unique = config.unique_id.filter(|id| !id.is_empty());
    let name = config.template_name.filter(|name| name != default);
    if matches!(kind, IdentifierKind::Repair) {
        if let Some(id) = unique {
            return Ok(match section.filter(|section| !section.is_empty()) {
                Some(section) => format!("unique_id: {section}-{id}"),
                None => format!("unique_id: {id}"),
            });
        }
        if let Some(id) = config.default_entity_id {
            return Ok(format!("default_entity_id: {id}"));
        }
    } else {
        if section.is_some() {
            return Err(RequestError::Invalid(
                "a section requires a repair identifier".into(),
            ));
        }
        if let Some(name) = name {
            return Ok(format!("name: {name}"));
        }
        if let Some(id) = config.default_entity_id {
            return Ok(format!("default_entity_id: {id}"));
        }
        if let Some(id) = unique {
            return Ok(format!("unique_id: {id}"));
        }
    }
    Ok(format!("name: {}", name.as_deref().unwrap_or(default)))
}

fn diagnostic(target: Target, display: &str, expected: String) -> String {
    // When membership stringifies an input it still shows the same input text.
    match target {
        Target::Assigned {
            entity_id,
            attribute,
        } => format!(
            "Received invalid {} {attribute}: {display} for entity {entity_id}, {expected}",
            entity_id.domain(),
        ),
        Target::Preview { name, attribute } => {
            format!("Received invalid {attribute}: {display} for entity {name}, {expected}")
        }
    }
}

/// Run a template validation or identifier decision without I/O.
///
/// # Errors
/// Returns a request error for malformed typed input, invalid validator configuration,
/// or an integer that overflows when converted to float.
pub fn execute(request: Request) -> Result<Outcome, RequestError> {
    match request {
        Request::Validate {
            target,
            validator,
            input,
            none_on_unknown_unavailable,
        } => {
            let mut decoder = Decoder::default();
            let input = decoder.value(&input)?;
            let rule = Rule::new(&validator, &mut decoder)?;
            let absent = matches!(input.kind(), Kind::Null)
                || (none_on_unknown_unavailable
                    && matches!(input.kind(), Kind::String(text) if matches!(text.to_lowercase().as_str(), STATE_UNKNOWN | STATE_UNAVAILABLE)));
            let decision = if absent {
                Decision::Keep(Output::Null)
            } else {
                rule.convert(&input)?
            };
            Ok(match decision {
                Decision::Keep(result) => Outcome {
                    result,
                    diagnostic: None,
                },
                Decision::Reject(expected) => Outcome {
                    result: Output::Null,
                    diagnostic: Some(diagnostic(target, input.display, expected)),
                },
            })
        }
        Request::Identifier {
            kind,
            platform,
            config,
            section_unique_id,
        } => Ok(Outcome {
            result: Output::String(identifier(kind, platform, config, section_unique_id)?),
            diagnostic: None,
        }),
    }
}
