//! Finding git repos on disk.
//!
//! A folder is a repo when it holds a `.git` folder or a `.git` file. A `.git`
//! file that points into `<main>/.git/worktrees/<id>` is a linked worktree;
//! scanning reports its main repo instead, so worktrees never show up as
//! separate repos.

use std::fs;
use std::path::{Path, PathBuf};

/// How deep [`scan`] looks below the folder it is given.
pub const DEFAULT_MAX_DEPTH: usize = 5;

/// Folders that never hold repos worth tracking, or are too big to walk.
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "Library",
    "Intermediate",
    "Saved",
];

/// What a folder is, as far as git is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoKind {
    /// A normal repo: the folder holds a `.git` folder, or a `.git` file that
    /// does not point at a worktree (for example a submodule).
    Main,
    /// A linked worktree. `main` is the work folder of the repo that owns it.
    LinkedWorktree { main: PathBuf },
}

/// Says whether `dir` is the top of a git work folder, and which kind.
///
/// Returns `None` for folders that are not repos, for bare repos, and for a
/// `.git` folder with no HEAD, such as one left behind half deleted.
pub fn classify(dir: &Path) -> Option<RepoKind> {
    let dot_git = dir.join(".git");
    let meta = fs::symlink_metadata(&dot_git).ok()?;
    if meta.is_dir() {
        return dot_git.join("HEAD").is_file().then_some(RepoKind::Main);
    }
    if !meta.is_file() {
        return None;
    }
    let text = fs::read_to_string(&dot_git).ok()?;
    let gitdir = text
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))?
        .trim();
    let gitdir = dir.join(gitdir); // `join` keeps absolute paths as they are.
    match main_work_dir_of_linked(&gitdir) {
        Some(main) => Some(RepoKind::LinkedWorktree { main }),
        None => Some(RepoKind::Main),
    }
}

/// `<main>/.git/worktrees/<id>` → `<main>`.
fn main_work_dir_of_linked(gitdir: &Path) -> Option<PathBuf> {
    let worktrees = gitdir.parent()?;
    if worktrees.file_name()? != "worktrees" {
        return None;
    }
    let common_git_dir = worktrees.parent()?;
    if common_git_dir.file_name()? != ".git" {
        return None; // The main repo is bare; there is no work folder to show.
    }
    Some(normalize(common_git_dir.parent()?))
}

/// The repo a dropped folder stands for: itself for a main repo, its owner
/// for a linked worktree, `None` when it is not a repo.
pub fn repo_root(dir: &Path) -> Option<PathBuf> {
    match classify(dir)? {
        RepoKind::Main => Some(normalize(dir)),
        RepoKind::LinkedWorktree { main } => Some(main),
    }
}

/// Finds every repo at or below `root`, up to `max_depth` folders down.
///
/// Does not look inside repos, so submodules and vendored repos are not
/// listed. Linked worktrees are replaced by their main repo, even when that
/// repo lives outside `root`. The result is sorted and has no duplicates.
pub fn scan(root: &Path, max_depth: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    walk(root, max_depth, &mut found);
    found.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    found.dedup();
    found
}

fn walk(dir: &Path, depth_left: usize, found: &mut Vec<PathBuf>) {
    if let Some(repo) = repo_root(dir) {
        found.push(repo);
        return;
    }
    if depth_left == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue; // Also skips symlinks and junctions, which can loop.
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name.starts_with('$') || SKIP_DIRS.contains(&name.as_ref()) {
            continue;
        }
        walk(&entry.path(), depth_left - 1, found);
    }
}

/// An absolute path with `.`/`..` resolved and no `\?\` prefix on Windows.
pub fn normalize(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_repo(dir: &Path) {
        fs::create_dir_all(dir.join(".git/worktrees")).unwrap();
        fs::write(
            dir.join(".git/HEAD"),
            "ref: refs/heads/main
",
        )
        .unwrap();
    }

    fn mk_linked(dir: &Path, main: &Path, id: &str) {
        let gitdir = main.join(".git/worktrees").join(id);
        fs::create_dir_all(&gitdir).unwrap();
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
    }

    #[test]
    fn linked_worktrees_collapse_into_their_main_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = normalize(tmp.path());
        mk_repo(&root.join("develop"));
        mk_linked(&root.join("main"), &root.join("develop"), "main");
        mk_linked(&root.join("staging"), &root.join("develop"), "staging");
        fs::create_dir_all(root.join("leftover/src")).unwrap();

        assert_eq!(scan(&root, DEFAULT_MAX_DEPTH), vec![root.join("develop")]);
        assert_eq!(
            classify(&root.join("main")),
            Some(RepoKind::LinkedWorktree {
                main: root.join("develop")
            })
        );
        assert_eq!(repo_root(&root.join("staging")), Some(root.join("develop")));
        assert_eq!(repo_root(&root.join("leftover")), None);
    }

    #[test]
    fn scan_stops_at_repos_and_skips_heavy_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let root = normalize(tmp.path());
        mk_repo(&root.join("a"));
        mk_repo(&root.join("a/vendor/inner")); // inside a repo: not listed
        mk_repo(&root.join("group/b"));
        mk_repo(&root.join("node_modules/c"));
        mk_repo(&root.join(".hidden/d"));
        mk_repo(&root.join("x/y/z/deep"));

        assert_eq!(scan(&root, 2), vec![root.join("a"), root.join("group/b")]);
        assert_eq!(scan(&root, 4).len(), 3); // root, x, y, z, then deep
    }

    #[test]
    fn submodule_style_git_file_is_a_main_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = normalize(tmp.path());
        fs::create_dir_all(root.join("super/.git/modules/sub")).unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub/.git"), "gitdir: ../super/.git/modules/sub\n").unwrap();
        assert_eq!(classify(&root.join("sub")), Some(RepoKind::Main));
    }
}
