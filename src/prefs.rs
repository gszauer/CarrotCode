//! Edit › Preferences: the settings in Craft's preferences window, in its classic layout (PhotoCraft's): a page list
//! (with search) beside the shown page, each group in a framed box with aligned labels, over a draft that OK commits
//! and Cancel drops. On the desktop the window
//! opens in its own OS window; in the browser as a dialog over the app.

use crate::settings::{Settings, ThemeChoice};
use carrot_core::{Encoding, LineEnding};
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Entry, Gap, Show as _, ShowContainer as _};
use craft::ui::layout_components::Row;
use craft::ui::patterns::preferences::{
    GroupSpec, PageSpec, PrefValue, PreferencesDraft, PreferencesLayout, PreferencesModel, PreferencesState, PreferencesWindow, RowKind, RowSpec,
};
use egui::Ui;

/// The open window: its own state (the shown page, the search) and the settings it edits.
pub struct Prefs {
    state: PreferencesState,
    model: Model,
    /// The app time of the first pass, to keep frames coming while the window appears.
    opened_at: Option<f64>,
}

/// What a pass of the window asks the app to do.
#[derive(Default)]
pub struct PrefsPass {
    /// OK or Apply committed these settings.
    pub applied: Option<Settings>,
    /// The window was answered (OK, Cancel or its close) and is gone.
    pub closed: bool,
    pub open_languages_folder: bool,
    pub reload_languages: bool,
}

impl Prefs {
    /// The window over the app's settings now; `languages` adds the page of the user's language files (desktop only).
    pub fn new(settings: &Settings, languages: bool) -> Self {
        let model = Model { saved: settings.clone(), draft: settings.clone(), languages, actions: Actions::default() };
        Prefs { state: PreferencesState::default(), model, opened_at: None }
    }

    /// Whether the window opened less than a second ago, at app time `now`.
    pub fn opening(&mut self, now: f64) -> bool {
        now - *self.opened_at.get_or_insert(now) < 1.0
    }

    pub fn show(&mut self, ui: &mut Ui) -> PrefsPass {
        let out = PreferencesWindow::new(Bind::bound(&mut self.state))
            .title("Preferences")
            // PhotoCraft's preferences: framed groups, the buttons in a column at the end.
            .layout(PreferencesLayout::Classic)
            .size(egui::vec2(780.0, 560.0))
            .show(ui, &mut self.model);
        let actions = std::mem::take(&mut self.model.actions);
        PrefsPass {
            applied: out.applied.then(|| self.model.saved.clone()),
            closed: out.closed.is_some(),
            open_languages_folder: actions.open_folder,
            reload_languages: actions.reload,
        }
    }
}

/// Copies the settings the window shows from `from` into `to`, leaving the rest of `to` (recent files, find history,
/// what the View menu toggles) as it is.
pub fn copy_shown(from: &Settings, to: &mut Settings) {
    to.theme = from.theme;
    to.font_size = from.font_size;
    to.line_spacing = from.line_spacing;
    to.show_status_bar = from.show_status_bar;
    to.line_numbers = from.line_numbers;
    to.highlight_line = from.highlight_line;
    to.indent_guides = from.indent_guides;
    to.highlight_occurrences = from.highlight_occurrences;
    to.match_brackets = from.match_brackets;
    to.caret_blink = from.caret_blink;
    to.wrap = from.wrap;
    to.scroll_beyond_last_line = from.scroll_beyond_last_line;
    to.ruler = from.ruler;
    to.ruler_column = from.ruler_column;
    to.tab_width = from.tab_width;
    to.use_tabs = from.use_tabs;
    to.detect_indent = from.detect_indent;
    to.auto_indent = from.auto_indent;
    to.auto_pairs = from.auto_pairs;
    to.middle_click_closes = from.middle_click_closes;
    to.double_click_new = from.double_click_new;
    to.new_line_ending = from.new_line_ending;
    to.new_encoding = from.new_encoding;
    to.trim_on_save = from.trim_on_save;
    to.final_newline_on_save = from.final_newline_on_save;
    to.restore_session = from.restore_session;
}

/// The buttons of the Languages page pressed this pass.
#[derive(Default)]
struct Actions {
    open_folder: bool,
    reload: bool,
}

struct Model {
    saved: Settings,
    draft: Settings,
    languages: bool,
    actions: Actions,
}

const THEMES: [(&str, &str, ThemeChoice); 3] =
    [("system", "Match the system", ThemeChoice::System), ("light", "Light", ThemeChoice::Light), ("dark", "Dark", ThemeChoice::Dark)];
const ENDINGS: [(&str, &str, Option<LineEnding>); 4] = [
    ("platform", "This platform's", None),
    ("crlf", "Windows (CR LF)", Some(LineEnding::CrLf)),
    ("lf", "Unix (LF)", Some(LineEnding::Lf)),
    ("cr", "Classic Mac (CR)", Some(LineEnding::Cr)),
];

fn choice_id<T: PartialEq + Copy>(table: &[(&'static str, &'static str, T)], value: T) -> &'static str {
    table.iter().find(|(_, _, v)| *v == value).map_or(table[0].0, |(id, _, _)| id)
}

fn options<T>(table: &[(&'static str, &'static str, T)]) -> Vec<Entry<&'static str>> {
    table.iter().map(|(id, label, _)| Entry::new(*id, *label)).collect()
}

/// An encoding's option id: its place in `Encoding::ALL`.
fn encoding_id(e: Encoding) -> &'static str {
    const IDS: [&str; 8] = ["0", "1", "2", "3", "4", "5", "6", "7"];
    IDS[Encoding::ALL.iter().position(|x| *x == e).unwrap_or(0).min(IDS.len() - 1)]
}

impl PreferencesModel for Model {
    fn pages(&self) -> Vec<PageSpec<'_>> {
        let d = &self.draft;
        let encodings: Vec<Entry<&str>> = Encoding::ALL.iter().map(|e| Entry::new(encoding_id(*e), e.label())).collect();
        let mut pages = vec![
            // Every group has a title: the classic layout frames titled groups, so each page reads as boxes.
            PageSpec::new("appearance", "Appearance", Vec::new())
                .group(GroupSpec::new(
                    Some("Theme and Text"),
                    vec![
                        RowSpec::new("appearance.theme", "Theme", RowKind::choice(choice_id(&THEMES, d.theme), options(&THEMES)))
                            .keywords("dark light mode colour color"),
                        RowSpec::new("appearance.font_size", "Font size", RowKind::int(d.font_size.round() as i64, 6..=72).unit_text("pt")).keywords("zoom text"),
                        RowSpec::new("appearance.line_height", "Line height", RowKind::int((d.line_spacing * 100.0).round() as i64, 100..=300).unit_text("%"))
                            .keywords("spacing leading"),
                    ],
                ))
                .group(GroupSpec::new(Some("Window"), vec![RowSpec::new("appearance.status_bar", "Show the status bar", RowKind::Bool(d.show_status_bar))])),
            PageSpec::new("text", "Text Area", Vec::new())
                .group(GroupSpec::new(
                    Some("Show"),
                    vec![
                        RowSpec::new("text.line_numbers", "Line numbers", RowKind::Bool(d.line_numbers)).keywords("gutter"),
                        RowSpec::new("text.indent_guides", "Indent guides", RowKind::Bool(d.indent_guides)),
                        RowSpec::new("text.highlight_line", "Highlight the current line", RowKind::Bool(d.highlight_line)),
                        RowSpec::new("text.occurrences", "Highlight other occurrences of the word at the caret", RowKind::Bool(d.highlight_occurrences)),
                        RowSpec::new("text.brackets", "Highlight matching brackets", RowKind::Bool(d.match_brackets)),
                    ],
                ))
                .group(GroupSpec::new(
                    Some("Behaviour"),
                    vec![
                        RowSpec::new("text.wrap", "Word wrap", RowKind::Bool(d.wrap)),
                        RowSpec::new("text.caret_blink", "Blinking caret", RowKind::Bool(d.caret_blink)).keywords("cursor"),
                        RowSpec::new("text.scroll_beyond", "Scroll beyond the last line", RowKind::Bool(d.scroll_beyond_last_line)),
                    ],
                ))
                .group(GroupSpec::new(
                    Some("Edge Column"),
                    vec![
                        RowSpec::new("text.ruler", "Show the edge column", RowKind::Bool(d.ruler)).keywords("ruler margin line length"),
                        RowSpec::new("text.ruler_column", "At column", RowKind::int(d.ruler_column as i64, 20..=400)).enabled(d.ruler),
                    ],
                )),
            PageSpec::new("editing", "Editing", Vec::new())
                .group(GroupSpec::new(
                    Some("Indentation"),
                    vec![
                        RowSpec::new("editing.tab_width", "Tab width", RowKind::int(d.tab_width as i64, 1..=16)).keywords("indent size spaces"),
                        RowSpec::new("editing.use_tabs", "Indent with tabs", RowKind::Bool(d.use_tabs)).keywords("spaces"),
                        RowSpec::new("editing.detect_indent", "Detect indentation from the file", RowKind::Bool(d.detect_indent)),
                        RowSpec::new("editing.auto_indent", "Keep the indentation on a new line", RowKind::Bool(d.auto_indent)).keywords("auto-indent"),
                    ],
                ))
                .group(GroupSpec::new(
                    Some("Typing"),
                    vec![RowSpec::new("editing.auto_pairs", "Close brackets and quotes as they are typed", RowKind::Bool(d.auto_pairs)).keywords("auto-close pairs")],
                ))
                .group(GroupSpec::new(
                    Some("Tabs"),
                    vec![
                        RowSpec::new("editing.middle_click", "Close a tab with a middle click", RowKind::Bool(d.middle_click_closes)),
                        RowSpec::new("editing.double_click", "Double-click the empty tab bar for a new document", RowKind::Bool(d.double_click_new)),
                    ],
                )),
            PageSpec::new("files", "Files", Vec::new())
                .group(GroupSpec::new(
                    Some("New Documents"),
                    vec![
                        RowSpec::new("files.line_ending", "Line ending", RowKind::choice(choice_id(&ENDINGS, d.new_line_ending), options(&ENDINGS))).keywords("eol crlf lf"),
                        RowSpec::new("files.encoding", "Encoding", RowKind::choice(encoding_id(d.new_encoding), encodings)).keywords("utf-8 charset"),
                    ],
                ))
                .group(GroupSpec::new(
                    Some("Saving"),
                    vec![
                        RowSpec::new("files.trim", "Trim trailing spaces", RowKind::Bool(d.trim_on_save)).keywords("whitespace"),
                        RowSpec::new("files.final_newline", "End the file with a line break", RowKind::Bool(d.final_newline_on_save)).keywords("newline eof"),
                    ],
                ))
                .group(GroupSpec::new(
                    Some("Session"),
                    vec![
                        RowSpec::new("files.restore_session", "Remember open files and unsaved changes", RowKind::Bool(d.restore_session))
                            .keywords("restore backup snapshot")
                            .help("Open documents, and the text of unsaved ones, come back the next time Carrot Code starts."),
                    ],
                )),
        ];
        if self.languages {
            pages.push(
                PageSpec::new("languages", "Languages", Vec::new())
                    .group(GroupSpec::new(
                        Some("Language Files"),
                        vec![RowSpec::new("languages.files", "Language files", RowKind::CustomRows).keywords("syntax highlight folder reload definitions json").help(
                            "Your own language definitions are JSON files in the languages folder; one named like a built-in language \
                             replaces it. Reload them after editing.",
                        )],
                    ))
                    .footnote("The folder's README.txt describes the format."),
            );
        }
        pages
    }

    fn set(&mut self, key: &str, value: PrefValue) {
        let d = &mut self.draft;
        match (key, value) {
            ("appearance.theme", PrefValue::Choice(id)) => d.theme = THEMES.iter().find(|t| t.0 == id).map_or(d.theme, |t| t.2),
            ("appearance.font_size", PrefValue::Int(n)) => d.font_size = n.clamp(6, 72) as f32,
            ("appearance.line_height", PrefValue::Int(n)) => d.line_spacing = n.clamp(100, 300) as f32 / 100.0,
            ("appearance.status_bar", PrefValue::Bool(on)) => d.show_status_bar = on,
            ("text.line_numbers", PrefValue::Bool(on)) => d.line_numbers = on,
            ("text.highlight_line", PrefValue::Bool(on)) => d.highlight_line = on,
            ("text.indent_guides", PrefValue::Bool(on)) => d.indent_guides = on,
            ("text.occurrences", PrefValue::Bool(on)) => d.highlight_occurrences = on,
            ("text.brackets", PrefValue::Bool(on)) => d.match_brackets = on,
            ("text.caret_blink", PrefValue::Bool(on)) => d.caret_blink = on,
            ("text.wrap", PrefValue::Bool(on)) => d.wrap = on,
            ("text.scroll_beyond", PrefValue::Bool(on)) => d.scroll_beyond_last_line = on,
            ("text.ruler", PrefValue::Bool(on)) => d.ruler = on,
            ("text.ruler_column", PrefValue::Int(n)) => d.ruler_column = n.clamp(20, 400) as usize,
            ("editing.tab_width", PrefValue::Int(n)) => d.tab_width = n.clamp(1, 16) as usize,
            ("editing.use_tabs", PrefValue::Bool(on)) => d.use_tabs = on,
            ("editing.detect_indent", PrefValue::Bool(on)) => d.detect_indent = on,
            ("editing.auto_indent", PrefValue::Bool(on)) => d.auto_indent = on,
            ("editing.auto_pairs", PrefValue::Bool(on)) => d.auto_pairs = on,
            ("editing.middle_click", PrefValue::Bool(on)) => d.middle_click_closes = on,
            ("editing.double_click", PrefValue::Bool(on)) => d.double_click_new = on,
            ("files.line_ending", PrefValue::Choice(id)) => d.new_line_ending = ENDINGS.iter().find(|e| e.0 == id).map_or(d.new_line_ending, |e| e.2),
            ("files.encoding", PrefValue::Choice(id)) => {
                if let Some(e) = id.parse::<usize>().ok().and_then(|i| Encoding::ALL.get(i)) {
                    d.new_encoding = *e;
                }
            }
            ("files.trim", PrefValue::Bool(on)) => d.trim_on_save = on,
            ("files.final_newline", PrefValue::Bool(on)) => d.final_newline_on_save = on,
            ("files.restore_session", PrefValue::Bool(on)) => d.restore_session = on,
            _ => {}
        }
    }

    fn custom_row(&mut self, ui: &mut Ui, key: &str) -> bool {
        if key == "languages.files" {
            Row::new().gap(Gap::Item).show(ui, |ui, _| {
                if Button::new("Open Languages Folder").show(ui).clicked() {
                    self.actions.open_folder = true;
                }
                if Button::new("Reload Languages").show(ui).clicked() {
                    self.actions.reload = true;
                }
            });
        }
        // The buttons act on the files, not on the draft.
        false
    }

    fn custom_page(&mut self, _: &mut Ui, _: &str) -> bool {
        false
    }

    fn reset_page(&mut self, page: &str) {
        // Each page puts back its own settings' defaults.
        let x = Settings::default();
        let d = &mut self.draft;
        match page {
            "appearance" => (d.theme, d.font_size, d.line_spacing, d.show_status_bar) = (x.theme, x.font_size, x.line_spacing, x.show_status_bar),
            "text" => {
                (d.line_numbers, d.highlight_line, d.indent_guides) = (x.line_numbers, x.highlight_line, x.indent_guides);
                (d.highlight_occurrences, d.match_brackets, d.caret_blink) = (x.highlight_occurrences, x.match_brackets, x.caret_blink);
                (d.wrap, d.scroll_beyond_last_line, d.ruler, d.ruler_column) = (x.wrap, x.scroll_beyond_last_line, x.ruler, x.ruler_column);
            }
            "editing" => {
                (d.tab_width, d.use_tabs, d.detect_indent, d.auto_indent) = (x.tab_width, x.use_tabs, x.detect_indent, x.auto_indent);
                (d.auto_pairs, d.middle_click_closes, d.double_click_new) = (x.auto_pairs, x.middle_click_closes, x.double_click_new);
            }
            "files" => {
                (d.new_line_ending, d.new_encoding) = (x.new_line_ending, x.new_encoding);
                (d.trim_on_save, d.final_newline_on_save, d.restore_session) = (x.trim_on_save, x.final_newline_on_save, x.restore_session);
            }
            _ => {}
        }
    }
}

impl PreferencesDraft for Model {
    fn differs(&self) -> bool {
        self.draft != self.saved
    }

    fn apply(&mut self) -> Result<(), String> {
        self.saved = self.draft.clone();
        Ok(())
    }

    fn cancel(&mut self) {
        self.draft = self.saved.clone();
    }
}
