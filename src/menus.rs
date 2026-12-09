//! The menus, as one model that both bars read: on macOS the native menu bar at the top of the screen, laid out the
//! way Mac apps lay theirs out (the app menu with Settings and Quit; Window with the open documents), and on
//! Windows, Linux and the web the bar in the window's title bar, as Notepad++ has it. On Linux the menus are also
//! exported to the desktop's menu bar (Moonlighter's), and leave the window while it shows them (`global_menu.rs`).
//!
//! Every row runs a command. Rows that pick from a list (a language, an encoding, an open tab) run one command with the
//! choice as its parameter.

use crate::app::CarrotApp;
use crate::commands::Cmd;
use crate::settings::ThemeChoice;
use carrot_core::{Encoding, LineEnding};
use craft::menu::{Document, Item, ItemRole, Layout, LayoutOptions, Menu, MenuBar, MenuRole, Node, Target, layout};
use craft::ui::contract::Tracked;
use craft::ui::runtime::commands::{CommandRef, EditCommands, chord, holder, resolve};
use serde_json::{Value, json};

/// The name the Mac app menu, Hide and Quit show.
pub const APP_NAME: &str = "Carrot Code";

/// The menu titles' preferred mnemonic letters (Alt+letter on Windows and Linux).
pub const MNEMONICS: [(&str, char); 7] = [
    ("File", 'F'),
    ("Edit", 'E'),
    ("Search", 'S'),
    ("View", 'V'),
    ("Encoding", 'N'),
    ("Highlight", 'H'),
    ("Window", 'W'),
];

/// The preferred mnemonic letter of the menu titled `title`, for the desktop's menu bar.
#[cfg(target_os = "linux")]
pub fn mnemonic(title: &str) -> Option<char> {
    MNEMONICS.iter().find(|(t, _)| *t == title).map(|(_, letter)| *letter)
}

/// `cmd` with a parameter, for a row that picks one entry of a list.
pub fn with_param(cmd: Cmd, params: Value) -> CommandRef {
    let mut command: CommandRef = cmd.into();
    command.params = params;
    command
}

/// The menu bar for the app's state now.
pub fn model(app: &CarrotApp, ctx: &egui::Context) -> MenuBar {
    let item = |command: CommandRef| -> Item {
        let resolved = resolve(ctx, command.clone());
        let mut item = Item::new(command.clone(), resolved.label.to_string());
        if let Some(c) = chord(ctx, &command) {
            item = item.shortcut(c);
        }
        item
    };
    let cmd = |c: Cmd| -> Node { item(c.into()).into() };
    let edit = |c: EditCommands| -> Item { item(c.into()) };
    let check = |c: Cmd, on: bool| -> Node { item(c.into()).check(on).into() };
    let radio = |c: Cmd, on: bool| -> Node { item(c.into()).radio(on).into() };
    let pick = |command: CommandRef, label: String, on: bool| -> Node { Item::new(command, label).radio(on).into() };

    let s = &app.settings;
    let ed = app.ws.active_doc();
    let has_file = ed.is_some_and(|e| e.path.as_ref().is_some_and(|p| p.is_absolute()));
    let eol = ed.map(|e| e.line_ending);
    let enc = ed.map(|e| e.encoding);
    let syntax = ed.map(|e| e.highlighter.syntax());
    let read_only = ed.is_some_and(|e| e.read_only);
    let web = cfg!(target_arch = "wasm32");

    let mut file = vec![cmd(Cmd::New), cmd(Cmd::Open), cmd(Cmd::ReopenClosed), item(Cmd::Reload.into()).enabled(has_file).into(), Node::Separator];
    file.extend([cmd(Cmd::Save), cmd(Cmd::SaveAs), cmd(Cmd::SaveAll), Node::Separator]);
    file.extend([cmd(Cmd::Close), cmd(Cmd::CloseAll), cmd(Cmd::CloseOthers), cmd(Cmd::CloseUnchanged), Node::Separator]);
    file.extend([cmd(Cmd::CopyPath), cmd(Cmd::CopyName)]);
    if !web {
        file.push(item(Cmd::Reveal.into()).enabled(has_file).into());
    }

    let can_undo = ed.is_some_and(|e| e.doc.can_undo());
    let can_redo = ed.is_some_and(|e| e.doc.can_redo());
    let edit_menu = vec![
        edit(EditCommands::Undo).enabled(can_undo).into(),
        edit(EditCommands::Redo).enabled(can_redo).into(),
        Node::Separator,
        edit(EditCommands::Cut).into(),
        edit(EditCommands::Copy).into(),
        edit(EditCommands::Paste).into(),
        edit(EditCommands::Delete).into(),
        edit(EditCommands::SelectAll).into(),
        Node::Separator,
        Node::submenu(
            "Line Operations",
            vec![
                cmd(Cmd::Duplicate),
                cmd(Cmd::DeleteLine),
                cmd(Cmd::MoveLineUp),
                cmd(Cmd::MoveLineDown),
                cmd(Cmd::JoinLines),
                cmd(Cmd::InsertLineAbove),
                cmd(Cmd::InsertLineBelow),
                Node::Separator,
                cmd(Cmd::SortAsc),
                cmd(Cmd::SortDesc),
                cmd(Cmd::SortInsensitive),
                cmd(Cmd::ReverseLines),
                cmd(Cmd::UniqueLines),
                cmd(Cmd::RemoveEmptyLines),
            ],
        ),
        Node::submenu("Comment", vec![cmd(Cmd::ToggleComment), cmd(Cmd::ToggleBlockComment)]),
        Node::submenu("Convert Case", vec![cmd(Cmd::Upper), cmd(Cmd::Lower), cmd(Cmd::TitleCase), cmd(Cmd::InvertCase)]),
        Node::submenu("Blank Operations", vec![cmd(Cmd::TrimTrailing), cmd(Cmd::TrimLeading), cmd(Cmd::SpacesToTabs), cmd(Cmd::TabsToSpaces)]),
        Node::submenu("Indent", vec![cmd(Cmd::Indent), cmd(Cmd::Unindent)]),
        Node::submenu(
            "EOL Conversion",
            vec![radio(Cmd::EolCrlf, eol == Some(LineEnding::CrLf)), radio(Cmd::EolLf, eol == Some(LineEnding::Lf)), radio(Cmd::EolCr, eol == Some(LineEnding::Cr))],
        ),
        Node::Separator,
        check(Cmd::ReadOnly, read_only),
        Node::Separator,
        // The layouts place it: last in Edit on Windows, Linux and the web, the app menu's Settings on the Mac.
        item(Cmd::Preferences.into()).role(ItemRole::Settings).into(),
    ];

    let search = vec![
        cmd(Cmd::Find),
        cmd(Cmd::Replace),
        cmd(Cmd::FindNext),
        cmd(Cmd::FindPrev),
        cmd(Cmd::FindSelected),
        Node::Separator,
        cmd(Cmd::FindAllCurrent),
        cmd(Cmd::FindAllOpen),
        cmd(Cmd::ReplaceAll),
        cmd(Cmd::SelectMatches),
        cmd(Cmd::Count),
        Node::Separator,
        cmd(Cmd::NextResult),
        cmd(Cmd::PrevResult),
        Node::Separator,
        cmd(Cmd::GoToLine),
    ];

    let view = vec![
        Node::submenu(
            "Theme",
            vec![radio(Cmd::ThemeSystem, s.theme == ThemeChoice::System), radio(Cmd::ThemeLight, s.theme == ThemeChoice::Light), radio(Cmd::ThemeDark, s.theme == ThemeChoice::Dark)],
        ),
        check(Cmd::StatusBar, s.show_status_bar),
        Node::Separator,
        check(Cmd::Wrap, s.wrap),
        Node::submenu(
            "Show Symbol",
            vec![
                check(Cmd::ShowWhitespace, s.show_whitespace),
                check(Cmd::ShowEol, s.show_eol),
                check(Cmd::ShowAll, s.show_whitespace && s.show_eol),
                Node::Separator,
                check(Cmd::IndentGuides, s.indent_guides),
            ],
        ),
        check(Cmd::LineNumbers, s.line_numbers),
        check(Cmd::HighlightLine, s.highlight_line),
        check(Cmd::Ruler, s.ruler),
        Node::Separator,
        Node::submenu("Zoom", vec![cmd(Cmd::ZoomIn), cmd(Cmd::ZoomOut), cmd(Cmd::ZoomReset)]),
        Node::Separator,
        check(Cmd::ResultsPanel, app.find.results_open),
    ];

    let encoding = {
        let pick_encoding = |e: Encoding, reread: bool, on: bool| {
            let index = Encoding::ALL.iter().position(|x| *x == e).unwrap_or(0);
            let command = with_param(if reread { Cmd::ReopenEncoding } else { Cmd::SetEncoding }, json!({ "index": index }));
            if reread { Item::new(command, e.label()).into() } else { pick(command, e.label().to_owned(), on) }
        };
        let mut rows: Vec<Node> = Encoding::ALL.iter().map(|e| pick_encoding(*e, false, enc == Some(*e))).collect();
        rows.push(Node::Separator);
        rows.push(Node::submenu("Reopen with Encoding", Encoding::ALL.iter().map(|e| pick_encoding(*e, true, false)).collect()).enabled(has_file));
        rows.push(Node::Separator);
        // Encode takes the document in front; Encode All needs more than one.
        rows.push(Node::submenu(
            "QR",
            vec![
                item(Cmd::QrEncode.into()).enabled(ed.is_some()).into(),
                item(Cmd::QrEncodeAll.into()).enabled(app.ws.docs.len() > 1).into(),
                Node::Separator,
                cmd(Cmd::QrDecode),
            ],
        ));
        rows
    };

    let language = {
        let choose = |index: usize, name: &str| pick(with_param(Cmd::SetLanguage, json!({ "index": index })), name.to_owned(), syntax == Some(index));
        let mut letters: Vec<(char, Vec<Node>)> = Vec::new();
        let mut names: Vec<(usize, &str)> = app.syntaxes.iter().skip(1).map(|(i, syn)| (i, syn.name.as_str())).collect();
        names.sort_by_key(|(_, name)| name.to_lowercase());
        for (i, name) in names {
            let first = name.chars().next().unwrap_or('?').to_ascii_uppercase();
            match letters.last_mut() {
                Some((c, list)) if *c == first => list.push(choose(i, name)),
                _ => letters.push((first, vec![choose(i, name)])),
            }
        }
        let mut rows = vec![choose(0, "Plain Text"), Node::Separator];
        rows.extend(letters.into_iter().map(|(letter, list)| Node::submenu(letter.to_string(), list)));
        rows
    };

    let window = vec![cmd(Cmd::NextTab), cmd(Cmd::PrevTab), cmd(Cmd::MoveTabForward), cmd(Cmd::MoveTabBackward)];

    // The open tabs, which every layout lists last in the Window menu.
    let documents = app
        .ws
        .all_tabs()
        .into_iter()
        .filter_map(|tab| {
            let ed = app.ws.docs.get(&app.ws.doc_of(tab)?)?;
            let name = if ed.is_dirty() { format!("{}*", ed.title()) } else { ed.title() };
            Some(Document::new(with_param(Cmd::ActivateTab, json!({ "tab": tab })), name).active(app.ws.active == Some(tab)))
        })
        .collect();

    MenuBar::new(vec![
        Menu::new("File", file).role(MenuRole::File),
        Menu::new("Edit", edit_menu).role(MenuRole::Edit),
        Menu::new("Search", search),
        Menu::new("View", view).role(MenuRole::View),
        Menu::new("Encoding", encoding),
        Menu::new("Highlight", language),
        Menu::new("Window", window).role(MenuRole::Window),
    ])
    .documents(documents)
}

/// `bar` laid out for `target`, giving way to the keys the app's keymap binds outside the menus.
pub fn laid_out(bar: &MenuBar, target: Target, ctx: &egui::Context) -> Layout {
    let keys = |c: &craft::menu::Chord| holder(ctx, c);
    layout(bar, target, &LayoutOptions::new(APP_NAME).keys(&keys))
}

/// The model and its laid-out form, kept between frames so the bars see a new revision only when the menus changed.
#[derive(Default)]
pub struct Menus {
    /// The fingerprint of the app state the model was built from (`CarrotApp::menu_key`).
    pub key: Option<u64>,
    pub model: Option<Tracked<MenuBar>>,
    /// The in-window bar's layout (Windows, Linux, web), and a count of its changes. On Linux the desktop's menu bar
    /// shows the same layout.
    pub shown: Option<Tracked<MenuBar>>,
    pub shown_version: u64,
    #[cfg(target_os = "macos")]
    pub native: Option<craft::menu::NativeMenu>,
    /// The menus exported to the desktop's menu bar.
    #[cfg(target_os = "linux")]
    pub global: Option<crate::global_menu::GlobalMenu>,
}

impl Menus {
    /// Brings the model up to date with the app; lays the in-window bar out again when it changed.
    pub fn update(&mut self, bar: MenuBar, ctx: &egui::Context) {
        let changed = self.model.as_ref().is_none_or(|held| **held != bar);
        if changed {
            match &mut self.model {
                Some(held) => **held = bar,
                None => self.model = Some(Tracked::new(bar)),
            }
        }
        if (changed || self.shown.is_none()) && !self.in_mac_bar()
            && let Some(model) = &self.model
        {
            let laid = laid_out(model, Target::current(), ctx).bar;
            match &mut self.shown {
                Some(held) if **held != laid => {
                    **held = laid;
                    self.shown_version += 1;
                }
                Some(_) => {}
                None => {
                    self.shown = Some(Tracked::new(laid));
                    self.shown_version += 1;
                }
            }
        }
    }

    /// Whether the menus are out of the window: in the Mac menu bar, or in the desktop's menu bar on Linux.
    pub fn is_native(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.global.as_ref().is_some_and(|g| g.shown());
        #[cfg(not(target_os = "linux"))]
        self.in_mac_bar()
    }

    /// Whether the menus are in the Mac menu bar, which needs no in-window layout. The Linux desktop's bar shows the
    /// in-window layout, which the window needs back when the desktop's bar goes.
    fn in_mac_bar(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.native.is_some();
        #[cfg(not(target_os = "macos"))]
        false
    }
}
