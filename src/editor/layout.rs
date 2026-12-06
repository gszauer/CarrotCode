//! Where text goes on screen. The editor lays text on a grid of cells, as a terminal does: each char takes one cell,
//! a wide (CJK, emoji) char two, a tab runs to the next stop. With word wrap on, a line breaks into rows at the view's
//! width, after a space where it can. The cache keeps each line's width and row count, follows edits line by line,
//! and maps rows to lines with a prefix sum.

use carrot_core::{Buffer, LineChange, Pos, VerticalNav};

/// The cells `c` takes (a tab is measured where it is).
pub fn char_cells(c: char) -> usize {
    let u = c as u32;
    if u < 0x300 {
        return 1;
    }
    if is_zero_width(c) {
        return 0;
    }
    if matches!(u,
        0x1100..=0x115F | 0x231A..=0x231B | 0x2329..=0x232A | 0x23E9..=0x23EC | 0x23F0 | 0x23F3 | 0x25FD..=0x25FE
        | 0x2614..=0x2615 | 0x2648..=0x2653 | 0x267F | 0x2693 | 0x26A1 | 0x26AA..=0x26AB | 0x26BD..=0x26BE
        | 0x26C4..=0x26C5 | 0x26CE | 0x26D4 | 0x26EA | 0x26F2..=0x26F3 | 0x26F5 | 0x26FA | 0x26FD | 0x2705
        | 0x270A..=0x270B | 0x2728 | 0x274C | 0x274E | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27B0 | 0x27BF
        | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55 | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF | 0xA960..=0xA97F | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE10..=0xFE19 | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F004 | 0x1F0CF | 0x1F18E | 0x1F191..=0x1F19A | 0x1F200..=0x1F251
        | 0x1F300..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F7E0..=0x1F7EB | 0x1F90C..=0x1F9FF | 0x1FA70..=0x1FAFF
        | 0x20000..=0x3FFFD)
    {
        2
    } else {
        1
    }
}

/// Combining marks, joiners and variation selectors draw on the char before them.
pub fn is_zero_width(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A | 0x064B..=0x065F
        | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x200B..=0x200F
        | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0xE0100..=0xE01EF)
}

/// The cells from byte `from` to byte `to` of `line`, starting at cell `x0` (tabs align to `x0`'s grid).
pub fn cells_between(line: &str, from: usize, to: usize, x0: usize, tab: usize) -> usize {
    let tab = tab.max(1);
    let mut x = x0;
    for c in line[from..to].chars() {
        x = if c == '\t' { (x / tab + 1) * tab } else { x + char_cells(c) };
    }
    x - x0
}

/// The byte where each row of `line` starts when rows hold `cols` cells: breaks go after the last space that fits,
/// else before the char that does not.
pub fn wrap_starts(line: &str, cols: usize, tab: usize) -> Vec<usize> {
    let mut starts = vec![0];
    let cols = cols.max(8);
    let tab = tab.max(1);
    let mut x = 0usize;
    let mut row_start = 0usize;
    let mut last_break: Option<(usize, usize)> = None; // (byte after the space, x there)
    for (i, c) in line.char_indices() {
        let w = if c == '\t' { (x / tab + 1) * tab - x } else { char_cells(c) };
        if x + w > cols && i > row_start {
            let (at, at_x) = match last_break {
                Some((b, bx)) if b > row_start && b <= i => (b, bx),
                _ => (i, x),
            };
            starts.push(at);
            row_start = at;
            x -= at_x;
            last_break = None;
        }
        // Tabs after a break are measured from the new row's start.
        let w = if c == '\t' { (x / tab + 1) * tab - x } else { w };
        x += w;
        if c == ' ' || c == '\t' {
            last_break = Some((i + c.len_utf8(), x));
        }
    }
    starts
}

/// The per-line layout of one view of a document.
#[derive(Clone, Debug, Default)]
pub struct LayoutCache {
    /// Rows hold this many cells (word wrap), or `None`.
    pub wrap: Option<usize>,
    pub tab: usize,
    cells: Vec<u32>,
    rows: Vec<u32>,
    prefix: Vec<u64>,
    prefix_valid: bool,
    widest: Option<u32>,
    /// The document change sequence the cache has seen.
    pub seq: u64,
    pub valid: bool,
}

impl LayoutCache {
    fn measure(&self, line: &str) -> (u32, u32) {
        let cells = cells_between(line, 0, line.len(), 0, self.tab) as u32;
        let rows = match self.wrap {
            Some(cols) if cells as usize > cols => wrap_starts(line, cols, self.tab).len() as u32,
            _ => 1,
        };
        (cells, rows)
    }

    /// Lays every line out again.
    pub fn rebuild(&mut self, buffer: &Buffer, wrap: Option<usize>, tab: usize, seq: u64) {
        self.wrap = wrap;
        self.tab = tab;
        self.cells.clear();
        self.rows.clear();
        for line in buffer.lines() {
            let (c, r) = self.measure(line);
            self.cells.push(c);
            self.rows.push(r);
        }
        self.prefix_valid = false;
        self.widest = None;
        self.seq = seq;
        self.valid = true;
    }

    /// Follows line changes, re-measuring the lines they touched.
    pub fn apply(&mut self, buffer: &Buffer, changes: &[(u64, LineChange)]) {
        for (seq, c) in changes {
            if *seq <= self.seq {
                continue;
            }
            let end = (c.line + c.removed + 1).min(self.cells.len());
            let start = c.line.min(self.cells.len());
            let new: Vec<(u32, u32)> = (c.line..=c.line + c.added).map(|l| self.measure(buffer.line(l))).collect();
            // A later change in the same batch may have touched these lines again; measuring the current text is
            // right for them all the same.
            self.cells.splice(start..end, new.iter().map(|(c, _)| *c));
            self.rows.splice(start..end, new.iter().map(|(_, r)| *r));
            self.seq = *seq;
        }
        if self.cells.len() != buffer.len_lines() {
            let seq = self.seq;
            self.rebuild(buffer, self.wrap, self.tab, seq);
            return;
        }
        self.prefix_valid = false;
        self.widest = None;
    }

    fn ensure_prefix(&mut self) {
        if self.prefix_valid {
            return;
        }
        self.prefix.clear();
        self.prefix.reserve(self.rows.len() + 1);
        let mut total = 0u64;
        self.prefix.push(0);
        for r in &self.rows {
            total += *r as u64;
            self.prefix.push(total);
        }
        self.prefix_valid = true;
    }

    pub fn total_rows(&mut self) -> u64 {
        if self.wrap.is_none() {
            return self.rows.len() as u64;
        }
        self.ensure_prefix();
        *self.prefix.last().unwrap_or(&0)
    }

    /// The first row of `line`.
    pub fn row_of_line(&mut self, line: usize) -> u64 {
        if self.wrap.is_none() {
            return line as u64;
        }
        self.ensure_prefix();
        self.prefix[line.min(self.prefix.len() - 1)]
    }

    /// The line holding `row`, and the row's index within the line.
    pub fn line_at_row(&mut self, row: u64) -> (usize, usize) {
        let n = self.rows.len();
        if n == 0 {
            return (0, 0);
        }
        if self.wrap.is_none() {
            return ((row as usize).min(n - 1), 0);
        }
        self.ensure_prefix();
        let total = self.prefix[n];
        if row >= total {
            return (n - 1, self.rows[n - 1].saturating_sub(1) as usize);
        }
        // The last line whose first row is at or before `row`.
        let line = self.prefix.partition_point(|&p| p <= row) - 1;
        (line, (row - self.prefix[line]) as usize)
    }

    /// The widest line, in cells.
    pub fn widest(&mut self) -> u32 {
        if let Some(w) = self.widest {
            return w;
        }
        let w = self.cells.iter().copied().max().unwrap_or(0);
        self.widest = Some(w);
        w
    }

    /// The byte ranges of `line`'s rows.
    pub fn row_ranges(&self, line: &str) -> Vec<(usize, usize)> {
        let starts = match self.wrap {
            Some(cols) => wrap_starts(line, cols, self.tab),
            None => vec![0],
        };
        let mut out = Vec::with_capacity(starts.len());
        for (i, s) in starts.iter().enumerate() {
            let e = starts.get(i + 1).copied().unwrap_or(line.len());
            out.push((*s, e));
        }
        out
    }

    /// The row of `pos` within its line, and its cell column in that row.
    pub fn place(&self, buffer: &Buffer, pos: Pos) -> (usize, usize) {
        let line = buffer.line(pos.line);
        let ranges = self.row_ranges(line);
        // A position at a row boundary belongs to the row it starts.
        let k = ranges.iter().rposition(|(s, _)| *s <= pos.col).unwrap_or(0);
        let (s, _) = ranges[k];
        (k, cells_between(line, s, pos.col.max(s), 0, self.tab))
    }

    /// The byte column nearest cell `x` in row `k` of `line`.
    pub fn col_at(&self, line: &str, k: usize, x: f32) -> usize {
        let ranges = self.row_ranges(line);
        let (s, e) = ranges[k.min(ranges.len() - 1)];
        let last_row = k + 1 >= ranges.len();
        let tab = self.tab.max(1);
        let mut cx = 0usize;
        for (i, c) in line[s..e].char_indices() {
            let w = if c == '\t' { (cx / tab + 1) * tab - cx } else { char_cells(c) };
            if (cx as f32) + (w as f32) / 2.0 > x {
                return s + i;
            }
            cx += w;
        }
        // A wrapped row ends before its last char, so the caret stays on this row.
        if last_row || e == s { e } else { line[..e].char_indices().next_back().map_or(e, |(i, _)| i.max(s)) }
    }
}

/// Vertical motion over the rows of a layout; goals are cell columns.
pub struct RowNav<'a> {
    pub layout: std::cell::RefCell<&'a mut LayoutCache>,
}

impl VerticalNav for RowNav<'_> {
    fn vertical(&self, buffer: &Buffer, pos: Pos, goal: Option<f32>, rows: isize) -> (Pos, f32) {
        let mut layout = self.layout.borrow_mut();
        let (k, x) = layout.place(buffer, pos);
        let goal = goal.unwrap_or(x as f32);
        let row = layout.row_of_line(pos.line) as i64 + k as i64 + rows as i64;
        let total = layout.total_rows() as i64;
        if row < 0 {
            return (Pos::new(0, 0), goal);
        }
        if row >= total {
            return (buffer.end(), goal);
        }
        let (line, k) = layout.line_at_row(row as u64);
        let col = layout.col_at(buffer.line(line), k, goal);
        (Pos::new(line, col), goal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_breaks_after_spaces() {
        assert_eq!(wrap_starts("aaaa bbbb cccc", 10, 4), vec![0, 10]);
        assert_eq!(wrap_starts("aaaaaaaaaaaa", 8, 4), vec![0, 8]);
        assert_eq!(wrap_starts("short", 8, 4), vec![0]);
    }

    #[test]
    fn rows_map_to_lines_and_back() {
        let buffer = Buffer::from_text("aaaa bbbb cccc dddd\nx\naaaa bbbb cccc");
        let mut layout = LayoutCache::default();
        layout.rebuild(&buffer, Some(10), 4, 0);
        assert_eq!(layout.total_rows(), 5);
        assert_eq!(layout.line_at_row(3), (2, 0));
        assert_eq!(layout.row_of_line(2), 3);
        assert_eq!(layout.line_at_row(1), (0, 1));
    }

    #[test]
    fn vertical_motion_walks_wrapped_rows() {
        let buffer = Buffer::from_text("aaaa bbbb cccc\nxy");
        let mut layout = LayoutCache::default();
        layout.rebuild(&buffer, Some(10), 4, 0);
        let nav = RowNav { layout: std::cell::RefCell::new(&mut layout) };
        let (p, _) = nav.vertical(&buffer, Pos::new(0, 2), None, 1);
        assert_eq!(p, Pos::new(0, 12));
        let (p, _) = nav.vertical(&buffer, p, Some(2.0), 1);
        assert_eq!(p, Pos::new(1, 2));
    }

    #[test]
    fn wide_chars_take_two_cells() {
        assert_eq!(cells_between("a中b", 0, "a中b".len(), 0, 4), 4);
        assert_eq!(cells_between("\tx", 0, 2, 0, 4), 5);
    }
}
