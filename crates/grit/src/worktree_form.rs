//! The New worktree dialog. The repo list opens it on a repo or worktree,
//! and the refs tree on a branch.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use grit_core::worktree::{self, Checkout};

use crate::form::{Form, open_form};

/// Asks for a branch and a folder, then runs `git worktree add` in `here`
/// (the work folder the user picked it on) off the UI thread. `main` is the
/// repo's main work folder: an empty folder box puts the new worktree
/// beside it. `branch` fills the branch box and makes it an existing
/// branch; without one, the dialog starts on a new branch from `here`'s
/// HEAD. `done` gets the new folder or the error, on the UI thread.
pub fn new_worktree(
    main: PathBuf,
    here: PathBuf,
    branch: Option<String>,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(Result<PathBuf, String>, &mut App) + 'static,
) {
    let done = std::rc::Rc::new(done);
    let new_branch = branch.is_none();
    open_form(
        Form {
            title: "New worktree".into(),
            note: Some(
                format!(
                    "A new branch starts at what {} has checked out. Leave the folder empty to put it beside {}.",
                    folder_name(&here),
                    folder_name(&main),
                )
                .into(),
            ),
            fields: vec![
                ("Branch".into(), branch.unwrap_or_default()),
                ("Folder".into(), String::new()),
            ],
            check: Some(("Make a new branch".into(), new_branch)),
            ok: "Create worktree".into(),
        },
        window,
        cx,
        move |values, new_branch, cx| {
            let branch = values.first().cloned().unwrap_or_default();
            if branch.is_empty() {
                return false;
            }
            let folder = match values.get(1).map(String::as_str) {
                None | Some("") => worktree::default_folder(&main, &branch),
                // A relative folder is beside the repo, as git would put it
                // if run from the repo's parent.
                Some(text) => {
                    let path = PathBuf::from(text);
                    if path.is_absolute() {
                        path
                    } else {
                        main.parent().unwrap_or(&main).join(path)
                    }
                }
            };
            let checkout = if new_branch {
                Checkout::NewBranch {
                    name: branch,
                    from: "HEAD".into(),
                }
            } else {
                Checkout::Branch(branch)
            };
            let here = here.clone();
            let task = cx.background_spawn(async move {
                worktree::add(&here, &folder, &checkout)
                    .map(|()| grit_core::scan::normalize(&folder))
                    .map_err(|err| format!("{err:#}"))
            });
            let done = done.clone();
            cx.spawn(async move |cx| {
                let result = task.await;
                cx.update(|cx| done(result, cx));
            })
            .detach();
            true
        },
    );
}

fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}
