//! Undo and redo. Each user action is one transaction of text changes with the selections before and after it.
//! Runs of typing or deleting merge into one step while they follow each other within a second, as lite merges its
//! undo records by time.

use crate::buffer::Pos;
use crate::selection::Selection;

/// One replacement: at `at`, `removed` was taken out and `inserted` put in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub at: Pos,
    pub removed: String,
    pub inserted: String,
}

/// What kind of action made a transaction: only typing and deleting merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Backspace,
    Delete,
    Other,
}

#[derive(Clone, Debug)]
pub struct Transaction {
    pub changes: Vec<Change>,
    pub before: (Vec<Selection>, usize),
    pub after: (Vec<Selection>, usize),
    pub kind: EditKind,
    pub time: f64,
    pub id: u64,
}

/// The seconds within which typing merges into the step before it.
pub const MERGE_SECONDS: f64 = 1.0;

#[derive(Clone, Debug)]
pub struct History {
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    next_id: u64,
    /// The state id the file on disk has, or `None` when no state in the history matches it.
    saved: Option<u64>,
    pub max_steps: usize,
}

impl Default for History {
    fn default() -> Self {
        History { undo: Vec::new(), redo: Vec::new(), next_id: 1, saved: Some(0), max_steps: 10_000 }
    }
}

impl History {
    /// The id of the current text state: 0 before any change.
    pub fn state(&self) -> u64 {
        self.undo.last().map_or(0, |t| t.id)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.state());
    }

    /// Marks the saved file as one no state here matches (the file changed on disk).
    pub fn mark_unsaved(&mut self) {
        self.saved = None;
    }

    pub fn is_dirty(&self) -> bool {
        self.saved != Some(self.state())
    }

    /// Adds `t`, merging it into the step before when both are the same run of typing or deleting.
    pub fn push(&mut self, mut t: Transaction) {
        self.redo.clear();
        if let Some(saved) = self.saved
            && self.undo.iter().all(|u| u.id != saved)
            && saved != 0
        {
            // The saved state was redo-only and is gone now.
            self.saved = None;
        }
        let id = self.next_id;
        self.next_id += 1;
        if let Some(last) = self.undo.last_mut()
            && t.kind != EditKind::Other
            && t.kind == last.kind
            && t.time - last.time < MERGE_SECONDS
            && t.before == last.after
            && Some(last.id) != self.saved
        {
            last.changes.append(&mut t.changes);
            last.after = t.after;
            last.time = t.time;
            last.id = id;
            return;
        }
        t.id = id;
        self.undo.push(t);
        if self.undo.len() > self.max_steps {
            let gone = self.undo.remove(0);
            if self.saved == Some(gone.id) {
                self.saved = None;
            }
        }
    }

    /// Ends the merge of typing into the last step, so the next action starts its own.
    pub fn seal(&mut self) {
        if let Some(last) = self.undo.last_mut() {
            last.kind = EditKind::Other;
        }
    }

    pub fn pop_undo(&mut self) -> Option<Transaction> {
        let t = self.undo.pop()?;
        Some(t)
    }

    pub fn push_redo(&mut self, t: Transaction) {
        self.redo.push(t);
    }

    pub fn pop_redo(&mut self) -> Option<Transaction> {
        self.redo.pop()
    }

    pub fn push_undone(&mut self, t: Transaction) {
        self.undo.push(t);
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.saved = Some(0);
    }
}
