//! The part of a file's right-click menu that both file lists share: its
//! history, opening it, comparing it in the diff tool, finding it on disk,
//! and copying its path.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use grit_core::preview::{self, Versions};

use crate::diff_view::open_file;

/// Opens a change in the user's diff tool, from a file's right-click menu.
pub type DiffTool = Rc<dyn Fn(&mut Window, &mut App)>;

/// Adds Show history, Open, Open in diff tool (when `diff` is given), Show
/// in Explorer (Finder) and Copy path for `path` in `repo`. `versions` says
/// which version Open opens.
pub fn file_items(
    menu: PopupMenu,
    repo: PathBuf,
    path: String,
    versions: Versions,
    show_history: impl Fn(&mut Window, &mut App) + 'static,
    diff: Option<DiffTool>,
) -> PopupMenu {
    let reveal_file = preview::work_file(&repo, &path);
    let copy_repo = repo.clone();
    let open_repo = repo;
    let reveal = if cfg!(target_os = "macos") {
        "Show in Finder"
    } else {
        "Show in Explorer"
    };
    let menu = menu
        .item(
            PopupMenuItem::new("Show history")
                .on_click(move |_, window, cx| show_history(window, cx)),
        )
        .separator()
        .item(
            PopupMenuItem::new("Open")
                .on_click(move |_, _, cx| open_file(open_repo.clone(), versions.clone(), cx)),
        );
    let menu = match diff {
        Some(diff) => menu.item(
            PopupMenuItem::new("Open in diff tool").on_click(move |_, window, cx| diff(window, cx)),
        ),
        None => menu,
    };
    menu.item(PopupMenuItem::new(reveal).on_click(move |_, _, cx| {
        // A deleted file is not there to point at: open its folder.
        if reveal_file.exists() {
            cx.reveal_path(&reveal_file);
        } else if let Some(folder) = reveal_file.parent().filter(|f| f.exists()) {
            cx.open_with_system(folder);
        }
    }))
    .item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
        copy_paths(&copy_repo, std::slice::from_ref(&path), cx);
    }))
}

/// Puts the full paths of `paths` in `repo` on the clipboard, one per line.
pub fn copy_paths(repo: &Path, paths: &[String], cx: &mut App) {
    let text = paths
        .iter()
        .map(|p| preview::work_file(repo, p).display().to_string())
        .collect::<Vec<_>>()
        .join(
            "
",
        );
    cx.write_to_clipboard(ClipboardItem::new_string(text));
}
