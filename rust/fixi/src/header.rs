//! Header keywords.

use std::collections::BTreeMap;

/// A keyword value.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(untagged))]
pub enum Value {
    /// `T` / `F`.
    Bool(bool),
    /// Integer.
    Int(i64),
    /// Real number.
    Float(f64),
    /// Character string (quotes removed, trailing blanks trimmed).
    String(String),
}

impl Value {
    /// Integer view: floats are truncated, numeric strings parsed, booleans 0 / 1.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(v) => Some(*v),
            Value::Float(v) => Some(*v as i64),
            Value::String(v) => v.trim().parse::<i64>().ok(),
            Value::Bool(v) => Some(i64::from(*v)),
        }
    }

    /// Real view: numeric strings parsed (Fortran `D` exponents accepted).
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(v) => Some(*v as f64),
            Value::Float(v) => Some(*v),
            Value::String(v) => v.trim().replace(['D', 'd'], "E").parse::<f64>().ok(),
            Value::Bool(v) => Some(if *v { 1.0 } else { 0.0 }),
        }
    }

    /// The value as it would read in a card, without quotes.
    pub fn to_text(&self) -> String {
        match self {
            Value::String(v) => v.trim().to_string(),
            Value::Int(v) => v.to_string(),
            Value::Float(v) => v.to_string(),
            Value::Bool(v) => (if *v { "T" } else { "F" }).to_string(),
        }
    }
}

/// Keywords of an HDU plus its raw 80-character cards.
///
/// Values are keyed by keyword name. `HISTORY` and `COMMENT` cards are kept
/// under `HISTORY__<n>` / `COMMENT__<n>`. Spec 4 replaces this with an
/// ordered card model; `cards()` already preserves the original order.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Header {
    values: BTreeMap<String, Value>,
    cards: Vec<String>,
}

impl Header {
    /// Builds a header from parsed values and raw cards.
    pub fn new(values: BTreeMap<String, Value>, cards: Vec<String>) -> Self {
        Self { values, cards }
    }

    /// Value of a keyword.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    /// Sets a keyword, returning the previous value.
    pub fn insert(&mut self, key: impl Into<String>, value: Value) -> Option<Value> {
        self.values.insert(key.into(), value)
    }

    /// Removes a keyword.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.values.remove(key)
    }

    /// Keywords in name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.values.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// The keyword map.
    pub fn values(&self) -> &BTreeMap<String, Value> {
        &self.values
    }

    /// Raw cards, in file order, `END` included.
    pub fn cards(&self) -> &[String] {
        &self.cards
    }

    /// Number of keywords.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether there is no keyword.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}
