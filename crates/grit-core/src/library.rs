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
    /// A folder that was added as a whole. `repos` is what the last scan found.
    Group {
        name: String,
        path: PathBuf,
        repos: Vec<PathBuf>,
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
    pub fn add(&mut self, dropped: &Path) -> Result<Added> {
        if !dropped.is_dir() {
            bail!("{} is not a folder", dropped.display());
        }
        if let Some(repo) = scan::repo_root(dropped) {
            if self.contains_repo(&repo) {
                return Ok(Added::AlreadyTracked(repo));
            }
            self.entries.push(Entry::Repo { path: repo.clone() });
            return Ok(Added::Repo(repo));
        }

        let path = scan::normalize(dropped);
        let repos = scan::scan(&path, DEFAULT_MAX_DEPTH);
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
        };
        let existing = self
            .entries
            .iter()
            .position(|e| matches!(e, Entry::Group { .. }) && same_path(e.path(), &path));
        match existing {
            Some(index) => self.entries[index] = group,
            None => self.entries.push(group),
        }
        Ok(Added::Group { path, found, new })
    }

    /// Scans every group's folder again, as if each were dropped again, so
    /// repos added or removed on disk show up. A group whose folder is gone
    /// or now holds no repos is left as it was. Returns the scans that failed.
    pub fn rescan(&mut self) -> Vec<String> {
        let groups: Vec<PathBuf> = self
            .entries
            .iter()
            .filter(|e| matches!(e, Entry::Group { .. }))
            .map(|e| e.path().to_path_buf())
            .collect();
        groups
            .iter()
            .filter_map(|path| self.add(path).err().map(|err| format!("{err:#}")))
            .collect()
    }

    /// Removes the top-level entry at `path`. Returns false when there is none.
    pub fn remove(&mut self, path: &Path) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| !same_path(e.path(), path));
        self.entries.len() != before
    }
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
        assert_eq!(lib.rescan().len(), 1, "a missing folder is reported");
        assert!(lib.contains_repo(&root.join("a")), "and its group is kept");

        assert!(lib.remove(&root));
        assert!(lib.entries.is_empty());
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
                },
            ],
        };
        lib.save(&file).unwrap();
        assert_eq!(Library::load(&file).unwrap(), lib);
    }
}
