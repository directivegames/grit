//! Submodules as work folders of their own, for the repo list: each one opens
//! like a repo, under the work folder that holds it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::status::git;

/// How deep submodules inside submodules are read. Real projects stop well
/// before this; it only guards against a loop.
const MAX_DEPTH: usize = 8;

/// A submodule of a work folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submodule {
    /// Its folder.
    pub path: PathBuf,
    /// Its path inside the parent work folder, with `/`, as in `.gitmodules`.
    pub name: String,
    /// Checked out. One that is not has no work folder to open yet.
    pub initialized: bool,
    /// The submodules inside it, once it is checked out.
    pub children: Vec<Submodule>,
}

impl Submodule {
    /// This submodule and every one inside it.
    pub fn flatten(&self) -> impl Iterator<Item = &Submodule> {
        let mut stack = vec![self];
        std::iter::from_fn(move || {
            let next = stack.pop()?;
            stack.extend(next.children.iter().rev());
            Some(next)
        })
    }
}

/// The submodules of the work folder at `folder`, by path, each with the
/// submodules inside it. Empty when there are none.
pub fn submodules(folder: &Path) -> Result<Vec<Submodule>> {
    read(folder, 0)
}

fn read(folder: &Path, depth: usize) -> Result<Vec<Submodule>> {
    let repo = gix::open(folder).with_context(|| format!("cannot open {}", folder.display()))?;
    let Some(modules) = repo
        .submodules()
        .with_context(|| format!("cannot read the submodules of {}", folder.display()))?
    else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for module in modules {
        let Ok(name) = module.path() else { continue };
        let name = name.to_string();
        let path = folder_of(folder, &name);
        let initialized = module.state().is_ok_and(|s| s.worktree_checkout);
        let children = if initialized && depth < MAX_DEPTH {
            read(&path, depth + 1).unwrap_or_default()
        } else {
            Vec::new()
        };
        out.push(Submodule {
            path,
            name,
            initialized,
            children,
        });
    }
    out.sort_by_key(|m| m.name.to_lowercase());
    Ok(out)
}

/// The folder of the submodule at `name` (a path with `/`) inside the work
/// folder `parent`. The repo list and the refs tree both find a submodule's
/// row by this path, so they must agree on it.
pub fn folder_of(parent: &Path, name: &str) -> PathBuf {
    let path = name
        .split('/')
        .filter(|part| !part.is_empty())
        .fold(parent.to_path_buf(), |path, part| path.join(part));
    crate::scan::normalize(&path)
}

/// Clones and checks out the submodule `name` of `folder`, at the commit the
/// parent records, with the submodules inside it:
/// `git submodule update --init --recursive -- <name>`.
pub fn initialize(folder: &Path, name: &str) -> Result<()> {
    if name.starts_with('-') {
        bail!("{name} is not a submodule path");
    }
    git(
        folder,
        &["submodule", "update", "--init", "--recursive", "--", name],
        None,
    )
    .with_context(|| format!("cannot initialize {name} in {}", folder.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(["-c", "protocol.file.allow=always"])
            .args([
                "-c",
                "user.name=Grit Test",
                "-c",
                "user.email=grit@example.com",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn repo_with_file(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        run(dir, &["init", "-q", "-b", "main"]);
        fs::write(dir.join("a.txt"), "a\n").unwrap();
        run(dir, &["add", "a.txt"]);
        run(dir, &["commit", "-qm", "first"]);
    }

    #[test]
    fn lists_nested_submodules_and_initializes_one_that_is_not_checked_out() {
        let tmp = tempfile::tempdir().unwrap();
        let root = crate::scan::normalize(tmp.path());
        let (inner, lib, app) = (root.join("inner"), root.join("lib"), root.join("app"));
        repo_with_file(&inner);
        repo_with_file(&lib);
        run(&lib, &["submodule", "-q", "add", "../inner", "deps/inner"]);
        run(&lib, &["commit", "-qm", "inner"]);
        repo_with_file(&app);
        run(&app, &["submodule", "-q", "add", "../lib", "libs/lib"]);
        run(&app, &["commit", "-qm", "lib"]);
        run(
            &app,
            &["submodule", "-q", "update", "--init", "--recursive"],
        );

        let found = submodules(&app).unwrap();
        assert_eq!(found.len(), 1);
        let lib_module = &found[0];
        assert_eq!(lib_module.name, "libs/lib");
        assert_eq!(lib_module.path, app.join("libs").join("lib"));
        assert!(lib_module.initialized);
        assert_eq!(lib_module.children.len(), 1);
        assert_eq!(lib_module.children[0].name, "deps/inner");
        let names: Vec<_> = lib_module.flatten().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["libs/lib", "deps/inner"]);

        // Not checked out, as in a clone without --recurse-submodules. Deinit
        // keeps the cloned repo in .git/modules, so initializing needs no
        // file:// clone, which git refuses by default.
        run(&app, &["submodule", "deinit", "-q", "-f", "libs/lib"]);
        let found = submodules(&app).unwrap();
        assert_eq!(found.len(), 1);
        assert!(!found[0].initialized);
        assert!(found[0].children.is_empty());

        initialize(&app, "libs/lib").unwrap();
        let found = submodules(&app).unwrap();
        assert!(found[0].initialized);
        assert!(found[0].path.join("a.txt").is_file());
    }

    #[test]
    fn a_repo_without_submodules_has_none() {
        let tmp = tempfile::tempdir().unwrap();
        repo_with_file(tmp.path());
        assert!(submodules(tmp.path()).unwrap().is_empty());
    }
}
