//! `hashFiles()` finds and orders files as the runner does.
//!
//! The rules come from `src/Runner.Worker/Expressions/HashFilesFunction.cs`
//! and `src/Misc/expressionFunc/hashFiles` in `actions/runner`, and from
//! `packages/glob` in `actions/toolkit`.

use camino::Utf8PathBuf;
use gha_expression_proof::{CheckStatus, EvaluationOptions, evaluate_expression};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use tempfile::{TempDir, tempdir};

struct Workspace {
    dir: TempDir,
    context: Value,
}

impl Workspace {
    /// The content of each file is its own path, so a hash names its files.
    fn new(files: &[&str]) -> Self {
        let dir = tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, file).unwrap();
        }
        Self {
            dir,
            context: json!({}),
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn evaluate(&self, expression: &str) -> Result<String, String> {
        let receipt = evaluate_expression(
            expression,
            &EvaluationOptions {
                context: self.context.clone(),
                workspace: Some(Utf8PathBuf::from_path_buf(self.path().into()).unwrap()),
                ..EvaluationOptions::default()
            },
        );
        match receipt.result_string {
            Some(hash) => Ok(hash),
            None => Err(receipt
                .checks
                .into_iter()
                .find(|check| check.status == CheckStatus::Fail)
                .unwrap()
                .message),
        }
    }

    /// Checks that `hashFiles(patterns)` reads `files`, in this order.
    #[track_caller]
    fn assert_files(&self, patterns: &[&str], files: &[&str]) {
        let arguments = patterns
            .iter()
            .map(|pattern| format!("'{pattern}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let hash = self.evaluate(&format!("hashFiles({arguments})")).unwrap();
        assert_eq!(hash, hash_of(files), "{arguments} does not give {files:?}");
    }

    fn problem(&self, expression: &str) -> String {
        self.evaluate(expression).unwrap_err()
    }
}

/// The hash of the hashes of the files. No file gives an empty text.
fn hash_of(files: &[&str]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let mut hash = Sha256::new();
    for file in files {
        hash.update(Sha256::digest(file.as_bytes()));
    }
    format!("{:x}", hash.finalize())
}

/// `sha256(sha256("Cargo.lock"))`, computed with another program.
#[test]
fn the_hash_is_the_hash_of_the_hashes() {
    let workspace = Workspace::new(&["Cargo.lock"]);
    assert_eq!(
        workspace.evaluate("hashFiles('Cargo.lock')").unwrap(),
        "206933c5b997ee64e5a979d2c6e62a102b1154f2d6242284bf6af19fbb9bc5b5"
    );
}

#[test]
fn a_name_without_a_folder_is_a_file_of_the_workspace_itself() {
    let workspace = Workspace::new(&["Cargo.lock", "crates/app/Cargo.lock"]);
    workspace.assert_files(&["Cargo.lock"], &["Cargo.lock"]);
    workspace.assert_files(&["./Cargo.lock"], &["Cargo.lock"]);
    workspace.assert_files(&["*.lock"], &["Cargo.lock"]);
    workspace.assert_files(&["app/Cargo.lock"], &[]);
    workspace.assert_files(&["**/Cargo.lock"], &["Cargo.lock", "crates/app/Cargo.lock"]);
}

#[test]
fn a_star_and_a_question_mark_do_not_match_a_separator() {
    let workspace = Workspace::new(&["src/bin/tool.rs", "src/main.rs"]);
    workspace.assert_files(&["src/*.rs"], &["src/main.rs"]);
    workspace.assert_files(&["src/*/*.rs"], &["src/bin/tool.rs"]);
    workspace.assert_files(&["src?main.rs"], &[]);
    workspace.assert_files(&["src/m??n.rs"], &["src/main.rs"]);
    workspace.assert_files(&["s*main.rs"], &[]);
}

#[test]
fn two_stars_match_any_number_of_folders() {
    let workspace = Workspace::new(&["a/b/c/x.txt", "a/x.txt", "x.txt"]);
    workspace.assert_files(&["**/x.txt"], &["a/b/c/x.txt", "a/x.txt", "x.txt"]);
    workspace.assert_files(&["a/**/x.txt"], &["a/b/c/x.txt", "a/x.txt"]);
    workspace.assert_files(&["a/**/c/*"], &["a/b/c/x.txt"]);
    // Two stars beside other characters are the same as one star.
    workspace.assert_files(&["**.txt"], &["x.txt"]);
}

#[test]
fn a_pattern_that_names_a_folder_includes_the_files_below_it() {
    let workspace = Workspace::new(&["docs/a.md", "docs/img/b.png", "docs2/c.md", "readme"]);
    for pattern in [
        "docs", "docs/", "docs/**", "docs/*", "d??s", "docs//", "**/docs",
    ] {
        workspace.assert_files(&[pattern], &["docs/a.md", "docs/img/b.png"]);
    }
    workspace.assert_files(&["**/img"], &["docs/img/b.png"]);
    // A separator at the end asks for a folder.
    workspace.assert_files(&["readme/"], &[]);
    workspace.assert_files(
        &["."],
        &["docs/a.md", "docs/img/b.png", "docs2/c.md", "readme"],
    );
}

#[test]
fn the_last_pattern_that_matches_a_file_decides() {
    let workspace = Workspace::new(&["package.json", "vendor/keep.json", "vendor/lib/x.json"]);
    workspace.assert_files(&["**/*.json", "!vendor"], &["package.json"]);
    workspace.assert_files(
        &["**/*.json", "!**/x.json"],
        &["package.json", "vendor/keep.json"],
    );
    workspace.assert_files(
        &["**/*.json", "!vendor", "vendor/keep.json"],
        &["package.json", "vendor/keep.json"],
    );
    workspace.assert_files(
        &["!vendor", "**/*.json"],
        &["package.json", "vendor/keep.json", "vendor/lib/x.json"],
    );
    workspace.assert_files(&["!!package.json"], &["package.json"]);
}

#[test]
fn a_pattern_finds_hidden_files() {
    let workspace = Workspace::new(&[".github/workflows/ci.yml", ".npmrc", "app.yml"]);
    workspace.assert_files(&["**/*.yml"], &[".github/workflows/ci.yml", "app.yml"]);
    workspace.assert_files(&["*rc"], &[".npmrc"]);
}

/// The runner searches the start of each pattern, one after the other. A start
/// inside another start is part of the other search.
#[test]
fn the_files_have_the_order_of_the_search() {
    let workspace = Workspace::new(&["a.txt", "b/2.txt", "b/1.txt", "c.txt"]);
    workspace.assert_files(&["c.txt", "a.txt"], &["c.txt", "a.txt"]);
    workspace.assert_files(&["c.txt", "b/*.txt"], &["c.txt", "b/1.txt", "b/2.txt"]);
    workspace.assert_files(&["c.txt", "*.txt"], &["a.txt", "c.txt"]);
    workspace.assert_files(&["b/2.txt", "b/2.txt"], &["b/2.txt"]);
}

/// The search goes into a folder before it goes to the next name.
#[test]
fn a_folder_comes_at_the_place_of_its_name() {
    let workspace = Workspace::new(&["lib/z.txt", "lib-a.txt", "lib.txt"]);
    workspace.assert_files(&["**/*.txt"], &["lib/z.txt", "lib-a.txt", "lib.txt"]);
}

/// The runner writes one pattern on each line and reads the lines again.
#[test]
fn one_argument_can_hold_several_patterns() {
    let workspace = Workspace::new(&["a.txt", "b.txt", "c.txt"]);
    workspace.assert_files(
        &["*.txt\n\n  # not this one\n  !b.txt  "],
        &["a.txt", "c.txt"],
    );
}

#[test]
fn no_pattern_and_no_file_give_an_empty_text() {
    let workspace = Workspace::new(&["a.txt"]);
    workspace.assert_files(&[""], &[]);
    workspace.assert_files(&["!a.txt"], &[]);
    workspace.assert_files(&["b.txt"], &[]);
    workspace.assert_files(&["b/c/*.txt"], &[]);
    assert_eq!(
        workspace.evaluate("hashFiles(matrix.lockfile)"),
        Ok(String::new())
    );
}

#[test]
fn a_set_matches_one_character_and_braces_are_ordinary() {
    let workspace = Workspace::new(&["a1.txt", "a2.txt", "a3.txt", "x[1].txt", "{a1,a2}.txt"]);
    workspace.assert_files(&["a[12].txt"], &["a1.txt", "a2.txt"]);
    workspace.assert_files(&["a[2-9].txt"], &["a2.txt", "a3.txt"]);
    workspace.assert_files(&["a[!12].txt"], &["a3.txt"]);
    workspace.assert_files(&["a[^12].txt"], &["a3.txt"]);
    workspace.assert_files(&["{a1,a2}.txt"], &["{a1,a2}.txt"]);
    workspace.assert_files(&["x[[]1].txt"], &["x[1].txt"]);
    workspace.assert_files(&["a[1.txt"], &[]);
}

/// `github.workspace` is the folder that the runner searches, whatever its path
/// is on this computer.
#[test]
fn a_full_path_works_below_the_workspace_only() {
    let files = ["Cargo.lock", "crates/app/Cargo.lock"];
    let mut workspace = Workspace::new(&files);
    let own_path = workspace.path().to_str().unwrap().to_owned();
    for path in [own_path.as_str(), "/home/runner/work/app/app"] {
        workspace.context = json!({"github": {"workspace": path}});
        for (expression, expected) in [
            (
                "hashFiles(format('{0}/Cargo.lock', github.workspace))",
                &files[..1],
            ),
            (
                "hashFiles(format('{0}/**/Cargo.lock', github.workspace))",
                &files[..],
            ),
            (
                "hashFiles(format('{0}/../Cargo.lock', github.workspace))",
                &[],
            ),
        ] {
            let hash = workspace.evaluate(expression);
            if expected.is_empty() {
                assert!(hash.unwrap_err().contains("`..`"), "{path}");
            } else {
                assert_eq!(hash.unwrap(), hash_of(expected), "{path}: {expression}");
            }
        }
        // A `/` at the start is the root of the disk and not the workspace.
        workspace.assert_files(&["/Cargo.lock"], &[]);
        workspace.assert_files(&["/**/Cargo.lock"], &files);
    }
}

#[test]
fn a_pattern_that_the_runner_refuses_is_a_failure() {
    let workspace = Workspace::new(&["a.txt", "b/c.txt"]);
    assert!(workspace.problem("hashFiles('../a.txt')").contains("`..`"));
    assert!(workspace.problem("hashFiles('b/./c.txt')").contains("`.`"));
    assert!(
        workspace
            .problem("hashFiles('a.txt', '!')")
            .contains("empty")
    );
    let option = workspace.problem("hashFiles('--follow-links', 'a.txt')");
    assert!(option.contains("--follow-symbolic-links"), "{option}");
}

/// A job for Linux can be evaluated on Windows, and the other way round.
#[test]
fn the_rules_are_those_of_the_system_of_the_job() {
    let mut workspace = Workspace::new(&["README.md", "app.md"]);
    for (os, order) in [
        ("Linux", ["README.md", "app.md"]),
        ("macOS", ["README.md", "app.md"]),
        ("Windows", ["app.md", "README.md"]),
    ] {
        workspace.context = json!({"runner": {"os": os}});
        workspace.assert_files(&["*.md"], &order);
        let other_case: &[&str] = if os == "Windows" { &["README.md"] } else { &[] };
        workspace.assert_files(&["readme.*"], other_case);
    }
    // Linux does not find a file in another case, also when this disk does.
    workspace.context = json!({"runner": {"os": "Linux"}});
    workspace.assert_files(&["readme.md"], &[]);
    workspace.assert_files(&["README.md"], &["README.md"]);
}

/// On Windows, `C:` and `..\x` are paths. A pattern can hold them as names.
#[test]
fn a_name_does_not_lead_out_of_the_workspace() {
    let outside = Workspace::new(&["secret.txt"]);
    let mut workspace = Workspace::new(&["x/a.txt"]);
    let secret = outside.path().join("secret.txt");
    let secret = secret.to_str().unwrap().replace('\\', "/");
    let neighbour = outside.path().file_name().unwrap().to_str().unwrap();
    for os in ["Linux", "macOS", "Windows"] {
        workspace.context = json!({"runner": {"os": os}});
        workspace.assert_files(&[&format!("x/{secret}")], &[]);
        workspace.assert_files(&[&format!("./{secret}")], &[]);
        if os != "Windows" {
            let up = format!("x/..\\\\..\\\\{neighbour}\\\\secret.txt");
            workspace.assert_files(&[&up], &[]);
        }
    }
}

#[cfg(windows)]
#[test]
fn windows_ignores_case_and_reads_a_backslash_as_a_separator() {
    let workspace = Workspace::new(&["Src/b.txt", "Src/C.txt", "src/a.txt"]);
    workspace.assert_files(&["src\\*.TXT"], &["src/a.txt", "Src/b.txt", "Src/C.txt"]);
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn unix_compares_case_and_reads_a_backslash_as_an_escape() {
        let workspace = Workspace::new(&["C.txt", "a*.txt", "a1.txt", "b.txt"]);
        workspace.assert_files(&["b.txt"], &["b.txt"]);
        workspace.assert_files(&["B.*"], &[]);
        workspace.assert_files(&["a\\*.txt"], &["a*.txt"]);
        workspace.assert_files(&["*.txt"], &["C.txt", "a*.txt", "a1.txt", "b.txt"]);
    }

    /// The runner asks the disk for a path without a wildcard, and it compares
    /// the pattern with that same text. So the disk decides about the case, and
    /// the usual disk of a Mac ignores it.
    #[test]
    fn the_disk_decides_about_the_case_of_a_path_without_a_wildcard() {
        let workspace = Workspace::new(&["b.txt"]);
        let disk_ignores_case = workspace.path().join("B.TXT").exists();
        let found: &[&str] = if disk_ignores_case { &["b.txt"] } else { &[] };
        workspace.assert_files(&["B.TXT"], found);
    }

    /// `hashFiles.ts` reads the file at the end of a link. The search does not
    /// go into a linked folder without `--follow-symbolic-links`.
    #[test]
    fn a_link_to_a_file_counts_and_a_link_to_a_folder_needs_the_option() {
        let workspace = Workspace::new(&["real/a.txt", "z.txt"]);
        symlink("z.txt", workspace.path().join("b.txt")).unwrap();
        symlink("real", workspace.path().join("linked")).unwrap();
        workspace.assert_files(&["**/*.txt"], &["z.txt", "real/a.txt", "z.txt"]);
        workspace.assert_files(&["linked"], &[]);
        // The runner opens the start of a pattern through a link.
        workspace.assert_files(&["linked/a.txt"], &["real/a.txt"]);
        workspace.assert_files(
            &["--follow-symbolic-links", "**/*.txt"],
            &["z.txt", "real/a.txt", "real/a.txt", "z.txt"],
        );
    }

    #[test]
    fn a_link_in_a_circle_or_without_a_target_does_not_stop_a_search_with_links() {
        let workspace = Workspace::new(&["real/a.txt"]);
        symlink("..", workspace.path().join("real/up")).unwrap();
        symlink("nothing", workspace.path().join("broken.txt")).unwrap();
        workspace.assert_files(&["--follow-symbolic-links", "**/*.txt"], &["real/a.txt"]);
        // Without the option the runner opens the broken link and fails.
        assert!(
            workspace
                .problem("hashFiles('**/*.txt')")
                .contains("broken.txt")
        );
    }
}
