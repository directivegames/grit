//! Writes on linked worktrees: adding, removing, locking and pruning them.
//! All of it calls the `git` CLI, so the user's hooks and config apply.
//! Reading the list is in [`crate::repo::worktrees`].

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::status::git;

/// The branch a new worktree checks out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checkout {
    /// A branch that exists. A name that is only a remote branch, such as
    /// `feature` for `origin/feature`, gets a local branch that tracks it,
    /// as `git worktree add` does.
    Branch(String),
    /// A new branch, starting at `from` (a branch, tag or commit).
    NewBranch { name: String, from: String },
}

/// `git worktree add`: makes `folder` a new work folder of `repo` with
/// `checkout` checked out. The folder must not exist or must be empty.
pub fn add(repo: &Path, folder: &Path, checkout: &Checkout) -> Result<()> {
    let folder_arg = folder.to_string_lossy();
    match checkout {
        Checkout::Branch(branch) => {
            let branch = branch.trim();
            if branch.is_empty() {
                bail!("the branch name is empty");
            }
            git(repo, &["worktree", "add", &folder_arg, branch], None)
        }
        Checkout::NewBranch { name, from } => {
            let name = name.trim();
            if name.is_empty() {
                bail!("the branch name is empty");
            }
            git(
                repo,
                &["worktree", "add", "-b", name, &folder_arg, from.trim()],
                None,
            )
        }
    }
    .with_context(|| format!("cannot add a worktree at {}", folder.display()))?;
    Ok(())
}

/// Where a new worktree for `branch` goes when the user does not say: a
/// folder beside the repo's, named after both, such as `grit-feature-x` for
/// branch `feature/x` of `grit`. A number is added when that folder exists.
pub fn default_folder(repo: &Path, branch: &str) -> PathBuf {
    let parent = repo.parent().unwrap_or(repo);
    let repo_name = repo
        .file_name()
        .map_or_else(|| "repo".to_string(), |n| n.to_string_lossy().into_owned());
    let branch: String = branch
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_whitespace() => '-',
            c => c,
        })
        .collect();
    let base = if branch.is_empty() {
        format!("{repo_name}-worktree")
    } else {
        format!("{repo_name}-{branch}")
    };
    let mut folder = parent.join(&base);
    let mut n = 2;
    while folder.exists() {
        folder = parent.join(format!("{base}-{n}"));
        n += 1;
    }
    folder
}

/// `git worktree remove`: deletes the worktree's folder and git's record of
/// it. The branch stays. `force` also deletes local changes and untracked
/// files in it; without it git refuses when there are any. A locked
/// worktree must be unlocked first.
pub fn remove(repo: &Path, folder: &Path, force: bool) -> Result<()> {
    let folder_arg = folder.to_string_lossy();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&folder_arg);
    git(repo, &args, None)
        .with_context(|| format!("cannot remove the worktree {}", folder.display()))?;
    Ok(())
}

/// `git worktree lock`: keeps git from pruning the worktree, such as one on
/// a drive that is not always there, and from removing it.
pub fn lock(repo: &Path, folder: &Path) -> Result<()> {
    git(repo, &["worktree", "lock", &folder.to_string_lossy()], None)
        .with_context(|| format!("cannot lock the worktree {}", folder.display()))?;
    Ok(())
}

/// `git worktree unlock`.
pub fn unlock(repo: &Path, folder: &Path) -> Result<()> {
    git(
        repo,
        &["worktree", "unlock", &folder.to_string_lossy()],
        None,
    )
    .with_context(|| format!("cannot unlock the worktree {}", folder.display()))?;
    Ok(())
}

/// `git worktree prune`: forgets the worktrees whose folders are gone,
/// unless they are locked. Returns how many it forgot.
pub fn prune(repo: &Path) -> Result<usize> {
    let gone = |list: &[crate::repo::Worktree]| list.iter().filter(|w| w.missing).count();
    let before = gone(&crate::repo::worktrees(repo)?);
    git(repo, &["worktree", "prune"], None)
        .with_context(|| format!("cannot prune the worktrees of {}", repo.display()))?;
    let after = gone(&crate::repo::worktrees(repo)?);
    Ok(before.saturating_sub(after))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::worktrees;
    use std::fs;

    fn sh(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A temp folder holding `repo`, with one commit on `main` and a
    /// branch `feature`.
    fn repo() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = crate::scan::normalize(&tmp.path().join("repo"));
        fs::create_dir_all(&dir).unwrap();
        sh(&dir, &["init", "-q", "-b", "main"]);
        sh(&dir, &["config", "user.name", "T"]);
        sh(&dir, &["config", "user.email", "t@x"]);
        sh(&dir, &["config", "commit.gpgsign", "false"]);
        fs::write(dir.join("a.txt"), "1\n").unwrap();
        sh(&dir, &["add", "."]);
        sh(&dir, &["commit", "-qm", "one"]);
        sh(&dir, &["branch", "feature"]);
        let dir = crate::scan::normalize(&dir);
        (tmp, dir)
    }

    fn linked(repo: &Path) -> Vec<crate::repo::Worktree> {
        worktrees(repo)
            .unwrap()
            .into_iter()
            .filter(|w| !w.is_main)
            .collect()
    }

    #[test]
    fn add_checks_out_an_existing_branch_or_a_new_one() {
        let (_tmp, repo) = repo();
        let one = default_folder(&repo, "feature");
        add(&repo, &one, &Checkout::Branch("feature".into())).unwrap();
        let two = default_folder(&repo, "fix/typo");
        assert!(two.ends_with("repo-fix-typo"), "{}", two.display());
        add(
            &repo,
            &two,
            &Checkout::NewBranch {
                name: "fix/typo".into(),
                from: "main".into(),
            },
        )
        .unwrap();
        let list = linked(&repo);
        let branches: Vec<_> = list.iter().map(|w| w.branch.as_deref()).collect();
        assert_eq!(branches, [Some("feature"), Some("fix/typo")]);
        assert!(one.join("a.txt").is_file());
    }

    #[test]
    fn add_fails_for_a_branch_checked_out_elsewhere() {
        let (_tmp, repo) = repo();
        let folder = default_folder(&repo, "main");
        let err = add(&repo, &folder, &Checkout::Branch("main".into())).unwrap_err();
        assert!(format!("{err:#}").contains("main"), "{err:#}");
        assert!(linked(&repo).is_empty());
    }

    #[test]
    fn default_folder_skips_folders_that_exist() {
        let (_tmp, repo) = repo();
        let first = default_folder(&repo, "feature");
        fs::create_dir_all(&first).unwrap();
        let second = default_folder(&repo, "feature");
        assert!(second.ends_with("repo-feature-2"), "{}", second.display());
    }

    #[test]
    fn remove_refuses_local_changes_unless_forced() {
        let (_tmp, repo) = repo();
        let folder = default_folder(&repo, "feature");
        add(&repo, &folder, &Checkout::Branch("feature".into())).unwrap();
        fs::write(folder.join("new.txt"), "x").unwrap();
        assert!(remove(&repo, &folder, false).is_err());
        assert!(folder.is_dir());
        remove(&repo, &folder, true).unwrap();
        assert!(!folder.exists());
        assert!(linked(&repo).is_empty());
        // The branch stays.
        sh(&repo, &["rev-parse", "--verify", "refs/heads/feature"]);
    }

    #[test]
    fn lock_shows_in_the_list_and_stops_remove_until_unlocked() {
        let (_tmp, repo) = repo();
        let folder = default_folder(&repo, "feature");
        add(&repo, &folder, &Checkout::Branch("feature".into())).unwrap();
        lock(&repo, &folder).unwrap();
        assert!(linked(&repo)[0].locked);
        assert!(remove(&repo, &folder, false).is_err());
        unlock(&repo, &folder).unwrap();
        assert!(!linked(&repo)[0].locked);
        remove(&repo, &folder, false).unwrap();
    }

    #[test]
    fn prune_forgets_worktrees_whose_folders_are_gone() {
        let (_tmp, repo) = repo();
        let folder = default_folder(&repo, "feature");
        add(&repo, &folder, &Checkout::Branch("feature".into())).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        assert!(linked(&repo)[0].missing);
        assert_eq!(prune(&repo).unwrap(), 1);
        assert!(linked(&repo).is_empty());
    }
}
