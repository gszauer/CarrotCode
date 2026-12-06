//! The tokenizer and the per-line highlight cache, after lite-xl's: each line is tokenized from the state the line
//! before ended in. The state is a short byte string: at each nesting level, the index of the pair that is open (or
//! of the pair whose sub-syntax we are in). Lines are tokenized lazily, up to the last line a view shows, within a
//! byte budget per call, so a large file colours in over a few frames instead of stalling one.

use crate::buffer::{Buffer, Pos};
use crate::document::LineChange;
use crate::lua_pattern::{Capture, Match};
use crate::syntax::{Rule, Syntax, SyntaxSet, TokenKind};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub start: u32,
    pub end: u32,
}

/// Bytes of one line past which the rest is left uncoloured.
const MAX_LINE_BYTES: usize = 20_000;

/// The tokens of `line` (without its break) from `state`. lite tokenizes lines with their `\n`, which its patterns
/// may name, so the break is added here and cut from the tokens.
pub fn tokenize_line(set: &SyntaxSet, base: usize, line: &str, state: &[u8]) -> (Vec<Token>, Vec<u8>) {
    let mut text = String::with_capacity(line.len() + 1);
    text.push_str(line);
    text.push('\n');
    let (mut tokens, end) = tokenize(set, base, &text, state);
    let len = line.len() as u32;
    tokens.retain_mut(|t| {
        t.end = t.end.min(len);
        t.start < t.end
    });
    (tokens, end)
}

/// The tokens of one line from `state`, and the state the line ends in.
pub fn tokenize(set: &SyntaxSet, base: usize, text: &str, state: &[u8]) -> (Vec<Token>, Vec<u8>) {
    let mut t = Tokenizer { set, base, text, out: Vec::new(), state: if state.is_empty() { vec![0] } else { state.to_vec() }, ctx: Ctx::default() };
    t.run();
    (t.out, t.state)
}

#[derive(Clone, Copy, Debug, Default)]
struct Ctx {
    syntax: usize,
    /// The parent syntax and the index of its rule whose sub-syntax we are in.
    sub: Option<(usize, usize)>,
    /// The open pair of this level, as rule index + 1 (0 for none).
    pattern: usize,
    /// The index of this level's byte in the state.
    level: usize,
}

struct Tokenizer<'a> {
    set: &'a SyntaxSet,
    base: usize,
    text: &'a str,
    out: Vec<Token>,
    state: Vec<u8>,
    ctx: Ctx,
}

impl<'a> Tokenizer<'a> {
    fn syntax(&self, i: usize) -> &'a Syntax {
        self.set.get(i)
    }

    fn retrieve(&mut self) {
        let mut ctx = Ctx { syntax: self.base, ..Ctx::default() };
        for (i, &target) in self.state.iter().enumerate() {
            if target == 0 {
                break;
            }
            let Some(rule) = self.syntax(ctx.syntax).rules.get(target as usize - 1) else { break };
            match rule.sub_index {
                Some(sub) => {
                    ctx.sub = Some((ctx.syntax, target as usize - 1));
                    ctx.syntax = sub;
                    ctx.pattern = 0;
                    ctx.level = i + 1;
                }
                None => {
                    ctx.pattern = target as usize;
                    break;
                }
            }
        }
        self.ctx = ctx;
    }

    fn set_pattern(&mut self, index: usize) {
        self.ctx.pattern = index;
        let level = self.ctx.level;
        if level >= self.state.len() {
            self.state.resize(level, 0);
            self.state.push(index as u8);
        } else {
            self.state[level] = index as u8;
        }
    }

    fn push_sub(&mut self, rule: usize, sub: usize) {
        self.set_pattern(rule + 1);
        self.ctx.level += 1;
        self.ctx.sub = Some((self.ctx.syntax, rule));
        self.ctx.syntax = sub;
        self.ctx.pattern = 0;
    }

    fn pop_sub(&mut self) {
        self.ctx.level = self.ctx.level.saturating_sub(1);
        self.state.truncate(self.ctx.level + 1);
        self.set_pattern(0);
        self.retrieve();
    }

    fn push(&mut self, kind: TokenKind, start: usize, end: usize) {
        let start = start.max(self.out.last().map_or(0, |t| t.end as usize));
        let mut end = end.min(self.text.len());
        while !self.text.is_char_boundary(end) {
            end += 1;
        }
        if end <= start {
            return;
        }
        if let Some(last) = self.out.last_mut() {
            let last_blank = self.text[last.start as usize..last.end as usize].trim().is_empty();
            if last.kind == kind || last_blank {
                last.kind = kind;
                last.end = end as u32;
                return;
            }
        }
        self.out.push(Token { kind, start: start as u32, end: end as u32 });
    }

    /// Pushes a match: split at its position captures with one type per piece, each piece a symbol if the syntax
    /// names it.
    fn push_match(&mut self, syntax: usize, rule: &Rule, m: &Match) {
        let symbols = &self.syntax(syntax).symbols;
        let mut cuts: Vec<usize> = m.captures.iter().filter_map(|c| if let Capture::Position(p) = c { Some(*p) } else { None }).collect();
        if cuts.is_empty() {
            let text = &self.text[floor(self.text, m.start)..ceil(self.text, m.end)];
            let kind = symbols.get(text).copied().unwrap_or(rule.kinds[0]);
            self.push(kind, m.start, m.end);
            return;
        }
        cuts.insert(0, m.start);
        cuts.push(m.end);
        for (k, pair) in cuts.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            if b <= a {
                continue;
            }
            let text = &self.text[floor(self.text, a)..ceil(self.text, b)];
            let kind = symbols.get(text).copied().unwrap_or(*rule.kinds.get(k).unwrap_or(&rule.kinds[0]));
            self.push(kind, a, b);
        }
    }

    /// Finds `rule`'s start (or with `close`, end) pattern at or after `from`; `at_start` anchors it there. An
    /// escaped end delimiter is passed over.
    fn find(&self, rule: &Rule, from: usize, at_start: bool, close: bool) -> Option<Match> {
        let pattern = if close { rule.end.as_ref()? } else { &rule.start };
        if pattern.is_anchored() && from > 0 {
            return None;
        }
        let bytes = self.text.as_bytes();
        let mut next = from;
        loop {
            let m = pattern.find(bytes, next, at_start)?;
            if let Some(esc) = rule.escape {
                let escapes = bytes[..m.start].iter().rev().take_while(|b| **b == esc).count();
                if escapes % 2 == 1 {
                    if at_start || !close {
                        return None;
                    }
                    next = m.end.max(m.start + 1);
                    if next > bytes.len() {
                        return None;
                    }
                    continue;
                }
            }
            return Some(m);
        }
    }

    fn run(&mut self) {
        self.retrieve();
        let len = self.text.len().min(MAX_LINE_BYTES);
        let mut i = 0usize;
        while i < len {
            // Inside a pair: look for its end, unless the sub-syntax we are in ends first.
            if self.ctx.pattern > 0 {
                let syntax = self.ctx.syntax;
                let rule = &self.syntax(syntax).rules[self.ctx.pattern - 1];
                let found = self.find(rule, i, false, true);
                let kind = rule.kinds[0];
                let mut cont = true;
                if let Some((parent, sub_rule)) = self.ctx.sub {
                    let sub = &self.syntax(parent).rules[sub_rule];
                    if let Some(sm) = self.find(sub, i, false, true)
                        && found.as_ref().is_none_or(|f| sm.start < f.start)
                    {
                        self.push(kind, i, sm.start);
                        i = sm.start;
                        cont = false;
                    }
                }
                if cont {
                    match found {
                        Some(m) => {
                            self.push(kind, i, m.start);
                            self.push_match(syntax, rule, &m);
                            self.set_pattern(0);
                            i = m.end;
                        }
                        None => {
                            self.push(kind, i, self.text.len());
                            return;
                        }
                    }
                }
            }
            // The end of the sub-syntax we are in.
            while let Some((parent, sub_rule)) = self.ctx.sub {
                let sub = &self.syntax(parent).rules[sub_rule];
                match self.find(sub, i, true, true) {
                    Some(m) => {
                        let syntax = self.ctx.syntax;
                        self.push_match(syntax, sub, &m);
                        self.pop_sub();
                        i = m.end;
                    }
                    None => break,
                }
            }
            if i >= len {
                break;
            }
            // The first rule that matches here.
            let syntax = self.ctx.syntax;
            let mut matched = false;
            for (n, rule) in self.syntax(syntax).rules.iter().enumerate() {
                let Some(m) = self.find(rule, i, true, false) else { continue };
                if m.end <= m.start {
                    continue;
                }
                self.push_match(syntax, rule, &m);
                if rule.end.is_some() {
                    match rule.sub_index {
                        Some(sub) => self.push_sub(n, sub),
                        None => self.set_pattern(n + 1),
                    }
                }
                i = m.end;
                matched = true;
                break;
            }
            if !matched {
                let ch = self.text[floor(self.text, i)..].chars().next().map_or(1, char::len_utf8);
                self.push(TokenKind::Normal, i, i + ch);
                i = ceil(self.text, i + ch);
            }
        }
        if len < self.text.len() {
            self.push(TokenKind::Normal, len, self.text.len());
        }
    }
}

fn floor(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn hash_line(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

#[derive(Clone, Debug)]
struct LineInfo {
    init: Vec<u8>,
    end: Vec<u8>,
    hash: u64,
    tokens: Vec<Token>,
}

/// The highlight cache of one document.
#[derive(Clone, Debug)]
pub struct Highlighter {
    set: Arc<SyntaxSet>,
    syntax: usize,
    lines: Vec<Option<LineInfo>>,
    /// Lines before this one are tokenized from the right state.
    first_invalid: usize,
}

impl Highlighter {
    pub fn new(set: Arc<SyntaxSet>, syntax: usize) -> Self {
        Highlighter { set, syntax, lines: Vec::new(), first_invalid: 0 }
    }

    pub fn syntax(&self) -> usize {
        self.syntax
    }

    pub fn syntax_set(&self) -> &Arc<SyntaxSet> {
        &self.set
    }

    /// Switches the syntax (or the set, after a user definition loaded) and starts over.
    pub fn set_syntax(&mut self, set: Arc<SyntaxSet>, syntax: usize) {
        self.set = set;
        self.syntax = syntax;
        self.lines.clear();
        self.first_invalid = 0;
    }

    /// Follows the document's line changes.
    pub fn apply_changes(&mut self, changes: &[LineChange]) {
        for c in changes {
            if c.line >= self.lines.len() {
                self.first_invalid = self.first_invalid.min(c.line);
                continue;
            }
            let end = (c.line + c.removed + 1).min(self.lines.len());
            self.lines.splice(c.line..end, std::iter::repeat_n(None, c.added + 1));
            self.first_invalid = self.first_invalid.min(c.line);
        }
    }

    /// Tokenizes lines up to `up_to` within about `budget` bytes; returns whether it reached `up_to`.
    pub fn update(&mut self, buffer: &Buffer, up_to: usize, budget: usize) -> bool {
        let n = buffer.len_lines();
        if self.lines.len() < n {
            self.lines.resize(n, None);
        } else if self.lines.len() > n {
            self.lines.truncate(n);
        }
        let up_to = up_to.min(n.saturating_sub(1));
        if self.first_invalid > up_to {
            return true;
        }
        let mut state: Vec<u8> = match self.first_invalid.checked_sub(1).and_then(|l| self.lines[l].as_ref()) {
            Some(info) => info.end.clone(),
            None if self.first_invalid == 0 => vec![0],
            None => {
                self.first_invalid = 0;
                vec![0]
            }
        };
        let mut spent = 0usize;
        while self.first_invalid <= up_to {
            let l = self.first_invalid;
            let text = buffer.line(l);
            let hash = hash_line(text);
            match &self.lines[l] {
                Some(info) if info.init == state && info.hash == hash => state = info.end.clone(),
                _ => {
                    let (tokens, end) = if self.syntax == 0 { (Vec::new(), vec![0]) } else { tokenize_line(&self.set, self.syntax, text, &state) };
                    spent += text.len() + 16;
                    self.lines[l] = Some(LineInfo { init: state, end: end.clone(), hash, tokens });
                    state = end;
                }
            }
            self.first_invalid = l + 1;
            if spent > budget && self.first_invalid <= up_to {
                return false;
            }
        }
        true
    }

    /// The tokens of `line` whose text is `text`, if a tokenization of that text is cached (perhaps from a stale
    /// state, while the lines above it are still being redone).
    pub fn tokens(&self, line: usize, text: &str) -> Option<&[Token]> {
        let info = self.lines.get(line)?.as_ref()?;
        (info.hash == hash_line(text)).then_some(info.tokens.as_slice())
    }

    /// The kind of the token that holds `pos`, if the line is tokenized.
    pub fn kind_at(&self, buffer: &Buffer, pos: Pos) -> Option<TokenKind> {
        let tokens = self.tokens(pos.line, buffer.line(pos.line))?;
        let col = pos.col as u32;
        tokens.iter().find(|t| t.start <= col && col < t.end).map(|t| t.kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(set: &SyntaxSet, lang: &str, lines: &[&str]) -> Vec<Vec<(TokenKind, String)>> {
        let syntax = set.by_name(lang).unwrap();
        let mut state = vec![0];
        let mut out = Vec::new();
        for line in lines {
            let (tokens, end) = tokenize_line(set, syntax, line, &state);
            out.push(tokens.iter().map(|t| (t.kind, line[t.start as usize..t.end as usize].trim().to_owned())).collect());
            state = end;
        }
        out
    }

    #[test]
    fn keywords_strings_and_comments() {
        let set = SyntaxSet::built_in();
        let lines = kinds(&set, "C", &["int x = \"a\\\"b\"; // hi"]);
        let line = &lines[0];
        assert!(line.contains(&(TokenKind::String, "\"a\\\"b\"".to_owned())));
        assert!(line.contains(&(TokenKind::Comment, "// hi".to_owned())));
        assert!(line.iter().any(|(k, t)| *k == TokenKind::Keyword2 && t == "int"));
    }

    #[test]
    fn block_comments_carry_across_lines() {
        let set = SyntaxSet::built_in();
        let lines = kinds(&set, "C", &["a /* one", "two", "three */ b"]);
        assert_eq!(lines[1], vec![(TokenKind::Comment, "two".to_owned())]);
        assert_eq!(lines[2][0], (TokenKind::Comment, "three */".to_owned()));
    }

    #[test]
    fn sub_syntaxes_enter_and_leave() {
        let set = SyntaxSet::built_in();
        let lines = kinds(&set, "HTML", &["<script>", "var x = 1;", "</script>", "<p>"]);
        assert!(lines[1].iter().any(|(k, t)| *k == TokenKind::Keyword && t == "var"));
        let joined: String = lines[3].iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(joined, "<p>");
    }

    #[test]
    fn tokens_cover_the_line_on_char_boundaries() {
        let set = SyntaxSet::built_in();
        for (lang, line) in [("Rust", "let é = \"ü\"; // ß"), ("Markdown", "# Tïtle *ä*"), ("Python", "x = 'ö' # ç")] {
            let syntax = set.by_name(lang).unwrap();
            let (tokens, _) = tokenize_line(&set, syntax, line, &[0]);
            let mut at = 0;
            for t in &tokens {
                assert!(line.is_char_boundary(t.start as usize) && line.is_char_boundary(t.end as usize));
                assert_eq!(t.start as usize, at, "{lang}: gap before {t:?}");
                at = t.end as usize;
            }
            assert_eq!(at, line.len());
        }
    }

    #[test]
    fn the_cache_follows_edits() {
        let set = Arc::new(SyntaxSet::built_in());
        let c = set.by_name("C").unwrap();
        let mut doc = crate::Document::new("a\nb\nc");
        let mut h = Highlighter::new(set, c);
        assert!(h.update(doc.buffer(), 2, usize::MAX));
        doc.set_cursor(Pos::new(0, 0));
        doc.insert_text("/*");
        h.apply_changes(&doc.take_line_changes());
        assert!(h.update(doc.buffer(), 2, usize::MAX));
        assert_eq!(h.kind_at(doc.buffer(), Pos::new(2, 0)), Some(TokenKind::Comment));
    }
}
