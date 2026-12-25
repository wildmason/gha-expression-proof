//! How GitHub's runner compares text and changes a value to text or a number.
//!
//! The rules come from `src/Sdk/DTExpressions2/Expressions2` in
//! `actions/runner`: `EvaluationResult.cs`, `Sdk/ExpressionUtility.cs` and
//! `Sdk/Functions/ToJson.cs`.

use serde_json::{Number, Value};
use std::cmp::Ordering;

/// The runner compares text with `OrdinalIgnoreCase`: it compares the capital
/// letters. .NET does not change the Turkish `ı` to `I`.
pub fn fold(ch: char) -> char {
    let mut upper = ch.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(upper), None) if ch != 'ı' => upper,
        _ => ch,
    }
}

pub fn folded(text: &str) -> String {
    text.chars().map(fold).collect()
}

pub fn same_text(left: &str, right: &str) -> bool {
    compare_text(left, right).is_eq()
}

pub fn compare_text(left: &str, right: &str) -> Ordering {
    left.chars().map(fold).cmp(right.chars().map(fold))
}

/// The text of a value inside an expression. A list and an object give only the
/// name of their kind.
pub fn text_of(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => number_text(value),
        Value::String(value) => value.clone(),
        Value::Array(_) => "Array".to_owned(),
        Value::Object(_) => "Object".to_owned(),
    }
}

/// The text of a value that is the whole result. A list or an object becomes
/// JSON, because the receipt has no other text for it.
pub fn result_text(value: &Value) -> String {
    match value {
        Value::Array(_) | Value::Object(_) => value.to_string(),
        _ => text_of(value),
    }
}

/// The number format `G15` of .NET: 15 digits, and an exponent for a very large
/// or a very small number.
fn number_text(number: &Number) -> String {
    let Some(value) = number.as_f64() else {
        return number.to_string();
    };
    let digits = format!("{value:.14e}");
    let Some((mantissa, exponent)) = digits.split_once('e') else {
        return digits;
    };
    let exponent = exponent.parse::<i32>().unwrap_or_default();
    if (-4..15).contains(&exponent) {
        return digits.parse::<f64>().unwrap_or(value).to_string();
    }
    let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
    let sign = if exponent < 0 { '-' } else { '+' };
    format!("{mantissa}E{sign}{:02}", exponent.abs())
}

/// The number that a text stands for, or `None` when it stands for no number.
pub fn parse_number(text: &str) -> Option<f64> {
    let text = text.trim();
    // The runner reads 32 bits, so `0xFFFFFFFF` is -1.
    let whole = |digits: &str, radix| {
        let has_digits = digits.chars().all(|ch| ch.is_digit(radix));
        let bits = u32::from_str_radix(digits, radix).ok()?;
        has_digits.then_some(f64::from(bits as i32))
    };
    if text.is_empty() {
        Some(0.0)
    } else if let Some(digits) = text.strip_prefix("0x") {
        whole(digits, 16)
    } else if let Some(digits) = text.strip_prefix("0o") {
        whole(digits, 8)
    } else if text == "Infinity" {
        Some(f64::INFINITY)
    } else if text == "-Infinity" {
        Some(f64::NEG_INFINITY)
    } else if text
        .chars()
        .all(|ch| matches!(ch, '0'..='9' | '+' | '-' | '.' | 'e' | 'E'))
    {
        text.parse().ok()
    } else {
        None
    }
}

/// The text that `toJSON()` gives. The keys have the order of the object.
pub fn pretty_json(value: &Value) -> String {
    let mut out = String::new();
    write_json(&mut out, value, 0);
    out
}

fn write_json(out: &mut String, value: &Value, depth: usize) {
    match value {
        Value::Number(number) => out.push_str(&number_text(number)),
        Value::Array(items) if !items.is_empty() => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                start_item(out, index, depth);
                write_json(out, item, depth + 1);
            }
            start_line(out, depth);
            out.push(']');
        }
        Value::Object(object) if !object.is_empty() => {
            out.push('{');
            for (index, (key, item)) in object.iter().enumerate() {
                start_item(out, index, depth);
                out.push_str(&Value::from(key.as_str()).to_string());
                out.push_str(": ");
                write_json(out, item, depth + 1);
            }
            start_line(out, depth);
            out.push('}');
        }
        _ => out.push_str(&value.to_string()),
    }
}

fn start_item(out: &mut String, index: usize, depth: usize) {
    if index > 0 {
        out.push(',');
    }
    start_line(out, depth + 1);
}

fn start_line(out: &mut String, depth: usize) {
    out.push('\n');
    out.push_str(&"  ".repeat(depth));
}
