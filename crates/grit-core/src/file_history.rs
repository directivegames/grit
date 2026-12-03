//! The commits that changed one file, following it back through renames.

use std::path::Path;

use anyhow::{Context as _, Result};
use gix::ObjectId;

use crate::status;

/// Field and record separators in the `git log` format below.
const FIELD: char = '\x1f';
const RECORD: char = '\x1e';

/// One commit in a file's history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCommit {
    pub id: ObjectId,
    pub short_id: String,
    pub summary: String,
    pub author: String,
    /// Commit time as `YYYY-MM-DD HH:MM` in the committer's time zone, as in the commit list.
    pub date: String,
    /// The file's path in this commit. Older commits may have it under an older name.
    pub path: String,
}

/// The commits on HEAD that changed `path`, newest first, with
/// `git log --follow` so a renamed file keeps its history.
pub fn file_history(repo: &Path, path: &str) -> Result<Vec<FileCommit>> {
    let format = format!("--format={RECORD}%H{FIELD}%an{FIELD}%cd{FIELD}%s");
    let out = status::git(
        repo,
        &[
            "-c",
            "core.quotePath=false",
            "log",
            "--follow",
            "--name-status",
            "--date=format:%Y-%m-%d %H:%M",
            &format,
            "--",
            path,
        ],
        None,
    )
    .with_context(|| format!("cannot read the history of {path}"))?;
    parse(&String::from_utf8_lossy(&out), path)
}

fn parse(text: &str, path: &str) -> Result<Vec<FileCommit>> {
    let mut commits = Vec::new();
    for record in text.split(RECORD).filter(|r| !r.trim().is_empty()) {
        let mut lines = record.lines();
        let head = lines.next().unwrap_or_default();
        let mut fields = head.split(FIELD);
        let (Some(hex), Some(author), Some(date)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let summary = fields.collect::<Vec<_>>().join(" ");
        let id = ObjectId::from_hex(hex.as_bytes())
            .with_context(|| format!("git log gave a bad commit id: {hex}"))?;
        // `M\tpath`, or `R095\told\tnew` for a rename: the last field is the
        // path in this commit.
        let here = lines
            .filter(|line| line.contains('\t'))
            .filter_map(|line| line.rsplit('\t').next())
            .next_back()
            .unwrap_or(path)
            .to_string();
        commits.push(FileCommit {
            id,
            short_id: id.to_hex_with_len(8).to_string(),
            summary,
            author: author.to_string(),
            date: date.to_string(),
            path: here,
        });
    }
    Ok(commits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn history_lists_only_commits_that_changed_the_file_and_follows_a_rename() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        git(repo, &["config", "user.name", "Test"]);
        git(repo, &["config", "user.email", "test@example.com"]);
        git(repo, &["config", "commit.gpgsign", "false"]);
        let commit = |msg: &str| {
            git(repo, &["add", "-A"]);
            git(repo, &["commit", "-q", "-m", msg]);
        };
        std::fs::write(
            repo.join("old.md"),
            "# Notes\n\nline one\nline two\nline three\n",
        )
        .unwrap();
        commit("Add notes");
        std::fs::write(repo.join("other.txt"), "x\n").unwrap();
        commit("Something else");
        git(repo, &["mv", "old.md", "notes.md"]);
        commit("Rename the notes");
        std::fs::write(
            repo.join("notes.md"),
            "# Notes\n\nline one\nline two\nline three\nline four\n",
        )
        .unwrap();
        commit("More notes");

        let history = file_history(repo, "notes.md").unwrap();
        let summaries: Vec<&str> = history.iter().map(|c| c.summary.as_str()).collect();
        assert_eq!(summaries, ["More notes", "Rename the notes", "Add notes"]);
        assert_eq!(history[0].path, "notes.md");
        assert_eq!(history[1].path, "notes.md");
        assert_eq!(history[2].path, "old.md");
        assert_eq!(history[0].author, "Test");
        assert_eq!(history[0].short_id.len(), 8);
    }

    #[test]
    fn a_file_with_no_commits_has_an_empty_history() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git(repo, &["init", "-q", "-b", "main"]);
        git(repo, &["config", "user.name", "Test"]);
        git(repo, &["config", "user.email", "test@example.com"]);
        git(repo, &["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "-q", "-m", "first"]);
        assert!(file_history(repo, "new.txt").unwrap().is_empty());
    }
}
