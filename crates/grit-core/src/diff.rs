//! One commit in detail: its message, the files it changed, and the diff of one file.

use std::path::Path;

use anyhow::{Context, Result};
use gix::ObjectId;
use gix::diff::blob::{Algorithm, InternedInput, diff_with_slider_heuristics};
use gix::object::tree::diff::ChangeDetached;

/// Lines of unchanged text kept around each change, as `git diff` does.
const CONTEXT: u32 = 3;
/// Files with more lines than this, on either side, are not diffed.
const MAX_LINES: usize = 100_000;
/// Files bigger than this, on either side, are not read or diffed.
pub const MAX_BYTES: u64 = 10 * 1024 * 1024;
/// Lines longer than this, in characters, are cut short when shown: laying
/// out one huge line, such as in minified code, stalls the window.
const MAX_LINE_CHARS: usize = 4000;
/// Git looks this far into a file for a NUL byte to call it binary.
const BINARY_PROBE: usize = 8000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Deleted,
    Modified,
    Renamed,
    Copied,
}

impl ChangeKind {
    /// One letter, as `git status --short` and Fork show it.
    pub fn letter(self) -> &'static str {
        match self {
            ChangeKind::Added => "A",
            ChangeKind::Deleted => "D",
            ChangeKind::Modified => "M",
            ChangeKind::Renamed => "R",
            ChangeKind::Copied => "C",
        }
    }
}

/// One file a commit changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    /// The path before a rename or copy.
    pub old_path: Option<String>,
    pub kind: ChangeKind,
    /// The blob before the change. Null for an added file.
    pub old_id: ObjectId,
    /// The blob after the change. Null for a deleted file.
    pub new_id: ObjectId,
    /// A submodule pointer, not a file: there is no text to diff.
    pub submodule: bool,
}

#[derive(Debug, Clone)]
pub struct CommitDetails {
    pub id: ObjectId,
    pub author: String,
    pub author_date: String,
    pub committer: String,
    pub committer_date: String,
    pub parents: Vec<ObjectId>,
    /// The whole message, subject and body.
    pub message: String,
    /// Changes against the first parent, sorted by path. A root commit lists every file as added.
    pub files: Vec<FileChange>,
}

/// Reads commit `id` and diffs it against its first parent, with renames found
/// the way the repo's git config asks (git's default: renames on, 50% similar).
pub fn commit_details(repo_path: &Path, id: ObjectId) -> Result<CommitDetails> {
    let repo =
        gix::open(repo_path).with_context(|| format!("cannot open {}", repo_path.display()))?;
    let commit = repo.find_commit(id)?;
    let author = commit.author()?;
    let committer = commit.committer()?;
    let date_format = gix::date::time::CustomFormat::new("%Y-%m-%d %H:%M:%S %z");
    let parents: Vec<ObjectId> = commit.parent_ids().map(|p| p.detach()).collect();

    let new_tree = commit.tree()?;
    let old_tree = match parents.first() {
        Some(parent) => Some(repo.find_commit(*parent)?.tree()?),
        None => None,
    };
    let changes = repo.diff_tree_to_tree(old_tree.as_ref(), &new_tree, None)?;
    let mut files: Vec<FileChange> = changes.into_iter().filter_map(file_change).collect();
    // A stash made with untracked files keeps them in a third parent with no
    // parent of its own. They are part of the stash, so list them as added.
    if let [_, _, untracked] = parents[..] {
        let untracked = repo.find_commit(untracked)?;
        let is_stash = untracked.parent_ids().next().is_none()
            && untracked
                .message_raw_sloppy()
                .starts_with(b"untracked files on ");
        if is_stash {
            let added = repo.diff_tree_to_tree(None, &untracked.tree()?, None)?;
            let seen: std::collections::HashSet<String> =
                files.iter().map(|f| f.path.clone()).collect();
            files.extend(
                added
                    .into_iter()
                    .filter_map(file_change)
                    .filter(|f| !seen.contains(&f.path)),
            );
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));

    Ok(CommitDetails {
        id,
        author: format!("{} <{}>", author.name, author.email),
        author_date: author.time()?.format_or_unix(date_format),
        committer: format!("{} <{}>", committer.name, committer.email),
        committer_date: committer.time()?.format_or_unix(date_format),
        parents,
        message: commit.message_raw_sloppy().to_string(),
        files,
    })
}

/// Keeps file and submodule changes; drops the folder entries a tree diff also reports.
fn file_change(change: ChangeDetached) -> Option<FileChange> {
    let null = ObjectId::null(gix::hash::Kind::Sha1);
    let (path, old_path, kind, old_id, new_id, mode) = match change {
        ChangeDetached::Addition {
            location,
            id,
            entry_mode,
            ..
        } => (location, None, ChangeKind::Added, null, id, entry_mode),
        ChangeDetached::Deletion {
            location,
            id,
            entry_mode,
            ..
        } => (location, None, ChangeKind::Deleted, id, null, entry_mode),
        ChangeDetached::Modification {
            location,
            previous_id,
            id,
            entry_mode,
            ..
        } => (
            location,
            None,
            ChangeKind::Modified,
            previous_id,
            id,
            entry_mode,
        ),
        ChangeDetached::Rewrite {
            source_location,
            location,
            source_id,
            id,
            entry_mode,
            copy,
            ..
        } => {
            let kind = if copy {
                ChangeKind::Copied
            } else {
                ChangeKind::Renamed
            };
            (
                location,
                Some(source_location.to_string()),
                kind,
                source_id,
                id,
                entry_mode,
            )
        }
    };
    if mode.is_tree() {
        return None;
    }
    Some(FileChange {
        path: path.to_string(),
        old_path,
        kind,
        old_id,
        new_id,
        submodule: mode.is_commit(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// `@@ -a,b +c,d @@`
    Hunk,
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    /// 1-based line number in the old file. `None` for added lines and hunk headers.
    pub old_no: Option<u32>,
    /// 1-based line number in the new file. `None` for removed lines and hunk headers.
    pub new_no: Option<u32>,
    /// The line without its line ending.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDiff {
    Text {
        lines: Vec<DiffLine>,
        added: u32,
        removed: u32,
    },
    Binary,
    Submodule,
    /// Too big to diff here, with how big, such as `120000 lines` or `377 MB`.
    TooLarge(String),
}

/// A file size for people: `377 MB`, `12 KB`.
pub fn size_text(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    if bytes >= MB {
        format!("{} MB", bytes / MB)
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

/// `text` as a diff shows it: cut short, with `…`, past [`MAX_LINE_CHARS`].
pub fn shown_line(text: &str) -> String {
    match text.char_indices().nth(MAX_LINE_CHARS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// The unified diff of one file from [`CommitDetails::files`].
pub fn file_diff(repo_path: &Path, change: &FileChange) -> Result<FileDiff> {
    if change.submodule {
        return Ok(FileDiff::Submodule);
    }
    let repo =
        gix::open(repo_path).with_context(|| format!("cannot open {}", repo_path.display()))?;
    let size = |id: ObjectId| -> Result<u64> {
        if id.is_null() {
            Ok(0)
        } else {
            Ok(repo.find_header(id)?.size())
        }
    };
    let biggest = size(change.old_id)?.max(size(change.new_id)?);
    if biggest > MAX_BYTES {
        return Ok(FileDiff::TooLarge(size_text(biggest)));
    }
    let read = |id: ObjectId| -> Result<Vec<u8>> {
        if id.is_null() {
            Ok(Vec::new())
        } else {
            Ok(repo.find_blob(id)?.detach().data)
        }
    };
    let old = read(change.old_id)?;
    let new = read(change.new_id)?;
    Ok(diff_bytes(&old, &new))
}

/// A whole file as unchanged, numbered lines, with the same limits as a
/// diff: binary files, and files too big or too long to show, say so.
pub fn whole_file(data: &[u8]) -> FileDiff {
    if data[..data.len().min(BINARY_PROBE)].contains(&0) {
        return FileDiff::Binary;
    }
    if data.len() as u64 > MAX_BYTES {
        return FileDiff::TooLarge(size_text(data.len() as u64));
    }
    let text = String::from_utf8_lossy(data);
    let count = text.split_inclusive('\n').count();
    if count > MAX_LINES {
        return FileDiff::TooLarge(format!("{count} lines"));
    }
    let lines = text
        .split_inclusive('\n')
        .enumerate()
        .map(|(i, line)| DiffLine {
            kind: LineKind::Context,
            old_no: Some(i as u32 + 1),
            new_no: Some(i as u32 + 1),
            text: shown_line(line.trim_end_matches(['\n', '\r'])),
        })
        .collect();
    FileDiff::Text {
        lines,
        added: 0,
        removed: 0,
    }
}

/// Diffs two file contents into unified diff lines with [`CONTEXT`] lines around each change.
pub fn diff_bytes(old: &[u8], new: &[u8]) -> FileDiff {
    let is_binary = |data: &[u8]| data[..data.len().min(BINARY_PROBE)].contains(&0);
    if is_binary(old) || is_binary(new) {
        return FileDiff::Binary;
    }
    let bytes = old.len().max(new.len()) as u64;
    if bytes > MAX_BYTES {
        return FileDiff::TooLarge(size_text(bytes));
    }
    let old = String::from_utf8_lossy(old);
    let new = String::from_utf8_lossy(new);
    // `InternedInput` splits text into lines the same way, ending included.
    let old_lines: Vec<&str> = old.split_inclusive('\n').collect();
    let new_lines: Vec<&str> = new.split_inclusive('\n').collect();
    let biggest = old_lines.len().max(new_lines.len());
    if biggest > MAX_LINES {
        return FileDiff::TooLarge(format!("{biggest} lines"));
    }

    let input = InternedInput::new(old.as_ref(), new.as_ref());
    let diff = diff_with_slider_heuristics(Algorithm::Histogram, &input);
    let hunks: Vec<_> = diff.hunks().collect();

    let strip = |line: &str| shown_line(line.trim_end_matches(['\n', '\r']));
    let mut lines = Vec::new();
    let mut i = 0;
    while i < hunks.len() {
        // Hunks closer than two contexts apart share one header, as in git.
        let mut j = i;
        while j + 1 < hunks.len() && hunks[j + 1].before.start - hunks[j].before.end <= 2 * CONTEXT
        {
            j += 1;
        }
        let lead = CONTEXT.min(hunks[i].before.start).min(hunks[i].after.start);
        let (old_start, new_start) = (hunks[i].before.start - lead, hunks[i].after.start - lead);
        let trail = CONTEXT
            .min(old_lines.len() as u32 - hunks[j].before.end)
            .min(new_lines.len() as u32 - hunks[j].after.end);
        let (old_end, new_end) = (hunks[j].before.end + trail, hunks[j].after.end + trail);
        lines.push(DiffLine {
            kind: LineKind::Hunk,
            old_no: None,
            new_no: None,
            text: format!(
                "@@ -{},{} +{},{} @@",
                old_start + 1,
                old_end - old_start,
                new_start + 1,
                new_end - new_start
            ),
        });

        let (mut o, mut n) = (old_start, new_start);
        for hunk in &hunks[i..=j] {
            while o < hunk.before.start {
                lines.push(DiffLine {
                    kind: LineKind::Context,
                    old_no: Some(o + 1),
                    new_no: Some(n + 1),
                    text: strip(old_lines[o as usize]),
                });
                o += 1;
                n += 1;
            }
            for k in hunk.before.clone() {
                lines.push(DiffLine {
                    kind: LineKind::Removed,
                    old_no: Some(k + 1),
                    new_no: None,
                    text: strip(old_lines[k as usize]),
                });
            }
            for k in hunk.after.clone() {
                lines.push(DiffLine {
                    kind: LineKind::Added,
                    old_no: None,
                    new_no: Some(k + 1),
                    text: strip(new_lines[k as usize]),
                });
            }
            o = hunk.before.end;
            n = hunk.after.end;
        }
        while o < old_end {
            lines.push(DiffLine {
                kind: LineKind::Context,
                old_no: Some(o + 1),
                new_no: Some(n + 1),
                text: strip(old_lines[o as usize]),
            });
            o += 1;
            n += 1;
        }
        i = j + 1;
    }
    FileDiff::Text {
        lines,
        added: diff.count_additions(),
        removed: diff.count_removals(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(diff: &FileDiff) -> String {
        let FileDiff::Text { lines, .. } = diff else {
            panic!("not text: {diff:?}")
        };
        lines
            .iter()
            .map(|l| {
                let mark = match l.kind {
                    LineKind::Hunk => "",
                    LineKind::Context => " ",
                    LineKind::Added => "+",
                    LineKind::Removed => "-",
                };
                format!("{mark}{}\n", l.text)
            })
            .collect()
    }

    fn numbered(range: std::ops::RangeInclusive<u32>) -> String {
        range.map(|n| format!("{n}\n")).collect()
    }

    #[test]
    fn huge_files_are_not_diffed_and_long_lines_are_cut() {
        let big = vec![b'x'; MAX_BYTES as usize + 1];
        assert_eq!(diff_bytes(b"", &big), FileDiff::TooLarge("10 MB".into()));

        let long = "y".repeat(MAX_LINE_CHARS + 10);
        let FileDiff::Text { lines, .. } = diff_bytes(b"", long.as_bytes()) else {
            panic!("a long line is still text");
        };
        let shown = &lines.last().unwrap().text;
        assert_eq!(shown.chars().count(), MAX_LINE_CHARS + 1);
        assert!(shown.ends_with('…'));
        assert_eq!(shown_line("short"), "short");
        assert_eq!(size_text(377 * 1024 * 1024 + 5), "377 MB");
        assert_eq!(size_text(1500), "2 KB");
    }

    #[test]
    fn one_change_in_the_middle_keeps_three_lines_of_context() {
        let old = numbered(1..=10);
        let new = old.replace("5\n", "five\n");
        let diff = diff_bytes(old.as_bytes(), new.as_bytes());
        assert_eq!(
            render(&diff),
            "@@ -2,7 +2,7 @@\n 2\n 3\n 4\n-5\n+five\n 6\n 7\n 8\n"
        );
        let FileDiff::Text {
            lines,
            added,
            removed,
        } = diff
        else {
            unreachable!()
        };
        assert_eq!((added, removed), (1, 1));
        assert_eq!(lines[4].old_no, Some(5));
        assert_eq!(lines[5].new_no, Some(5));
    }

    #[test]
    fn far_apart_changes_get_their_own_hunks_and_near_ones_share() {
        let change = |lines: &[u32]| -> String {
            (1..=30)
                .map(|n| {
                    if lines.contains(&n) {
                        format!("x{n}\n")
                    } else {
                        format!("{n}\n")
                    }
                })
                .collect()
        };
        let headers = |new: &str| {
            let diff = diff_bytes(numbered(1..=30).as_bytes(), new.as_bytes());
            render(&diff)
                .lines()
                .filter(|l| l.starts_with("@@"))
                .count()
        };
        assert_eq!(headers(&change(&[2, 25])), 2);
        assert_eq!(headers(&change(&[10, 15])), 1);
    }

    #[test]
    fn added_file_and_binary_file() {
        assert_eq!(
            render(&diff_bytes(b"", b"a\nb\n")),
            "@@ -1,0 +1,2 @@\n+a\n+b\n"
        );
        assert_eq!(diff_bytes(b"x", b"x\0y"), FileDiff::Binary);
    }

    #[test]
    fn windows_line_endings_are_not_shown() {
        let diff = diff_bytes(b"a\r\nb\r\n", b"a\r\nc\r\n");
        assert_eq!(render(&diff), "@@ -1,2 +1,2 @@\n a\n-b\n+c\n");
    }

    /// Runs against this repo's own history, when the tests run inside a git checkout.
    #[test]
    fn details_of_this_repos_second_commit() {
        let repo_path = Path::new(env!("CARGO_MANIFEST_DIR"));
        let Ok(repo) = gix::discover(repo_path) else {
            return;
        };
        let Ok(id) = repo.rev_parse_single("3a2881d") else {
            return;
        };
        let root = repo.workdir().unwrap().to_path_buf();
        let details = commit_details(&root, id.detach()).unwrap();
        assert_eq!(details.parents.len(), 1);
        assert!(details.message.starts_with("Two-pane app"));
        // `git show -M` calls this an add and a delete, not a rename: the file was rewritten.
        // The crate was still called twig-core then.
        let kind_of = |path: &str| {
            details
                .files
                .iter()
                .find(|f| f.path == path)
                .map(|f| f.kind)
        };
        assert_eq!(
            kind_of("crates/twig-core/examples/probe.rs"),
            Some(ChangeKind::Added)
        );
        assert_eq!(kind_of("src/main.rs"), Some(ChangeKind::Deleted));
        assert_eq!(details.files.len(), 15, "same count as `git show --stat`");
        let readme = details
            .files
            .iter()
            .find(|f| f.path == "README.md")
            .unwrap();
        assert!(
            matches!(file_diff(&root, readme).unwrap(), FileDiff::Text { added, .. } if added > 0)
        );
    }
}
