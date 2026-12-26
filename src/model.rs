use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type SchemaVersion = u32;
pub const SCHEMA_VERSION: SchemaVersion = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
    Skip,
}

impl CheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    pub id: String,
    pub status: CheckStatus,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Check {
    pub fn pass(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            status: CheckStatus::Pass,
            message: message.into(),
            detail: None,
        }
    }

    pub fn fail(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            status: CheckStatus::Fail,
            message: message.into(),
            detail: None,
        }
    }

    pub fn skip(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            status: CheckStatus::Skip,
            message: message.into(),
            detail: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReceiptSummary {
    pub passed: usize,
    pub warnings: usize,
    pub failed: usize,
    pub skipped: usize,
}

impl ReceiptSummary {
    pub fn from_checks(checks: &[Check]) -> Self {
        let mut summary = Self::default();
        for check in checks {
            match check.status {
                CheckStatus::Pass => summary.passed += 1,
                CheckStatus::Warn => summary.warnings += 1,
                CheckStatus::Fail => summary.failed += 1,
                CheckStatus::Skip => summary.skipped += 1,
            }
        }
        summary
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluationReceipt {
    pub schema_version: SchemaVersion,
    pub tool: ToolInfo,
    #[serde(with = "rfc3339_auto_si")]
    pub checked_at: Timestamp,
    pub mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expression: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendered: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_string: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truthy: Option<bool>,
    pub contexts: Vec<String>,
    pub functions: Vec<String>,
    pub references: Vec<String>,
    pub summary: ReceiptSummary,
    pub checks: Vec<Check>,
}

impl EvaluationReceipt {
    pub fn has_failures(&self) -> bool {
        self.summary.failed > 0
    }
}

pub fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

mod rfc3339_auto_si {
    use jiff::Timestamp;
    use jiff::fmt::temporal::DateTimePrinter;
    use serde::{Deserialize, Deserializer, Serializer};

    /// Serialize `Timestamp` byte-for-byte like `chrono::DateTime<Utc>`:
    /// RFC 3339 UTC with `SecondsFormat::AutoSi` (0, 3, 6, or 9 fractional
    /// digits) and trailing `Z`.
    pub(crate) fn serialize<S>(timestamp: &Timestamp, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let nanos = timestamp.subsec_nanosecond().rem_euclid(1_000_000_000);
        let precision = if nanos == 0 {
            0
        } else if nanos % 1_000_000 == 0 {
            3
        } else if nanos % 1_000 == 0 {
            6
        } else {
            9
        };
        let formatted = DateTimePrinter::new()
            .precision(Some(precision))
            .timestamp_to_string(timestamp);
        serializer.serialize_str(&formatted)
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<Timestamp, D::Error>
    where
        D: Deserializer<'de>,
    {
        Timestamp::deserialize(deserializer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ground-truth vectors captured directly against `chrono::DateTime<Utc>`'s
    /// serde serialization (RFC 3339 with `SecondsFormat::AutoSi` — 0, 3, 6, or
    /// 9 fractional digits — and trailing `Z`).
    const CHRONO_JSON_VECTORS: &[(i64, i32, &str)] = &[
        (1_778_502_896, 0, "2026-05-11T12:34:56Z"),
        (1_778_502_896, 1_000_000, "2026-05-11T12:34:56.001Z"),
        (1_778_502_896, 123_000_000, "2026-05-11T12:34:56.123Z"),
        (1_778_502_896, 123_400_000, "2026-05-11T12:34:56.123400Z"),
        (1_778_502_896, 123_456_000, "2026-05-11T12:34:56.123456Z"),
        (1_778_502_896, 123_456_700, "2026-05-11T12:34:56.123456700Z"),
        (1_778_502_896, 123_456_789, "2026-05-11T12:34:56.123456789Z"),
        (0, 0, "1970-01-01T00:00:00Z"),
    ];

    fn sample_receipt(checked_at: Timestamp) -> EvaluationReceipt {
        EvaluationReceipt {
            schema_version: SCHEMA_VERSION,
            tool: ToolInfo {
                name: "gha-expression-proof".to_owned(),
                version: env!("CARGO_PKG_VERSION").to_owned(),
            },
            checked_at,
            mode: "expression".to_owned(),
            expression: Some("true".to_owned()),
            template: None,
            rendered: None,
            result: Some(Value::Bool(true)),
            result_string: Some("true".to_owned()),
            result_type: Some("boolean".to_owned()),
            truthy: Some(true),
            contexts: Vec::new(),
            functions: Vec::new(),
            references: Vec::new(),
            summary: ReceiptSummary::default(),
            checks: Vec::new(),
        }
    }

    #[test]
    fn checked_at_json_matches_chrono_auto_si_rfc3339_vectors() {
        for &(secs, nanos, expected) in CHRONO_JSON_VECTORS {
            let ts = Timestamp::new(secs, nanos).expect("valid jiff timestamp");
            let receipt = sample_receipt(ts);
            let value = serde_json::to_value(&receipt).expect("serialize receipt");
            assert_eq!(
                value["checked_at"].as_str(),
                Some(expected),
                "secs={secs}, nanos={nanos}"
            );
        }
    }

    #[test]
    fn legacy_chrono_evaluation_receipt_deserializes_and_round_trips() {
        for &(secs, nanos, wire) in CHRONO_JSON_VECTORS {
            let legacy_json = serde_json::json!({
                "schema_version": 1,
                "tool": { "name": "gha-expression-proof", "version": "1.1.0" },
                "checked_at": wire,
                "mode": "expression",
                "expression": "true",
                "result": true,
                "result_string": "true",
                "result_type": "boolean",
                "truthy": true,
                "contexts": [],
                "functions": [],
                "references": [],
                "summary": { "passed": 1, "warnings": 0, "failed": 0, "skipped": 0 },
                "checks": []
            });
            let loaded: EvaluationReceipt =
                serde_json::from_value(legacy_json).expect("load legacy 1.1.0 receipt");
            assert_eq!(loaded.schema_version, 1);
            assert_eq!(loaded.tool.version, "1.1.0");
            assert_eq!(
                loaded.checked_at,
                Timestamp::new(secs, nanos).expect("expected timestamp"),
                "wire={wire}"
            );
            let reserialized = serde_json::to_value(&loaded).expect("reserialize receipt");
            assert_eq!(reserialized["checked_at"].as_str(), Some(wire));
        }

        // Also accept explicit +00:00 offset emitted by older RFC 3339 writers.
        let with_offset: EvaluationReceipt = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "tool": { "name": "gha-expression-proof", "version": "1.1.0" },
            "checked_at": "2026-05-11T12:34:56.123456+00:00",
            "mode": "expression",
            "contexts": [],
            "functions": [],
            "references": [],
            "summary": { "passed": 0, "warnings": 0, "failed": 0, "skipped": 0 },
            "checks": []
        }))
        .expect("load +00:00 offset receipt");
        assert_eq!(
            with_offset.checked_at,
            Timestamp::new(1_778_502_896, 123_456_000).unwrap()
        );

        // Pre-epoch timestamps also keep 0/3/6/9 AutoSi digits and trailing Z.
        let pre_epoch: Timestamp = "1969-12-31T23:59:59.123400Z".parse().unwrap();
        let serialized = serde_json::to_value(sample_receipt(pre_epoch)).unwrap();
        assert_eq!(
            serialized["checked_at"].as_str(),
            Some("1969-12-31T23:59:59.123400Z")
        );
    }
}
