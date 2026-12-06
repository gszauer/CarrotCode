//! Find and replace over the open documents, as Notepad++'s Find and Replace, with results listed in a panel.

use crate::editor::{DocId, EditorDoc};
use crate::settings::FindSettings;
use carrot_core::search::{Matcher, ranges_to_positions};
use carrot_core::{Pos, SearchQuery, Selection};
use std::collections::HashMap;

/// One line of the search results panel.
#[derive(Clone, Debug)]
pub struct Hit {
    pub doc: DocId,
    pub start: Pos,
    pub end: Pos,
    pub line_text: String,
}

#[derive(Default)]
struct DocMatches {
    key: Option<(u64, u64)>,
    matches: Vec<(Pos, Pos)>,
}

#[derive(Default)]
pub struct FindState {
    pub text: String,
    pub replace: String,
    /// The bar is open, and on the Replace row too.
    pub open: bool,
    pub replacing: bool,
    /// Focus the find field in the next pass.
    pub focus_field: bool,
    pub message: Option<(String, bool)>,
    /// The query the highlights were made with, and a counter that changes with it.
    query_rev: u64,
    last_query: Option<SearchQuery>,
    matcher: Option<Matcher>,
    cache: HashMap<DocId, DocMatches>,
    pub results: Vec<Hit>,
    pub results_title: String,
    pub results_open: bool,
}

impl FindState {
    pub fn query(&self, s: &FindSettings) -> SearchQuery {
        SearchQuery { text: self.text.clone(), mode: s.mode, case_sensitive: s.case_sensitive, whole_word: s.whole_word, dot_all: s.dot_all }
    }

    /// The matcher for the current query, rebuilt when the query changed.
    pub fn matcher(&mut self, s: &FindSettings) -> Result<&Matcher, String> {
        let query = self.query(s);
        if self.last_query.as_ref() != Some(&query) {
            self.last_query = Some(query.clone());
            self.query_rev += 1;
            self.cache.clear();
            self.matcher = None;
            if query.text.is_empty() {
                return Err(String::new());
            }
            self.matcher = Some(Matcher::new(&query)?);
        }
        self.matcher.as_ref().ok_or_else(|| if self.text.is_empty() { String::new() } else { "invalid expression".to_owned() })
    }

    /// Every match in `ed` while the bar is open, cached by the document's revision.
    pub fn matches_for(&mut self, ed: &EditorDoc, s: &FindSettings) -> &[(Pos, Pos)] {
        if !self.open || self.text.is_empty() || self.matcher(s).is_err() {
            return &[];
        }
        let key = (self.query_rev, ed.doc.revision());
        let entry = self.cache.entry(ed.id).or_default();
        if entry.key != Some(key) {
            entry.key = Some(key);
            entry.matches.clear();
            if let Some(m) = &self.matcher {
                // A very large document keeps only its first matches highlighted.
                let text = ed.doc.text();
                let mut ranges = m.find_all(&text);
                ranges.truncate(100_000);
                entry.matches = ranges_to_positions(&text, &ranges);
            }
        }
        &self.cache.entry(ed.id).or_default().matches
    }

    pub fn forget(&mut self, doc: DocId) {
        self.cache.remove(&doc);
        self.results.retain(|h| h.doc != doc);
    }

    fn remember(history: &mut Vec<String>, text: &str) {
        if text.is_empty() {
            return;
        }
        history.retain(|h| h != text);
        history.insert(0, text.to_owned());
        history.truncate(20);
    }

    pub fn note_history(&self, s: &mut FindSettings) {
        Self::remember(&mut s.history, &self.text);
        if self.replacing {
            Self::remember(&mut s.replace_history, &self.replace);
        }
    }

    /// Selects the next (or previous) match in `ed` after its selection. Returns whether one was found.
    pub fn find_in(&mut self, ed: &mut EditorDoc, s: &FindSettings, backward: bool) -> bool {
        let m = match self.matcher(s) {
            Ok(m) => m.clone(),
            Err(e) => {
                self.message = (!e.is_empty()).then_some((e, true));
                return false;
            }
        };
        let text = ed.doc.text();
        let buffer = ed.doc.buffer();
        let sel = ed.doc.primary();
        let found = if backward {
            m.find_prev(&text, buffer.offset_of(sel.start()), s.wrap)
        } else {
            m.find_next(&text, buffer.offset_of(sel.end()), s.wrap)
        };
        match found {
            Some(r) => {
                let wrapped = if backward { r.start >= buffer.offset_of(sel.start()) } else { r.end <= buffer.offset_of(sel.end()) && r.start < buffer.offset_of(sel.start()) };
                let (a, b) = (buffer.pos_of_offset(r.start), buffer.pos_of_offset(r.end));
                ed.doc.set_selection(a, b);
                self.message = wrapped.then(|| ("Passed the end of the document; continued from the other end".to_owned(), false));
                true
            }
            None => {
                self.message = Some((format!("Can't find the text \"{}\"", self.text), true));
                false
            }
        }
    }

    /// Replaces the selection when it is a match, then finds the next one.
    pub fn replace_in(&mut self, ed: &mut EditorDoc, s: &FindSettings) -> bool {
        let m = match self.matcher(s) {
            Ok(m) => m.clone(),
            Err(e) => {
                self.message = (!e.is_empty()).then_some((e, true));
                return false;
            }
        };
        let text = ed.doc.text();
        let sel = ed.doc.primary();
        let (a, b) = (ed.doc.buffer().offset_of(sel.start()), ed.doc.buffer().offset_of(sel.end()));
        let is_match = m.find_all(&text).iter().any(|r| r.start == a && r.end == b);
        if is_match && !ed.read_only {
            let replacement = m.replacement(&text, a..b, &self.replace);
            ed.doc.replace_ranges(vec![((sel.start(), sel.end()), replacement)]);
        }
        self.find_in(ed, s, false)
    }

    /// Replaces every match in `ed` (in the selection only when asked). Returns the count.
    pub fn replace_all_in(&mut self, ed: &mut EditorDoc, s: &FindSettings) -> usize {
        let Ok(m) = self.matcher(s).cloned() else { return 0 };
        if ed.read_only {
            return 0;
        }
        let text = ed.doc.text();
        let within = selection_bounds(ed, s);
        let ranges: Vec<_> = m.find_all(&text).into_iter().filter(|r| within.is_none_or(|(lo, hi)| r.start >= lo && r.end <= hi)).collect();
        let positions = ranges_to_positions(&text, &ranges);
        let edits: Vec<_> = ranges.iter().zip(positions).map(|(r, (a, b))| ((a, b), m.replacement(&text, r.clone(), &self.replace))).collect();
        ed.doc.replace_ranges(edits)
    }

    /// The number of matches in `ed`.
    pub fn count_in(&mut self, ed: &EditorDoc, s: &FindSettings) -> usize {
        let Ok(m) = self.matcher(s) else { return 0 };
        let text = ed.doc.text();
        let within = selection_bounds(ed, s);
        m.find_all(&text).into_iter().filter(|r| within.is_none_or(|(lo, hi)| r.start >= lo && r.end <= hi)).count()
    }

    /// Selects every match in `ed` as its own selection.
    pub fn select_all_in(&mut self, ed: &mut EditorDoc, s: &FindSettings) -> usize {
        let Ok(m) = self.matcher(s).cloned() else { return 0 };
        let text = ed.doc.text();
        let positions = ranges_to_positions(&text, &m.find_all(&text));
        let n = positions.len();
        if n > 0 {
            ed.doc.set_selections(positions.into_iter().map(|(a, b)| Selection::new(a, b)).collect(), 0);
        }
        n
    }

    /// Collects every match of the documents as result lines.
    pub fn find_all<'a>(&mut self, docs: impl Iterator<Item = &'a EditorDoc>, s: &FindSettings) -> usize {
        let Ok(m) = self.matcher(s).cloned() else { return 0 };
        self.results.clear();
        let mut files = 0;
        for ed in docs {
            let text = ed.doc.text();
            let positions = ranges_to_positions(&text, &m.find_all(&text));
            if !positions.is_empty() {
                files += 1;
            }
            for (a, b) in positions.into_iter().take(50_000) {
                self.results.push(Hit { doc: ed.id, start: a, end: b, line_text: ed.doc.line(a.line).to_owned() });
            }
        }
        self.results_title = format!("Search \"{}\" ({} hits in {} files)", self.text, self.results.len(), files);
        self.results_open = true;
        self.results.len()
    }
}

/// The byte bounds of the primary selection when the search is limited to it.
fn selection_bounds(ed: &EditorDoc, s: &FindSettings) -> Option<(usize, usize)> {
    let sel = ed.doc.primary();
    (s.in_selection && !sel.is_empty()).then(|| (ed.doc.buffer().offset_of(sel.start()), ed.doc.buffer().offset_of(sel.end())))
}
