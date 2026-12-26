# Changelog

## 2.0.0 - 2026-12-25

- **Breaking:** Replaced the unmaintained `chrono` dependency (`RUSTSEC-2026-0543`) with `jiff`. `EvaluationReceipt::checked_at` now has type `jiff::Timestamp` instead of `chrono::DateTime<chrono::Utc>`.
- Preserved byte-compatible JSON serialization and deserialization for `EvaluationReceipt::checked_at` (RFC 3339 UTC with trailing `Z` and `0`/`3`/`6`/`9` fractional digits, matching `chrono`'s `SecondsFormat::AutoSi`), keeping `schema_version` at `1`. Text, Markdown, `hashFiles()`, and expression evaluation outputs are unchanged.

## 1.1.0 - 2026-12-25

This version gives the same values as GitHub's runner in more cases. Some expressions have another result than in 1.0.0.

- Fixed `<`, `<=`, `>`, and `>=` between two strings, which were always false. The strings are compared in order, without regard to case.
- Fixed `contains()` for an object, which looked at its text. The result is now false. For a list, each item is compared with the rules of `==`.
- Fixed the patterns of `hashFiles()`. They now follow `@actions/glob`: a name without a folder finds only the file in the workspace itself, `*` does not match `/`, a folder includes the files below it, and the order of `!pattern` counts. The files have the order of the runner's search, so a hash of several files can change one time.
- Fixed `hashFiles()` with an empty pattern or only `!pattern`. It gives an empty string and does not fail. A pattern with `..` now fails.
- Added the `--follow-symbolic-links` option of `hashFiles()`.
- Fixed object filters (`.*`), which kept an empty item for an object without the property. A property of a list without `.*` is now null.
- Fixed `toJSON()` for a missing value. It writes `null` and not `""`.
- Fixed the names of contexts and properties, which were case-sensitive. The names in `env` stay case-sensitive, except when `runner.os` is `Windows`.
- Fixed an index: a number finds a key of an object, and `'1.0'` finds an item of a list.
- Fixed how a string becomes a number (`'0xff'`, `'0o17'`, `' 5 '`) and how a number becomes a string (`3.0` becomes `3`).
- Fixed a list or an object inside a longer string. It becomes `Array` or `Object`, as in the runner. A template that is one expression still gives JSON.
- Fixed `format()`: one argument is enough, a single `}` is a failure, and an argument that the text does not use is not evaluated.
- Fixed `case()`, which accepted a predicate that is not a boolean.
- Fixed `if:` conditions after a failure. The expression is not evaluated, so an error in it does not show.
- Fixed literals such as `.5`, `+5`, and `0o17`, and properties with the name of a literal, such as `steps.true`.
- `NaN` and `Infinity` are now a failure. They were read as empty values.
- Documented the remaining differences from GitHub, such as the sorted keys of `toJSON()`.

## 1.0.0 - 2026-05-11

- Initial release.
- Added GitHub Actions expression parsing and evaluation.
- Added context loading for root JSON, Eventsmith `github-context.json`, event payloads, named context files, and inline JSON contexts.
- Added template interpolation for `${{ ... }}` strings.
- Added `hashFiles()` workspace hashing and status functions.
- Added text, JSON, and Markdown receipts.
- Added composite GitHub Action wrapper.
