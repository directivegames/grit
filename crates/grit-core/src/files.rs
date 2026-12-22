//! The work folder as a tree of files, for the Files tab: one folder's
//! entries at a time, so a huge folder that is never opened is never read,
//! and a file's text to show.

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::Stdio;

use anyhow::{Context, Result};

use crate::diff::FileDiff;

/// A file or folder in the work folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderEntry {
    /// Its name, such as `main.rs`.
    pub name: String,
    /// Its path from the top of the work folder, with `/`, such as
    /// `src/main.rs`.
    pub path: String,
    pub is_dir: bool,
    /// git ignores it (`.gitignore`, `info/exclude` or the global excludes)
    /// and does not track it.
    pub ignored: bool,
}

/// The entries of the folder at `folder` (a path from the top of `repo`,
/// with `/`; empty for the top), folders first, then by name, ignoring
/// case. The `.git` folder or file is left out.
pub fn list(repo: &Path, folder: &str) -> Result<Vec<FolderEntry>> {
    let dir = if folder.is_empty() {
        repo.to_path_buf()
    } else {
        repo.join(folder)
    };
    let mut entries = Vec::new();
    for item in fs::read_dir(&dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let Ok(item) = item else { continue };
        let name = item.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        // A link to a folder is shown as a file: following it could loop.
        let is_dir = item.file_type().is_ok_and(|t| t.is_dir());
        let path = if folder.is_empty() {
            name.clone()
        } else {
            format!("{folder}/{name}")
        };
        entries.push(FolderEntry {
            name,
            path,
            is_dir,
            ignored: false,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    // Without git, or outside a repo, nothing is marked ignored.
    if let Ok(ignored) = ignored(repo, &entries) {
        for (entry, ignored) in entries.iter_mut().zip(ignored) {
            entry.ignored = ignored;
        }
    }
    Ok(entries)
}

/// Asks `git check-ignore` which of `entries` git ignores, in one call.
fn ignored(repo: &Path, entries: &[FolderEntry]) -> Result<Vec<bool>> {
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let mut input = Vec::new();
    for entry in entries {
        input.extend_from_slice(entry.path.as_bytes());
        // A folder pattern such as `target/` matches only with the slash.
        if entry.is_dir {
            input.push(b'/');
        }
        input.push(0);
    }
    let _slot = crate::limit::slot();
    let mut child = crate::status::command(
        repo,
        &[
            "check-ignore",
            "-z",
            "--stdin",
            "--verbose",
            "--non-matching",
        ],
    )
    .stdin(Stdio::piped())
    .spawn()
    .context("cannot run git; is it installed and on PATH?")?;
    let mut pipe = child.stdin.take().context("no stdin for git")?;
    // Write from another thread: git answers as it reads, and a full output
    // pipe would stop it reading.
    let writer = std::thread::spawn(move || pipe.write_all(&input));
    let out = child.wait_with_output()?;
    let _ = writer.join();
    // 0: some are ignored, 1: none are; anything else is an error.
    if !matches!(out.status.code(), Some(0 | 1)) {
        anyhow::bail!(
            "git check-ignore failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    // Four fields per path: source, line, pattern, path. The source is
    // empty for a path no pattern matched. A `!pattern` match means the
    // path is not ignored after all.
    let fields: Vec<&[u8]> = out.stdout.split(|&b| b == 0).collect();
    let answers: Vec<bool> = fields
        .as_chunks::<4>()
        .0
        .iter()
        .map(|f| !f[0].is_empty() && !f[2].starts_with(b"!"))
        .collect();
    anyhow::ensure!(
        answers.len() == entries.len(),
        "git check-ignore gave {} answers for {} paths",
        answers.len(),
        entries.len()
    );
    Ok(answers)
}

/// Every file in the work folder that git tracks or would add: tracked and
/// untracked files, not ignored ones, and not tracked files deleted from
/// disk. Sorted by path. Fast even in big repos, as git keeps the index.
pub fn all(repo: &Path) -> Result<Vec<String>> {
    let out = crate::status::git(
        repo,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
        None,
    )
    .with_context(|| format!("cannot list the files of {}", repo.display()))?;
    let mut paths: Vec<String> = out
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    paths.sort();
    // A conflicted file is listed once per side.
    paths.dedup();
    paths.retain(|p| repo.join(p).exists());
    Ok(paths)
}

/// The paths in `all` that hold every word of `query`, ignoring case, at
/// most `limit` of them. Paths whose file name holds the whole query come
/// first; otherwise they keep their order.
pub fn search(all: &[String], query: &str, limit: usize) -> Vec<String> {
    let query = query.trim().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut by_name = Vec::new();
    let mut by_path = Vec::new();
    for path in all {
        let lower = path.to_lowercase();
        if !words.iter().all(|w| lower.contains(w)) {
            continue;
        }
        let name = lower.rsplit('/').next().unwrap_or(&lower);
        if name.contains(&query) {
            by_name.push(path.clone());
            if by_name.len() >= limit {
                break;
            }
        } else if by_path.len() < limit {
            by_path.push(path.clone());
        }
    }
    by_name.extend(by_path);
    by_name.truncate(limit);
    by_name
}

/// The file at `path` (from the top of `repo`) as lines to show, numbered,
/// none of them changed. A folder, such as a submodule, shows as one.
pub fn read(repo: &Path, path: &str) -> Result<FileDiff> {
    let file = repo.join(path);
    if file.is_dir() {
        return Ok(FileDiff::Submodule);
    }
    let size = fs::metadata(&file)
        .with_context(|| format!("cannot read {}", file.display()))?
        .len();
    if size > crate::diff::MAX_BYTES {
        return Ok(FileDiff::TooLarge(crate::diff::size_text(size)));
    }
    let data = fs::read(&file).with_context(|| format!("cannot read {}", file.display()))?;
    Ok(crate::diff::whole_file(&data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::LineKind;

    fn sh(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    }

    fn names(list: &[FolderEntry]) -> Vec<(&str, bool, bool)> {
        list.iter()
            .map(|e| (e.name.as_str(), e.is_dir, e.ignored))
            .collect()
    }

    #[test]
    fn list_puts_folders_first_marks_ignored_entries_and_skips_dot_git() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        sh(repo, &["init", "-q"]);
        fs::write(repo.join(".gitignore"), "target/\n*.log\n!keep.log\n").unwrap();
        fs::create_dir_all(repo.join("target/debug")).unwrap();
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(repo.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(repo.join("b.log"), "").unwrap();
        fs::write(repo.join("keep.log"), "").unwrap();
        fs::write(repo.join("A.txt"), "").unwrap();
        let top = list(repo, "").unwrap();
        assert_eq!(
            names(&top),
            [
                ("src", true, false),
                ("target", true, true),
                (".gitignore", false, false),
                ("A.txt", false, false),
                ("b.log", false, true),
                ("keep.log", false, false),
            ]
        );
        let src = list(repo, "src").unwrap();
        assert_eq!(src[0].path, "src/main.rs");
        assert!(!src[0].ignored);
    }

    #[test]
    fn all_lists_tracked_and_untracked_files_but_not_ignored_or_deleted_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        sh(repo, &["init", "-q"]);
        fs::write(repo.join(".gitignore"), "target/\n").unwrap();
        fs::create_dir_all(repo.join("target")).unwrap();
        fs::write(repo.join("target/out.bin"), "").unwrap();
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(repo.join("src/main.rs"), "").unwrap();
        fs::write(repo.join("gone.txt"), "").unwrap();
        sh(repo, &["add", "."]);
        fs::remove_file(repo.join("gone.txt")).unwrap();
        fs::write(repo.join("new.txt"), "").unwrap();
        assert_eq!(all(repo).unwrap(), [".gitignore", "new.txt", "src/main.rs"]);
    }

    #[test]
    fn search_needs_every_word_and_puts_name_matches_first() {
        let all: Vec<String> = [
            "app/main.rs",
            "crates/grit/src/app.rs",
            "docs/apple.md",
            "README.md",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            search(&all, "APP", 10),
            ["crates/grit/src/app.rs", "docs/apple.md", "app/main.rs"]
        );
        assert_eq!(search(&all, "grit app", 10), ["crates/grit/src/app.rs"]);
        assert_eq!(search(&all, "app", 1), ["crates/grit/src/app.rs"]);
        assert!(search(&all, "  ", 10).is_empty());
    }

    #[test]
    fn list_marks_nothing_ignored_outside_a_repo() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("a.txt"), "").unwrap();
        let top = list(tmp.path(), "").unwrap();
        assert_eq!(names(&top), [("a.txt", false, false)]);
    }

    #[test]
    fn read_numbers_every_line_and_spots_binary_and_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        fs::write(repo.join("a.txt"), "one\r\ntwo\n").unwrap();
        fs::write(repo.join("b.bin"), [0u8, 1, 2]).unwrap();
        fs::create_dir_all(repo.join("sub")).unwrap();
        let FileDiff::Text { lines, .. } = read(repo, "a.txt").unwrap() else {
            panic!("not text");
        };
        let shown: Vec<_> = lines
            .iter()
            .map(|l| (l.kind, l.new_no, l.text.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                (LineKind::Context, Some(1), "one"),
                (LineKind::Context, Some(2), "two")
            ]
        );
        assert_eq!(read(repo, "b.bin").unwrap(), FileDiff::Binary);
        assert_eq!(read(repo, "sub").unwrap(), FileDiff::Submodule);
    }
}
