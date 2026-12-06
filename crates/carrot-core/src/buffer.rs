//! The text of a document as a list of lines, as lite keeps it: one `String` per line, without its line break.
//! Positions are a line index and a byte column, both from zero, and a column always sits on a char boundary.

use std::cmp::Ordering;
use std::ops::Range;

/// A place in the text: a line and a byte offset into it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub const fn new(line: usize, col: usize) -> Self {
        Pos { line, col }
    }
}

impl PartialOrd for Pos {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Pos {
    fn cmp(&self, other: &Self) -> Ordering {
        self.line.cmp(&other.line).then(self.col.cmp(&other.col))
    }
}

/// The end of `text` when it is inserted at `at`.
pub fn end_of_insert(at: Pos, text: &str) -> Pos {
    match text.rfind('\n') {
        Some(last) => Pos::new(at.line + text.matches('\n').count(), text.len() - last - 1),
        None => Pos::new(at.line, at.col + text.len()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Buffer {
    lines: Vec<String>,
}

impl Default for Buffer {
    fn default() -> Self {
        Buffer { lines: vec![String::new()] }
    }
}

impl Buffer {
    /// A buffer over `text`, whose lines are split at `\n`. Any `\r` before a `\n` must already be gone.
    pub fn from_text(text: &str) -> Self {
        Buffer { lines: text.split('\n').map(str::to_owned).collect() }
    }

    pub fn len_lines(&self) -> usize {
        self.lines.len()
    }

    pub fn line(&self, line: usize) -> &str {
        self.lines.get(line).map_or("", String::as_str)
    }

    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().map(String::as_str)
    }

    pub fn line_len(&self, line: usize) -> usize {
        self.lines.get(line).map_or(0, String::len)
    }

    /// The first position after the text.
    pub fn end(&self) -> Pos {
        let last = self.lines.len() - 1;
        Pos::new(last, self.lines[last].len())
    }

    /// The number of bytes the text takes with `\n` breaks.
    pub fn len_bytes(&self) -> usize {
        self.lines.iter().map(String::len).sum::<usize>() + self.lines.len() - 1
    }

    /// The number of chars in the text, with a break counted as one.
    pub fn len_chars(&self) -> usize {
        self.lines.iter().map(|line| line.chars().count()).sum::<usize>() + self.lines.len() - 1
    }

    /// The whole text with `\n` breaks.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// `pos` moved into the text and onto a char boundary (back to the char's start).
    pub fn clamp(&self, pos: Pos) -> Pos {
        if pos.line >= self.lines.len() {
            return self.end();
        }
        let line = &self.lines[pos.line];
        let mut col = pos.col.min(line.len());
        while !line.is_char_boundary(col) {
            col -= 1;
        }
        Pos::new(pos.line, col)
    }

    /// The text from `range.start` to `range.end` (sorted and clamped).
    pub fn slice(&self, range: Range<Pos>) -> String {
        let (a, b) = sorted(self.clamp(range.start), self.clamp(range.end));
        if a.line == b.line {
            return self.lines[a.line][a.col..b.col].to_owned();
        }
        let mut out = String::with_capacity(b.line.saturating_sub(a.line) * 32);
        out.push_str(&self.lines[a.line][a.col..]);
        for line in &self.lines[a.line + 1..b.line] {
            out.push('\n');
            out.push_str(line);
        }
        out.push('\n');
        out.push_str(&self.lines[b.line][..b.col]);
        out
    }

    /// Inserts `text` at `at` and returns where it ends.
    pub fn insert(&mut self, at: Pos, text: &str) -> Pos {
        let at = self.clamp(at);
        if !text.contains('\n') {
            self.lines[at.line].insert_str(at.col, text);
            return Pos::new(at.line, at.col + text.len());
        }
        let tail = self.lines[at.line].split_off(at.col);
        let mut parts = text.split('\n');
        if let Some(first) = parts.next() {
            self.lines[at.line].push_str(first);
        }
        let mut new_lines: Vec<String> = parts.map(str::to_owned).collect();
        let end = Pos::new(at.line + new_lines.len(), new_lines.last().map_or(0, String::len));
        if let Some(last) = new_lines.last_mut() {
            last.push_str(&tail);
        }
        let at_line = at.line + 1;
        self.lines.splice(at_line..at_line, new_lines);
        end
    }

    /// Removes the text in `range` (sorted and clamped) and returns it.
    pub fn remove(&mut self, range: Range<Pos>) -> String {
        let (a, b) = sorted(self.clamp(range.start), self.clamp(range.end));
        if a == b {
            return String::new();
        }
        let removed = self.slice(a..b);
        if a.line == b.line {
            self.lines[a.line].replace_range(a.col..b.col, "");
        } else {
            let tail = self.lines[b.line][b.col..].to_owned();
            self.lines[a.line].truncate(a.col);
            self.lines[a.line].push_str(&tail);
            self.lines.drain(a.line + 1..=b.line);
        }
        removed
    }

    /// The position `n` chars after `pos`, counting a line break as one char.
    pub fn next_char(&self, pos: Pos) -> Pos {
        let pos = self.clamp(pos);
        let line = &self.lines[pos.line];
        match line[pos.col..].chars().next() {
            Some(ch) => Pos::new(pos.line, pos.col + ch.len_utf8()),
            None if pos.line + 1 < self.lines.len() => Pos::new(pos.line + 1, 0),
            None => pos,
        }
    }

    /// The position one char before `pos`, counting a line break as one char.
    pub fn prev_char(&self, pos: Pos) -> Pos {
        let pos = self.clamp(pos);
        let line = &self.lines[pos.line];
        match line[..pos.col].chars().next_back() {
            Some(ch) => Pos::new(pos.line, pos.col - ch.len_utf8()),
            None if pos.line > 0 => Pos::new(pos.line - 1, self.lines[pos.line - 1].len()),
            None => pos,
        }
    }

    /// The char at `pos`, or `\n` at a line's end (and `None` at the end of the text).
    pub fn char_at(&self, pos: Pos) -> Option<char> {
        let pos = self.clamp(pos);
        match self.lines[pos.line][pos.col..].chars().next() {
            Some(ch) => Some(ch),
            None if pos.line + 1 < self.lines.len() => Some('\n'),
            None => None,
        }
    }

    /// The char before `pos`, or `\n` at a line's start.
    pub fn char_before(&self, pos: Pos) -> Option<char> {
        let pos = self.clamp(pos);
        match self.lines[pos.line][..pos.col].chars().next_back() {
            Some(ch) => Some(ch),
            None if pos.line > 0 => Some('\n'),
            None => None,
        }
    }

    /// The byte offset of `pos` in [`Buffer::text`].
    pub fn offset_of(&self, pos: Pos) -> usize {
        let pos = self.clamp(pos);
        self.lines[..pos.line].iter().map(|line| line.len() + 1).sum::<usize>() + pos.col
    }

    /// The position of byte `offset` of [`Buffer::text`].
    pub fn pos_of_offset(&self, offset: usize) -> Pos {
        let mut rest = offset;
        for (i, line) in self.lines.iter().enumerate() {
            if rest <= line.len() {
                return self.clamp(Pos::new(i, rest));
            }
            rest -= line.len() + 1;
        }
        self.end()
    }
}

/// The two positions in order.
pub fn sorted(a: Pos, b: Pos) -> (Pos, Pos) {
    if a <= b { (a, b) } else { (b, a) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_remove_across_lines_round_trip() {
        let mut buffer = Buffer::from_text("hello\nworld");
        let end = buffer.insert(Pos::new(0, 2), "XY\nZ\n");
        assert_eq!(buffer.text(), "heXY\nZ\nllo\nworld");
        assert_eq!(end, Pos::new(2, 0));
        assert_eq!(end, end_of_insert(Pos::new(0, 2), "XY\nZ\n"));
        let removed = buffer.remove(Pos::new(0, 2)..end);
        assert_eq!(removed, "XY\nZ\n");
        assert_eq!(buffer.text(), "hello\nworld");
    }

    #[test]
    fn clamp_steps_back_to_a_char_boundary() {
        let buffer = Buffer::from_text("aé");
        assert_eq!(buffer.clamp(Pos::new(0, 2)), Pos::new(0, 1));
        assert_eq!(buffer.clamp(Pos::new(9, 0)), Pos::new(0, 3));
    }

    #[test]
    fn offsets_map_both_ways() {
        let buffer = Buffer::from_text("ab\ncd\n\nef");
        for offset in 0..=buffer.len_bytes() {
            assert_eq!(buffer.offset_of(buffer.pos_of_offset(offset)), offset);
        }
    }
}
