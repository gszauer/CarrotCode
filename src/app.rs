//! The app: the workspace of open documents, the settings, and what every command does. `ui.rs` draws it.

use crate::commands::Cmd;
use crate::editor::view::{Clip, Reveal};
use crate::editor::{DocId, EditorDoc};
use crate::files;
use crate::find::FindState;
use crate::settings::{Session, SessionDoc, Settings, ThemeChoice};
use crate::workspace::{Side, TabId, Workspace};
use carrot_core::{Encoding, LineEnding, Pos, PlainNav, SyntaxSet};
use std::path::PathBuf;
use std::sync::Arc;

/// A question the app is waiting on the user for.
pub enum Prompt {
    /// Save the changes of a document that is closing?
    SaveChanges { tab: TabId, doc: DocId },
    /// The file changed on disk: reload it?
    Reload { doc: DocId },
    /// The file is gone from disk: keep it open?
    Missing { doc: DocId },
    GoToLine { text: String },
    Error { title: String, message: String },
}

/// Tabs waiting to close, one prompt at a time; `quit` closes the window after the last.
#[derive(Default)]
pub struct Closing {
    pub tabs: Vec<TabId>,
    pub quit: bool,
}

pub struct CarrotApp {
    pub ws: Workspace,
    pub settings: Settings,
    pub syntaxes: Arc<SyntaxSet>,
    pub find: FindState,
    pub clip: Clip,
    /// Files closed this session, for Reopen Closed File.
    pub closed: Vec<PathBuf>,
    pub prompts: Vec<Prompt>,
    pub closing: Closing,
    /// A message for the status bar: its text, whether it is an error, and when it came.
    pub status: Option<(String, bool, f64)>,
    pub focus_editor: bool,
    pub settings_saved: Settings,
    pub session_dirty: bool,
    pub last_session_save: f64,
    pub disk_watch: crate::watch::DiskWatch,
    /// The open Preferences window.
    pub prefs: Option<crate::prefs::Prefs>,
    /// Each backed-up document's revision and when its backup was written.
    pub backups: std::collections::HashMap<DocId, (u64, f64)>,
    pub now: f64,
    pub quit_now: bool,
    pub language_errors: Vec<String>,
    pub ctx: egui::Context,
    pub ui: crate::ui::UiState,
    /// The status bar menu that is open, and the button it hangs from.
    pub status_menu: Option<(crate::ui::StatusMenu, egui::Rect)>,
    pub active_prompt: Option<Prompt>,
    /// The menus: the model, the in-window bar's layout and, on the Mac, the native menu bar (on Linux, the desktop's).
    pub menus: crate::menus::Menus,
    /// Files Finder asks the app to open, and its quit request.
    #[cfg(target_os = "macos")]
    pub apple_events: Option<fmv_macos_events::Inbox>,
}

impl CarrotApp {
    pub fn new(ctx: &egui::Context, paths: Vec<PathBuf>) -> Self {
        crate::fonts::install(ctx);
        let settings = Settings::load();
        let mut set = SyntaxSet::built_in();
        let language_errors = files::load_user_languages(&mut set);
        let mut app = CarrotApp {
            ws: Workspace::default(),
            settings_saved: settings.clone(),
            settings,
            syntaxes: Arc::new(set),
            find: FindState::default(),
            clip: Clip::default(),
            closed: Vec::new(),
            prompts: Vec::new(),
            closing: Closing::default(),
            status: None,
            focus_editor: true,
            session_dirty: false,
            last_session_save: 0.0,
            disk_watch: crate::watch::DiskWatch::default(),
            prefs: None,
            backups: std::collections::HashMap::new(),
            now: 0.0,
            quit_now: false,
            language_errors,
            ctx: ctx.clone(),
            ui: crate::ui::UiState::default(),
            status_menu: None,
            active_prompt: None,
            menus: crate::menus::Menus::default(),
            #[cfg(target_os = "macos")]
            apple_events: None,
        };
        if app.settings.restore_session {
            app.restore_session();
        }
        for path in paths {
            app.open_path(path);
        }
        if app.ws.docs.is_empty() {
            app.new_doc();
        }
        // Debug builds can open Preferences at start (CARROT_SHOW=preferences), for screenshots.
        #[cfg(debug_assertions)]
        if std::env::var("CARROT_SHOW").is_ok_and(|which| which == "preferences") {
            app.open_preferences();
        }
        #[cfg(target_os = "macos")]
        app.install_native_menu(ctx);
        #[cfg(target_os = "linux")]
        {
            app.menus.global = crate::global_menu::GlobalMenu::start(ctx);
        }
        if !app.language_errors.is_empty() {
            let message = app.language_errors.join("\n");
            app.prompts.push(Prompt::Error { title: "Some language files could not load".into(), message });
        }
        app
    }

    pub fn note(&mut self, text: impl Into<String>, error: bool) {
        self.status = Some((text.into(), error, self.now));
    }

    // ---- Documents ----

    fn next_untitled(&self) -> usize {
        (1..).find(|n| !self.ws.docs.values().any(|d| d.path.is_none() && d.untitled == *n)).unwrap_or(1)
    }

    /// A new untitled document in the active pane.
    pub fn new_doc(&mut self) -> TabId {
        let id = self.ws.next_id();
        let mut ed = EditorDoc::new(id, "", self.syntaxes.clone(), 0);
        ed.untitled = self.next_untitled();
        ed.line_ending = self.settings.new_line_ending.unwrap_or_else(LineEnding::native);
        ed.encoding = self.settings.new_encoding;
        ed.doc.indent = carrot_core::Indent { use_tabs: self.settings.use_tabs, width: self.settings.tab_width.clamp(1, 16) };
        ed.doc.auto_pairs = self.settings.auto_pairs;
        self.ws.docs.insert(id, ed);
        self.session_dirty = true;
        self.focus_editor = true;
        self.ws.add_tab(id)
    }

    /// Opens `path`, or shows its tab when it is open already.
    pub fn open_path(&mut self, path: PathBuf) -> Option<TabId> {
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        if let Some((id, _)) = self.ws.docs.iter().find(|(_, d)| d.path.as_ref() == Some(&path)) {
            let id = *id;
            let tab = self.ws.tabs_of(id).into_iter().next()?;
            self.ws.activate(tab);
            self.focus_editor = true;
            return Some(tab);
        }
        if !crate::platform::exists(&path) {
            // A path that does not exist yet opens as an empty document that saves there.
            let tab = self.new_doc();
            if let Some(ed) = self.ws.active_doc_mut() {
                ed.path = Some(path.clone());
                ed.untitled = 0;
                ed.detect_syntax(&self.syntaxes.clone());
            }
            return Some(tab);
        }
        match crate::platform::read(&path) {
            Ok(bytes) => {
                self.settings.add_recent(&path.to_string_lossy());
                self.open_bytes(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), Some(path), bytes)
            }
            Err(e) => {
                self.prompts.push(Prompt::Error { title: "Could not open the file".into(), message: format!("{}\n\n{e}", path.display()) });
                None
            }
        }
    }

    /// Opens a file's bytes as a new document; an untouched untitled document in front makes way for it. A PNG or a
    /// zip is read as QR codes (Encoding › QR), whichever way it was opened or dropped.
    pub fn open_bytes(&mut self, name: String, path: Option<PathBuf>, bytes: Vec<u8>) -> Option<TabId> {
        if crate::qr::is_qr_name(&name) {
            return self.open_qr(&name, &bytes);
        }
        let replace = self.lone_pristine_tab();
        let id = self.ws.next_id();
        let path = path.or_else(|| (!name.is_empty()).then(|| PathBuf::from(&name)));
        let (ed, decoded) = files::doc_from_bytes(id, path, &bytes, &self.syntaxes, &self.settings);
        self.ws.docs.insert(id, ed);
        let tab = self.ws.add_tab(id);
        if let Some(old) = replace {
            self.ws.close_tab(old);
            self.ws.activate(tab);
        }
        if decoded.lossy {
            self.note(format!("{name}: some bytes were not valid {} and were replaced", decoded.encoding.label()), true);
        } else if decoded.mixed_endings {
            self.note(format!("{name}: mixed line endings were read; it saves with {}", decoded.line_ending.label()), false);
        }
        self.session_dirty = true;
        self.focus_editor = true;
        Some(tab)
    }

    /// The tab in front when it is the only one and its untitled document was never touched: an opened file takes
    /// its place.
    fn lone_pristine_tab(&self) -> Option<TabId> {
        self.ws.active.filter(|t| self.ws.doc_of(*t).and_then(|d| self.ws.docs.get(&d)).is_some_and(|d| d.is_pristine()) && self.ws.docs.len() == 1)
    }

    // ---- Encoding › QR ----

    /// Encode (the document in front) or Encode All (every document, in tab order): the text as QR codes, saved as
    /// one PNG, or as a zip of PNGs when there are several.
    fn qr_encode(&mut self, all: bool) {
        let tabs = if all { self.ws.all_tabs() } else { self.ws.active.into_iter().collect() };
        let docs: Vec<(String, String)> = tabs
            .iter()
            .filter_map(|t| self.ws.docs.get(&self.ws.doc_of(*t)?))
            .map(|ed| (file_safe(&ed.title()), ed.doc.text()))
            .collect();
        if docs.is_empty() || (all && docs.len() < 2) {
            return;
        }
        let mut images: Vec<(String, Vec<u8>)> = Vec::new();
        for (i, (name, text)) in docs.iter().enumerate() {
            // Decoding joins every code into one text, so each document but the last ends on a line break: the next
            // starts on a line of its own.
            let mut text = text.clone();
            if all && i + 1 < docs.len() && !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            let pngs = match crate::qr::encode(&text) {
                Ok(pngs) => pngs,
                Err(e) => {
                    self.prompts.push(Prompt::Error { title: "Could not make the QR codes".into(), message: format!("{name}\n\n{e}") });
                    return;
                }
            };
            // Numbered so that name order is the text's order.
            for (j, png) in pngs.into_iter().enumerate() {
                let entry = if all { format!("{:02}-{name}-{:03}.png", i + 1, j + 1) } else { format!("{name}-{:03}.png", j + 1) };
                images.push((entry, png));
            }
        }
        let count = images.len();
        let (file_name, bytes) = if count == 1 {
            (format!("{}.png", docs[0].0), images.pop().map(|(_, png)| png).unwrap_or_default())
        } else {
            let name = if all { "QR codes.zip".to_owned() } else { format!("{} QR codes.zip", docs[0].0) };
            (name, crate::qr::write_zip(&images))
        };
        let what = if count == 1 { "1 QR code".to_owned() } else { format!("{count} QR codes") };
        self.export(&file_name, &bytes, &what);
    }

    /// Saves bytes the app made (not a document): the desktop asks where, the browser downloads them.
    fn export(&mut self, name: &str, bytes: &[u8], what: &str) {
        if cfg!(target_arch = "wasm32") {
            crate::platform::download(name, bytes);
            self.note(format!("Downloaded {what} as {name}"), false);
            return;
        }
        let dir = self.ws.active_doc().and_then(|d| d.path.as_ref()).and_then(|p| p.parent()).map(PathBuf::from).or_else(|| self.last_dir());
        let Some(target) = crate::platform::pick_save(dir.as_deref(), name) else { return };
        match crate::platform::write(&target, bytes) {
            Ok(()) => {
                let shown = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.note(format!("Saved {what} as {shown}"), false);
            }
            Err(e) => self.prompts.push(Prompt::Error { title: "Could not save the file".into(), message: format!("{}\n\n{e}", target.display()) }),
        }
    }

    /// Decode: asks for a PNG or a zip of QR codes (the opened files go through `open_bytes`, which reads them).
    fn qr_decode_dialog(&mut self) {
        let dir = self.ws.active_doc().and_then(|d| d.path.as_ref()).and_then(|p| p.parent()).map(PathBuf::from).or_else(|| self.last_dir());
        let filters = [("QR codes (PNG or zip)".to_owned(), vec!["png".to_owned(), "zip".to_owned()])];
        for file in crate::platform::pick_open(dir.as_deref(), &filters) {
            match file.path {
                Some(path) => {
                    self.open_path(path);
                }
                None => {
                    self.open_bytes(file.name, None, file.bytes);
                }
            }
        }
    }

    /// The text of the QR codes in a PNG or a zip, pasted into a new untitled document (or the untouched one in front).
    fn open_qr(&mut self, name: &str, bytes: &[u8]) -> Option<TabId> {
        let (data, count) = match crate::qr::decode_file(name, bytes) {
            Ok(decoded) => decoded,
            Err(e) => {
                let mut chars = e.chars();
                let e: String = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
                self.prompts.push(Prompt::Error { title: "Could not read the QR codes".into(), message: format!("{name}\n\n{e}.") });
                return None;
            }
        };
        let text = carrot_core::encoding::decode(&data).text;
        let tab = match self.lone_pristine_tab() {
            Some(tab) => tab,
            None => self.new_doc(),
        };
        let now = self.now;
        if let Some(ed) = self.ws.active_doc_mut() {
            ed.doc.set_time(now);
            ed.doc.paste(&text, false);
        }
        let codes = if count == 1 { "1 QR code".to_owned() } else { format!("{count} QR codes") };
        self.note(format!("{name}: decoded {codes}"), false);
        self.session_dirty = true;
        self.focus_editor = true;
        Some(tab)
    }

    pub fn open_dialog(&mut self) {
        let dir = self.ws.active_doc().and_then(|d| d.path.as_ref()).and_then(|p| p.parent().map(PathBuf::from));
        let filters = files::open_filters(&self.syntaxes);
        for file in crate::platform::pick_open(dir.as_deref(), &filters) {
            match file.path {
                Some(path) => {
                    self.open_path(path);
                }
                None => {
                    self.open_bytes(file.name, None, file.bytes);
                }
            }
        }
    }

    /// Finder's open-documents events (Open With, a double-click, a drop on the Dock icon) and its quit request
    /// (the Dock's Quit, logging out), which closes as Cmd+Q does.
    #[cfg(target_os = "macos")]
    pub fn take_apple_events(&mut self) {
        let Some(inbox) = &self.apple_events else { return };
        for event in inbox.drain() {
            match event {
                fmv_macos_events::Event::Open(paths) => {
                    for path in paths {
                        self.open_path(path);
                    }
                }
                fmv_macos_events::Event::Quit => {
                    let tabs = self.ws.all_tabs();
                    self.close_tabs(tabs, true);
                }
            }
        }
    }

    /// Files the browser's chooser or a drop delivered.
    pub fn take_opened(&mut self) {
        for file in crate::platform::take_opened() {
            match file.path {
                Some(path) => {
                    self.open_path(path);
                }
                None => {
                    self.open_bytes(file.name, None, file.bytes);
                }
            }
        }
    }

    /// Saves the document; an untitled one asks where. Returns whether it was written.
    pub fn save_doc(&mut self, doc: DocId, save_as: bool) -> bool {
        let Some(ed) = self.ws.docs.get(&doc) else { return false };
        let has_file = ed.path.as_ref().is_some_and(|p| p.is_absolute());
        let name = if ed.path.is_some() { ed.title() } else { format!("new {}.txt", ed.untitled) };
        if cfg!(target_arch = "wasm32") {
            // The browser saves by downloading.
            let settings = self.settings.clone();
            let Some(ed) = self.ws.docs.get_mut(&doc) else { return false };
            let (bytes, missing) = files::bytes_for_save(ed, &settings);
            crate::platform::download(&name, &bytes);
            ed.doc.mark_saved();
            if ed.path.is_none() {
                ed.path = Some(PathBuf::from(&name));
                ed.untitled = 0;
                let set = self.syntaxes.clone();
                ed.detect_syntax(&set);
            }
            self.warn_missing(missing, &name);
            self.session_dirty = true;
            return true;
        }
        let target = if save_as || !has_file {
            let dir = ed.path.as_ref().and_then(|p| p.parent()).map(PathBuf::from).or_else(|| self.last_dir());
            match crate::platform::pick_save(dir.as_deref(), &name) {
                Some(p) => p,
                None => return false,
            }
        } else {
            ed.path.clone().unwrap_or_default()
        };
        let settings = self.settings.clone();
        let Some(ed) = self.ws.docs.get_mut(&doc) else { return false };
        let (bytes, missing) = files::bytes_for_save(ed, &settings);
        match crate::platform::write(&target, &bytes) {
            Ok(()) => {
                ed.doc.mark_saved();
                let renamed = ed.path.as_ref() != Some(&target);
                ed.path = Some(target.clone());
                ed.untitled = 0;
                ed.disk = crate::platform::stamp(&target);
                ed.conflict_asked = false;
                if renamed {
                    let set = self.syntaxes.clone();
                    ed.detect_syntax(&set);
                }
                let shown = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.settings.add_recent(&target.to_string_lossy());
                self.warn_missing(missing, &shown);
                if missing == 0 {
                    self.note(format!("Saved {shown}"), false);
                }
                self.session_dirty = true;
                true
            }
            Err(e) => {
                self.prompts.push(Prompt::Error { title: "Could not save the file".into(), message: format!("{}\n\n{e}", target.display()) });
                false
            }
        }
    }

    fn warn_missing(&mut self, missing: usize, name: &str) {
        if missing > 0 {
            self.note(format!("{name}: {missing} characters are not in the file's encoding and were written as ?"), true);
        }
    }

    fn last_dir(&self) -> Option<PathBuf> {
        self.settings.recent.first().and_then(|p| PathBuf::from(p).parent().map(PathBuf::from))
    }

    /// Starts closing `tabs`, asking about unsaved changes one document at a time.
    pub fn close_tabs(&mut self, tabs: Vec<TabId>, quit: bool) {
        self.closing.tabs.extend(tabs);
        self.closing.quit |= quit;
        self.advance_closing();
    }

    /// Closes queued tabs until one needs an answer.
    pub fn advance_closing(&mut self) {
        while let Some(&tab) = self.closing.tabs.first() {
            if self.prompts.iter().chain(self.active_prompt.iter()).any(|p| matches!(p, Prompt::SaveChanges { .. })) {
                return;
            }
            let Some(doc) = self.ws.doc_of(tab) else {
                self.closing.tabs.remove(0);
                continue;
            };
            let last_tab = self.ws.tabs_of(doc).len() == 1;
            let dirty = self.ws.docs.get(&doc).is_some_and(|d| d.is_dirty() && !(d.path.is_none() && d.doc.buffer().len_bytes() == 0));
            let keep_in_session = self.closing.quit && self.settings.restore_session;
            if last_tab && dirty && !keep_in_session {
                self.prompts.push(Prompt::SaveChanges { tab, doc });
                return;
            }
            self.closing.tabs.remove(0);
            if self.closing.quit {
                continue;
            }
            self.force_close(tab);
        }
        if self.closing.quit {
            self.closing.quit = false;
            self.save_session();
            self.settings.save();
            self.quit_now = true;
        }
    }

    /// Answers the save prompt for a closing tab.
    pub fn answer_save(&mut self, tab: TabId, doc: DocId, save: Option<bool>) {
        match save {
            None => {
                self.closing = Closing::default();
            }
            Some(true) => {
                if self.save_doc(doc, false) {
                    self.closing.tabs.retain(|t| *t != tab);
                    if !self.closing.quit {
                        self.force_close(tab);
                    }
                } else {
                    self.closing = Closing::default();
                }
            }
            Some(false) => {
                self.closing.tabs.retain(|t| *t != tab);
                if self.closing.quit {
                    // Leave it out of the session.
                    if let Some(ed) = self.ws.docs.get_mut(&doc) {
                        ed.doc.mark_saved();
                    }
                } else {
                    self.force_close(tab);
                }
            }
        }
        self.advance_closing();
    }

    /// Closes a tab without asking.
    pub fn force_close(&mut self, tab: TabId) {
        if let Some(ed) = self.ws.close_tab(tab) {
            if let Some(path) = &ed.path
                && path.is_absolute()
            {
                self.closed.retain(|p| p != path);
                self.closed.push(path.clone());
            }
            self.find.forget(ed.id);
        }
        if self.ws.docs.is_empty() && !self.closing.quit {
            self.new_doc();
        }
        self.session_dirty = true;
        self.focus_editor = true;
    }

    // ---- Session ----

    pub fn save_session(&mut self) {
        if !self.settings.restore_session {
            Session::default().save();
            return;
        }
        let mut docs = Vec::new();
        let mut kept = Vec::new();
        let mut deferred = false;
        for (id, ed) in &self.ws.docs {
            let has_file = ed.path.as_ref().is_some_and(|p| p.is_absolute());
            let keep_text = ed.is_dirty() || !has_file;
            if !has_file && ed.doc.buffer().len_bytes() == 0 && ed.path.is_none() {
                continue;
            }
            // Very large unsaved texts are not kept; their file still reopens.
            let len = ed.doc.buffer().len_bytes();
            let backup = keep_text && len < 8 << 20;
            if backup {
                kept.push(*id);
                // A backup is written only when its document changed since the last one; a large document at most
                // every half minute, so typing in it does not write megabytes every few seconds.
                let written = self.backups.get(id).copied();
                if written.is_none_or(|(revision, _)| revision != ed.doc.revision()) {
                    let last = written.map_or(f64::NEG_INFINITY, |(_, at)| at);
                    if len > 1 << 20 && self.now - last < 30.0 {
                        deferred = true;
                    } else {
                        crate::platform::save_backup(*id, &ed.doc.text());
                        self.backups.insert(*id, (ed.doc.revision(), self.now));
                    }
                }
            } else if !has_file {
                continue;
            }
            let sel = ed.doc.primary();
            let scroll = self.ws.tabs_of(*id).first().and_then(|t| self.ws.views.get(t)).map(|v| v.scroll).unwrap_or_default();
            docs.push(SessionDoc {
                id: *id,
                path: ed.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                untitled: ed.untitled,
                text: None,
                backup,
                dirty: ed.is_dirty(),
                encoding: ed.encoding,
                line_ending: ed.line_ending,
                syntax: ed.syntax_locked.then(|| ed.syntax_name()),
                caret: sel.head,
                anchor: sel.anchor,
                scroll,
            });
        }
        // Backups no document needs any more go.
        let gone: Vec<DocId> = self.backups.keys().copied().filter(|id| !kept.contains(id)).collect();
        for id in gone {
            crate::platform::remove_backup(id);
            self.backups.remove(&id);
        }
        let session = Session { docs, panes: Some(self.ws.to_tree()), active: self.ws.active_doc_id() };
        session.save();
        // A deferred backup keeps the session due, so it is written when its half minute is up.
        self.session_dirty = deferred;
        self.last_session_save = self.now;
    }

    fn restore_session(&mut self) {
        let Some(session) = Session::load() else { return };
        let keep: Vec<u64> = session.docs.iter().filter(|d| d.backup).map(|d| d.id).collect();
        crate::platform::prune_backups(&keep);
        for mut sd in session.docs {
            let path = sd.path.as_ref().map(PathBuf::from);
            let has_file = path.as_ref().is_some_and(|p| p.is_absolute());
            let on_disk = path.as_ref().filter(|p| p.is_absolute()).and_then(|p| crate::platform::read(p).ok());
            if sd.backup {
                sd.text = crate::platform::load_backup(sd.id);
            }
            let (mut ed, _) = match (&sd.text, &on_disk) {
                (Some(text), _) => {
                    let (mut ed, d) = files::doc_from_bytes(sd.id, path.clone(), text.as_bytes(), &self.syntaxes, &self.settings);
                    ed.encoding = sd.encoding;
                    ed.line_ending = sd.line_ending;
                    if let Some(bytes) = &on_disk {
                        // Unsaved changes over a file: the file's text is the saved state.
                        let disk = carrot_core::encoding::decode(bytes);
                        if !sd.dirty || disk.text == *text {
                            ed.doc.mark_saved();
                        } else {
                            ed.doc.mark_unsaved();
                        }
                    } else if has_file || sd.dirty {
                        ed.doc.mark_unsaved();
                    }
                    (ed, d)
                }
                (None, Some(bytes)) => files::doc_from_bytes(sd.id, path.clone(), bytes, &self.syntaxes, &self.settings),
                (None, None) => continue,
            };
            ed.untitled = sd.untitled;
            if let Some(name) = &sd.syntax
                && let Some(index) = self.syntaxes.by_name(name)
            {
                ed.syntax_locked = true;
                ed.highlighter.set_syntax(self.syntaxes.clone(), index);
            }
            ed.doc.set_selection(sd.anchor, sd.caret);
            // Its backup already holds this text.
            if sd.backup && sd.text.is_some() {
                self.backups.insert(sd.id, (ed.doc.revision(), 0.0));
            }
            self.ws.reserve_ids(sd.id);
            self.ws.docs.insert(sd.id, ed);
        }
        if self.ws.docs.is_empty() {
            return;
        }
        match &session.panes {
            Some(tree) => self.ws.restore_tree(tree),
            None => {
                let ids: Vec<DocId> = self.ws.docs.keys().copied().collect();
                for id in ids {
                    self.ws.add_tab(id);
                }
            }
        }
        if let Some(active) = session.active
            && let Some(tab) = self.ws.tabs_of(active).into_iter().next()
        {
            self.ws.activate(tab);
        }
        // Each view starts at its document's caret.
        for view in self.ws.views.values_mut() {
            view.reveal = Some(Reveal::Center);
        }
    }

    // ---- Files changed elsewhere ----

    /// Notices files changed or removed on disk, as Notepad++ does: the watcher thread wakes the UI when a stamp
    /// differs, and this pass looks at every open file.
    pub fn check_disk(&mut self) {
        if cfg!(target_arch = "wasm32") {
            return;
        }
        let files = self.ws.docs.values().filter_map(|d| d.path.clone().filter(|p| p.is_absolute()).map(|p| (p, d.disk))).collect();
        self.disk_watch.watch(&self.ctx, files);
        if !self.disk_watch.take_changed() {
            return;
        }
        let ids: Vec<DocId> = self.ws.docs.keys().copied().collect();
        for id in ids {
            let Some(ed) = self.ws.docs.get_mut(&id) else { continue };
            let Some(path) = ed.path.clone().filter(|p| p.is_absolute()) else { continue };
            let Some(known) = ed.disk else { continue };
            match crate::platform::stamp(&path) {
                Some(now) if now != known => {
                    ed.disk = Some(now);
                    if ed.is_dirty() {
                        if !ed.conflict_asked {
                            ed.conflict_asked = true;
                            self.prompts.push(Prompt::Reload { doc: id });
                        }
                    } else if let Ok(bytes) = crate::platform::read(&path) {
                        files::reload(ed, &bytes, None);
                        let name = ed.title();
                        self.note(format!("{name} changed on disk and was reloaded"), false);
                    }
                }
                None if !ed.conflict_asked => {
                    ed.conflict_asked = true;
                    ed.doc.mark_unsaved();
                    self.prompts.push(Prompt::Missing { doc: id });
                }
                _ => {}
            }
        }
    }

    pub fn reload_doc(&mut self, doc: DocId, encoding: Option<Encoding>) {
        let Some(ed) = self.ws.docs.get_mut(&doc) else { return };
        let Some(path) = ed.path.clone().filter(|p| p.is_absolute()) else {
            self.note("The document has no file to reload", true);
            return;
        };
        match crate::platform::read(&path) {
            Ok(bytes) => {
                let d = files::reload(ed, &bytes, encoding);
                if d.lossy {
                    let text = format!("Some bytes were not valid {}", d.encoding.label());
                    self.note(text, true);
                }
            }
            Err(e) => self.prompts.push(Prompt::Error { title: "Could not reload the file".into(), message: e }),
        }
    }

    // ---- Settings ----

    /// Applies settings that live in documents (indentation, auto pairs) after they changed.
    pub fn apply_settings(&mut self) {
        let auto_pairs = self.settings.auto_pairs;
        for ed in self.ws.docs.values_mut() {
            ed.doc.auto_pairs = auto_pairs;
        }
    }

    // ---- Commands ----

    /// Runs `cmd` on the active document and the app.
    pub fn run(&mut self, cmd: Cmd) {
        self.focus_editor = !matches!(cmd, Cmd::Find | Cmd::Replace | Cmd::GoToLine | Cmd::Preferences);
        let now = self.now;
        let tab = self.ws.active;
        let s = &mut self.settings;
        match cmd {
            Cmd::New => {
                self.new_doc();
            }
            Cmd::Open => {
                if cfg!(target_arch = "wasm32") {
                    crate::platform::start_open("");
                } else {
                    self.open_dialog();
                }
            }
            Cmd::QrEncode => self.qr_encode(false),
            Cmd::QrEncodeAll => self.qr_encode(true),
            Cmd::QrDecode => {
                if cfg!(target_arch = "wasm32") {
                    crate::platform::start_open(QR_ACCEPT);
                } else {
                    self.qr_decode_dialog();
                }
            }
            Cmd::Reload => {
                if let Some(doc) = self.ws.active_doc_id() {
                    self.reload_doc(doc, None);
                }
            }
            Cmd::Save | Cmd::SaveAs => {
                if let Some(doc) = self.ws.active_doc_id() {
                    self.save_doc(doc, cmd == Cmd::SaveAs);
                }
            }
            Cmd::SaveAll => {
                let dirty: Vec<DocId> = self.ws.docs.iter().filter(|(_, d)| d.is_dirty()).map(|(id, _)| *id).collect();
                for doc in dirty {
                    if !self.save_doc(doc, false) {
                        break;
                    }
                }
            }
            Cmd::Close => {
                if let Some(t) = tab {
                    self.close_tabs(vec![t], false);
                }
            }
            Cmd::CloseAll => {
                let tabs = self.ws.all_tabs();
                self.close_tabs(tabs, false);
            }
            Cmd::CloseOthers | Cmd::CloseLeft | Cmd::CloseRight => {
                let Some(t) = tab else { return };
                let pane = self.ws.pane_tabs(Some(t));
                let i = pane.iter().position(|x| *x == t).unwrap_or(0);
                let tabs: Vec<TabId> = match cmd {
                    Cmd::CloseLeft => pane[..i].to_vec(),
                    Cmd::CloseRight => pane[i + 1..].to_vec(),
                    _ => self.ws.all_tabs().into_iter().filter(|x| *x != t).collect(),
                };
                self.close_tabs(tabs, false);
            }
            Cmd::CloseUnchanged => {
                let tabs: Vec<TabId> = self.ws.all_tabs().into_iter().filter(|t| self.ws.doc_of(*t).and_then(|d| self.ws.docs.get(&d)).is_some_and(|d| !d.is_dirty())).collect();
                self.close_tabs(tabs, false);
            }
            Cmd::ReopenClosed => {
                if let Some(path) = self.closed.pop() {
                    self.open_path(path);
                }
            }
            Cmd::CopyPath | Cmd::CopyName => {
                if let Some(ed) = self.ws.active_doc() {
                    let text = if cmd == Cmd::CopyPath { ed.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| ed.title()) } else { ed.title() };
                    self.ctx.copy_text(text);
                }
            }
            Cmd::Reveal => {
                if let Some(path) = self.ws.active_doc().and_then(|d| d.path.clone()) {
                    crate::platform::reveal(&path);
                }
            }
            Cmd::Find | Cmd::Replace => {
                self.find.open = true;
                self.find.replacing = cmd == Cmd::Replace;
                self.find.focus_field = true;
                // Seed the field with the selection, as Notepad++ does.
                if let Some(ed) = self.ws.active_doc() {
                    let sel = ed.doc.primary();
                    if !sel.is_empty() && sel.start().line == sel.end().line {
                        self.find.text = ed.doc.buffer().slice(sel.start()..sel.end());
                    }
                }
            }
            Cmd::FindNext | Cmd::FindPrev | Cmd::FindSelected => {
                if cmd == Cmd::FindSelected
                    && let Some(ed) = self.ws.active_doc()
                {
                    self.find.text = ed.doc.primary_text_or_word();
                }
                let settings = self.settings.find.clone();
                if let Some((ed, view)) = self.ws.active_pair()
                    && self.find.find_in(ed, &settings, cmd == Cmd::FindPrev)
                {
                    view.reveal = Some(Reveal::Center);
                }
                self.find.note_history(&mut self.settings.find);
            }
            Cmd::ReplaceAll => {
                let settings = self.settings.find.clone();
                let mut total = 0;
                if settings.all_documents {
                    let ids: Vec<DocId> = self.ws.docs.keys().copied().collect();
                    for id in ids {
                        if let Some(ed) = self.ws.docs.get_mut(&id) {
                            total += self.find.replace_all_in(ed, &settings);
                        }
                    }
                } else if let Some(ed) = self.ws.active_doc_mut() {
                    total = self.find.replace_all_in(ed, &settings);
                }
                self.find.note_history(&mut self.settings.find);
                self.find.message = Some((format!("Replace All: {total} occurrences were replaced"), total == 0));
            }
            Cmd::FindAllCurrent | Cmd::FindAllOpen => {
                let settings = self.settings.find.clone();
                let n = if cmd == Cmd::FindAllOpen {
                    let docs = self.ws.docs.values();
                    self.find.find_all(docs, &settings)
                } else {
                    let docs = self.ws.active_doc().into_iter();
                    self.find.find_all(docs, &settings)
                };
                self.find.note_history(&mut self.settings.find);
                self.find.message = Some((format!("Found {n} matches"), n == 0));
            }
            Cmd::Count => {
                let settings = self.settings.find.clone();
                let n = match self.ws.active_doc_id() {
                    Some(id) => match self.ws.docs.get(&id) {
                        Some(ed) => self.find.count_in(ed, &settings),
                        None => 0,
                    },
                    None => 0,
                };
                self.find.message = Some((format!("Count: {n} matches"), n == 0));
            }
            Cmd::SelectMatches => {
                let settings = self.settings.find.clone();
                if let Some(ed) = self.ws.active_doc_mut() {
                    let n = self.find.select_all_in(ed, &settings);
                    self.find.message = Some((format!("{n} selected"), n == 0));
                }
            }
            Cmd::NextResult | Cmd::PrevResult => self.step_result(cmd == Cmd::NextResult),
            Cmd::ResultsPanel => self.find.results_open = !self.find.results_open,
            Cmd::GoToLine => {
                let line = self.ws.active_doc().map_or(1, |d| d.doc.primary().head.line + 1);
                self.prompts.push(Prompt::GoToLine { text: line.to_string() });
            }
            Cmd::Wrap => s.wrap = !s.wrap,
            Cmd::ShowWhitespace => s.show_whitespace = !s.show_whitespace,
            Cmd::ShowEol => s.show_eol = !s.show_eol,
            Cmd::ShowAll => {
                let on = !(s.show_whitespace && s.show_eol);
                s.show_whitespace = on;
                s.show_eol = on;
            }
            Cmd::IndentGuides => s.indent_guides = !s.indent_guides,
            Cmd::LineNumbers => s.line_numbers = !s.line_numbers,
            Cmd::HighlightLine => s.highlight_line = !s.highlight_line,
            Cmd::Ruler => s.ruler = !s.ruler,
            Cmd::ZoomIn => s.font_size = (s.font_size + 1.0).min(72.0),
            Cmd::ZoomOut => s.font_size = (s.font_size - 1.0).max(6.0),
            Cmd::ZoomReset => s.font_size = Settings::default().font_size,
            Cmd::StatusBar => s.show_status_bar = !s.show_status_bar,
            Cmd::ThemeSystem => s.theme = ThemeChoice::System,
            Cmd::ThemeLight => s.theme = ThemeChoice::Light,
            Cmd::ThemeDark => s.theme = ThemeChoice::Dark,
            Cmd::Preferences => self.open_preferences(),
            Cmd::NextTab | Cmd::PrevTab => {
                // Most recently used order, as Notepad++'s Ctrl+Tab.
                let mru = &self.ws.mru;
                if mru.len() > 1 {
                    let next = if cmd == Cmd::NextTab { mru[1] } else { *mru.last().unwrap_or(&mru[0]) };
                    self.ws.activate(next);
                }
            }
            Cmd::NextTabOrder | Cmd::PrevTabOrder => {
                let tabs = self.ws.all_tabs();
                if let Some(t) = tab
                    && let Some(i) = tabs.iter().position(|x| *x == t)
                {
                    let n = tabs.len();
                    let next = if cmd == Cmd::NextTabOrder { (i + 1) % n } else { (i + n - 1) % n };
                    self.ws.activate(tabs[next]);
                }
            }
            Cmd::MoveTabForward | Cmd::MoveTabBackward => {
                if let Some(t) = tab {
                    let pane = self.ws.pane_tabs(Some(t));
                    let i = pane.iter().position(|x| *x == t).unwrap_or(0);
                    let to = if cmd == Cmd::MoveTabForward { (i + 2).min(pane.len()) } else { i.saturating_sub(1) };
                    if to != i {
                        self.ws.move_tab(t, t, Side::Center, Some(to));
                    }
                }
            }
            _ => self.run_on_doc(cmd, now),
        }
    }

    /// Commands that edit or move in the active document.
    fn run_on_doc(&mut self, cmd: Cmd, now: f64) {
        let Some(tab) = self.ws.active else { return };
        let Some((ed, view)) = self.ws.active_pair() else { return };
        ed.doc.set_time(now);
        ed.doc.seal_undo();
        let read_only = ed.read_only;
        let edits = !matches!(
            cmd,
            Cmd::Copy
                | Cmd::SelectAll
                | Cmd::SelectNext
                | Cmd::SelectAllOccurrences
                | Cmd::CaretAbove
                | Cmd::CaretBelow
                | Cmd::SplitLines
                | Cmd::SelectLine
                | Cmd::SingleSelection
                | Cmd::MatchingBracket
                | Cmd::ReadOnly
                | Cmd::EolCrlf
                | Cmd::EolLf
                | Cmd::EolCr
        );
        if read_only && edits {
            self.note("The document is read-only", true);
            return;
        }
        let mut note: Option<(String, bool)> = None;
        let doc = &mut ed.doc;
        match cmd {
            Cmd::Undo => {
                doc.undo();
            }
            Cmd::Redo => {
                doc.redo();
            }
            Cmd::Cut | Cmd::Copy => {
                crate::editor::view::copy(ed, &mut self.clip, &self.ctx, cmd == Cmd::Cut);
            }
            Cmd::Paste => {
                let text = self.ui.pasted.take().or_else(crate::platform::clipboard_text).unwrap_or_else(|| self.clip.text.clone());
                let whole = self.clip.whole_lines && self.clip.text == text;
                ed.doc.paste(&text, whole);
            }
            Cmd::Delete => doc.delete_forward(false),
            Cmd::SelectAll => doc.select_all(),
            Cmd::Duplicate => doc.duplicate(),
            Cmd::DeleteLine => doc.delete_lines(),
            Cmd::MoveLineUp => doc.move_lines(true),
            Cmd::MoveLineDown => doc.move_lines(false),
            Cmd::JoinLines => doc.join_lines(),
            Cmd::InsertLineBelow => doc.insert_line(false),
            Cmd::InsertLineAbove => doc.insert_line(true),
            Cmd::Indent => {
                let sels = doc.selections().to_vec();
                // Indent works on whole lines from the menu, whatever the selection.
                if sels.iter().all(|s| s.start().line == s.end().line) {
                    let expanded = sels.iter().map(|s| carrot_core::Selection::new(Pos::new(s.start().line, 0), Pos::new(s.end().line + 1, 0))).collect();
                    doc.set_selections(expanded, doc.primary_index());
                    doc.indent(false);
                    doc.set_selections(sels.iter().map(|s| carrot_core::Selection::new(Pos::new(s.anchor.line, s.anchor.col + doc.indent.unit().len()), Pos::new(s.head.line, s.head.col + doc.indent.unit().len()))).collect(), doc.primary_index());
                } else {
                    doc.indent(false);
                }
            }
            Cmd::Unindent => doc.indent(true),
            Cmd::ToggleComment | Cmd::ToggleBlockComment => {
                let (line, block) = ed.comment();
                let doc = &mut ed.doc;
                match (cmd, line, block) {
                    (Cmd::ToggleComment, Some(prefix), _) => doc.toggle_line_comment(&prefix),
                    (Cmd::ToggleComment, None, Some((open, close))) | (Cmd::ToggleBlockComment, _, Some((open, close))) => doc.toggle_block_comment(&open, &close),
                    (Cmd::ToggleBlockComment, Some(prefix), None) => doc.toggle_line_comment(&prefix),
                    _ => note = Some(("The language has no comment syntax".into(), true)),
                }
            }
            Cmd::Upper => doc.transform(|t| t.to_uppercase()),
            Cmd::Lower => doc.transform(|t| t.to_lowercase()),
            Cmd::TitleCase => doc.transform(title_case),
            Cmd::InvertCase => doc.transform(|t| t.chars().map(|c| if c.is_uppercase() { c.to_lowercase().collect::<String>() } else { c.to_uppercase().collect() }).collect()),
            Cmd::SortAsc => doc.transform_lines(|mut l| {
                l.sort();
                l
            }),
            Cmd::SortDesc => doc.transform_lines(|mut l| {
                l.sort_by(|a, b| b.cmp(a));
                l
            }),
            Cmd::SortInsensitive => doc.transform_lines(|mut l| {
                l.sort_by_key(|a| a.to_lowercase());
                l
            }),
            Cmd::ReverseLines => doc.transform_lines(|mut l| {
                l.reverse();
                l
            }),
            Cmd::UniqueLines => doc.transform_lines(|l| {
                let mut seen = std::collections::HashSet::new();
                l.into_iter().filter(|x| seen.insert(x.clone())).collect()
            }),
            Cmd::RemoveEmptyLines => doc.transform_lines(|l| l.into_iter().filter(|x| !x.trim().is_empty()).collect()),
            Cmd::TrimTrailing => {
                let n = doc.trim_trailing_whitespace();
                note = Some((format!("Trimmed {n} lines"), false));
            }
            Cmd::TrimLeading => doc.transform_lines(|l| l.into_iter().map(|x| x.trim_start().to_owned()).collect()),
            Cmd::SpacesToTabs | Cmd::TabsToSpaces => {
                let to_tabs = cmd == Cmd::SpacesToTabs;
                doc.convert_indentation(to_tabs);
                doc.indent.use_tabs = to_tabs;
            }
            Cmd::ReadOnly => ed.read_only = !ed.read_only,
            Cmd::EolCrlf => ed.line_ending = LineEnding::CrLf,
            Cmd::EolLf => ed.line_ending = LineEnding::Lf,
            Cmd::EolCr => ed.line_ending = LineEnding::Cr,
            Cmd::SelectNext => {
                let (case, whole) = (true, false);
                if !doc.select_next_occurrence(case, whole) {
                    note = Some(("No more occurrences".into(), false));
                }
            }
            Cmd::SelectAllOccurrences => {
                let n = doc.select_all_occurrences(true, false);
                note = Some((format!("{n} selections"), false));
            }
            Cmd::CaretAbove | Cmd::CaretBelow => {
                let nav = crate::editor::layout::RowNav { layout: std::cell::RefCell::new(&mut view.layout) };
                if view_layout_ready(&nav) {
                    doc.add_cursor_vertical(&nav, if cmd == Cmd::CaretAbove { -1 } else { 1 });
                } else {
                    doc.add_cursor_vertical(&PlainNav { tab_width: doc.indent.width }, if cmd == Cmd::CaretAbove { -1 } else { 1 });
                }
            }
            Cmd::SplitLines => doc.split_into_lines(),
            Cmd::SelectLine => doc.select_lines(),
            Cmd::SingleSelection => {
                doc.collapse();
            }
            Cmd::MatchingBracket => {
                let hl = &ed.highlighter;
                let buffer = ed.doc.buffer();
                let skip = |p: Pos| matches!(hl.kind_at(buffer, p), Some(carrot_core::TokenKind::String | carrot_core::TokenKind::Comment));
                if let Some((_, other)) = ed.doc.matching_bracket(ed.doc.primary().head, &skip) {
                    ed.doc.set_cursor(other);
                }
            }
            _ => {}
        }
        ed.doc.seal_undo();
        if let Some(view) = self.ws.views.get_mut(&tab) {
            view.reveal = Some(Reveal::Caret);
        }
        if let Some((text, error)) = note {
            self.note(text, error);
        }
    }

    fn step_result(&mut self, forward: bool) {
        if self.find.results.is_empty() {
            return;
        }
        let current = self.ws.active_doc().map(|d| (d.id, d.doc.primary().start()));
        let hits = &self.find.results;
        let i = match current {
            Some((doc, at)) => {
                let pos = hits.iter().position(|h| h.doc == doc && h.start == at);
                match pos {
                    Some(i) => if forward { (i + 1) % hits.len() } else { (i + hits.len() - 1) % hits.len() },
                    None => if forward { hits.iter().position(|h| h.doc == doc && h.start > at).unwrap_or(0) } else { hits.iter().rposition(|h| h.doc == doc && h.start < at).unwrap_or(hits.len() - 1) },
                }
            }
            None => 0,
        };
        self.go_to_hit(i);
    }

    /// Shows result `i` of the search results panel.
    pub fn go_to_hit(&mut self, i: usize) {
        let Some(hit) = self.find.results.get(i).cloned() else { return };
        let Some(tab) = self.ws.tabs_of(hit.doc).into_iter().find(|t| self.ws.shown_tabs().contains(t)).or_else(|| self.ws.tabs_of(hit.doc).into_iter().next()) else { return };
        self.ws.activate(tab);
        if let Some((ed, view)) = self.ws.active_pair() {
            ed.doc.set_selection(hit.start, hit.end);
            view.reveal = Some(Reveal::Center);
        }
        self.focus_editor = true;
    }

    /// Jumps to a `line[:col]` the Go To Line field holds.
    pub fn go_to_line(&mut self, text: &str) -> bool {
        let mut parts = text.trim().split([':', ',']);
        let Some(Ok(line)) = parts.next().map(|p| p.trim().parse::<usize>()) else { return false };
        let col = parts.next().and_then(|p| p.trim().parse::<usize>().ok()).unwrap_or(1);
        if let Some((ed, view)) = self.ws.active_pair() {
            let line = line.clamp(1, ed.doc.len_lines()) - 1;
            let text = ed.doc.line(line);
            let col = text.char_indices().nth(col.saturating_sub(1)).map_or(text.len(), |(i, _)| i);
            ed.doc.set_cursor(Pos::new(line, col));
            view.reveal = Some(Reveal::Center);
        }
        self.focus_editor = true;
        true
    }

    /// Sets the active document's language by hand (Highlight menu).
    pub fn set_language(&mut self, index: usize) {
        let set = self.syntaxes.clone();
        if let Some(ed) = self.ws.active_doc_mut() {
            ed.syntax_locked = index != 0 || ed.path.is_some();
            ed.highlighter.set_syntax(set, index);
        }
        self.session_dirty = true;
    }

    /// Edit › Preferences: the window, over the settings now (once: a second ask leaves the open one).
    pub fn open_preferences(&mut self) {
        if self.prefs.is_none() {
            self.prefs = Some(crate::prefs::Prefs::new(&self.settings, !cfg!(target_arch = "wasm32")));
        }
    }

    /// Shows the folder of the user's language definitions, made with a README the first time.
    pub fn open_languages_folder(&mut self) {
        if let Some(dir) = crate::platform::languages_dir() {
            let _ = std::fs::create_dir_all(&dir);
            let readme = dir.join("README.txt");
            if !readme.exists() {
                let _ = std::fs::write(&readme, LANGUAGES_README);
            }
            crate::platform::reveal(&readme);
        }
    }

    pub fn reload_languages(&mut self) {
        let mut set = SyntaxSet::built_in();
        self.language_errors = files::load_user_languages(&mut set);
        self.syntaxes = Arc::new(set);
        let set = self.syntaxes.clone();
        for ed in self.ws.docs.values_mut() {
            ed.detect_syntax(&set);
        }
        if self.language_errors.is_empty() {
            self.note(format!("{} languages loaded", self.syntaxes.len() - 1), false);
        } else {
            let message = self.language_errors.join("\n");
            self.prompts.push(Prompt::Error { title: "Some language files could not load".into(), message });
        }
    }

    /// Converts the active document to `encoding` for its next save, or re-reads its file in it.
    pub fn set_encoding(&mut self, encoding: Encoding, reread: bool) {
        let Some(doc) = self.ws.active_doc_id() else { return };
        if reread {
            self.reload_doc(doc, Some(encoding));
        } else if let Some(ed) = self.ws.docs.get_mut(&doc) {
            if ed.encoding != encoding {
                ed.encoding = encoding;
                ed.doc.mark_unsaved();
            }
        }
    }

    /// A fingerprint of everything the menus show: the menus are built again only when it changes.
    pub fn menu_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let s = &self.settings;
        (s.theme as u8, s.show_status_bar, s.wrap, s.show_whitespace, s.show_eol, s.indent_guides, s.line_numbers, s.highlight_line).hash(&mut h);
        s.ruler.hash(&mut h);
        (self.find.results_open, self.ws.active, Arc::as_ptr(&self.syntaxes) as usize).hash(&mut h);
        if let Some(ed) = self.ws.active_doc() {
            (ed.path.is_some(), ed.line_ending, ed.encoding, ed.highlighter.syntax(), ed.read_only, ed.doc.can_undo(), ed.doc.can_redo()).hash(&mut h);
        }
        for tab in self.ws.all_tabs() {
            if let Some(ed) = self.ws.doc_of(tab).and_then(|d| self.ws.docs.get(&d)) {
                (tab, ed.untitled, &ed.path, ed.is_dirty()).hash(&mut h);
            }
        }
        h.finish()
    }

    /// Whether the app has work that is not on disk (for the browser's leave-page warning).
    pub fn has_unsaved(&self) -> bool {
        self.ws.docs.values().any(|d| d.is_dirty())
    }
}

fn view_layout_ready(nav: &crate::editor::layout::RowNav<'_>) -> bool {
    nav.layout.borrow().valid
}

fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            start = false;
        } else {
            out.push(c);
            start = true;
        }
    }
    out
}

const LANGUAGES_README: &str = r#"Carrot Code language definitions
================================

Put a .json file per language in this folder, then choose Settings > Reload Languages.
A definition with the name of a built-in language replaces it.

Definitions use lite's form: patterns are Lua patterns, tried in order at each position.

{
  "name": "Example",
  "files": ["%.ex$"],
  "headers": ["^#!.*example"],
  "comment": "//",
  "block_comment": ["/*", "*/"],
  "patterns": [
    { "pattern": "//.*", "type": "comment" },
    { "pattern": ["/%*", "%*/"], "type": "comment" },
    { "pattern": ["\"", "\"", "\\"], "type": "string" },
    { "pattern": "%d+", "type": "number" },
    { "pattern": "[%a_][%w_]*%f[(]", "type": "function" },
    { "pattern": "[%a_][%w_]*", "type": "symbol" }
  ],
  "symbols": {
    "keyword": ["if", "else", "while"],
    "literal": ["true", "false"]
  }
}

Types: normal, symbol, comment, keyword, keyword2, number, literal, string, operator, function.
A pattern pair ["start", "end", "escape"] spans text between them, across lines. A pair can
hold another language with "syntax": "CSS". Position captures "()" split a match into pieces
that take the types of a type list in order.
"#;

/// What the browser's chooser offers for Encoding › QR › Decode.
pub const QR_ACCEPT: &str = ".png,.zip,image/png,application/zip";

/// `name` with the characters file systems refuse in names replaced.
fn file_safe(name: &str) -> String {
    name.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c }).collect()
}
