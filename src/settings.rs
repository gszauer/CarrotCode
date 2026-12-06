//! The settings the user changes from the menus and the Preferences window, and the session: the open documents,
//! how the panes split them, and the unsaved text of each (Notepad++'s session snapshot), so a restart picks up where
//! the user left off.

use crate::editor::view::ViewConfig;
use carrot_core::{Encoding, LineEnding, Pos, SearchMode};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub font_size: f32,
    pub line_spacing: f32,
    pub line_numbers: bool,
    pub wrap: bool,
    pub show_whitespace: bool,
    pub show_eol: bool,
    pub indent_guides: bool,
    pub highlight_line: bool,
    pub highlight_occurrences: bool,
    pub match_brackets: bool,
    /// Room after the last line to scroll it up the view; off by default, as in Notepad++. (Renamed from
    /// `scroll_past_end`, which was on by default, so saved settings take the new default.)
    pub scroll_beyond_last_line: bool,
    pub caret_blink: bool,
    pub auto_indent: bool,
    pub auto_pairs: bool,
    pub ruler: bool,
    pub ruler_column: usize,
    pub tab_width: usize,
    pub use_tabs: bool,
    pub detect_indent: bool,
    /// The line ending of new documents; `None` is the platform's.
    pub new_line_ending: Option<LineEnding>,
    pub new_encoding: Encoding,
    pub trim_on_save: bool,
    pub final_newline_on_save: bool,
    pub restore_session: bool,
    pub show_status_bar: bool,
    /// Close a tab with a middle click.
    pub middle_click_closes: bool,
    /// Double-click the empty part of the tab bar for a new document.
    pub double_click_new: bool,
    pub recent: Vec<String>,
    pub max_recent: usize,
    pub find: FindSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemeChoice::System,
            font_size: 13.0,
            line_spacing: 1.3,
            line_numbers: true,
            wrap: false,
            show_whitespace: false,
            show_eol: false,
            indent_guides: true,
            highlight_line: true,
            highlight_occurrences: true,
            match_brackets: true,
            scroll_beyond_last_line: false,
            caret_blink: true,
            auto_indent: true,
            auto_pairs: false,
            ruler: false,
            ruler_column: 100,
            tab_width: 4,
            use_tabs: false,
            detect_indent: true,
            new_line_ending: None,
            new_encoding: Encoding::Utf8,
            trim_on_save: false,
            final_newline_on_save: false,
            restore_session: true,
            show_status_bar: true,
            middle_click_closes: true,
            double_click_new: true,
            recent: Vec::new(),
            max_recent: 15,
            find: FindSettings::default(),
        }
    }
}

impl Settings {
    pub fn view_config(&self) -> ViewConfig {
        ViewConfig {
            font_size: self.font_size.clamp(6.0, 72.0),
            family: egui::FontFamily::Name(crate::fonts::EDITOR.into()),
            line_numbers: self.line_numbers,
            wrap: self.wrap,
            show_whitespace: self.show_whitespace,
            show_eol: self.show_eol,
            indent_guides: self.indent_guides,
            highlight_line: self.highlight_line,
            highlight_occurrences: self.highlight_occurrences,
            match_brackets: self.match_brackets,
            scroll_past_end: self.scroll_beyond_last_line,
            caret_blink: self.caret_blink,
            auto_indent: self.auto_indent,
            ruler: self.ruler.then_some(self.ruler_column),
            line_spacing: self.line_spacing.clamp(1.0, 2.5),
        }
    }

    pub fn load() -> Settings {
        crate::platform::load_store("settings").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            crate::platform::save_store("settings", &json);
        }
    }

    /// Puts `path` first in the recent files.
    pub fn add_recent(&mut self, path: &str) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_owned());
        self.recent.truncate(self.max_recent.max(1));
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FindSettings {
    pub history: Vec<String>,
    pub replace_history: Vec<String>,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub mode: SearchMode,
    pub wrap: bool,
    pub dot_all: bool,
    /// Search every open document, not only the current one.
    pub all_documents: bool,
    pub in_selection: bool,
}

impl Default for FindSettings {
    fn default() -> Self {
        FindSettings {
            history: Vec::new(),
            replace_history: Vec::new(),
            case_sensitive: false,
            whole_word: false,
            mode: SearchMode::Normal,
            wrap: true,
            dot_all: false,
            all_documents: false,
            in_selection: false,
        }
    }
}

/// One open document in a saved session.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionDoc {
    pub id: u64,
    pub path: Option<String>,
    pub untitled: usize,
    /// The text, in sessions written before backups had files of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The document's unsaved text is in its backup (`platform::load_backup`).
    #[serde(default)]
    pub backup: bool,
    /// The file's text was changed and not saved.
    pub dirty: bool,
    pub encoding: Encoding,
    pub line_ending: LineEnding,
    pub syntax: Option<String>,
    pub caret: Pos,
    pub anchor: Pos,
    pub scroll: [f64; 2],
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Session {
    pub docs: Vec<SessionDoc>,
    /// The panes, as a tree of splits over tab lists of document ids.
    pub panes: Option<PaneTree>,
    pub active: Option<u64>,
}

/// A serializable form of the pane layout.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum PaneTree {
    Tabs { docs: Vec<u64>, active: usize },
    Split { horizontal: bool, ratio: f32, a: Box<PaneTree>, b: Box<PaneTree> },
}

impl Session {
    pub fn load() -> Option<Session> {
        crate::platform::load_store("session").and_then(|s| serde_json::from_str(&s).ok())
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string(self) {
            crate::platform::save_store("session", &json);
        }
    }
}
