//! Marked sessions in the sidebar list: click, Ctrl+click and Shift+click, as in Explorer.

use std::collections::BTreeSet;

/// The marked sessions (positions in `store.sessions`) and where the last plain or Ctrl click was.
#[derive(Default, Debug, Clone)]
pub struct Marks {
    pub set: BTreeSet<usize>,
    pub anchor: Option<usize>,
    /// How many sessions there were when marked: a different count clears the marks.
    pub len: usize,
}

impl Marks {
    /// A click on session `i`; `order` is the order the list shows (for Shift ranges).
    pub fn click(&mut self, i: usize, ctrl: bool, shift: bool, order: &[usize]) {
        let pos = |x: usize| order.iter().position(|&o| o == x);
        if let (true, Some(a)) = (shift, self.anchor) {
            if let (Some(pa), Some(pi)) = (pos(a), pos(i)) {
                let (lo, hi) = if pa <= pi { (pa, pi) } else { (pi, pa) };
                if !ctrl {
                    self.set.clear();
                }
                self.set.extend(order[lo..=hi].iter().copied());
                return;
            }
        }
        if ctrl {
            if !self.set.remove(&i) {
                self.set.insert(i);
            }
        } else {
            self.set.clear();
            self.set.insert(i);
        }
        self.anchor = Some(i);
    }

    /// Right-click: a marked row keeps all marks, an unmarked one becomes the only mark.
    pub fn context(&mut self, i: usize) {
        if !self.set.contains(&i) {
            self.set.clear();
            self.set.insert(i);
            self.anchor = Some(i);
        }
    }

    pub fn is_marked(&self, i: usize) -> bool {
        self.set.contains(&i)
    }

    pub fn clear(&mut self) {
        self.set.clear();
        self.anchor = None;
    }

    /// Forgets the marks when the list changed length (a delete, an import, a duplicate).
    pub fn check_len(&mut self, len: usize) {
        if self.len != len {
            self.clear();
            self.len = len;
        }
    }
}

/// The names shown in the delete question: up to `max` of them, and how many more there are.
pub fn names_for_question(names: &[String], max: usize) -> (Vec<String>, usize) {
    let shown: Vec<String> = names.iter().take(max).cloned().collect();
    let more = names.len() - shown.len();
    (shown, more)
}

/// Where the session at `index` is after the sessions at `deleted` are gone (None: it was deleted).
pub fn index_after_delete(index: usize, deleted: &[usize]) -> Option<usize> {
    let gone: BTreeSet<usize> = deleted.iter().copied().collect();
    if gone.contains(&index) {
        return None;
    }
    Some(index - gone.range(..index).count())
}

/// Where the session at `index` is after another was inserted at position `at`.
pub fn index_after_insert(index: usize, at: usize) -> usize {
    if index >= at { index + 1 } else { index }
}

/// A map keyed by list position, after the entry at `deleted` left the list: its own value
/// goes, and what was kept for later positions moves up with them.
pub fn keys_after_delete<V>(map: &mut std::collections::HashMap<usize, V>, deleted: usize) {
    let old = std::mem::take(map);
    for (k, v) in old {
        match k.cmp(&deleted) {
            std::cmp::Ordering::Less => drop(map.insert(k, v)),
            std::cmp::Ordering::Equal => {}
            std::cmp::Ordering::Greater => drop(map.insert(k - 1, v)),
        }
    }
}

/// Whether a click on a row starts renaming it, as in Explorer: the row was the only marked one
/// before the click, and it was clicked `since` seconds ago: longer than a double click takes
/// (that opens the session), but not so long ago that this is a new click.
pub fn starts_rename(was_only_marked: bool, since: Option<f64>, ctrl_or_shift: bool) -> bool {
    was_only_marked && !ctrl_or_shift && since.is_some_and(|s| (0.5..=5.0).contains(&s))
}

/// The name to save after renaming, or `None` when nothing is to change.
pub fn renamed(before: &str, typed: &str) -> Option<String> {
    let typed = typed.trim();
    (!typed.is_empty() && typed != before).then(|| typed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn a_second_slow_click_on_the_only_marked_row_starts_renaming() {
        assert!(starts_rename(true, Some(0.9), false));
        // a double click opens the session instead
        assert!(!starts_rename(true, Some(0.2), false));
        // the row was not the marked one before, or other rows are marked too
        assert!(!starts_rename(false, Some(0.9), false));
        // the first click on this row
        assert!(!starts_rename(true, None, false));
        // Ctrl and Shift clicks mark rows
        assert!(!starts_rename(true, Some(0.9), true));
        // long after the first click it is a new click, not the second one
        assert!(!starts_rename(true, Some(30.0), false));
    }

    #[test]
    fn a_new_name_is_tidied_and_an_empty_or_unchanged_one_changes_nothing() {
        assert_eq!(renamed("web", "  web 2 "), Some("web 2".to_string()));
        assert_eq!(renamed("web", "web"), None);
        assert_eq!(renamed("web", "   "), None);
    }

    #[test]
    fn an_open_editor_follows_its_session_after_a_delete() {
        assert_eq!(index_after_delete(5, &[1, 3, 8]), Some(3));
        assert_eq!(index_after_delete(5, &[5, 1]), None);
        assert_eq!(index_after_delete(0, &[2]), Some(0));
        assert_eq!(index_after_delete(4, &[1, 1]), Some(3), "a repeat counts once");
    }

    #[test]
    fn an_open_editor_follows_its_session_after_an_insert() {
        assert_eq!(index_after_insert(5, 3), 6, "inserted before it");
        assert_eq!(index_after_insert(5, 5), 6, "inserted at its place");
        assert_eq!(index_after_insert(5, 6), 5, "inserted after it");
    }

    #[test]
    fn what_is_kept_per_position_follows_a_delete() {
        // tunnels A (0), B (1, running), C (2, error): A is deleted
        let mut m: std::collections::HashMap<usize, &str> = [(1, "B runs"), (2, "C failed")].into();
        keys_after_delete(&mut m, 0);
        assert_eq!(m, [(0, "B runs"), (1, "C failed")].into());
        // the deleted one's own entry goes
        let mut m: std::collections::HashMap<usize, &str> = [(0, "A"), (1, "B"), (3, "D")].into();
        keys_after_delete(&mut m, 1);
        assert_eq!(m, [(0, "A"), (2, "D")].into());
    }

    fn marked(m: &Marks) -> Vec<usize> {
        m.set.iter().copied().collect()
    }

    #[test]
    fn a_plain_click_marks_only_that_session() {
        let mut m = Marks::default();
        let order = [4, 2, 7, 1];
        m.click(2, false, false, &order);
        m.click(7, false, false, &order);
        assert_eq!(marked(&m), vec![7]);
    }

    #[test]
    fn ctrl_click_adds_and_removes() {
        let mut m = Marks::default();
        let order = [4, 2, 7, 1];
        m.click(2, false, false, &order);
        m.click(7, true, false, &order);
        assert_eq!(marked(&m), vec![2, 7]);
        m.click(2, true, false, &order);
        assert_eq!(marked(&m), vec![7]);
    }

    #[test]
    fn shift_click_marks_the_range_in_shown_order() {
        let mut m = Marks::default();
        // shown order, not index order: from 2 to 1 covers 2, 7, 1 (not 4)
        let order = [4, 2, 7, 1];
        m.click(2, false, false, &order);
        m.click(1, false, true, &order);
        assert_eq!(marked(&m), vec![1, 2, 7]);
        // backwards from the same anchor
        m.click(4, false, true, &order);
        assert_eq!(marked(&m), vec![2, 4]);
    }

    #[test]
    fn shift_click_without_anchor_marks_one() {
        let mut m = Marks::default();
        m.click(7, false, true, &[4, 2, 7]);
        assert_eq!(marked(&m), vec![7]);
    }

    #[test]
    fn right_click_keeps_marks_on_a_marked_row_only() {
        let mut m = Marks::default();
        let order = [0, 1, 2];
        m.click(0, false, false, &order);
        m.click(1, true, false, &order);
        m.context(1);
        assert_eq!(marked(&m), vec![0, 1]);
        m.context(2);
        assert_eq!(marked(&m), vec![2]);
    }

    #[test]
    fn a_changed_list_forgets_the_marks() {
        let mut m = Marks::default();
        m.check_len(5);
        m.click(3, false, false, &[0, 1, 2, 3, 4]);
        m.check_len(5);
        assert_eq!(marked(&m), vec![3]);
        m.check_len(4);
        assert!(m.set.is_empty() && m.anchor.is_none());
    }

    #[test]
    fn the_question_shows_five_names_and_the_rest_as_a_count() {
        let names: Vec<String> = (1..=8).map(|i| format!("s{i}")).collect();
        let (shown, more) = names_for_question(&names, 5);
        assert_eq!(shown, vec!["s1", "s2", "s3", "s4", "s5"]);
        assert_eq!(more, 3);
        let (shown, more) = names_for_question(&names[..2], 5);
        assert_eq!(shown.len(), 2);
        assert_eq!(more, 0);
    }
}
