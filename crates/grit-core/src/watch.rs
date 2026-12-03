//! Noticing git changes made outside grit: a commit in a terminal or an
//! editor, a checkout, a fetch, staging. grit watches the files git writes
//! for those (HEAD, the index, the refs) rather than the whole work folder.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};

/// A number that changes when HEAD or any branch, tag, remote branch or the
/// stash moves: when it changes, the commit list is out of date.
pub fn refs_signature(path: &Path) -> Result<u64> {
    let repo = gix::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut hasher = DefaultHasher::new();
    if let Ok(head) = repo.head_id() {
        head.detach().hash(&mut hasher);
    }
    if let Some(name) = repo.head_name()? {
        name.as_bstr().to_string().hash(&mut hasher);
    }
    let mut refs: Vec<(String, String)> = repo
        .references()?
        .all()?
        .filter_map(Result::ok)
        .map(|r| (r.name().as_bstr().to_string(), format!("{:?}", r.target())))
        .collect();
    refs.sort();
    refs.hash(&mut hasher);
    Ok(hasher.finish())
}

/// Watches a repo's git folder until dropped.
pub struct GitWatcher {
    _watcher: RecommendedWatcher,
}

/// Calls `on_change` when git changes HEAD, the index or a ref of the repo at
/// `path`. Calls come from another thread and in bursts; the caller waits a
/// moment and reads once. Dropping the watcher stops it.
pub fn watch_git(path: &Path, on_change: impl Fn() + Send + 'static) -> Result<GitWatcher> {
    let repo = gix::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let git_dir = crate::scan::normalize(repo.git_dir());
    let common_dir = crate::scan::normalize(repo.common_dir());
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event
            && event.paths.iter().any(|p| matters(p))
        {
            on_change();
        }
    })?;
    // HEAD and the index of this work folder, packed refs and the main HEAD,
    // then every loose ref.
    let mut folders: Vec<(PathBuf, RecursiveMode)> = vec![
        (git_dir.clone(), RecursiveMode::NonRecursive),
        (common_dir.join("refs"), RecursiveMode::Recursive),
    ];
    if common_dir != git_dir {
        folders.push((common_dir, RecursiveMode::NonRecursive));
    }
    for (folder, mode) in folders {
        if folder.is_dir() {
            watcher
                .watch(&folder, mode)
                .with_context(|| format!("cannot watch {}", folder.display()))?;
        }
    }
    Ok(GitWatcher { _watcher: watcher })
}

/// Lock files come and go during every write; the final rename is what counts.
fn matters(path: &Path) -> bool {
    path.extension().is_none_or(|ext| ext != "lock")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::mpsc;
    use std::time::Duration;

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

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        git(path, &["init", "-q", "-b", "main"]);
        git(path, &["config", "user.name", "Test"]);
        git(path, &["config", "user.email", "test@example.com"]);
        git(path, &["config", "commit.gpgsign", "false"]);
        std::fs::write(path.join("a.txt"), "a\n").unwrap();
        git(path, &["add", "a.txt"]);
        git(path, &["commit", "-q", "-m", "first"]);
        dir
    }

    #[test]
    fn the_signature_changes_when_a_commit_or_branch_is_made_elsewhere() {
        let dir = repo();
        let path = dir.path();
        let before = refs_signature(path).unwrap();
        assert_eq!(refs_signature(path).unwrap(), before);

        std::fs::write(path.join("a.txt"), "b\n").unwrap();
        git(path, &["commit", "-q", "-am", "second"]);
        let after_commit = refs_signature(path).unwrap();
        assert_ne!(after_commit, before);

        git(path, &["branch", "topic"]);
        assert_ne!(refs_signature(path).unwrap(), after_commit);
    }

    #[test]
    fn a_commit_in_a_terminal_wakes_the_watcher() {
        let dir = repo();
        let path = dir.path().to_path_buf();
        let (tx, rx) = mpsc::channel();
        let _watcher = watch_git(&path, move || {
            let _ = tx.send(());
        })
        .unwrap();
        std::fs::write(path.join("a.txt"), "c\n").unwrap();
        git(&path, &["commit", "-q", "-am", "from a terminal"]);
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
    }
}
