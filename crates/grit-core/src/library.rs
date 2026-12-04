//! The list of tracked repos, as shown in the left pane, and where it is saved.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::scan::{self, DEFAULT_MAX_DEPTH};

/// One row at the top level of the left pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Entry {
    /// A repo added on its own.
    Repo { path: PathBuf },
    /// A folder that was added as a whole. `repos` is what the last scan
    /// found, less what was removed from the list.
    Group {
        name: String,
        path: PathBuf,
        repos: Vec<PathBuf>,
        /// Repos and folders inside it that were removed from the list, so
        /// a rescan leaves them out. They stay on disk.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hidden: Vec<PathBuf>,
    },
}

impl Entry {
    pub fn path(&self) -> &Path {
        match self {
            Entry::Repo { path } | Entry::Group { path, .. } => path,
        }
    }
}

/// What [`Library::add`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Added {
    Repo(PathBuf),
    /// A folder was scanned. `new` counts repos that were not tracked before.
    Group {
        path: PathBuf,
        found: usize,
        new: usize,
    },
    AlreadyTracked(PathBuf),
}

/// The tracked repos, in the order the user added them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Library {
    pub entries: Vec<Entry>,
    /// Repos and folders on the Pinned tab, in the order they were pinned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<PathBuf>,
}

impl Library {
    /// The file the library is saved to: `<config dir>/grit/library.json`.
    /// The first time, it is copied from where grit kept it while it was
    /// called twig, so the repo list survives the rename.
    pub fn default_file() -> Result<PathBuf> {
        let dir = dirs::config_dir().context("no config folder for this user")?;
        let file = dir.join("grit").join("library.json");
        let old = dir.join("twig").join("library.json");
        if !file.exists() && old.is_file() {
            let _ = fs::create_dir_all(dir.join("grit"));
            let _ = fs::copy(&old, &file);
        }
        Ok(file)
    }

    /// Reads the library from `file`. A missing file is an empty library.
    pub fn load(file: &Path) -> Result<Self> {
        match fs::read_to_string(file) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("bad library file {}", file.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err).with_context(|| format!("cannot read {}", file.display())),
        }
    }

    /// Writes the library to `file`, through a temp file so a crash never leaves half a file.
    pub fn save(&self, file: &Path) -> Result<()> {
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = file.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        fs::rename(&tmp, file).with_context(|| format!("cannot write {}", file.display()))
    }

    /// True when `repo` shows anywhere in the pane, on its own or in a group.
    pub fn contains_repo(&self, repo: &Path) -> bool {
        self.entries.iter().any(|entry| match entry {
            Entry::Repo { path } => same_path(path, repo),
            Entry::Group { repos, .. } => repos.iter().any(|r| same_path(r, repo)),
        })
    }

    /// Adds a dropped folder.
    ///
    /// - A repo, or a linked worktree, adds its main repo.
    /// - Any other folder is scanned and added as a group of the repos inside
    ///   it. Dropping a folder that is already a group scans it again.
    /// - A repo or folder that was removed from a group comes back into it.
    pub fn add(&mut self, dropped: &Path) -> Result<Added> {
        if !dropped.is_dir() {
            bail!("{} is not a folder", dropped.display());
        }
        let repo = scan::repo_root(dropped);
        let target = repo.clone().unwrap_or_else(|| scan::normalize(dropped));
        if let Some(group) = self.unhide(&target) {
            let added = self.scan_in(&group)?;
            return Ok(match repo {
                Some(repo) => Added::Repo(repo),
                None => added,
            });
        }
        self.scan_in(dropped)
    }

    /// [`Self::add`], leaving out what was removed from a group.
    fn scan_in(&mut self, dropped: &Path) -> Result<Added> {
        if let Some(repo) = scan::repo_root(dropped) {
            if self.contains_repo(&repo) {
                return Ok(Added::AlreadyTracked(repo));
            }
            self.entries.push(Entry::Repo { path: repo.clone() });
            return Ok(Added::Repo(repo));
        }

        let path = scan::normalize(dropped);
        let existing = self
            .entries
            .iter()
            .position(|e| matches!(e, Entry::Group { .. }) && same_path(e.path(), &path));
        let hidden = match existing.map(|ix| &self.entries[ix]) {
            Some(Entry::Group { hidden, .. }) => hidden.clone(),
            _ => Vec::new(),
        };
        let repos: Vec<PathBuf> = scan::scan(&path, DEFAULT_MAX_DEPTH)
            .into_iter()
            .filter(|r| !hidden.iter().any(|h| is_within(r, h)))
            .collect();
        if repos.is_empty() {
            bail!("no git repos in {}", path.display());
        }
        let found = repos.len();
        let new = repos.iter().filter(|r| !self.contains_repo(r)).count();
        // A repo tracked on its own moves into the group, so it shows once.
        self.entries.retain(
            |e| !matches!(e, Entry::Repo { path } if repos.iter().any(|r| same_path(r, path))),
        );
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let group = Entry::Group {
            name,
            path: path.clone(),
            repos,
            hidden,
        };
        match existing {
            Some(index) => self.entries[index] = group,
            None => self.entries.push(group),
        }
        Ok(Added::Group { path, found, new })
    }

    /// Scans every group's folder again, as if each were dropped again, so
    /// repos added or removed on disk show up. Takes off the list a repo that
    /// is no longer a repo, and a group whose folder is gone or holds no
    /// repos now, and unpins what no longer shows. Returns what it took off.
    pub fn rescan(&mut self) -> Vec<PathBuf> {
        let mut dropped = Vec::new();
        self.entries.retain(|e| match e {
            Entry::Repo { path } if scan::repo_root(path).is_none() => {
                dropped.push(path.clone());
                false
            }
            _ => true,
        });
        let groups: Vec<PathBuf> = self
            .entries
            .iter()
            .filter(|e| matches!(e, Entry::Group { .. }))
            .map(|e| e.path().to_path_buf())
            .collect();
        for path in groups {
            if !path.is_dir() || self.scan_in(&path).is_err() {
                self.entries.retain(|e| !same_path(e.path(), &path));
                dropped.push(path);
            }
        }
        let pinned = std::mem::take(&mut self.pinned);
        self.pinned = pinned
            .into_iter()
            .filter(|p| self.contains_repo(p) || !self.repos_in(p).is_empty())
            .collect();
        dropped
    }

    /// Takes `path` off the list: a top-level repo or group, or a repo or
    /// folder inside a group. Nothing on disk changes. A group left with no
    /// repos goes too. Returns false when `path` is not on the list.
    pub fn remove(&mut self, path: &Path) -> bool {
        let removed = self.remove_entry(path);
        if removed {
            self.pinned.retain(|p| !is_within(p, path));
        }
        removed
    }

    fn remove_entry(&mut self, path: &Path) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| !same_path(e.path(), path));
        if self.entries.len() != before {
            return true;
        }
        let mut removed = false;
        for entry in &mut self.entries {
            if let Entry::Group {
                path: root,
                repos,
                hidden,
                ..
            } = entry
                && is_within(path, root)
                && repos.iter().any(|r| is_within(r, path))
            {
                repos.retain(|r| !is_within(r, path));
                hidden.push(path.to_path_buf());
                removed = true;
            }
        }
        self.entries
            .retain(|e| !matches!(e, Entry::Group { repos, .. } if repos.is_empty()));
        removed
    }

    /// Whether the repo or folder at `path` is on the Pinned tab.
    pub fn is_pinned(&self, path: &Path) -> bool {
        self.pinned.iter().any(|p| same_path(p, path))
    }

    /// Whether `path` is pinned or inside a pinned folder.
    pub fn is_under_pin(&self, path: &Path) -> bool {
        path.ancestors().any(|a| self.is_pinned(a))
    }

    /// Puts a repo or folder on the Pinned tab, last. False if it was there.
    pub fn pin(&mut self, path: &Path) -> bool {
        if self.is_pinned(path) {
            return false;
        }
        self.pinned.push(path.to_path_buf());
        true
    }

    /// Takes a repo or folder off the Pinned tab. False if it was not there.
    pub fn unpin(&mut self, path: &Path) -> bool {
        let before = self.pinned.len();
        self.pinned.retain(|p| !same_path(p, path));
        self.pinned.len() != before
    }

    /// The repos of the groups that are inside `folder`, for a pinned folder.
    pub fn repos_in(&self, folder: &Path) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter_map(|e| match e {
                Entry::Group { repos, .. } => Some(repos),
                Entry::Repo { .. } => None,
            })
            .flatten()
            .filter(|r| is_within(r, folder))
            .cloned()
            .collect()
    }

    /// Forgets that `target`, or anything inside it, was removed from a
    /// group. Returns that group's folder.
    fn unhide(&mut self, target: &Path) -> Option<PathBuf> {
        let mut found = None;
        for entry in &mut self.entries {
            if let Entry::Group {
                path: root, hidden, ..
            } = entry
                && hidden.iter().any(|h| is_within(h, target))
            {
                hidden.retain(|h| !is_within(h, target));
                found = Some(root.clone());
            }
        }
        found
    }
}

/// Whether `path` is `folder` or inside it, comparing as [`same_path`] does.
fn is_within(path: &Path, folder: &Path) -> bool {
    let mut path = Some(path);
    while let Some(p) = path {
        if same_path(p, folder) {
            return true;
        }
        path = p.parent();
    }
    false
}

/// Windows paths are case-insensitive; compare them that way everywhere.
fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_repo(dir: &Path) {
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(
            dir.join(".git").join("HEAD"),
            "ref: refs/heads/main
",
        )
        .unwrap();
    }

    #[test]
    fn dropping_a_repo_then_its_parent_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = scan::normalize(tmp.path());
        mk_repo(&root.join("a"));
        mk_repo(&root.join("b"));
        let mut lib = Library::default();

        assert_eq!(
            lib.add(&root.join("a")).unwrap(),
            Added::Repo(root.join("a"))
        );
        assert_eq!(
            lib.add(&root.join("a")).unwrap(),
            Added::AlreadyTracked(root.join("a"))
        );

        let added = lib.add(&root).unwrap();
        assert_eq!(
            added,
            Added::Group {
                path: root.clone(),
                found: 2,
                new: 1
            }
        );
        assert_eq!(lib.entries.len(), 1, "repo a moved into the group");
        assert!(lib.contains_repo(&root.join("b")));

        mk_repo(&root.join("c"));
        let added = lib.add(&root).unwrap();
        assert_eq!(
            added,
            Added::Group {
                path: root.clone(),
                found: 3,
                new: 1
            }
        );
        assert_eq!(lib.entries.len(), 1, "dropping the folder again rescans it");

        mk_repo(&root.join("sub").join("d"));
        assert!(lib.rescan().is_empty());
        assert!(
            lib.contains_repo(&root.join("sub").join("d")),
            "rescan finds new repos"
        );
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(lib.rescan(), vec![root.clone()], "a missing folder goes");
        assert!(lib.entries.is_empty());
    }

    #[test]
    fn rescan_drops_repos_that_are_no_longer_repos() {
        let tmp = tempfile::tempdir().unwrap();
        let root = scan::normalize(tmp.path());
        mk_repo(&root.join("kept"));
        mk_repo(&root.join("broken"));
        mk_repo(&root.join("gone"));
        mk_repo(&root.join("group").join("x"));
        let mut lib = Library::default();
        for name in ["kept", "broken", "gone", "group"] {
            lib.add(&root.join(name)).unwrap();
        }
        lib.pin(&root.join("broken"));
        lib.pin(&root.join("kept"));

        // What a half-deleted repo looks like: a .git folder with no HEAD.
        fs::remove_file(root.join("broken").join(".git").join("HEAD")).unwrap();
        fs::remove_dir_all(root.join("gone")).unwrap();
        fs::remove_dir_all(root.join("group").join("x").join(".git")).unwrap();
        assert_eq!(
            lib.rescan(),
            vec![root.join("broken"), root.join("gone"), root.join("group")]
        );
        assert_eq!(
            lib.entries,
            vec![Entry::Repo {
                path: root.join("kept")
            }]
        );
        assert_eq!(lib.pinned, vec![root.join("kept")]);
        assert!(root.join("broken").is_dir(), "nothing on disk is deleted");
    }

    #[test]
    fn removing_inside_a_group_keeps_it_out_of_rescans_and_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let root = scan::normalize(tmp.path());
        mk_repo(&root.join("a"));
        mk_repo(&root.join("sub").join("b"));
        mk_repo(&root.join("sub").join("c"));
        let mut lib = Library::default();
        lib.add(&root).unwrap();

        assert!(lib.remove(&root.join("a")));
        assert!(!lib.contains_repo(&root.join("a")));
        assert!(
            root.join("a").join(".git").is_dir(),
            "the repo stays on disk"
        );
        assert!(lib.remove(&root.join("sub")));
        assert!(lib.entries.is_empty(), "a group with no repos left goes");

        let mut lib = Library::default();
        lib.add(&root).unwrap();
        lib.remove(&root.join("sub"));
        assert!(lib.rescan().is_empty());
        assert!(
            !lib.contains_repo(&root.join("sub").join("b")),
            "rescan keeps it out"
        );
        assert!(lib.contains_repo(&root.join("a")));
        assert!(!lib.remove(&root.join("elsewhere")));

        // Dropping a removed folder again brings it back into its group.
        assert!(matches!(
            lib.add(&root.join("sub")).unwrap(),
            Added::Group { .. }
        ));
        assert!(lib.contains_repo(&root.join("sub").join("c")));
        assert_eq!(lib.entries.len(), 1);
    }

    #[test]
    fn pins_keep_their_order_and_go_when_their_repo_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = scan::normalize(tmp.path());
        mk_repo(&root.join("a"));
        mk_repo(&root.join("sub").join("b"));
        mk_repo(&root.join("sub").join("c"));
        let mut lib = Library::default();
        lib.add(&root).unwrap();

        assert!(lib.pin(&root.join("sub")));
        assert!(lib.pin(&root.join("a")));
        assert!(!lib.pin(&root.join("a")), "pinning twice does nothing");
        assert_eq!(lib.pinned, vec![root.join("sub"), root.join("a")]);
        assert_eq!(
            lib.repos_in(&root.join("sub")),
            vec![root.join("sub").join("b"), root.join("sub").join("c")]
        );

        assert!(lib.unpin(&root.join("sub")));
        assert!(!lib.is_pinned(&root.join("sub")));
        assert!(lib.is_pinned(&root.join("a")));

        lib.pin(&root.join("sub").join("b"));
        lib.remove(&root.join("sub"));
        assert_eq!(
            lib.pinned,
            vec![root.join("a")],
            "removing unpins what was inside"
        );
        assert!(root.join("sub").join("b").join(".git").is_dir());
    }

    #[test]
    fn folder_without_repos_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(Library::default().add(tmp.path()).is_err());
    }

    #[test]
    fn save_and_load_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("nested/library.json");
        assert_eq!(Library::load(&file).unwrap(), Library::default());

        let lib = Library {
            entries: vec![
                Entry::Repo {
                    path: "C:/r".into(),
                },
                Entry::Group {
                    name: "g".into(),
                    path: "C:/g".into(),
                    repos: vec!["C:/g/x".into()],
                    hidden: vec!["C:/g/y".into()],
                },
            ],
            pinned: vec!["C:/g/x".into()],
        };
        lib.save(&file).unwrap();
        assert_eq!(Library::load(&file).unwrap(), lib);
    }
}
