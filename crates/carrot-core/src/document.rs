//! A document: the buffer, its selections and its history, with every editing action of the editor. Every action
//! works on all selections at once.

use crate::buffer::{Buffer, Pos, end_of_insert, sorted};
use crate::history::{Change, EditKind, History, Transaction};
use crate::selection::{Selection, normalize};
use crate::text::{self, class_of, indent_len, is_word_char, next_word_end, prev_word_start, word_at};

/// How a document indents: one tab, or `width` spaces. `width` is also the tab width it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Indent {
    pub use_tabs: bool,
    pub width: usize,
}

impl Default for Indent {
    fn default() -> Self {
        Indent { use_tabs: false, width: 4 }
    }
}

impl Indent {
    pub fn unit(&self) -> String {
        if self.use_tabs { "\t".to_owned() } else { " ".repeat(self.width.max(1)) }
    }
}

/// A move of the caret, for [`Document::move_cursors`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    /// The first non-blank char of the line, or the line's start when already there.
    Home,
    LineStart,
    End,
    DocStart,
    DocEnd,
    /// The previous blank line.
    ParagraphUp,
    /// The next blank line.
    ParagraphDown,
}

/// Vertical motion, which depends on how the view lays lines out (wrapping, proportional glyphs).
pub trait VerticalNav {
    /// The position `rows` visual rows below `pos` (above when negative), at the horizontal place `goal` (else the
    /// place of `pos`); returns it with the goal to keep.
    fn vertical(&self, buffer: &Buffer, pos: Pos, goal: Option<f32>, rows: isize) -> (Pos, f32);
}

/// Vertical motion over unwrapped lines, with visual columns as the goal.
pub struct PlainNav {
    pub tab_width: usize,
}

impl VerticalNav for PlainNav {
    fn vertical(&self, buffer: &Buffer, pos: Pos, goal: Option<f32>, rows: isize) -> (Pos, f32) {
        let goal = goal.unwrap_or_else(|| text::visual_col(buffer.line(pos.line), pos.col, self.tab_width) as f32);
        let line = pos.line as isize + rows;
        if line < 0 {
            return (Pos::new(0, 0), goal);
        }
        if line as usize >= buffer.len_lines() {
            return (buffer.end(), goal);
        }
        let line = line as usize;
        let col = text::col_for_visual(buffer.line(line), goal.round() as usize, self.tab_width);
        (Pos::new(line, col), goal)
    }
}

/// Lines a change replaced, for the highlighter: from `line`, `removed` lines went and `added` came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineChange {
    pub line: usize,
    pub removed: usize,
    pub added: usize,
}

const PAIRS: [(char, char); 6] = [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('\'', '\''), ('`', '`')];

#[derive(Clone, Debug)]
pub struct Document {
    buffer: Buffer,
    sels: Vec<Selection>,
    primary: usize,
    history: History,
    pending: Option<Transaction>,
    line_changes: Vec<LineChange>,
    revision: u64,
    time: f64,
    pub indent: Indent,
    /// Typing replaces the char after the caret.
    pub overwrite: bool,
    /// Typing an opening bracket or quote adds its closing one.
    pub auto_pairs: bool,
}

impl Default for Document {
    fn default() -> Self {
        Document::new("")
    }
}

impl Document {
    pub fn new(text: &str) -> Self {
        Document {
            buffer: Buffer::from_text(text),
            sels: vec![Selection::cursor(Pos::default())],
            primary: 0,
            history: History::default(),
            pending: None,
            line_changes: Vec::new(),
            revision: 0,
            time: 0.0,
            indent: Indent::default(),
            overwrite: false,
            auto_pairs: false,
        }
    }

    // ---- State ----

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn text(&self) -> String {
        self.buffer.text()
    }

    pub fn line(&self, line: usize) -> &str {
        self.buffer.line(line)
    }

    pub fn len_lines(&self) -> usize {
        self.buffer.len_lines()
    }

    pub fn selections(&self) -> &[Selection] {
        &self.sels
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    pub fn primary(&self) -> Selection {
        self.sels[self.primary]
    }

    /// Counts every text change; caches compare it.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn is_dirty(&self) -> bool {
        self.history.is_dirty()
    }

    pub fn mark_saved(&mut self) {
        self.history.mark_saved();
        self.history.seal();
    }

    pub fn mark_unsaved(&mut self) {
        self.history.mark_unsaved();
    }

    /// The clock that undo merging reads, in seconds.
    pub fn set_time(&mut self, time: f64) {
        self.time = time;
    }

    /// The line changes since the last call, for the highlighter.
    pub fn take_line_changes(&mut self) -> Vec<LineChange> {
        std::mem::take(&mut self.line_changes)
    }

    /// Replaces the whole text as one undo step, keeping the carets near where they were.
    pub fn replace_all_text(&mut self, text: &str) {
        let old = self.buffer.text();
        if old == text {
            return;
        }
        // Keep the shared prefix and suffix, so carets before and after the difference stay.
        let prefix = old.bytes().zip(text.bytes()).take_while(|(a, b)| a == b).count();
        let prefix = floor_char(&old, prefix).min(floor_char(text, prefix));
        let max_suffix = (old.len() - prefix).min(text.len() - prefix);
        let mut suffix = old.bytes().rev().zip(text.bytes().rev()).take(max_suffix).take_while(|(a, b)| a == b).count();
        while !old.is_char_boundary(old.len() - suffix) || !text.is_char_boundary(text.len() - suffix) {
            suffix -= 1;
        }
        let start = self.buffer.pos_of_offset(prefix);
        let end = self.buffer.pos_of_offset(old.len() - suffix);
        self.begin(EditKind::Other);
        self.replace(start..end, &text[prefix..text.len() - suffix]);
        self.commit();
    }

    /// Replaces the text and forgets the history: a freshly loaded file.
    pub fn reset_text(&mut self, text: &str) {
        let lines = self.buffer.len_lines();
        self.buffer = Buffer::from_text(text);
        self.history.clear();
        self.pending = None;
        self.revision += 1;
        self.line_changes.push(LineChange { line: 0, removed: lines, added: self.buffer.len_lines() });
        let sels = self.sels.iter().map(|s| Selection::new(self.buffer.clamp(s.anchor), self.buffer.clamp(s.head))).collect();
        self.set_selections(sels, self.primary);
    }

    // ---- Transactions ----

    fn begin(&mut self, kind: EditKind) {
        if self.pending.is_none() {
            self.pending = Some(Transaction {
                changes: Vec::new(),
                before: (self.sels.clone(), self.primary),
                after: (Vec::new(), 0),
                kind,
                time: self.time,
                id: 0,
            });
        }
    }

    fn commit(&mut self) {
        self.primary = normalize(&mut self.sels, self.primary);
        if let Some(mut t) = self.pending.take()
            && !t.changes.is_empty()
        {
            t.after = (self.sels.clone(), self.primary);
            self.history.push(t);
        }
    }

    /// Replaces `range` with `text`, records it in the open transaction and moves every selection with the text.
    /// Returns where the new text ends.
    fn replace(&mut self, range: std::ops::Range<Pos>, text: &str) -> Pos {
        let (a, b) = sorted(self.buffer.clamp(range.start), self.buffer.clamp(range.end));
        if a == b && text.is_empty() {
            return a;
        }
        let removed = self.buffer.remove(a..b);
        let c = self.buffer.insert(a, text);
        self.revision += 1;
        self.line_changes.push(LineChange { line: a.line, removed: b.line - a.line, added: c.line - a.line });
        for sel in &mut self.sels {
            sel.anchor = map_pos(sel.anchor, a, b, c);
            sel.head = map_pos(sel.head, a, b, c);
        }
        if let Some(t) = &mut self.pending {
            t.changes.push(Change { at: a, removed, inserted: text.to_owned() });
        }
        c
    }

    /// Runs `f` once per selection, from the last to the first, in one transaction.
    fn each(&mut self, kind: EditKind, mut f: impl FnMut(&mut Self, usize)) {
        self.begin(kind);
        for i in (0..self.sels.len()).rev() {
            f(self, i);
        }
        self.commit();
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn undo(&mut self) -> bool {
        let Some(t) = self.history.pop_undo() else { return false };
        for change in t.changes.iter().rev() {
            let end = end_of_insert(change.at, &change.inserted);
            self.raw_replace(change.at, end, &change.removed);
        }
        self.sels = t.before.0.clone();
        self.primary = t.before.1;
        self.clamp_selections();
        self.history.push_redo(t);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(t) = self.history.pop_redo() else { return false };
        for change in &t.changes {
            let end = end_of_insert(change.at, &change.removed);
            self.raw_replace(change.at, end, &change.inserted);
        }
        self.sels = t.after.0.clone();
        self.primary = t.after.1;
        self.clamp_selections();
        self.history.push_undone(t);
        true
    }

    fn raw_replace(&mut self, a: Pos, b: Pos, text: &str) {
        self.buffer.remove(a..b);
        let c = self.buffer.insert(a, text);
        self.revision += 1;
        self.line_changes.push(LineChange { line: a.line, removed: b.line - a.line, added: c.line - a.line });
    }

    fn clamp_selections(&mut self) {
        for sel in &mut self.sels {
            sel.anchor = self.buffer.clamp(sel.anchor);
            sel.head = self.buffer.clamp(sel.head);
        }
        self.primary = normalize(&mut self.sels, self.primary);
    }

    /// Ends the current typing run, so the next keystroke starts a new undo step.
    pub fn seal_undo(&mut self) {
        self.history.seal();
    }

    // ---- Selections ----

    pub fn set_selections(&mut self, sels: Vec<Selection>, primary: usize) {
        self.sels = sels;
        self.primary = primary;
        self.clamp_selections();
    }

    pub fn set_cursor(&mut self, pos: Pos) {
        self.set_selections(vec![Selection::cursor(pos)], 0);
    }

    pub fn set_selection(&mut self, anchor: Pos, head: Pos) {
        self.set_selections(vec![Selection::new(anchor, head)], 0);
    }

    /// Adds a selection and makes it the primary one.
    pub fn add_selection(&mut self, sel: Selection) {
        self.sels.push(sel);
        let primary = self.sels.len() - 1;
        self.primary = primary;
        self.clamp_selections();
    }

    /// Adds a caret, or removes the caret already at `pos` (Ctrl+click), keeping at least one.
    pub fn toggle_cursor(&mut self, pos: Pos) {
        let pos = self.buffer.clamp(pos);
        if self.sels.len() > 1
            && let Some(i) = self.sels.iter().position(|s| s.is_empty() && s.head == pos)
        {
            self.sels.remove(i);
            let primary = if self.primary >= i { self.primary.saturating_sub(1) } else { self.primary };
            self.primary = primary;
        self.clamp_selections();
            return;
        }
        self.add_selection(Selection::cursor(pos));
    }

    /// Moves the primary selection's head to `pos` (Shift+click and drag).
    pub fn extend_primary(&mut self, pos: Pos) {
        let mut sel = self.primary();
        sel.head = self.buffer.clamp(pos);
        sel.goal = None;
        self.sels[self.primary] = sel;
        self.clamp_selections();
    }

    pub fn select_all(&mut self) {
        self.set_selection(Pos::default(), self.buffer.end());
    }

    /// Keeps only the primary selection; with one selection, collapses it to its caret.
    pub fn collapse(&mut self) -> bool {
        if self.sels.len() > 1 {
            let sel = self.primary();
            self.set_selections(vec![sel], 0);
            return true;
        }
        let sel = self.primary();
        if !sel.is_empty() {
            self.set_cursor(sel.head);
            return true;
        }
        false
    }

    /// The word (or punctuation run) around `pos`, as a range.
    pub fn word_range_at(&self, pos: Pos) -> (Pos, Pos) {
        let pos = self.buffer.clamp(pos);
        match word_at(self.buffer.line(pos.line), pos.col) {
            Some((a, b)) => (Pos::new(pos.line, a), Pos::new(pos.line, b)),
            None => (pos, pos),
        }
    }

    /// The whole line around `line`, its break included.
    pub fn line_range(&self, line: usize) -> (Pos, Pos) {
        let line = line.min(self.buffer.len_lines() - 1);
        let end = if line + 1 < self.buffer.len_lines() { Pos::new(line + 1, 0) } else { Pos::new(line, self.buffer.line_len(line)) };
        (Pos::new(line, 0), end)
    }

    /// The text each selection holds.
    pub fn selected_texts(&self) -> Vec<String> {
        self.sels.iter().map(|s| self.buffer.slice(s.start()..s.end())).collect()
    }

    pub fn has_selection(&self) -> bool {
        self.sels.iter().any(|s| !s.is_empty())
    }

    /// The primary selection's text, or the word at its caret.
    pub fn primary_text_or_word(&self) -> String {
        let sel = self.primary();
        if sel.is_empty() {
            let (a, b) = self.word_range_at(sel.head);
            self.buffer.slice(a..b)
        } else {
            self.buffer.slice(sel.start()..sel.end())
        }
    }

    // ---- Motion ----

    fn motion_target(&self, pos: Pos, motion: Motion) -> Pos {
        let b = &self.buffer;
        match motion {
            Motion::Left => b.prev_char(pos),
            Motion::Right => b.next_char(pos),
            Motion::WordLeft => {
                if pos.col == 0 {
                    b.prev_char(pos)
                } else {
                    Pos::new(pos.line, prev_word_start(b.line(pos.line), pos.col))
                }
            }
            Motion::WordRight => {
                if pos.col >= b.line_len(pos.line) {
                    b.next_char(pos)
                } else {
                    Pos::new(pos.line, next_word_end(b.line(pos.line), pos.col))
                }
            }
            Motion::Home => {
                let indent = indent_len(b.line(pos.line));
                Pos::new(pos.line, if pos.col == indent { 0 } else { indent })
            }
            Motion::LineStart => Pos::new(pos.line, 0),
            Motion::End => Pos::new(pos.line, b.line_len(pos.line)),
            Motion::DocStart => Pos::default(),
            Motion::DocEnd => b.end(),
            Motion::ParagraphUp => {
                let mut line = pos.line;
                while line > 0 {
                    line -= 1;
                    if b.line(line).trim().is_empty() && !b.line(line + 1).trim().is_empty() {
                        break;
                    }
                }
                Pos::new(line, 0)
            }
            Motion::ParagraphDown => {
                let mut line = pos.line;
                let last = b.len_lines() - 1;
                while line < last {
                    line += 1;
                    if b.line(line).trim().is_empty() && !b.line(line - 1).trim().is_empty() {
                        break;
                    }
                }
                Pos::new(line, if line == last { b.line_len(line) } else { 0 })
            }
        }
    }

    /// Moves every caret by `motion`; `extend` keeps the anchors (Shift). Without `extend`, Left and Right first
    /// collapse a selection to its start or end.
    pub fn move_cursors(&mut self, motion: Motion, extend: bool) {
        let mut sels = self.sels.clone();
        for sel in &mut sels {
            let head = if !extend && !sel.is_empty() && matches!(motion, Motion::Left | Motion::Right) {
                if motion == Motion::Left { sel.start() } else { sel.end() }
            } else {
                self.motion_target(sel.head, motion)
            };
            *sel = if extend { Selection::new(sel.anchor, head) } else { Selection::cursor(head) };
        }
        self.set_selections(sels, self.primary);
    }

    /// Moves every caret `rows` rows down (up when negative).
    pub fn move_vertical(&mut self, nav: &dyn VerticalNav, rows: isize, extend: bool) {
        let mut sels = self.sels.clone();
        for sel in &mut sels {
            let from = if !extend && !sel.is_empty() { if rows < 0 { sel.start() } else { sel.end() } } else { sel.head };
            let (head, goal) = nav.vertical(&self.buffer, from, sel.goal, rows);
            let mut next = if extend { Selection::new(sel.anchor, head) } else { Selection::cursor(head) };
            next.goal = Some(goal);
            *sel = next;
        }
        self.set_selections(sels, self.primary);
    }

    /// Adds a caret a row above (`rows` < 0) or below each caret at the outermost edge.
    pub fn add_cursor_vertical(&mut self, nav: &dyn VerticalNav, rows: isize) {
        let mut added = Vec::new();
        for sel in &self.sels {
            let (head, goal) = nav.vertical(&self.buffer, sel.head, sel.goal, rows);
            if head.line != sel.head.line {
                let mut caret = Selection::cursor(head);
                caret.goal = Some(goal);
                added.push(caret);
            }
        }
        let primary_line = self.primary().head.line;
        let mut sels = self.sels.clone();
        let count = added.len();
        sels.extend(added);
        // The new caret beyond the primary one becomes primary, so repeating walks on.
        let primary = if count > 0 {
            sels.iter()
                .enumerate()
                .filter(|(_, s)| if rows < 0 { s.head.line < primary_line } else { s.head.line > primary_line })
                .min_by_key(|(_, s)| s.head.line.abs_diff(primary_line))
                .map_or(self.primary, |(i, _)| i)
        } else {
            self.primary
        };
        self.set_selections(sels, primary);
    }

    /// Splits each selection into one per line (lite-xl's Split Lines).
    pub fn split_into_lines(&mut self) {
        let mut out = Vec::new();
        for sel in &self.sels {
            let (a, b) = sel.range();
            if a.line == b.line {
                out.push(*sel);
                continue;
            }
            for line in a.line..=b.line {
                let start = if line == a.line { a.col } else { 0 };
                let end = if line == b.line { b.col } else { self.buffer.line_len(line) };
                if line == b.line && end == 0 && line > a.line {
                    continue;
                }
                out.push(Selection::new(Pos::new(line, start), Pos::new(line, end)));
            }
        }
        let primary = out.len().saturating_sub(1);
        self.set_selections(out, primary);
    }

    /// A rectangle from `anchor` to `head`: one selection per line over the same visual columns.
    pub fn select_columns(&mut self, anchor: Pos, head: Pos) {
        let tab = self.indent.width;
        let x1 = text::visual_col(self.buffer.line(anchor.line), anchor.col, tab);
        let x2 = text::visual_col(self.buffer.line(head.line), head.col, tab);
        let mut sels = Vec::new();
        let (first, last) = (anchor.line.min(head.line), anchor.line.max(head.line));
        for line in first..=last {
            let text = self.buffer.line(line);
            let a = text::col_for_visual(text, x1, tab);
            let h = text::col_for_visual(text, x2, tab);
            sels.push(Selection::new(Pos::new(line, a), Pos::new(line, h)));
        }
        let primary = if head.line >= anchor.line { sels.len() - 1 } else { 0 };
        self.set_selections(sels, primary);
    }

    /// Ctrl+D: selects the word at a lone caret, else adds the next occurrence of the primary selection's text.
    pub fn select_next_occurrence(&mut self, case_sensitive: bool, whole_word: bool) -> bool {
        let sel = self.primary();
        if sel.is_empty() {
            let (a, b) = self.word_range_at(sel.head);
            if a == b {
                return false;
            }
            self.sels[self.primary] = Selection::new(a, b);
            self.clamp_selections();
            return true;
        }
        let needle = self.buffer.slice(sel.start()..sel.end());
        let from = self.sels.iter().map(Selection::end).max().unwrap_or(sel.end());
        let found = crate::search::find_plain(&self.buffer, &needle, from, case_sensitive, whole_word, true)
            .filter(|(a, _)| !self.sels.iter().any(|s| s.start() == *a));
        match found {
            Some((a, b)) => {
                self.add_selection(Selection::new(a, b));
                true
            }
            None => false,
        }
    }

    /// Selects every occurrence of the primary selection's text (or the word at its caret).
    pub fn select_all_occurrences(&mut self, case_sensitive: bool, whole_word: bool) -> usize {
        let mut sel = self.primary();
        if sel.is_empty() {
            let (a, b) = self.word_range_at(sel.head);
            if a == b {
                return 0;
            }
            sel = Selection::new(a, b);
        }
        let needle = self.buffer.slice(sel.start()..sel.end());
        let found = crate::search::find_all_plain(&self.buffer, &needle, case_sensitive, whole_word);
        if found.is_empty() {
            return 0;
        }
        let primary = found.iter().position(|(a, _)| *a == sel.start()).unwrap_or(0);
        let count = found.len();
        self.set_selections(found.into_iter().map(|(a, b)| Selection::new(a, b)).collect(), primary);
        count
    }

    /// Extends every selection to whole lines; again extends to the next line (Ctrl+L).
    pub fn select_lines(&mut self) {
        let mut sels = self.sels.clone();
        for sel in &mut sels {
            let (first, last) = sel.line_span();
            let (a, _) = self.line_range(first);
            let (_, mut b) = self.line_range(last);
            if sel.start() == a && sel.end() == b {
                b = self.line_range(b.line).1;
            }
            *sel = Selection::new(a, b);
        }
        self.set_selections(sels, self.primary);
    }

    // ---- Typing ----

    /// Types `text` at every caret, replacing selections; with `overwrite`, replaces the next char.
    pub fn insert_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let single: Option<char> = {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) => Some(ch),
                _ => None,
            }
        };
        let kind = if single.is_some_and(|ch| ch != '\n') { EditKind::Typing } else { EditKind::Other };
        let auto_pairs = self.auto_pairs;
        let overwrite = self.overwrite;
        self.each(kind, |doc, i| {
            let sel = doc.sels[i];
            let (a, b) = sel.range();
            if let Some(ch) = single
                && auto_pairs
            {
                if let Some(close) = PAIRS.iter().find(|(open, _)| *open == ch).map(|(_, close)| *close) {
                    if !sel.is_empty() {
                        // Wrap the selection.
                        let inner = doc.buffer.slice(a..b);
                        doc.replace(a..b, &format!("{ch}{inner}{close}"));
                        let start = Pos::new(a.line, a.col + ch.len_utf8());
                        let end = end_of_insert(start, &inner);
                        doc.sels[i] = Selection::new(start, end);
                        return;
                    }
                    let next = doc.buffer.char_at(a);
                    let prev = doc.buffer.char_before(a);
                    let is_quote = ch == close;
                    let next_ok = next.is_none_or(|n| n.is_whitespace() || ")]};,".contains(n));
                    let prev_ok = !is_quote || prev.is_none_or(|p| !is_word_char(p) && p != ch);
                    if is_quote && next == Some(ch) {
                        doc.sels[i] = Selection::cursor(doc.buffer.next_char(a));
                        return;
                    }
                    if next_ok && prev_ok {
                        doc.replace(a..a, &format!("{ch}{close}"));
                        doc.sels[i] = Selection::cursor(Pos::new(a.line, a.col + ch.len_utf8()));
                        return;
                    }
                } else if PAIRS.iter().any(|(open, close)| *close == ch && open != close) && sel.is_empty() && doc.buffer.char_at(a) == Some(ch) {
                    doc.sels[i] = Selection::cursor(doc.buffer.next_char(a));
                    return;
                }
            }
            let mut b = b;
            if overwrite && sel.is_empty() && single.is_some() && b.col < doc.buffer.line_len(b.line) {
                b = doc.buffer.next_char(b);
            }
            let end = doc.replace(a..b, text);
            doc.sels[i] = Selection::cursor(end);
        });
    }

    /// Pastes `text`. With one line per caret it puts one line at each; `whole_lines` (text copied as whole lines
    /// without a selection) goes above the caret's line.
    pub fn paste(&mut self, text: &str, whole_lines: bool) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let parts: Vec<&str> = text.split('\n').collect();
        let per_cursor = self.sels.len() > 1 && parts.len() == self.sels.len();
        self.each(EditKind::Other, |doc, i| {
            let sel = doc.sels[i];
            let piece = if per_cursor { parts[i] } else { text.as_str() };
            if whole_lines && sel.is_empty() && !per_cursor {
                let at = Pos::new(sel.head.line, 0);
                let mut line_text = piece.to_owned();
                if !line_text.ends_with('\n') {
                    line_text.push('\n');
                }
                doc.replace(at..at, &line_text);
                return;
            }
            let (a, b) = sel.range();
            let end = doc.replace(a..b, piece);
            doc.sels[i] = Selection::cursor(end);
        });
    }

    /// Breaks the line at every caret; `auto_indent` keeps the line's indent, and adds a level between a bracket
    /// pair.
    pub fn newline(&mut self, auto_indent: bool) {
        let unit = self.indent.unit();
        self.each(EditKind::Other, |doc, i| {
            let sel = doc.sels[i];
            let (a, b) = sel.range();
            let line = doc.buffer.line(a.line);
            let indent = if auto_indent { line[..indent_len(line).min(a.col)].to_owned() } else { String::new() };
            let before = line[..a.col].trim_end().chars().next_back();
            let after_text = doc.buffer.line(b.line)[b.col..].to_owned();
            let after = after_text.trim_start().chars().next();
            let opens = matches!(before, Some('{' | '[' | '('));
            let closes = matches!((before, after), (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')')));
            // Trailing spaces before the caret go when the line breaks there.
            let a = if auto_indent { Pos::new(a.line, line[..a.col].trim_end_matches([' ', '\t']).len().max(indent_len(line).min(a.col))) } else { a };
            let b = if auto_indent && after.is_some() { Pos::new(b.line, b.col + (after_text.len() - after_text.trim_start_matches([' ', '\t']).len())) } else { b };
            if auto_indent && closes {
                let inner = format!("\n{indent}{unit}");
                let end = doc.replace(a..b, &format!("{inner}\n{indent}"));
                let _ = end;
                doc.sels[i] = Selection::cursor(end_of_insert(a, &inner));
            } else if auto_indent && opens {
                let end = doc.replace(a..b, &format!("\n{indent}{unit}"));
                doc.sels[i] = Selection::cursor(end);
            } else {
                let end = doc.replace(a..b, &format!("\n{indent}"));
                doc.sels[i] = Selection::cursor(end);
            }
        });
    }

    /// Adds an empty line below (or above) each caret's line, keeping its indent, and moves there.
    pub fn insert_line(&mut self, above: bool) {
        self.each(EditKind::Other, |doc, i| {
            let line_no = doc.sels[i].head.line;
            let line = doc.buffer.line(line_no);
            let indent = line[..indent_len(line)].to_owned();
            if above {
                let at = Pos::new(line_no, 0);
                doc.replace(at..at, &format!("{indent}\n"));
                doc.sels[i] = Selection::cursor(Pos::new(line_no, indent.len()));
            } else {
                let at = Pos::new(line_no, line.len());
                let end = doc.replace(at..at, &format!("\n{indent}"));
                doc.sels[i] = Selection::cursor(end);
            }
        });
    }

    // ---- Deleting ----

    /// Backspace: removes selections, else the char (or, with `word`, the word) before each caret. In leading spaces
    /// it removes back to the previous indent stop, and between an empty bracket pair it removes both.
    pub fn backspace(&mut self, word: bool) {
        let width = self.indent.width.max(1);
        let auto_pairs = self.auto_pairs;
        self.each(EditKind::Backspace, |doc, i| {
            let sel = doc.sels[i];
            if !sel.is_empty() {
                let (a, b) = sel.range();
                doc.replace(a..b, "");
                doc.sels[i] = Selection::cursor(a);
                return;
            }
            let pos = sel.head;
            let line = doc.buffer.line(pos.line);
            let from = if word {
                if pos.col == 0 { doc.buffer.prev_char(pos) } else { Pos::new(pos.line, prev_word_start(line, pos.col)) }
            } else if pos.col > 0 && pos.col <= indent_len(line) && line[..pos.col].bytes().all(|c| c == b' ') {
                let x = pos.col;
                let stop = (x - 1) / width * width;
                Pos::new(pos.line, stop)
            } else {
                doc.buffer.prev_char(pos)
            };
            let mut to = pos;
            if auto_pairs && !word {
                let before = doc.buffer.char_before(pos);
                let after = doc.buffer.char_at(pos);
                if let (Some(b), Some(a)) = (before, after)
                    && PAIRS.contains(&(b, a))
                {
                    to = doc.buffer.next_char(pos);
                }
            }
            doc.replace(from..to, "");
            doc.sels[i] = Selection::cursor(from);
        });
    }

    /// Delete: removes selections, else the char (or word) after each caret.
    pub fn delete_forward(&mut self, word: bool) {
        self.each(EditKind::Delete, |doc, i| {
            let sel = doc.sels[i];
            let (a, b) = sel.range();
            let b = if sel.is_empty() {
                let line = doc.buffer.line(a.line);
                if word && a.col < line.len() { Pos::new(a.line, next_word_end(line, a.col)) } else { doc.buffer.next_char(a) }
            } else {
                b
            };
            doc.replace(a..b, "");
            doc.sels[i] = Selection::cursor(a);
        });
    }

    /// Removes from each caret to its line's start or end.
    pub fn delete_to_line_edge(&mut self, end: bool) {
        self.each(EditKind::Other, |doc, i| {
            let sel = doc.sels[i];
            let (a, b) = sel.range();
            let (from, to) = if !sel.is_empty() {
                (a, b)
            } else if end {
                (a, Pos::new(a.line, doc.buffer.line_len(a.line)))
            } else {
                (Pos::new(a.line, 0), a)
            };
            doc.replace(from..to, "");
            doc.sels[i] = Selection::cursor(from);
        });
    }

    /// Replaces each selection with `f` of its text; a caret works on the word around it.
    pub fn transform(&mut self, f: impl Fn(&str) -> String) {
        self.each(EditKind::Other, |doc, i| {
            let sel = doc.sels[i];
            let (a, b) = if sel.is_empty() { doc.word_range_at(sel.head) } else { sel.range() };
            if a == b {
                return;
            }
            let old = doc.buffer.slice(a..b);
            let new = f(&old);
            if new == old {
                doc.sels[i] = if sel.is_empty() { sel } else { Selection::new(a, b) };
                return;
            }
            let end = doc.replace(a..b, &new);
            doc.sels[i] = if sel.is_empty() { Selection::cursor(Pos::new(a.line, a.col.max(sel.head.col.min(end.col)))) } else { sel.with_range(a, end) };
        });
    }

    /// Replaces each `(range, text)`, sorted by range and not overlapping, as one step; selections follow the text.
    pub fn replace_ranges(&mut self, mut edits: Vec<((Pos, Pos), String)>) -> usize {
        edits.sort_by_key(|((a, _), _)| *a);
        let count = edits.len();
        if count == 0 {
            return 0;
        }
        self.begin(EditKind::Other);
        for ((a, b), text) in edits.into_iter().rev() {
            self.replace(a..b, &text);
        }
        self.commit();
        count
    }

    // ---- Lines ----

    /// The line blocks the selections cover, merged where they touch: `(first, last)` line pairs.
    fn line_blocks(&self) -> Vec<(usize, usize)> {
        let mut blocks: Vec<(usize, usize)> = Vec::new();
        for sel in &self.sels {
            let (first, last) = sel.line_span();
            match blocks.last_mut() {
                Some(block) if first <= block.1 + 1 => block.1 = block.1.max(last),
                _ => blocks.push((first, last)),
            }
        }
        blocks
    }

    /// Applies `f` to the selections in lines `first..=last` after a block edit that shifts them by `delta` lines.
    fn shift_block_selections(&mut self, first: usize, last: usize, delta: isize) {
        for sel in &mut self.sels {
            if sel.start().line >= first && sel.end().line <= last + 1 {
                let shift = |p: Pos| Pos::new((p.line as isize + delta).max(0) as usize, p.col);
                *sel = Selection::new(shift(sel.anchor), shift(sel.head));
            }
        }
    }

    /// Duplicates each selection, or the lines of each caret.
    pub fn duplicate(&mut self) {
        if self.sels.iter().all(Selection::is_empty) {
            let blocks = self.line_blocks();
            self.begin(EditKind::Other);
            for (first, last) in blocks.into_iter().rev() {
                let text = self.buffer.slice(Pos::new(first, 0)..Pos::new(last, self.buffer.line_len(last)));
                let at = Pos::new(last, self.buffer.line_len(last));
                let saved = self.sels.clone();
                self.replace(at..at, &format!("\n{text}"));
                // Carets move down to the copy.
                self.sels = saved;
                self.shift_block_selections(first, last, (last - first + 1) as isize);
            }
            self.commit();
        } else {
            self.each(EditKind::Other, |doc, i| {
                let sel = doc.sels[i];
                let (a, b) = sel.range();
                let text = doc.buffer.slice(a..b);
                doc.replace(b..b, &text);
                doc.sels[i] = sel.with_range(a, b);
            });
        }
    }

    /// Deletes the lines the selections touch.
    pub fn delete_lines(&mut self) {
        let blocks = self.line_blocks();
        self.begin(EditKind::Other);
        for (first, last) in blocks.into_iter().rev() {
            let (a, b) = if last + 1 < self.buffer.len_lines() {
                (Pos::new(first, 0), Pos::new(last + 1, 0))
            } else if first > 0 {
                (Pos::new(first - 1, self.buffer.line_len(first - 1)), Pos::new(last, self.buffer.line_len(last)))
            } else {
                (Pos::new(first, 0), Pos::new(last, self.buffer.line_len(last)))
            };
            self.replace(a..b, "");
        }
        let sels = self.sels.iter().map(|s| Selection::cursor(Pos::new(s.head.line, 0))).collect();
        self.sels = sels;
        self.commit();
        let sels = self.sels.iter().map(|s| Selection::cursor(Pos::new(s.head.line, indent_len(self.buffer.line(s.head.line))))).collect();
        self.set_selections(sels, self.primary);
    }

    /// Moves the lines the selections touch one line up or down.
    pub fn move_lines(&mut self, up: bool) {
        let blocks = self.line_blocks();
        let n = self.buffer.len_lines();
        if (up && blocks.first().is_some_and(|b| b.0 == 0)) || (!up && blocks.last().is_some_and(|b| b.1 + 1 >= n)) {
            return;
        }
        let saved = self.sels.clone();
        let primary = self.primary;
        self.begin(EditKind::Other);
        let order: Vec<_> = if up { blocks.clone() } else { blocks.iter().rev().copied().collect() };
        for (first, last) in order {
            if up {
                let above = self.buffer.line(first - 1).to_owned();
                // Remove the line above and put it after the block.
                self.replace(Pos::new(first - 1, 0)..Pos::new(first, 0), "");
                let at = Pos::new(last - 1, self.buffer.line_len(last - 1));
                self.replace(at..at, &format!("\n{above}"));
            } else {
                let below = self.buffer.line(last + 1).to_owned();
                let end = Pos::new(last + 1, self.buffer.line_len(last + 1));
                self.replace(Pos::new(last, self.buffer.line_len(last))..end, "");
                self.replace(Pos::new(first, 0)..Pos::new(first, 0), &format!("{below}\n"));
            }
        }
        let delta = if up { -1isize } else { 1 };
        self.sels = saved
            .into_iter()
            .map(|s| {
                let shift = |p: Pos| Pos::new((p.line as isize + delta) as usize, p.col);
                Selection::new(shift(s.anchor), shift(s.head))
            })
            .collect();
        self.primary = primary;
        self.clamp_selections();
        self.commit();
    }

    /// Joins each caret's line with the next, or the selected lines, with one space.
    pub fn join_lines(&mut self) {
        let blocks = self.line_blocks();
        self.begin(EditKind::Other);
        for (first, last) in blocks.into_iter().rev() {
            let last = if last == first { first + 1 } else { last };
            if last >= self.buffer.len_lines() {
                continue;
            }
            for line in (first + 1..=last).rev() {
                let prev_end = Pos::new(line - 1, self.buffer.line(line - 1).trim_end_matches([' ', '\t']).len());
                let next = self.buffer.line(line);
                let next_start = Pos::new(line, indent_len(next));
                let sep = if next.trim().is_empty() || prev_end.col == 0 { "" } else { " " };
                self.replace(prev_end..next_start, sep);
            }
        }
        self.commit();
    }

    /// Replaces the selected lines (or the whole document with one caret and no selection) by `f` of them.
    pub fn transform_lines(&mut self, f: impl Fn(Vec<String>) -> Vec<String>) {
        let blocks: Vec<(usize, usize)> = if self.sels.len() == 1 && self.primary().is_empty() {
            vec![(0, self.buffer.len_lines() - 1)]
        } else {
            self.line_blocks()
        };
        self.begin(EditKind::Other);
        for (first, last) in blocks.into_iter().rev() {
            let lines: Vec<String> = (first..=last).map(|l| self.buffer.line(l).to_owned()).collect();
            let new = f(lines.clone());
            if new != lines {
                let end = Pos::new(last, self.buffer.line_len(last));
                self.replace(Pos::new(first, 0)..end, &new.join("\n"));
            }
        }
        self.commit();
    }

    /// Indents (or with `unindent`, outdents) the lines of selections that span lines or of carets in leading
    /// whitespace; otherwise Tab inserts an indent unit at the caret.
    pub fn indent(&mut self, unindent: bool) {
        let unit = self.indent.unit();
        let width = self.indent.width.max(1);
        let by_lines = unindent || self.sels.iter().any(|s| s.start().line != s.end().line);
        if !by_lines {
            let use_tabs = self.indent.use_tabs;
            self.each(EditKind::Other, |doc, i| {
                let sel = doc.sels[i];
                let (a, b) = sel.range();
                let text = if use_tabs {
                    "\t".to_owned()
                } else {
                    let x = text::visual_col(doc.buffer.line(a.line), a.col, width);
                    " ".repeat(width - x % width)
                };
                let end = doc.replace(a..b, &text);
                doc.sels[i] = Selection::cursor(end);
            });
            return;
        }
        let blocks = self.line_blocks();
        self.begin(EditKind::Other);
        let saved = self.sels.clone();
        let mut shifts: Vec<(usize, isize, usize)> = Vec::new();
        for (first, last) in blocks.into_iter().rev() {
            for line in (first..=last).rev() {
                let text = self.buffer.line(line).to_owned();
                if unindent {
                    let lead = indent_len(&text);
                    let remove = if text.starts_with('\t') {
                        1
                    } else {
                        let spaces = text[..lead].bytes().take_while(|c| *c == b' ').count();
                        spaces.min(width)
                    };
                    if remove > 0 {
                        self.replace(Pos::new(line, 0)..Pos::new(line, remove), "");
                        shifts.push((line, -(remove as isize), 0));
                    }
                } else if !text.is_empty() || first == last {
                    self.replace(Pos::new(line, 0)..Pos::new(line, 0), &unit);
                    shifts.push((line, unit.len() as isize, 0));
                }
            }
        }
        // Selections keep their place in the text, growing to cover the new indent.
        self.sels = saved
            .into_iter()
            .map(|s| {
                let shift = |p: Pos, is_start: bool| {
                    let d = shifts.iter().filter(|(l, _, _)| *l == p.line).map(|(_, d, _)| *d).sum::<isize>();
                    let col = if d > 0 && is_start && p.col == 0 && !unindent { 0 } else { (p.col as isize + d).max(0) as usize };
                    Pos::new(p.line, col)
                };
                let backward = s.is_backward();
                let (a, b) = s.range();
                let (a, b) = (shift(a, !s.is_empty()), shift(b, false));
                if backward { Selection::new(b, a) } else { Selection::new(a, b) }
            })
            .collect();
        self.clamp_selections();
        self.commit();
    }

    /// Comments or uncomments the lines of each selection with `prefix` (`//`), as a block when every non-blank line
    /// already has it.
    pub fn toggle_line_comment(&mut self, prefix: &str) {
        let blocks = self.line_blocks();
        let saved = self.sels.clone();
        let primary = self.primary;
        let all_commented = blocks.iter().all(|(first, last)| {
            (*first..=*last).all(|l| {
                let line = self.buffer.line(l);
                line.trim().is_empty() || line.trim_start().starts_with(prefix)
            })
        });
        self.begin(EditKind::Other);
        for (first, last) in blocks.into_iter().rev() {
            let column = (first..=last).filter(|l| !self.buffer.line(*l).trim().is_empty()).map(|l| indent_len(self.buffer.line(l))).min().unwrap_or(0);
            for line in (first..=last).rev() {
                let text = self.buffer.line(line).to_owned();
                if text.trim().is_empty() && first != last {
                    continue;
                }
                if all_commented {
                    let lead = indent_len(&text);
                    if text[lead..].starts_with(prefix) {
                        let mut end = lead + prefix.len();
                        if text[end..].starts_with(' ') {
                            end += 1;
                        }
                        self.replace(Pos::new(line, lead)..Pos::new(line, end), "");
                    }
                } else {
                    let at = Pos::new(line, column.min(text.len()));
                    self.replace(at..at, &format!("{prefix} "));
                }
            }
        }
        let _ = saved;
        self.primary = primary;
        self.commit();
    }

    /// Wraps each selection in `open` and `close`, or removes them when the selection is already wrapped.
    pub fn toggle_block_comment(&mut self, open: &str, close: &str) {
        self.each(EditKind::Other, |doc, i| {
            let sel = doc.sels[i];
            let (a, b) = if sel.is_empty() { doc.line_range_without_break(sel.head.line) } else { sel.range() };
            let text = doc.buffer.slice(a..b);
            let trimmed = text.trim();
            if trimmed.starts_with(open) && trimmed.ends_with(close) && trimmed.len() >= open.len() + close.len() {
                let lead = text.len() - text.trim_start().len();
                let inner = &trimmed[open.len()..trimmed.len() - close.len()];
                let inner = inner.strip_prefix(' ').unwrap_or(inner);
                let inner = inner.strip_suffix(' ').unwrap_or(inner);
                let new = format!("{}{}{}", &text[..lead], inner, &text[lead + trimmed.len()..]);
                let end = doc.replace(a..b, &new);
                doc.sels[i] = if sel.is_empty() { Selection::cursor(Pos::new(sel.head.line, sel.head.col.min(end.col))) } else { sel.with_range(a, end) };
            } else {
                let new = format!("{open} {text} {close}");
                let end = doc.replace(a..b, &new);
                doc.sels[i] = if sel.is_empty() { Selection::cursor(Pos::new(sel.head.line, sel.head.col + open.len() + 1)) } else { sel.with_range(a, end) };
            }
        });
    }

    fn line_range_without_break(&self, line: usize) -> (Pos, Pos) {
        let text = self.buffer.line(line);
        (Pos::new(line, indent_len(text)), Pos::new(line, text.len()))
    }

    /// Removes spaces and tabs at the ends of lines, except before the carets on their lines.
    pub fn trim_trailing_whitespace(&mut self) -> usize {
        let mut edits = Vec::new();
        for (l, line) in self.buffer.lines().enumerate() {
            let trimmed = line.trim_end_matches([' ', '\t']).len();
            if trimmed < line.len() {
                edits.push(((Pos::new(l, trimmed), Pos::new(l, line.len())), String::new()));
            }
        }
        self.replace_ranges(edits)
    }

    /// Converts the leading indentation of every line to tabs (`to_tabs`) or to spaces.
    pub fn convert_indentation(&mut self, to_tabs: bool) -> usize {
        let width = self.indent.width.max(1);
        let mut edits = Vec::new();
        for (l, line) in self.buffer.lines().enumerate() {
            let lead = indent_len(line);
            if lead == 0 {
                continue;
            }
            let cols = text::visual_col(line, lead, width);
            let new = if to_tabs { format!("{}{}", "\t".repeat(cols / width), " ".repeat(cols % width)) } else { " ".repeat(cols) };
            if new != line[..lead] {
                edits.push(((Pos::new(l, 0), Pos::new(l, lead)), new));
            }
        }
        self.replace_ranges(edits)
    }

    /// The bracket that matches the one at or before `pos`, skipping positions `skip` names (strings, comments).
    pub fn matching_bracket(&self, pos: Pos, skip: &dyn Fn(Pos) -> bool) -> Option<(Pos, Pos)> {
        const BRACKETS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
        let candidates = [Some(pos), (pos.col > 0).then(|| self.buffer.prev_char(pos))];
        for at in candidates.into_iter().flatten() {
            let Some(ch) = self.buffer.char_at(at) else { continue };
            if skip(at) {
                continue;
            }
            if let Some(&(open, close)) = BRACKETS.iter().find(|(o, c)| *o == ch || *c == ch) {
                let forward = ch == open;
                let mut depth = 0usize;
                let mut cur = at;
                let mut steps = 0usize;
                loop {
                    steps += 1;
                    if steps > 200_000 {
                        return None;
                    }
                    let next = if forward { self.buffer.next_char(cur) } else { self.buffer.prev_char(cur) };
                    if next == cur {
                        return None;
                    }
                    cur = next;
                    let Some(c) = self.buffer.char_at(cur) else { return None };
                    if c != open && c != close || skip(cur) {
                        continue;
                    }
                    if c == ch {
                        depth += 1;
                    } else if depth == 0 {
                        return Some((at, cur));
                    } else {
                        depth -= 1;
                    }
                }
            }
        }
        None
    }

    /// Whether the char class at `pos` is a word char (for highlighting the word under the caret).
    pub fn is_word_at(&self, pos: Pos) -> bool {
        self.buffer.char_at(pos).is_some_and(|c| class_of(c) == text::CharClass::Word)
    }
}

/// Moves `p` through a change that replaced `a..b` with text that now ends at `c`.
fn map_pos(p: Pos, a: Pos, b: Pos, c: Pos) -> Pos {
    if p < a || (p == a && a == b) {
        p
    } else if p >= b {
        if p.line == b.line { Pos::new(c.line, c.col + (p.col - b.col)) } else { Pos::new(p.line - b.line + c.line, p.col) }
    } else {
        c
    }
}

fn floor_char(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Document {
        Document::new(text)
    }

    #[test]
    fn typing_at_several_carets_and_undo_restores_text_and_carets() {
        let mut d = doc("ab\ncd\nef");
        d.set_selections(vec![Selection::cursor(Pos::new(0, 1)), Selection::cursor(Pos::new(1, 1)), Selection::cursor(Pos::new(2, 1))], 0);
        d.insert_text("X");
        d.insert_text("Y");
        assert_eq!(d.text(), "aXYb\ncXYd\neXYf");
        assert!(d.selections().iter().all(|s| s.head.col == 3));
        assert!(d.undo());
        assert_eq!(d.text(), "ab\ncd\nef");
        assert_eq!(d.selections().len(), 3);
        assert!(d.redo());
        assert_eq!(d.text(), "aXYb\ncXYd\neXYf");
    }

    #[test]
    fn newline_keeps_indent_and_opens_bracket_pairs() {
        let mut d = doc("    if x {}");
        d.set_cursor(Pos::new(0, 10));
        d.newline(true);
        assert_eq!(d.text(), "    if x {\n        \n    }");
        assert_eq!(d.primary().head, Pos::new(1, 8));
    }

    #[test]
    fn backspace_in_leading_spaces_goes_to_the_indent_stop() {
        let mut d = doc("      x");
        d.set_cursor(Pos::new(0, 6));
        d.backspace(false);
        assert_eq!(d.text(), "    x");
    }

    #[test]
    fn select_next_occurrence_selects_word_then_adds_matches() {
        let mut d = doc("foo bar foo foo");
        d.set_cursor(Pos::new(0, 1));
        assert!(d.select_next_occurrence(true, false));
        assert!(d.select_next_occurrence(true, false));
        assert!(d.select_next_occurrence(true, false));
        assert_eq!(d.selections().len(), 3);
        d.insert_text("z");
        assert_eq!(d.text(), "z bar z z");
    }

    #[test]
    fn move_lines_carries_selections() {
        let mut d = doc("a\nb\nc");
        d.set_cursor(Pos::new(1, 1));
        d.move_lines(true);
        assert_eq!(d.text(), "b\na\nc");
        assert_eq!(d.primary().head, Pos::new(0, 1));
        d.move_lines(false);
        d.move_lines(false);
        assert_eq!(d.text(), "a\nc\nb");
        assert_eq!(d.primary().head, Pos::new(2, 1));
    }

    #[test]
    fn duplicate_and_delete_lines() {
        let mut d = doc("one\ntwo");
        d.set_cursor(Pos::new(0, 2));
        d.duplicate();
        assert_eq!(d.text(), "one\none\ntwo");
        assert_eq!(d.primary().head, Pos::new(1, 2));
        d.delete_lines();
        d.delete_lines();
        assert_eq!(d.text(), "one");
    }

    #[test]
    fn toggling_a_line_comment_twice_restores_the_text() {
        let mut d = doc("  a\n    b\n\n  c");
        d.select_all();
        d.toggle_line_comment("//");
        assert_eq!(d.text(), "  // a\n  //   b\n\n  // c");
        d.select_all();
        d.toggle_line_comment("//");
        assert_eq!(d.text(), "  a\n    b\n\n  c");
    }

    #[test]
    fn indent_and_unindent_selected_lines() {
        let mut d = doc("a\nb");
        d.select_all();
        d.indent(false);
        assert_eq!(d.text(), "    a\n    b");
        d.indent(true);
        assert_eq!(d.text(), "a\nb");
    }

    #[test]
    fn auto_pairs_wrap_skip_and_delete() {
        let mut d = doc("");
        d.auto_pairs = true;
        d.insert_text("(");
        assert_eq!(d.text(), "()");
        d.insert_text(")");
        assert_eq!(d.text(), "()");
        assert_eq!(d.primary().head, Pos::new(0, 2));
        d.set_cursor(Pos::new(0, 1));
        d.backspace(false);
        assert_eq!(d.text(), "");
    }

    #[test]
    fn paste_spreads_lines_over_carets() {
        let mut d = doc("a\nb");
        d.set_selections(vec![Selection::cursor(Pos::new(0, 1)), Selection::cursor(Pos::new(1, 1))], 0);
        d.paste("1\n2", false);
        assert_eq!(d.text(), "a1\nb2");
    }

    #[test]
    fn typing_merges_into_one_undo_step_within_the_merge_time() {
        let mut d = doc("");
        for (i, ch) in "abc".chars().enumerate() {
            d.set_time(i as f64 * 0.1);
            d.insert_text(&ch.to_string());
        }
        d.set_time(5.0);
        d.insert_text("d");
        d.undo();
        assert_eq!(d.text(), "abc");
        d.undo();
        assert_eq!(d.text(), "");
    }

    #[test]
    fn dirty_follows_the_saved_state_through_undo() {
        let mut d = doc("x");
        assert!(!d.is_dirty());
        d.insert_text("a");
        assert!(d.is_dirty());
        d.mark_saved();
        assert!(!d.is_dirty());
        d.undo();
        assert!(d.is_dirty());
        d.redo();
        assert!(!d.is_dirty());
    }

    #[test]
    fn matching_bracket_skips_nested_pairs() {
        let d = doc("f(a[1], (b))");
        assert_eq!(d.matching_bracket(Pos::new(0, 1), &|_| false), Some((Pos::new(0, 1), Pos::new(0, 11))));
        assert_eq!(d.matching_bracket(Pos::new(0, 12), &|_| false), Some((Pos::new(0, 11), Pos::new(0, 1))));
    }

    #[test]
    fn replace_all_text_keeps_carets_outside_the_difference() {
        let mut d = doc("hello world");
        d.set_cursor(Pos::new(0, 1));
        d.replace_all_text("hello there world");
        assert_eq!(d.primary().head, Pos::new(0, 1));
        d.undo();
        assert_eq!(d.text(), "hello world");
    }
}
