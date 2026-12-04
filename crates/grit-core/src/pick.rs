//! Which rows of a list are picked: one with a click, more with Ctrl-click,
//! or a range with Shift-click, as in a file manager. Rows are kept by what
//! they are, such as a commit id, not by where they are in the list.

use std::borrow::Borrow;
use std::collections::HashSet;
use std::hash::Hash;

#[derive(Debug, Clone)]
pub struct Picks<T> {
    picked: HashSet<T>,
    /// Where a Shift-click range starts: the row last clicked on its own or
    /// with Ctrl.
    anchor: Option<T>,
}

impl<T> Default for Picks<T> {
    fn default() -> Self {
        Self {
            picked: HashSet::new(),
            anchor: None,
        }
    }
}

impl<T: Eq + Hash + Clone> Picks<T> {
    /// A plain click: picks only `item`.
    pub fn only(&mut self, item: T) {
        self.picked.clear();
        self.picked.insert(item.clone());
        self.anchor = Some(item);
    }

    pub fn clear(&mut self) {
        self.picked.clear();
        self.anchor = None;
    }

    /// A Ctrl-click: adds `item`, or takes it off unless it is the last one.
    /// Says whether `item` is picked now.
    pub fn toggle(&mut self, item: T) -> bool {
        if self.picked.contains(&item) {
            if self.picked.len() > 1 {
                self.picked.remove(&item);
                return false;
            }
            return true;
        }
        self.picked.insert(item.clone());
        self.anchor = Some(item);
        true
    }

    /// A Shift-click: picks every item of `order` from the anchor to `to`,
    /// both included, and nothing else. The anchor stays, so the next
    /// Shift-click makes a new range from the same row. With no anchor in
    /// `order`, picks only `to`.
    pub fn range(&mut self, to: &T, order: impl IntoIterator<Item = T>) {
        let Some(anchor) = self.anchor.clone() else {
            self.only(to.clone());
            return;
        };
        let mut picked = HashSet::new();
        let mut inside = false;
        let mut done = false;
        for item in order {
            let ends = (item == anchor) as u8 + (&item == to) as u8;
            if ends > 0 || inside {
                picked.insert(item);
            }
            // Both ends on one row: a range of one.
            if ends == 2 || (ends == 1 && inside) {
                done = true;
                break;
            }
            if ends == 1 {
                inside = true;
            }
        }
        if !done {
            self.only(to.clone());
            return;
        }
        self.picked = picked;
    }

    /// Picks exactly `items`, as after Select all or after the picked rows
    /// moved to another list. The anchor stays if it is one of them.
    pub fn set(&mut self, items: impl IntoIterator<Item = T>) {
        self.picked = items.into_iter().collect();
        if self
            .anchor
            .as_ref()
            .is_some_and(|a| !self.picked.contains(a))
        {
            self.anchor = None;
        }
    }

    /// Takes off the rows `keep` says no to, as when they left the list.
    pub fn retain(&mut self, keep: impl Fn(&T) -> bool) {
        self.picked.retain(|item| keep(item));
        if self.anchor.as_ref().is_some_and(|a| !keep(a)) {
            self.anchor = None;
        }
    }

    /// Whether `item` is picked. Takes a borrowed form, such as a `&str`
    /// for picks of `String`.
    pub fn contains<Q: Hash + Eq + ?Sized>(&self, item: &Q) -> bool
    where
        T: Borrow<Q>,
    {
        self.picked.contains(item)
    }

    pub fn len(&self) -> usize {
        self.picked.len()
    }

    pub fn is_empty(&self) -> bool {
        self.picked.is_empty()
    }

    /// The picked items in the order of `order`, which has every row.
    pub fn in_order(&self, order: impl IntoIterator<Item = T>) -> Vec<T> {
        order
            .into_iter()
            .filter(|item| self.picked.contains(item))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROWS: [char; 6] = ['a', 'b', 'c', 'd', 'e', 'f'];

    fn picked(picks: &Picks<char>) -> String {
        picks.in_order(ROWS).into_iter().collect()
    }

    #[test]
    fn a_click_picks_one_and_ctrl_click_adds_or_takes_off() {
        let mut picks = Picks::default();
        picks.only('b');
        assert_eq!(picked(&picks), "b");
        assert!(picks.toggle('d'));
        assert!(picks.toggle('a'));
        assert_eq!(picked(&picks), "abd");
        assert!(!picks.toggle('b'));
        assert_eq!(picked(&picks), "ad");
        picks.only('e');
        assert_eq!(picked(&picks), "e");
    }

    #[test]
    fn ctrl_click_never_takes_off_the_last_pick() {
        let mut picks = Picks::default();
        picks.only('c');
        assert!(picks.toggle('c'));
        assert_eq!(picked(&picks), "c");
    }

    #[test]
    fn shift_click_picks_the_range_from_the_last_click_either_way() {
        let mut picks = Picks::default();
        picks.only('c');
        picks.range(&'e', ROWS);
        assert_eq!(picked(&picks), "cde");
        // The anchor stays on c, so this range replaces the last one.
        picks.range(&'a', ROWS);
        assert_eq!(picked(&picks), "abc");
        picks.range(&'c', ROWS);
        assert_eq!(picked(&picks), "c");
        // Ctrl-click moves the anchor.
        picks.toggle('f');
        picks.range(&'d', ROWS);
        assert_eq!(picked(&picks), "def");
    }

    #[test]
    fn shift_click_covers_only_the_rows_shown() {
        let mut picks = Picks::default();
        picks.only('b');
        // A search shows only some rows.
        picks.range(&'f', ['b', 'd', 'f']);
        assert_eq!(picked(&picks), "bdf");
        // The anchor is not shown: start again from the clicked row.
        picks.range(&'e', ['c', 'e']);
        assert_eq!(picked(&picks), "e");
    }

    #[test]
    fn set_and_retain_keep_the_anchor_only_while_it_is_picked() {
        let mut picks = Picks::default();
        picks.only('b');
        picks.set(['a', 'b', 'c']);
        picks.range(&'d', ROWS);
        assert_eq!(picked(&picks), "bcd");
        // b leaves the list: the next range starts again from the row.
        picks.retain(|&row| row != 'b');
        assert_eq!(picked(&picks), "cd");
        picks.range(&'e', ROWS);
        assert_eq!(picked(&picks), "e");
        picks.only('a');
        picks.set(['e', 'f']);
        picks.range(&'c', ROWS);
        assert_eq!(picked(&picks), "c");
    }

    #[test]
    fn shift_click_with_nothing_picked_picks_the_clicked_row() {
        let mut picks = Picks::default();
        picks.range(&'d', ROWS);
        assert_eq!(picked(&picks), "d");
        assert_eq!(picks.len(), 1);
    }
}
