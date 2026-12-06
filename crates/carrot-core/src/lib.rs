//! The editing core of Carrot Code, after lite and lite-xl: a document of lines with any number of selections,
//! undo that merges typing, lite's pattern-based syntax highlighting, and Notepad++-style search. Nothing here draws
//! or knows about windows, so all of it is tested without a UI.

pub mod buffer;
pub mod document;
pub mod encoding;
pub mod highlight;
pub mod history;
pub mod lua_pattern;
pub mod search;
pub mod selection;
pub mod syntax;
pub mod text;

pub use buffer::{Buffer, Pos};
pub use document::{Document, Indent, LineChange, Motion, PlainNav, VerticalNav};
pub use encoding::{Encoding, LineEnding};
pub use highlight::{Highlighter, Token};
pub use search::{Matcher, SearchMode, SearchQuery};
pub use selection::Selection;
pub use syntax::{Syntax, SyntaxSet, TokenKind};
