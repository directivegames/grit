//! Writes on branches and tags: checking out, merging, and creating,
//! pushing and deleting tags. All of it calls the `git` CLI, so the user's
//! hooks, config and credential helper apply.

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
}
