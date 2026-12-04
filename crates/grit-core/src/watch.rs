//! Noticing changes made outside grit. [`watch_git`] watches the files git
//! writes (HEAD, the index, the refs) for a commit in a terminal, a checkout
//! or a fetch. [`watch_work`] watches the work folder for files saved in an
//! editor, and drops what `git status` would not show: the `.git` folder and
//! ignored files and folders such as `target` or `node_modules`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use notify::event::{EventKind, ModifyKind};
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

/// Watches a repo's work folder until dropped.
pub struct WorkWatcher {
    _watcher: RecommendedWatcher,
}

/// What the work folder's watcher hands to the thread that sorts events.
enum Seen {
    Paths(Vec<PathBuf>),
    /// The system lost events, as Windows does when a burst overflows its
    /// buffer: anything may have changed.
    Lost,
}

/// Calls `on_change` when a file that `git status` would show is created,
/// changed, renamed or deleted in the work folder at `path`. Events in
/// `.git` and in ignored files and folders are dropped without running git.
///
/// One recursive watch covers the whole folder: on Windows that is one
/// handle and on macOS one FSEvents stream, however many files sit in
/// `target` or `node_modules`. Events are sorted on a thread of their own, a
/// batch at a time, so a burst is checked against the ignore rules once.
/// Calls still come in bursts; the caller waits a moment and reads once.
/// Dropping the watcher stops it.
pub fn watch_work(path: &Path, on_change: impl Fn() + Send + 'static) -> Result<WorkWatcher> {
    let mut filter = WorkFilter::new(path)?;
    let root = filter.roots[0].clone();
    let (tx, rx) = mpsc::channel::<Seen>();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let seen = match event {
            Ok(event) if event.need_rescan() => Seen::Lost,
            Ok(event) if counts_kind(&event) => Seen::Paths(event.paths),
            Ok(_) => return,
            Err(_) => Seen::Lost,
        };
        let _ = tx.send(seen);
    })?;
    watcher
        .watch(&root, RecursiveMode::Recursive)
        .with_context(|| format!("cannot watch {}", root.display()))?;
    std::thread::Builder::new()
        .name("grit work folder watch".into())
        .spawn(move || {
            // Ends when the watcher, and with it the sender, is dropped.
            while let Ok(first) = rx.recv() {
                // Let a burst gather so it is sorted as one batch.
                std::thread::sleep(Duration::from_millis(50));
                let mut lost = false;
                let mut paths = Vec::new();
                for seen in std::iter::once(first).chain(rx.try_iter()) {
                    match seen {
                        Seen::Paths(p) => paths.extend(p),
                        Seen::Lost => lost = true,
                    }
                }
                if lost || filter.any_counts(&paths) {
                    on_change();
                }
            }
        })
        .context("cannot start the work folder watch")?;
    Ok(WorkWatcher { _watcher: watcher })
}

/// Opening, closing and reading a file change nothing. Neither does a
/// folder's own time stamp, which moves whenever a file in it is added: the
/// file's own event says whether that counts. A folder that is renamed or
/// removed does count.
fn counts_kind(event: &notify::Event) -> bool {
    match event.kind {
        EventKind::Access(_) => false,
        EventKind::Modify(ModifyKind::Name(_)) => true,
        EventKind::Modify(_) => !event.paths.iter().all(|p| p.is_dir()),
        _ => true,
    }
}

/// Tells whether a changed path in a work folder is one `git status` shows,
/// from the index and the ignore rules, without running git.
pub struct WorkFilter {
    repo: gix::Repository,
    /// The work folder as the system resolves it, then as git names it when
    /// that differs (macOS reports `/private/var` for `/var`).
    roots: Vec<PathBuf>,
}

impl WorkFilter {
    pub fn new(path: &Path) -> Result<Self> {
        let repo = gix::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        let workdir = repo
            .workdir()
            .with_context(|| format!("{} has no work folder", path.display()))?
            .to_path_buf();
        let mut roots = vec![crate::scan::normalize(&workdir)];
        if roots[0] != workdir {
            roots.push(workdir);
        }
        Ok(Self { repo, roots })
    }

    /// Whether any of `paths` is tracked, or is outside `.git` and not ignored.
    pub fn any_counts(&mut self, paths: &[PathBuf]) -> bool {
        if paths.is_empty() {
            return false;
        }
        let Ok(index) = self.repo.index_or_empty() else {
            return true;
        };
        // Built for each batch, so a changed .gitignore applies at once.
        let Ok(mut excludes) = self.repo.excludes(
            &index,
            None,
            gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
        ) else {
            return true;
        };
        paths.iter().any(|path| {
            self.relative(path)
                .is_some_and(|relative| counts(&relative, || path.is_dir(), &index, &mut excludes))
        })
    }

    /// `path` inside the work folder, or `None` for the folder itself and
    /// anything outside it.
    fn relative(&self, path: &Path) -> Option<PathBuf> {
        let relative = self
            .roots
            .iter()
            .find_map(|root| path.strip_prefix(root).ok())?;
        (!relative.as_os_str().is_empty()).then(|| relative.to_path_buf())
    }
}

/// Whether a change to `relative` shows in `git status`: a tracked file
/// does, even in an ignored folder; anything in a `.git` folder or under an
/// ignored file or folder does not. `is_dir` tells whether the path itself
/// is a folder, for patterns such as `target/` that only match folders.
fn counts(
    relative: &Path,
    is_dir: impl FnOnce() -> bool,
    index: &gix::index::State,
    excludes: &mut gix::AttributeStack<'_>,
) -> bool {
    let mut names = Vec::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return true;
        };
        let name = name.to_string_lossy();
        if name.eq_ignore_ascii_case(".git") {
            return false;
        }
        names.push(name.into_owned());
    }
    let Some((_, folders)) = names.split_last() else {
        return false;
    };
    if index
        .entry_by_path(names.join("/").as_str().into())
        .is_some()
    {
        return true;
    }
    // Git does not look inside an ignored folder, so a pattern on a folder
    // covers everything under it.
    let mut excluded = |path: &Path, dir: bool| {
        let mode = dir.then_some(gix::index::entry::Mode::DIR);
        excludes
            .at_path(path, mode)
            .is_ok_and(|platform| platform.is_excluded())
    };
    let mut prefix = PathBuf::new();
    for name in folders {
        prefix.push(name);
        if excluded(&prefix, true) {
            return false;
        }
    }
    !excluded(relative, is_dir())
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

    /// A repo that ignores `target/` and `*.log`, with one log file tracked
    /// anyway and one tracked file in an ignored folder.
    fn ignoring_repo() -> tempfile::TempDir {
        let dir = repo();
        let path = dir.path();
        std::fs::write(path.join(".gitignore"), "target/\n*.log\nvendor/\n").unwrap();
        std::fs::create_dir_all(path.join("target/debug/deps")).unwrap();
        std::fs::create_dir_all(path.join("vendor")).unwrap();
        std::fs::create_dir_all(path.join("src")).unwrap();
        std::fs::write(path.join("kept.log"), "1\n").unwrap();
        std::fs::write(path.join("vendor/lib.c"), "1\n").unwrap();
        git(path, &["add", ".gitignore"]);
        git(path, &["add", "-f", "kept.log", "vendor/lib.c"]);
        git(path, &["commit", "-q", "-m", "ignore"]);
        dir
    }

    #[test]
    fn only_paths_git_status_shows_count() {
        let dir = ignoring_repo();
        let root = crate::scan::normalize(dir.path());
        let mut filter = WorkFilter::new(&root).unwrap();
        let mut counts = |relative: &str| filter.any_counts(&[root.join(relative)]);

        assert!(counts("a.txt"), "a tracked file");
        assert!(counts("src/new.rs"), "a new file");
        assert!(counts("src"), "a new folder");
        assert!(counts("kept.log"), "a tracked file that matches a pattern");
        assert!(
            counts("vendor/lib.c"),
            "a tracked file in an ignored folder"
        );

        assert!(!counts(".git/index"), "git's own files");
        assert!(!counts(".git"));
        assert!(!counts("target"), "an ignored folder");
        assert!(
            !counts("target/debug/deps/foo.o"),
            "deep in an ignored folder"
        );
        assert!(!counts("other.log"), "an ignored file");
        assert!(!counts("src/build.log"), "an ignored file in a folder");
        assert!(!counts("vendor/new.c"), "a new file in an ignored folder");
        assert!(!filter.any_counts(&[]));
    }

    #[test]
    fn a_changed_gitignore_applies_to_the_next_batch() {
        let dir = ignoring_repo();
        let root = crate::scan::normalize(dir.path());
        let mut filter = WorkFilter::new(&root).unwrap();
        assert!(filter.any_counts(&[root.join("notes.tmp")]));
        std::fs::write(root.join(".gitignore"), "target/\n*.tmp\n").unwrap();
        assert!(!filter.any_counts(&[root.join("notes.tmp")]));
    }

    #[test]
    fn a_batch_counts_when_any_path_in_it_counts() {
        let dir = ignoring_repo();
        let root = crate::scan::normalize(dir.path());
        let mut filter = WorkFilter::new(&root).unwrap();
        let mut batch: Vec<PathBuf> = (0..1000)
            .map(|i| root.join(format!("target/debug/{i}.o")))
            .collect();
        assert!(!filter.any_counts(&batch));
        batch.push(root.join("a.txt"));
        assert!(filter.any_counts(&batch));
    }

    #[test]
    fn saving_a_file_wakes_the_work_watcher_but_a_build_in_target_does_not() {
        let dir = ignoring_repo();
        let path = dir.path().to_path_buf();
        let (tx, rx) = mpsc::channel();
        let _watcher = watch_work(&path, move || {
            let _ = tx.send(());
        })
        .unwrap();
        // Let the watch settle, then forget anything the setup left behind.
        std::thread::sleep(Duration::from_millis(300));
        while rx.try_recv().is_ok() {}

        for i in 0..200 {
            std::fs::write(path.join(format!("target/debug/deps/{i}.o")), "o").unwrap();
        }
        std::fs::write(path.join("build.log"), "built").unwrap();
        std::fs::write(path.join("vendor/new.c"), "new").unwrap();
        assert!(
            rx.recv_timeout(Duration::from_secs(1)).is_err(),
            "ignored files woke the watcher"
        );

        std::fs::write(path.join("a.txt"), "edited\n").unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
        while rx.recv_timeout(Duration::from_millis(300)).is_ok() {}

        std::fs::write(path.join("src/new.rs"), "fn main() {}\n").unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
        while rx.recv_timeout(Duration::from_millis(300)).is_ok() {}

        std::fs::remove_file(path.join("a.txt")).unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
    }
}
