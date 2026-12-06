//! Find and replace with Notepad++'s three modes: plain text, extended (with `\n`, `\t`, `\xNN` escapes) and regular
//! expressions. A search runs over the document's text joined with `\n`; matches are byte ranges of that text.

use crate::buffer::{Buffer, Pos};
use crate::text::is_word_char;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SearchMode {
    #[default]
    Normal,
    Extended,
    Regex,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SearchQuery {
    pub text: String,
    pub mode: SearchMode,
    pub case_sensitive: bool,
    pub whole_word: bool,
    /// In regex mode, `.` also matches a line break.
    pub dot_all: bool,
}

/// A compiled query.
#[derive(Clone, Debug)]
pub struct Matcher {
    regex: regex::Regex,
    whole_word: bool,
    mode: SearchMode,
}

impl Matcher {
    pub fn new(query: &SearchQuery) -> Result<Matcher, String> {
        if query.text.is_empty() {
            return Err("Enter text to find".to_owned());
        }
        let pattern = match query.mode {
            SearchMode::Normal => regex::escape(&query.text),
            SearchMode::Extended => regex::escape(&unescape(&query.text).replace("\r\n", "\n")),
            SearchMode::Regex => query.text.clone(),
        };
        let regex = regex::RegexBuilder::new(&pattern)
            .case_insensitive(!query.case_sensitive)
            .multi_line(true)
            .dot_matches_new_line(query.mode == SearchMode::Regex && query.dot_all)
            .crlf(false)
            .size_limit(1 << 24)
            .build()
            .map_err(|error| match error {
                regex::Error::Syntax(message) => message.lines().last().unwrap_or("invalid expression").trim().to_owned(),
                regex::Error::CompiledTooBig(_) => "the expression is too large".to_owned(),
                _ => "invalid expression".to_owned(),
            })?;
        Ok(Matcher { regex, whole_word: query.whole_word, mode: query.mode })
    }

    fn is_whole_word(&self, text: &str, range: &Range<usize>) -> bool {
        if !self.whole_word {
            return true;
        }
        let before = text[..range.start].chars().next_back();
        let after = text[range.end..].chars().next();
        let first = text[range.start..range.end].chars().next();
        let last = text[range.start..range.end].chars().next_back();
        let edge = |outside: Option<char>, inside: Option<char>| match (outside, inside) {
            (Some(o), Some(i)) => !(is_word_char(o) && is_word_char(i)),
            _ => true,
        };
        edge(before, first) && edge(after, last)
    }

    /// Every match, in order, without empty ones.
    pub fn find_all(&self, text: &str) -> Vec<Range<usize>> {
        self.regex.find_iter(text).map(|m| m.range()).filter(|r| !r.is_empty() && self.is_whole_word(text, r)).collect()
    }

    /// The first match at or after `from`, wrapping to the start when `wrap`.
    pub fn find_next(&self, text: &str, from: usize, wrap: bool) -> Option<Range<usize>> {
        let mut at = from.min(text.len());
        while !text.is_char_boundary(at) {
            at += 1;
        }
        let after = self.regex.find_iter(text).map(|m| m.range()).filter(|r| self.is_whole_word(text, r));
        let mut first = None;
        for r in after {
            if r.start >= at && !(r.is_empty() && r.start == from) {
                return Some(r);
            }
            if first.is_none() && !r.is_empty() {
                first = Some(r);
            }
        }
        if wrap { first } else { None }
    }

    /// The last match that ends at or before `before`, wrapping to the end when `wrap`.
    pub fn find_prev(&self, text: &str, before: usize, wrap: bool) -> Option<Range<usize>> {
        let mut last_before = None;
        let mut last = None;
        for r in self.regex.find_iter(text).map(|m| m.range()).filter(|r| !r.is_empty() && self.is_whole_word(text, r)) {
            if r.end <= before {
                last_before = Some(r.clone());
            }
            last = Some(r);
        }
        last_before.or(if wrap { last } else { None })
    }

    /// The text a match is replaced with: in regex mode `$1`, `\1` and `${name}` refer to groups; in extended and
    /// regex mode the escapes of extended mode apply.
    pub fn replacement(&self, text: &str, range: Range<usize>, template: &str) -> String {
        match self.mode {
            SearchMode::Normal => template.to_owned(),
            SearchMode::Extended => unescape(template),
            SearchMode::Regex => {
                let Some(caps) = self.regex.captures_at(text, range.start) else { return template.to_owned() };
                let template = regex_template(template);
                let mut out = String::new();
                caps.expand(&template, &mut out);
                out
            }
        }
    }
}

/// Turns `\1`..`\9` into `${1}` and applies the extended escapes, leaving `$` groups as they are.
fn regex_template(template: &str) -> String {
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some(d @ '0'..='9') => {
                    chars.next();
                    out.push_str(&format!("${{{d}}}"));
                }
                Some('n') => {
                    chars.next();
                    out.push('\n');
                }
                Some('t') => {
                    chars.next();
                    out.push('\t');
                }
                Some('r') => {
                    chars.next();
                }
                Some('\\') => {
                    chars.next();
                    out.push('\\');
                }
                Some('$') => {
                    chars.next();
                    out.push_str("$$");
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Notepad++'s extended escapes: `\n`, `\r`, `\t`, `\0`, `\\`, `\xNN` and `\uNNNN`.
pub fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('0') => out.push('\0'),
            Some('\\') => out.push('\\'),
            Some(kind @ ('x' | 'u')) => {
                let digits = if kind == 'x' { 2 } else { 4 };
                let hex: String = (0..digits).filter_map(|_| chars.next_if(char::is_ascii_hexdigit)).collect();
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(c) if hex.len() == digits => out.push(c),
                    _ => {
                        out.push('\\');
                        out.push(kind);
                        out.push_str(&hex);
                    }
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// The next occurrence of `needle` at or after `from`, as positions.
pub fn find_plain(buffer: &Buffer, needle: &str, from: Pos, case_sensitive: bool, whole_word: bool, wrap: bool) -> Option<(Pos, Pos)> {
    let query = SearchQuery { text: needle.to_owned(), case_sensitive, whole_word, ..SearchQuery::default() };
    let matcher = Matcher::new(&query).ok()?;
    let text = buffer.text();
    let r = matcher.find_next(&text, buffer.offset_of(from), wrap)?;
    Some((buffer.pos_of_offset(r.start), buffer.pos_of_offset(r.end)))
}

/// Every occurrence of `needle`, as positions.
pub fn find_all_plain(buffer: &Buffer, needle: &str, case_sensitive: bool, whole_word: bool) -> Vec<(Pos, Pos)> {
    let query = SearchQuery { text: needle.to_owned(), case_sensitive, whole_word, ..SearchQuery::default() };
    let Ok(matcher) = Matcher::new(&query) else { return Vec::new() };
    let text = buffer.text();
    ranges_to_positions(&text, &matcher.find_all(&text))
}

/// Byte ranges of `text` (a buffer's text) as positions, in one pass.
pub fn ranges_to_positions(text: &str, ranges: &[Range<usize>]) -> Vec<(Pos, Pos)> {
    let mut out = Vec::with_capacity(ranges.len());
    let mut line = 0usize;
    let mut line_start = 0usize;
    let mut scanned = 0usize;
    let mut locate = |offset: usize| {
        for (i, b) in text.as_bytes()[scanned..offset].iter().enumerate() {
            if *b == b'\n' {
                line += 1;
                line_start = scanned + i + 1;
            }
        }
        scanned = offset;
        Pos::new(line, offset - line_start)
    };
    for r in ranges {
        let a = locate(r.start);
        let b = locate(r.end);
        out.push((a, b));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(text: &str, mode: SearchMode) -> SearchQuery {
        SearchQuery { text: text.to_owned(), mode, ..SearchQuery::default() }
    }

    #[test]
    fn plain_search_is_literal_and_case_folds() {
        let m = Matcher::new(&q("a.b", SearchMode::Normal)).unwrap();
        assert_eq!(m.find_all("A.B axb a.b"), vec![0..3, 8..11]);
    }

    #[test]
    fn whole_word_rejects_matches_inside_words() {
        let mut query = q("foo", SearchMode::Normal);
        query.whole_word = true;
        let m = Matcher::new(&query).unwrap();
        assert_eq!(m.find_all("foo food _foo foo."), vec![0..3, 14..17]);
    }

    #[test]
    fn extended_mode_finds_line_breaks() {
        let m = Matcher::new(&q("a\\nb", SearchMode::Extended)).unwrap();
        assert_eq!(m.find_all("xa\nb"), vec![1..4]);
    }

    #[test]
    fn regex_replacement_expands_groups_both_ways() {
        let m = Matcher::new(&q("(\\w+)=(\\w+)", SearchMode::Regex)).unwrap();
        let text = "key=value";
        assert_eq!(m.replacement(text, 0..9, "\\2=$1"), "value=key");
    }

    #[test]
    fn find_next_wraps_and_find_prev_goes_back() {
        let m = Matcher::new(&q("ab", SearchMode::Normal)).unwrap();
        let text = "ab ab ab";
        assert_eq!(m.find_next(text, 7, true), Some(0..2));
        assert_eq!(m.find_next(text, 7, false), None);
        assert_eq!(m.find_prev(text, 5, true), Some(3..5));
        assert_eq!(m.find_prev(text, 1, true), Some(6..8));
    }

    #[test]
    fn ranges_map_to_positions() {
        let text = "ab\ncd\nef";
        assert_eq!(ranges_to_positions(text, &[1..4, 6..8]), vec![(Pos::new(0, 1), Pos::new(1, 1)), (Pos::new(2, 0), Pos::new(2, 2))]);
    }

    #[test]
    fn a_bad_regex_reports_an_error() {
        assert!(Matcher::new(&q("(", SearchMode::Regex)).is_err());
    }
}
