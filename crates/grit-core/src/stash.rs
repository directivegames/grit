//! Writes on stashes: stashing the local changes, and applying, popping,
//! dropping or branching from a stash. All of it calls the `git` CLI, so the
//! user's hooks, filters and config apply.
//!
//! A stash is named by its place in the list and its commit. git only takes
//! `stash@{n}`, and the list shifts when a stash is pushed or dropped
//! elsewhere, so each write first checks that `stash@{n}` is still the stash
//! the user picked.

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use gix::ObjectId;

use crate::status::{git, git_with_env};

/// `git stash push`: puts the local changes away and leaves the work folder
/// at HEAD. `untracked` takes untracked files too (`-u`). An empty message
/// lets git name the stash after the commit. Fails when there is nothing to
/// stash; git itself reports that as a success.
pub fn stash_push(repo: &Path, message: &str, untracked: bool) -> Result<()> {
    let before = top(repo);
    let mut args = vec!["stash", "push"];
    if untracked {
        args.push("--include-untracked");
    }
    let message = message.trim();
    if !message.is_empty() {
        args.extend(["--message", message]);
    }
    git(repo, &args, None)?;
    if top(repo) == before {
        bail!("there are no local changes to stash");
    }
    Ok(())
}

/// `git stash push -- <paths>`: stashes only the changes to `paths`, staged
/// and not, and leaves the other local changes as they are. Untracked files
/// among `paths` are taken too. Paths are matched as they are, so a name with
/// `*` or `[` stashes only that file. A renamed file needs its old and new
/// paths. Fails when none of them has a change.
///
/// git refuses a path that is in neither the index nor the work folder, such
/// as a file whose deletion is staged or the old path of a staged rename, and
/// with untracked files it does so after saving the stash. Those paths are
/// unstaged first, so the stash holds their deletion as not staged.
pub fn stash_push_paths(repo: &Path, message: &str, paths: &[String]) -> Result<()> {
    if paths.is_empty() {
        bail!("no files are picked to stash");
    }
    let literal = [("GIT_LITERAL_PATHSPECS", "1")];
    let missing: Vec<&str> = paths
        .iter()
        .filter(|p| repo.join(p).symlink_metadata().is_err())
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        let mut args = vec!["ls-files", "-z", "--cached", "--"];
        args.extend(&missing);
        let out = git_with_env(repo, &args, None, &literal)?;
        let indexed: Vec<&[u8]> = out.split(|&b| b == 0).collect();
        let gone: Vec<&str> = missing
            .into_iter()
            .filter(|p| !indexed.contains(&p.as_bytes()))
            .collect();
        if !gone.is_empty() && crate::status::has_head(repo) {
            let mut args = vec!["restore", "--staged", "--"];
            args.extend(&gone);
            git_with_env(repo, &args, None, &literal)?;
        }
    }
    let before = top(repo);
    let mut args = vec!["stash", "push", "--include-untracked"];
    let message = message.trim();
    if !message.is_empty() {
        args.extend(["--message", message]);
    }
    // Long path lists go through stdin so the command line never gets too long.
    args.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
    let list = paths.join("\0");
    git_with_env(repo, &args, Some(list.as_bytes()), &literal)?;
    if top(repo) == before {
        bail!("the picked files have no changes to stash");
    }
    trim_top(repo, paths)
        .context("the picked files were stashed, but the stash also holds the other staged changes")
}

/// git puts the whole index into a stash of some paths, so the stash would
/// also hold staged changes that were not picked and that stay in the work
/// folder. Applying it later would bring those back again. This swaps the
/// newest stash for one holding only `paths`: its commits are rebuilt from
/// the commit it was made on plus `paths` as git saved them. Untracked files
/// are kept, as git took only the picked ones.
fn trim_top(repo: &Path, paths: &[String]) -> Result<()> {
    let hex = |out: Vec<u8>| String::from_utf8_lossy(&out).trim().to_string();
    let rev = |spec: &str| -> Result<String> {
        git(repo, &["rev-parse", "--verify", "--quiet", spec], None).map(hex)
    };
    let stash = rev("refs/stash")?;
    let base = rev(&format!("{stash}^1"))?;
    let old_index = rev(&format!("{stash}^2"))?;
    let untracked = rev(&format!("{stash}^3")).ok();
    let subject = |id: &str| git(repo, &["log", "-1", "--format=%s", id], None).map(hex);

    let index_tree = narrow(repo, &base, &old_index, paths)?;
    let index = git(
        repo,
        &[
            "commit-tree",
            &index_tree,
            "-p",
            &base,
            "-m",
            &subject(&old_index)?,
        ],
        None,
    )
    .map(hex)?;
    let work_tree = narrow(repo, &base, &stash, paths)?;
    let message = subject(&stash)?;
    let mut args = vec!["commit-tree", &work_tree, "-p", &base, "-p", &index];
    if let Some(untracked) = &untracked {
        args.extend(["-p", untracked]);
    }
    args.extend(["-m", &message]);
    let trimmed = git(repo, &args, None).map(hex)?;

    // Store the new stash before dropping the old one, so a failure never
    // loses the work.
    git(repo, &["stash", "store", "-m", &message, &trimmed], None)?;
    if rev("stash@{1}")? != stash {
        bail!("the stash list changed while stashing");
    }
    git(repo, &["stash", "drop", "-q", "stash@{1}"], None).map(drop)
}

/// The tree of commit `base` with `paths` set as they are in commit `from`:
/// added or changed when `from` has them, deleted when it does not. Built in
/// an index file of its own, so the real index is not touched.
fn narrow(repo: &Path, base: &str, from: &str, paths: &[String]) -> Result<String> {
    let index = git(repo, &["rev-parse", "--git-path", "grit-stash-index"], None)?;
    let index = repo.join(String::from_utf8_lossy(&index).trim());
    let _ = std::fs::remove_file(&index);
    let index_str = index.to_string_lossy().to_string();
    let env = [("GIT_INDEX_FILE", index_str.as_str())];
    let result = (|| {
        git_with_env(repo, &["read-tree", base], None, &env)?;
        // Every entry of `from` whose path was picked. A picked path that
        // `from` lacks is deleted, with mode 0.
        let all = git_with_env(
            repo,
            &["ls-tree", "-r", "-z", "--full-tree", from],
            None,
            &env,
        )?;
        let picked: HashSet<&[u8]> = paths.iter().map(|p| p.as_bytes()).collect();
        let mut found = HashSet::new();
        let mut entries = Vec::new();
        for line in all.split(|&b| b == 0) {
            let Some(tab) = line.iter().position(|&b| b == b'\t') else {
                continue;
            };
            let path = &line[tab + 1..];
            if picked.contains(path) {
                found.insert(path);
                entries.extend_from_slice(line);
                entries.push(0);
            }
        }
        let zero = "0".repeat(base.len());
        for path in paths.iter().filter(|p| !found.contains(p.as_bytes())) {
            entries.extend(format!("0 {zero}\t{path}\0").into_bytes());
        }
        git_with_env(
            repo,
            &["update-index", "-z", "--index-info"],
            Some(&entries),
            &env,
        )?;
        git_with_env(repo, &["write-tree"], None, &env)
            .map(|out| String::from_utf8_lossy(&out).trim().to_string())
    })();
    let _ = std::fs::remove_file(&index);
    result
}

/// `git stash apply stash@{n}`: puts the stash's changes back in the work
/// folder and keeps the stash. On a conflict git leaves the conflicted
/// files for the user to resolve, and this fails saying which.
pub fn stash_apply(repo: &Path, index: usize, id: ObjectId) -> Result<()> {
    let name = checked(repo, index, id)?;
    with_conflicts(
        repo,
        git(repo, &["stash", "apply", &name], None),
        &name,
        true,
    )
}

/// `git stash pop stash@{n}`: applies the stash, then drops it. git keeps the
/// stash when applying it conflicts.
pub fn stash_pop(repo: &Path, index: usize, id: ObjectId) -> Result<()> {
    let name = checked(repo, index, id)?;
    with_conflicts(repo, git(repo, &["stash", "pop", &name], None), &name, true)
}

/// `git stash drop stash@{n}`: deletes the stash. The caller asks first.
pub fn stash_drop(repo: &Path, index: usize, id: ObjectId) -> Result<()> {
    let name = checked(repo, index, id)?;
    git(repo, &["stash", "drop", &name], None).map(drop)
}

/// `git stash branch <branch> stash@{n}`: makes `branch` at the commit the
/// stash was made on, checks it out, applies the stash there and drops it.
pub fn stash_branch(repo: &Path, branch: &str, index: usize, id: ObjectId) -> Result<()> {
    let branch = branch.trim();
    if branch.is_empty() {
        bail!("the branch needs a name");
    }
    if branch.starts_with('-') {
        bail!("invalid name: {branch}");
    }
    let name = checked(repo, index, id)?;
    with_conflicts(
        repo,
        git(repo, &["stash", "branch", branch, &name], None),
        &name,
        false,
    )
}

/// `stash@{index}`, after checking it is still the stash with commit `id`.
fn checked(repo: &Path, index: usize, id: ObjectId) -> Result<String> {
    let name = format!("stash@{{{index}}}");
    let spec = format!("{name}^{{commit}}");
    let now = git(repo, &["rev-parse", "--verify", "--quiet", &spec], None)
        .ok()
        .and_then(|out| ObjectId::from_hex(String::from_utf8_lossy(&out).trim().as_bytes()).ok());
    if now != Some(id) {
        bail!("{name} is no longer that stash; the stash list changed. Pick it again.");
    }
    Ok(name)
}

/// The newest stash's commit, if there is a stash.
fn top(repo: &Path) -> Option<Vec<u8>> {
    git(
        repo,
        &["rev-parse", "--verify", "--quiet", "refs/stash"],
        None,
    )
    .ok()
}

/// Turns a failed apply into a short message when the cause is a conflict:
/// git's own output is a whole `git status`. `kept` says whether git keeps
/// the stash after a conflict.
fn with_conflicts(repo: &Path, result: Result<Vec<u8>>, name: &str, kept: bool) -> Result<()> {
    let Err(err) = result else {
        return Ok(());
    };
    let files = git(
        repo,
        &["diff", "--name-only", "--diff-filter=U", "-z"],
        None,
    )
    .map(|out| {
        String::from_utf8_lossy(&out)
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    if files.is_empty() {
        return Err(err);
    }
    let kept = if kept {
        format!(" {name} is kept.")
    } else {
        String::new()
    };
    bail!(
        "{name} conflicts with the work folder in {}. Resolve the conflicts in the local changes.{kept}",
        files.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refs::stashes as stashes_of;
    use std::fs;
    use std::path::PathBuf;

    fn sh(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=T", "-c", "user.email=t@x"])
            .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A repo with `a.txt` committed, for stashing changes to.
    fn repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("grit-stash-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        sh(&dir, &["init", "-q", "-b", "main"]);
        sh(&dir, &["config", "user.name", "T"]);
        sh(&dir, &["config", "user.email", "t@x"]);
        sh(&dir, &["config", "commit.gpgsign", "false"]);
        sh(&dir, &["config", "core.autocrlf", "false"]);
        fs::write(dir.join("a.txt"), "1\n").unwrap();
        sh(&dir, &["add", "."]);
        sh(&dir, &["commit", "-qm", "one"]);
        dir
    }

    fn read(dir: &Path, file: &str) -> String {
        fs::read_to_string(dir.join(file)).unwrap()
    }

    #[test]
    fn push_takes_tracked_changes_and_leaves_untracked_files() {
        let dir = repo("push");
        fs::write(dir.join("a.txt"), "2\n").unwrap();
        fs::write(dir.join("new.txt"), "n\n").unwrap();
        stash_push(&dir, "my work", false).unwrap();
        assert_eq!(read(&dir, "a.txt"), "1\n");
        assert!(dir.join("new.txt").exists());
        let stashes = stashes_of(&dir);
        assert_eq!(stashes.len(), 1);
        assert!(stashes[0].message.contains("my work"), "{stashes:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn push_with_untracked_takes_new_files_too() {
        let dir = repo("untracked");
        fs::write(dir.join("new.txt"), "n\n").unwrap();
        stash_push(&dir, "", true).unwrap();
        assert!(!dir.join("new.txt").exists());
        assert_eq!(stashes_of(&dir).len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stash_shows_its_changed_and_untracked_files() {
        let dir = repo("details");
        fs::write(dir.join("a.txt"), "2\n").unwrap();
        fs::write(dir.join("new.txt"), "n\n").unwrap();
        stash_push(&dir, "", true).unwrap();
        let id = stashes_of(&dir)[0].target;
        let details = crate::diff::commit_details(&dir, id).unwrap();
        let files: Vec<_> = details
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.kind))
            .collect();
        use crate::diff::ChangeKind;
        assert_eq!(
            files,
            [
                ("a.txt", ChangeKind::Modified),
                ("new.txt", ChangeKind::Added)
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn push_paths_takes_only_the_picked_files() {
        let dir = repo("paths");
        fs::write(dir.join("b.txt"), "1\n").unwrap();
        fs::write(dir.join("[x].txt"), "1\n").unwrap();
        fs::write(dir.join("x.txt"), "1\n").unwrap();
        sh(&dir, &["add", "."]);
        sh(&dir, &["commit", "-qm", "two"]);
        fs::write(dir.join("a.txt"), "2\n").unwrap();
        fs::write(dir.join("b.txt"), "2\n").unwrap();
        fs::write(dir.join("[x].txt"), "2\n").unwrap();
        fs::write(dir.join("x.txt"), "2\n").unwrap();
        fs::write(dir.join("new.txt"), "n\n").unwrap();
        fs::write(dir.join("other.txt"), "o\n").unwrap();
        // b.txt is staged; its stash keeps both its staged and work changes.
        // a.txt is staged but not picked, so it stays staged and out of the
        // stash.
        sh(&dir, &["add", "a.txt", "b.txt"]);
        fs::write(dir.join("b.txt"), "3\n").unwrap();
        let picked = ["b.txt", "[x].txt", "new.txt"].map(String::from);
        stash_push_paths(&dir, "some", &picked).unwrap();

        let id = stashes_of(&dir)[0].target;
        let in_stash = |spec: &str| {
            let out = git(
                &dir,
                &["diff", "--name-only", &format!("{spec}^1"), spec],
                None,
            );
            String::from_utf8(out.unwrap()).unwrap()
        };
        assert_eq!(in_stash(&id.to_string()), "[x].txt\nb.txt\n");
        assert_eq!(in_stash(&format!("{id}^2")), "b.txt\n");
        let staged = git(&dir, &["diff", "--cached", "--name-only"], None).unwrap();
        assert_eq!(String::from_utf8(staged).unwrap(), "a.txt\n");
        assert_eq!(read(&dir, "b.txt"), "1\n");
        assert_eq!(read(&dir, "[x].txt"), "1\n");
        assert!(!dir.join("new.txt").exists());
        // Not picked, so untouched, even x.txt, which `[x].txt` matches as a
        // pattern.
        assert_eq!(read(&dir, "a.txt"), "2\n");
        assert_eq!(read(&dir, "x.txt"), "2\n");
        assert!(dir.join("other.txt").exists());
        let stashes = stashes_of(&dir);
        assert_eq!(stashes.len(), 1);
        assert!(stashes[0].message.contains("some"), "{stashes:?}");

        stash_pop(&dir, 0, stashes[0].target).unwrap();
        assert_eq!(read(&dir, "b.txt"), "3\n");
        assert_eq!(read(&dir, "[x].txt"), "2\n");
        assert_eq!(read(&dir, "new.txt"), "n\n");
        // Popping leaves a.txt staged, as it was, and does not touch it.
        let staged = git(&dir, &["diff", "--cached", "--name-only"], None).unwrap();
        assert_eq!(String::from_utf8(staged).unwrap(), "a.txt\n");
        assert_eq!(read(&dir, "a.txt"), "2\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn push_paths_takes_a_staged_rename_and_a_staged_deletion() {
        let dir = repo("rename");
        fs::write(dir.join("c.txt"), "1\n").unwrap();
        fs::write(dir.join("d.txt"), "1\n").unwrap();
        sh(&dir, &["add", "."]);
        sh(&dir, &["commit", "-qm", "two"]);
        sh(&dir, &["mv", "a.txt", "b.txt"]);
        sh(&dir, &["rm", "-q", "c.txt"]);
        fs::write(dir.join("d.txt"), "2\n").unwrap();
        let picked = ["b.txt", "a.txt", "c.txt"].map(String::from);
        stash_push_paths(&dir, "", &picked).unwrap();

        assert_eq!(read(&dir, "a.txt"), "1\n");
        assert_eq!(read(&dir, "c.txt"), "1\n");
        assert!(!dir.join("b.txt").exists());
        let status = git(&dir, &["status", "--porcelain"], None).unwrap();
        assert_eq!(String::from_utf8_lossy(&status), " M d.txt\n");

        let id = stashes_of(&dir)[0].target;
        stash_pop(&dir, 0, id).unwrap();
        assert_eq!(read(&dir, "b.txt"), "1\n");
        assert!(!dir.join("a.txt").exists());
        assert!(!dir.join("c.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn push_paths_with_no_changes_fails() {
        let dir = repo("paths-empty");
        fs::write(dir.join("new.txt"), "n\n").unwrap();
        assert!(stash_push_paths(&dir, "", &[]).is_err());
        assert!(stash_push_paths(&dir, "", &["a.txt".to_string()]).is_err());
        assert!(stashes_of(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn push_with_nothing_to_stash_fails() {
        let dir = repo("empty");
        assert!(stash_push(&dir, "", false).is_err());
        // Only an untracked file, and untracked files left out.
        fs::write(dir.join("new.txt"), "n\n").unwrap();
        assert!(stash_push(&dir, "", false).is_err());
        assert!(stashes_of(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_keeps_the_stash_and_pop_removes_it() {
        let dir = repo("apply");
        fs::write(dir.join("a.txt"), "2\n").unwrap();
        stash_push(&dir, "", false).unwrap();
        let id = stashes_of(&dir)[0].target;

        stash_apply(&dir, 0, id).unwrap();
        assert_eq!(read(&dir, "a.txt"), "2\n");
        assert_eq!(stashes_of(&dir).len(), 1);

        sh(&dir, &["checkout", "--", "a.txt"]);
        stash_pop(&dir, 0, id).unwrap();
        assert_eq!(read(&dir, "a.txt"), "2\n");
        assert!(stashes_of(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn drop_removes_the_picked_stash_when_several_exist() {
        let dir = repo("drop");
        for text in ["2\n", "3\n", "4\n"] {
            fs::write(dir.join("a.txt"), text).unwrap();
            stash_push(&dir, text.trim(), false).unwrap();
        }
        let before = stashes_of(&dir);
        assert_eq!(before.len(), 3);
        // stash@{1} is the middle one, "3".
        stash_drop(&dir, 1, before[1].target).unwrap();
        let after: Vec<_> = stashes_of(&dir).into_iter().map(|s| s.target).collect();
        assert_eq!(after, [before[0].target, before[2].target]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stash_that_moved_in_the_list_is_not_touched() {
        let dir = repo("moved");
        fs::write(dir.join("a.txt"), "2\n").unwrap();
        stash_push(&dir, "", false).unwrap();
        let id = stashes_of(&dir)[0].target;
        // Someone else stashes: the picked stash is now stash@{1}.
        fs::write(dir.join("a.txt"), "3\n").unwrap();
        stash_push(&dir, "", false).unwrap();
        assert!(stash_drop(&dir, 0, id).is_err());
        assert_eq!(stashes_of(&dir).len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pop_with_a_conflict_names_the_files_and_keeps_the_stash() {
        let dir = repo("conflict");
        fs::write(dir.join("a.txt"), "2\n").unwrap();
        stash_push(&dir, "", false).unwrap();
        let id = stashes_of(&dir)[0].target;
        fs::write(dir.join("a.txt"), "3\n").unwrap();
        sh(&dir, &["commit", "-qam", "three"]);

        let err = format!("{:#}", stash_pop(&dir, 0, id).unwrap_err());
        assert!(err.contains("a.txt"), "{err}");
        assert!(err.contains("kept"), "{err}");
        assert_eq!(stashes_of(&dir).len(), 1);
        assert!(read(&dir, "a.txt").contains("<<<<<<<"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn branch_from_a_stash_checks_it_out_with_the_changes() {
        let dir = repo("branch");
        fs::write(dir.join("a.txt"), "2\n").unwrap();
        stash_push(&dir, "", false).unwrap();
        let id = stashes_of(&dir)[0].target;
        stash_branch(&dir, "from-stash", 0, id).unwrap();
        let head = git(&dir, &["branch", "--show-current"], None).unwrap();
        assert_eq!(String::from_utf8_lossy(&head).trim(), "from-stash");
        assert_eq!(read(&dir, "a.txt"), "2\n");
        assert!(stashes_of(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
