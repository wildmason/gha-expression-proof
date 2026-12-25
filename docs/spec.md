# gha-expression-proof Specification

## Goal

`gha-expression-proof` evaluates GitHub Actions expressions in offline tools. It is designed to sit between event fixture generation (`gha-eventsmith`) and workflow execution (`ci-forge`) so expression behavior can be tested and explained independently.

The implementation follows GitHub's Actions expression documentation:

- <https://docs.github.com/en/actions/reference/workflows-and-actions/expressions>
- <https://docs.github.com/en/actions/reference/workflows-and-actions/contexts>

## Commands

### `eval`

Evaluates one expression and emits a receipt.

```powershell
gha-expression-proof eval --expr "github.ref == 'refs/heads/main'" --github-context github-context.json
```

`--if-condition` applies GitHub's default status behavior for workflow `if:` fields: if the expression does not contain `success()`, `failure()`, `cancelled()`, or `always()`, the result is treated as `success() && (<expr>)`. After a failure, `<expr>` is not evaluated.

### `template`

Interpolates every `${{ ... }}` expression in a template string or template file.

```powershell
gha-expression-proof template --template "build-${{ github.sha }}" --github-context github-context.json
```

## Context Loading

- `--context <PATH>` loads a root context object. Keys become top-level expression contexts.
- `--github-context <PATH>` loads an Eventsmith-style `github-context.json` as the `github` context.
- `--event <PATH>` injects a JSON event payload into `github.event`.
- `--context-file NAME=PATH` loads one named JSON context.
- `--context-json NAME=JSON` loads one named inline JSON context.
- `--workspace <DIR>` enables `hashFiles()`.

Two values of the context change the rules:

- `runner.os` (`Linux`, `macOS`, or `Windows`) selects the rules for names in `env` and for the patterns of `hashFiles()`.
- `github.workspace` is the path that a full path in a `hashFiles()` pattern has to start with. Without it, that is the full path of `--workspace`.

## Value Semantics

- Missing properties resolve to `null`. The receipt shows a missing value as an empty string.
- Names of contexts, properties, and functions are case-insensitive. The names in `env` are case-sensitive, except when `runner.os` is `Windows`.
- `==`, `!=`, `<`, `<=`, `>`, and `>=` between two strings ignore case. They compare the strings character by character, so `'v1.10' < 'v1.9'` is true.
- Values of different types are compared as numbers. `null` is 0, `true` is 1, `false` is 0, and an empty string is 0. A string that is not a number, a list, and an object have no number, and each comparison with them is false (`!=` is true).
- Two lists, or two objects, are equal only when they are the same value in the context.
- A number becomes a string with at most 15 digits, and without a fraction when it has none: `3.0` becomes `3`. A list or an object inside a longer string becomes the word `Array` or `Object`. Use `toJSON()` or `join()` for its content.
- `&&` and `||` short-circuit and return operand values, matching the common GitHub Actions ternary pattern.
- Truthiness follows the documented falsy set: `false`, `0`, `-0`, empty string, and `null` are falsy; arrays and objects are truthy.
- Object filters map over arrays and object values, enabling expressions like `github.event.issue.labels.*.name`. An item without the property is left out. Without `.*`, a property of a list is `null`.
- An index is a string for an object and a number for a list: `matrix.ports['0']` and `matrix.ports[0]` read the same item.

## Supported Functions

| Function | Notes |
| --- | --- |
| `contains(search, item)` | Case-insensitive string containment. For an array, compares each item with the rules of `==`. False for an object. |
| `startsWith(search, item)` | Case-insensitive string prefix check. |
| `endsWith(search, item)` | Case-insensitive string suffix check. |
| `format(template, ...)` | Supports `{0}` placeholders and escaped `{{` / `}}`. A single `{` or `}` is a failure. An argument is evaluated only when the template uses it. |
| `join(array, separator)` | Joins arrays after string coercion. The default separator is `,`. An object gives an empty string. |
| `toJSON(value)` | Pretty-prints JSON with sorted keys. A missing value is `null`. |
| `fromJSON(value)` | Parses a JSON string into a typed value. |
| `hashFiles(patterns...)` | Offline workspace hashing. See below. |
| `success()` | True when `--job-status success`. |
| `failure()` | True when `--job-status failure`. |
| `cancelled()` | True when `--job-status cancelled`. |
| `always()` | Always true. |
| `case(predicate, value, ..., default)` | Lazy conditional helper documented by GitHub. Each predicate has to be a boolean. |

## File Patterns

`hashFiles()` finds files with the rules of `@actions/glob`:

- A pattern is relative to the workspace. `Cargo.lock` is the file in the workspace itself. `**/Cargo.lock` also finds the files in subfolders.
- `*` and `?` do not match `/`. `**` matches any number of folders. `[ab]`, `[a-z]`, and `[!a]` match one character. Braces are ordinary characters.
- A pattern that names a folder includes all files below it. A pattern with `/` at the end names folders only.
- `!pattern` excludes files. The patterns apply in their order, and the last pattern that matches a file decides.
- Hidden files are found.
- One argument can hold several patterns, one on each line. Empty lines and lines that start with `#` are ignored.
- A pattern with a `..` folder is a failure. A `.` is allowed only at the start.
- A full path finds files only inside the workspace. A `/` at the start is the root of the disk and not the workspace.
- `--follow-symbolic-links` as the first argument also searches in linked folders.
- For Windows, `\` separates folders and case is ignored. For Linux and macOS, `\` makes the next character ordinary and case counts.

The result is the SHA-256 hash of the SHA-256 hashes of all files, in the order of the search. The search starts at the part of each pattern before the first wildcard, in the order of the patterns. In a folder, it goes through the names in sorted order. No file gives an empty string.

## Compatibility Promise

For the 1.x series:

- Receipt `schema_version = 1` remains backward compatible.
- Existing command-line flags keep their meaning.
- New functions or receipt fields may be added when they do not break existing consumers.
- Evaluation failures remain receipt-backed and exit nonzero.
