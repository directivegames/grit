//! Clean up merged branches: finds a remote's branches, and local branches
//! that are not on it, that are fully merged into a branch such as
//! `origin/main`, with when and where each was merged, and deletes the ones
//! the user picks.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use gix::ObjectId;

use crate::status::git;

/// A remote branch whose commits are all in the target branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    /// The name on the remote, without the remote: `feature/x`.
    pub name: String,
    /// The commit on the target's main line (its first parents) that brought
    /// the branch in: a merge commit, or the branch's own tip when it was
    /// fast-forwarded.
    pub merge: ObjectId,
    pub summary: String,
    /// When `merge` was committed, in seconds since 1970.
    pub time: i64,
    /// The same, as `2026-12-05 10:14`.
    pub date: String,
    /// `merge` is the branch's own tip: no merge commit.
    pub fast_forward: bool,
    /// The branch is on the remote. When false it is a local branch with no
    /// branch of its name on the remote, such as one whose remote branch was
    /// deleted when it was merged.
    pub remote: bool,
    /// A local branch of this name is merged too, and is not checked out
    /// anywhere, so it can go. For a remote branch, it goes with it if the
    /// user asks; for a local-only one, this is always true.
    pub local: bool,
}

/// What `merged` found, with the branches newest merge first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cleanup {
    pub branches: Vec<Merged>,
}

/// The remote's default branch, as `origin/main`: what `origin/HEAD` points
/// at, which clone sets. Without it, `<remote>/main` or `<remote>/master`.
pub fn default_branch(repo: &Path, remote: &str) -> Result<Option<String>> {
    let repo = gix::open(repo).with_context(|| format!("cannot open {}", repo.display()))?;
    if let Ok(head) = repo.find_reference(format!("refs/remotes/{remote}/HEAD").as_str())
        && let Some(name) = head.target().try_name()
        && let Some(short) = name.as_bstr().to_string().strip_prefix("refs/remotes/")
    {
        return Ok(Some(short.to_string()));
    }
    Ok(["main", "master"]
        .iter()
        .map(|name| format!("{remote}/{name}"))
        .find(|short| {
            repo.find_reference(format!("refs/remotes/{short}").as_str())
                .is_ok()
        }))
}

/// The branch to compare against when cleaning up `remote`: the `upstream`
/// remote's default branch if there is such a remote, as in a fork, else
/// `remote`'s own.
pub fn default_target(repo: &Path, remotes: &[String], remote: &str) -> Result<Option<String>> {
    if remotes.iter().any(|r| r == "upstream")
        && let Some(target) = default_branch(repo, "upstream")?
    {
        return Ok(Some(target));
    }
    default_branch(repo, remote)
}

/// The branches on `remote` whose commits are all in `into` (such as
/// `origin/main`), and the local branches with no branch of their name on
/// `remote` that are merged too, newest merge first. Leaves out `into`
/// itself, `remote`'s default branch, branches checked out in a work folder
/// of this repo (or tracked by one), branches at `into`'s own tip, which have
/// nothing of their own, and local branches whose upstream is still there and
/// not merged.
pub fn merged(path: &Path, remote: &str, into: &str) -> Result<Cleanup> {
    let repo = gix::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let target = repo
        .rev_parse_single(format!("refs/remotes/{into}").as_str())
        .or_else(|_| repo.rev_parse_single(into))
        .with_context(|| format!("cannot find {into}"))?
        .object()?
        .peel_to_commit()?
        .id;
    let refs = crate::refs::refs(path)?;
    let Some(branches) = refs.remotes.iter().find(|r| r.name == remote) else {
        bail!("there is no remote {remote}");
    };

    let mut keep: HashSet<String> = HashSet::new();
    if let Some(default) = default_branch(path, remote)? {
        keep.insert(default);
    }
    keep.insert(into.to_string());
    let checked_out = checked_out_branches(path);
    for local in &checked_out {
        keep.insert(format!("{remote}/{local}"));
        if let Some(upstream) = upstream_of(&repo, local) {
            keep.insert(upstream);
        }
    }

    let candidates: Vec<_> = branches
        .branches
        .iter()
        .filter(|b| b.target != target && !keep.contains(&format!("{remote}/{}", b.name)))
        .collect();
    let locals: HashMap<&str, ObjectId> = refs
        .branches
        .iter()
        .filter(|b| !checked_out.contains(&b.name))
        .map(|b| (b.name.as_str(), b.target))
        .collect();
    // Local branches with no branch of their name on the remote, each with
    // the tip of its upstream if that is still there.
    // A local `main` stays when comparing against `origin/main`.
    let into_name = into.split_once('/').map_or(into, |(_, name)| name);
    let on_remote: HashSet<&str> = branches.branches.iter().map(|b| b.name.as_str()).collect();
    let local_only: Vec<(&str, ObjectId, Option<ObjectId>)> = refs
        .branches
        .iter()
        .filter(|b| {
            !checked_out.contains(&b.name)
                && !on_remote.contains(b.name.as_str())
                && b.target != target
                && b.name != into
                && b.name != into_name
        })
        .filter_map(|b| {
            let upstream = upstream_of(&repo, &b.name);
            if upstream.as_ref().is_some_and(|u| keep.contains(u)) {
                return None;
            }
            let upstream_tip = upstream.and_then(|u| {
                repo.rev_parse_single(format!("refs/remotes/{u}").as_str())
                    .ok()
                    .map(|id| id.detach())
            });
            Some((b.name.as_str(), b.target, upstream_tip))
        })
        .collect();

    let mut wanted: HashSet<ObjectId> = candidates.iter().map(|b| b.target).collect();
    wanted.extend(
        candidates
            .iter()
            .filter_map(|b| locals.get(b.name.as_str()).copied()),
    );
    for (_, tip, upstream) in &local_only {
        wanted.insert(*tip);
        wanted.extend(*upstream);
    }
    let (line, brought_in) = merged_by(&repo, target, &wanted)?;

    let found = |name: &str, tip: ObjectId, step: usize, remote: bool, local: bool| {
        let merge = line[step];
        let commit = repo.find_commit(merge)?;
        let time = commit.time()?;
        anyhow::Ok(Merged {
            name: name.to_string(),
            merge,
            summary: commit.message()?.summary().to_string(),
            time: time.seconds,
            date: time.format_or_unix(gix::date::time::CustomFormat::new("%Y-%m-%d %H:%M")),
            fast_forward: merge == tip,
            remote,
            local,
        })
    };
    let mut out = Vec::new();
    for branch in candidates {
        let Some(&step) = brought_in.get(&branch.target) else {
            continue;
        };
        let local = locals
            .get(branch.name.as_str())
            .is_some_and(|tip| brought_in.contains_key(tip));
        out.push(found(&branch.name, branch.target, step, true, local)?);
    }
    for (name, tip, upstream) in local_only {
        let Some(&step) = brought_in.get(&tip) else {
            continue;
        };
        // Its upstream still has commits that are not merged: it is still
        // being worked on there.
        if upstream.is_some_and(|u| !brought_in.contains_key(&u)) {
            continue;
        }
        out.push(found(name, tip, step, false, true)?);
    }
    out.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| a.name.cmp(&b.name)));
    Ok(Cleanup { branches: out })
}

/// Walks `target`'s history from its oldest commit on: the main line (first
/// parents, oldest first), and for each commit in `wanted` that is in
/// `target`, the step on the main line that first holds it. Stops once every
/// wanted commit is placed.
fn merged_by(
    repo: &gix::Repository,
    target: ObjectId,
    wanted: &HashSet<ObjectId>,
) -> Result<(Vec<ObjectId>, HashMap<ObjectId, usize>)> {
    let parents = |id: ObjectId| -> Result<Vec<ObjectId>> {
        Ok(repo
            .find_commit(id)?
            .parent_ids()
            .map(|p| p.detach())
            .collect())
    };
    let mut line = vec![target];
    while let Some(first) = parents(*line.last().unwrap())?.first().copied() {
        line.push(first);
    }
    line.reverse();

    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut found = HashMap::new();
    for (step, &id) in line.iter().enumerate() {
        if found.len() == wanted.len() {
            break;
        }
        // Everything an older step holds is already seen, so this walk only
        // meets what this step brings in.
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            if wanted.contains(&id) {
                found.insert(id, step);
            }
            stack.extend(parents(id)?);
        }
    }
    Ok((line, found))
}

/// Branches checked out in any work folder of the repo at `path`.
fn checked_out_branches(path: &Path) -> HashSet<String> {
    let mut out = HashSet::new();
    let Ok(repo) = gix::open(path) else {
        return out;
    };
    let main = gix::open(repo.common_dir())
        .ok()
        .and_then(|common| common.workdir().map(Path::to_path_buf));
    match main.and_then(|main| crate::repo::worktrees(&main).ok()) {
        Some(list) => out.extend(list.into_iter().filter_map(|w| w.branch)),
        None => {
            if let Ok(Some(name)) = repo.head_name() {
                out.insert(name.shorten().to_string());
            }
        }
    }
    out
}

/// `origin/feature` for a local branch that tracks it.
fn upstream_of(repo: &gix::Repository, local: &str) -> Option<String> {
    let config = repo.config_snapshot();
    let remote = config.string(format!("branch.{local}.remote").as_str())?;
    let merge = config.string(format!("branch.{local}.merge").as_str())?;
    let name = merge.to_string();
    let name = name.strip_prefix("refs/heads/").unwrap_or(&name);
    Some(format!("{remote}/{name}"))
}

/// Deletes `names` on `remote` in one push, then the local branches in
/// `locals` (`git branch -D`: `merged` checked they are merged into the
/// target, which need not be HEAD).
pub fn delete(repo: &Path, remote: &str, names: &[String], locals: &[String]) -> Result<()> {
    for name in std::iter::once(remote).chain(names.iter().chain(locals).map(String::as_str)) {
        if name.starts_with('-') {
            bail!("{name} is not a valid name");
        }
    }
    // A few dozen at a time keeps the command line short on Windows.
    for chunk in names.chunks(50) {
        let mut args = vec!["push".to_string(), "--delete".into(), remote.into()];
        args.extend(chunk.iter().map(|name| format!("refs/heads/{name}")));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        git(repo, &args, None)?;
    }
    for chunk in locals.chunks(50) {
        let mut args = vec!["branch", "-D"];
        args.extend(chunk.iter().map(String::as_str));
        git(repo, &args, None)?;
    }
    Ok(())
}

/// How long ago `then` was, as `3 days ago`, from `now` (both in seconds).
pub fn ago(then: i64, now: i64) -> String {
    let secs = (now - then).max(0);
    let (n, unit) = match secs {
        0..60 => return "just now".into(),
        60..3600 => (secs / 60, "minute"),
        3600..86_400 => (secs / 3600, "hour"),
        86_400..172_800 => return "yesterday".into(),
        172_800..2_592_000 => (secs / 86_400, "day"),
        2_592_000..31_536_000 => (secs / 2_592_000, "month"),
        _ => (secs / 31_536_000, "year"),
    };
    if n == 1 {
        format!("1 {unit} ago")
    } else {
        format!("{n} {unit}s ago")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn commit(dir: &Path, file: &str, message: &str) {
        std::fs::write(dir.join(file), message).unwrap();
        git(dir, &["add", file]);
        git(dir, &["commit", "-q", "-m", message]);
    }

    /// A bare `origin` and a clone of it with a git identity.
    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin.git");
        let work = tmp.path().join("work");
        git(
            tmp.path(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                origin.to_str().unwrap(),
            ],
        );
        git(
            tmp.path(),
            &[
                "clone",
                "-q",
                origin.to_str().unwrap(),
                work.to_str().unwrap(),
            ],
        );
        for (key, value) in [
            ("user.name", "Grit Test"),
            ("user.email", "grit@example.com"),
            ("commit.gpgsign", "false"),
        ] {
            git(&work, &["config", key, value]);
        }
        git(&work, &["checkout", "-q", "-b", "main"]);
        commit(&work, "base.txt", "base");
        git(&work, &["push", "-q", "-u", "origin", "main"]);
        git(&work, &["remote", "set-head", "origin", "main"]);
        (tmp, origin, work)
    }

    #[test]
    fn merged_finds_merged_and_fast_forwarded_branches_with_their_merge_commit() {
        let (_tmp, _origin, work) = setup();
        // merged: has its own commit, merged with a merge commit.
        git(&work, &["checkout", "-q", "-b", "merged"]);
        commit(&work, "m.txt", "on merged");
        git(&work, &["push", "-q", "origin", "merged"]);
        // open: has a commit main does not.
        git(&work, &["checkout", "-q", "-b", "open", "main"]);
        commit(&work, "o.txt", "on open");
        git(&work, &["push", "-q", "origin", "open"]);
        // ff: fast-forwarded into main.
        git(&work, &["checkout", "-q", "-b", "ff", "main"]);
        commit(&work, "f.txt", "on ff");
        git(&work, &["push", "-q", "origin", "ff"]);
        git(&work, &["checkout", "-q", "main"]);
        git(&work, &["merge", "-q", "--ff-only", "ff"]);
        git(
            &work,
            &["merge", "-q", "--no-ff", "-m", "Merge merged", "merged"],
        );
        // fresh: made from main's tip, so nothing of its own.
        git(
            &work,
            &["push", "-q", "origin", "main", "main:refs/heads/fresh"],
        );
        git(&work, &["branch", "-q", "-D", "merged"]);
        git(&work, &["fetch", "-q"]);

        assert_eq!(
            default_branch(&work, "origin").unwrap().as_deref(),
            Some("origin/main")
        );
        let found = merged(&work, "origin", "origin/main").unwrap().branches;
        let names: Vec<&str> = found.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        let get = |name: &str| found.iter().find(|m| m.name == name).unwrap();
        assert_eq!(get("merged").summary, "Merge merged");
        assert!(!get("merged").fast_forward);
        assert!(!get("merged").local, "deleted here");
        assert_eq!(get("ff").summary, "on ff");
        assert!(get("ff").fast_forward);
        assert!(get("ff").local);
    }

    #[test]
    fn merged_leaves_out_checked_out_and_default_branches_and_delete_removes_the_rest() {
        let (_tmp, origin, work) = setup();
        git(&work, &["checkout", "-q", "-b", "done"]);
        commit(&work, "d.txt", "on done");
        git(&work, &["push", "-q", "-u", "origin", "done"]);
        git(&work, &["checkout", "-q", "-b", "here"]);
        git(&work, &["push", "-q", "-u", "origin", "here"]);
        git(&work, &["checkout", "-q", "main"]);
        git(
            &work,
            &["merge", "-q", "--no-ff", "-m", "Merge done", "done"],
        );
        git(&work, &["push", "-q", "origin", "main"]);
        // `here` is checked out in another work folder.
        let other = work.parent().unwrap().join("other");
        git(
            &work,
            &["worktree", "add", "-q", other.to_str().unwrap(), "here"],
        );

        let found = merged(&work, "origin", "origin/main").unwrap().branches;
        let names: Vec<&str> = found.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["done"]);
        assert!(found[0].local);

        delete(&work, "origin", &["done".into()], &["done".into()]).unwrap();
        let left = git(&origin, &["branch", "--format=%(refname:short)"]);
        assert_eq!(left.lines().collect::<Vec<_>>(), ["here", "main"]);
        assert!(git(&work, &["branch", "--list", "done"]).is_empty());
    }

    #[test]
    fn merged_lists_local_branches_that_are_not_on_the_remote_and_delete_removes_them() {
        let (_tmp, _origin, work) = setup();
        // gone: pushed, merged, then deleted on the remote and pruned here.
        git(&work, &["checkout", "-q", "-b", "gone"]);
        commit(&work, "g.txt", "on gone");
        git(&work, &["push", "-q", "-u", "origin", "gone"]);
        // never-pushed: merged, never on the remote.
        git(&work, &["checkout", "-q", "-b", "never-pushed", "main"]);
        commit(&work, "n.txt", "on never-pushed");
        // stale: merged here, but its branch on the remote has moved on.
        git(&work, &["checkout", "-q", "-b", "stale", "main"]);
        commit(&work, "s.txt", "on stale");
        git(
            &work,
            &[
                "push",
                "-q",
                "-u",
                "origin",
                "stale:refs/heads/stale-remote",
            ],
        );
        // open: not merged.
        git(&work, &["checkout", "-q", "-b", "open", "main"]);
        commit(&work, "o.txt", "on open");
        git(&work, &["checkout", "-q", "main"]);
        for branch in ["gone", "never-pushed", "stale"] {
            git(
                &work,
                &[
                    "merge",
                    "-q",
                    "--no-ff",
                    "-m",
                    &format!("Merge {branch}"),
                    branch,
                ],
            );
        }
        git(&work, &["push", "-q", "origin", "main"]);
        git(&work, &["push", "-q", "origin", "--delete", "gone"]);
        // stale-remote gets a commit main does not have.
        git(&work, &["checkout", "-q", "-b", "more", "stale"]);
        commit(&work, "s2.txt", "more on stale");
        git(
            &work,
            &["push", "-q", "origin", "more:refs/heads/stale-remote"],
        );
        git(&work, &["checkout", "-q", "main"]);
        git(&work, &["branch", "-q", "-D", "more"]);
        git(
            &work,
            &["branch", "-q", "-u", "origin/stale-remote", "stale"],
        );
        // fresh: at main's tip, nothing of its own.
        git(&work, &["branch", "fresh"]);
        git(&work, &["fetch", "-q", "--prune"]);

        let found = merged(&work, "origin", "origin/main").unwrap().branches;
        let mut names: Vec<&str> = found.iter().map(|m| m.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["gone", "never-pushed"]);
        assert!(found.iter().all(|m| !m.remote && m.local));
        let gone = found.iter().find(|m| m.name == "gone").unwrap();
        assert_eq!(gone.summary, "Merge gone");

        delete(
            &work,
            "origin",
            &[],
            &["gone".into(), "never-pushed".into()],
        )
        .unwrap();
        let left = git(&work, &["branch", "--format=%(refname:short)"]);
        let mut left: Vec<&str> = left.lines().collect();
        left.sort();
        assert_eq!(left, ["fresh", "main", "open", "stale"]);
    }

    #[test]
    fn default_target_prefers_the_upstream_remote() {
        let (tmp, origin, work) = setup();
        let upstream = tmp.path().join("upstream.git");
        git(
            tmp.path(),
            &[
                "clone",
                "-q",
                "--bare",
                origin.to_str().unwrap(),
                upstream.to_str().unwrap(),
            ],
        );
        git(
            &work,
            &["remote", "add", "upstream", upstream.to_str().unwrap()],
        );
        git(&work, &["fetch", "-q", "upstream"]);
        let remotes = ["origin".to_string(), "upstream".to_string()];
        // No upstream/HEAD after a fetch, so it falls back to upstream/main.
        assert_eq!(
            default_target(&work, &remotes, "origin")
                .unwrap()
                .as_deref(),
            Some("upstream/main")
        );
        assert_eq!(
            default_target(&work, &remotes[..1], "origin")
                .unwrap()
                .as_deref(),
            Some("origin/main")
        );
    }

    #[test]
    fn ago_says_how_long_ago_in_words() {
        let now = 1_000_000_000;
        assert_eq!(ago(now - 5, now), "just now");
        assert_eq!(ago(now - 60, now), "1 minute ago");
        assert_eq!(ago(now - 3 * 3600, now), "3 hours ago");
        assert_eq!(ago(now - 90_000, now), "yesterday");
        assert_eq!(ago(now - 5 * 86_400, now), "5 days ago");
        assert_eq!(ago(now - 70 * 86_400, now), "2 months ago");
        assert_eq!(ago(now - 800 * 86_400, now), "2 years ago");
    }
}
