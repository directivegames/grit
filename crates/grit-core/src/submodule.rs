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

/// Checks out submodule `name` of `folder` at the commit the parent records,
/// cloning it first if needed, with the submodules inside it. `None` does
/// every submodule: `git submodule update --init --recursive [-- <name>]`.
pub fn update(folder: &Path, name: Option<&str>) -> Result<()> {
    run_for(
        folder,
        &["submodule", "update", "--init", "--recursive"],
        name,
    )
}

/// Copies the URL in `.gitmodules` to the repo's config and to the
/// submodule, after the URL changed: `git submodule sync --recursive`.
pub fn sync(folder: &Path, name: Option<&str>) -> Result<()> {
    run_for(folder, &["submodule", "sync", "--recursive"], name)
}

/// Clones `url` into `path` inside `folder` and adds it as a submodule. A
/// repo already at `path` is added as it is.
pub fn add(folder: &Path, url: &str, path: &str) -> Result<()> {
    if url.trim().is_empty() || path.trim().is_empty() {
        bail!("a submodule needs a URL and a path");
    }
    git(folder, &["submodule", "add", "--", url, path], None)
        .with_context(|| format!("cannot add {url} as {path} in {}", folder.display()))?;
    Ok(())
}

/// Removes submodule `name` from `folder`: its work folder, its entry in
/// `.gitmodules` and the index, and its clone under `.git/modules`.
/// Uncommitted changes inside it are lost. The removal is staged, to commit.
pub fn remove(folder: &Path, name: &str) -> Result<()> {
    check_path(name)?;
    let repo = gix::open(folder).with_context(|| format!("cannot open {}", folder.display()))?;
    let modules = repo.git_dir().join("modules");
    let clone = repo
        .submodules()
        .ok()
        .flatten()
        .into_iter()
        .flatten()
        .find(|m| m.path().is_ok_and(|p| p == name))
        .and_then(|m| m.git_dir().ok());
    git(
        folder,
        &["submodule", "deinit", "--force", "--", name],
        None,
    )
    .with_context(|| format!("cannot remove {name}"))?;
    git(folder, &["rm", "--force", "--", name], None)
        .with_context(|| format!("cannot remove {name}"))?;
    // Only ever delete inside .git/modules.
    if let Some(clone) = clone.filter(|c| c.starts_with(&modules) && c.is_dir()) {
        std::fs::remove_dir_all(&clone)
            .with_context(|| format!("cannot delete {}", clone.display()))?;
    }
    Ok(())
}

/// The folder a submodule from `url` goes in when none is given, as
/// `git clone` names it: the last part of the URL without `.git`.
pub fn folder_from_url(url: &str) -> String {
    let last = url
        .trim()
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\', ':'])
        .next()
        .unwrap_or_default();
    last.strip_suffix(".git").unwrap_or(last).to_string()
}

fn run_for(folder: &Path, args: &[&str], name: Option<&str>) -> Result<()> {
    let mut all = args.to_vec();
    if let Some(name) = name {
        check_path(name)?;
        all.extend(["--", name]);
    }
    git(folder, &all, None)
        .with_context(|| format!("git {} failed in {}", args[..2].join(" "), folder.display()))?;
    Ok(())
}

fn check_path(name: &str) -> Result<()> {
    if name.is_empty() || name.starts_with('-') {
        bail!("{name} is not a submodule path");
    }
    Ok(())
}

/// A row in the repo list under a work folder: a folder that submodules sit
/// in, or a submodule.
#[derive(Debug, PartialEq, Eq)]
pub enum Entry<'a> {
    Folder {
        /// Its path inside the work folder, with `/`.
        path: String,
        /// The name to show. A folder that holds only one folder shows as
        /// one row, such as `libs/vendor`.
        label: String,
        entries: Vec<Entry<'a>>,
    },
    Module {
        /// The last part of its path.
        label: String,
        module: &'a Submodule,
    },
}

/// Lays `modules` out by the folders in their paths, so
/// `external/a` and `external/b` sit in an `external` folder. Folders come
/// first, then submodules, each in the order they were found.
pub fn by_folder(modules: &[Submodule]) -> Vec<Entry<'_>> {
    let items = modules
        .iter()
        .map(|module| (module.name.trim_matches('/'), module))
        .collect();
    group(items, "")
}

fn group<'a>(items: Vec<(&'a str, &'a Submodule)>, prefix: &str) -> Vec<Entry<'a>> {
    let mut folders: Vec<(&str, Vec<(&'a str, &'a Submodule)>)> = Vec::new();
    let mut modules = Vec::new();
    for (rest, module) in items {
        match rest.split_once('/') {
            Some((head, tail)) => match folders.iter_mut().find(|(name, _)| *name == head) {
                Some((_, inside)) => inside.push((tail, module)),
                None => folders.push((head, vec![(tail, module)])),
            },
            None => modules.push(Entry::Module {
                label: rest.to_string(),
                module,
            }),
        }
    }
    let mut out: Vec<Entry<'a>> = folders
        .into_iter()
        .map(|(name, inside)| {
            let mut path = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            };
            let mut label = name.to_string();
            let mut entries = group(inside, &path);
            if let [Entry::Folder { .. }] = entries.as_slice()
                && let Some(Entry::Folder {
                    path: inner_path,
                    label: inner_label,
                    entries: inner,
                }) = entries.pop()
            {
                label = format!("{label}/{inner_label}");
                path = inner_path;
                entries = inner;
            }
            Entry::Folder {
                path,
                label,
                entries,
            }
        })
        .collect();
    out.extend(modules);
    out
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

        update(&app, Some("libs/lib")).unwrap();
        let found = submodules(&app).unwrap();
        assert!(found[0].initialized);
        assert!(found[0].path.join("a.txt").is_file());
        sync(&app, None).unwrap();

        remove(&app, "libs/lib").unwrap();
        assert!(submodules(&app).unwrap().is_empty());
        assert!(!app.join("libs").join("lib").exists());
        assert!(
            !app.join(".git")
                .join("modules")
                .join("libs")
                .join("lib")
                .exists()
        );
        assert!(remove(&app, "--force").is_err());
    }

    #[test]
    fn folder_from_url_takes_the_last_part_without_git() {
        assert_eq!(folder_from_url("https://github.com/owner/repo.git"), "repo");
        assert_eq!(folder_from_url("git@github.com:owner/tool.git/"), "tool");
        assert_eq!(folder_from_url("../lib"), "lib");
        assert_eq!(folder_from_url(" "), "");
    }

    #[test]
    fn add_a_repo_already_in_the_work_folder_as_a_submodule() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("app");
        repo_with_file(&app);
        // Git refuses file:// clones by default, so add a repo that is
        // already in place; the URL is only recorded.
        repo_with_file(&app.join("vendor").join("x"));
        add(&app, "https://example.com/x.git", "vendor/x").unwrap();
        let found = submodules(&app).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "vendor/x");
        assert!(found[0].initialized);
        assert!(add(&app, " ", "vendor/y").is_err());
    }

    #[test]
    fn a_repo_without_submodules_has_none() {
        let tmp = tempfile::tempdir().unwrap();
        repo_with_file(tmp.path());
        assert!(submodules(tmp.path()).unwrap().is_empty());
    }

    #[test]
    fn submodules_sit_in_the_folders_of_their_paths() {
        let module = |name: &str| Submodule {
            path: PathBuf::from(name),
            name: name.to_string(),
            initialized: true,
            children: Vec::new(),
        };
        let modules = [
            module("external-references/react-three-fiber"),
            module("tool"),
            module("external-references/three.js"),
            module("libs/vendor/zlib"),
            module("libs/vendor/png"),
        ];
        let shape = |entries: &[Entry]| -> Vec<String> {
            fn walk(entries: &[Entry], depth: usize, out: &mut Vec<String>) {
                for entry in entries {
                    match entry {
                        Entry::Folder {
                            path,
                            label,
                            entries,
                        } => {
                            out.push(format!("{}{label}/ ({path})", "  ".repeat(depth)));
                            walk(entries, depth + 1, out);
                        }
                        Entry::Module { label, module } => {
                            out.push(format!("{}{label} = {}", "  ".repeat(depth), module.name));
                        }
                    }
                }
            }
            let mut out = Vec::new();
            walk(entries, 0, &mut out);
            out
        };
        assert_eq!(
            shape(&by_folder(&modules)),
            [
                "external-references/ (external-references)",
                "  react-three-fiber = external-references/react-three-fiber",
                "  three.js = external-references/three.js",
                "libs/vendor/ (libs/vendor)",
                "  zlib = libs/vendor/zlib",
                "  png = libs/vendor/png",
                "tool = tool",
            ]
        );
    }
}
