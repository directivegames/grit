//! Keyboard movement shared by every list in grit, so the same keys do the
//! same thing in the repo tree, the refs tree, the commits, a commit's files,
//! the local changes and the diff.

use gpui_kit::base::actions::{SelectDown, SelectUp};
use gpui_kit::component::input::{Enter, MoveDown};
use gpui_kit::component::tree::TreeState;
use gpui_kit::*;

/// Where a key moves the selection in a list of `len` rows: Up and Down by
/// one row, Page Up and Page Down by `page` rows, Home and End to the ends.
/// It never wraps around. `None` for any other key, or an empty list.
pub fn step(key: &str, current: Option<usize>, len: usize, page: usize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let at = current.unwrap_or(0).min(last);
    let next = match key {
        "up" => at.saturating_sub(1),
        "down" if current.is_none() => 0,
        "down" => at + 1,
        "pageup" => at.saturating_sub(page),
        "pagedown" => at + page,
        "home" => 0,
        "end" => last,
        _ => return None,
    };
    Some(next.min(last))
}

/// How many rows Page Up and Page Down move in a list: one fewer than fit on
/// screen, so the row you were on stays in view.
pub fn page(scroll: &UniformListScrollHandle, len: usize) -> usize {
    const FALLBACK: usize = 10;
    let Some(size) = scroll.0.borrow().last_item_size else {
        return FALLBACK;
    };
    let total = f32::from(size.contents.height);
    if len == 0 || total <= 0. {
        return FALLBACK;
    }
    let rows = f32::from(size.item.height) / (total / len as f32);
    (rows.floor() as usize).saturating_sub(1).max(1)
}

/// Gives a tree the list keys: Up and Down stop at the ends instead of
/// wrapping around, and Page Up, Page Down, Home and End work as they do in
/// every other list. `filter` is the box above the tree: Up on the top row
/// goes back to it. The keys are left alone while focus is elsewhere inside,
/// such as in a row's right-click menu, so they move through that instead.
pub fn tree_keys(el: Div, tree: &Entity<TreeState>, filter: Option<FocusHandle>) -> Div {
    let (up, down, keys) = (tree.downgrade(), tree.downgrade(), tree.downgrade());
    el.capture_action(move |_: &SelectUp, window, cx| {
        if !tree_focused(&up, window, cx) {
            return;
        }
        cx.stop_propagation();
        let at_top = up
            .upgrade()
            .is_none_or(|tree| tree.read(cx).selected_index().unwrap_or(0) == 0);
        match &filter {
            Some(filter) if at_top => window.focus(filter, cx),
            _ => move_tree(&up, "up", cx),
        }
    })
    .capture_action(move |_: &SelectDown, window, cx| {
        if !tree_focused(&down, window, cx) {
            return;
        }
        cx.stop_propagation();
        move_tree(&down, "down", cx);
    })
    .on_key_down(move |event, window, cx| {
        let key = event.keystroke.key.as_str();
        if matches!(key, "pageup" | "pagedown" | "home" | "end") && tree_focused(&keys, window, cx)
        {
            cx.stop_propagation();
            move_tree(&keys, key, cx);
        }
    })
}

/// Lets Down and Enter in a filter box go to the tree under it, so the keys
/// reach what the filter found. With nothing picked yet, the first row is.
pub fn filter_keys(el: Div, tree: &Entity<TreeState>) -> Div {
    filter_keys_to(el, tree, None)
}

/// Like [`filter_keys`], but Enter picks the first row whose id `pick`
/// accepts, such as the first repo the filter found.
pub fn filter_keys_to(el: Div, tree: &Entity<TreeState>, pick: Option<fn(&str) -> bool>) -> Div {
    let (down, enter) = (tree.downgrade(), tree.downgrade());
    el.capture_action(move |_: &MoveDown, window, cx| {
        cx.stop_propagation();
        enter_tree(&down, None, window, cx);
    })
    .capture_action(move |_: &Enter, window, cx| {
        cx.stop_propagation();
        enter_tree(&enter, pick, window, cx);
    })
}

fn enter_tree(
    tree: &WeakEntity<TreeState>,
    pick: Option<fn(&str) -> bool>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(tree) = tree.upgrade() else {
        return;
    };
    tree.update(cx, |tree, cx| {
        let target = match pick {
            Some(pick) => (0..)
                .map_while(|ix| tree.entry(ix).map(|entry| (ix, pick(&entry.item().id))))
                .find_map(|(ix, picked)| picked.then_some(ix)),
            None if tree.selected_index().is_none() && tree.entry(0).is_some() => Some(0),
            None => None,
        };
        if let Some(ix) = target {
            tree.set_selected_index(Some(ix), cx);
            tree.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
    });
    let handle = tree.read(cx).focus_handle(cx);
    window.focus(&handle, cx);
}

/// Whether the tree itself has focus, not something inside it.
fn tree_focused(tree: &WeakEntity<TreeState>, window: &Window, cx: &App) -> bool {
    tree.upgrade()
        .is_some_and(|tree| tree.read(cx).focus_handle(cx).is_focused(window))
}

fn move_tree(tree: &WeakEntity<TreeState>, key: &str, cx: &mut App) {
    let _ = tree.update(cx, |tree, cx| {
        let len = tree_len(tree);
        let page = page(tree.scroll_handle(), len);
        if let Some(ix) = step(key, tree.selected_index(), len, page) {
            tree.set_selected_index(Some(ix), cx);
            tree.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
    });
}

/// The number of visible rows. The tree does not say, so look for the end.
fn tree_len(tree: &TreeState) -> usize {
    let mut high = 1;
    while tree.entry(high - 1).is_some() {
        high *= 2;
    }
    // Row `high / 2 - 1` exists (or high is 1) and row `high - 1` does not.
    let mut low = high / 2;
    while low < high {
        let mid = (low + high) / 2;
        if tree.entry(mid).is_some() {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    low
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn keys_move_within_the_list_and_never_wrap() {
        assert_eq!(step("up", Some(0), 5, 2), Some(0));
        assert_eq!(step("down", Some(4), 5, 2), Some(4));
        assert_eq!(step("down", Some(1), 5, 2), Some(2));
        assert_eq!(step("pagedown", Some(1), 5, 2), Some(3));
        assert_eq!(step("pagedown", Some(3), 5, 2), Some(4));
        assert_eq!(step("pageup", Some(1), 5, 2), Some(0));
        assert_eq!(step("home", Some(3), 5, 2), Some(0));
        assert_eq!(step("end", Some(0), 5, 2), Some(4));
    }

    #[test]
    fn down_with_nothing_selected_picks_the_first_row() {
        assert_eq!(step("down", None, 5, 2), Some(0));
        assert_eq!(step("end", None, 5, 2), Some(4));
    }

    #[test]
    fn other_keys_and_empty_lists_do_nothing() {
        assert_eq!(step("left", Some(1), 5, 2), None);
        assert_eq!(step("down", None, 0, 2), None);
    }
}
