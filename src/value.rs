use crate::text::{compare_text, folded, parse_number, same_text, text_of};
use serde_json::{Map, Value};
use std::cmp::Ordering;

/// Where a value is in the context: the name of the context, then each key or
/// index. A value that an expression makes has no path.
type ContextPath = Option<Vec<String>>;

/// A value during the evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct GhaValue {
    pub json: Value,
    /// GitHub compares two lists or two objects by reference. Two values with
    /// the same path are the same value.
    path: ContextPath,
    /// The path of each item, when an object filter (`.*`) made this list.
    filtered: Option<Vec<ContextPath>>,
    missing: bool,
}

impl GhaValue {
    pub fn new(json: Value) -> Self {
        Self::at(json, None)
    }

    /// The value of one context, such as `github`.
    pub fn context(name: &str, json: Value) -> Self {
        Self::at(json, Some(vec![folded(name)]))
    }

    /// A value that is not there. It is null, as on GitHub.
    pub fn missing() -> Self {
        Self {
            missing: true,
            ..Self::new(Value::Null)
        }
    }

    /// The result of an object filter.
    pub fn filtered(items: Vec<Self>) -> Self {
        let (values, paths) = items.into_iter().map(|item| (item.json, item.path)).unzip();
        Self {
            filtered: Some(paths),
            ..Self::new(Value::Array(values))
        }
    }

    fn at(json: Value, path: ContextPath) -> Self {
        Self {
            json,
            path,
            filtered: None,
            missing: false,
        }
    }

    pub fn is_collection(&self) -> bool {
        matches!(self.json, Value::Array(_) | Value::Object(_))
    }

    pub fn is_filtered(&self) -> bool {
        self.filtered.is_some()
    }

    pub fn is_context(&self, name: &str) -> bool {
        matches!(self.path.as_deref(), Some([context]) if same_text(context, name))
    }

    pub fn truthy(&self) -> bool {
        match &self.json {
            Value::Null => false,
            Value::Bool(value) => *value,
            Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
            Value::String(value) => !value.is_empty(),
            Value::Array(_) | Value::Object(_) => true,
        }
    }

    pub fn text(&self) -> String {
        text_of(&self.json)
    }

    pub fn number(&self) -> Option<f64> {
        match &self.json {
            Value::Null => Some(0.0),
            Value::Bool(value) => Some(f64::from(u8::from(*value))),
            Value::Number(value) => value.as_f64(),
            Value::String(value) => parse_number(value),
            Value::Array(_) | Value::Object(_) => None,
        }
    }

    /// The value in a receipt. A value that is not there is an empty text.
    pub fn into_receipt_json(self) -> Value {
        if self.missing {
            Value::String(String::new())
        } else {
            self.json
        }
    }

    /// The items of a list, or the values of an object.
    pub fn into_items(self) -> Vec<Self> {
        match self.json {
            Value::Array(values) => values
                .into_iter()
                .enumerate()
                .map(|(index, json)| match &self.filtered {
                    Some(paths) => Self::at(json, paths[index].clone()),
                    None => Self::at(json, path_below(&self.path, index.to_string())),
                })
                .collect(),
            Value::Object(object) => object
                .into_iter()
                .map(|(key, json)| Self::at(json, path_below(&self.path, folded(&key))))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The value of a key in an object.
    pub fn into_property(self, name: &str, exact_case: bool) -> Option<Self> {
        let Value::Object(mut object) = self.json else {
            return None;
        };
        let key = if exact_case {
            name.to_owned()
        } else {
            find_key(&object, name)?.to_owned()
        };
        let json = object.remove(&key)?;
        Some(Self::at(json, path_below(&self.path, folded(&key))))
    }
}

fn path_below(path: &ContextPath, step: String) -> ContextPath {
    let mut path = path.clone()?;
    path.push(step);
    Some(path)
}

/// Finds a key without regard to case. The spelling that is there comes first.
fn find_key<'a>(object: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    let spelled = object.get_key_value(name).map(|(key, _)| key);
    spelled
        .or_else(|| object.keys().find(|key| same_text(key, name)))
        .map(String::as_str)
}

/// The value of a key in an object, without regard to case.
pub fn lookup<'a>(object: &'a Value, name: &str) -> Option<&'a Value> {
    let object = object.as_object()?;
    object.get(find_key(object, name)?)
}

/// `EvaluationResult.AbstractEqual` in the runner.
pub fn loose_equal(left: &GhaValue, right: &GhaValue) -> bool {
    match (&left.json, &right.json) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::String(left), Value::String(right)) => same_text(left, right),
        (Value::Array(_), Value::Array(_)) | (Value::Object(_), Value::Object(_)) => {
            left.path.is_some() && left.path == right.path
        }
        _ => matches!(
            (left.number(), right.number()),
            (Some(left), Some(right)) if left == right
        ),
    }
}

/// `AbstractLessThan` and `AbstractGreaterThan`. `None` means that the two
/// values have no order.
pub fn loose_compare(left: &GhaValue, right: &GhaValue) -> Option<Ordering> {
    if loose_equal(left, right) {
        return Some(Ordering::Equal);
    }
    match (&left.json, &right.json) {
        (Value::String(left), Value::String(right)) => Some(compare_text(left, right)),
        _ => left.number()?.partial_cmp(&right.number()?),
    }
}
