//! Staging, unstaging and discarding part of a file: hunks or single lines
//! picked from its diff.
//!
//! The picked lines become a patch that `git apply` puts into the index
//! (`--cached`) or takes back out of it or the work folder (`-R`). Git then
//! applies the repo's line-ending and other filters as it does for
//! `git add -p`.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Result, bail};

use crate::diff::FileDiff;
use crate::status::{FileState, StatusEntry, git, parse_unified};

/// What to do with the picked lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartAction {
    /// Unstaged lines go into the index.
    Stage,
    /// Staged lines go back out of the index; the work folder keeps them.
    Unstage,
    /// Unstaged lines are thrown away from the work folder.
    Discard,
}

impl PartAction {
    /// Whether the lines are picked from the staged diff.
    pub fn staged(self) -> bool {
        self == PartAction::Unstage
    }
}

/// Whether hunks and lines of `entry` can be picked. Only files changed in
/// place: new, deleted, renamed and untracked files, and conflicts, move
/// as a whole.
pub fn can_pick(entry: &StatusEntry) -> bool {
    entry.state == FileState::Modified && entry.old_path.is_none()
}

/// Stages, unstages or discards the lines at `picked` (indexes into the
/// lines of `shown`) of `entry`. `shown` is the diff the user picked them
/// from; if git's diff is no longer the same, nothing changes.
pub fn apply_part(
    repo: &Path,
    entry: &StatusEntry,
    action: PartAction,
    shown: &FileDiff,
    picked: &BTreeSet<usize>,
) -> Result<()> {
    if !can_pick(entry) {
        bail!("{} can only be changed as a whole file", entry.path);
    }
    let raw = raw_diff(repo, &entry.path, action.staged())?;
    if parse_unified(&raw) != *shown {
        bail!(
            "{} changed since its diff was shown. Look at it again.",
            entry.path
        );
    }
    let Some(patch) = build_patch(&raw, picked, action != PartAction::Stage)? else {
        bail!("Pick lines that were added or removed.");
    };
    let mut args = vec!["apply", "--recount", "--whitespace=nowarn"];
    match action {
        PartAction::Stage => args.push("--cached"),
        PartAction::Unstage => args.extend(["--cached", "-R"]),
        PartAction::Discard => args.push("-R"),
    }
    args.push("-");
    git(repo, &args, Some(patch.as_bytes())).map(drop)
}

/// `git diff` of one file as git writes it, which [`parse_unified`] reads
/// the same as the diff the app shows. Prefixes are set so `git apply`
/// finds the path whatever the user's diff config says.
fn raw_diff(repo: &Path, path: &str, staged: bool) -> Result<String> {
    let mut args = vec![
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--unified=3",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ];
    if staged {
        args.push("--cached");
    }
    args.extend(["--", path]);
    let out = git(repo, &args, None)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// One line of a hunk as git wrote it.
#[derive(Debug, Clone, Copy)]
struct Line<'a> {
    /// `' '`, `'+'` or `'-'`.
    kind: u8,
    /// Without the line's `\n`, but with a `\r` before it.
    text: &'a str,
    /// Followed by `\ No newline at end of file`.
    no_eol: bool,
    /// Its index among the lines of the parsed diff.
    index: usize,
}

struct Hunk<'a> {
    /// Lines before the hunk in the old and new file.
    old_before: u32,
    new_before: u32,
    lines: Vec<Line<'a>>,
}

/// A patch of only the `picked` changes in `raw`, the `git diff` of one
/// file. `picked` holds indexes into the lines [`parse_unified`] makes of
/// `raw`; hunk headers and context lines in it count for nothing.
///
/// Forward, the patch goes from the diff's old side to it plus the picked
/// changes. With `reverse`, it goes from the new side minus the picked
/// changes to the new side, to be applied with `git apply -R`. `None` when
/// no change is picked.
pub fn build_patch(raw: &str, picked: &BTreeSet<usize>, reverse: bool) -> Result<Option<String>> {
    let (header, hunks) = parse_raw(raw);
    let mut out = String::new();
    // How many lines the hunks so far add to the side that changes.
    let mut shift: i64 = 0;
    for hunk in &hunks {
        let mut lines: Vec<Line> = Vec::new();
        let mut any = false;
        for line in &hunk.lines {
            let chosen = picked.contains(&line.index);
            let kind = match (line.kind, chosen, reverse) {
                (b' ', ..) => b' ',
                (kind, true, _) => {
                    any = true;
                    kind
                }
                // Changes not picked: a removal stays a line of the file, an
                // addition never happens.
                (b'-', false, false) | (b'+', false, true) => b' ',
                _ => continue,
            };
            lines.push(Line { kind, ..*line });
        }
        if !any {
            continue;
        }
        fix_last_lines(&mut lines, reverse)?;
        let old_count = lines.iter().filter(|l| l.kind != b'+').count() as u32;
        let new_count = lines.iter().filter(|l| l.kind != b'-').count() as u32;
        let (old_before, new_before) = if reverse {
            (
                (i64::from(hunk.new_before) - shift).max(0) as u32,
                hunk.new_before,
            )
        } else {
            (
                hunk.old_before,
                (i64::from(hunk.old_before) + shift).max(0) as u32,
            )
        };
        shift += i64::from(new_count) - i64::from(old_count);
        let start = |before: u32, count: u32| if count == 0 { before } else { before + 1 };
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            start(old_before, old_count),
            old_count,
            start(new_before, new_count),
            new_count
        ));
        for line in &lines {
            out.push(line.kind as char);
            out.push_str(line.text);
            out.push('\n');
            if line.no_eol {
                out.push_str("\\ No newline at end of file\n");
            }
        }
    }
    if out.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!("{header}{out}")))
}

/// Keeps a line without a newline at the end of its file the last line on
/// its side, where some picks would leave lines after it.
fn fix_last_lines(lines: &mut Vec<Line>, reverse: bool) -> Result<()> {
    let old_side = |l: &Line| l.kind != b'+';
    let new_side = |l: &Line| l.kind != b'-';
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.no_eol {
            let rest = &lines[i + 1..];
            if !reverse && line.kind == b' ' && rest.iter().any(new_side) {
                // The old file's last line stays, and picked lines come
                // after it: it gets a newline first.
                lines[i].kind = b'-';
                lines.insert(
                    i + 1,
                    Line {
                        kind: b'+',
                        no_eol: false,
                        ..line
                    },
                );
            } else if reverse && line.kind == b'-' && rest.iter().any(old_side) {
                // Putting back a removed last line in front of lines that
                // stay: it needs its newline there.
                lines[i].no_eol = false;
            }
        }
        i += 1;
    }
    for (i, line) in lines.iter().enumerate() {
        let rest = &lines[i + 1..];
        let after = match line.kind {
            b'-' => rest.iter().any(old_side),
            b'+' => rest.iter().any(new_side),
            _ => rest.iter().any(|l| old_side(l) || new_side(l)),
        };
        if line.no_eol && after {
            bail!("These lines cannot be picked apart from the file's last line. Pick it too.");
        }
    }
    Ok(())
}

/// The file header lines (`diff --git`, `---` and `+++`) and the hunks of
/// `raw`, with each line's index as [`parse_unified`] counts them.
fn parse_raw(raw: &str) -> (String, Vec<Hunk<'_>>) {
    let mut header = String::new();
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut index = 0;
    for piece in raw.split_inclusive('\n') {
        let line = piece.strip_suffix('\n').unwrap_or(piece);
        // `parse_unified` sees lines without their `\r`.
        let bare = line.trim_end_matches('\r');
        if let Some(rest) = bare.strip_prefix("@@ ") {
            let mut ranges = rest.split(' ');
            let before = |range: Option<&str>| {
                let range = range.and_then(|r| r.get(1..)).unwrap_or("");
                let mut nums = range.split(',');
                let start: u32 = nums.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let count: u32 = nums.next().and_then(|n| n.parse().ok()).unwrap_or(1);
                if count == 0 {
                    start
                } else {
                    start.saturating_sub(1)
                }
            };
            hunks.push(Hunk {
                old_before: before(ranges.next()),
                new_before: before(ranges.next()),
                lines: Vec::new(),
            });
            index += 1;
            continue;
        }
        let Some(hunk) = hunks.last_mut() else {
            if bare.starts_with("diff --git ")
                || bare.starts_with("--- ")
                || bare.starts_with("+++ ")
            {
                header.push_str(bare);
                header.push('\n');
            }
            continue;
        };
        let (kind, text) = match line.as_bytes().first() {
            Some(&k @ (b'+' | b'-' | b' ')) => (k, &line[1..]),
            None => (b' ', ""),
            Some(b'\\') => {
                if let Some(last) = hunk.lines.last_mut() {
                    last.no_eol = true;
                }
                continue;
            }
            _ => continue,
        };
        // A lone `\r` is an empty line to `parse_unified`.
        let (kind, text) = if bare.is_empty() {
            (b' ', "")
        } else {
            (kind, text)
        };
        hunk.lines.push(Line {
            kind,
            text,
            no_eol: false,
            index,
        });
        index += 1;
    }
    (header, hunks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::LineKind;
    use crate::status::{local_diff, stage_all, status};
    use std::fs;

    fn repo_with(files: &[(&str, &str)]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        git(repo, &["init", "-q", "-b", "main"], None).unwrap();
        git(repo, &["config", "user.name", "Grit Test"], None).unwrap();
        git(repo, &["config", "user.email", "grit@example.com"], None).unwrap();
        git(repo, &["config", "commit.gpgsign", "false"], None).unwrap();
        git(repo, &["config", "core.autocrlf", "false"], None).unwrap();
        for (path, text) in files {
            fs::write(repo.join(path), text).unwrap();
        }
        stage_all(repo).unwrap();
        crate::status::commit(repo, "first", false).unwrap();
        tmp
    }

    fn entry(repo: &Path, path: &str, staged: bool) -> StatusEntry {
        let s = status(repo).unwrap();
        let list = if staged { s.staged } else { s.unstaged };
        list.into_iter().find(|e| e.path == path).unwrap()
    }

    /// Applies `action` to the changed lines `pick` picks from the file's diff.
    fn apply(repo: &Path, path: &str, action: PartAction, pick: impl Fn(&str) -> bool) {
        let entry = entry(repo, path, action.staged());
        let shown = local_diff(repo, &entry, action.staged()).unwrap();
        let FileDiff::Text { lines, .. } = &shown else {
            panic!("not text")
        };
        let picked: BTreeSet<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, l)| matches!(l.kind, LineKind::Added | LineKind::Removed) && pick(&l.text))
            .map(|(i, _)| i)
            .collect();
        apply_part(repo, &entry, action, &shown, &picked).unwrap();
    }

    fn index_text(repo: &Path, path: &str) -> String {
        let out = git(repo, &["show", &format!(":{path}")], None).unwrap();
        String::from_utf8(out).unwrap()
    }

    fn numbered(change: &[u32]) -> String {
        (1..=30)
            .map(|n| {
                if change.contains(&n) {
                    format!("x{n}\n")
                } else {
                    format!("{n}\n")
                }
            })
            .collect()
    }

    #[test]
    fn stage_one_hunk_of_two_then_unstage_it_and_discard_the_other() {
        let tmp = repo_with(&[("f.txt", &numbered(&[]))]);
        let repo = tmp.path();
        fs::write(repo.join("f.txt"), numbered(&[2, 25])).unwrap();

        // The first hunk is the one with line 2.
        apply(repo, "f.txt", PartAction::Stage, |t| t.ends_with('2'));
        assert_eq!(index_text(repo, "f.txt"), numbered(&[2]));
        assert_eq!(
            fs::read_to_string(repo.join("f.txt")).unwrap(),
            numbered(&[2, 25])
        );

        // Staging the second one too, then unstaging the first.
        apply(repo, "f.txt", PartAction::Stage, |_| true);
        assert_eq!(index_text(repo, "f.txt"), numbered(&[2, 25]));
        apply(repo, "f.txt", PartAction::Unstage, |t| t.ends_with('2'));
        assert_eq!(index_text(repo, "f.txt"), numbered(&[25]));

        // Discarding the unstaged hunk leaves the work folder like the index.
        apply(repo, "f.txt", PartAction::Discard, |_| true);
        assert_eq!(
            fs::read_to_string(repo.join("f.txt")).unwrap(),
            numbered(&[25])
        );
        assert!(status(repo).unwrap().unstaged.is_empty());
    }

    #[test]
    fn stage_a_single_added_or_removed_line() {
        let tmp = repo_with(&[("f.txt", "a\nb\nc\nd\ne\n")]);
        let repo = tmp.path();
        fs::write(repo.join("f.txt"), "a\nc\nd\nnew\nother\ne\n").unwrap();

        apply(repo, "f.txt", PartAction::Stage, |t| t == "new");
        assert_eq!(index_text(repo, "f.txt"), "a\nb\nc\nd\nnew\ne\n");

        apply(repo, "f.txt", PartAction::Stage, |t| t == "b");
        assert_eq!(index_text(repo, "f.txt"), "a\nc\nd\nnew\ne\n");

        // Unstaging one added line of the staged ones.
        apply(repo, "f.txt", PartAction::Unstage, |t| t == "new");
        assert_eq!(index_text(repo, "f.txt"), "a\nc\nd\ne\n");

        // Discarding a line keeps the rest of the work folder's changes.
        apply(repo, "f.txt", PartAction::Discard, |t| t == "other");
        assert_eq!(
            fs::read_to_string(repo.join("f.txt")).unwrap(),
            "a\nc\nd\nnew\ne\n"
        );
    }

    #[test]
    fn a_file_without_a_newline_at_the_end() {
        let tmp = repo_with(&[("f.txt", "a\nb")]);
        let repo = tmp.path();
        fs::write(repo.join("f.txt"), "a\nB\nc").unwrap();

        // Only the new last line: the old last line gets its newline.
        apply(repo, "f.txt", PartAction::Stage, |t| t == "c");
        assert_eq!(index_text(repo, "f.txt"), "a\nb\nc");

        git(repo, &["reset", "-q"], None).unwrap();
        // The change of b alone: c is not staged, so B ends the file.
        apply(repo, "f.txt", PartAction::Stage, |t| t != "c");
        assert_eq!(index_text(repo, "f.txt"), "a\nB\n");

        // The whole hunk, and back out again.
        git(repo, &["reset", "-q"], None).unwrap();
        apply(repo, "f.txt", PartAction::Stage, |_| true);
        assert_eq!(index_text(repo, "f.txt"), "a\nB\nc");
        apply(repo, "f.txt", PartAction::Unstage, |t| t == "b");
        assert_eq!(index_text(repo, "f.txt"), "a\nb\nB\nc");

        // Discarding the removal of b's line puts it back in the work folder.
        git(repo, &["reset", "-q"], None).unwrap();
        apply(repo, "f.txt", PartAction::Discard, |t| t == "b");
        assert_eq!(
            fs::read_to_string(repo.join("f.txt")).unwrap(),
            "a\nb\nB\nc"
        );
    }

    #[test]
    fn windows_line_endings_are_kept() {
        let tmp = repo_with(&[("f.txt", "a\r\nb\r\nc\r\n")]);
        let repo = tmp.path();
        fs::write(repo.join("f.txt"), "a\r\nB\r\nc\r\nd\r\n").unwrap();
        apply(repo, "f.txt", PartAction::Stage, |t| t == "d");
        assert_eq!(index_text(repo, "f.txt"), "a\r\nb\r\nc\r\nd\r\n");
    }

    #[test]
    fn nothing_changes_when_the_file_changed_since_its_diff_showed() {
        let tmp = repo_with(&[("f.txt", "a\nb\n")]);
        let repo = tmp.path();
        fs::write(repo.join("f.txt"), "a\nB\n").unwrap();
        let entry = entry(repo, "f.txt", false);
        let shown = local_diff(repo, &entry, false).unwrap();
        fs::write(repo.join("f.txt"), "a\nBB\n").unwrap();
        let picked = BTreeSet::from([2, 3]);
        assert!(apply_part(repo, &entry, PartAction::Stage, &shown, &picked).is_err());
        assert_eq!(index_text(repo, "f.txt"), "a\nb\n");
    }

    #[test]
    fn only_files_changed_in_place_can_be_picked() {
        let modified = StatusEntry {
            path: "a".into(),
            old_path: None,
            state: FileState::Modified,
        };
        assert!(can_pick(&modified));
        for state in [FileState::Untracked, FileState::Added, FileState::Renamed] {
            assert!(!can_pick(&StatusEntry {
                state,
                ..modified.clone()
            }));
        }
    }

    #[test]
    fn later_hunks_move_by_what_earlier_picked_hunks_add() {
        let raw = "diff --git a/f b/f\nindex 1..2 100644\n--- a/f\n+++ b/f\n\
@@ -1,2 +1,3 @@\n a\n+x\n+y\n b\n@@ -10,2 +11,2 @@\n c\n-d\n+e\n";
        // Lines: 0 @@, 1 a, 2 +x, 3 +y, 4 b, 5 @@, 6 c, 7 -d, 8 +e.
        let patch = build_patch(raw, &BTreeSet::from([2, 7, 8]), false)
            .unwrap()
            .unwrap();
        assert_eq!(
            patch,
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n\
@@ -1,2 +1,3 @@\n a\n+x\n b\n@@ -10,2 +11,2 @@\n c\n-d\n+e\n"
        );
        let patch = build_patch(raw, &BTreeSet::from([7]), true)
            .unwrap()
            .unwrap();
        assert_eq!(
            patch,
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -11,3 +11,2 @@\n c\n-d\n e\n"
        );
        assert_eq!(
            build_patch(raw, &BTreeSet::from([0, 1]), false).unwrap(),
            None
        );
    }
}
