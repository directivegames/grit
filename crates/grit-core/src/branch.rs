//! Writes on branches and tags: checking out, merging, cherry-picking,
//! reverting, resetting, and creating, pushing and deleting tags. All of it
//! calls the `git` CLI, so the user's hooks, config and credential helper
//! apply.

use std::path::Path;

use anyhow::{Result, bail};

use crate::remote::default_remote;
use crate::status::git;

/// `git switch <branch>`: checks out a local branch. Git refuses when
/// uncommitted changes would be overwritten, and says so.
pub fn checkout(repo: &Path, branch: &str) -> Result<()> {
    check_name(branch)?;
    git(repo, &["switch", branch], None).map(drop)
}

/// Checks out `remote/branch`. A local branch of the same name is checked
/// out if there is one; otherwise one is made that tracks the remote branch.
/// Returns the local branch's name.
pub fn checkout_remote(repo: &Path, remote: &str, branch: &str) -> Result<String> {
    check_name(remote)?;
    check_name(branch)?;
    if local_branch_exists(repo, branch) {
        git(repo, &["switch", branch], None)?;
    } else {
        let upstream = format!("{remote}/{branch}");
        git(
            repo,
            &["switch", "--create", branch, "--track", &upstream],
            None,
        )?;
    }
    Ok(branch.to_string())
}

/// `git merge --no-edit <rev>` into the checked-out branch. On a conflict
/// git stops with the conflicted files in the work folder and this fails
/// with git's message.
pub fn merge(repo: &Path, rev: &str) -> Result<()> {
    check_name(rev)?;
    git(repo, &["merge", "--no-edit", rev], None).map(drop)
}

/// Makes tag `name` on commit `target`. With a message it is an annotated
/// tag, without one a lightweight tag.
pub fn create_tag(repo: &Path, name: &str, target: &str, message: &str) -> Result<()> {
    check_name(name)?;
    let name = name.trim();
    if name.is_empty() {
        bail!("the tag needs a name");
    }
    if message.trim().is_empty() {
        git(repo, &["tag", name, target], None).map(drop)
    } else {
        let args = ["tag", "--annotate", "--file=-", name, target];
        git(repo, &args, Some(message.as_bytes())).map(drop)
    }
}

/// Makes branch `name` at `start` (a branch, tag or commit), and switches to
/// it when `checkout` is set.
pub fn create_branch(repo: &Path, name: &str, start: &str, checkout: bool) -> Result<()> {
    check_name(name)?;
    check_name(start)?;
    let args: &[&str] = if checkout {
        &["switch", "--create", name, start]
    } else {
        &["branch", name, start]
    };
    git(repo, args, None).map(drop)
}

/// `git branch -m <old> <new>`. Renaming the checked-out branch is fine.
pub fn rename_branch(repo: &Path, old: &str, new: &str) -> Result<()> {
    check_name(old)?;
    check_name(new)?;
    git(repo, &["branch", "--move", old, new], None).map(drop)
}

/// Whether deleting local branch `name` loses no commits: they are on the
/// checked-out branch, or on the branch's upstream.
pub fn is_merged(repo: &Path, name: &str) -> Result<bool> {
    check_name(name)?;
    let on = |target: &str| git(repo, &["merge-base", "--is-ancestor", name, target], None).is_ok();
    Ok(on("HEAD") || on(&format!("{name}@{{upstream}}")))
}

/// Deletes local branch `name`, merged or not: the caller asks first.
pub fn delete_branch(repo: &Path, name: &str) -> Result<()> {
    check_name(name)?;
    git(repo, &["branch", "--delete", "--force", name], None).map(drop)
}

/// Pushes local branch `name` to `remote` and makes the remote branch its
/// upstream: `git push --set-upstream <remote> <name>`.
pub fn push_branch(repo: &Path, remote: &str, name: &str) -> Result<()> {
    check_name(remote)?;
    check_name(name)?;
    git(
        repo,
        &[
            "push",
            "--set-upstream",
            remote,
            &format!("refs/heads/{name}:refs/heads/{name}"),
        ],
        None,
    )
    .map(drop)
}

/// Deletes branch `name` on `remote`: `git push <remote> --delete <name>`.
pub fn delete_remote_branch(repo: &Path, remote: &str, name: &str) -> Result<()> {
    check_name(remote)?;
    check_name(name)?;
    git(
        repo,
        &["push", "--delete", remote, &format!("refs/heads/{name}")],
        None,
    )
    .map(drop)
}

/// `git tag --delete <name>`: deletes the tag here, not on any remote.
pub fn delete_tag(repo: &Path, name: &str) -> Result<()> {
    check_name(name)?;
    git(repo, &["tag", "--delete", name], None).map(drop)
}

/// Pushes tag `name` to the repo's remote.
pub fn push_tag(repo: &Path, name: &str) -> Result<()> {
    check_name(name)?;
    let remote = remote_or_fail(repo)?;
    git(repo, &["push", &remote, &format!("refs/tags/{name}")], None).map(drop)
}

/// Deletes tag `name` on the repo's remote.
pub fn delete_remote_tag(repo: &Path, name: &str) -> Result<()> {
    check_name(name)?;
    let remote = remote_or_fail(repo)?;
    git(
        repo,
        &["push", "--delete", &remote, &format!("refs/tags/{name}")],
        None,
    )
    .map(drop)
}

/// How far `git reset` goes: the branch only, the branch and the index, or
/// the branch, the index and the work folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

impl ResetMode {
    /// The name Fork and git use: Soft, Mixed or Hard.
    pub fn name(self) -> &'static str {
        match self {
            ResetMode::Soft => "Soft",
            ResetMode::Mixed => "Mixed",
            ResetMode::Hard => "Hard",
        }
    }

    fn flag(self) -> &'static str {
        match self {
            ResetMode::Soft => "--soft",
            ResetMode::Mixed => "--mixed",
            ResetMode::Hard => "--hard",
        }
    }
}

/// Applies `commit` on top of the checked-out branch: `git cherry-pick`.
/// A merge commit is picked against its first parent (`-m 1`). A commit
/// that is already there is refused, since picking it again does nothing.
/// On a conflict git stops with the cherry-pick in progress and this fails
/// with git's message.
pub fn cherry_pick(repo: &Path, commit: &str) -> Result<()> {
    check_name(commit)?;
    if is_ancestor(repo, commit, "HEAD") {
        bail!("{} is already on the checked-out branch", short(commit));
    }
    let mut args = vec!["cherry-pick"];
    if is_merge(repo, commit)? {
        args.extend(["-m", "1"]);
    }
    args.push(commit);
    git(repo, &args, None).map(drop)
}

/// Makes a new commit that undoes `commit`: `git revert --no-edit`. A merge
/// commit is reverted against its first parent (`-m 1`). On a conflict git
/// stops with the revert in progress and this fails with git's message.
pub fn revert(repo: &Path, commit: &str) -> Result<()> {
    check_name(commit)?;
    let mut args = vec!["revert", "--no-edit"];
    if is_merge(repo, commit)? {
        args.extend(["-m", "1"]);
    }
    args.push(commit);
    git(repo, &args, None).map(drop)
}

/// Moves the checked-out branch (or a detached HEAD) to `commit`:
/// `git reset --soft|--mixed|--hard`.
pub fn reset(repo: &Path, commit: &str, mode: ResetMode) -> Result<()> {
    check_name(commit)?;
    git(repo, &["reset", mode.flag(), commit], None).map(drop)
}

/// How many commits on HEAD are not on `commit`: the ones the branch no
/// longer has after a reset to `commit`.
pub fn commits_after(repo: &Path, commit: &str) -> Result<usize> {
    check_name(commit)?;
    let range = format!("{commit}..HEAD");
    let out = git(repo, &["rev-list", "--count", &range], None)?;
    Ok(String::from_utf8_lossy(&out).trim().parse()?)
}

/// Checks out `commit` itself, with no branch: `git switch --detach`. Git
/// refuses when uncommitted changes would be overwritten, and says so.
pub fn checkout_detached(repo: &Path, commit: &str) -> Result<()> {
    check_name(commit)?;
    git(repo, &["switch", "--detach", commit], None).map(drop)
}

/// Whether `commit` has more than one parent.
pub fn is_merge(repo: &Path, commit: &str) -> Result<bool> {
    check_name(commit)?;
    let out = git(repo, &["rev-list", "--parents", "-n", "1", commit], None)?;
    Ok(String::from_utf8_lossy(&out).split_whitespace().count() > 2)
}

fn is_ancestor(repo: &Path, commit: &str, of: &str) -> bool {
    git(repo, &["merge-base", "--is-ancestor", commit, of], None).is_ok()
}

fn short(commit: &str) -> &str {
    commit.get(..8).unwrap_or(commit)
}

/// The remote tags are pushed to, as for `git push`.
pub fn tag_remote(repo: &Path) -> Option<String> {
    default_remote(repo)
}

fn remote_or_fail(repo: &Path) -> Result<String> {
    match default_remote(repo) {
        Some(remote) => Ok(remote),
        None => bail!("this repo has no remote"),
    }
}

fn local_branch_exists(repo: &Path, branch: &str) -> bool {
    let full = format!("refs/heads/{branch}");
    git(repo, &["rev-parse", "--verify", "--quiet", &full], None).is_ok()
}

/// Names come from the refs list or the user. One starting with `-` would
/// be read as an option, and git never allows one, so refuse it here.
fn check_name(name: &str) -> Result<()> {
    if name.starts_with('-') {
        bail!("{name} is not a valid name");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn repo_with_branches() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        git(repo, &["init", "-q", "-b", "main"], None).unwrap();
        git(repo, &["config", "user.name", "Grit Test"], None).unwrap();
        git(repo, &["config", "user.email", "grit@example.com"], None).unwrap();
        git(repo, &["config", "commit.gpgsign", "false"], None).unwrap();
        git(repo, &["config", "tag.gpgsign", "false"], None).unwrap();
        fs::write(repo.join("a.txt"), "a\n").unwrap();
        git(repo, &["add", "-A"], None).unwrap();
        git(repo, &["commit", "-q", "-m", "first"], None).unwrap();
        git(repo, &["branch", "feature"], None).unwrap();
        tmp
    }

    fn head_branch(repo: &Path) -> String {
        let out = git(repo, &["symbolic-ref", "--short", "HEAD"], None).unwrap();
        String::from_utf8_lossy(&out).trim().to_string()
    }

    #[test]
    fn checkout_then_merge_a_branch() {
        let tmp = repo_with_branches();
        let repo = tmp.path();

        checkout(repo, "feature").unwrap();
        assert_eq!(head_branch(repo), "feature");
        fs::write(repo.join("b.txt"), "b\n").unwrap();
        git(repo, &["add", "-A"], None).unwrap();
        git(repo, &["commit", "-q", "-m", "on feature"], None).unwrap();

        checkout(repo, "main").unwrap();
        assert!(!repo.join("b.txt").exists());
        merge(repo, "feature").unwrap();
        assert!(repo.join("b.txt").exists());

        let err = checkout(repo, "no-such-branch").unwrap_err().to_string();
        assert!(err.contains("git switch failed"), "{err}");
        assert!(checkout(repo, "--orphan").is_err());
    }

    #[test]
    fn checkout_a_remote_branch_makes_a_tracking_branch() {
        let tmp = repo_with_branches();
        let origin = tmp.path();
        let clone_dir = tempfile::tempdir().unwrap();
        let clone = clone_dir.path().join("clone");
        git(origin, &["clone", "-q", ".", clone.to_str().unwrap()], None).unwrap();

        assert_eq!(
            checkout_remote(&clone, "origin", "feature").unwrap(),
            "feature"
        );
        assert_eq!(head_branch(&clone), "feature");
        let up = git(&clone, &["rev-parse", "--abbrev-ref", "@{upstream}"], None).unwrap();
        assert_eq!(String::from_utf8_lossy(&up).trim(), "origin/feature");

        // The local branch exists now: checking out the remote one again uses it.
        checkout(&clone, "main").unwrap();
        checkout_remote(&clone, "origin", "feature").unwrap();
        assert_eq!(head_branch(&clone), "feature");
    }

    fn branches(repo: &Path, args: &[&str]) -> Vec<String> {
        let mut all = vec!["branch", "--format=%(refname:short)"];
        all.extend(args);
        let out = git(repo, &all, None).unwrap();
        String::from_utf8_lossy(&out)
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn create_rename_and_delete_branches() {
        let tmp = repo_with_branches();
        let repo = tmp.path();

        create_branch(repo, "topic", "main", false).unwrap();
        assert_eq!(head_branch(repo), "main");
        create_branch(repo, "work", "feature", true).unwrap();
        assert_eq!(head_branch(repo), "work");
        assert!(
            create_branch(repo, "topic", "main", false).is_err(),
            "already there"
        );
        assert!(create_branch(repo, "-x", "main", false).is_err());

        rename_branch(repo, "work", "work2").unwrap();
        assert_eq!(head_branch(repo), "work2");
        assert_eq!(branches(repo, &[]), ["feature", "main", "topic", "work2"]);

        // A commit only on topic: not merged until main has it.
        checkout(repo, "topic").unwrap();
        fs::write(repo.join("t.txt"), "t\n").unwrap();
        git(repo, &["add", "-A"], None).unwrap();
        git(repo, &["commit", "-q", "-m", "topic"], None).unwrap();
        checkout(repo, "main").unwrap();
        assert!(is_merged(repo, "feature").unwrap());
        assert!(!is_merged(repo, "topic").unwrap());

        delete_branch(repo, "topic").unwrap();
        delete_branch(repo, "feature").unwrap();
        assert_eq!(branches(repo, &[]), ["main", "work2"]);
        assert!(delete_branch(repo, "main").is_err(), "checked out");
    }

    #[test]
    fn push_a_branch_then_delete_it_on_the_remote() {
        let tmp = repo_with_branches();
        let repo = tmp.path();
        let remote_dir = tempfile::tempdir().unwrap();
        let bare = remote_dir.path().join("origin.git");
        git(
            repo,
            &["init", "-q", "--bare", bare.to_str().unwrap()],
            None,
        )
        .unwrap();
        git(
            repo,
            &["remote", "add", "origin", bare.to_str().unwrap()],
            None,
        )
        .unwrap();

        push_branch(repo, "origin", "feature").unwrap();
        let up = git(
            repo,
            &["rev-parse", "--abbrev-ref", "feature@{upstream}"],
            None,
        )
        .unwrap();
        assert_eq!(String::from_utf8_lossy(&up).trim(), "origin/feature");
        assert_eq!(branches(&bare, &[]), ["feature"]);

        delete_remote_branch(repo, "origin", "feature").unwrap();
        assert!(branches(&bare, &[]).is_empty());
    }

    #[test]
    fn create_and_delete_tags() {
        let tmp = repo_with_branches();
        let repo = tmp.path();
        let tags = || {
            let out = git(repo, &["tag", "--list"], None).unwrap();
            String::from_utf8_lossy(&out)
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };

        create_tag(repo, "v1", "HEAD", "").unwrap();
        create_tag(repo, "v2", "HEAD", "Release two\n").unwrap();
        assert_eq!(tags(), ["v1", "v2"]);
        let kind = git(repo, &["cat-file", "-t", "v2"], None).unwrap();
        assert_eq!(String::from_utf8_lossy(&kind).trim(), "tag", "annotated");
        assert!(create_tag(repo, "v1", "HEAD", "").is_err(), "already there");
        assert!(create_tag(repo, " ", "HEAD", "").is_err());

        delete_tag(repo, "v1").unwrap();
        assert_eq!(tags(), ["v2"]);

        let err = push_tag(repo, "v2").unwrap_err().to_string();
        assert!(err.contains("no remote"), "{err}");
    }

    fn commit_file(repo: &Path, file: &str, text: &str, message: &str) -> String {
        fs::write(repo.join(file), text).unwrap();
        git(repo, &["add", "-A"], None).unwrap();
        git(repo, &["commit", "-q", "-m", message], None).unwrap();
        rev(repo, "HEAD")
    }

    fn rev(repo: &Path, name: &str) -> String {
        let out = git(repo, &["rev-parse", name], None).unwrap();
        String::from_utf8_lossy(&out).trim().to_string()
    }

    #[test]
    fn cherry_pick_brings_a_commit_over_and_refuses_one_already_there() {
        let tmp = repo_with_branches();
        let repo = tmp.path();
        checkout(repo, "feature").unwrap();
        let picked = commit_file(repo, "b.txt", "b\n", "add b");
        checkout(repo, "main").unwrap();
        // Give main its own commit. Picked onto the same parent within the
        // same second, git would make a commit identical to `picked`.
        commit_file(repo, "c.txt", "c\n", "add c");

        cherry_pick(repo, &picked).unwrap();
        assert!(repo.join("b.txt").exists());
        assert_eq!(head_branch(repo), "main");
        assert_ne!(rev(repo, "HEAD"), picked, "a new commit");

        let first = rev(repo, "HEAD~1");
        let err = cherry_pick(repo, &first).unwrap_err().to_string();
        assert!(err.contains("already on the checked-out branch"), "{err}");
        assert!(cherry_pick(repo, "--abort").is_err());
    }

    #[test]
    fn cherry_pick_stops_on_a_conflict_and_leaves_it_in_progress() {
        let tmp = repo_with_branches();
        let repo = tmp.path();
        checkout(repo, "feature").unwrap();
        let theirs = commit_file(repo, "a.txt", "feature\n", "feature a");
        checkout(repo, "main").unwrap();
        commit_file(repo, "a.txt", "main\n", "main a");

        let err = format!("{:#}", cherry_pick(repo, &theirs).unwrap_err());
        assert!(err.contains("git cherry-pick failed"), "{err}");
        assert!(repo.join(".git/CHERRY_PICK_HEAD").exists());
    }

    #[test]
    fn revert_undoes_a_commit_and_a_merge_against_its_first_parent() {
        let tmp = repo_with_branches();
        let repo = tmp.path();
        let added = commit_file(repo, "c.txt", "c\n", "add c");
        revert(repo, &added).unwrap();
        assert!(!repo.join("c.txt").exists());
        assert!(!is_merge(repo, &added).unwrap());

        checkout(repo, "feature").unwrap();
        commit_file(repo, "f.txt", "f\n", "add f");
        checkout(repo, "main").unwrap();
        git(
            repo,
            &["merge", "-q", "--no-ff", "--no-edit", "feature"],
            None,
        )
        .unwrap();
        let merge_commit = rev(repo, "HEAD");
        assert!(is_merge(repo, &merge_commit).unwrap());
        assert!(repo.join("f.txt").exists());

        revert(repo, &merge_commit).unwrap();
        assert!(!repo.join("f.txt").exists());
    }

    #[test]
    fn reset_soft_mixed_and_hard_keep_what_they_say() {
        let tmp = repo_with_branches();
        let repo = tmp.path();
        let first = rev(repo, "HEAD");
        commit_file(repo, "b.txt", "b\n", "add b");
        commit_file(repo, "c.txt", "c\n", "add c");
        assert_eq!(commits_after(repo, &first).unwrap(), 2);
        let staged = || {
            let out = git(repo, &["diff", "--cached", "--name-only"], None).unwrap();
            String::from_utf8_lossy(&out).trim().to_string()
        };

        reset(repo, &first, ResetMode::Soft).unwrap();
        assert_eq!(rev(repo, "main"), first);
        assert_eq!(staged(), "b.txt\nc.txt", "soft keeps the changes staged");
        git(repo, &["commit", "-q", "-m", "b and c"], None).unwrap();

        reset(repo, &first, ResetMode::Mixed).unwrap();
        assert_eq!(staged(), "", "mixed unstages them");
        assert!(repo.join("b.txt").exists(), "but keeps the files");
        git(repo, &["add", "-A"], None).unwrap();
        git(repo, &["commit", "-q", "-m", "b and c"], None).unwrap();

        fs::write(repo.join("a.txt"), "changed\n").unwrap();
        reset(repo, &first, ResetMode::Hard).unwrap();
        assert!(!repo.join("b.txt").exists());
        let a = fs::read_to_string(repo.join("a.txt")).unwrap();
        assert_eq!(a.trim_end(), "a", "hard drops the uncommitted change");
        assert_eq!(head_branch(repo), "main");
    }

    #[test]
    fn history_marks_the_commits_on_heads_first_parent_line() {
        let tmp = repo_with_branches();
        let repo = tmp.path();
        checkout(repo, "feature").unwrap();
        let side = commit_file(repo, "f.txt", "f\n", "on feature\n\nMore words.");
        checkout(repo, "main").unwrap();
        commit_file(repo, "b.txt", "b\n", "on main");
        git(
            repo,
            &["merge", "-q", "--no-ff", "--no-edit", "feature"],
            None,
        )
        .unwrap();
        checkout(repo, "feature").unwrap();
        let later = commit_file(repo, "g.txt", "g\n", "later on feature");
        checkout(repo, "main").unwrap();

        let mut rows = Vec::new();
        crate::repo::history(repo, &crate::repo::Scope::All, 100, 100, |chunk| {
            rows.extend(chunk);
            true
        })
        .unwrap();
        let row = |id: &str| {
            let id = gix::ObjectId::from_hex(id.as_bytes()).unwrap();
            rows.iter().find(|r| r.id == id).unwrap()
        };
        let on_line = |id: &str| row(id).on_head_line;
        assert!(on_line(&rev(repo, "HEAD")));
        assert!(on_line(&rev(repo, "HEAD~1")));
        assert!(on_line(&rev(repo, "HEAD~2")));
        assert!(
            !on_line(&side),
            "merged in, but not on the first-parent line"
        );
        assert!(!on_line(&later));

        let message = crate::repo::commit_message(repo, row(&side).id).unwrap();
        assert_eq!(message.trim_end(), "on feature\n\nMore words.");
    }

    #[test]
    fn checkout_detached_leaves_no_branch_checked_out() {
        let tmp = repo_with_branches();
        let repo = tmp.path();
        let first = rev(repo, "HEAD");
        commit_file(repo, "b.txt", "b\n", "add b");

        checkout_detached(repo, &first).unwrap();
        assert!(git(repo, &["symbolic-ref", "-q", "HEAD"], None).is_err());
        assert_eq!(rev(repo, "HEAD"), first);
        assert!(!repo.join("b.txt").exists());
    }
}
