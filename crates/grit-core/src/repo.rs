//! Reading one repo: its worktrees and its commit history.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use gix::revision::walk::Sorting;
use serde::{Deserialize, Serialize};

use crate::graph::{Graph, GraphRow};

/// A work folder of a repo: the main one or a linked worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// The folder name, as shown in the left pane.
    pub name: String,
    /// The checked-out branch, `None` when HEAD is detached.
    pub branch: Option<String>,
    pub is_main: bool,
    /// The folder is gone but git still lists the worktree.
    pub missing: bool,
    /// `git worktree lock`ed: git neither prunes nor removes it.
    pub locked: bool,
}

/// The main work folder of `main` first, then its linked worktrees by name.
pub fn worktrees(main: &Path) -> Result<Vec<Worktree>> {
    let repo = gix::open(main).with_context(|| format!("cannot open {}", main.display()))?;
    let mut list = vec![Worktree {
        path: main.to_path_buf(),
        name: folder_name(main),
        branch: head_branch(repo.git_dir()),
        is_main: true,
        missing: false,
        locked: false,
    }];
    let mut linked = Vec::new();
    for proxy in repo.worktrees()? {
        let Ok(path) = proxy.base() else { continue };
        let path = crate::scan::normalize(&path);
        linked.push(Worktree {
            name: folder_name(&path),
            branch: head_branch(proxy.git_dir()),
            is_main: false,
            missing: !path.is_dir(),
            locked: proxy.is_locked(),
            path,
        });
    }
    linked.sort_by_key(|w| w.name.to_lowercase());
    list.extend(linked);
    Ok(list)
}

/// The work folder other than `here` that has `branch` checked out: the main
/// one or a linked worktree of the same repo. git will not check a branch out
/// in two folders, so double-clicking it opens that folder instead.
pub fn worktree_with_branch(here: &Path, branch: &str) -> Result<Option<PathBuf>> {
    let repo = gix::open(here).with_context(|| format!("cannot open {}", here.display()))?;
    let common = gix::open(repo.common_dir())
        .with_context(|| format!("cannot open {}", repo.common_dir().display()))?;
    let Some(main) = common.workdir() else {
        return Ok(None);
    };
    let here = crate::scan::normalize(here);
    let same = |a: &Path, b: &Path| {
        if cfg!(windows) {
            a.to_string_lossy()
                .eq_ignore_ascii_case(&b.to_string_lossy())
        } else {
            a == b
        }
    };
    Ok(worktrees(&crate::scan::normalize(main))?
        .into_iter()
        .find(|w| !w.missing && w.branch.as_deref() == Some(branch) && !same(&w.path, &here))
        .map(|w| w.path))
}

fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Reads `<git dir>/HEAD` directly: cheaper than opening a repo per worktree.
fn head_branch(git_dir: &Path) -> Option<String> {
    let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let name = head.trim().strip_prefix("ref:")?.trim();
    Some(name.strip_prefix("refs/heads/").unwrap_or(name).to_string())
}

/// What kind of ref a label stands for. Sets the label colour in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RefKind {
    /// The branch HEAD is on, or `HEAD` itself when detached.
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefLabel {
    pub name: String,
    pub kind: RefKind,
}

/// One row of the commit list.
#[derive(Debug, Clone)]
pub struct CommitRow {
    pub id: gix::ObjectId,
    pub short_id: String,
    pub summary: String,
    pub author: String,
    /// Commit time as `YYYY-MM-DD HH:MM` in the committer's time zone.
    pub date: String,
    pub refs: Vec<RefLabel>,
    pub graph: GraphRow,
    /// The commit this work folder has checked out. Every worktree of a repo
    /// lists the same history; this row is what tells them apart.
    pub head: bool,
    /// The commit is HEAD or on HEAD's first-parent line, so the checked-out
    /// branch has it already and cherry-picking it makes no sense.
    pub on_head_line: bool,
}

/// Which commits the commit list shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// HEAD and every local and remote branch.
    #[default]
    All,
    /// Only the commits the checked-out commit reaches, whichever branch
    /// that is.
    Head,
    /// Only the commits one branch reaches, by its full ref name, such as
    /// `refs/heads/main` or `refs/remotes/origin/main`.
    Branch(String),
}

impl Scope {
    /// The scope for a branch by its short name as the refs tree shows it,
    /// `main` or `origin/main`.
    pub fn branch(name: &str, remote: bool) -> Self {
        let prefix = if remote {
            "refs/remotes/"
        } else {
            "refs/heads/"
        };
        Self::Branch(format!("{prefix}{name}"))
    }
}

/// Where the walk for `scope` starts, out of `all`, the start points of
/// every branch. `None` when the scope's branch is gone.
pub(crate) fn start_points(
    repo: &gix::Repository,
    scope: &Scope,
    all: Vec<gix::ObjectId>,
) -> Option<Vec<gix::ObjectId>> {
    match scope {
        Scope::All => Some(all),
        Scope::Head => Some(
            repo.head_id()
                .ok()
                .map(|id| id.detach())
                .into_iter()
                .collect(),
        ),
        Scope::Branch(name) => {
            let mut reference = repo.find_reference(name.as_str()).ok()?;
            Some(vec![reference.peel_to_id().ok()?.detach()])
        }
    }
}

/// Commits reachable from the start points of `scope`, newest first but
/// never a parent before its child (`git log --date-order`), handed to
/// `on_chunk` in chunks of `chunk` rows so the UI can show the first rows
/// before the walk ends. Stops after `limit` commits, or when `on_chunk`
/// returns false. Ref labels show on every commit, whatever the scope.
///
/// Returns the scope it used: `Scope::All` when the scope's branch is gone.
pub fn history(
    path: &Path,
    scope: &Scope,
    limit: usize,
    chunk: usize,
    mut on_chunk: impl FnMut(Vec<CommitRow>) -> bool,
) -> Result<Scope> {
    let repo = gix::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let (all, mut labels) = ref_labels(&repo)?;
    let (scope, tips) = match start_points(&repo, scope, all.clone()) {
        Some(tips) => (scope.clone(), tips),
        None => (Scope::All, all),
    };
    if tips.is_empty() {
        return Ok(scope); // A new repo with no commits.
    }

    let head = repo.head_id().ok().map(|id| id.detach());
    let walk = repo.rev_walk(tips).sorting(Sorting::DateOrder).all()?;
    let mut graph = Graph::new();
    // The walk has children before parents, so following first parents from
    // HEAD finds each commit on its line in turn.
    let mut next_on_line = head;
    let mut rows = Vec::with_capacity(chunk);
    for (count, info) in walk.enumerate() {
        if count == limit {
            break;
        }
        let info = info?;
        let commit = info.object()?;
        let author = commit.author()?;
        let time = commit.time()?;
        let on_head_line = next_on_line == Some(info.id);
        if on_head_line {
            next_on_line = info.parent_ids.first().copied();
        }
        rows.push(CommitRow {
            id: info.id,
            short_id: info.id.to_hex_with_len(8).to_string(),
            summary: commit.message()?.summary().to_string(),
            author: author.name.to_string(),
            date: time.format_or_unix(gix::date::time::CustomFormat::new("%Y-%m-%d %H:%M")),
            refs: labels.remove(&info.id).unwrap_or_default(),
            graph: graph.row(info.id, &info.parent_ids),
            head: head == Some(info.id),
            on_head_line,
        });
        if rows.len() == chunk && !on_chunk(std::mem::replace(&mut rows, Vec::with_capacity(chunk)))
        {
            return Ok(scope);
        }
    }
    if !rows.is_empty() {
        on_chunk(rows);
    }
    Ok(scope)
}

/// The whole message of commit `id`, subject and body.
pub fn commit_message(path: &Path, id: gix::ObjectId) -> Result<String> {
    let repo = gix::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let commit = repo.find_commit(id)?;
    Ok(commit.message_raw_sloppy().to_string())
}

/// What to copy of the picked commits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyText {
    /// Their full hashes, one per line.
    Hashes,
    /// Each one's full hash on a line, then its whole message, with
    /// `COPY_SEPARATOR` between commits.
    HashesAndMessages,
}

/// The line between commits when their messages are copied, so a long
/// message with empty lines of its own does not run into the next commit.
pub const COPY_SEPARATOR: &str = "----------------------------------------";

/// The text to put on the clipboard for commits `ids`, in the order given.
pub fn copy_text(path: &Path, ids: &[gix::ObjectId], what: CopyText) -> Result<String> {
    if what == CopyText::Hashes {
        let hashes: Vec<String> = ids.iter().map(ToString::to_string).collect();
        return Ok(hashes.join("\n"));
    }
    let repo = gix::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut parts = Vec::with_capacity(ids.len());
    for id in ids {
        let commit = repo
            .find_commit(*id)
            .with_context(|| format!("cannot read commit {id} in {}", path.display()))?;
        let message = commit.message_raw_sloppy().to_string();
        parts.push(format!("{id}\n{}", message.trim_end()));
    }
    Ok(parts.join(&format!("\n\n{COPY_SEPARATOR}\n\n")))
}

/// The walk's start points, and the ref labels for each commit.
type Labels = HashMap<gix::ObjectId, Vec<RefLabel>>;

pub(crate) fn ref_labels(repo: &gix::Repository) -> Result<(Vec<gix::ObjectId>, Labels)> {
    let mut tips = Vec::new();
    let mut labels = Labels::new();
    let head_branch = repo.head_name()?.map(|n| n.as_bstr().to_string());

    if let Ok(head) = repo.head_id() {
        tips.push(head.detach());
        if head_branch.is_none() {
            labels.entry(head.detach()).or_default().push(RefLabel {
                name: "HEAD".into(),
                kind: RefKind::Head,
            });
        }
    }

    let refs = repo.references()?;
    for (iter, kind) in [
        (refs.local_branches()?, RefKind::LocalBranch),
        (refs.remote_branches()?, RefKind::RemoteBranch),
        (refs.tags()?, RefKind::Tag),
    ] {
        for reference in iter {
            let Ok(mut reference) = reference else {
                continue;
            };
            let full = reference.name().as_bstr().to_string();
            if full.ends_with("/HEAD") {
                continue; // refs/remotes/origin/HEAD just repeats a branch.
            }
            let Ok(id) = reference.peel_to_id() else {
                continue;
            };
            let id = id.detach();
            let kind = if head_branch.as_deref() == Some(full.as_str()) {
                RefKind::Head
            } else {
                kind
            };
            if kind != RefKind::Tag {
                tips.push(id);
            }
            let name = reference.name().shorten().to_string();
            labels.entry(id).or_default().push(RefLabel { name, kind });
        }
    }
    for list in labels.values_mut() {
        list.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.name.cmp(&b.name)));
    }
    tips.sort();
    tips.dedup();
    Ok((tips, labels))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(repo: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn copy_text_gives_hashes_or_hashes_and_messages_with_a_line_between_commits() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        git(repo, &["init", "-q"]);
        git(repo, &["config", "user.name", "Grit Test"]);
        git(repo, &["config", "user.email", "grit@example.com"]);
        git(repo, &["config", "commit.gpgsign", "false"]);
        git(repo, &["commit", "-q", "--allow-empty", "-m", "First"]);
        let first = git(repo, &["rev-parse", "HEAD"]);
        git(
            repo,
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "Second",
                "-m",
                "More about it.",
            ],
        );
        let second = git(repo, &["rev-parse", "HEAD"]);
        let ids: Vec<gix::ObjectId> = [&second, &first]
            .iter()
            .map(|h| gix::ObjectId::from_hex(h.as_bytes()).unwrap())
            .collect();
        assert_eq!(
            copy_text(repo, &ids, CopyText::Hashes).unwrap(),
            format!("{second}\n{first}")
        );
        assert_eq!(
            copy_text(repo, &ids, CopyText::HashesAndMessages).unwrap(),
            format!("{second}\nSecond\n\nMore about it.\n\n{COPY_SEPARATOR}\n\n{first}\nFirst")
        );
        assert_eq!(
            copy_text(repo, &ids[1..], CopyText::HashesAndMessages).unwrap(),
            format!("{first}\nFirst")
        );
    }

    #[test]
    fn worktree_with_branch_finds_the_other_folder_that_has_it_checked_out() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main");
        std::fs::create_dir(&main).unwrap();
        // Only a folder that exists can be made canonical (no 8.3 names, no /var link).
        let main = crate::scan::normalize(&main);
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["config", "user.name", "Grit Test"]);
        git(&main, &["config", "user.email", "grit@example.com"]);
        git(&main, &["config", "commit.gpgsign", "false"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "base"]);
        git(&main, &["branch", "free"]);
        let linked = tmp.path().join("linked");
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature",
                linked.to_str().unwrap(),
            ],
        );
        let linked = crate::scan::normalize(&linked);

        let find = |here: &Path, branch: &str| worktree_with_branch(here, branch).unwrap();
        assert_eq!(find(&main, "feature"), Some(linked.clone()));
        assert_eq!(find(&linked, "main"), Some(main.clone()));
        // Checked out nowhere, or only right here.
        assert_eq!(find(&main, "free"), None);
        assert_eq!(find(&main, "main"), None);
        assert_eq!(find(&linked, "feature"), None);
    }

    fn summaries(repo: &Path, scope: &Scope) -> (Scope, Vec<String>) {
        let mut rows = Vec::new();
        let used = history(repo, scope, 100, 100, |chunk| {
            rows.extend(chunk);
            true
        })
        .unwrap();
        (used, rows.into_iter().map(|r| r.summary).collect())
    }

    #[test]
    fn history_shows_one_branch_or_head_when_asked_and_all_when_the_branch_is_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        git(repo, &["init", "-q", "-b", "main"]);
        git(repo, &["config", "user.name", "Grit Test"]);
        git(repo, &["config", "user.email", "grit@example.com"]);
        git(repo, &["config", "commit.gpgsign", "false"]);
        let commit = |message: &str| {
            git(repo, &["commit", "-q", "--allow-empty", "-m", message]);
        };
        commit("base");
        git(repo, &["switch", "-q", "-c", "feature"]);
        commit("on feature");
        git(repo, &["switch", "-q", "main"]);
        commit("on main");
        git(
            repo,
            &["update-ref", "refs/remotes/origin/feature", "feature"],
        );

        let (used, all) = summaries(repo, &Scope::All);
        assert_eq!(used, Scope::All);
        assert_eq!(all.len(), 3);
        assert!(all.contains(&"on feature".to_string()));

        let (_, head) = summaries(repo, &Scope::Head);
        assert_eq!(head, ["on main", "base"]);

        let (used, feature) = summaries(repo, &Scope::branch("feature", false));
        assert_eq!(used, Scope::Branch("refs/heads/feature".into()));
        assert_eq!(feature, ["on feature", "base"]);

        let (_, remote) = summaries(repo, &Scope::branch("origin/feature", true));
        assert_eq!(remote, ["on feature", "base"]);

        let (used, gone) = summaries(repo, &Scope::branch("gone", false));
        assert_eq!(used, Scope::All);
        assert_eq!(gone.len(), 3);
    }
}
