//! An open document as the editor holds it: the core document, its highlighter, where it came from and how it is
//! written back. Views (`view.rs`) draw and edit it.

pub mod layout;
pub mod theme;
pub mod view;

use carrot_core::document::LineChange;
use carrot_core::{Document, Encoding, Highlighter, LineEnding, SyntaxSet};
use std::path::PathBuf;
use std::sync::Arc;

pub type DocId = u64;

/// What the file on disk was when the document last read or wrote it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskStamp {
    pub modified: Option<std::time::SystemTime>,
    pub len: u64,
}

pub struct EditorDoc {
    pub id: DocId,
    pub doc: Document,
    pub highlighter: Highlighter,
    /// Where the document is saved. On the web, a name only.
    pub path: Option<PathBuf>,
    /// The `N` of an untitled document's "new N".
    pub untitled: usize,
    pub encoding: Encoding,
    pub line_ending: LineEnding,
    /// The language was picked by hand and no longer follows the file name.
    pub syntax_locked: bool,
    pub disk: Option<DiskStamp>,
    pub read_only: bool,
    /// The file changed on disk while the document had unsaved edits; the user was asked.
    pub conflict_asked: bool,
    changes: Vec<(u64, LineChange)>,
    seq: u64,
    /// A layout cache that fell behind this sequence rebuilds instead of replaying changes.
    floor_seq: u64,
    /// The char count at a text revision, for the status bar.
    chars: std::cell::Cell<Option<(u64, usize)>>,
}

const CHANGE_LOG: usize = 4096;

impl EditorDoc {
    pub fn new(id: DocId, text: &str, set: Arc<SyntaxSet>, syntax: usize) -> Self {
        EditorDoc {
            id,
            doc: Document::new(text),
            highlighter: Highlighter::new(set, syntax),
            path: None,
            untitled: 0,
            encoding: Encoding::Utf8,
            line_ending: LineEnding::native(),
            syntax_locked: false,
            disk: None,
            read_only: false,
            conflict_asked: false,
            changes: Vec::new(),
            seq: 0,
            floor_seq: 0,
            chars: std::cell::Cell::new(None),
        }
    }

    /// The name the tab shows.
    pub fn title(&self) -> String {
        match &self.path {
            Some(path) => path.file_name().map_or_else(|| path.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned()),
            None => format!("new {}", self.untitled),
        }
    }

    /// The number of chars in the text, counted once per revision.
    pub fn char_count(&self) -> usize {
        let revision = self.doc.revision();
        match self.chars.get() {
            Some((r, n)) if r == revision => n,
            _ => {
                let n = self.doc.buffer().len_chars();
                self.chars.set(Some((revision, n)));
                n
            }
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.doc.is_dirty()
    }

    /// An untitled document no one typed in: one that a file opened over it replaces.
    pub fn is_pristine(&self) -> bool {
        self.path.is_none() && !self.doc.can_undo() && self.doc.buffer().len_bytes() == 0
    }

    /// Hands the document's line changes to the highlighter and to the views' layouts.
    pub fn sync(&mut self) {
        let changes = self.doc.take_line_changes();
        if changes.is_empty() {
            return;
        }
        self.highlighter.apply_changes(&changes);
        for c in changes {
            self.seq += 1;
            self.changes.push((self.seq, c));
        }
        if self.changes.len() > CHANGE_LOG {
            let drop = self.changes.len() - CHANGE_LOG / 2;
            self.floor_seq = self.changes[drop - 1].0;
            self.changes.drain(..drop);
        }
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// The changes after `seq`, or `None` when the log no longer reaches back that far.
    pub fn changes_since(&self, seq: u64) -> Option<&[(u64, LineChange)]> {
        if seq < self.floor_seq {
            return None;
        }
        let at = self.changes.partition_point(|(s, _)| *s <= seq);
        Some(&self.changes[at..])
    }

    pub fn syntax_name(&self) -> String {
        self.highlighter.syntax_set().get(self.highlighter.syntax()).name.clone()
    }

    /// Picks the language from the file name and first line, unless the user chose one.
    pub fn detect_syntax(&mut self, set: &Arc<SyntaxSet>) {
        if self.syntax_locked {
            if !Arc::ptr_eq(set, self.highlighter.syntax_set()) {
                let name = self.syntax_name();
                let index = set.by_name(&name).unwrap_or(0);
                self.highlighter.set_syntax(set.clone(), index);
            }
            return;
        }
        let name = self.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let index = set.detect(&name, self.doc.line(0));
        if index != self.highlighter.syntax() || !Arc::ptr_eq(set, self.highlighter.syntax_set()) {
            self.highlighter.set_syntax(set.clone(), index);
        }
    }

    /// The comment markers of the document's language.
    pub fn comment(&self) -> (Option<String>, Option<(String, String)>) {
        let syntax = self.highlighter.syntax_set().get(self.highlighter.syntax());
        (syntax.comment.clone(), syntax.block_comment.clone())
    }
}
