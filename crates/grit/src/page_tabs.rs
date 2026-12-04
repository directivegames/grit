//! The tab bars that switch pages: Repos and Pinned over the repo
//! list, and Local changes, Commits and Files over a repo. Both look the
//! same, and stand out from the panel headers under them.

use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// A tab bar with the open page's tab underlined.
pub fn bar(id: &'static str, selected: usize) -> TabBar {
    TabBar::new(id).underline().large().selected_index(selected)
}

/// A tab with `icon` before `label`, in text a size bigger than the panel
/// headers, and bold while its page is open. The label is a child, as a tab
/// sets its own label's text size. It keeps the width of its bold text, so
/// the tabs do not move when another one is picked.
pub fn tab(icon: &'static str, label: impl Into<SharedString>, selected: bool) -> Tab {
    let label = label.into();
    let shown = div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .when(selected, |this| this.font_weight(FontWeight::SEMIBOLD))
        .child(label.clone());
    Tab::new()
        .prefix(Icon::empty().path(icon))
        .aria_label(label.clone())
        .child(
            div()
                .relative()
                .text_base()
                .child(
                    div()
                        .invisible()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(label),
                )
                .child(shown),
        )
}
