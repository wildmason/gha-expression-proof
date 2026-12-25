//! `hashFiles()`: finds files in a workspace and hashes them.
//!
//! The rules are those of GitHub's runner. `HashFilesFunction.cs` and
//! `hashFiles.ts` in `actions/runner` read the arguments and hash the files.
//! `packages/glob` in `actions/toolkit` finds the files.

use crate::text::{compare_text, fold, same_text};
use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Component, Utf8Path, Utf8PathBuf};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use walkdir::WalkDir;

const FOLLOW_LINKS: &str = "--follow-symbolic-links";

/// Hashes the files that the patterns find. No file gives an empty text.
///
/// `github_workspace` is the path that the workflow knows for the workspace. A
/// pattern with a full path has to start with it.
pub fn hash_files(
    workspace: &Utf8Path,
    github_workspace: Option<&str>,
    runner_os: Option<&str>,
    arguments: &[String],
) -> Result<String> {
    let system = System::of_job(runner_os);
    let (follow_links, patterns) = match arguments.split_first() {
        Some((option, patterns)) if option.eq_ignore_ascii_case(FOLLOW_LINKS) => (true, patterns),
        Some((option, _)) if option.starts_with("--") => {
            bail!("hashFiles() has no option `{option}`. The only option is `{FOLLOW_LINKS}`")
        }
        _ => (false, arguments),
    };
    let root = match github_workspace.and_then(|path| system.full_path(path)) {
        Some(root) => root,
        None => {
            let path = std::path::absolute(workspace)
                .with_context(|| format!("finding the full path of {workspace}"))?;
            System::of_this_computer()
                .full_path(&path.to_string_lossy())
                .with_context(|| format!("{workspace} has no full path"))?
        }
    };
    let patterns = system.read_patterns(&patterns.join("\n"), &root)?;

    let mut hash = Sha256::new();
    let mut has_file = false;
    for start in system.search_starts(&patterns, &root) {
        let Some(folder) = system.start_path(workspace, &start) else {
            continue;
        };
        let mut names = root.clone();
        names.extend(start.iter().cloned());
        let top = names.len();
        let mut walk = WalkDir::new(&folder)
            .follow_links(follow_links)
            .follow_root_links(follow_links || start.is_empty())
            .sort_by(move |left, right| system.order(left.file_name(), right.file_name()))
            .into_iter();
        while let Some(entry) = walk.next() {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if is_no_file(&error) => continue,
                Err(error) => {
                    return Err(error).with_context(|| format!("searching {folder}"));
                }
            };
            if entry.depth() > 0 {
                names.truncate(top + entry.depth() - 1);
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
            if entry.file_type().is_dir() {
                if !patterns.iter().any(|pattern| pattern.can_match_in(&names)) {
                    walk.skip_current_dir();
                }
                continue;
            }
            if !is_included(&patterns, &names) {
                continue;
            }
            let path = entry.path();
            let reading = || format!("reading {}", path.display());
            // This can be a link to a folder.
            if fs::metadata(path).with_context(reading)?.is_dir() {
                continue;
            }
            let mut file_hash = Sha256::new();
            let mut file = File::open(path).with_context(reading)?;
            io::copy(&mut file, &mut file_hash).with_context(reading)?;
            hash.update(file_hash.finalize());
            has_file = true;
        }
    }
    Ok(if has_file {
        format!("{:x}", hash.finalize())
    } else {
        String::new()
    })
}

/// True for a search that starts at nothing, for a link without a target and
/// for a link to a folder around it. The runner goes on after each of these.
fn is_no_file(error: &walkdir::Error) -> bool {
    error.loop_ancestor().is_some()
        || error
            .io_error()
            .is_some_and(|error| error.kind() == io::ErrorKind::NotFound)
}

/// The last pattern that matches a file decides.
fn is_included(patterns: &[Pattern], names: &[String]) -> bool {
    patterns
        .iter()
        .rev()
        .find(|pattern| pattern.matches(names))
        .is_some_and(|pattern| !pattern.exclude)
}

/// The operating system of the job. The rules for paths depend on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum System {
    Linux,
    MacOs,
    Windows,
}

impl System {
    /// Reads `runner.os`. A job for Linux can be evaluated on Windows.
    fn of_job(runner_os: Option<&str>) -> Self {
        match runner_os.map(str::to_ascii_lowercase).as_deref() {
            Some("linux") => Self::Linux,
            Some("macos") => Self::MacOs,
            Some("windows") => Self::Windows,
            _ => Self::of_this_computer(),
        }
    }

    fn of_this_computer() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }

    fn is_windows(self) -> bool {
        self == Self::Windows
    }

    /// Writes each separator as `/`.
    fn with_slashes(self, path: &str) -> String {
        if self.is_windows() {
            path.replace('\\', "/")
        } else {
            path.to_owned()
        }
    }

    /// Reads a full path: the drive, then each name below it. The drive is empty
    /// for a path that starts with one separator. A relative path gives `None`.
    fn full_path(self, path: &str) -> Option<Vec<String>> {
        let path = self.with_slashes(path);
        let bytes = path.as_bytes();
        let (drive, below) =
            if let Some(share) = path.strip_prefix("//").filter(|_| self.is_windows()) {
                let mut ends = share.match_indices('/').map(|(end, _)| end + 2);
                path.split_at(ends.nth(1).unwrap_or(path.len()))
            } else if self.is_windows()
                && bytes.first().is_some_and(u8::is_ascii_alphabetic)
                && bytes.get(1..3) == Some(b":/")
            {
                path.split_at(2)
            } else {
                ("", path.strip_prefix('/')?)
            };
        Some(
            std::iter::once(drive.to_owned())
                .chain(names_of(below))
                .collect(),
        )
    }

    fn same_name(self, left: &str, right: &str) -> bool {
        left == right || (self.is_windows() && same_text(left, right))
    }

    fn same_start(self, left: &[String], right: &[String]) -> bool {
        left.iter()
            .zip(right)
            .all(|(left, right)| self.same_name(left, right))
    }

    /// The order in which Node.js lists a folder. On Unix it sorts the bytes of
    /// the names. On Windows it keeps the order of the disk, which is the order
    /// of the capital letters on NTFS.
    fn order(self, left: &OsStr, right: &OsStr) -> Ordering {
        if self.is_windows() {
            compare_text(&left.to_string_lossy(), &right.to_string_lossy())
                .then_with(|| left.cmp(right))
        } else {
            left.cmp(right)
        }
    }

    /// Reads one pattern from each line.
    fn read_patterns(self, lines: &str, root: &[String]) -> Result<Vec<Pattern>> {
        lines
            .split(|ch| ch == '\n' || (self.is_windows() && ch == '\r'))
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .filter_map(|line| self.read_pattern(line, root).transpose())
            .collect()
    }

    /// `None` is a pattern for the home folder. The home folder of the runner is
    /// not known here, and it is not a folder of the workspace.
    fn read_pattern(self, line: &str, root: &[String]) -> Result<Option<Pattern>> {
        let mut text = line;
        let mut exclude = false;
        while let Some(rest) = text.strip_prefix('!') {
            exclude = !exclude;
            text = rest.trim();
        }
        ensure!(!text.is_empty(), "hashFiles() pattern cannot be empty");

        let text = self.with_slashes(text);
        let literal = |name: &String| Segment::Name(name.chars().map(Token::Literal).collect());
        let mut names = Vec::new();
        let mut segments = Vec::new();
        if let Some(full) = self.full_path(&text) {
            // On Windows, `\app` is a path on the drive of the workspace.
            let drive = full.first().filter(|drive| !drive.is_empty());
            segments.extend(drive.or(root.first()).map(literal));
            names.extend(full.into_iter().skip(1));
        } else {
            segments.extend(root.iter().map(literal));
            names.extend(names_of(&text));
            match names.first().map(String::as_str) {
                Some("~") => return Ok(None),
                Some(".") => drop(names.remove(0)),
                _ => {}
            }
        }
        for name in &names {
            let segment = self.read_segment(name);
            if let Some(dots @ ("." | "..")) = segment.literal().as_deref() {
                bail!("hashFiles() pattern `{line}` has a `{dots}` folder, which GitHub refuses");
            }
            segments.push(segment);
        }
        Ok(Some(Pattern {
            system: self,
            exclude,
            only_folders: text.ends_with('/'),
            segments,
        }))
    }

    /// The runner turns braces and extended patterns such as `+(a|b)` off.
    fn read_segment(self, name: &str) -> Segment {
        if name == "**" {
            return Segment::AnyFolders;
        }
        let chars = name.chars().collect::<Vec<_>>();
        let mut tokens = Vec::new();
        let mut index = 0;
        while let Some(&ch) = chars.get(index) {
            index += 1;
            let token = match ch {
                '*' => Token::AnyText,
                '?' => Token::AnyCharacter,
                '[' => match self.read_set(&chars[index..]) {
                    Some((set, length)) => {
                        index += length;
                        set
                    }
                    None => Token::Literal(ch),
                },
                '\\' if !self.is_windows() && index < chars.len() => {
                    index += 1;
                    Token::Literal(chars[index - 1])
                }
                _ => Token::Literal(ch),
            };
            tokens.push(token);
        }
        Segment::Name(tokens)
    }

    /// Reads a set such as `[a-z]` after its `[`, and gives its length. Text
    /// that is not a correct set is ordinary text.
    fn read_set(self, chars: &[char]) -> Option<(Token, usize)> {
        let except = matches!(chars.first(), Some('!' | '^'));
        let mut index = usize::from(except);
        let mut ranges = Vec::new();
        let read = |index: &mut usize| {
            if !self.is_windows() && chars.get(*index) == Some(&'\\') {
                *index += 1;
            }
            *index += 1;
            chars.get(*index - 1).copied()
        };
        while ranges.is_empty() || chars.get(index) != Some(&']') {
            let first = read(&mut index)?;
            let is_range = chars.get(index) == Some(&'-')
                && chars.get(index + 1).is_some_and(|next| *next != ']');
            let last = if is_range {
                index += 1;
                read(&mut index)?
            } else {
                first
            };
            if first > last {
                return None;
            }
            ranges.push((first, last));
        }
        let token = match ranges.as_slice() {
            [(first, last)] if first == last && !except => Token::Literal(*first),
            _ => Token::Set { except, ranges },
        };
        Some((token, index + 1))
    }

    /// The folders and files where the runner starts to search, in its order.
    /// Each start is relative to the workspace. A start inside another start
    /// is part of that search.
    fn search_starts(self, patterns: &[Pattern], root: &[String]) -> Vec<Vec<String>> {
        let candidates = patterns
            .iter()
            .filter(|pattern| !pattern.exclude)
            .map(Pattern::literal_start)
            // The runner compares the path of the workspace with its case, also
            // on Windows.
            .filter(|start| start.iter().zip(root).all(|(name, other)| name == other))
            // A search above the workspace finds only the files in it.
            .map(|start| start.into_iter().skip(root.len()).collect())
            .collect::<Vec<Vec<String>>>();
        let mut starts = Vec::<Vec<String>>::new();
        for start in &candidates {
            let is_inside = candidates
                .iter()
                .any(|other| other.len() < start.len() && self.same_start(other, start));
            let is_known = starts
                .iter()
                .any(|other| other.len() == start.len() && self.same_start(other, start));
            if !is_inside && !is_known {
                starts.push(start.clone());
            }
        }
        starts
    }

    /// The path of a start on this computer. `None` is a start that cannot be
    /// there: a name such as `C:` is not a name for each computer.
    fn start_path(self, workspace: &Utf8Path, start: &[String]) -> Option<Utf8PathBuf> {
        let mut path = workspace.to_owned();
        for name in start {
            let mut parts = Utf8Path::new(name).components();
            let is_one_name = parts.next() == Some(Utf8Component::Normal(name));
            if !is_one_name || parts.next().is_some() {
                return None;
            }
            // Windows and macOS find `cargo.lock` for `Cargo.lock`. Linux does not.
            let is_other_system = self == Self::Linux && Self::of_this_computer() != self;
            if is_other_system && !has_entry(&path, name) {
                return None;
            }
            path.push(name);
        }
        Some(path)
    }
}

fn has_entry(folder: &Utf8Path, name: &str) -> bool {
    fs::read_dir(folder).is_ok_and(|entries| {
        entries
            .filter_map(io::Result::ok)
            .any(|entry| entry.file_name() == name)
    })
}

fn names_of(path: &str) -> impl Iterator<Item = String> {
    path.split('/')
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// One pattern, from the root of the disk.
#[derive(Debug)]
struct Pattern {
    system: System,
    exclude: bool,
    /// A pattern with a separator at the end names a folder and not a file.
    only_folders: bool,
    segments: Vec<Segment>,
}

/// One part of a pattern between two separators.
#[derive(Debug, PartialEq)]
enum Segment {
    /// `**`
    AnyFolders,
    Name(Vec<Token>),
}

#[derive(Debug, PartialEq)]
enum Token {
    Literal(char),
    /// `?`
    AnyCharacter,
    /// `*`
    AnyText,
    /// `[a-z]` or `[!a-z]`
    Set {
        except: bool,
        ranges: Vec<(char, char)>,
    },
}

impl Pattern {
    /// The names before the first wildcard.
    fn literal_start(&self) -> Vec<String> {
        self.segments.iter().map_while(Segment::literal).collect()
    }

    /// True when the pattern matches the file, or a folder that the file is in.
    fn matches(&self, names: &[String]) -> bool {
        let folders = 0..names.len();
        folders
            .chain((!self.only_folders).then_some(names.len()))
            .any(|end| {
                matches_all(
                    &self.segments,
                    &names[..end],
                    |segment| *segment == Segment::AnyFolders,
                    |segment, name| segment.matches(name, self.system),
                )
            })
    }

    /// True when the pattern can match a file in the folder.
    fn can_match_in(&self, folder: &[String]) -> bool {
        let start = self
            .segments
            .iter()
            .take_while(|segment| **segment != Segment::AnyFolders);
        !self.exclude
            && start
                .zip(folder)
                .all(|(segment, name)| segment.matches(name, self.system))
    }
}

impl Segment {
    /// The only name that the segment matches.
    fn literal(&self) -> Option<String> {
        let Self::Name(tokens) = self else {
            return None;
        };
        tokens
            .iter()
            .map(|token| match token {
                Token::Literal(ch) => Some(*ch),
                _ => None,
            })
            .collect()
    }

    fn matches(&self, name: &str, system: System) -> bool {
        let Self::Name(tokens) = self else {
            return true;
        };
        let name = name.chars().collect::<Vec<_>>();
        matches_all(
            tokens,
            &name,
            |token| *token == Token::AnyText,
            |token, ch| token.matches(*ch, system),
        )
    }
}

impl Token {
    fn matches(&self, ch: char, system: System) -> bool {
        let ignore_case = system.is_windows();
        match self {
            Self::AnyCharacter | Self::AnyText => true,
            Self::Literal(literal) => *literal == ch || (ignore_case && fold(*literal) == fold(ch)),
            Self::Set { except, ranges } => {
                let has = |ch: char| {
                    ranges
                        .iter()
                        .any(|(first, last)| (*first..=*last).contains(&ch))
                };
                let is_member =
                    has(ch) || (ignore_case && (has(fold(ch)) || ch.to_lowercase().any(has)));
                is_member != *except
            }
        }
    }
}

/// Matches all items with a pattern in which some parts match any number of
/// items. After a wrong item, the last such part takes one more item.
fn matches_all<P, T>(
    pattern: &[P],
    items: &[T],
    is_any: impl Fn(&P) -> bool,
    matches: impl Fn(&P, &T) -> bool,
) -> bool {
    let mut part = 0;
    let mut item = 0;
    let mut last_any = None;
    while item < items.len() {
        match pattern.get(part) {
            Some(any) if is_any(any) => {
                part += 1;
                last_any = Some((part, item));
            }
            Some(one) if matches(one, &items[item]) => {
                part += 1;
                item += 1;
            }
            _ => {
                let Some((after, taken)) = last_any else {
                    return false;
                };
                part = after;
                item = taken + 1;
                last_any = Some((after, item));
            }
        }
    }
    pattern[part..].iter().all(is_any)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(system: System) -> Vec<String> {
        let path = if system.is_windows() {
            "D:\\a\\app\\app"
        } else {
            "/home/runner/work/app/app"
        };
        system.full_path(path).unwrap()
    }

    /// Whether `pattern` finds the file `path` of the workspace.
    fn finds(system: System, pattern: &str, path: &str) -> bool {
        let root = root(system);
        let patterns = system.read_patterns(pattern, &root).unwrap();
        let file = root.iter().cloned().chain(names_of(path));
        !system.search_starts(&patterns, &root).is_empty()
            && is_included(&patterns, &file.collect::<Vec<_>>())
    }

    #[test]
    fn each_system_has_its_own_separator_and_case() {
        for (pattern, path, unix, windows) in [
            ("src\\main.rs", "src/main.rs", false, true),
            ("SRC/*.RS", "src/main.rs", false, true),
            ("[A-C].txt", "b.txt", false, true),
            ("[!b].txt", "B.txt", true, false),
            ("\\[x].txt", "[x].txt", true, false),
            ("a\\*.txt", "a*.txt", true, false),
            ("a[\\]]", "a]", true, false),
            ("É.txt", "é.txt", false, true),
        ] {
            for (system, expected) in [
                (System::Linux, unix),
                (System::MacOs, unix),
                (System::Windows, windows),
            ] {
                assert_eq!(
                    finds(system, pattern, path),
                    expected,
                    "{system:?} {pattern}"
                );
            }
        }
    }

    #[test]
    fn a_full_path_has_to_reach_the_workspace() {
        for (system, pattern, expected) in [
            (System::Linux, "/home/runner/work/app/app/x", true),
            (System::Linux, "/home/*/work/**/x", true),
            (System::Linux, "/home/runner/work", true),
            (System::Linux, "/home/other/**", false),
            (System::Linux, "/x", false),
            (System::Linux, "/", true),
            (System::Linux, "~/work/app/app/x", false),
            (System::Linux, "D:/a/app/app/x", false),
            (System::Windows, "D:\\a\\app\\app\\x", true),
            (System::Windows, "D:/a/app/app/X", true),
            (System::Windows, "D:\\A\\app\\app\\x", false),
            (System::Windows, "C:\\a\\app\\app\\x", false),
            // One separator at the start is the root of the same drive.
            (System::Windows, "\\a\\app\\app\\x", true),
            (System::Windows, "\\x", false),
            (System::Windows, "\\\\server\\share\\a\\app\\app\\x", false),
        ] {
            assert_eq!(finds(system, pattern, "x"), expected, "{pattern}");
        }
    }

    #[test]
    fn a_full_path_of_a_share_has_the_share_as_its_drive() {
        let names = |system: System, path| system.full_path(path).map(|names| names.join(" "));
        let share = names(System::Windows, "\\\\server\\share\\app\\x");
        assert_eq!(share.as_deref(), Some("//server/share app x"));
        assert_eq!(names(System::Windows, "D:x"), None);
        assert_eq!(names(System::Linux, "a/b"), None);
    }

    #[test]
    fn a_text_that_is_not_a_correct_set_is_ordinary() {
        for (pattern, path) in [("a[1", "a[1"), ("[z-a]", "[z-a]"), ("a[]", "a[]")] {
            assert!(finds(System::Linux, pattern, path), "{pattern}");
        }
        assert!(!finds(System::Linux, "[z-a]", "b"));
        assert!(finds(System::Linux, "[]-]", "]"));
        assert!(finds(System::Linux, "[a-]", "-"));
    }

    #[test]
    fn a_pattern_with_many_stars_ends_quickly() {
        let name = "a".repeat(250);
        assert!(!finds(System::Linux, "*a*a*a*a*a*a*a*a*a*b", &name));
        assert!(finds(System::Linux, "*a*a*a*a*a*a*a*a*a*", &name));
        let path = "d/".repeat(60);
        let pattern = "**/d/".repeat(12);
        assert!(!finds(System::Linux, &format!("{pattern}**/y"), &path));
        assert!(finds(System::Linux, &format!("{pattern}**/d"), &path));
    }

    #[test]
    fn the_search_starts_before_the_first_wildcard() {
        let starts = |patterns: &str| {
            let root = root(System::Linux);
            let patterns = System::Linux.read_patterns(patterns, &root).unwrap();
            System::Linux
                .search_starts(&patterns, &root)
                .into_iter()
                .map(|start| start.join("/"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            starts("web/*/x\nCargo.lock\nweb/a/b"),
            ["web", "Cargo.lock"]
        );
        assert_eq!(starts("web/a/b\nweb/*"), ["web"]);
        assert_eq!(starts("web/a\nweb2/b"), ["web/a", "web2/b"]);
        assert_eq!(starts("x\n/**/y"), [""]);
        assert_eq!(starts("/etc/*\nx\n!y\nx"), ["x"]);
    }
}
