//! Lua 5.4 patterns, which lite's syntax definitions are written in. A port of the matcher of Lua's `lstrlib.c`
//! (MIT licence, see NOTICE) over bytes, with one change: bytes of 0x80 and up count as letters for `%a` and `%w`,
//! so identifiers in UTF-8 match as words.

use std::fmt;

const MAX_CAPTURES: usize = 32;
const MAX_DEPTH: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternError(pub String);

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A capture of a match: a byte range, or a position capture `()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capture {
    Range(usize, usize),
    Position(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
    pub captures: Vec<Capture>,
}

/// A checked pattern. A leading `^` anchors it, as in Lua.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    src: Vec<u8>,
    anchored: bool,
}

impl Pattern {
    pub fn new(pattern: &str) -> Result<Pattern, PatternError> {
        let bytes = pattern.as_bytes();
        let (anchored, src) = match bytes.first() {
            Some(b'^') => (true, bytes[1..].to_vec()),
            _ => (false, bytes.to_vec()),
        };
        validate(&src)?;
        Ok(Pattern { src, anchored })
    }

    /// Whether the pattern began with `^`.
    pub fn is_anchored(&self) -> bool {
        self.anchored
    }

    /// The first match in `subject` at or after `init`; with `anchored`, only a match starting at `init`.
    pub fn find(&self, subject: &[u8], init: usize, anchored: bool) -> Option<Match> {
        if init > subject.len() {
            return None;
        }
        let anchored = anchored || self.anchored;
        let mut s = init;
        loop {
            let mut ms = MatchState { src: subject, pat: &self.src, level: 0, capture: [(0, CAP_UNFINISHED); MAX_CAPTURES], depth: 0 };
            if let Some(end) = ms.do_match(s, 0) {
                let captures = (0..ms.level)
                    .map(|i| {
                        let (init, len) = ms.capture[i];
                        if len == CAP_POSITION { Capture::Position(init) } else { Capture::Range(init, init + len.max(0) as usize) }
                    })
                    .collect();
                return Some(Match { start: s, end, captures });
            }
            s += 1;
            if anchored || s > subject.len() {
                return None;
            }
        }
    }

    /// Whether the pattern matches anywhere in `subject`.
    pub fn is_match(&self, subject: &str) -> bool {
        self.find(subject.as_bytes(), 0, false).is_some()
    }
}

const CAP_UNFINISHED: isize = -1;
const CAP_POSITION: isize = -2;

fn validate(p: &[u8]) -> Result<(), PatternError> {
    let mut i = 0;
    let mut depth = 0i32;
    let mut captures = 0usize;
    while i < p.len() {
        match p[i] {
            b'(' => {
                depth += 1;
                captures += 1;
                if captures > MAX_CAPTURES {
                    return Err(PatternError("too many captures".into()));
                }
                i += 1;
            }
            b')' => {
                depth -= 1;
                if depth < 0 {
                    return Err(PatternError("invalid pattern capture".into()));
                }
                i += 1;
            }
            b'%' => match p.get(i + 1) {
                None => return Err(PatternError("malformed pattern (ends with '%')".into())),
                Some(b'b') => {
                    if i + 3 >= p.len() {
                        return Err(PatternError("missing arguments to '%b'".into()));
                    }
                    i += 4;
                }
                Some(b'f') => {
                    if p.get(i + 2) != Some(&b'[') {
                        return Err(PatternError("missing '[' after '%f' in pattern".into()));
                    }
                    i = class_end_checked(p, i + 2)?;
                }
                Some(_) => i += 2,
            },
            b'[' => i = class_end_checked(p, i)?,
            _ => i += 1,
        }
    }
    if depth != 0 {
        return Err(PatternError("unfinished capture".into()));
    }
    Ok(())
}

/// The index after the class starting at `i`, checking a set is closed.
fn class_end_checked(p: &[u8], mut i: usize) -> Result<usize, PatternError> {
    let c = p[i];
    i += 1;
    match c {
        b'%' => {
            if i >= p.len() {
                return Err(PatternError("malformed pattern (ends with '%')".into()));
            }
            Ok(i + 1)
        }
        b'[' => {
            if p.get(i) == Some(&b'^') {
                i += 1;
            }
            loop {
                if i >= p.len() {
                    return Err(PatternError("malformed pattern (missing ']')".into()));
                }
                let c = p[i];
                i += 1;
                if c == b'%' {
                    i += 1;
                }
                if p.get(i) == Some(&b']') {
                    return Ok(i + 1);
                }
                if i >= p.len() {
                    return Err(PatternError("malformed pattern (missing ']')".into()));
                }
            }
        }
        _ => Ok(i),
    }
}

fn match_class(c: u8, cl: u8) -> bool {
    let high = c >= 0x80;
    let res = match cl.to_ascii_lowercase() {
        b'a' => c.is_ascii_alphabetic() || high,
        b'c' => c.is_ascii_control(),
        b'd' => c.is_ascii_digit(),
        b'g' => c.is_ascii_graphic() || high,
        b'l' => c.is_ascii_lowercase(),
        b'p' => c.is_ascii_punctuation(),
        b's' => c == b' ' || (b'\t'..=b'\r').contains(&c),
        b'u' => c.is_ascii_uppercase(),
        b'w' => c.is_ascii_alphanumeric() || high,
        b'x' => c.is_ascii_hexdigit(),
        _ => return cl == c,
    };
    if cl.is_ascii_alphabetic() && cl.is_ascii_uppercase() { !res } else { res }
}

struct MatchState<'a> {
    src: &'a [u8],
    pat: &'a [u8],
    level: usize,
    capture: [(usize, isize); MAX_CAPTURES],
    depth: usize,
}

impl MatchState<'_> {
    fn p(&self, i: usize) -> u8 {
        self.pat.get(i).copied().unwrap_or(0)
    }

    fn s(&self, i: usize) -> u8 {
        self.src.get(i).copied().unwrap_or(0)
    }

    /// The index after the single-char class at `p` (the pattern is valid).
    fn class_end(&self, mut p: usize) -> usize {
        let c = self.p(p);
        p += 1;
        match c {
            b'%' => p + 1,
            b'[' => {
                if self.p(p) == b'^' {
                    p += 1;
                }
                loop {
                    if p >= self.pat.len() {
                        return p;
                    }
                    let c = self.p(p);
                    p += 1;
                    if c == b'%' && p < self.pat.len() {
                        p += 1;
                    }
                    if self.p(p) == b']' || p >= self.pat.len() {
                        return p + 1;
                    }
                }
            }
            _ => p,
        }
    }

    fn match_bracket_class(&self, c: u8, mut p: usize, ec: usize) -> bool {
        let mut sig = true;
        if self.p(p + 1) == b'^' {
            sig = false;
            p += 1;
        }
        loop {
            p += 1;
            if p >= ec {
                break;
            }
            if self.p(p) == b'%' {
                p += 1;
                if match_class(c, self.p(p)) {
                    return sig;
                }
            } else if self.p(p + 1) == b'-' && p + 2 < ec {
                p += 2;
                if self.p(p - 2) <= c && c <= self.p(p) {
                    return sig;
                }
            } else if self.p(p) == c {
                return sig;
            }
        }
        !sig
    }

    fn single_match(&self, s: usize, p: usize, ep: usize) -> bool {
        if s >= self.src.len() {
            return false;
        }
        let c = self.src[s];
        match self.p(p) {
            b'.' => true,
            b'%' => match_class(c, self.p(p + 1)),
            b'[' => self.match_bracket_class(c, p, ep - 1),
            pc => pc == c,
        }
    }

    fn do_match(&mut self, s: usize, p: usize) -> Option<usize> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        let result = self.match_inner(s, p);
        self.depth -= 1;
        result
    }

    fn match_inner(&mut self, mut s: usize, mut p: usize) -> Option<usize> {
        loop {
            if p >= self.pat.len() {
                return Some(s);
            }
            match self.p(p) {
                b'(' => {
                    return if self.p(p + 1) == b')' { self.start_capture(s, p + 2, CAP_POSITION) } else { self.start_capture(s, p + 1, CAP_UNFINISHED) };
                }
                b')' => return self.end_capture(s, p + 1),
                b'$' if p + 1 == self.pat.len() => {
                    return (s == self.src.len()).then_some(s);
                }
                b'%' if self.p(p + 1) == b'b' => {
                    let e = self.match_balance(s, p + 2)?;
                    s = e;
                    p += 4;
                    continue;
                }
                b'%' if self.p(p + 1) == b'f' => {
                    p += 2;
                    let ep = self.class_end(p);
                    let previous = if s == 0 { 0 } else { self.s(s - 1) };
                    let current = self.s(s);
                    if !self.match_bracket_class(previous, p, ep - 1) && self.match_bracket_class(current, p, ep - 1) {
                        p = ep;
                        continue;
                    }
                    return None;
                }
                b'%' if self.p(p + 1).is_ascii_digit() => {
                    s = self.match_capture(s, self.p(p + 1))?;
                    p += 2;
                    continue;
                }
                _ => {
                    let ep = self.class_end(p);
                    let next = self.p(ep);
                    if !self.single_match(s, p, ep) {
                        if matches!(next, b'*' | b'?' | b'-') {
                            p = ep + 1;
                            continue;
                        }
                        return None;
                    }
                    match next {
                        b'?' => {
                            if let Some(res) = self.do_match(s + 1, ep + 1) {
                                return Some(res);
                            }
                            p = ep + 1;
                            continue;
                        }
                        b'+' => return self.max_expand(s + 1, p, ep),
                        b'*' => return self.max_expand(s, p, ep),
                        b'-' => return self.min_expand(s, p, ep),
                        _ => {
                            s += 1;
                            p = ep;
                            continue;
                        }
                    }
                }
            }
        }
    }

    fn max_expand(&mut self, s: usize, p: usize, ep: usize) -> Option<usize> {
        let mut i = 0usize;
        while self.single_match(s + i, p, ep) {
            i += 1;
        }
        loop {
            if let Some(res) = self.do_match(s + i, ep + 1) {
                return Some(res);
            }
            if i == 0 {
                return None;
            }
            i -= 1;
        }
    }

    fn min_expand(&mut self, mut s: usize, p: usize, ep: usize) -> Option<usize> {
        loop {
            if let Some(res) = self.do_match(s, ep + 1) {
                return Some(res);
            }
            if self.single_match(s, p, ep) {
                s += 1;
            } else {
                return None;
            }
        }
    }

    fn start_capture(&mut self, s: usize, p: usize, what: isize) -> Option<usize> {
        let level = self.level;
        if level >= MAX_CAPTURES {
            return None;
        }
        self.capture[level] = (s, what);
        self.level = level + 1;
        let res = self.do_match(s, p);
        if res.is_none() {
            self.level -= 1;
        }
        res
    }

    fn end_capture(&mut self, s: usize, p: usize) -> Option<usize> {
        let l = (0..self.level).rev().find(|&i| self.capture[i].1 == CAP_UNFINISHED)?;
        self.capture[l].1 = (s - self.capture[l].0) as isize;
        let res = self.do_match(s, p);
        if res.is_none() {
            self.capture[l].1 = CAP_UNFINISHED;
        }
        res
    }

    fn match_balance(&self, s: usize, p: usize) -> Option<usize> {
        if s >= self.src.len() || self.src[s] != self.p(p) {
            return None;
        }
        let (b, e) = (self.p(p), self.p(p + 1));
        let mut cont = 1;
        let mut i = s + 1;
        while i < self.src.len() {
            let c = self.src[i];
            if c == e {
                cont -= 1;
                if cont == 0 {
                    return Some(i + 1);
                }
            } else if c == b {
                cont += 1;
            }
            i += 1;
        }
        None
    }

    fn match_capture(&self, s: usize, digit: u8) -> Option<usize> {
        let l = (digit - b'1') as usize;
        if l >= self.level || self.capture[l].1 < 0 {
            return None;
        }
        let (init, len) = (self.capture[l].0, self.capture[l].1 as usize);
        if self.src.len() - s >= len && self.src[init..init + len] == self.src[s..s + len] { Some(s + len) } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(p: &str, s: &str) -> Option<(usize, usize)> {
        Pattern::new(p).unwrap().find(s.as_bytes(), 0, false).map(|m| (m.start, m.end))
    }

    #[test]
    fn classes_sets_and_quantifiers() {
        assert_eq!(find("%d+", "ab123c"), Some((2, 5)));
        assert_eq!(find("[%a_][%w_]*", "  foo_1 x"), Some((2, 7)));
        assert_eq!(find("[^%s]+", "  xy "), Some((2, 4)));
        assert_eq!(find("a-b", "aaab"), Some((0, 4)));
        assert_eq!(find("colou?r", "color"), Some((0, 5)));
        assert_eq!(find("[]]", "a]"), Some((1, 2)));
        assert_eq!(find("0x%x+", "= 0x1F;"), Some((2, 6)));
    }

    #[test]
    fn anchors_frontiers_balance_and_backrefs() {
        assert_eq!(find("^ab", "xab"), None);
        assert_eq!(find("b$", "abb"), Some((2, 3)));
        assert_eq!(find("%f[%w]%w+", "  word"), Some((2, 6)));
        assert_eq!(find("[%a_][%w_]*%f[(]", "x = foo(1)"), Some((4, 7)));
        assert_eq!(find("%b()", "f(a(b)c) d"), Some((1, 8)));
        assert_eq!(find("([\"'])(.-)%1", "x = 'a\"b' y"), Some((4, 9)));
    }

    #[test]
    fn position_captures_report_offsets() {
        let m = Pattern::new("struct%s()[%a_][%w_]*").unwrap().find(b"struct foo", 0, false).unwrap();
        assert_eq!(m.captures, vec![Capture::Position(7)]);
    }

    #[test]
    fn utf8_letters_count_as_word_chars() {
        assert_eq!(find("[%a_][%w_]*", "naïve"), Some((0, 6)));
    }

    #[test]
    fn malformed_patterns_are_rejected() {
        assert!(Pattern::new("[abc").is_err());
        assert!(Pattern::new("abc%").is_err());
        assert!(Pattern::new("(ab").is_err());
        assert!(Pattern::new("%f").is_err());
    }
}
