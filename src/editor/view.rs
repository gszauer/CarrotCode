//! One view of a document: the gutter, the text with its colours, selections and carets, the scroll bars, and the
//! mouse and keys that edit it. Text sits on a monospace grid (`layout.rs`), so a caret's place is arithmetic and the
//! view only lays out the rows it shows.

use super::layout::{LayoutCache, RowNav, cells_between, char_cells, is_zero_width};
use super::theme::EditorTheme;
use super::EditorDoc;
use carrot_core::text::{indent_len, is_word_char};
use carrot_core::{Motion, Pos, Selection, TokenKind};
use craft::ui::runtime::focus::{self as craft_focus, KeyUse};
use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, Color32, CornerRadius, Event, FontFamily, FontId, Id, Key, Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use std::cell::RefCell;

/// How views draw, from the settings.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewConfig {
    pub font_size: f32,
    pub family: FontFamily,
    pub line_numbers: bool,
    pub wrap: bool,
    pub show_whitespace: bool,
    pub show_eol: bool,
    pub indent_guides: bool,
    pub highlight_line: bool,
    pub highlight_occurrences: bool,
    pub match_brackets: bool,
    pub scroll_past_end: bool,
    pub caret_blink: bool,
    pub auto_indent: bool,
    /// The edge column marker, if any.
    pub ruler: Option<usize>,
    pub line_spacing: f32,
}

impl Default for ViewConfig {
    fn default() -> Self {
        ViewConfig {
            font_size: 14.0,
            family: FontFamily::Monospace,
            line_numbers: true,
            wrap: false,
            show_whitespace: false,
            show_eol: false,
            indent_guides: true,
            highlight_line: true,
            highlight_occurrences: true,
            match_brackets: true,
            scroll_past_end: false,
            caret_blink: true,
            auto_indent: true,
            ruler: None,
            line_spacing: 1.35,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reveal {
    /// Scroll just enough to show the caret.
    Caret,
    /// Put the caret in the middle of the view (a search result, Go To Line).
    Center,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragMode {
    Char,
    Word,
    Line,
    Column,
    Gutter,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    mode: DragMode,
    /// What the press selected first: the word, the line or the column anchor.
    anchor: (Pos, Pos),
}

/// The state of one view (one tab in one pane).
pub struct ViewState {
    pub doc: super::DocId,
    /// The scroll offset in points.
    pub scroll: [f64; 2],
    pub layout: LayoutCache,
    pub reveal: Option<Reveal>,
    drag: Option<Drag>,
    clicks: (f64, Pos2, u32),
    blink_epoch: f64,
    preedit: Option<String>,
    ime_generation: u64,
    was_focused: bool,
    /// The view had the keyboard and its window was in front in the last pass.
    was_shown_focused: bool,
    /// The text area's rows the last pass showed, for Page Up and Down.
    page_rows: usize,
    scroll_drag: Option<(usize, f32, f64)>,
}

static IME_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1 << 48);

impl ViewState {
    pub fn new(doc: super::DocId) -> Self {
        ViewState {
            doc,
            scroll: [0.0, 0.0],
            layout: LayoutCache::default(),
            reveal: None,
            drag: None,
            clicks: (0.0, Pos2::ZERO, 0),
            blink_epoch: 0.0,
            preedit: None,
            ime_generation: 0,
            was_focused: false,
            was_shown_focused: false,
            page_rows: 20,
            scroll_drag: None,
        }
    }

    pub fn id(tab: u64) -> Id {
        Id::unique(("carrot editor", tab))
    }
}

/// Text and whether it was copied as whole lines (no selection), which a paste then puts above the caret's line.
#[derive(Clone, Debug, Default)]
pub struct Clip {
    pub text: String,
    pub whole_lines: bool,
}

/// What a view needs from the app for one pass.
pub struct ViewInput<'a> {
    pub tab: u64,
    pub cfg: &'a ViewConfig,
    pub theme: &'a EditorTheme,
    /// Search results to show in this document, sorted.
    pub matches: &'a [(Pos, Pos)],
    /// Take the keyboard focus this pass.
    pub focus: bool,
    pub clip: &'a mut Clip,
    pub now: f64,
}

#[derive(Default)]
pub struct ViewOutput {
    /// The view was pressed: it becomes the active view.
    pub pressed: bool,
    pub focused: bool,
    /// A right click asked for the context menu here.
    pub context_menu: Option<Pos2>,
    /// Ctrl and the wheel or a pinch asked to zoom by this factor.
    pub zoom: f32,
    pub edited: bool,
    /// The view needs another frame soon (highlighting not finished, auto-scroll, blink).
    pub repaint_after: Option<f64>,
}

struct Metrics {
    font: FontId,
    char_w: f32,
    line_h: f32,
    baseline: f32,
}

fn metrics(ui: &Ui, cfg: &ViewConfig) -> Metrics {
    let font = FontId::new(cfg.font_size, cfg.family.clone());
    // The advance text layout really uses: a long run measured, not one glyph, so rounding cannot drift.
    let (char_w, row_h) = ui.ctx().fonts_mut(|f| {
        let galley = f.layout_no_wrap("M".repeat(100), font.clone(), Color32::WHITE);
        (galley.size().x / 100.0, f.row_height(&font))
    });
    let line_h = (row_h * cfg.line_spacing).round().max(row_h);
    Metrics { font, char_w: char_w.max(1.0), line_h, baseline: ((line_h - row_h) / 2.0).floor() }
}

const SCROLLBAR: f32 = 12.0;
/// How long the caret blinks after the last key or click.
const BLINK_SECONDS: f64 = 10.0;
const TEXT_PAD: f32 = 6.0;

/// Shows `view` of `ed` in `rect`.
pub fn show(ui: &mut Ui, rect: Rect, ed: &mut EditorDoc, view: &mut ViewState, mut input: ViewInput<'_>) -> ViewOutput {
    let mut out = ViewOutput::default();
    let cfg = input.cfg;
    let theme = input.theme;
    let m = metrics(ui, cfg);
    let id = ViewState::id(input.tab);
    ed.sync();

    // Geometry.
    let lines = ed.doc.len_lines();
    let digits = (lines.max(1) as f64).log10().floor() as usize + 1;
    let gutter_w = if cfg.line_numbers { (digits.max(3) as f32 + 2.0) * m.char_w } else { m.char_w };
    let gutter = Rect::from_min_max(rect.min, pos2((rect.min.x + gutter_w).min(rect.max.x), rect.max.y));
    let mut text = Rect::from_min_max(pos2(gutter.max.x, rect.min.y), rect.max);
    let vbar = Rect::from_min_max(pos2(text.max.x - SCROLLBAR, text.min.y), text.max);
    text.max.x -= SCROLLBAR;
    let wrap_cols = cfg.wrap.then(|| (((text.width() - TEXT_PAD * 2.0) / m.char_w).floor() as usize).max(16));
    let tab = ed.doc.indent.width.max(1);

    // Keep the layout in step with the text.
    if !view.layout.valid || view.layout.wrap != wrap_cols || view.layout.tab != tab {
        view.layout.rebuild(ed.doc.buffer(), wrap_cols, tab, ed.seq());
    } else if view.layout.seq != ed.seq() {
        match ed.changes_since(view.layout.seq) {
            Some(changes) => {
                let changes = changes.to_vec();
                view.layout.apply(ed.doc.buffer(), &changes);
            }
            None => view.layout.rebuild(ed.doc.buffer(), wrap_cols, tab, ed.seq()),
        }
        view.layout.seq = ed.seq();
    }
    let widest = view.layout.widest() as f32 * m.char_w + TEXT_PAD * 2.0 + m.char_w;
    let hbar_needed = !cfg.wrap && widest > text.width();
    let hbar = Rect::from_min_max(pos2(text.min.x, text.max.y - SCROLLBAR), pos2(text.max.x, text.max.y));
    if hbar_needed {
        text.max.y -= SCROLLBAR;
    }
    let visible_rows = ((text.height() / m.line_h).floor() as usize).max(1);
    view.page_rows = visible_rows.saturating_sub(1).max(1);

    // Interaction.
    let response = ui.interact(rect, id, Sense::click_and_drag());
    craft_focus::host_canvas(ui.ctx(), id, KeyUse::CODE);
    if input.focus && !response.has_focus() {
        response.request_focus();
    }
    // A window in the background shows no caret and asks for no frames.
    let window_focused = ui.input(|i| i.focused);
    let focused_view = response.has_focus();
    let focused = focused_view && window_focused;
    if focused_view {
        ui.memory_mut(|mem| {
            mem.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true })
        });
    }
    if focused_view && !view.was_focused {
        view.ime_generation = IME_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    if focused && !view.was_shown_focused {
        view.blink_epoch = input.now;
    }
    view.was_shown_focused = focused;
    view.was_focused = focused_view;
    out.focused = focused_view;

    let total_rows = view.layout.total_rows();
    let max_scroll_y = |rows: u64| -> f64 {
        let content = rows as f64 * m.line_h as f64;
        let extra = if cfg.scroll_past_end { (text.height() - m.line_h * 2.0).max(0.0) as f64 } else { 0.0 };
        (content + extra - text.height() as f64).max(0.0)
    };

    // The wheel, and Ctrl+wheel or a pinch to zoom.
    if response.hovered() || response.contains_pointer() {
        let (delta, zoom) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
        if zoom != 1.0 {
            out.zoom = zoom;
        } else if delta != Vec2::ZERO {
            view.scroll[1] -= delta.y as f64;
            if !cfg.wrap {
                view.scroll[0] -= delta.x as f64;
            }
        }
    }

    // Scroll bars take their presses before the text.
    let pointer = ui.input(|i| i.pointer.clone());
    let mut bar_press = false;
    if let Some(p) = pointer.interact_pos() {
        if pointer.primary_pressed() && (vbar.contains(p) || (hbar_needed && hbar.contains(p))) && ui.ctx().layer_id_at(p) == Some(ui.layer_id()) {
            let axis = if vbar.contains(p) { 1 } else { 0 };
            view.scroll_drag = Some((axis, if axis == 1 { p.y } else { p.x }, view.scroll[axis]));
            bar_press = true;
            out.pressed = true;
        }
    }
    if let Some((axis, from, start)) = view.scroll_drag {
        if pointer.primary_down() {
            if let Some(p) = pointer.interact_pos() {
                let (track, content, visible) = if axis == 1 {
                    (vbar.height() as f64, max_scroll_y(total_rows) + text.height() as f64, text.height() as f64)
                } else {
                    (hbar.width() as f64, widest as f64, text.width() as f64)
                };
                let thumb = (visible / content * track).max(24.0).min(track);
                let per_px = (content - visible) / (track - thumb).max(1.0);
                let moved = (if axis == 1 { p.y } else { p.x } - from) as f64;
                view.scroll[axis] = start + moved * per_px;
            }
        } else {
            view.scroll_drag = None;
        }
    }

    // The pointer in the text.
    let origin = |scroll: [f64; 2]| pos2(text.min.x + TEXT_PAD - scroll[0] as f32, text.min.y - scroll[1] as f32);
    let pos_at = |view: &mut ViewState, ed: &EditorDoc, p: Pos2| -> Pos {
        let o = origin(view.scroll);
        let y = (p.y - o.y) as f64;
        if y < 0.0 {
            return Pos::new(0, 0);
        }
        let row = (y / m.line_h as f64).floor() as u64;
        let total = view.layout.total_rows();
        if row >= total {
            return ed.doc.buffer().end();
        }
        let (line, k) = view.layout.line_at_row(row);
        let x = (p.x - o.x) / m.char_w;
        Pos::new(line, view.layout.col_at(ed.doc.line(line), k, x.max(0.0)))
    };

    if !bar_press && response.is_pointer_button_down_on() && pointer.primary_pressed() {
        if let Some(p) = pointer.interact_pos() {
            out.pressed = true;
            response.request_focus();
            view.blink_epoch = input.now;
            let mods = ui.input(|i| i.modifiers);
            let (last_t, last_p, count) = view.clicks;
            let count = if input.now - last_t < 0.45 && last_p.distance(p) < 6.0 { count % 3 + 1 } else { 1 };
            view.clicks = (input.now, p, count);
            let at = pos_at(view, ed, p);
            let in_gutter = gutter.contains(p);
            let add = if ui.ctx().os() == egui::os::OperatingSystem::Mac { mods.mac_cmd } else { mods.ctrl };
            ed.doc.seal_undo();
            if in_gutter {
                let (a, b) = ed.doc.line_range(at.line);
                if mods.shift {
                    let anchor = ed.doc.primary().anchor;
                    ed.doc.set_selection(anchor.min(a), if at.line >= anchor.line { b } else { a });
                } else {
                    ed.doc.set_selection(a, b);
                }
                view.drag = Some(Drag { mode: DragMode::Gutter, anchor: (a, b) });
            } else if mods.alt && !add {
                let anchor = if mods.shift { ed.doc.primary().anchor } else { at };
                ed.doc.select_columns(anchor, at);
                view.drag = Some(Drag { mode: DragMode::Column, anchor: (anchor, anchor) });
            } else if mods.shift {
                ed.doc.extend_primary(at);
                view.drag = Some(Drag { mode: DragMode::Char, anchor: (ed.doc.primary().anchor, ed.doc.primary().anchor) });
            } else if add && count == 1 {
                ed.doc.toggle_cursor(at);
                view.drag = Some(Drag { mode: DragMode::Char, anchor: (at, at) });
            } else {
                let (mode, (a, b)) = match count {
                    2 => (DragMode::Word, ed.doc.word_range_at(at)),
                    3 => (DragMode::Line, ed.doc.line_range(at.line)),
                    _ => (DragMode::Char, (at, at)),
                };
                if add {
                    ed.doc.add_selection(Selection::new(a, b));
                } else {
                    ed.doc.set_selection(a, b);
                }
                view.drag = Some(Drag { mode, anchor: (a, b) });
            }
        }
    }
    if let Some(drag) = view.drag {
        if pointer.primary_down() {
            if let Some(p) = pointer.interact_pos() {
                // Past the text's edge, scroll toward the pointer.
                let mut auto = Vec2::ZERO;
                if p.y < text.min.y {
                    auto.y = p.y - text.min.y;
                } else if p.y > text.max.y {
                    auto.y = p.y - text.max.y;
                }
                if !cfg.wrap && drag.mode != DragMode::Gutter {
                    if p.x < text.min.x {
                        auto.x = p.x - text.min.x;
                    } else if p.x > text.max.x {
                        auto.x = p.x - text.max.x;
                    }
                }
                if auto != Vec2::ZERO {
                    view.scroll[0] += (auto.x * 0.5) as f64;
                    view.scroll[1] += (auto.y * 0.5) as f64;
                    out.repaint_after = Some(0.016);
                }
                let at = pos_at(view, ed, p);
                let (a, b) = drag.anchor;
                let primary = ed.doc.primary_index();
                let mut sels = ed.doc.selections().to_vec();
                match drag.mode {
                    DragMode::Char => {
                        sels[primary].head = at;
                        sels[primary].goal = None;
                        ed.doc.set_selections(sels, primary);
                    }
                    DragMode::Word | DragMode::Line | DragMode::Gutter => {
                        let (wa, wb) = if drag.mode == DragMode::Word { ed.doc.word_range_at(at) } else { ed.doc.line_range(at.line) };
                        let sel = if wa < a { Selection::new(b, wa) } else { Selection::new(a, wb.max(b)) };
                        sels[primary] = sel;
                        ed.doc.set_selections(sels, primary);
                    }
                    DragMode::Column => ed.doc.select_columns(a, at),
                }
            }
        } else {
            view.drag = None;
        }
    }
    if response.secondary_clicked() {
        if let Some(p) = pointer.interact_pos() {
            out.pressed = true;
            response.request_focus();
            // A right click outside the selection moves the caret there first.
            let at = pos_at(view, ed, p);
            if !ed.doc.selections().iter().any(|s| s.contains(at)) {
                ed.doc.set_cursor(at);
            }
            out.context_menu = Some(p);
        }
    }

    // Keys.
    if focused_view {
        let events = ui.input(|i| i.events.clone());
        let before = ed.doc.revision();
        let moved = handle_keys(ui, ed, view, &mut input, &events);
        if moved || ed.doc.revision() != before {
            view.blink_epoch = input.now;
            view.reveal.get_or_insert(Reveal::Caret);
        }
        if ed.doc.revision() != before {
            out.edited = true;
            ed.sync();
            if view.layout.seq != ed.seq() {
                if let Some(changes) = ed.changes_since(view.layout.seq) {
                    let changes = changes.to_vec();
                    view.layout.apply(ed.doc.buffer(), &changes);
                    view.layout.seq = ed.seq();
                } else {
                    view.layout.rebuild(ed.doc.buffer(), wrap_cols, tab, ed.seq());
                }
            }
        }
    }

    // Reveal the caret.
    let total_rows = view.layout.total_rows();
    if let Some(reveal) = view.reveal.take() {
        let head = ed.doc.primary().head;
        let (k, x) = view.layout.place(ed.doc.buffer(), head);
        let row = view.layout.row_of_line(head.line) + k as u64;
        let y = row as f64 * m.line_h as f64;
        let h = text.height() as f64;
        let lh = m.line_h as f64;
        match reveal {
            Reveal::Center => view.scroll[1] = y - h / 2.0 + lh / 2.0,
            Reveal::Caret => {
                let margin = (lh * 2.0).min(h / 3.0);
                if y < view.scroll[1] + margin {
                    view.scroll[1] = y - margin;
                } else if y + lh > view.scroll[1] + h - margin {
                    view.scroll[1] = y + lh - h + margin;
                }
            }
        }
        if !cfg.wrap {
            let cx = x as f64 * m.char_w as f64;
            let w = (text.width() - TEXT_PAD * 2.0) as f64;
            let margin = (m.char_w * 4.0) as f64;
            if cx < view.scroll[0] + margin {
                view.scroll[0] = (cx - margin).max(0.0);
            } else if cx > view.scroll[0] + w - margin {
                view.scroll[0] = cx - w + margin;
            }
        }
    }
    view.scroll[1] = view.scroll[1].clamp(0.0, max_scroll_y(total_rows));
    view.scroll[0] = if cfg.wrap { 0.0 } else { view.scroll[0].clamp(0.0, (widest - text.width()).max(0.0) as f64) };

    // Highlight what the view shows.
    let first_row = (view.scroll[1] / m.line_h as f64).floor() as u64;
    let last_row = first_row + visible_rows as u64 + 1;
    let (last_line, _) = view.layout.line_at_row(last_row.min(total_rows.saturating_sub(1)));
    if !ed.highlighter.update(ed.doc.buffer(), last_line, 256 * 1024) {
        out.repaint_after = Some(0.0);
    }

    paint(ui, rect, gutter, text, ed, view, &input, &m, first_row, last_row, focused);

    // Scroll bars.
    let painter = ui.painter_at(rect);
    let hover = pointer.hover_pos();
    let bar = |r: Rect, offset: f64, content: f64, visible: f64, vertical: bool, active: bool| {
        if content <= visible + 0.5 {
            return;
        }
        let track = if vertical { r.height() } else { r.width() } as f64;
        let thumb = (visible / content * track).max(24.0).min(track);
        let start = offset / (content - visible).max(1.0) * (track - thumb);
        let thumb_rect = if vertical {
            Rect::from_min_size(pos2(r.min.x + 3.0, r.min.y + start as f32), vec2(r.width() - 6.0, thumb as f32))
        } else {
            Rect::from_min_size(pos2(r.min.x + start as f32, r.min.y + 3.0), vec2(thumb as f32, r.height() - 6.0))
        };
        let hot = active || hover.is_some_and(|h| r.contains(h));
        painter.rect_filled(thumb_rect, CornerRadius::same(3), if hot { theme.scrollbar_hover } else { theme.scrollbar });
    };
    painter.rect_filled(vbar, 0.0, theme.background);
    bar(vbar, view.scroll[1], max_scroll_y(total_rows) + text.height() as f64, text.height() as f64, true, view.scroll_drag.is_some_and(|d| d.0 == 1));
    // Search results in the bar, as Notepad++'s change and find markers.
    if !input.matches.is_empty() && total_rows > 0 {
        let content_rows = (max_scroll_y(total_rows) + text.height() as f64) / m.line_h as f64;
        let mut last_y = f32::NEG_INFINITY;
        for (a, _) in input.matches.iter().take(20_000) {
            let row = view.layout.row_of_line(a.line) as f64;
            let y = vbar.min.y + (row / content_rows * vbar.height() as f64) as f32;
            if y - last_y >= 2.0 {
                painter.rect_filled(Rect::from_min_size(pos2(vbar.max.x - 4.0, y), vec2(3.0, 2.0)), 0.0, theme.find_match_border);
                last_y = y;
            }
        }
    }
    if hbar_needed {
        painter.rect_filled(hbar, 0.0, theme.background);
        bar(hbar, view.scroll[0], widest as f64, text.width() as f64, false, view.scroll_drag.is_some_and(|d| d.0 == 0));
    }


    // The input method: where the caret is, so its window opens beside the text.
    if focused {
        let head = ed.doc.primary().head;
        let (k, x) = view.layout.place(ed.doc.buffer(), head);
        let row = view.layout.row_of_line(head.line) + k as u64;
        let o = origin(view.scroll);
        let caret = Rect::from_min_size(pos2(o.x + x as f32 * m.char_w, o.y + row as f32 * m.line_h), vec2(2.0, m.line_h));
        let generation = view.ime_generation;
        ui.ctx().output_mut(|o| o.ime = Some(egui::output::IMEOutput::new(id, generation, egui::IMEPurpose::Normal, text, caret)));
        // The caret blinks for a while after the last key or click, then stays lit, so an idle editor draws nothing.
        let t = input.now - view.blink_epoch;
        if cfg.caret_blink && focused && t < BLINK_SECONDS {
            let next = (0.5 - (t % 0.5)).min(BLINK_SECONDS - t);
            out.repaint_after = Some(out.repaint_after.map_or(next, |r| r.min(next)));
        }
    }
    out
}

fn is_mac(ui: &Ui) -> bool {
    ui.ctx().os() == egui::os::OperatingSystem::Mac
}

/// Runs the keys and text of this pass on the document. Returns whether a caret moved without an edit.
fn handle_keys(ui: &Ui, ed: &mut EditorDoc, view: &mut ViewState, input: &mut ViewInput<'_>, events: &[Event]) -> bool {
    let cfg = input.cfg;
    let mac = is_mac(ui);
    let mut moved = false;
    let read_only = ed.read_only;
    ed.doc.set_time(input.now);
    for event in events {
        match event {
            Event::Text(t) => {
                if read_only || t.chars().all(char::is_control) {
                    continue;
                }
                ed.doc.insert_text(t);
            }
            Event::Ime(egui::ImeEvent::Commit(t)) => {
                view.preedit = None;
                if !read_only && !t.is_empty() {
                    ed.doc.insert_text(t);
                }
            }
            Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                view.preedit = (!text.is_empty()).then(|| text.clone());
            }
            Event::Copy => {
                copy(ed, input.clip, ui.ctx(), false);
            }
            Event::Cut => {
                if !read_only {
                    copy(ed, input.clip, ui.ctx(), true);
                }
            }
            Event::Paste(text) => {
                if !read_only {
                    let whole = input.clip.whole_lines && input.clip.text.replace("\r\n", "\n") == text.replace("\r\n", "\n");
                    ed.doc.paste(text, whole);
                }
            }
            Event::Key { key, pressed: true, modifiers, .. } => {
                moved |= key_action(ed, view, *key, *modifiers, mac, cfg, read_only);
            }
            _ => {}
        }
    }
    moved
}

/// Copies the selections, or the caret lines when nothing is selected; with `cut`, removes them.
pub fn copy(ed: &mut EditorDoc, clip: &mut Clip, ctx: &egui::Context, cut: bool) {
    let doc = &mut ed.doc;
    let whole = !doc.has_selection();
    let text = if whole {
        let mut lines: Vec<usize> = doc.selections().iter().map(|s| s.head.line).collect();
        lines.dedup();
        lines.iter().map(|l| format!("{}\n", doc.line(*l))).collect::<String>()
    } else {
        doc.selected_texts().into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")
    };
    clip.text = text.clone();
    clip.whole_lines = whole;
    ctx.copy_text(text);
    if cut {
        if whole {
            doc.delete_lines();
        } else {
            doc.backspace(false);
        }
    }
}

fn key_action(ed: &mut EditorDoc, view: &mut ViewState, key: Key, m: Modifiers, mac: bool, cfg: &ViewConfig, read_only: bool) -> bool {
    let doc = &mut ed.doc;
    let shift = m.shift;
    let word = if mac { m.alt } else { m.ctrl };
    let line_cmd = mac && m.mac_cmd;
    let edit = !read_only;
    let page = view.page_rows as isize;
    // Chords the app's commands own (Move Line, Add Caret Above/Below, tab switching) reach the text area too; they
    // are the command's, not a caret move here.
    let owned = match key {
        Key::ArrowUp | Key::ArrowDown => (m.ctrl && m.shift && !m.alt) || (m.command && m.alt),
        Key::Tab => m.ctrl,
        Key::PageUp | Key::PageDown => m.command,
        _ => false,
    };
    if owned {
        return false;
    }
    let nav = RowNav { layout: RefCell::new(&mut view.layout) };
    match key {
        Key::ArrowLeft | Key::ArrowRight => {
            let left = key == Key::ArrowLeft;
            let motion = if line_cmd {
                if left { Motion::Home } else { Motion::End }
            } else if word {
                if left { Motion::WordLeft } else { Motion::WordRight }
            } else if left {
                Motion::Left
            } else {
                Motion::Right
            };
            doc.move_cursors(motion, shift);
            true
        }
        Key::ArrowUp | Key::ArrowDown => {
            let up = key == Key::ArrowUp;
            if line_cmd {
                doc.move_cursors(if up { Motion::DocStart } else { Motion::DocEnd }, shift);
            } else if !mac && m.ctrl && !shift {
                // Ctrl+Up and Down scroll by a line, as in Notepad++.
                drop(nav);
                view.scroll[1] += if up { -1.0 } else { 1.0 } * (cfg.font_size * cfg.line_spacing) as f64;
                return false;
            } else if m.alt && !mac && !m.ctrl {
                if edit {
                    doc.move_lines(up);
                }
            } else {
                doc.move_vertical(&nav, if up { -1 } else { 1 }, shift);
            }
            true
        }
        Key::Home | Key::End => {
            let home = key == Key::Home;
            let motion = if m.command { if home { Motion::DocStart } else { Motion::DocEnd } } else if home { Motion::Home } else { Motion::End };
            doc.move_cursors(motion, shift);
            true
        }
        Key::PageUp | Key::PageDown => {
            let up = key == Key::PageUp;
            doc.move_vertical(&nav, if up { -page } else { page }, shift);
            drop(nav);
            view.scroll[1] += (if up { -page } else { page }) as f64 * (cfg.font_size * cfg.line_spacing) as f64;
            true
        }
        Key::Backspace if edit => {
            if line_cmd {
                doc.delete_to_line_edge(false);
            } else {
                doc.backspace(word);
            }
            false
        }
        Key::Delete if edit => {
            if line_cmd {
                doc.delete_to_line_edge(true);
            } else {
                doc.delete_forward(word);
            }
            false
        }
        Key::Enter if edit && !m.command => {
            doc.newline(cfg.auto_indent);
            false
        }
        Key::Tab if edit && !m.command && !m.alt => {
            doc.indent(shift);
            false
        }
        Key::Escape => {
            doc.collapse();
            true
        }
        Key::Insert if !m.any() => {
            doc.overwrite = !doc.overwrite;
            true
        }
        Key::Z if m.command && edit => {
            if shift { doc.redo() } else { doc.undo() };
            true
        }
        Key::Y if m.command && !mac && edit => {
            doc.redo();
            true
        }
        Key::A if m.command => {
            doc.select_all();
            true
        }
        // The Control keys of Mac text fields.
        Key::A if mac && m.ctrl => {
            doc.move_cursors(Motion::LineStart, shift);
            true
        }
        Key::E if mac && m.ctrl => {
            doc.move_cursors(Motion::End, shift);
            true
        }
        Key::K if mac && m.ctrl && edit => {
            doc.delete_to_line_edge(true);
            false
        }
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn paint(
    ui: &Ui,
    rect: Rect,
    gutter: Rect,
    text: Rect,
    ed: &mut EditorDoc,
    view: &mut ViewState,
    input: &ViewInput<'_>,
    m: &Metrics,
    first_row: u64,
    last_row: u64,
    focused: bool,
) {
    let cfg = input.cfg;
    let theme = input.theme;
    let painter = ui.painter_at(rect);
    painter.rect_filled(text, 0.0, theme.background);
    painter.rect_filled(gutter, 0.0, theme.gutter);
    let text_painter = ui.painter_at(text);
    let gutter_painter = ui.painter_at(gutter);
    let o = pos2(text.min.x + TEXT_PAD - view.scroll[0] as f32, text.min.y - view.scroll[1] as f32);
    let total_rows = view.layout.total_rows();
    let doc = &ed.doc;
    let buffer = doc.buffer();
    let sels = doc.selections();
    let primary = doc.primary();
    let tab = view.layout.tab;
    let cw = m.char_w;
    let lh = m.line_h;

    // The edge column.
    if let Some(col) = cfg.ruler {
        let x = o.x + col as f32 * cw;
        text_painter.line_segment([pos2(x, text.min.y), pos2(x, text.max.y)], Stroke::new(1.0, theme.ruler));
    }

    // The word under the caret, to mark its other occurrences in view.
    let occurrence: Option<String> = if cfg.highlight_occurrences && sels.len() == 1 {
        if primary.is_empty() {
            let (a, b) = doc.word_range_at(primary.head);
            let w = buffer.slice(a..b);
            (w.chars().count() >= 2 && w.chars().all(is_word_char)).then_some(w)
        } else if primary.start().line == primary.end().line {
            let w = buffer.slice(primary.start()..primary.end());
            (w.chars().count() >= 2 && w.trim().len() == w.len() && w.chars().all(is_word_char)).then_some(w)
        } else {
            None
        }
    } else {
        None
    };

    // The bracket pair around the caret.
    let brackets = if cfg.match_brackets && primary.is_empty() {
        let hl = &ed.highlighter;
        let skip = |p: Pos| matches!(hl.kind_at(buffer, p), Some(TokenKind::String | TokenKind::Comment));
        doc.matching_bracket(primary.head, &skip)
    } else {
        None
    };

    let mut row = first_row;
    let since = input.now - view.blink_epoch;
    let caret_on = !cfg.caret_blink || since >= BLINK_SECONDS || (since % 1.0) < 0.5;
    let mut row_y = o.y + row as f32 * lh;
    let first_sel = |line: usize| sels.partition_point(|s| s.end().line < line);
    let first_match = |list: &[(Pos, Pos)], line: usize| list.partition_point(|(_, b)| b.line < line);
    while row < last_row && row < total_rows {
        let (line_no, k0) = view.layout.line_at_row(row);
        let line = buffer.line(line_no);
        let ranges = view.layout.row_ranges(line);
        let tokens = ed.highlighter.tokens(line_no, line);
        let on_caret_line = sels.iter().any(|s| s.head.line == line_no);
        let line_top = row_y - k0 as f32 * lh;
        let indent_cells = cells_between(line, 0, indent_len(line), 0, tab);
        for (k, &(s, e)) in ranges.iter().enumerate().skip(k0) {
            if row >= last_row {
                break;
            }
            let y = line_top + k as f32 * lh;
            let row_rect = Rect::from_min_size(pos2(text.min.x, y), vec2(text.width(), lh));
            if cfg.highlight_line && on_caret_line && primary.is_empty() && sels.len() == 1 {
                text_painter.rect_filled(row_rect, 0.0, theme.current_line);
            }
            let x_of = |col: usize| o.x + cells_between(line, s, col.clamp(s, e), 0, tab) as f32 * cw;
            let span_rect = |a: usize, b: usize| Rect::from_min_max(pos2(x_of(a), y), pos2(x_of(b), y + lh));

            // Find results.
            for &(a, b) in &input.matches[first_match(input.matches, line_no)..] {
                if a.line > line_no {
                    break;
                }
                let from = if a.line < line_no { s } else { a.col.max(s) };
                let to = if b.line > line_no { e } else { b.col.min(e) };
                if (a.line == line_no && a.col > e) || (b.line == line_no && b.col < s) || from > to {
                    continue;
                }
                let r = span_rect(from, to);
                text_painter.rect_filled(r, CornerRadius::same(2), theme.find_match);
                text_painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.0, theme.find_match_border), StrokeKind::Inside);
            }

            // Selections.
            let sel_fill = if focused { theme.selection } else { theme.selection_inactive };
            for sel in &sels[first_sel(line_no)..] {
                let (a, b) = sel.range();
                if a.line > line_no {
                    break;
                }
                if sel.is_empty() || b.line < line_no {
                    continue;
                }
                let from = if a.line < line_no { s } else { a.col };
                let to = if b.line > line_no { line.len() } else { b.col };
                if to < s || from > e || (from == e && e != line.len()) {
                    continue;
                }
                let mut r = span_rect(from.max(s), to.min(e));
                // The line break is selected: show a sliver past the end.
                if b.line > line_no && k + 1 == ranges.len() {
                    r.max.x += cw * 0.6;
                }
                text_painter.rect_filled(r, 0.0, sel_fill);
            }

            // Other occurrences of the word under the caret.
            if let Some(w) = &occurrence {
                let row_text = &line[s..e];
                let mut from = 0;
                while let Some(i) = row_text[from..].find(w.as_str()) {
                    let a = s + from + i;
                    let b = a + w.len();
                    from += i + w.len().max(1);
                    let before_ok = line[..a].chars().next_back().is_none_or(|c| !is_word_char(c));
                    let after_ok = line[b..].chars().next().is_none_or(|c| !is_word_char(c));
                    let is_self = Pos::new(line_no, a) <= primary.head && primary.head <= Pos::new(line_no, b);
                    if before_ok && after_ok && !is_self {
                        text_painter.rect_filled(span_rect(a, b), CornerRadius::same(2), theme.occurrence);
                    }
                }
            }

            // Bracket pair.
            if let Some((p, q)) = brackets {
                for b in [p, q] {
                    if b.line == line_no && b.col >= s && b.col < e.max(s + 1) {
                        let r = span_rect(b.col, buffer.next_char(b).col.max(b.col + 1).min(line.len()));
                        text_painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.0, theme.text.gamma_multiply(0.6)), StrokeKind::Inside);
                        text_painter.rect_filled(r, CornerRadius::same(2), theme.bracket);
                    }
                }
            }

            // Indent guides, in the leading whitespace of the line's first row.
            if cfg.indent_guides && k == 0 {
                let guide_cells = if line.trim().is_empty() { blank_line_indent(buffer, line_no, tab) } else { indent_cells };
                let mut c = tab;
                while c < guide_cells + 1 && c <= guide_cells {
                    let x = (o.x + (c - tab) as f32 * cw).round() + 0.5;
                    text_painter.line_segment([pos2(x, y), pos2(x, y + lh)], Stroke::new(1.0, theme.indent_guide));
                    c += tab;
                }
            }

            // The text.
            paint_row(&text_painter, line, s, e, tokens, o.x, y + m.baseline, m, theme, cfg, tab);
            if cfg.show_eol && k + 1 == ranges.len() && line_no + 1 < buffer.len_lines() {
                let x = x_of(e) + cw * 0.15;
                text_painter.text(pos2(x, y + m.baseline), Align2::LEFT_TOP, ed_eol_mark(ed), FontId::new(m.font.size * 0.62, FontFamily::Proportional), theme.whitespace);
            }

            // Carets.
            if focused && caret_on {
                for sel in &sels[first_sel(line_no)..] {
                    let h = sel.head;
                    if h.line > line_no {
                        break;
                    }
                    let in_row = h.line == line_no && h.col >= s && (h.col < e || (h.col == e && k + 1 == ranges.len()));
                    if !in_row {
                        continue;
                    }
                    let x = x_of(h.col);
                    let r = if doc.overwrite && sel.is_empty() {
                        let w = buffer.char_at(h).filter(|c| *c != '\n').map_or(1, char_cells).max(1) as f32 * cw;
                        Rect::from_min_size(pos2(x, y + lh - 2.0), vec2(w, 2.0))
                    } else {
                        Rect::from_min_size(pos2(x.round() - 1.0, y + 1.0), vec2(2.0, lh - 2.0))
                    };
                    text_painter.rect_filled(r, 0.0, theme.caret);
                }
            }
            // The text an input method is composing, over the caret.
            if focused && let Some(pre) = &view.preedit && primary.head.line == line_no && primary.head.col >= s && primary.head.col <= e {
                let x = x_of(primary.head.col);
                let galley = ui.ctx().fonts_mut(|f| f.layout_no_wrap(pre.clone(), m.font.clone(), theme.text));
                let r = Rect::from_min_size(pos2(x, y), vec2(galley.size().x, lh));
                text_painter.rect_filled(r, 0.0, theme.background);
                text_painter.galley(pos2(x, y + m.baseline), galley, theme.text);
                text_painter.line_segment([pos2(r.min.x, r.max.y - 1.0), pos2(r.max.x, r.max.y - 1.0)], Stroke::new(1.0, theme.text));
            }

            // The line number, on the line's first row.
            if k == 0 && cfg.line_numbers {
                let color = if on_caret_line { theme.line_number_active } else { theme.line_number };
                gutter_painter.text(pos2(gutter.max.x - cw, y + m.baseline), Align2::RIGHT_TOP, (line_no + 1).to_string(), m.font.clone(), color);
            } else if k > 0 && cfg.line_numbers {
                gutter_painter.text(pos2(gutter.max.x - cw, y + m.baseline), Align2::RIGHT_TOP, "·", m.font.clone(), theme.line_number.gamma_multiply(0.5));
            }
            row += 1;
        }
        row_y = o.y + row as f32 * lh;
    }
    // The divider between the gutter and the text.
    painter.line_segment([pos2(gutter.max.x - 0.5, rect.min.y), pos2(gutter.max.x - 0.5, rect.max.y)], Stroke::new(1.0, theme.indent_guide));
}

fn ed_eol_mark(ed: &EditorDoc) -> &'static str {
    match ed.line_ending {
        carrot_core::LineEnding::CrLf => "CRLF",
        carrot_core::LineEnding::Lf => "LF",
        carrot_core::LineEnding::Cr => "CR",
    }
}

/// The indent guides a blank line shows: those of the lines around it.
fn blank_line_indent(buffer: &carrot_core::Buffer, line: usize, tab: usize) -> usize {
    let indent_of = |l: usize| {
        let t = buffer.line(l);
        (!t.trim().is_empty()).then(|| cells_between(t, 0, indent_len(t), 0, tab))
    };
    let above = (0..line).rev().take(200).find_map(indent_of).unwrap_or(0);
    let below = (line + 1..buffer.len_lines()).take(200).find_map(indent_of).unwrap_or(0);
    above.min(below)
}

/// Draws bytes `s..e` of `line` with its tokens' colours. ASCII runs go out as one galley each, aligned to the grid
/// by the monospace font; any other char is drawn on its own at its cells, so a fallback font's widths cannot shift
/// the text after it.
#[allow(clippy::too_many_arguments)]
fn paint_row(
    painter: &egui::Painter,
    line: &str,
    s: usize,
    e: usize,
    tokens: Option<&[carrot_core::Token]>,
    x0: f32,
    y: f32,
    m: &Metrics,
    theme: &EditorTheme,
    cfg: &ViewConfig,
    tab: usize,
) {
    let clip = painter.clip_rect();
    let cw = m.char_w;
    // The cell where the visible part starts, to skip what is scrolled out on the left.
    let mut job = LayoutJob::default();
    let mut job_x: Option<f32> = None;
    let mut x = 0usize;
    let color_at = |i: usize| -> Color32 {
        match tokens {
            Some(ts) => {
                let i = i as u32;
                let at = ts.partition_point(|t| t.end <= i);
                ts.get(at).filter(|t| t.start <= i).map_or(theme.text, |t| theme.token(t.kind))
            }
            None => theme.text,
        }
    };
    let flush = |job: &mut LayoutJob, job_x: &mut Option<f32>| {
        if let Some(jx) = job_x.take() {
            if !job.text.is_empty() {
                let j = std::mem::take(job);
                let galley = painter.ctx().fonts_mut(|f| f.layout_job(j));
                painter.galley(pos2(jx, y), galley, theme.text);
            }
        }
        *job = LayoutJob::default();
    };
    let mut iter = line[s..e].char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        let at = s + i;
        let cell_x = x0 + x as f32 * cw;
        let w = if c == '\t' { (x / tab + 1) * tab - x } else { char_cells(c) };
        let visible = cell_x + w as f32 * cw >= clip.min.x - cw && cell_x <= clip.max.x + cw;
        if c == '\t' {
            flush(&mut job, &mut job_x);
            if cfg.show_whitespace && visible {
                let mid = y + m.font.size * 0.55;
                let x1 = cell_x + cw * 0.2;
                let x2 = cell_x + w as f32 * cw - cw * 0.25;
                let stroke = Stroke::new(1.0, theme.whitespace);
                painter.line_segment([pos2(x1, mid), pos2(x2, mid)], stroke);
                painter.line_segment([pos2(x2 - cw * 0.3, mid - cw * 0.3), pos2(x2, mid)], stroke);
                painter.line_segment([pos2(x2 - cw * 0.3, mid + cw * 0.3), pos2(x2, mid)], stroke);
            }
            x += w;
            continue;
        }
        if c == ' ' {
            if cfg.show_whitespace && visible {
                painter.circle_filled(pos2(cell_x + cw / 2.0, y + m.font.size * 0.55), (cw * 0.09).max(1.0), theme.whitespace);
            }
            if job_x.is_some() {
                job.append(" ", 0.0, TextFormat::simple(m.font.clone(), Color32::TRANSPARENT));
            }
            x += 1;
            continue;
        }
        if c.is_ascii() && !c.is_ascii_control() {
            if !visible && job_x.is_none() {
                x += 1;
                continue;
            }
            if job_x.is_none() {
                job_x = Some(cell_x);
            }
            // Gather the run of this colour.
            let color = color_at(at);
            let mut run = String::new();
            run.push(c);
            x += 1;
            while let Some(&(j, d)) = iter.peek() {
                if !d.is_ascii() || d.is_ascii_control() || d == ' ' || color_at(s + j) != color {
                    break;
                }
                run.push(d);
                x += 1;
                iter.next();
            }
            job.append(&run, 0.0, TextFormat::simple(m.font.clone(), color));
            if x0 + x as f32 * cw > clip.max.x + cw {
                break;
            }
            continue;
        }
        // Anything else: its own cluster (with the marks that combine with it), at its cells.
        flush(&mut job, &mut job_x);
        let mut cluster = String::new();
        if c.is_control() {
            cluster.push(char::from_u32(0x2400 + c as u32).filter(|_| (c as u32) < 0x20).unwrap_or('\u{2421}'));
        } else {
            cluster.push(c);
        }
        while let Some(&(_, d)) = iter.peek() {
            if !is_zero_width(d) {
                break;
            }
            cluster.push(d);
            iter.next();
        }
        if w == 0 {
            // A mark with nothing to combine with in this run: over the cell before it.
            let galley = painter.ctx().fonts_mut(|f| f.layout_no_wrap(cluster, m.font.clone(), color_at(at)));
            painter.galley(pos2(cell_x - cw, y), galley, color_at(at));
            continue;
        }
        if visible {
            let color = if c.is_control() { theme.whitespace } else { color_at(at) };
            let galley = painter.ctx().fonts_mut(|f| f.layout_no_wrap(cluster, m.font.clone(), color));
            let gw = galley.size().x;
            let cells_w = w.max(1) as f32 * cw;
            // A glyph wider than its cells is squeezed into them by centring; it may overlap its neighbours a little.
            let gx = cell_x + ((cells_w - gw) / 2.0).max(if gw > cells_w { (cells_w - gw) / 2.0 } else { 0.0 });
            painter.galley(pos2(gx, y), galley, color);
        }
        x += w;
    }
    flush(&mut job, &mut job_x);
}

