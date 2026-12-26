use crate::ast::{AccessSegment, BinaryOp, Expr, UnaryOp};
use crate::hash_files::hash_files;
use crate::model::{
    Check, EvaluationReceipt, ReceiptSummary, SCHEMA_VERSION, ToolInfo, value_type,
};
use crate::parser::{parse_expression, unwrap_expression};
use crate::template::render_template;
use crate::text::{folded, pretty_json, result_text};
use crate::value::{GhaValue, lookup, loose_compare, loose_equal};
use crate::{TOOL_NAME, TOOL_VERSION};
use anyhow::{Context, Result, bail, ensure};
use camino::Utf8PathBuf;
use jiff::Timestamp;
use serde_json::{Map, Value};
use std::cmp::Ordering;

#[derive(Debug, Clone)]
pub struct EvaluationOptions {
    pub context: Value,
    pub workspace: Option<Utf8PathBuf>,
    pub if_condition: bool,
    pub job_status: JobStatus,
}

impl Default for EvaluationOptions {
    fn default() -> Self {
        Self {
            context: Value::Object(Map::new()),
            workspace: None,
            if_condition: false,
            job_status: JobStatus::Success,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Success,
    Failure,
    Cancelled,
}

#[derive(Debug, Default)]
pub struct ContextBuilder {
    root: Map<String, Value>,
}

impl ContextBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_context(&mut self, name: impl Into<String>, value: Value) {
        self.root.insert(name.into(), value);
    }

    pub fn insert_root_object(&mut self, value: Value) -> Result<()> {
        let Value::Object(object) = value else {
            bail!("root context file must contain a JSON object");
        };
        for (key, value) in object {
            self.root.insert(key, value);
        }
        Ok(())
    }

    pub fn insert_eventsmith_github_context(&mut self, value: Value) -> Result<()> {
        let Value::Object(_) = value else {
            bail!("github context file must contain a JSON object");
        };
        self.root.insert("github".to_owned(), value);
        Ok(())
    }

    pub fn insert_github_event(&mut self, event: Value) {
        let github = self
            .root
            .entry("github".to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(github) = github {
            github.insert("event".to_owned(), event);
        }
    }

    pub fn insert_context_value(&mut self, name: &str, value: Value) -> Result<()> {
        ensure!(
            is_context_name(name),
            "context name must start with a letter or '_' and contain only alphanumeric, '_' or '-' characters"
        );
        self.root.insert(name.to_owned(), value);
        Ok(())
    }

    pub fn build(self) -> Value {
        Value::Object(self.root)
    }
}

pub fn evaluate_expression(expression: &str, options: &EvaluationOptions) -> EvaluationReceipt {
    let normalized = unwrap_expression(expression);
    let mut checks = Vec::new();
    let mut functions = Vec::new();
    let mut references = Vec::new();
    let mut result = None;
    let mut result_string = None;
    let mut result_type = None;
    let mut truthy = None;

    match parse_expression(&normalized) {
        Ok(expr) => {
            checks.push(Check::pass(
                "expression.syntax",
                "expression parsed successfully",
            ));
            expr.collect_functions(&mut functions);
            expr.collect_roots(&mut references);
            sort_dedupe(&mut functions);
            sort_dedupe(&mut references);

            if options.if_condition && !expr.contains_status_function() {
                checks.push(Check::pass(
                    "expression.if.default_status",
                    "applied implicit success() status check for if-condition mode",
                ));
            } else {
                checks.push(Check::skip(
                    "expression.if.default_status",
                    "implicit success() status check not applied",
                ));
            }

            let mut evaluator = Evaluator::new(options);
            let evaluation = evaluator.eval_with_if_default(&expr);
            checks.extend(evaluator.into_checks());

            match evaluation {
                Ok(value) => {
                    checks.push(Check::pass(
                        "expression.evaluate",
                        "expression evaluated successfully",
                    ));
                    truthy = Some(value.truthy());
                    let value = value.into_receipt_json();
                    result_type = Some(value_type(&value).to_owned());
                    result_string = Some(result_text(&value));
                    result = Some(value);
                }
                Err(error) => {
                    checks.push(Check::fail("expression.evaluate", error.to_string()));
                }
            }
        }
        Err(error) => {
            checks.push(Check::fail("expression.syntax", error.to_string()));
            checks.push(Check::skip(
                "expression.if.default_status",
                "expression did not parse",
            ));
            checks.push(Check::skip(
                "expression.evaluate",
                "expression did not parse",
            ));
        }
    }

    let contexts = context_names(&options.context);
    receipt(ReceiptParts {
        mode: "expression",
        expression: Some(normalized),
        template: None,
        rendered: None,
        result,
        result_string,
        result_type,
        truthy,
        contexts,
        functions,
        references,
        checks,
    })
}

pub fn evaluate_template(template: &str, options: &EvaluationOptions) -> EvaluationReceipt {
    let mut checks = Vec::new();
    let mut functions = Vec::new();
    let mut references = Vec::new();

    match render_template(template, options, &mut functions, &mut references) {
        Ok(rendered) => {
            sort_dedupe(&mut functions);
            sort_dedupe(&mut references);
            checks.push(Check::pass(
                "template.syntax",
                "template parsed successfully",
            ));
            checks.push(Check::pass(
                "template.evaluate",
                "template expressions evaluated successfully",
            ));
            receipt(ReceiptParts {
                mode: "template",
                expression: None,
                template: Some(template.to_owned()),
                rendered: Some(rendered),
                result: None,
                result_string: None,
                result_type: None,
                truthy: None,
                contexts: context_names(&options.context),
                functions,
                references,
                checks,
            })
        }
        Err(error) => {
            checks.push(Check::fail("template.evaluate", error.to_string()));
            receipt(ReceiptParts {
                mode: "template",
                expression: None,
                template: Some(template.to_owned()),
                rendered: None,
                result: None,
                result_string: None,
                result_type: None,
                truthy: None,
                contexts: context_names(&options.context),
                functions,
                references,
                checks,
            })
        }
    }
}

pub(crate) struct Evaluator<'a> {
    options: &'a EvaluationOptions,
    checks: Vec<Check>,
    hash_files_used: bool,
}

impl<'a> Evaluator<'a> {
    pub(crate) fn new(options: &'a EvaluationOptions) -> Self {
        Self {
            options,
            checks: Vec::new(),
            hash_files_used: false,
        }
    }

    pub(crate) fn eval_for_template(&mut self, expr: &Expr) -> Result<GhaValue> {
        self.eval(expr)
    }

    fn eval_with_if_default(&mut self, expr: &Expr) -> Result<GhaValue> {
        if !self.options.if_condition || expr.contains_status_function() {
            return self.eval(expr);
        }
        // GitHub reads `if: x` as `success() && (x)`, so `x` gets no value after
        // a failure.
        Ok(boolean(self.status_success() && self.eval(expr)?.truthy()))
    }

    fn into_checks(mut self) -> Vec<Check> {
        if self.hash_files_used {
            self.checks.push(Check::pass(
                "expression.hash_files",
                "hashFiles() evaluated in offline workspace mode",
            ));
        } else {
            self.checks.push(Check::skip(
                "expression.hash_files",
                "hashFiles() was not used",
            ));
        }
        self.checks
    }

    fn eval(&mut self, expr: &Expr) -> Result<GhaValue> {
        match expr {
            Expr::Literal(value) => Ok(GhaValue::new(value.clone())),
            Expr::Variable(name) => Ok(self.variable(name)),
            Expr::Unary {
                op: UnaryOp::Not,
                expr,
            } => Ok(boolean(!self.eval(expr)?.truthy())),
            Expr::Binary { op, left, right } => self.binary(*op, left, right),
            Expr::Call { name, args } => self.call(name, args),
            Expr::Access { base, segment } => {
                let base = self.eval(base)?;
                self.access(base, segment)
            }
        }
    }

    fn variable(&self, name: &str) -> GhaValue {
        match lookup(&self.options.context, name) {
            Some(value) => GhaValue::context(name, value.clone()),
            None => GhaValue::missing(),
        }
    }

    fn binary(&mut self, op: BinaryOp, left: &Expr, right: &Expr) -> Result<GhaValue> {
        match op {
            BinaryOp::And => {
                let left = self.eval(left)?;
                if left.truthy() {
                    self.eval(right)
                } else {
                    Ok(left)
                }
            }
            BinaryOp::Or => {
                let left = self.eval(left)?;
                if left.truthy() {
                    Ok(left)
                } else {
                    self.eval(right)
                }
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let left = self.eval(left)?;
                let right = self.eval(right)?;
                let equal = loose_equal(&left, &right);
                Ok(boolean(equal == matches!(op, BinaryOp::Eq)))
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let left = self.eval(left)?;
                let right = self.eval(right)?;
                let ordering = loose_compare(&left, &right);
                let value = matches!(
                    (op, ordering),
                    (BinaryOp::Lt, Some(Ordering::Less))
                        | (BinaryOp::Le, Some(Ordering::Less | Ordering::Equal))
                        | (BinaryOp::Gt, Some(Ordering::Greater))
                        | (BinaryOp::Ge, Some(Ordering::Greater | Ordering::Equal))
                );
                Ok(GhaValue::new(Value::Bool(value)))
            }
        }
    }

    /// `Index.cs` in the runner. After an object filter (`.*`), the next key
    /// applies to each item, and an item without the key is left out.
    fn access(&mut self, base: GhaValue, segment: &AccessSegment) -> Result<GhaValue> {
        let key = match segment {
            AccessSegment::Wildcard => Key::Every,
            AccessSegment::Property(name) => Key::One(text_value(name.clone())),
            AccessSegment::Index(_) if !base.is_collection() => return Ok(GhaValue::missing()),
            AccessSegment::Index(index) => Key::One(self.eval(index)?),
        };
        if base.is_filtered() {
            let items = base.into_items().into_iter();
            return Ok(GhaValue::filtered(
                items.flat_map(|item| self.children(item, &key)).collect(),
            ));
        }
        let mut children = self.children(base, &key);
        Ok(match key {
            Key::Every => GhaValue::filtered(children),
            Key::One(_) => children.pop().unwrap_or_else(GhaValue::missing),
        })
    }

    /// An object takes the text of a key. A list takes its number.
    fn children(&self, value: GhaValue, key: &Key) -> Vec<GhaValue> {
        let child = match (key, &value.json) {
            (Key::Every, _) => return value.into_items(),
            (Key::One(key), Value::Object(_)) if !key.is_collection() => {
                // The runner keeps the case of the names in `env`, except on
                // Windows.
                let is_windows = self
                    .runner_os()
                    .is_some_and(|os| os.eq_ignore_ascii_case("windows"));
                let exact_case = value.is_context("env") && !is_windows;
                value.into_property(&key.text(), exact_case)
            }
            (Key::One(key), Value::Array(_)) => {
                let position = key.number().map(f64::floor);
                position
                    .filter(|position| (0.0..=f64::from(i32::MAX)).contains(position))
                    .and_then(|position| value.into_items().into_iter().nth(position as usize))
            }
            _ => None,
        };
        child.into_iter().collect()
    }

    fn runner_os(&self) -> Option<&str> {
        self.context_text("runner", "os")
    }

    fn context_text(&self, context: &str, name: &str) -> Option<&str> {
        lookup(lookup(&self.options.context, context)?, name)?.as_str()
    }

    fn call(&mut self, name: &str, args: &[Expr]) -> Result<GhaValue> {
        match name.to_ascii_lowercase().as_str() {
            "contains" => {
                ensure!(args.len() == 2, "contains() expects 2 arguments");
                let search = self.eval(&args[0])?;
                if !search.is_collection() {
                    return self.compare_texts(&search, &args[1], |text, item| text.contains(item));
                }
                // An object holds nothing. The items of a list follow `==`.
                if !matches!(&search.json, Value::Array(items) if !items.is_empty()) {
                    return Ok(boolean(false));
                }
                let item = self.eval(&args[1])?;
                let items = search.into_items();
                Ok(boolean(items.iter().any(|value| loose_equal(&item, value))))
            }
            "startswith" => {
                ensure!(args.len() == 2, "startsWith() expects 2 arguments");
                let search = self.eval(&args[0])?;
                self.compare_texts(&search, &args[1], |text, start| text.starts_with(start))
            }
            "endswith" => {
                ensure!(args.len() == 2, "endsWith() expects 2 arguments");
                let search = self.eval(&args[0])?;
                self.compare_texts(&search, &args[1], |text, end| text.ends_with(end))
            }
            "format" => {
                ensure!(!args.is_empty(), "format() expects at least 1 argument");
                let template = self.eval(&args[0])?.text();
                Ok(text_value(self.format(&template, &args[1..])?))
            }
            "join" => {
                ensure!(
                    args.len() == 1 || args.len() == 2,
                    "join() expects 1 or 2 arguments"
                );
                let value = self.eval(&args[0])?;
                Ok(text_value(match &value.json {
                    Value::Object(_) => String::new(),
                    Value::Array(_) => {
                        let items = value.into_items();
                        let separator = match args.get(1) {
                            Some(separator) if items.len() > 1 => Some(self.eval(separator)?),
                            _ => None,
                        };
                        let separator = separator
                            .filter(|separator| !separator.is_collection())
                            .map_or_else(|| ",".to_owned(), |separator| separator.text());
                        let texts = items.iter().map(GhaValue::text).collect::<Vec<_>>();
                        texts.join(&separator)
                    }
                    _ => value.text(),
                }))
            }
            "tojson" => {
                ensure!(args.len() == 1, "toJSON() expects 1 argument");
                Ok(text_value(pretty_json(&self.eval(&args[0])?.json)))
            }
            "fromjson" => {
                ensure!(args.len() == 1, "fromJSON() expects 1 argument");
                let raw = self.eval(&args[0])?.text();
                Ok(GhaValue::new(
                    serde_json::from_str(&raw)
                        .with_context(|| "fromJSON() input is not valid JSON")?,
                ))
            }
            "hashfiles" => {
                ensure!(!args.is_empty(), "hashFiles() expects at least 1 argument");
                let patterns = args
                    .iter()
                    .map(|arg| self.eval(arg).map(|value| value.text()))
                    .collect::<Result<Vec<_>>>()?;
                self.hash_files_used = true;
                let workspace = self.options.workspace.as_deref();
                Ok(text_value(hash_files(
                    workspace.context("hashFiles() requires --workspace")?,
                    self.context_text("github", "workspace"),
                    self.runner_os(),
                    &patterns,
                )?))
            }
            "case" => self.case_function(args),
            "success" => {
                ensure!(args.is_empty(), "success() expects no arguments");
                Ok(boolean(self.status_success()))
            }
            "failure" => {
                ensure!(args.is_empty(), "failure() expects no arguments");
                Ok(boolean(matches!(
                    self.options.job_status,
                    JobStatus::Failure
                )))
            }
            "cancelled" => {
                ensure!(args.is_empty(), "cancelled() expects no arguments");
                Ok(boolean(matches!(
                    self.options.job_status,
                    JobStatus::Cancelled
                )))
            }
            "always" => {
                ensure!(args.is_empty(), "always() expects no arguments");
                Ok(boolean(true))
            }
            other => bail!("unsupported function `{other}`"),
        }
    }

    /// Compares two texts without regard to case. A list or an object is not a
    /// text and gives false.
    fn compare_texts(
        &mut self,
        search: &GhaValue,
        item: &Expr,
        compare: impl Fn(&str, &str) -> bool,
    ) -> Result<GhaValue> {
        if search.is_collection() {
            return Ok(boolean(false));
        }
        let item = self.eval(item)?;
        Ok(boolean(
            !item.is_collection() && compare(&folded(&search.text()), &folded(&item.text())),
        ))
    }

    /// `Format.cs` in the runner. An argument gets a value only when the text
    /// uses it.
    fn format(&mut self, template: &str, args: &[Expr]) -> Result<String> {
        let mut texts = vec![None; args.len()];
        let mut out = String::new();
        let mut rest = template;
        while let Some(at) = rest.find(['{', '}']) {
            out.push_str(&rest[..at]);
            let (brace, after) = rest[at..].split_at(1);
            if let Some(after) = after.strip_prefix(brace) {
                out.push_str(brace);
                rest = after;
                continue;
            }
            let Some((digits, after)) = after.split_once('}').filter(|_| brace == "{") else {
                bail!("format() text `{template}` has a `{brace}` without its pair");
            };
            let is_number = digits.bytes().all(|byte| byte.is_ascii_digit());
            let Some(index) = digits.parse::<usize>().ok().filter(|_| is_number) else {
                bail!("format() placeholder `{{{digits}}}` is not a number");
            };
            let Some(arg) = args.get(index) else {
                bail!("format() placeholder {{{index}}} has no value");
            };
            let text = match texts[index].take() {
                Some(text) => text,
                None => self.eval(arg)?.text(),
            };
            out.push_str(&text);
            texts[index] = Some(text);
            rest = after;
        }
        out.push_str(rest);
        Ok(out)
    }

    fn case_function(&mut self, args: &[Expr]) -> Result<GhaValue> {
        ensure!(
            args.len() >= 3 && args.len() % 2 == 1,
            "case() expects predicate/value pairs followed by a default"
        );

        for pair in args[..args.len() - 1].chunks(2) {
            let Value::Bool(predicate) = self.eval(&pair[0])?.json else {
                bail!("case() expects a boolean value for each predicate");
            };
            if predicate {
                return self.eval(&pair[1]);
            }
        }

        self.eval(args.last().expect("validated non-empty args"))
    }

    fn status_success(&self) -> bool {
        matches!(self.options.job_status, JobStatus::Success)
    }
}

/// What follows a value in `value.name`, `value[index]` or `value.*`.
enum Key {
    One(GhaValue),
    Every,
}

fn boolean(value: bool) -> GhaValue {
    GhaValue::new(Value::Bool(value))
}

fn text_value(value: String) -> GhaValue {
    GhaValue::new(Value::String(value))
}

fn context_names(context: &Value) -> Vec<String> {
    match context {
        Value::Object(object) => object.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

struct ReceiptParts {
    mode: &'static str,
    expression: Option<String>,
    template: Option<String>,
    rendered: Option<String>,
    result: Option<Value>,
    result_string: Option<String>,
    result_type: Option<String>,
    truthy: Option<bool>,
    contexts: Vec<String>,
    functions: Vec<String>,
    references: Vec<String>,
    checks: Vec<Check>,
}

fn receipt(parts: ReceiptParts) -> EvaluationReceipt {
    let summary = ReceiptSummary::from_checks(&parts.checks);
    EvaluationReceipt {
        schema_version: SCHEMA_VERSION,
        tool: ToolInfo {
            name: TOOL_NAME.to_owned(),
            version: TOOL_VERSION.to_owned(),
        },
        checked_at: Timestamp::now(),
        mode: parts.mode.to_owned(),
        expression: parts.expression,
        template: parts.template,
        rendered: parts.rendered,
        result: parts.result,
        result_string: parts.result_string,
        result_type: parts.result_type,
        truthy: parts.truthy,
        contexts: parts.contexts,
        functions: parts.functions,
        references: parts.references,
        summary,
        checks: parts.checks,
    }
}

fn sort_dedupe(values: &mut Vec<String>) {
    values.sort();
    values.dedup();
}

fn is_context_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn options() -> EvaluationOptions {
        let context = json!({
            "github": {
                "ref": "refs/heads/main",
                "event_name": "push",
                "event": {
                    "issue": {
                        "labels": [
                            {"name": "bug"},
                            {"name": "help wanted"}
                        ]
                    }
                }
            },
            "env": {
                "continue": "true",
                "time": "3"
            }
        });
        EvaluationOptions {
            context,
            ..EvaluationOptions::default()
        }
    }

    #[test]
    fn evaluates_common_expression() {
        let receipt = evaluate_expression(
            "github.ref == 'refs/heads/main' && contains(github.event.issue.labels.*.name, 'BUG')",
            &options(),
        );
        assert_eq!(receipt.summary.failed, 0);
        assert_eq!(receipt.result, Some(Value::Bool(true)));
    }

    #[test]
    fn from_json_converts_strings() {
        let receipt = evaluate_expression("fromJSON(env.time) > 2", &options());
        assert_eq!(receipt.result, Some(Value::Bool(true)));
    }

    #[test]
    fn case_is_lazy() {
        let receipt = evaluate_expression(
            "case(github.ref == 'refs/heads/main', 'prod', fromJSON('bad'), 'bad', 'dev')",
            &options(),
        );
        assert_eq!(receipt.summary.failed, 0);
        assert_eq!(receipt.result, Some(Value::String("prod".to_owned())));
    }

    #[test]
    fn if_mode_applies_success_by_default() {
        let mut options = options();
        options.if_condition = true;
        options.job_status = JobStatus::Failure;
        let receipt = evaluate_expression("github.ref == 'refs/heads/main'", &options);
        assert_eq!(receipt.result, Some(Value::Bool(false)));
    }
}
