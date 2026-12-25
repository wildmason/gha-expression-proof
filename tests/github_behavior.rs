//! Values that GitHub's runner gives to an expression.
//!
//! Each expected value comes from the source of `actions/runner`
//! (`src/Sdk/DTExpressions2` and `src/Sdk/DTPipelines`).

use gha_expression_proof::{
    CheckStatus, EvaluationOptions, EvaluationReceipt, JobStatus, evaluate_expression,
    evaluate_template,
};
use serde_json::{Value, json};

fn context() -> Value {
    json!({
        "github": {
            "ref": "refs/heads/main",
            "event": {
                "pull_request": {
                    "title": "Fix the build",
                    "body": null,
                    "labels": [
                        {"name": "bug", "color": "d73a4a"},
                        {"color": "ffffff"},
                        {"name": "help wanted", "color": "008672"}
                    ]
                },
                "commits": [
                    {"id": "a1", "author": {"email": "ann@example.com"}},
                    {"id": "b2", "author": {"name": "Bob"}},
                    {"id": "c3"}
                ]
            }
        },
        "needs": {
            "build": {"result": "success", "outputs": {"Version": "1.10.0"}},
            "lint": {"result": "failure"}
        },
        "matrix": {"ruby": 3.0, "ports": {"5432": "49153"}, "os": ["linux", "windows"]},
        "env": {"TOKEN": "abc", "LIST": "not json"},
        "runner": {"os": "Linux"}
    })
}

fn options(context: Value) -> EvaluationOptions {
    EvaluationOptions {
        context,
        ..EvaluationOptions::default()
    }
}

fn evaluate(expression: &str) -> EvaluationReceipt {
    evaluate_expression(expression, &options(context()))
}

fn problem(receipt: &EvaluationReceipt) -> Option<&str> {
    receipt
        .checks
        .iter()
        .find(|check| check.status == CheckStatus::Fail)
        .map(|check| check.message.as_str())
}

fn value(expression: &str) -> Value {
    let receipt = evaluate(expression);
    assert_eq!(problem(&receipt), None, "{expression}");
    receipt.result.expect(expression)
}

fn fails(expression: &str) -> String {
    let receipt = evaluate(expression);
    assert_eq!(receipt.result, None, "{expression}");
    problem(&receipt).expect(expression).to_owned()
}

fn render(template: &str) -> String {
    let receipt = evaluate_template(template, &options(context()));
    assert_eq!(problem(&receipt), None, "{template}");
    receipt.rendered.expect(template)
}

fn assert_values(cases: &[(&str, Value)]) {
    let wrong = cases
        .iter()
        .map(|(expression, expected)| (expression, expected, value(expression)))
        .filter(|(_, expected, actual)| *expected != actual)
        .map(|(expression, expected, actual)| format!("{expression}: {actual}, not {expected}"))
        .collect::<Vec<_>>();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `EvaluationResult.AbstractLessThan` and `AbstractGreaterThan` call
/// `String.Compare` with `OrdinalIgnoreCase`, which compares capital letters.
#[test]
fn two_texts_compare_in_order_without_case() {
    assert_values(&[
        ("needs.build.outputs.Version < '1.9.0'", json!(true)),
        ("'v1' < 'v1.1'", json!(true)),
        ("'v2' <= 'v1.1'", json!(false)),
        ("'Beta' > 'alpha'", json!(true)),
        ("'release' >= 'RELEASE'", json!(true)),
        ("'release' <= 'RELEASE'", json!(true)),
        ("'release' < 'RELEASE'", json!(false)),
        // `_` comes after the capital letters and before the small letters.
        ("'a_b' > 'ab'", json!(true)),
        ("'' < 'a'", json!(true)),
        // A number on one side makes a number of the other side.
        ("'10' < '9'", json!(true)),
        ("'10' < 9", json!(false)),
        // A missing value is null, and null compares as the number 0.
        ("github.nothing < 'a'", json!(false)),
        ("github.nothing <= 0", json!(true)),
    ]);
}

/// The runner ignores the case of all letters, not only of A to Z.
#[test]
fn text_functions_ignore_the_case_of_letters_with_accents() {
    assert_values(&[
        ("'CAFÉ' == 'café'", json!(true)),
        ("contains('Un CAFÉ', 'café')", json!(true)),
        ("startsWith('Été 2026', 'éTÉ')", json!(true)),
        ("endsWith('un été', 'ÉTÉ')", json!(true)),
    ]);
}

/// `Contains.cs` reads the items of a list and never the keys of an object.
#[test]
fn contains_reads_the_items_of_a_list_and_not_the_keys_of_an_object() {
    assert_values(&[
        ("contains(needs, 'build')", json!(false)),
        ("contains(github.event.pull_request, 'title')", json!(false)),
        ("contains(needs.*.result, 'FAILURE')", json!(true)),
        ("contains(matrix.os, 'win')", json!(false)),
        ("contains('refs/heads/main', 'HEADS')", json!(true)),
        // The items follow the rules of `==`.
        ("contains(fromJSON('[1, 2]'), '2.0')", json!(true)),
        ("contains(fromJSON('[true]'), 'true')", json!(false)),
        ("contains(fromJSON('[null]'), '')", json!(true)),
        ("contains('Array', matrix.os)", json!(false)),
        (
            "contains(github.event.commits, github.event.commits[1])",
            json!(true),
        ),
        (
            "contains(github.event.commits.*.author, github.event.commits[0].author)",
            json!(true),
        ),
        (
            "contains(fromJSON('[{\"id\":\"a1\"}]'), fromJSON('{\"id\":\"a1\"}'))",
            json!(false),
        ),
    ]);
}

/// `Index.cs` puts only the values that exist in a `FilteredArray`.
#[test]
fn a_filter_leaves_out_an_item_without_the_key() {
    assert_values(&[
        (
            "github.event.pull_request.labels.*.name",
            json!(["bug", "help wanted"]),
        ),
        (
            "join(github.event.pull_request.labels.*.name, ', ')",
            json!("bug, help wanted"),
        ),
        (
            "github.event.commits.*.author.email",
            json!(["ann@example.com"]),
        ),
        ("needs.*.outputs.version", json!(["1.10.0"])),
        ("contains(needs.*.outputs.version, '')", json!(false)),
        // A key that is there with the value null stays.
        ("fromJSON('[{\"a\":null},{}]').*.a", json!([null])),
        ("github.nothing.*.name", json!([])),
    ]);
}

/// After `.*`, the next key or index applies to each item. Without `.*`, a
/// list has no properties.
#[test]
fn a_key_applies_to_the_items_only_after_a_filter() {
    assert_values(&[
        (
            "toJSON(github.event.pull_request.labels.name)",
            json!("null"),
        ),
        ("fromJSON('[[\"a\",\"b\"],[\"c\"]]').*[1]", json!(["b"])),
        (
            "fromJSON('[[\"a\",\"b\"],[\"c\"]]').*.*",
            json!(["a", "b", "c"]),
        ),
        ("needs.*['result']", json!(["success", "failure"])),
        ("needs.*.result[0]", json!([])),
    ]);
}

/// `ToJson.cs` writes null for a value that is not there.
#[test]
fn to_json_writes_null_for_a_missing_value() {
    assert_values(&[
        ("toJSON(github.nothing)", json!("null")),
        ("toJSON(github.event.release.tag_name)", json!("null")),
        ("toJSON(matrix.os[7])", json!("null")),
        ("toJSON(github.event.pull_request.body)", json!("null")),
        ("toJSON('')", json!("\"\"")),
        ("fromJSON(toJSON(github.nothing)) == null", json!(true)),
    ]);
    assert_eq!(
        render("{\"tag\": ${{ toJSON(github.event.release.tag_name) }}}"),
        "{\"tag\": null}"
    );
}

/// Programs that read a receipt see an empty text for a missing value, as in
/// version 1.0.
#[test]
fn a_receipt_shows_a_missing_value_as_an_empty_text() {
    let receipt = evaluate("github.nothing || github.event.release.tag_name");
    assert_eq!(receipt.result, Some(json!("")));
    assert_eq!(receipt.result_string.as_deref(), Some(""));
    assert_eq!(receipt.result_type.as_deref(), Some("string"));
    assert_eq!(receipt.truthy, Some(false));
    assert_eq!(render("[${{ github.nothing }}]"), "[]");
}

/// `DictionaryContextData` finds a key with `OrdinalIgnoreCase`.
#[test]
fn a_property_is_found_without_regard_to_case() {
    assert_values(&[
        (
            "fromJSON('{\"Image\":{\"Tag\":\"v2\"}}').image.TAG",
            json!("v2"),
        ),
        ("fromJSON('{\"Image\":\"app\"}')['IMAGE']", json!("app")),
        ("fromJSON('[{\"Name\":\"bug\"}]').*.name", json!(["bug"])),
        ("GitHub.REF", json!("refs/heads/main")),
        ("needs.Build.outputs.version", json!("1.10.0")),
        // The spelling that is there comes first.
        ("fromJSON('{\"A\":1,\"a\":2}').a", json!(2)),
    ]);
}

/// The runner keeps `env` in a `CaseSensitiveDictionaryContextData`, except on
/// Windows.
#[test]
fn the_names_of_env_ignore_case_only_on_windows() {
    let token = |os: Value| {
        let mut context = context();
        context["runner"] = os;
        let receipt = evaluate_expression("format('{0}{1}', env.token, Env['Token'])", &{
            options(context)
        });
        assert_eq!(problem(&receipt), None);
        receipt.result
    };
    assert_eq!(token(json!({"os": "Linux"})), Some(json!("")));
    assert_eq!(token(json!({"os": "macOS"})), Some(json!("")));
    assert_eq!(token(json!({})), Some(json!("")));
    assert_eq!(token(json!({"os": "Windows"})), Some(json!("abcabc")));
    assert_values(&[("env.TOKEN", json!("abc")), ("ENV.TOKEN", json!("abc"))]);
}

/// `IndexHelper` in `Index.cs`: an object takes the text of the index, and a
/// list takes its number without the fraction.
#[test]
fn an_index_becomes_a_text_for_an_object_and_a_number_for_a_list() {
    assert_values(&[
        ("matrix.ports[5432]", json!("49153")),
        ("matrix.ports[fromJSON('5432.0')]", json!("49153")),
        ("matrix.os['1']", json!("windows")),
        ("matrix.os[1.9]", json!("windows")),
        ("matrix.os[true]", json!("windows")),
        ("matrix.os[-1]", json!("")),
        ("matrix.os['x']", json!("")),
    ]);
}

/// `AbstractEqual` compares two objects or two lists by reference.
#[test]
fn two_objects_are_equal_only_when_they_are_the_same_value() {
    assert_values(&[
        ("github.event == GITHUB['EVENT']", json!(true)),
        (
            "github.event.commits[0] == github.event.commits[0]",
            json!(true),
        ),
        ("needs.build.outputs == needs.lint.outputs", json!(false)),
        (
            "fromJSON('{\"a\":[1]}').a == fromJSON('{\"a\":[2]}').a",
            json!(false),
        ),
        (
            "needs.build['result'] == needs.lint['result']",
            json!(false),
        ),
        ("fromJSON('[]') == ''", json!(false)),
    ]);
}

/// `ExpressionUtility.ParseNumber`.
#[test]
fn a_text_becomes_a_number_as_in_the_runner() {
    assert_values(&[
        ("'007' == 7", json!(true)),
        ("' 5 ' == 5", json!(true)),
        ("'  ' == 0", json!(true)),
        ("'+5' == 5", json!(true)),
        ("'.5' == 0.5", json!(true)),
        ("'5.' == 5", json!(true)),
        ("'0x1F' == 31", json!(true)),
        ("'0o17' == 15", json!(true)),
        ("'0xFFFFFFFF' == -1", json!(true)),
        ("'0x1FFFFFFFF' == 8589934591", json!(false)),
        ("'1_000' == 1000", json!(false)),
        ("'5 minutes' > 1", json!(false)),
        ("'nan' == 0", json!(false)),
        ("'Infinity' > 1", json!(true)),
        ("+5 == .5e1", json!(true)),
        ("0o17 == 15", json!(true)),
    ]);
}

/// `ConvertToString` uses the number format `G15`.
#[test]
fn a_number_has_the_text_that_github_writes() {
    assert_values(&[
        ("format('{0}', matrix.ruby)", json!("3")),
        ("format('{0}', fromJSON('3.10'))", json!("3.1")),
        ("format('{0}', 1e3)", json!("1000")),
        ("format('{0}', fromJSON('-0.5'))", json!("-0.5")),
        ("format('{0}', fromJSON('0.0001'))", json!("0.0001")),
        ("format('{0}', fromJSON('0.00001'))", json!("1E-05")),
        (
            "format('{0}', fromJSON('0.30000000000000004'))",
            json!("0.3"),
        ),
        (
            "format('{0}', fromJSON('123456789012345'))",
            json!("123456789012345"),
        ),
        (
            "format('{0}', fromJSON('1234567890123456'))",
            json!("1.23456789012346E+15"),
        ),
        ("format('{0}', fromJSON('1e21'))", json!("1E+21")),
        (
            "toJSON(fromJSON('{\"ruby\":3.0,\"id\":7}'))",
            json!("{\n  \"id\": 7,\n  \"ruby\": 3\n}"),
        ),
    ]);
    assert_eq!(render("ruby-${{ matrix.ruby }}"), "ruby-3");
    assert_eq!(evaluate("matrix.ruby").result_string.unwrap(), "3");
}

/// `ConvertToString` gives the kind of a list or an object.
#[test]
fn a_list_or_an_object_has_no_text_of_its_own() {
    assert_values(&[
        ("startsWith(needs, '{')", json!(false)),
        ("endsWith(matrix.os, ']')", json!(false)),
        ("startsWith('Array', matrix.os)", json!(false)),
        ("format('{0} {1}', matrix.os, needs)", json!("Array Object")),
        ("join(github.event.commits)", json!("Object,Object,Object")),
        ("join(needs)", json!("")),
        ("join(matrix.os, needs)", json!("linux,windows")),
    ]);
    assert!(fails("fromJSON(needs)").contains("not valid JSON"));
    assert_eq!(render("os: ${{ matrix.os }}"), "os: Array");
    assert_eq!(render("${{ needs }}${{ 1 }}"), "Object1");
}

/// GitHub gives the list itself to a key that is one whole expression. The
/// library has only text there, and callers read that text as JSON.
#[test]
fn a_template_of_one_expression_keeps_a_list_as_json() {
    assert_eq!(render("${{ matrix.os }}"), "[\"linux\",\"windows\"]");
    assert_eq!(
        evaluate("matrix.os").result_string.unwrap(),
        "[\"linux\",\"windows\"]"
    );
}

/// `Format.cs`.
#[test]
fn format_follows_the_braces_and_the_arguments_of_the_runner() {
    assert_values(&[
        ("format('no values {{0}}')", json!("no values {0}")),
        ("format('{0}{0} {1}', 'a', 'b')", json!("aa b")),
        ("format('{{{0}}}', 'a')", json!("{a}")),
        // An argument that the text does not use gets no value.
        ("format('{0}', 'a', fromJSON(env.LIST))", json!("a")),
    ]);
    for expression in [
        "format('a } b', 'x')",
        "format('a { b', 'x')",
        "format('{1}', 'x')",
        "format('{0:yyyy}', 'x')",
    ] {
        assert!(fails(expression).contains("format()"), "{expression}");
    }
}

/// `Case.cs` refuses a predicate that is not a boolean.
#[test]
fn case_needs_boolean_predicates() {
    assert_values(&[(
        "case(github.ref == 'x', 1, startsWith(github.ref, 'refs/heads'), 2, 3)",
        json!(2),
    )]);
    assert!(fails("case(github.ref, 'branch', 'none')").contains("boolean"));
}

/// The runner reads `if: x` as `success() && (x)`, so `x` gets no value after a
/// failure.
#[test]
fn a_condition_is_not_evaluated_after_a_failure() {
    let decide = |condition: &str, job_status| {
        let receipt = evaluate_expression(
            condition,
            &EvaluationOptions {
                if_condition: true,
                job_status,
                ..options(context())
            },
        );
        (receipt.result, receipt.summary.failed)
    };
    let condition = "contains(fromJSON(env.LIST), 'a')";
    assert_eq!(
        decide(condition, JobStatus::Failure),
        (Some(json!(false)), 0)
    );
    assert_eq!(
        decide(condition, JobStatus::Cancelled),
        (Some(json!(false)), 0)
    );
    assert_eq!(decide(condition, JobStatus::Success), (None, 1));
    let cleanup = format!("always() && {condition}");
    assert_eq!(decide(&cleanup, JobStatus::Failure), (None, 1));
}

/// The lexer of the runner reads each word after a `.` as a name.
#[test]
fn a_property_can_have_the_name_of_a_literal() {
    assert_values(&[
        ("fromJSON('{\"true\":\"yes\"}').true", json!("yes")),
        ("fromJSON('{\"Null\":\"none\"}').null", json!("none")),
        ("github.ref == 'x' || true", json!(true)),
    ]);
}

/// GitHub has these two numbers and JSON does not. An empty value in their
/// place would give a wrong answer.
#[test]
fn a_number_that_json_cannot_hold_is_a_failure() {
    assert!(fails("strategy.max-parallel < Infinity").contains("Infinity"));
    assert!(fails("NaN == NaN").contains("NaN"));
    assert!(fails("-Infinity").contains("-Infinity"));
}
