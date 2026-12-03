//! Back and forward through the folders a file list has shown, as in a browser: opening a
//! folder adds a step and forgets what lay ahead; going back keeps the way forward.

/// How many steps back are kept.
const KEPT: usize = 50;

pub struct Trail<T> {
    back: Vec<T>,
    forward: Vec<T>,
}

impl<T> Default for Trail<T> {
    fn default() -> Self {
        Trail { back: vec![], forward: vec![] }
    }
}

impl<T: PartialEq + Clone> Trail<T> {
    /// The list shows `to` instead of `from` because the person opened it (not by a step back
    /// or forward). Showing the same folder again is no step.
    pub fn visited(&mut self, from: &T, to: &T) {
        if from == to {
            return;
        }
        self.back.push(from.clone());
        if self.back.len() > KEPT {
            self.back.remove(0);
        }
        self.forward.clear();
    }

    /// Where a step back (or `forward`) leads, if there is one.
    pub fn next(&self, forward: bool) -> Option<&T> {
        if forward { self.forward.last() } else { self.back.last() }
    }

    /// Takes the step: `current` becomes the way in the other direction.
    pub fn step(&mut self, forward: bool, current: &T) -> Option<T> {
        let (from, to) = if forward { (&mut self.forward, &mut self.back) } else { (&mut self.back, &mut self.forward) };
        let target = from.pop()?;
        to.push(current.clone());
        Some(target)
    }

    /// The folder a step would lead to is gone: leave it out.
    pub fn forget(&mut self, forward: bool) {
        if forward {
            self.forward.pop();
        } else {
            self.back.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> String {
        x.to_string()
    }

    #[test]
    fn back_leads_through_the_opened_folders_and_forward_returns() {
        let mut t = Trail::default();
        t.visited(&s("/"), &s("/a"));
        t.visited(&s("/a"), &s("/a/b"));
        assert_eq!(t.step(false, &s("/a/b")), Some(s("/a")));
        assert_eq!(t.step(false, &s("/a")), Some(s("/")));
        assert_eq!(t.step(false, &s("/")), None, "nothing further back");
        assert_eq!(t.step(true, &s("/")), Some(s("/a")));
        assert_eq!(t.step(true, &s("/a")), Some(s("/a/b")));
        assert_eq!(t.step(true, &s("/a/b")), None, "nothing further ahead");
    }

    #[test]
    fn opening_a_folder_after_going_back_forgets_the_way_forward() {
        let mut t = Trail::default();
        t.visited(&s("/"), &s("/a"));
        assert_eq!(t.step(false, &s("/a")), Some(s("/")));
        assert_eq!(t.next(true), Some(&s("/a")));
        t.visited(&s("/"), &s("/c"));
        assert_eq!(t.next(true), None);
        assert_eq!(t.step(false, &s("/c")), Some(s("/")));
    }

    #[test]
    fn the_same_folder_again_is_no_step() {
        let mut t = Trail::default();
        t.visited(&s("/a"), &s("/a"));
        assert_eq!(t.next(false), None);
    }

    #[test]
    fn a_folder_that_is_gone_is_left_out() {
        let mut t = Trail::default();
        t.visited(&s("/"), &s("/gone"));
        t.visited(&s("/gone"), &s("/b"));
        t.forget(false);
        assert_eq!(t.step(false, &s("/b")), Some(s("/")));
    }

    #[test]
    fn only_the_last_steps_are_kept() {
        let mut t = Trail::default();
        for i in 0..KEPT + 10 {
            t.visited(&i, &(i + 1));
        }
        let mut steps = 0;
        let mut at = KEPT + 10;
        while let Some(to) = t.step(false, &at) {
            at = to;
            steps += 1;
        }
        assert_eq!((steps, at), (KEPT, 10));
    }
}
