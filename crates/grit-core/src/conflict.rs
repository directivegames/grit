//! A merge, rebase, cherry-pick or revert that git stopped part way, most
//! often on conflicts, and the writes that finish it, undo it, or resolve
//! its conflicted files.
//!
//! "Mine" and "theirs" are what the user thinks of: mine is the work they
//! are bringing along, theirs the other side. Git's own `--ours` and
//! `--theirs` swap in a rebase, where "ours" is the branch being rebased
//! onto and "theirs" the user's own commit; [`Operation::git_side`] maps one
//! to the other.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::status::{self, git, git_unlimited, git_with_env};

/// Which git command stopped part way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl OpKind {
    /// The git command, as in `git <command> --continue`.
    fn command(self) -> &'static str {
        match self {
            OpKind::Merge => "merge",
            OpKind::Rebase => "rebase",
            OpKind::CherryPick => "cherry-pick",
            OpKind::Revert => "revert",
        }
    }

    /// Whether `--skip` drops the commit that stopped. A merge has none.
    pub fn can_skip(self) -> bool {
        self != OpKind::Merge
    }
}

/// An operation in progress in a work folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    pub kind: OpKind,
    /// The branch the work lands on: the checked-out branch, or in a rebase
    /// the branch being rebased. `None` when HEAD is detached.
    pub head: Option<String>,
    /// The other side: the branch or commit being merged, the commit being
    /// picked or reverted, or the branch a rebase goes onto.
    pub other: String,
    /// In a rebase: which commit of how many is being applied.
    pub step: Option<(u32, u32)>,
    /// In a merge: git's prepared commit message, without its comment lines.
    pub message: Option<String>,
}

/// One side of a conflict, in git's terms: `--ours` or `--theirs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitSide {
    Ours,
    Theirs,
}

impl Operation {
    /// A line for the banner, such as `Merging feature into main`.
    pub fn title(&self) -> String {
        let head = self.head.as_deref().unwrap_or("HEAD");
        match self.kind {
            OpKind::Merge => format!("Merging {} into {head}", self.other),
            OpKind::Rebase => {
                let step = self
                    .step
                    .map(|(n, of)| format!(" ({n} of {of})"))
                    .unwrap_or_default();
                format!("Rebasing {head} onto {}{step}", self.other)
            }
            OpKind::CherryPick => format!("Cherry-picking {} onto {head}", self.other),
            OpKind::Revert => format!("Reverting {} on {head}", self.other),
        }
    }

    /// What "mine" and "theirs" stand for, to name them in buttons:
    /// in a rebase mine is the rebased branch's commit, theirs the branch
    /// it goes onto.
    pub fn side_names(&self) -> (String, String) {
        let head = self.head.clone().unwrap_or_else(|| "HEAD".into());
        match self.kind {
            OpKind::Revert => (head, format!("revert of {}", self.other)),
            _ => (head, self.other.clone()),
        }
    }

    /// Git's side for mine (`mine` true) or theirs. They swap in a rebase.
    pub fn git_side(&self, mine: bool) -> GitSide {
        git_side(Some(self.kind), mine)
    }
}

/// Git's side for mine or theirs while `kind` is in progress. With nothing
/// in progress, as after a stash conflicts, mine is HEAD.
pub fn git_side(kind: Option<OpKind>, mine: bool) -> GitSide {
    let swapped = kind == Some(OpKind::Rebase);
    if mine != swapped {
        GitSide::Ours
    } else {
        GitSide::Theirs
    }
}

/// The git folder of the work folder `repo`. A linked worktree or a
/// submodule has a `.git` file that points to its own.
pub fn git_dir(repo: &Path) -> Result<PathBuf> {
    let dot_git = repo.join(".git");
    if dot_git.is_dir() {
        return Ok(dot_git);
    }
    if let Ok(text) = fs::read_to_string(&dot_git)
        && let Some(dir) = text.lines().find_map(|l| l.strip_prefix("gitdir:"))
    {
        return Ok(repo.join(dir.trim()));
    }
    let out = git(repo, &["rev-parse", "--absolute-git-dir"], None)?;
    Ok(PathBuf::from(String::from_utf8_lossy(&out).trim()))
}

/// The merge, rebase, cherry-pick or revert in progress in `repo`, if any.
/// `git am`, which shares the rebase folder, is not one.
pub fn operation_in_progress(repo: &Path) -> Result<Option<Operation>> {
    let dir = git_dir(repo)?;
    let read = |name: &str| {
        fs::read_to_string(dir.join(name))
            .ok()
            .map(|s| s.trim().to_string())
    };
    for (folder, step, total) in [
        ("rebase-merge", "msgnum", "end"),
        ("rebase-apply", "next", "last"),
    ] {
        if !dir.join(folder).is_dir() || dir.join(folder).join("applying").exists() {
            continue;
        }
        let file = |name: &str| read(&format!("{folder}/{name}"));
        let head = file("head-name").and_then(|h| h.strip_prefix("refs/heads/").map(Into::into));
        let onto = file("onto").unwrap_or_default();
        let step = match (file(step), file(total)) {
            (Some(n), Some(of)) => n.parse().ok().zip(of.parse().ok()),
            _ => None,
        };
        return Ok(Some(Operation {
            kind: OpKind::Rebase,
            head,
            other: name_commit(repo, &onto),
            step,
            message: None,
        }));
    }
    let head = read("HEAD").and_then(|h| h.strip_prefix("ref: refs/heads/").map(Into::into));
    if let Some(id) = read("MERGE_HEAD") {
        let message = read("MERGE_MSG").map(|m| strip_comments(&m));
        // "Merge branch 'feature'", "Merge remote-tracking branch 'origin/x'".
        let other = message
            .as_deref()
            .and_then(|m| m.lines().next())
            .and_then(|line| line.split('\'').nth(1))
            .map(Into::into)
            .unwrap_or_else(|| short(repo, id.lines().next().unwrap_or_default()));
        return Ok(Some(Operation {
            kind: OpKind::Merge,
            head,
            other,
            step: None,
            message,
        }));
    }
    for (file, kind) in [
        ("CHERRY_PICK_HEAD", OpKind::CherryPick),
        ("REVERT_HEAD", OpKind::Revert),
    ] {
        if let Some(id) = read(file) {
            return Ok(Some(Operation {
                kind,
                head,
                other: short(repo, &id),
                step: None,
                message: None,
            }));
        }
    }
    Ok(None)
}

/// A commit's short id.
fn short(repo: &Path, id: &str) -> String {
    git(repo, &["rev-parse", "--short", id], None)
        .map(|out| String::from_utf8_lossy(&out).trim().to_string())
        .unwrap_or_else(|_| id.chars().take(7).collect())
}

/// A branch at commit `id`, else its short id.
fn name_commit(repo: &Path, id: &str) -> String {
    let at = format!("--points-at={id}");
    let args = [
        "for-each-ref",
        &at,
        "--format=%(refname:short)",
        "refs/heads",
        "refs/remotes",
    ];
    git(repo, &args, None)
        .ok()
        .and_then(|out| {
            String::from_utf8_lossy(&out)
                .lines()
                .find(|l| !l.is_empty() && !l.ends_with("/HEAD"))
                .map(Into::into)
        })
        .unwrap_or_else(|| short(repo, id))
}

/// A prepared message without git's `#` lines, as `git commit` would keep it.
fn strip_comments(message: &str) -> String {
    let kept: Vec<&str> = message
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(str::trim_end)
        .collect();
    kept.join("\n").trim().to_string()
}

/// The files still marked as conflicted.
pub fn conflicted_files(repo: &Path) -> Result<Vec<String>> {
    let out = git(
        repo,
        &["diff", "--name-only", "-z", "--diff-filter=U"],
        None,
    )?;
    Ok(out
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect())
}

/// Never opens an editor: git keeps the message it prepared.
const NO_EDITOR: [(&str, &str); 1] = [("GIT_EDITOR", "true")];

/// Finishes the operation once every conflict is resolved. A merge commits
/// with `message`, or git's prepared message when it is empty; the others
/// run `git <command> --continue`. When git stops again on the next
/// commit's conflicts, this fails and says so.
pub fn continue_op(repo: &Path, kind: OpKind, message: &str) -> Result<()> {
    let left = conflicted_files(repo)?.len();
    if left > 0 {
        bail!("{} still conflicted: resolve them first", files(left));
    }
    let result = match kind {
        OpKind::Merge if !message.trim().is_empty() => {
            status::commit(repo, message, false).map(drop)
        }
        OpKind::Merge => git_with_env(
            repo,
            &["commit", "--no-edit", "--cleanup=strip"],
            None,
            &NO_EDITOR,
        )
        .map(drop),
        _ => git_with_env(repo, &[kind.command(), "--continue"], None, &NO_EDITOR).map(drop),
    };
    stopped_again(repo, result)
}

/// `git <command> --skip`: drops the commit that stopped and goes on with
/// the next. Its changes are lost.
pub fn skip_op(repo: &Path, kind: OpKind) -> Result<()> {
    if !kind.can_skip() {
        bail!("a merge cannot skip: abort it instead");
    }
    let result = git_with_env(repo, &[kind.command(), "--skip"], None, &NO_EDITOR).map(drop);
    stopped_again(repo, result)
}

/// When a step failed because git stopped on new conflicts, says that
/// instead of git's long message.
fn stopped_again(repo: &Path, result: Result<()>) -> Result<()> {
    let Err(err) = result else { return Ok(()) };
    let left = conflicted_files(repo).map(|f| f.len()).unwrap_or(0);
    if left > 0 {
        bail!(
            "git stopped again: {} conflicted in the next commit",
            files(left)
        );
    }
    Err(err)
}

fn files(n: usize) -> String {
    if n == 1 {
        "1 file is".into()
    } else {
        format!("{n} files are")
    }
}

/// `git <command> --abort`: puts the branch and the work folder back as
/// they were before the operation started.
pub fn abort_op(repo: &Path, kind: OpKind) -> Result<()> {
    // A merge abort refuses files whose saved timestamps are out of date
    // ("not uptodate"), even when their content is not. Read them again
    // first. This fails while files are conflicted, which is fine.
    let _ = git(repo, &["update-index", "-q", "--refresh"], None);
    git(repo, &[kind.command(), "--abort"], None).map(drop)
}

/// Resolves conflicted `paths` by taking one side whole, and stages them.
/// A file that side deleted is deleted.
pub fn take_side(repo: &Path, paths: &[String], side: GitSide) -> Result<()> {
    let (flag, stage) = match side {
        GitSide::Ours => ("--ours", "2"),
        GitSide::Theirs => ("--theirs", "3"),
    };
    for path in paths {
        let out = git(repo, &["ls-files", "-u", "-z", "--", path], None)?;
        // Each record: "<mode> <id> <stage>\t<path>".
        let has_side = out
            .split(|&b| b == 0)
            .filter_map(|r| r.split(|&b| b == b'\t').next())
            .any(|head| head.split(|&b| b == b' ').nth(2) == Some(stage.as_bytes()));
        if has_side {
            git(repo, &["checkout", flag, "--", path], None)?;
            git(repo, &["add", "--", path], None)?;
        } else {
            git(repo, &["rm", "-q", "-f", "--", path], None)?;
        }
    }
    Ok(())
}

/// Marks conflicted `paths` as resolved, as they are now: stages them.
pub fn mark_resolved(repo: &Path, paths: &[String]) -> Result<()> {
    status::stage(repo, paths)
}

/// The merge tool `git mergetool` would run (`merge.tool`), if one is set.
pub fn merge_tool(repo: &Path) -> Option<String> {
    let out = git(repo, &["config", "--get", "merge.tool"], None).ok()?;
    let name = String::from_utf8_lossy(&out).trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// `git mergetool --no-prompt <path>`: opens the merge tool and waits for it
/// to close. Git stages the file when the tool says it is resolved.
pub fn run_merge_tool(repo: &Path, path: &str) -> Result<()> {
    git_unlimited(repo, &["mergetool", "--no-prompt", "--", path], None, &[])
        .map(drop)
        .with_context(|| format!("the merge tool did not resolve {path}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::{FileState, status};

    fn run(repo: &Path, args: &[&str]) {
        git(repo, args, None).unwrap();
    }

    fn write(repo: &Path, name: &str, text: &str) {
        fs::write(repo.join(name), text).unwrap();
    }

    fn read(repo: &Path, name: &str) -> String {
        fs::read_to_string(repo.join(name)).unwrap()
    }

    /// A repo where `main` and `feature` both changed the line in f.txt.
    fn diverged() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        run(repo, &["init", "-q", "-b", "main"]);
        run(repo, &["config", "user.name", "Grit Test"]);
        run(repo, &["config", "user.email", "grit@example.com"]);
        run(repo, &["config", "commit.gpgsign", "false"]);
        run(repo, &["config", "core.autocrlf", "false"]);
        write(repo, "f.txt", "a\nbase\nc\n");
        write(repo, "gone.txt", "gone\n");
        run(repo, &["add", "."]);
        run(repo, &["commit", "-q", "-m", "base"]);
        run(repo, &["switch", "-q", "-c", "feature"]);
        write(repo, "f.txt", "a\nfeature\nc\n");
        write(repo, "gone.txt", "kept on feature\n");
        run(repo, &["commit", "-q", "-am", "feature change"]);
        run(repo, &["switch", "-q", "main"]);
        write(repo, "f.txt", "a\nmain\nc\n");
        run(repo, &["rm", "-q", "gone.txt"]);
        run(repo, &["commit", "-q", "-am", "main change"]);
        tmp
    }

    fn conflicted(repo: &Path) -> Vec<String> {
        let s = status(repo).unwrap();
        s.unstaged
            .iter()
            .filter(|e| e.state == FileState::Conflicted)
            .map(|e| e.path.clone())
            .collect()
    }

    #[test]
    fn merge_conflict_is_seen_resolved_and_committed_with_git_s_message() {
        let tmp = diverged();
        let repo = tmp.path();
        assert_eq!(operation_in_progress(repo).unwrap(), None);
        assert!(git(repo, &["merge", "--no-edit", "feature"], None).is_err());

        let op = operation_in_progress(repo).unwrap().unwrap();
        assert_eq!(op.kind, OpKind::Merge);
        assert_eq!(op.title(), "Merging feature into main");
        assert_eq!(op.side_names(), ("main".into(), "feature".into()));
        assert_eq!(op.message.as_deref(), Some("Merge branch 'feature'"));
        assert_eq!(op.git_side(true), GitSide::Ours);
        assert_eq!(conflicted(repo), ["f.txt", "gone.txt"]);

        // The diff shows the conflict markers against the last commit.
        let entry = status(repo).unwrap().unstaged[0].clone();
        let crate::diff::FileDiff::Text { lines, .. } =
            status::local_diff(repo, &entry, false).unwrap()
        else {
            panic!()
        };
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert!(texts.contains(&"<<<<<<< HEAD"), "{texts:?}");
        assert!(texts.contains(&"feature"), "{texts:?}");

        // Continue waits until nothing is conflicted.
        let err = continue_op(repo, OpKind::Merge, "").unwrap_err();
        assert!(
            err.to_string().contains("2 files are still conflicted"),
            "{err}"
        );

        take_side(repo, &["f.txt".into()], op.git_side(true)).unwrap();
        assert_eq!(read(repo, "f.txt"), "a\nmain\nc\n");
        // Mine deleted gone.txt, so taking mine deletes it.
        take_side(repo, &["gone.txt".into()], op.git_side(true)).unwrap();
        assert!(!repo.join("gone.txt").exists());
        assert!(conflicted(repo).is_empty());

        continue_op(repo, OpKind::Merge, "").unwrap();
        assert_eq!(operation_in_progress(repo).unwrap(), None);
        let parents = git(repo, &["rev-list", "--parents", "-1", "HEAD"], None).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&parents).split_whitespace().count(),
            3
        );
        assert_eq!(
            status::head_message(repo).unwrap(),
            "Merge branch 'feature'"
        );
    }

    #[test]
    fn merge_commits_with_an_edited_message_and_abort_undoes_a_merge() {
        let tmp = diverged();
        let repo = tmp.path();
        let before = git(repo, &["rev-parse", "HEAD"], None).unwrap();
        assert!(git(repo, &["merge", "--no-edit", "feature"], None).is_err());
        abort_op(repo, OpKind::Merge).unwrap();
        assert_eq!(operation_in_progress(repo).unwrap(), None);
        assert!(status(repo).unwrap().is_clean());
        assert_eq!(git(repo, &["rev-parse", "HEAD"], None).unwrap(), before);

        assert!(git(repo, &["merge", "--no-edit", "feature"], None).is_err());
        write(repo, "f.txt", "a\nboth\nc\n");
        mark_resolved(repo, &["f.txt".into(), "gone.txt".into()]).unwrap();
        continue_op(repo, OpKind::Merge, "Merge feature, keeping both").unwrap();
        assert_eq!(
            status::head_message(repo).unwrap(),
            "Merge feature, keeping both"
        );
        assert_eq!(read(repo, "f.txt"), "a\nboth\nc\n");
    }

    #[test]
    fn rebase_conflict_swaps_mine_and_theirs_and_continues_without_an_editor() {
        let tmp = diverged();
        let repo = tmp.path();
        run(repo, &["switch", "-q", "feature"]);
        assert!(git(repo, &["rebase", "main"], None).is_err());

        let op = operation_in_progress(repo).unwrap().unwrap();
        assert_eq!(op.kind, OpKind::Rebase);
        assert_eq!(op.head.as_deref(), Some("feature"));
        assert_eq!(op.other, "main");
        assert_eq!(op.step, Some((1, 1)));
        assert_eq!(op.title(), "Rebasing feature onto main (1 of 1)");
        assert_eq!(op.git_side(true), GitSide::Theirs);

        // Mine is the commit being rebased: feature's text.
        take_side(repo, &["f.txt".into()], op.git_side(true)).unwrap();
        assert_eq!(read(repo, "f.txt"), "a\nfeature\nc\n");
        take_side(repo, &["gone.txt".into()], op.git_side(true)).unwrap();
        assert_eq!(read(repo, "gone.txt"), "kept on feature\n");

        continue_op(repo, OpKind::Rebase, "").unwrap();
        assert_eq!(operation_in_progress(repo).unwrap(), None);
        let log = git(repo, &["log", "--format=%s", "main..feature"], None).unwrap();
        assert_eq!(String::from_utf8_lossy(&log).trim(), "feature change");
        let base = git(
            repo,
            &["merge-base", "--is-ancestor", "main", "feature"],
            None,
        );
        assert!(base.is_ok());
    }

    #[test]
    fn rebase_abort_puts_the_branch_back() {
        let tmp = diverged();
        let repo = tmp.path();
        run(repo, &["switch", "-q", "feature"]);
        let before = git(repo, &["rev-parse", "HEAD"], None).unwrap();
        assert!(git(repo, &["rebase", "main"], None).is_err());
        abort_op(repo, OpKind::Rebase).unwrap();
        assert_eq!(operation_in_progress(repo).unwrap(), None);
        assert_eq!(git(repo, &["rev-parse", "HEAD"], None).unwrap(), before);
        let head = git(repo, &["branch", "--show-current"], None).unwrap();
        assert_eq!(String::from_utf8_lossy(&head).trim(), "feature");
    }

    #[test]
    fn cherry_pick_and_revert_conflicts_are_seen_continued_and_skipped() {
        let tmp = diverged();
        let repo = tmp.path();
        assert!(git(repo, &["cherry-pick", "feature"], None).is_err());
        let op = operation_in_progress(repo).unwrap().unwrap();
        assert_eq!(op.kind, OpKind::CherryPick);
        assert!(op.title().starts_with("Cherry-picking "), "{}", op.title());
        assert!(op.title().ends_with(" onto main"), "{}", op.title());
        take_side(
            repo,
            &["f.txt".into(), "gone.txt".into()],
            op.git_side(false),
        )
        .unwrap();
        continue_op(repo, OpKind::CherryPick, "").unwrap();
        assert_eq!(operation_in_progress(repo).unwrap(), None);
        assert_eq!(status::head_message(repo).unwrap(), "feature change");

        // Reverting "main change" on top of that conflicts with the pick.
        assert!(git(repo, &["revert", "--no-edit", "HEAD~1"], None).is_err());
        let op = operation_in_progress(repo).unwrap().unwrap();
        assert_eq!(op.kind, OpKind::Revert);
        assert!(op.side_names().1.starts_with("revert of "));
        skip_op(repo, OpKind::Revert).unwrap();
        assert_eq!(operation_in_progress(repo).unwrap(), None);
        assert!(status(repo).unwrap().is_clean());
    }

    #[test]
    fn a_linked_worktree_reads_its_own_git_folder() {
        let tmp = diverged();
        let repo = tmp.path();
        let wt = tmp.path().join("wt");
        run(
            repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "other",
                wt.to_str().unwrap(),
                "main",
            ],
        );
        assert!(git(&wt, &["merge", "--no-edit", "feature"], None).is_err());
        let op = operation_in_progress(&wt).unwrap().unwrap();
        assert_eq!(op.title(), "Merging feature into other");
        // The main work folder has nothing in progress.
        assert_eq!(operation_in_progress(repo).unwrap(), None);
        abort_op(&wt, OpKind::Merge).unwrap();
        assert_eq!(operation_in_progress(&wt).unwrap(), None);
    }

    #[test]
    fn mine_is_head_except_in_a_rebase() {
        assert_eq!(git_side(None, true), GitSide::Ours);
        assert_eq!(git_side(Some(OpKind::Merge), false), GitSide::Theirs);
        assert_eq!(git_side(Some(OpKind::Rebase), true), GitSide::Theirs);
        assert_eq!(git_side(Some(OpKind::Rebase), false), GitSide::Ours);
        assert_eq!(
            strip_comments("Merge branch 'x'\n\n# Conflicts:\n#\tf.txt\n"),
            "Merge branch 'x'"
        );
    }
}
