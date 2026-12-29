//! Undo and redo for pages that keep their data as a whole, and the order of edits across several tables.

use eframe::egui::{self, Id};

const MAX_STEPS: usize = 100;

struct Step<T> {
    state: T,
    /// Where the edit sits among the steps of another undo list.
    at: usize,
}

/// Whole copies of a page's data, one per edit. The page does not report edits: `note` finds them.
pub struct History<T> {
    last: Option<T>,
    undo: Vec<Step<T>>,
    redo: Vec<Step<T>>,
    /// the text field or slider the newest step belongs to
    group: Option<Id>,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self { last: None, undo: Vec::new(), redo: Vec::new(), group: None }
    }
}

/// The control in use: all changes made with it in one go are one step.
pub fn control(ctx: &egui::Context) -> Option<Id> {
    ctx.dragged_id().or_else(|| ctx.memory(|m| m.focused()))
}

impl<T: Clone> History<T> {
    /// Looks for an edit since the last call. True if there was one.
    pub fn note(&mut self, same: impl Fn(&T) -> bool, now: impl FnOnce() -> T, group: Option<Id>, at: usize) -> bool {
        let Some(last) = &self.last else {
            self.last = Some(now());
            return false;
        };
        let going_on = group.is_some() && group == self.group;
        if same(last) {
            if !going_on {
                self.group = None;
            }
            return false;
        }
        let before = self.last.replace(now());
        if !going_on || self.undo.is_empty() {
            self.undo.extend(before.map(|state| Step { state, at }));
            if self.undo.len() > MAX_STEPS {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.group = group;
        true
    }

    /// The state before the newest edit (`back`) or after the newest undone one. Call `note` first.
    pub fn step(&mut self, back: bool) -> Option<T> {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Step { state, at } = from.pop()?;
        to.extend(self.last.replace(state.clone()).map(|state| Step { state, at }));
        self.group = None;
        Some(state)
    }

    /// The data changed, but not by an edit.
    pub fn settle(&mut self, now: T) {
        self.last = Some(now);
    }

    pub fn is_at(&self, same: impl Fn(&T) -> bool) -> bool {
        self.last.as_ref().is_some_and(same)
    }

    pub fn undo_at(&self) -> Option<usize> {
        self.undo.last().map(|s| s.at)
    }

    pub fn redo_at(&self) -> Option<usize> {
        self.redo.last().map(|s| s.at)
    }

    pub fn clear_redo(&mut self) {
        self.redo.clear();
    }
}

/// Which table each edit was made in, for a page that edits several with their own undo.
pub struct Order<K> {
    undo: Vec<K>,
    redo: Vec<K>,
}

impl<K> Default for Order<K> {
    fn default() -> Self {
        Self { undo: Vec::new(), redo: Vec::new() }
    }
}

impl<K: Copy + PartialEq> Order<K> {
    /// Notes the edits made since the last call. `tables`: their undo steps, and whether they can redo.
    pub fn sync(&mut self, tables: &[(K, usize, bool)]) {
        for &(table, n, can_redo) in tables {
            let known = self.undo.iter().filter(|t| **t == table).count();
            for _ in known..n {
                self.undo.push(table);
                self.redo.clear();
            }
            for _ in n..known {
                let at = self.undo.iter().rposition(|t| *t == table).expect("counted above");
                self.undo.remove(at);
            }
            if !can_redo {
                self.redo.retain(|t| *t != table);
            }
        }
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The table whose turn it is. The caller undoes or redoes one step there.
    pub fn step(&mut self, back: bool) -> Option<K> {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let table = from.pop()?;
        to.push(table);
        Some(table)
    }
}
