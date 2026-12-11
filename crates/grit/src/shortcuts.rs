//! The list of keyboard shortcuts that Ctrl+/ shows.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

use crate::zoom::upx;

/// Every shortcut, in groups, written with Ctrl. On macOS Ctrl becomes ⌘,
/// except for the keys that stay on Ctrl there.
const GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "Remotes",
        &[
            ("Ctrl+Shift+F", "Fetch"),
            ("Ctrl+Shift+L", "Pull"),
            ("Ctrl+Shift+R", "Rebase"),
            ("Ctrl+Shift+P", "Push"),
        ],
    ),
    (
        "Moving around",
        &[
            (
                "Ctrl+P",
                "Go to a repo: filter the list, Enter opens the first",
            ),
            (
                "Ctrl+F",
                "Search the commits from the commit list, else filter the repos or refs",
            ),
            (
                "Ctrl+Left, Ctrl+Right",
                "Panel to the left or right: repos, refs, changes or commits",
            ),
            ("Ctrl+Tab", "Back to the repo open before"),
            (
                "Ctrl+1 to Ctrl+4",
                "Repos or Pinned; Local changes, Commits, Files or Stats",
            ),
            ("Tab, Shift+Tab", "The repo's next or previous tab"),
            (
                "Arrows, Page Up/Down, Home, End",
                "Move through the list you clicked last",
            ),
            (
                "Up, Down, Enter, Esc",
                "Move through a right-click menu, run the item, close it",
            ),
        ],
    ),
    (
        "Repos and refs",
        &[(
            "Ctrl+C",
            "Copy the picked repo's, worktree's or branch's name",
        )],
    ),
    (
        "Changes",
        &[
            (
                "Ctrl-click, Shift-click, Ctrl+A",
                "Pick one more file, a range, or the whole list",
            ),
            (
                "Shift+Up, Shift+Down",
                "Make the picked range longer or shorter",
            ),
            ("Enter", "Stage or unstage the picked files"),
            ("Delete", "Discard or remove what is picked (asks first)"),
            ("Ctrl+C", "Copy the picked files' paths"),
            ("Ctrl+D", "Compare the file in your diff tool"),
            ("Ctrl+Enter", "Commit"),
        ],
    ),
    (
        "Commits",
        &[
            (
                "Ctrl-click, Shift-click",
                "Pick one more commit, or a range",
            ),
            (
                "Shift+Up, Shift+Down",
                "Make the picked range longer or shorter",
            ),
            ("Ctrl+C", "Copy the picked commits' hashes and messages"),
            ("Ctrl+D", "Compare a commit's file in your diff tool"),
            ("Ctrl+Shift+B", "Every branch, or only the current one"),
        ],
    ),
    (
        "View",
        &[
            ("F5", "Read the repo again"),
            ("Ctrl+Shift+T", "Themes"),
            ("Ctrl+Shift+E", crate::app::REVEAL),
            ("Ctrl+Shift+G", "Open on the remote's website"),
            ("Ctrl+`", "Show or hide the terminal"),
            ("Ctrl and + / − / 0", "Bigger, smaller, normal size"),
            ("Ctrl+/", "This list"),
        ],
    ),
];

/// `keys` as the user's system writes them: ⌘ for Ctrl on macOS, apart from
/// Ctrl+Tab and Ctrl+`, which stay on Ctrl there.
pub fn label(keys: &str) -> String {
    if cfg!(target_os = "macos") && !keys.contains("Tab") && !keys.contains('`') {
        keys.replace("Ctrl+", "⌘").replace("Ctrl ", "⌘ ")
    } else {
        keys.to_string()
    }
}

/// A button's tooltip with its shortcut after it: `Fetch (Ctrl+Shift+F)`.
pub fn tip(what: &str, keys: &str) -> SharedString {
    format!("{what} ({})", label(keys)).into()
}

/// Shows the shortcut list. Escape or a click outside closes it.
pub fn show(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, _, cx| {
        let theme = cx.theme();
        let groups = GROUPS.iter().map(|(heading, rows)| {
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(*heading),
                )
                .children(rows.iter().map(|(keys, what)| {
                    h_flex()
                        .gap_3()
                        .text_sm()
                        .child(
                            div()
                                .flex_none()
                                .w(upx(190.))
                                .font_family(theme.mono_font_family.clone())
                                .child(label(keys)),
                        )
                        .child(div().flex_1().min_w_0().child(*what))
                }))
        });
        dialog
            .title("Keyboard shortcuts")
            .w(upx(560.))
            .overlay_closable(true)
            .child(v_flex().gap_4().children(groups))
    });
}
