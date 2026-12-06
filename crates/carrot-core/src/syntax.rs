//! Syntax definitions in lite's form: a list of patterns tried in order at each position, pairs of start and end
//! patterns for strings and comments, optional sub-syntaxes inside a pair (CSS in HTML), and a symbol table that
//! turns matched words into keywords. Definitions are JSON (`languages/*.json`); a user can add more.

use crate::lua_pattern::{Pattern, PatternError};
use std::collections::HashMap;

/// What a token is, which picks its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenKind {
    Normal,
    Symbol,
    Comment,
    Keyword,
    Keyword2,
    Number,
    Literal,
    String,
    Operator,
    Function,
}

impl TokenKind {
    pub const ALL: [TokenKind; 10] = [
        TokenKind::Normal,
        TokenKind::Symbol,
        TokenKind::Comment,
        TokenKind::Keyword,
        TokenKind::Keyword2,
        TokenKind::Number,
        TokenKind::Literal,
        TokenKind::String,
        TokenKind::Operator,
        TokenKind::Function,
    ];

    fn parse(name: &str) -> Result<TokenKind, String> {
        Ok(match name {
            "normal" => TokenKind::Normal,
            "symbol" => TokenKind::Symbol,
            "comment" => TokenKind::Comment,
            "keyword" => TokenKind::Keyword,
            "keyword2" => TokenKind::Keyword2,
            "number" => TokenKind::Number,
            "literal" => TokenKind::Literal,
            "string" => TokenKind::String,
            "operator" => TokenKind::Operator,
            "function" => TokenKind::Function,
            other => return Err(format!("unknown token type \"{other}\"")),
        })
    }
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    fn into_vec(self) -> Vec<String> {
        match self {
            OneOrMany::One(s) => vec![s],
            OneOrMany::Many(v) => v,
        }
    }
}

#[derive(serde::Deserialize)]
struct PatternDef {
    pattern: OneOrMany,
    #[serde(rename = "type")]
    kind: OneOrMany,
    #[serde(default)]
    syntax: Option<String>,
}

#[derive(serde::Deserialize)]
struct SyntaxDef {
    name: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    headers: Vec<String>,
    #[serde(default)]
    comment: Option<String>,
    #[serde(default)]
    block_comment: Option<(String, String)>,
    #[serde(default)]
    patterns: Vec<PatternDef>,
    /// Token type to the words of that type.
    #[serde(default)]
    symbols: HashMap<String, Vec<String>>,
}

/// One rule of a syntax.
#[derive(Clone, Debug)]
pub struct Rule {
    pub start: Pattern,
    pub end: Option<Pattern>,
    pub escape: Option<u8>,
    pub kinds: Vec<TokenKind>,
    /// The syntax a pair holds, by its reference in the definition (resolved by [`SyntaxSet`]).
    pub sub: Option<String>,
    pub sub_index: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Syntax {
    pub name: String,
    pub files: Vec<Pattern>,
    pub file_sources: Vec<String>,
    pub headers: Vec<Pattern>,
    pub comment: Option<String>,
    pub block_comment: Option<(String, String)>,
    pub rules: Vec<Rule>,
    pub symbols: HashMap<String, TokenKind>,
}

impl Syntax {
    pub fn plain() -> Syntax {
        Syntax {
            name: "Plain Text".to_owned(),
            files: Vec::new(),
            file_sources: Vec::new(),
            headers: Vec::new(),
            comment: None,
            block_comment: None,
            rules: Vec::new(),
            symbols: HashMap::new(),
        }
    }

    pub fn from_json(json: &str) -> Result<Syntax, String> {
        let def: SyntaxDef = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let name = def.name.clone();
        let err = |what: &str, e: PatternError| format!("{name}: {what}: {e}");
        let files = def.files.iter().map(|p| Pattern::new(p).map_err(|e| err(p, e))).collect::<Result<_, _>>()?;
        let headers = def.headers.iter().map(|p| Pattern::new(p).map_err(|e| err(p, e))).collect::<Result<_, _>>()?;
        let mut rules = Vec::new();
        for p in def.patterns {
            let parts = p.pattern.into_vec();
            let kinds = p.kind.into_vec().iter().map(|k| TokenKind::parse(k)).collect::<Result<Vec<_>, _>>().map_err(|e| format!("{name}: {e}"))?;
            if kinds.is_empty() {
                return Err(format!("{name}: a pattern has no type"));
            }
            let rule = match parts.as_slice() {
                [single] => Rule { start: Pattern::new(single).map_err(|e| err(single, e))?, end: None, escape: None, kinds, sub: p.syntax, sub_index: None },
                [start, end, rest @ ..] => {
                    let escape = match rest {
                        [] => None,
                        [esc] => esc.bytes().next(),
                        _ => return Err(format!("{name}: a pattern pair takes at most an escape char")),
                    };
                    Rule {
                        start: Pattern::new(start).map_err(|e| err(start, e))?,
                        end: Some(Pattern::new(end).map_err(|e| err(end, e))?),
                        escape,
                        kinds,
                        sub: p.syntax,
                        sub_index: None,
                    }
                }
                [] => return Err(format!("{name}: an empty pattern")),
            };
            if rule.sub.is_some() && rule.end.is_none() {
                return Err(format!("{name}: only a pattern pair can hold a syntax"));
            }
            rules.push(rule);
        }
        if rules.len() > 254 {
            return Err(format!("{name}: more than 254 patterns"));
        }
        let mut symbols = HashMap::new();
        for (kind, words) in def.symbols {
            let kind = TokenKind::parse(&kind).map_err(|e| format!("{name}: {e}"))?;
            for word in words {
                symbols.insert(word, kind);
            }
        }
        Ok(Syntax {
            name: def.name,
            files,
            file_sources: def.files,
            headers,
            comment: def.comment,
            block_comment: def.block_comment,
            rules,
            symbols,
        })
    }

    /// The file extensions the definition names in patterns like `%.rs$`, for the file dialogs.
    pub fn extensions(&self) -> Vec<String> {
        let mut out = Vec::new();
        for src in &self.file_sources {
            let Some(rest) = src.strip_prefix("%.") else { continue };
            let rest = rest.trim_end_matches('$');
            if rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '+') {
                out.push(rest.to_owned());
            }
        }
        out
    }
}

/// Every syntax the editor knows; index 0 is plain text.
#[derive(Clone, Debug)]
pub struct SyntaxSet {
    syntaxes: Vec<Syntax>,
}

macro_rules! languages {
    ($($file:literal),* $(,)?) => {
        &[$(($file, include_str!(concat!("../languages/", $file)))),*]
    };
}

/// The definitions built into the editor.
pub const BUILT_IN: &[(&str, &str)] = languages!(
    "batch.json", "c.json", "cmake.json", "cpp.json", "csharp.json", "css.json", "diff.json", "dockerfile.json",
    "glsl.json", "go.json", "hlsl.json", "html.json", "ini.json", "java.json", "javascript.json", "json.json",
    "lua.json", "makefile.json", "markdown.json", "php.json", "python.json", "rust.json", "shell.json", "sql.json",
    "swift.json", "toml.json", "typescript.json", "xml.json", "yaml.json",
);

impl Default for SyntaxSet {
    fn default() -> Self {
        SyntaxSet::built_in()
    }
}

impl SyntaxSet {
    /// Plain text and the built-in definitions.
    pub fn built_in() -> SyntaxSet {
        let mut set = SyntaxSet { syntaxes: vec![Syntax::plain()] };
        for (file, json) in BUILT_IN {
            match Syntax::from_json(json) {
                Ok(syntax) => set.syntaxes.push(syntax),
                Err(error) => debug_assert!(false, "{file}: {error}"),
            }
        }
        set.resolve();
        set
    }

    /// Adds or replaces (by name) a definition, as a user's language file does.
    pub fn add(&mut self, syntax: Syntax) {
        match self.syntaxes.iter().position(|s| s.name == syntax.name) {
            Some(i) => self.syntaxes[i] = syntax,
            None => self.syntaxes.push(syntax),
        }
        self.resolve();
    }

    fn resolve(&mut self) {
        let refs: Vec<(usize, usize, String)> = self
            .syntaxes
            .iter()
            .enumerate()
            .flat_map(|(s, syn)| syn.rules.iter().enumerate().filter_map(move |(r, rule)| rule.sub.clone().map(|sub| (s, r, sub))))
            .collect();
        for (s, r, sub) in refs {
            let index = self.find_reference(&sub);
            self.syntaxes[s].rules[r].sub_index = Some(index.unwrap_or(0));
        }
    }

    /// A sub-syntax reference: a name (`CSS`) or a file name to detect by (`.css`).
    fn find_reference(&self, reference: &str) -> Option<usize> {
        if let Some(i) = self.syntaxes.iter().position(|s| s.name.eq_ignore_ascii_case(reference)) {
            return Some(i);
        }
        let probe = if reference.starts_with('.') { format!("file{reference}") } else { reference.to_owned() };
        self.syntaxes.iter().position(|s| s.files.iter().any(|p| p.is_match(&probe)))
    }

    pub fn get(&self, index: usize) -> &Syntax {
        self.syntaxes.get(index).unwrap_or(&self.syntaxes[0])
    }

    pub fn len(&self) -> usize {
        self.syntaxes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.syntaxes.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, &Syntax)> {
        self.syntaxes.iter().enumerate()
    }

    pub fn by_name(&self, name: &str) -> Option<usize> {
        self.syntaxes.iter().position(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// The syntax for a file named `name` whose first line is `first_line`: by name first, then by header.
    pub fn detect(&self, name: &str, first_line: &str) -> usize {
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        // The last definition that claims the file wins, so a user's definition overrides a built-in one.
        if let Some(i) = self.syntaxes.iter().rposition(|s| s.files.iter().any(|p| p.is_match(base))) {
            return i;
        }
        let head: String = first_line.chars().take(256).collect();
        self.syntaxes.iter().rposition(|s| s.headers.iter().any(|p| p.is_match(&head))).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_definition_loads() {
        for (file, json) in BUILT_IN {
            if let Err(error) = Syntax::from_json(json) {
                panic!("{file}: {error}");
            }
        }
    }

    #[test]
    fn detection_uses_names_then_headers() {
        let set = SyntaxSet::built_in();
        assert_eq!(set.get(set.detect("/a/b/main.rs", "")).name, "Rust");
        assert_eq!(set.get(set.detect("Makefile", "")).name, "Makefile");
        assert_eq!(set.get(set.detect("script", "#!/usr/bin/env python3")).name, "Python");
        assert_eq!(set.detect("notes.unknown", "hello"), 0);
    }

    #[test]
    fn html_holds_css_and_javascript() {
        let set = SyntaxSet::built_in();
        let html = set.get(set.by_name("HTML").unwrap());
        let subs: Vec<&str> = html.rules.iter().filter_map(|r| r.sub_index).map(|i| set.get(i).name.as_str()).collect();
        assert!(subs.contains(&"CSS") && subs.contains(&"JavaScript"));
    }
}
