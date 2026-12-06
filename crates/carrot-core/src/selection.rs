//! Selections: an anchor where the selection began and a head where the caret is. A document holds one or more,
//! sorted and never overlapping, as lite-xl's multi-cursor documents do.

use crate::buffer::{Pos, sorted};

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
    /// The horizontal place vertical motion keeps, in the units of the [`VerticalNav`](crate::VerticalNav) that set
    /// it.
    #[serde(skip)]
    pub goal: Option<f32>,
}

impl Selection {
    pub fn cursor(pos: Pos) -> Self {
        Selection { anchor: pos, head: pos, goal: None }
    }

    pub fn new(anchor: Pos, head: Pos) -> Self {
        Selection { anchor, head, goal: None }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn start(&self) -> Pos {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> Pos {
        self.anchor.max(self.head)
    }

    pub fn range(&self) -> (Pos, Pos) {
        sorted(self.anchor, self.head)
    }

    /// Whether the head is before the anchor.
    pub fn is_backward(&self) -> bool {
        self.head < self.anchor
    }

    /// Whether `pos` lies inside the selection (its ends included for a caret).
    pub fn contains(&self, pos: Pos) -> bool {
        let (a, b) = self.range();
        a <= pos && pos <= b
    }

    /// The lines the selection touches; a selection that ends at a line's start leaves that line out.
    pub fn line_span(&self) -> (usize, usize) {
        let (a, b) = self.range();
        let last = if b.line > a.line && b.col == 0 { b.line - 1 } else { b.line };
        (a.line, last)
    }

    /// A selection over the same range, keeping its direction.
    pub fn with_range(&self, start: Pos, end: Pos) -> Self {
        if self.is_backward() { Selection::new(end, start) } else { Selection::new(start, end) }
    }
}

/// Sorts `sels`, merges those that overlap (and carets at one place), and returns where the one that was at
/// `primary` went.
pub fn normalize(sels: &mut Vec<Selection>, primary: usize) -> usize {
    if sels.is_empty() {
        sels.push(Selection::cursor(Pos::default()));
        return 0;
    }
    let primary = primary.min(sels.len() - 1);
    let mut indexed: Vec<(usize, Selection)> = sels.drain(..).enumerate().collect();
    indexed.sort_by(|a, b| a.1.start().cmp(&b.1.start()).then(a.1.end().cmp(&b.1.end())));
    let mut out: Vec<(bool, Selection)> = Vec::with_capacity(indexed.len());
    for (i, sel) in indexed {
        let is_primary = i == primary;
        if let Some((last_primary, last)) = out.last_mut() {
            // Overlapping ranges merge, and so does a caret on another selection's edge; two ranges that only touch
            // stay apart (adjacent matches of Select Next).
            let overlaps = sel.start() < last.end()
                || sel.start() == last.start()
                || ((last.is_empty() || sel.is_empty()) && sel.start() == last.end());
            if overlaps {
                let start = last.start().min(sel.start());
                let end = last.end().max(sel.end());
                let backward = if is_primary { sel.is_backward() } else { last.is_backward() };
                *last = if backward { Selection::new(end, start) } else { Selection::new(start, end) };
                *last_primary |= is_primary;
                continue;
            }
        }
        out.push((is_primary, sel));
    }
    let primary = out.iter().position(|(p, _)| *p).unwrap_or(out.len() - 1);
    sels.extend(out.into_iter().map(|(_, sel)| sel));
    primary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_merges_overlaps_and_tracks_the_primary() {
        let mut sels = vec![
            Selection::new(Pos::new(2, 0), Pos::new(2, 5)),
            Selection::new(Pos::new(0, 0), Pos::new(0, 4)),
            Selection::new(Pos::new(0, 2), Pos::new(0, 8)),
            Selection::cursor(Pos::new(5, 0)),
            Selection::cursor(Pos::new(5, 0)),
        ];
        let primary = normalize(&mut sels, 2);
        assert_eq!(sels.len(), 3);
        assert_eq!(sels[0].range(), (Pos::new(0, 0), Pos::new(0, 8)));
        assert_eq!(primary, 0);
    }

    #[test]
    fn touching_selections_stay_apart() {
        let mut sels = vec![Selection::new(Pos::new(0, 0), Pos::new(0, 3)), Selection::new(Pos::new(0, 3), Pos::new(0, 6))];
        normalize(&mut sels, 0);
        assert_eq!(sels.len(), 2);
    }
}
