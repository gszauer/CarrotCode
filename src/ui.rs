//! The window: Notepad++'s layout on the Craft shell. A menu bar on top, the panes of tabs in the
//! middle (dragging a tab onto a pane's edge splits it, onto its middle joins its tabs: the cross dock), the find bar
//! and search results under them, and the status bar at the bottom.

use crate::app::CarrotApp;
use crate::commands::Cmd;
use crate::editor::theme::EditorTheme;
use crate::editor::view::{self, Reveal, ViewInput};
use crate::settings::ThemeChoice;
use crate::workspace::{Pane, Side, TabId};
use carrot_core::{Encoding, LineEnding, SearchMode};
use craft::ui::bars::{Bar, BarKind};
use craft::theme::{ControlSize, Variant};
use craft::ui::buttons::{Button, IconButton, ToggleButton};
use craft::ui::contract::overlay::Anchor;
use craft::ui::contract::{Bind, BodyCx, CommandSet as _, Entry, Gap, ListDrag, MemoView, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::layout_components::Row;
use craft::ui::display::{Divider, Text};
use craft::ui::popover::DropVeil;
use craft::ui::docking::DockRegion;
use craft::menu::MenuBarUi;
use craft::ui::menu::Menu;
use craft::ui::runtime::commands::{CommandInput, EditCommands, FirePhase, resolve as resolve_command};
use craft::ui::runtime::env::{RootEnv, WindowKey, in_room};
use craft::ui::runtime::focus::FocusRequest;
use craft::ui::runtime::frame::{FrameInput, FrameOutput};
use craft::ui::shell::app::ShellApp;
use craft::ui::shell::embed::CloseDecision;
use craft::ui::shell::{AppShell, Title, TitleBar};
use craft::ui::tabs::{DocumentTab, DocumentTabs, DocumentTabsEvent};
use craft::ui::text::TextField;
use craft::behavior::DockSide;
use egui::{Pos2, Rect, Stroke, Ui, pos2, vec2};
use std::collections::HashMap;
use web_time::Instant;

/// UI state that lives between passes but not in the session.
#[derive(Default)]
pub struct UiState {
    pub queued: Vec<Cmd>,
    pub tab_menu: Option<(TabId, Pos2)>,
    pub editor_menu: Option<(TabId, Pos2)>,
    /// The rect of each pane's text area in the last pass, by the tab it shows.
    pub pane_rects: Vec<(TabId, Rect, Rect)>,
    pub start: Option<Instant>,
    pub repaint_after: Option<f64>,
    pub results_selected: Option<usize>,
    pub drops: Vec<(TabId, Pos2)>,
    /// The clipboard text a Paste command brought.
    pub pasted: Option<String>,
    /// Menu picks with a parameter (a language, an encoding, a tab), run next pass.
    pub extras: Vec<Extra>,
    /// What the status bar shows this pass, and the fingerprints that version the status and title bars.
    pub status: StatusInfo,
    pub status_key: u64,
    pub title_key: u64,
    /// The caret's offset for (document, revision, caret), which takes a walk over the lines before it.
    pub offset_cache: Option<((u64, u64, carrot_core::Pos), usize)>,
    pub stats: FrameStats,
}

impl ShellApp for CarrotApp {
    fn frame_input(&mut self) -> FrameInput {
        let mode = match self.settings.theme {
            ThemeChoice::System => craft::theme::ModeChoice::System,
            ThemeChoice::Light => craft::theme::ModeChoice::Light,
            ThemeChoice::Dark => craft::theme::ModeChoice::Dark,
        };
        // A Paste from the menu carries the clipboard's text, which the browser gives only that way.
        FrameInput::new(RootEnv::new().mode(mode)).commands(CommandInput::new().paste_reads_clipboard(true))
    }

    fn output(&mut self, output: FrameOutput) {
        for fired in output.fired {
            if fired.phase == FirePhase::Release {
                continue;
            }
            if let Some(cmd) = Cmd::from_ref(&fired.command) {
                let param = |key: &str| fired.command.params.get(key).and_then(serde_json::Value::as_u64).map(|v| v as usize);
                match cmd {
                    Cmd::SetLanguage => self.ui.extras.extend(param("index").map(Extra::Language)),
                    Cmd::SetEncoding | Cmd::ReopenEncoding => {
                        let encoding = param("index").and_then(|i| Encoding::ALL.get(i).copied());
                        self.ui.extras.extend(encoding.map(|e| Extra::Encoding(e, cmd == Cmd::ReopenEncoding)));
                    }
                    Cmd::SetTabWidth => self.ui.extras.extend(param("width").map(Extra::TabWidth)),
                    Cmd::ActivateTab => self.ui.extras.extend(param("tab").map(|t| Extra::Activate(t as TabId))),
                    // The browser opens its file chooser only inside the click's own event, which this pass runs in
                    // (a pass later is too late for Safari): not queued.
                    Cmd::Open if cfg!(target_arch = "wasm32") => crate::platform::start_open(""),
                    // Likewise the QR file chooser, and the download Encode starts.
                    Cmd::QrDecode | Cmd::QrEncode | Cmd::QrEncodeAll if cfg!(target_arch = "wasm32") => self.run(cmd),
                    _ => self.ui.queued.push(cmd),
                }
            } else if let Some(edit) = EditCommands::from_ref(&fired.command) {
                if edit == EditCommands::Paste
                    && let Some(text) = fired.pasted.as_ref().and_then(|c| c.text.clone())
                {
                    self.ui.pasted = Some(text.to_string());
                }
                // The framework's edit commands, from the Edit menu or a chord with nothing else to take it.
                self.ui.queued.push(match edit {
                    EditCommands::Cut => Cmd::Cut,
                    EditCommands::Copy => Cmd::Copy,
                    EditCommands::Paste => Cmd::Paste,
                    EditCommands::SelectAll => Cmd::SelectAll,
                    EditCommands::Undo => Cmd::Undo,
                    EditCommands::Redo => Cmd::Redo,
                    _ => Cmd::Delete,
                });
            }
        }
    }

    fn tick(&mut self, now: Instant) -> Option<Instant> {
        let start = *self.ui.start.get_or_insert(now);
        self.now = now.duration_since(start).as_secs_f64();
        // A frame when the session's save falls due; nothing else wakes an idle window (the disk watcher asks for its
        // own frames).
        let due = self.session_dirty.then(|| (self.last_session_save + SESSION_SAVE_DELAY - self.now).max(0.05));
        let after = self.ui.repaint_after.take().map(|a| a.min(due.unwrap_or(f64::MAX))).or(due)?;
        Some(now + std::time::Duration::from_secs_f64(after.max(0.0)))
    }

    fn close_requested(&mut self) -> CloseDecision {
        if self.quit_now {
            return CloseDecision::Close;
        }
        let tabs = self.ws.all_tabs();
        self.close_tabs(tabs, true);
        if self.quit_now { CloseDecision::Close } else { CloseDecision::Hold }
    }

    fn ui(&mut self, ui: &mut Ui) {
        let pass_start = Instant::now();
        self.ui_pass(ui);
        self.ui.stats.record(pass_start.elapsed().as_secs_f64());
    }
}

/// With `CARROT_FRAME_STATS` set, the CPU time of the UI passes, printed every two seconds: how many ran, their
/// average and the longest.
#[derive(Default)]
pub struct FrameStats {
    on: Option<bool>,
    since: Option<Instant>,
    count: u32,
    total: f64,
    max: f64,
}

impl FrameStats {
    fn record(&mut self, seconds: f64) {
        if !*self.on.get_or_insert_with(|| std::env::var_os("CARROT_FRAME_STATS").is_some()) {
            return;
        }
        let since = *self.since.get_or_insert_with(Instant::now);
        self.count += 1;
        self.total += seconds;
        self.max = self.max.max(seconds);
        if since.elapsed().as_secs_f64() >= 2.0 {
            eprintln!(
                "frames: {} in {:.1}s, ui pass avg {:.2} ms, max {:.2} ms",
                self.count,
                since.elapsed().as_secs_f64(),
                self.total / self.count as f64 * 1000.0,
                self.max * 1000.0
            );
            *self = FrameStats { on: Some(true), ..FrameStats::default() };
            self.since = Some(Instant::now());
        }
    }
}

impl CarrotApp {
    fn ui_pass(&mut self, ui: &mut Ui) {
        let start = *self.ui.start.get_or_insert_with(Instant::now);
        self.now = Instant::now().duration_since(start).as_secs_f64();
        #[cfg(target_os = "macos")]
        self.poll_native_menu(ui.ctx());
        #[cfg(target_os = "linux")]
        if let Some(global) = &self.menus.global {
            for command in global.take_clicks() {
                crate::global_menu::run(ui.ctx(), command);
            }
        }
        for cmd in std::mem::take(&mut self.ui.queued) {
            self.run(cmd);
        }
        for extra in std::mem::take(&mut self.ui.extras) {
            self.run_extra(extra);
        }
        let key = self.menu_key();
        if self.menus.key != Some(key) {
            self.menus.key = Some(key);
            let model = crate::menus::model(self, ui.ctx());
            self.menus.update(model, ui.ctx());
        }
        self.take_opened();
        #[cfg(target_arch = "wasm32")]
        {
            // The browser catches the Open shortcut itself (see `platform::set_open_shortcut`).
            let resolved = resolve_command(ui.ctx(), Cmd::Open);
            let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
            let key = resolved.chord.filter(|_| resolved.enabled && self.active_prompt.is_none()).map(|c| crate::platform::OpenKey {
                code: c.key.code_name(),
                cmd: c.mods.cmd,
                ctrl: c.mods.ctrl,
                alt: c.mods.alt,
                shift: c.mods.shift,
                mac,
            });
            crate::platform::set_open_shortcut(key);
        }
        #[cfg(target_os = "macos")]
        self.take_apple_events();
        self.check_disk();
        if self.quit_now {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }

        let title = self.window_title();
        // The title and status bars replay their last run until what they show changes (or input reaches them).
        self.ui.status = self.status_info();
        self.ui.status_key = hash_of(&self.ui.status);
        self.ui.title_key = hash_of(&(&title, self.menus.is_native(), self.menus.shown_version, self.active_prompt.is_none()));
        let status = self.settings.show_status_bar;
        // Files dropped anywhere on the window open as tabs; the tab strips take the drops over them first.
        // A positional veil waits for the pointer so a tab strip under it can take the drop. The browser reports no
        // pointer during a drag from another app, so there it would hold the drop until the mouse next moved: the
        // whole window takes it at once instead.
        let veil = DropVeil::new("Drop files to open them");
        let veil = if cfg!(target_arch = "wasm32") { veil } else { veil.positional() };
        let dropped = veil
            .show_with_files(ui, |ui, _| {
                AppShell::new(WindowKey::main())
                    .window_title(title.clone())
                    .title_bar(|app: &CarrotApp| Some(app.ui.title_key), |ui, _, app: &mut CarrotApp| app.title_bar(ui))
                    .status(status, |app: &CarrotApp| Some(app.ui.status_key), |ui, _, app: &mut CarrotApp| app.status_bar(ui))
                    .body_label("Documents")
                    .body(|ui, cx, app: &mut CarrotApp| app.body(ui, cx))
                    .show(ui, self);
            })
            .output
            .dropped;
        if let Some(files) = dropped {
            for f in files.files {
                match (f.path, f.bytes) {
                    (Some(p), _) => {
                        self.open_path(p);
                    }
                    (None, Some(b)) => {
                        self.open_bytes(f.name, None, b.to_vec());
                    }
                    _ => {}
                }
            }
        }

        self.prompts_ui(ui);

        // Persist what changed.
        if self.settings != self.settings_saved {
            self.settings.save();
            self.settings_saved = self.settings.clone();
            self.session_dirty = true;
        }
        // Edits mark the session dirty, so unsaved text reaches the snapshot within a few seconds.
        if self.session_dirty && self.now - self.last_session_save > SESSION_SAVE_DELAY {
            self.save_session();
        }
        crate::platform::set_unsaved_guard(self.has_unsaved() && !self.settings.restore_session);
        #[cfg(target_os = "macos")]
        self.sync_native_menu(ui.ctx());
        #[cfg(target_os = "linux")]
        self.sync_global_menu(ui.ctx());
        // The shell hands the app a frame's fired commands at the start of the next frame. In the browser that is too
        // late for File › Open: Safari opens a file chooser only inside the click's own event, and eframe runs the
        // click's frame inside that event. So the browser takes this frame's output at its last pass, here, and Open
        // starts the chooser at once (see `output`).
        #[cfg(target_arch = "wasm32")]
        if !ui.ctx().will_discard() {
            let output = craft::ui::runtime::frame::take_output(ui.ctx());
            ShellApp::output(self, output);
            // What was queued runs in the next frame's pass.
            if !self.ui.queued.is_empty() || !self.ui.extras.is_empty() {
                ui.ctx().request_repaint();
            }
        }
    }
}

#[cfg(target_os = "macos")]
impl CarrotApp {
    /// Installs the Mac menu bar; without it (AppKit refused) the menus stay out of sight, as the shell places them at
    /// the top of the screen on the Mac.
    pub fn install_native_menu(&mut self, ctx: &egui::Context) {
        let model = crate::menus::model(self, ctx);
        let layout = crate::menus::laid_out(&model, craft::menu::Target::Mac, ctx);
        self.menus.native = craft::menu::mac::install_with(ctx, &layout.bar, craft::menu::mac::MacOptions::default().window_list(false));
        if self.menus.native.is_none() {
            eprintln!("Carrot Code: macOS refused the menu bar; the menus are unavailable");
        }
        self.menus.update(model, ctx);
    }

    /// Before the pass: what the menus may run now, and the picks made since the last frame, fired as menu commands.
    fn poll_native_menu(&mut self, ctx: &egui::Context) {
        use craft::ui::runtime::commands::{FireSource, fire};
        let modal = self.active_prompt.is_some();
        let Some(native) = self.menus.native.as_mut() else { return };
        native.poll(ctx);
        let typing = craft::ui::runtime::windows::WindowHost::of(ctx).typing();
        native.set_gate(craft::menu::Gate::default().modal(modal).text_editing(typing));
        for command in native.take_clicks(ctx) {
            fire(ctx, command, FireSource::Menu);
        }
    }

    /// After the pass: brings the Mac menus up to date when the model changed.
    fn sync_native_menu(&mut self, ctx: &egui::Context) {
        let crate::menus::Menus { model, native, .. } = &mut self.menus;
        let (Some(native), Some(model)) = (native.as_mut(), model.as_ref()) else { return };
        native.sync_with(model, || crate::menus::laid_out(model, craft::menu::Target::Mac, ctx));
    }
}

#[cfg(target_os = "linux")]
impl CarrotApp {
    /// After the pass: brings the desktop's menu bar up to date while it shows the menus. Each row's enabled and
    /// checked state follow its command, as in the in-window bar; the built-in Quit is always there.
    fn sync_global_menu(&self, ctx: &egui::Context) {
        let crate::menus::Menus { global, shown, .. } = &self.menus;
        let (Some(global), Some(bar)) = (global.as_ref(), shown.as_ref()) else { return };
        if !global.shown() {
            return;
        }
        let state = |command: &craft::menu::CommandRef| {
            if craft::menu::Builtin::of(command).is_some() {
                return crate::dbusmenu::State { enabled: true, checked: None };
            }
            let resolved = craft::ui::runtime::commands::resolve(ctx, command.clone());
            crate::dbusmenu::State { enabled: resolved.enabled, checked: resolved.checked }
        };
        global.sync(bar, &crate::menus::mnemonic, &state);
    }
}

impl CarrotApp {
    fn window_title(&self) -> String {
        match self.ws.active_doc() {
            Some(ed) => {
                let name = match &ed.path {
                    Some(p) if p.is_absolute() => p.to_string_lossy().into_owned(),
                    _ => ed.title(),
                };
                format!("{}{} - Carrot Code", if ed.is_dirty() { "*" } else { "" }, name)
            }
            None => "Carrot Code".to_owned(),
        }
    }

    // ---- Title bar and menus ----

    fn title_bar(&mut self, ui: &mut Ui) {
        let title = match self.ws.active_doc() {
            Some(ed) if ed.is_dirty() => Title::unsaved(ed.title()),
            Some(ed) => Title::new(ed.title()),
            None => Title::new("Carrot Code"),
        };
        // On macOS the menus are in the menu bar at the top of the screen; elsewhere they lead the title bar.
        let native = self.menus.is_native();
        let keyboard = self.active_prompt.is_none();
        let shown = self.menus.shown.as_ref();
        TitleBar::new().show_titled(
            ui,
            title,
            |ui, _| {
                if !native && let Some(bar) = shown {
                    MenuBarUi::new(bar).mnemonics(&crate::menus::MNEMONICS).keyboard(keyboard).icons(false).show(ui);
                }
            },
            |_, _| {},
        );
    }

    fn run_extra(&mut self, e: Extra) {
        match e {
            Extra::Encoding(enc, reread) => self.set_encoding(enc, reread),
            Extra::Language(i) => self.set_language(i),
            Extra::TabWidth(w) => {
                self.settings.tab_width = w;
                if let Some(ed) = self.ws.active_doc_mut() {
                    ed.doc.indent.width = w;
                }
            }
            Extra::Activate(tab) => {
                self.ws.activate(tab);
                self.focus_editor = true;
            }
            _ => {}
        }
    }

    // ---- Status bar ----

    /// What the status bar shows, computed once per pass: its fingerprint is the bar's version.
    fn status_info(&mut self) -> StatusInfo {
        let message = self.status.clone().filter(|(_, _, t)| self.now - t < 6.0).map(|(text, error, _)| (text, error));
        let (wrap, all) = (self.settings.wrap, self.settings.show_whitespace && self.settings.show_eol);
        let Some(ed) = self.ws.active_doc() else { return StatusInfo { message, wrap, all, ..StatusInfo::default() } };
        let doc = &ed.doc;
        let head = doc.primary().head;
        let line_text = doc.line(head.line);
        let col = line_text[..head.col.min(line_text.len())].chars().count() + 1;
        // Chars selected; a selection over thousands of lines counts bytes, so the bar stays cheap every pass.
        let buffer = doc.buffer();
        let selected: usize = doc
            .selections()
            .iter()
            .map(|s| if s.end().line - s.start().line > 2000 { buffer.offset_of(s.end()) - buffer.offset_of(s.start()) } else { buffer.slice(s.start()..s.end()).chars().count() })
            .sum();
        let sel_lines: usize = doc.selections().iter().filter(|s| !s.is_empty()).map(|s| s.end().line - s.start().line + 1).sum();
        // The caret's offset walks the lines before it: kept while the text and the caret stay.
        let offset_key = (ed.id, doc.revision(), head);
        let offset = match self.ui.offset_cache {
            Some((key, offset)) if key == offset_key => offset,
            _ => {
                let offset = buffer.offset_of(head);
                self.ui.offset_cache = Some((offset_key, offset));
                offset
            }
        };
        StatusInfo {
            shown: true,
            length: ed.char_count(),
            lines: doc.len_lines(),
            line: head.line + 1,
            col,
            pos: offset + 1,
            selected,
            sel_lines,
            carets: doc.selections().len(),
            lang: ed.syntax_name(),
            indent: if doc.indent.use_tabs { format!("Tabs: {}", doc.indent.width) } else { format!("Spaces: {}", doc.indent.width) },
            eol: ed.line_ending.label(),
            enc: ed.encoding.label(),
            overwrite: doc.overwrite,
            message,
            wrap,
            all,
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let info = self.ui.status.clone();
        if !info.shown {
            return;
        }
        let StatusInfo { length, lines, line, col, pos, selected, sel_lines, carets, lang, indent, eol, enc, overwrite, message, .. } = info;
        let mode = if overwrite { "OVR" } else { "INS" };
        let mut menu_for: Option<(StatusMenu, Rect)> = None;
        let mut wrap = self.settings.wrap;
        let mut all = self.settings.show_whitespace && self.settings.show_eol;
        // Status items read as plain labels that light up under the pointer (ghost buttons); a toggle that is on keeps
        // a soft accent fill.
        let on_fill = craft::ui::style::StyleCx::with_root(ui.ctx(), |style| style.tokens.color.accent.soft);
        let _ = Bar::new("Status", BarKind::Status)
            .gap(Gap::Item)
            .trailing(|ui, _| {
                Row::new().gap(Gap::Tight).show(ui, |ui, _| {
                let toggle = |ui: &mut Ui, label: &'static str, tip: &'static str, on: &mut bool| {
                    let mut button = Button::new(label).variant(Variant::GHOST).size(ControlSize::Sm).tooltip(tip);
                    if *on {
                        button = button.tint(on_fill);
                    }
                    if button.show(ui).clicked() {
                        *on = !*on;
                    }
                };
                toggle(ui, "Wrap", "Word Wrap", &mut wrap);
                toggle(ui, "¶", "Show All Characters", &mut all);
                let mut menu_button = |ui: &mut Ui, text: String, which: StatusMenu| {
                    let out = Button::new(text).variant(Variant::GHOST).size(ControlSize::Sm).show(ui);
                    if out.clicked() {
                        menu_for = Some((which, out.response.rect));
                    }
                };
                menu_button(ui, lang.clone(), StatusMenu::Language);
                menu_button(ui, indent.clone(), StatusMenu::Indent);
                menu_button(ui, eol.to_owned(), StatusMenu::Eol);
                menu_button(ui, enc.to_owned(), StatusMenu::Encoding);
                Text::new(mode).show(ui);
                });
            })
            .show(ui, |ui, _| {
                Text::new(format!("length: {length}    lines: {lines}")).show(ui);
                Divider::vertical().show(ui);
                let mut pos = format!("Ln: {line}    Col: {col}    Pos: {pos}");
                if selected > 0 {
                    pos.push_str(&format!("    Sel: {selected} | {sel_lines}"));
                }
                if carets > 1 {
                    pos.push_str(&format!("    {carets} carets"));
                }
                Text::new(pos).show(ui);
                if let Some((text, error)) = &message {
                    Divider::vertical().show(ui);
                    let t = Text::new(text.clone());
                    if *error { t.tone(craft::theme::variant::Tone::Bad).show(ui) } else { t.show(ui) };
                }
            });
        if wrap != self.settings.wrap {
            self.settings.wrap = wrap;
        }
        if all != (self.settings.show_whitespace && self.settings.show_eol) {
            self.settings.show_whitespace = all;
            self.settings.show_eol = all;
        }
        // A second click on the button of the open menu closes it.
        if let Some((which, rect)) = menu_for {
            self.status_menu = if self.status_menu.is_some_and(|(open, _)| open == which) { None } else { Some((which, rect)) };
        }
    }

    // ---- Body: panes, tabs and editors ----

    fn body(&mut self, ui: &mut Ui, cx: &mut BodyCx<'_>) {
        let _ = cx;
        let full = ui.max_rect();
        // The framework sometimes runs the body once more in a pass only to measure it, at a stand-in place. The body
        // fills whatever it is given, so that run only claims the space: run for real it would take the pass's input
        // a second time and register the text views' IDs twice.
        if craft::ui::runtime::measure::active(ui.ctx()) {
            ui.allocate_rect(full, egui::Sense::hover());
            return;
        }
        let mut area = full;
        // The results panel stands at the bottom of the documents.
        if self.find.results_open && !self.find.results.is_empty() {
            let h = (full.height() * 0.28).clamp(90.0, 320.0);
            let r = Rect::from_min_max(pos2(full.min.x, full.max.y - h), full.max);
            area.max.y = r.min.y;
            in_room(ui, r, |ui| self.results_panel(ui));
        }
        // The find bar spans the window's top, over every pane and its tabs.
        if self.find.open {
            let h = if self.find.replacing { 78.0 } else { 44.0 };
            let r = Rect::from_min_max(area.min, pos2(area.max.x, area.min.y + h));
            area.min.y = r.max.y;
            in_room(ui, r, |ui| self.find_bar(ui));
        }
        let theme = self.editor_theme(ui.ctx());
        let root = self.ws.root.clone();
        let mut panes = Vec::new();
        layout_panes(&root, area, &mut Vec::new(), &mut panes);
        self.ui.pane_rects.clear();
        let mut dividers = Vec::new();
        collect_dividers(&root, area, &mut Vec::new(), &mut dividers);
        for (tabs, active, rect) in panes {
            let key = tabs.first().copied().unwrap_or_default();
            ui.push_id(("carrot pane", key), |ui| self.pane(ui, &tabs, active, rect, &theme));
        }
        self.dividers(ui, &dividers, &theme);
        self.drop_guide(ui);
        for (tab, at) in std::mem::take(&mut self.ui.drops) {
            self.drop_tab(tab, at);
        }
        self.tab_menu_ui(ui);
        self.editor_menu_ui(ui);
    }

    fn editor_theme(&self, ctx: &egui::Context) -> EditorTheme {
        use craft::ui::style::{StyleCx, rgba_color};
        StyleCx::with_root(ctx, |style| {
            let c = &style.tokens.color;
            let bg = rgba_color(c.surface.page);
            let text = rgba_color(c.text.normal);
            let accent = rgba_color(c.accent.solid);
            let dark = (bg.r() as u32 + bg.g() as u32 + bg.b() as u32) < 384;
            EditorTheme::new(dark, bg, text, accent)
        })
    }

    fn pane(&mut self, ui: &mut Ui, tabs: &[TabId], active: usize, rect: Rect, theme: &EditorTheme) {
        let shown = tabs.get(active).copied();
        let pane_focused = self.ws.active.is_some_and(|a| tabs.contains(&a));
        let props = StripProps {
            tabs: tabs
                .iter()
                .filter_map(|t| {
                    let ed = self.ws.docs.get(&self.ws.doc_of(*t)?)?;
                    let title = ed.title();
                    let tip = ed.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| title.clone());
                    Some(StripTab { id: *t, title, dirty: ed.is_dirty(), tip })
                })
                .collect(),
            selected: shown,
        };
        // The strip replays its last run until its tabs change or input reaches it. A replayed run's events are old;
        // only those of a run in this pass apply.
        let pass = ui.ctx().cumulative_pass_nr();
        let key = tabs.first().copied().unwrap_or_default();
        let run = in_room(ui, rect, |ui| MemoView::new(("carrot tab strip", key), props, tab_strip).show(ui));
        let (strip_rect, events) = match run {
            Some(run) if run.pass == pass => (run.rect, run.events),
            Some(run) => (run.rect, Vec::new()),
            None => (Rect::from_min_size(rect.min, vec2(rect.width(), 0.0)), Vec::new()),
        };
        let text_rect = Rect::from_min_max(pos2(rect.min.x, strip_rect.max.y.min(rect.max.y)), rect.max);
        for event in events {
            match event {
                TabEvent::Select(t) => {
                    self.ws.activate(t);
                    self.focus_editor = true;
                }
                TabEvent::Close(t) => self.close_tabs(vec![t], false),
                TabEvent::Reordered(documents, before) => {
                    let anchor = tabs[0];
                    for t in documents {
                        let index = before.and_then(|b| self.ws.pane_tabs(Some(anchor)).iter().position(|x| *x == b));
                        let pane = self.ws.pane_tabs(Some(anchor));
                        self.ws.move_tab(t, anchor, Side::Center, Some(index.unwrap_or(pane.len())));
                    }
                    self.session_dirty = true;
                }
                TabEvent::DroppedInto(documents, over) => {
                    let anchor = over.or_else(|| tabs.first().copied());
                    if let Some(anchor) = anchor {
                        for t in documents {
                            let index = over.and_then(|o| self.ws.pane_tabs(Some(anchor)).iter().position(|x| *x == o));
                            self.ws.move_tab(t, anchor, Side::Center, index);
                        }
                    }
                    self.session_dirty = true;
                }
                // Applied after every pane has its rect for this pass.
                TabEvent::TornOff(documents, at) => self.ui.drops.extend(documents.into_iter().map(|t| (t, at))),
                TabEvent::Menu(t, at) => self.ui.tab_menu = Some((t, at)),
                TabEvent::Files(files) => {
                    for (name, path, bytes) in files {
                        match (path, bytes) {
                            (Some(p), _) => {
                                self.open_path(p);
                            }
                            (None, Some(b)) => {
                                self.open_bytes(name, None, b.to_vec());
                            }
                            _ => {}
                        }
                    }
                }
                TabEvent::NewDocument => {
                    if let Some(t) = tabs.first() {
                        self.ws.activate(*t);
                    }
                    self.new_doc();
                }
            }
        }
        let Some(tab) = shown else {
            ui.painter().rect_filled(text_rect, 0.0, theme.background);
            return;
        };
        self.ui.pane_rects.push((tab, rect, text_rect));
        // The view.
        // The active editor takes the keyboard when it is asked to, and whenever nothing has it: the Mac menu bar
        // drops egui's focus when it handles a shortcut, and the shortcut's key arrives in the next pass.
        let menu_open = craft::ui::menu::bar::is_open(ui.ctx()) || self.ui.tab_menu.is_some() || self.ui.editor_menu.is_some() || self.status_menu.is_some();
        let nothing_focused = ui.memory(|m| m.focused().is_none()) && self.active_prompt.is_none() && self.prefs.is_none() && !menu_open;
        let focus = (self.focus_editor || nothing_focused) && self.ws.active == Some(tab);
        let Some(view_state) = self.ws.views.remove(&tab) else { return };
        let doc_id = view_state.doc;
        let mut view_state = view_state;
        let find_settings = self.settings.find.clone();
        let cfg = self.settings.view_config();
        let Some(ed) = self.ws.docs.get_mut(&doc_id) else {
            self.ws.views.insert(tab, view_state);
            return;
        };
        let matches = self.find.matches_for(ed, &find_settings).to_vec();
        let before = ed.doc.revision();
        let out = view::show(
            ui,
            text_rect,
            ed,
            &mut view_state,
            ViewInput {
                tab,
                cfg: &cfg,
                theme,
                matches: &matches,
                focus,
                clip: &mut self.clip,
                now: self.now,
            },
        );
        if ed.doc.revision() != before {
            self.session_dirty = true;
        }
        self.ws.views.insert(tab, view_state);
        if out.pressed {
            self.ws.activate(tab);
            self.focus_editor = true;
        }
        if out.focused && self.ws.active == Some(tab) {
            self.focus_editor = false;
        }
        if out.zoom != 1.0 && out.zoom > 0.0 {
            self.settings.font_size = (self.settings.font_size * out.zoom).clamp(6.0, 72.0);
        }
        if let Some(at) = out.context_menu {
            self.ui.editor_menu = Some((tab, at));
        }
        if let Some(after) = out.repaint_after {
            self.ui.repaint_after = Some(self.ui.repaint_after.map_or(after, |a: f64| a.min(after)));
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(after));
        }
        let _ = pane_focused;
    }

    fn tab_menu_ui(&mut self, ui: &mut Ui) {
        let Some((tab, at)) = self.ui.tab_menu else { return };
        let entries = vec![
            Entry::new(0, "Close"),
            Entry::new(1, "Close All but This"),
            Entry::new(2, "Close All to the Left"),
            Entry::new(3, "Close All to the Right"),
            Entry::separator(),
            Entry::new(4, "Save"),
            Entry::new(5, "Save As…"),
            Entry::new(6, "Reload from Disk"),
            Entry::separator(),
            Entry::new(7, "Copy Full Path"),
            Entry::new(8, "Copy File Name"),
            Entry::new(9, "Show in Folder"),
            Entry::separator(),
            Entry::new(10, "Read-Only"),
        ];
        let mut open = true;
        let anchor = ui.interact(Rect::from_min_size(at, vec2(1.0, 1.0)), egui::Id::unique("carrot tab menu"), egui::Sense::hover());
        let picked = Menu::new("Tab").opened_by(&anchor, Trigger::Manual).anchor(Anchor::Point(at)).open(Bind::bound(&mut open)).pick(ui, &entries).picked;
        if !open || picked.is_some() {
            self.ui.tab_menu = None;
        }
        if let Some(row) = picked {
            self.ws.activate(tab);
            let cmd = [
                Cmd::Close,
                Cmd::CloseOthers,
                Cmd::CloseLeft,
                Cmd::CloseRight,
                Cmd::Save,
                Cmd::SaveAs,
                Cmd::Reload,
                Cmd::CopyPath,
                Cmd::CopyName,
                Cmd::Reveal,
                Cmd::ReadOnly,
            ];
            if let Some(c) = cmd.get(row) {
                self.ui.queued.push(*c);
            }
        }
    }

    fn editor_menu_ui(&mut self, ui: &mut Ui) {
        let Some((_, at)) = self.ui.editor_menu else { return };
        let rows = [
            (Cmd::Cut, "Cut"),
            (Cmd::Copy, "Copy"),
            (Cmd::Paste, "Paste"),
            (Cmd::Delete, "Delete"),
            (Cmd::SelectAll, "Select All"),
            (Cmd::SelectAllOccurrences, "Select All Occurrences"),
            (Cmd::ToggleComment, "Toggle Line Comment"),
            (Cmd::ToggleBlockComment, "Toggle Block Comment"),
            (Cmd::Upper, "UPPERCASE"),
            (Cmd::Lower, "lowercase"),
            (Cmd::FindSelected, "Find Selected"),
        ];
        let mut entries = Vec::new();
        for (i, (_, label)) in rows.iter().enumerate() {
            entries.push(Entry::new(i, *label));
            if matches!(i, 1 | 3 | 5 | 7 | 9) {
                entries.push(Entry::separator());
            }
        }
        let mut open = true;
        let anchor = ui.interact(Rect::from_min_size(at, vec2(1.0, 1.0)), egui::Id::unique("carrot editor menu"), egui::Sense::hover());
        let picked = Menu::new("Editor").opened_by(&anchor, Trigger::Manual).anchor(Anchor::Point(at)).open(Bind::bound(&mut open)).pick(ui, &entries).picked;
        if !open || picked.is_some() {
            self.ui.editor_menu = None;
        }
        if let Some(row) = picked
            && let Some((c, _)) = rows.get(row)
        {
            self.ui.queued.push(*c);
        }
    }

    /// A tab released over a pane's text: into that pane, or split off on the side it was dropped.
    fn drop_tab(&mut self, tab: TabId, at: Pos2) {
        let target = self.ui.pane_rects.iter().find_map(|(shown, _, text)| {
            let side = DockRegion::new(*text, false).side(at)?;
            Some((*shown, side))
        });
        if let Some((shown, side)) = target {
            let side = match side {
                DockSide::Center => Side::Center,
                DockSide::Top => Side::Top,
                DockSide::Bottom => Side::Bottom,
                DockSide::Start => Side::Left,
                DockSide::End => Side::Right,
                _ => Side::Center,
            };
            if self.ws.move_tab(tab, shown, side, None) {
                self.focus_editor = true;
                self.session_dirty = true;
            }
        }
    }

    /// While a tab is dragged over a pane's text, the cross of targets shows where it would go.
    fn drop_guide(&self, ui: &Ui) {
        let ctx = ui.ctx();
        let Some(payload) = craft::ui::runtime::drag::active::<ListDrag<TabId>>(ctx) else { return };
        let Some(at) = craft::ui::runtime::pointer::frame(ctx).pos else { return };
        let dragged = payload.grabbed;
        for (shown, _, text) in &self.ui.pane_rects {
            if !text.contains(at) {
                continue;
            }
            let region = DockRegion::new(*text, false);
            if let Some(side) = region.side(at) {
                let alone = self.ws.pane_tabs(Some(*shown)).len() == 1 && self.ws.pane_tabs(Some(*shown)).contains(&dragged);
                let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("carrot dock regions"));
                region.paint(ctx, layer, Some(side), |s| !(alone && s != DockSide::Center) && !(alone && s == DockSide::Center));
            }
        }
    }

    fn dividers(&mut self, ui: &mut Ui, dividers: &[(Vec<bool>, bool, Rect, Rect)], theme: &EditorTheme) {
        for (path, across, line, parent) in dividers {
            let id = egui::Id::unique(("carrot divider", path.clone()));
            let hit = line.expand(3.0);
            let response = ui.interact(hit, id, egui::Sense::drag());
            let hot = response.hovered() || response.dragged();
            if hot {
                ui.ctx().set_cursor_icon(if *across { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::ResizeVertical });
            }
            ui.painter().rect_filled(*line, 0.0, if hot { theme.scrollbar_hover } else { theme.indent_guide_active });
            if response.dragged()
                && let Some(p) = response.interact_pointer_pos()
            {
                let ratio = if *across { (p.x - parent.min.x) / parent.width() } else { (p.y - parent.min.y) / parent.height() };
                self.ws.set_ratio(path, ratio);
                self.session_dirty = true;
            }
        }
        let _ = Stroke::NONE;
    }

    // ---- Find bar and results ----

    fn find_bar(&mut self, ui: &mut Ui) {
        let mut picked: Vec<Cmd> = Vec::new();
        let mut close = false;
        let focus = std::mem::take(&mut self.find.focus_field);
        let mut text = self.find.text.clone();
        let mut replace = self.find.replace.clone();
        let s = &mut self.settings.find;
        let mut mode = s.mode;
        let replacing = self.find.replacing;
        let message = self.find.message.clone();
        // A tooltip naming the command's shortcut as the keymap has it now.
        let keyed = |ctx: &egui::Context, text: &str, cmd: Cmd, more: &str| match &resolve_command(ctx, cmd).chord_text {
            Some(chord) => format!("{text} ({chord}{more})"),
            None => text.to_owned(),
        };
        let next_tip = keyed(ui.ctx(), "Find the next match", Cmd::FindNext, ", or Enter in the field");
        let prev_tip = keyed(ui.ctx(), "Find the previous match", Cmd::FindPrev, ", or Shift+Enter in the field");
        ui.vertical(|ui| {
            let _ = Bar::new("Find", BarKind::Options).show(ui, |ui, _| {
                let field = TextField::search("Find", Bind::bound(&mut text)).placeholder("Find").width_chars(32).submits().select_on_focus().keeps_on_escape().id_salt("carrot find");
                let field = if focus { field.request_focus(FocusRequest::Take) } else { field };
                let field = field.show(ui);
                if field.submitted {
                    picked.push(if ui.input(|i| i.modifiers.shift) { Cmd::FindPrev } else { Cmd::FindNext });
                }
                if field.escaped {
                    close = true;
                }
                if IconButton::new(craft::behavior::IconId::new("chevron_up")).label("Find Previous").tooltip(prev_tip.clone()).show(ui).clicked() {
                    picked.push(Cmd::FindPrev);
                }
                if IconButton::new(craft::behavior::IconId::new("chevron_down")).label("Find Next").tooltip(next_tip.clone()).show(ui).clicked() {
                    picked.push(Cmd::FindNext);
                }
                Divider::vertical().show(ui);
                let _ = ToggleButton::new("Aa", Bind::bound(&mut s.case_sensitive)).tooltip("Match case").show(ui);
                let _ = ToggleButton::new("Word", Bind::bound(&mut s.whole_word)).tooltip("Match whole words only").show(ui);
                let mut regex = mode == SearchMode::Regex;
                let mut extended = mode == SearchMode::Extended;
                let _ = ToggleButton::new(".*", Bind::bound(&mut regex)).tooltip("Regular expression").show(ui);
                let _ = ToggleButton::new("\\n", Bind::bound(&mut extended))
                    .tooltip("Extended: \\n, \\r, \\t, \\0, \\xNN and \\uNNNN stand for line breaks, tabs and other characters")
                    .show(ui);
                mode = if regex && mode != SearchMode::Regex {
                    SearchMode::Regex
                } else if extended && mode != SearchMode::Extended {
                    SearchMode::Extended
                } else if !regex && !extended {
                    SearchMode::Normal
                } else {
                    mode
                };
                let _ = ToggleButton::new("Wrap", Bind::bound(&mut s.wrap)).tooltip("Wrap around: after the last match, continue from the other end").show(ui);
                let _ = ToggleButton::new("All Files", Bind::bound(&mut s.all_documents)).tooltip("Find All and Replace All search every open document").show(ui);
                let _ = ToggleButton::new("In Selection", Bind::bound(&mut s.in_selection)).tooltip("Count and Replace All look only inside the selection").show(ui);
                Divider::vertical().show(ui);
                let find_all_tip = if s.all_documents { "List every match in all open documents" } else { "List every match in this document" };
                if Button::new("Find All").tooltip(find_all_tip).show(ui).clicked() {
                    picked.push(if s.all_documents { Cmd::FindAllOpen } else { Cmd::FindAllCurrent });
                }
                if Button::new("Select All").tooltip("Select every match, each with its own caret").show(ui).clicked() {
                    picked.push(Cmd::SelectMatches);
                }
                if Button::new("Count").tooltip("Count the matches in this document").show(ui).clicked() {
                    picked.push(Cmd::Count);
                }
                if let Some((m, error)) = &message {
                    let t = Text::new(m.clone());
                    if *error { t.tone(craft::theme::variant::Tone::Bad).show(ui) } else { t.show(ui) };
                }
                if IconButton::new(craft::behavior::IconId::new("close")).label("Close Find").tooltip("Close (Esc)").show(ui).clicked() {
                    close = true;
                }
            });
            if replacing {
                let _ = Bar::new("Replace", BarKind::Options).show(ui, |ui, _| {
                    let field = TextField::new("Replace", Bind::bound(&mut replace)).placeholder("Replace with").width_chars(32).submits().show(ui);
                    if field.submitted {
                        picked.push(Cmd::Replace);
                    }
                    if Button::new("Replace").tooltip("Replace the selected match and find the next (or Enter in the field)").show(ui).clicked() {
                        picked.push(Cmd::Replace);
                    }
                    let replace_all_tip = if s.all_documents { "Replace every match in all open documents" } else { "Replace every match in this document" };
                    if Button::new("Replace All").tooltip(replace_all_tip).show(ui).clicked() {
                        picked.push(Cmd::ReplaceAll);
                    }
                    if mode == SearchMode::Regex {
                        let _ = ToggleButton::new(". matches newline", Bind::bound(&mut s.dot_all)).tooltip("In a regular expression, . also matches line breaks").show(ui);
                    }
                });
            }
        });
        self.settings.find.mode = mode;
        if text != self.find.text {
            self.find.text = text;
            self.find.message = None;
        }
        self.find.replace = replace;
        if close {
            self.find.open = false;
            self.focus_editor = true;
        }
        for c in picked {
            if c == Cmd::Replace {
                let settings = self.settings.find.clone();
                if let Some((ed, view)) = self.ws.active_pair()
                    && self.find.replace_in(ed, &settings)
                {
                    view.reveal = Some(Reveal::Center);
                }
                self.find.note_history(&mut self.settings.find);
            } else {
                self.run(c);
                if matches!(c, Cmd::FindNext | Cmd::FindPrev) {
                    // Keep typing in the field after Enter.
                    self.focus_editor = false;
                }
            }
        }
    }

    fn results_panel(&mut self, ui: &mut Ui) {
        let theme = self.editor_theme(ui.ctx());
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, theme.gutter);
        let mut go = None;
        let mut close = false;
        ui.vertical(|ui| {
            let _ = Bar::new("Search Results", BarKind::Options).show(ui, |ui, _| {
                Text::new(self.find.results_title.clone()).show(ui);
                if IconButton::new(craft::behavior::IconId::new("close")).label("Close Search Results").show(ui).clicked() {
                    close = true;
                }
            });
            let font = egui::FontId::new(self.settings.font_size.min(14.0), egui::FontFamily::Name(crate::fonts::EDITOR.into()));
            let row_h = ui.ctx().fonts_mut(|f| f.row_height(&font)) + 4.0;
            let names: HashMap<u64, String> = self.ws.docs.iter().map(|(id, d)| (*id, d.title())).collect();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, row_h, self.find.results.len(), |ui, range| {
                for i in range {
                    let hit = &self.find.results[i];
                    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), egui::Sense::click());
                    let selected = self.ui.results_selected == Some(i);
                    if selected || response.hovered() {
                        ui.painter().rect_filled(r, 0.0, if selected { theme.selection } else { theme.current_line });
                    }
                    let prefix = format!("{}  {}: ", names.get(&hit.doc).map_or("", String::as_str), hit.start.line + 1);
                    let line = hit.line_text.trim_end();
                    let mut job = egui::text::LayoutJob::default();
                    let fmt = |c| egui::TextFormat::simple(font.clone(), c);
                    job.append(&prefix, 0.0, fmt(theme.line_number));
                    let (a, b) = (hit.start.col.min(line.len()), if hit.end.line == hit.start.line { hit.end.col.min(line.len()) } else { line.len() });
                    let lead = line[..a].len() - line[..a].trim_start().len();
                    job.append(&line[lead..a], 0.0, fmt(theme.text));
                    let mut found = fmt(theme.text);
                    found.background = theme.find_match;
                    job.append(&line[a..b.max(a)], 0.0, found);
                    job.append(&line[b.max(a)..], 0.0, fmt(theme.text));
                    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
                    ui.painter().galley(pos2(r.min.x + 8.0, r.min.y + 2.0), galley, theme.text);
                    if response.clicked() {
                        go = Some(i);
                    }
                }
            });
        });
        if close {
            self.find.results_open = false;
        }
        if let Some(i) = go {
            self.ui.results_selected = Some(i);
            self.go_to_hit(i);
        }
    }

    // ---- Prompts ----

    /// The Preferences window, while it is open: what OK or Apply committed applies at once.
    fn preferences_ui(&mut self, ui: &mut Ui) {
        let Some(mut prefs) = self.prefs.take() else { return };
        // On the desktop the window is a new OS window drawn in this window's frames, and an idle app draws none: it
        // would stay blank until input reached it. Frames keep coming while it is open: every frame for its first
        // second, then four a second.
        let wait = if prefs.opening(self.now) { 0.0 } else { 0.25 };
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait));
        let pass = prefs.show(ui);
        if let Some(saved) = &pass.applied {
            crate::prefs::copy_shown(saved, &mut self.settings);
            self.apply_settings();
        }
        if pass.open_languages_folder {
            self.open_languages_folder();
        }
        if pass.reload_languages {
            self.reload_languages();
        }
        if pass.closed {
            self.focus_editor = true;
        } else {
            self.prefs = Some(prefs);
        }
    }

    fn prompts_ui(&mut self, ui: &mut Ui) {
        crate::dialogs::show(self, ui);
        self.preferences_ui(ui);
        self.status_menu_ui(ui);
    }

    fn status_menu_ui(&mut self, ui: &mut Ui) {
        let Some((which, button)) = self.status_menu else { return };
        let (entries, actions): (Vec<Entry<usize>>, Vec<Extra>) = match which {
            StatusMenu::Encoding => Encoding::ALL.iter().enumerate().map(|(i, e)| (Entry::new(i, e.label()), Extra::Encoding(*e, false))).unzip(),
            StatusMenu::Eol => [LineEnding::CrLf, LineEnding::Lf, LineEnding::Cr].iter().enumerate().map(|(i, e)| (Entry::new(i, e.label()), Extra::Eol(*e))).unzip(),
            StatusMenu::Indent => {
                let mut list = Vec::new();
                for (i, (tabs, w)) in [(false, 2), (false, 4), (false, 8), (true, 4), (true, 8)].iter().enumerate() {
                    let label = if *tabs { format!("Tabs, width {w}") } else { format!("{w} spaces") };
                    list.push((Entry::new(i, label), Extra::Indent(*tabs, *w)));
                }
                list.push((Entry::new(5, "Indentation to Tabs"), Extra::Run(Cmd::SpacesToTabs)));
                list.push((Entry::new(6, "Indentation to Spaces"), Extra::Run(Cmd::TabsToSpaces)));
                list.into_iter().unzip()
            }
            StatusMenu::Language => self.syntaxes.iter().map(|(i, s)| (Entry::new(i, s.name.clone()), Extra::Language(i))).unzip(),
        };
        let mut open = true;
        // The menu hangs from its button, where it stays while the pointer moves.
        let anchor = ui.interact(button, egui::Id::unique("carrot status menu"), egui::Sense::hover());
        let picked = Menu::new("Status").opened_by(&anchor, Trigger::Manual).anchor(Anchor::Rect(button)).open(Bind::bound(&mut open)).pick(ui, &entries).picked;
        if !open || picked.is_some() {
            self.status_menu = None;
        }
        if let Some(i) = picked
            && let Some(action) = actions.into_iter().nth(i)
        {
            match action {
                Extra::Eol(e) => {
                    if let Some(ed) = self.ws.active_doc_mut()
                        && ed.line_ending != e
                    {
                        ed.line_ending = e;
                        ed.doc.mark_unsaved();
                    }
                }
                Extra::Indent(tabs, w) => {
                    if let Some(ed) = self.ws.active_doc_mut() {
                        ed.doc.indent = carrot_core::Indent { use_tabs: tabs, width: w };
                    }
                }
                Extra::Run(c) => self.ui.queued.push(c),
                other => self.run_extra(other),
            }
        }
    }
}

/// What a pane's tab strip shows: its memoized view runs again only when this changes.
#[derive(Clone, Debug, PartialEq, craft::ui::contract::MemoProps)]
struct StripProps {
    tabs: Vec<StripTab>,
    selected: Option<TabId>,
}

#[derive(Clone, Debug, PartialEq, craft::ui::contract::MemoProps)]
struct StripTab {
    id: TabId,
    title: String,
    dirty: bool,
    tip: String,
}

/// What a tab strip's run reports: the pass it ran in, where the strip is, and what the user did on it.
#[derive(Clone, Debug, PartialEq)]
struct StripRun {
    pass: u64,
    rect: Rect,
    events: Vec<TabEvent>,
}

#[derive(Clone, Debug, PartialEq)]
enum TabEvent {
    Select(TabId),
    Close(TabId),
    Reordered(Vec<TabId>, Option<TabId>),
    DroppedInto(Vec<TabId>, Option<TabId>),
    TornOff(Vec<TabId>, Pos2),
    Menu(TabId, Pos2),
    Files(Vec<(String, Option<std::path::PathBuf>, Option<std::sync::Arc<[u8]>>)>),
    NewDocument,
}

impl craft::ui::runtime::Shift for StripRun {
    fn shifted(&self, by: &egui::RecordShift) -> Self {
        let events = self
            .events
            .iter()
            .map(|e| match e {
                TabEvent::TornOff(d, at) => TabEvent::TornOff(d.clone(), at.shifted(by)),
                TabEvent::Menu(t, at) => TabEvent::Menu(*t, at.shifted(by)),
                other => other.clone(),
            })
            .collect();
        StripRun { pass: self.pass, rect: self.rect.shifted(by), events }
    }

    fn snapped(&self, to: &Self, within: f32) -> Self {
        StripRun { pass: self.pass, rect: self.rect.snapped(&to.rect, within), events: self.events.clone() }
    }
}

/// A pane's tab strip, as a memoized view's body: it reads nothing but its props.
fn tab_strip(props: &mut StripProps, ui: &mut Ui) -> StripRun {
    let tabs: Vec<DocumentTab<TabId>> = props.tabs.iter().map(|t| DocumentTab::new(t.id, t.title.clone()).modified(t.dirty).tooltip(t.tip.clone())).collect();
    let mut strip = DocumentTabs::new("Documents", &tabs).reorderable(true).tear_off(true).takes_files(true);
    if let Some(s) = props.selected {
        strip = strip.selected(s);
    }
    let out = strip.show(ui);
    let events = out
        .events
        .into_iter()
        .filter_map(|event| {
            Some(match event {
                DocumentTabsEvent::Selected(t) | DocumentTabsEvent::Picked(t) | DocumentTabsEvent::Activated(t) => TabEvent::Select(t),
                DocumentTabsEvent::CloseRequested(t) => TabEvent::Close(t),
                DocumentTabsEvent::Reordered { documents, before, .. } => TabEvent::Reordered(documents, before),
                DocumentTabsEvent::DroppedInto { documents, over, .. } => TabEvent::DroppedInto(documents, over),
                DocumentTabsEvent::TornOff { documents, at, .. } => TabEvent::TornOff(documents, at),
                DocumentTabsEvent::ContextMenu(request) => TabEvent::Menu(request.key, request.at),
                DocumentTabsEvent::FilesDropped { files, .. } => TabEvent::Files(files.into_iter().map(|f| (f.name, f.path, f.bytes)).collect()),
                DocumentTabsEvent::EmptyDoubleClick => TabEvent::NewDocument,
                _ => return None,
            })
        })
        .collect();
    StripRun { pass: ui.ctx().cumulative_pass_nr(), rect: out.response.rect, events }
}

/// The values of the status bar.
#[derive(Clone, Debug, Default, Hash, PartialEq)]
pub struct StatusInfo {
    shown: bool,
    length: usize,
    lines: usize,
    line: usize,
    col: usize,
    pos: usize,
    selected: usize,
    sel_lines: usize,
    carets: usize,
    lang: String,
    indent: String,
    eol: &'static str,
    enc: &'static str,
    overwrite: bool,
    message: Option<(String, bool)>,
    wrap: bool,
    all: bool,
}

fn hash_of(value: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

/// Menu picks that are not commands.
pub enum Extra {
    Encoding(Encoding, bool),
    Language(usize),
    TabWidth(usize),
    Activate(TabId),
    Eol(LineEnding),
    Indent(bool, usize),
    Run(Cmd),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusMenu {
    Encoding,
    Eol,
    Indent,
    Language,
}

const DIVIDER: f32 = 4.0;
/// Seconds after a change before the session is saved.
const SESSION_SAVE_DELAY: f64 = 3.0;

/// The rect of each leaf: its tabs, its active tab and where it goes.
fn layout_panes(pane: &Pane, rect: Rect, path: &mut Vec<bool>, out: &mut Vec<(Vec<TabId>, usize, Rect)>) {
    match pane {
        Pane::Leaf { tabs, active } => out.push((tabs.clone(), *active, rect)),
        Pane::Split { across, ratio, a, b } => {
            let (ra, rb) = split_rect(rect, *across, *ratio);
            path.push(false);
            layout_panes(a, ra, path, out);
            path.pop();
            path.push(true);
            layout_panes(b, rb, path, out);
            path.pop();
        }
    }
}

fn split_rect(rect: Rect, across: bool, ratio: f32) -> (Rect, Rect) {
    if across {
        let x = (rect.min.x + rect.width() * ratio).round();
        (Rect::from_min_max(rect.min, pos2(x - DIVIDER / 2.0, rect.max.y)), Rect::from_min_max(pos2(x + DIVIDER / 2.0, rect.min.y), rect.max))
    } else {
        let y = (rect.min.y + rect.height() * ratio).round();
        (Rect::from_min_max(rect.min, pos2(rect.max.x, y - DIVIDER / 2.0)), Rect::from_min_max(pos2(rect.min.x, y + DIVIDER / 2.0), rect.max))
    }
}

/// Each split's divider line, its path in the tree, its direction and the split's whole rect.
fn collect_dividers(pane: &Pane, rect: Rect, path: &mut Vec<bool>, out: &mut Vec<(Vec<bool>, bool, Rect, Rect)>) {
    if let Pane::Split { across, ratio, a, b } = pane {
        let (ra, rb) = split_rect(rect, *across, *ratio);
        let line = if *across { Rect::from_min_max(pos2(ra.max.x, rect.min.y), pos2(rb.min.x, rect.max.y)) } else { Rect::from_min_max(pos2(rect.min.x, ra.max.y), pos2(rect.max.x, rb.min.y)) };
        out.push((path.clone(), *across, line, rect));
        path.push(false);
        collect_dividers(a, ra, path, out);
        path.pop();
        path.push(true);
        collect_dividers(b, rb, path, out);
        path.pop();
    }
}
