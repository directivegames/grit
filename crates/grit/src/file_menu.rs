//! The part of a file's right-click menu that both file lists share: its
//! history, opening it, finding it on disk, and copying its path.

use std::path::PathBuf;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use grit_core::preview::{self, Versions};

use crate::diff_view::open_file;

/// Adds Show history, Open, Show in Explorer (Finder) and Copy path for
/// `path` in `repo`. `versions` says which version Open opens.
pub fn file_items(
    menu: PopupMenu,
    repo: PathBuf,
    path: String,
    versions: Versions,
    show_history: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenu {
    let file = preview::work_file(&repo, &path);
    let (open_repo, reveal_file, copy_file) = (repo, file.clone(), file);
    let reveal = if cfg!(target_os = "macos") {
        "Show in Finder"
    } else {
        "Show in Explorer"
    };
    menu.item(
        PopupMenuItem::new("Show history").on_click(move |_, window, cx| show_history(window, cx)),
    )
    .separator()
    .item(
        PopupMenuItem::new("Open")
            .on_click(move |_, _, cx| open_file(open_repo.clone(), versions.clone(), cx)),
    )
    .item(PopupMenuItem::new(reveal).on_click(move |_, _, cx| {
        // A deleted file is not there to point at: open its folder.
        if reveal_file.exists() {
            cx.reveal_path(&reveal_file);
        } else if let Some(folder) = reveal_file.parent().filter(|f| f.exists()) {
            cx.open_with_system(folder);
        }
    }))
    .item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(copy_file.display().to_string()));
    }))
}
