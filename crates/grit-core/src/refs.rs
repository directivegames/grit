//! Everything a repo names: local branches, remotes and their branches, tags,
//! stashes and submodules, for the refs tree beside the commit list.

use std::path::Path;

use anyhow::{Context as _, Result};
use gix::bstr::ByteSlice as _;

use crate::status::git;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refs {
    pub branches: Vec<Branch>,
    pub remotes: Vec<Remote>,
    pub tags: Vec<Tag>,
    pub stashes: Vec<Stash>,
    pub submodules: Vec<Submodule>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// Short name: `main`, `feature/x`. Under a remote, without the remote's name.
    pub name: String,
    /// The commit it points at.
    pub target: gix::ObjectId,
    /// The branch checked out in this work folder.
    pub is_head: bool,
    /// Commits to push to and to pull from its upstream. Zero for remote
    /// branches, and for a branch with no upstream.
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub url: Option<String>,
    pub branches: Vec<Branch>,
    /// Its default branch, without the remote's name: where `origin/HEAD`
    /// points. Clone sets it; a remote added by hand has none until
    /// `git remote set-head <remote> --auto`.
    pub default: Option<String>,
}

impl Remote {
    /// Whether the remote is on GitHub, for its icon.
    pub fn is_github(&self) -> bool {
        self.url
            .as_deref()
            .is_some_and(|u| u.contains("github.com"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    /// The commit the tag points at, through an annotated tag object.
    pub target: gix::ObjectId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stash {
    /// `stash@{0}` is the newest.
    pub index: usize,
    pub message: String,
    pub target: gix::ObjectId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submodule {
    pub name: String,
    pub path: String,
}

/// Reads every ref of the repo at `path`, sorted by name (stashes newest first).
pub fn refs(path: &Path) -> Result<Refs> {
    let repo = gix::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let head = repo.head_name()?.map(|n| n.as_bstr().to_string());
    let mut out = Refs::default();

    let names = repo.remote_names();
    for name in &names {
        let url = repo.find_remote(name.as_bstr()).ok().and_then(|r| {
            r.url(gix::remote::Direction::Fetch)
                .map(|u| u.to_bstring().to_string())
        });
        out.remotes.push(Remote {
            name: name.to_string(),
            url,
            branches: Vec::new(),
            default: None,
        });
    }

    let tracking = tracking(path);
    let platform = repo.references()?;
    for reference in platform.local_branches()? {
        let Ok(mut reference) = reference else {
            continue;
        };
        let full = reference.name().as_bstr().to_string();
        let Ok(id) = reference.peel_to_id() else {
            continue;
        };
        let (ahead, behind) = tracking.get(&full).copied().unwrap_or_default();
        out.branches.push(Branch {
            name: full.trim_start_matches("refs/heads/").to_string(),
            target: id.detach(),
            is_head: head.as_deref() == Some(full.as_str()),
            ahead,
            behind,
        });
    }
    for reference in platform.remote_branches()? {
        let Ok(mut reference) = reference else {
            continue;
        };
        let full = reference.name().as_bstr().to_string();
        let Some(rest) = full.strip_prefix("refs/remotes/") else {
            continue;
        };
        // The longest remote name that prefixes the ref: a remote may contain `/`.
        let Some(remote) = out
            .remotes
            .iter()
            .map(|r| r.name.clone())
            .filter(|r| rest.starts_with(&format!("{r}/")))
            .max_by_key(String::len)
        else {
            continue;
        };
        let name = &rest[remote.len() + 1..];
        if name == "HEAD" {
            // origin/HEAD is not a branch of its own: it names the default.
            let default = reference
                .target()
                .try_name()
                .map(|n| n.as_bstr().to_string())
                .and_then(|n| {
                    n.strip_prefix(&format!("refs/remotes/{remote}/"))
                        .map(Into::into)
                });
            if let Some(r) = out.remotes.iter_mut().find(|r| r.name == remote) {
                r.default = default;
            }
            continue;
        }
        let Ok(id) = reference.peel_to_id() else {
            continue;
        };
        if let Some(r) = out.remotes.iter_mut().find(|r| r.name == remote) {
            r.branches.push(Branch {
                name: name.to_string(),
                target: id.detach(),
                is_head: false,
                ahead: 0,
                behind: 0,
            });
        }
    }
    for reference in platform.tags()? {
        let Ok(mut reference) = reference else {
            continue;
        };
        let full = reference.name().as_bstr().to_string();
        let Ok(id) = reference.peel_to_id() else {
            continue;
        };
        out.tags.push(Tag {
            name: full.trim_start_matches("refs/tags/").to_string(),
            target: id.detach(),
        });
    }

    if let Ok(Some(modules)) = repo.submodules() {
        for module in modules {
            let path = module
                .path()
                .map(|p| p.to_str_lossy().into_owned())
                .unwrap_or_default();
            out.submodules.push(Submodule {
                name: module.name().to_str_lossy().into_owned(),
                path,
            });
        }
    }
    out.stashes = stashes(path);

    let by_name = |a: &String, b: &String| a.to_lowercase().cmp(&b.to_lowercase());
    out.branches.sort_by(|a, b| by_name(&a.name, &b.name));
    for remote in &mut out.remotes {
        remote.branches.sort_by(|a, b| by_name(&a.name, &b.name));
    }
    out.tags.sort_by(|a, b| by_name(&a.name, &b.name));
    out.submodules.sort_by(|a, b| by_name(&a.name, &b.name));
    Ok(out)
}

/// Commits to push and to pull for each local branch with an upstream, by
/// full ref name. git works these out faster than walking both sides here.
fn tracking(path: &Path) -> std::collections::HashMap<String, (u32, u32)> {
    let Ok(out) = git(
        path,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(upstream:track,nobracket)",
            "refs/heads",
        ],
        None,
    ) else {
        return Default::default();
    };
    String::from_utf8_lossy(&out)
        .lines()
        .filter_map(|line| {
            let (name, track) = line.split_once('\0')?;
            let counts = parse_track(track);
            (counts != (0, 0)).then(|| (name.to_string(), counts))
        })
        .collect()
}

/// Reads `%(upstream:track,nobracket)`: `ahead 2, behind 1`, `ahead 2`,
/// `behind 1`, `gone` or nothing.
fn parse_track(track: &str) -> (u32, u32) {
    let mut counts = (0, 0);
    for part in track.split(", ") {
        if let Some(n) = part.strip_prefix("ahead ") {
            counts.0 = n.parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            counts.1 = n.parse().unwrap_or(0);
        }
    }
    counts
}

/// `git stash list`, newest first. A repo with no stash has none.
pub(crate) fn stashes(path: &Path) -> Vec<Stash> {
    let Ok(out) = git(path, &["stash", "list", "--format=%H%x00%gs"], None) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out)
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let (id, message) = line.split_once('\0')?;
            Some(Stash {
                index,
                message: message.to_string(),
                target: gix::ObjectId::from_hex(id.as_bytes()).ok()?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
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

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("grit-refs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn upstream_tracking_reads_ahead_and_behind() {
        assert_eq!(parse_track("ahead 2, behind 1"), (2, 1));
        assert_eq!(parse_track("ahead 3"), (3, 0));
        assert_eq!(parse_track("behind 4"), (0, 4));
        assert_eq!(parse_track("gone"), (0, 0));
        assert_eq!(parse_track(""), (0, 0));
    }

    #[test]
    fn lists_branches_remotes_tags_and_stashes() {
        let root = temp("all");
        let origin = root.join("origin.git");
        let repo = root.join("repo");
        sh(
            &root,
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                origin.to_str().unwrap(),
            ],
        );
        sh(&root, &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
        fs::write(repo.join("a.txt"), "1\n").unwrap();
        sh(&repo, &["add", "."]);
        sh(&repo, &["commit", "-qm", "one"]);
        sh(&repo, &["branch", "feature/x"]);
        sh(&repo, &["tag", "-a", "v1.0", "-m", "release"]);
        sh(&repo, &["tag", "light"]);
        sh(
            &repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        sh(&repo, &["push", "-q", "origin", "main", "feature/x"]);
        sh(&repo, &["fetch", "-q", "origin"]);
        fs::write(repo.join("a.txt"), "2\n").unwrap();
        sh(&repo, &["stash", "push", "-q", "-m", "wip"]);

        let refs = refs(&repo).unwrap();
        let head = String::from_utf8(git(&repo, &["rev-parse", "HEAD"], None).unwrap()).unwrap();
        let head = gix::ObjectId::from_hex(head.trim().as_bytes()).unwrap();

        let names: Vec<_> = refs
            .branches
            .iter()
            .map(|b| (b.name.as_str(), b.is_head))
            .collect();
        assert_eq!(names, [("feature/x", false), ("main", true)]);
        assert_eq!(refs.remotes.len(), 1);
        assert_eq!(refs.remotes[0].name, "origin");
        assert!(!refs.remotes[0].is_github());
        let remote: Vec<_> = refs.remotes[0]
            .branches
            .iter()
            .map(|b| b.name.as_str())
            .collect();
        assert_eq!(remote, ["feature/x", "main"]);
        let tags: Vec<_> = refs.tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(tags, ["light", "v1.0"]);
        // The annotated tag is peeled to its commit.
        assert!(refs.tags.iter().all(|t| t.target == head));
        assert_eq!(refs.stashes.len(), 1);
        assert!(
            refs.stashes[0].message.contains("wip"),
            "{:?}",
            refs.stashes
        );
        assert!(refs.submodules.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn remote_default_branch_comes_from_its_head_which_clone_sets() {
        let root = temp("default");
        let origin = root.join("origin.git");
        let first = root.join("first");
        sh(
            &root,
            &["init", "-q", "-b", "trunk", first.to_str().unwrap()],
        );
        fs::write(
            first.join("a.txt"),
            "1
",
        )
        .unwrap();
        sh(&first, &["add", "."]);
        sh(&first, &["commit", "-qm", "one"]);
        sh(&first, &["branch", "dev"]);
        sh(
            &root,
            &[
                "clone",
                "-q",
                "--bare",
                first.to_str().unwrap(),
                origin.to_str().unwrap(),
            ],
        );

        // A clone knows the default.
        let cloned = root.join("cloned");
        sh(
            &root,
            &[
                "clone",
                "-q",
                origin.to_str().unwrap(),
                cloned.to_str().unwrap(),
            ],
        );
        let refs = refs(&cloned).unwrap();
        assert_eq!(refs.remotes[0].default.as_deref(), Some("trunk"));
        let names: Vec<_> = refs.remotes[0]
            .branches
            .iter()
            .map(|b| b.name.as_str())
            .collect();
        assert_eq!(names, ["dev", "trunk"], "origin/HEAD is not a branch");

        // A remote added by hand doesn't, until set-head asks the remote.
        sh(
            &first,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        sh(&first, &["fetch", "-q", "origin"]);
        let _ = std::process::Command::new("git")
            .arg("-C")
            .arg(&first)
            .args(["remote", "set-head", "origin", "--delete"])
            .output();
        assert_eq!(refs_of(&first), None);
        sh(&first, &["remote", "set-head", "origin", "--auto"]);
        assert_eq!(refs_of(&first).as_deref(), Some("trunk"));
        let _ = fs::remove_dir_all(&root);

        fn refs_of(repo: &Path) -> Option<String> {
            super::refs(repo).unwrap().remotes[0].default.clone()
        }
    }
}
