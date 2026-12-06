//! Char classes, word boundaries and columns.

/// What a char is for word motion: word chars, punctuation runs and whitespace each form their own words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharClass {
    Word,
    Punct,
    Space,
}

pub fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

pub fn class_of(ch: char) -> CharClass {
    if ch.is_whitespace() {
        CharClass::Space
    } else if is_word_char(ch) {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

/// The byte range of the word around `col` in `line`: the word chars touching it, else the punctuation run, else
/// nothing.
pub fn word_at(line: &str, col: usize) -> Option<(usize, usize)> {
    let col = floor_boundary(line, col);
    let after = line[col..].chars().next();
    let before = line[..col].chars().next_back();
    let class = match (before.map(class_of), after.map(class_of)) {
        (_, Some(CharClass::Word)) | (Some(CharClass::Word), _) => CharClass::Word,
        (_, Some(CharClass::Punct)) => CharClass::Punct,
        (Some(CharClass::Punct), _) => CharClass::Punct,
        _ => return None,
    };
    let start = line[..col].char_indices().rev().take_while(|(_, ch)| class_of(*ch) == class).last().map_or(col, |(i, _)| i);
    let end = col + line[col..].chars().take_while(|ch| class_of(*ch) == class).map(char::len_utf8).sum::<usize>();
    (start < end).then_some((start, end))
}

/// The column after the next word end at or after `col` (lite's "next word end"): skips whitespace, then one run of
/// one class.
pub fn next_word_end(line: &str, col: usize) -> usize {
    let mut chars = line[col..].char_indices().peekable();
    let mut end = col;
    while let Some(&(i, ch)) = chars.peek() {
        if !ch.is_whitespace() {
            break;
        }
        end = col + i + ch.len_utf8();
        chars.next();
    }
    let Some(&(_, first)) = chars.peek() else { return line.len() };
    let class = class_of(first);
    for (i, ch) in chars {
        if class_of(ch) != class {
            return col + i;
        }
        end = col + i + ch.len_utf8();
    }
    end
}

/// The column of the previous word start before `col`: skips whitespace back, then one run of one class.
pub fn prev_word_start(line: &str, col: usize) -> usize {
    let mut chars = line[..col].char_indices().rev().peekable();
    while let Some(&(_, ch)) = chars.peek() {
        if !ch.is_whitespace() {
            break;
        }
        chars.next();
    }
    let Some(&(mut start, first)) = chars.peek() else { return 0 };
    let class = class_of(first);
    for (i, ch) in chars {
        if class_of(ch) != class {
            break;
        }
        start = i;
    }
    start
}

/// The byte length of the leading spaces and tabs of `line`.
pub fn indent_len(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// The visual column of byte `col` in `line`, with tabs to the next multiple of `tab_width` and each char one
/// column wide.
pub fn visual_col(line: &str, col: usize, tab_width: usize) -> usize {
    let tab_width = tab_width.max(1);
    let mut x = 0;
    for ch in line[..floor_boundary(line, col)].chars() {
        x = if ch == '\t' { (x / tab_width + 1) * tab_width } else { x + 1 };
    }
    x
}

/// The byte column whose visual column is nearest `x`.
pub fn col_for_visual(line: &str, x: usize, tab_width: usize) -> usize {
    let tab_width = tab_width.max(1);
    let mut at = 0;
    for (i, ch) in line.char_indices() {
        let next = if ch == '\t' { (at / tab_width + 1) * tab_width } else { at + 1 };
        if next > x {
            // The nearer boundary; a tie goes back.
            return if next - x < x - at { i + ch.len_utf8() } else { i };
        }
        at = next;
    }
    line.len()
}

/// `col` moved back onto a char boundary of `line`.
pub fn floor_boundary(line: &str, col: usize) -> usize {
    let mut col = col.min(line.len());
    while !line.is_char_boundary(col) {
        col -= 1;
    }
    col
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_motion_skips_space_then_one_class() {
        let line = "foo.bar  baz";
        assert_eq!(next_word_end(line, 0), 3);
        assert_eq!(next_word_end(line, 3), 4);
        assert_eq!(next_word_end(line, 7), 12);
        assert_eq!(prev_word_start(line, 12), 9);
        assert_eq!(prev_word_start(line, 9), 4);
        assert_eq!(prev_word_start(line, 4), 3);
    }

    #[test]
    fn word_at_prefers_word_chars() {
        assert_eq!(word_at("a foo_1(x)", 4), Some((2, 7)));
        assert_eq!(word_at("a foo(", 5), Some((2, 5)));
        assert_eq!(word_at("a  b", 2), None);
    }

    #[test]
    fn visual_columns_follow_tab_stops() {
        assert_eq!(visual_col("\tab", 1, 4), 4);
        assert_eq!(visual_col("a\tb", 2, 4), 4);
        assert_eq!(col_for_visual("\tab", 4, 4), 1);
        assert_eq!(col_for_visual("\tab", 5, 4), 2);
        assert_eq!(col_for_visual("ab", 9, 4), 2);
    }
}
