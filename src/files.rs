//! Turning file bytes into documents and documents back into bytes.

use crate::editor::{DocId, EditorDoc};
use crate::settings::Settings;
use carrot_core::encoding::{self, Decoded};
use carrot_core::{Encoding, Indent, SyntaxSet};
use std::path::PathBuf;
use std::sync::Arc;

/// A document for a file's bytes: decoded, its indentation detected, its language picked.
pub fn doc_from_bytes(id: DocId, path: Option<PathBuf>, bytes: &[u8], set: &Arc<SyntaxSet>, settings: &Settings) -> (EditorDoc, Decoded) {
    let decoded = encoding::decode(bytes);
    let mut ed = EditorDoc::new(id, &decoded.text, set.clone(), 0);
    ed.path = path;
    ed.encoding = decoded.encoding;
    ed.line_ending = decoded.line_ending;
    apply_indent(&mut ed, settings, &decoded.text);
    ed.doc.auto_pairs = settings.auto_pairs;
    ed.detect_syntax(set);
    if let Some(path) = &ed.path {
        ed.disk = crate::platform::stamp(path);
        ed.read_only = crate::platform::is_read_only(path);
    }
    (ed, decoded)
}

/// Re-reads a document's file in place, as one undo step, keeping the carets near where they were.
pub fn reload(ed: &mut EditorDoc, bytes: &[u8], forced: Option<Encoding>) -> Decoded {
    let decoded = match forced {
        Some(enc) => encoding::decode_as(bytes, enc),
        None => encoding::decode(bytes),
    };
    ed.doc.replace_all_text(&decoded.text);
    ed.doc.mark_saved();
    ed.encoding = decoded.encoding;
    ed.line_ending = decoded.line_ending;
    if let Some(path) = &ed.path {
        ed.disk = crate::platform::stamp(path);
    }
    ed.conflict_asked = false;
    decoded
}

/// The document's indentation: what the text uses when detection is on, else the settings'.
pub fn apply_indent(ed: &mut EditorDoc, settings: &Settings, text: &str) {
    let fallback = Indent { use_tabs: settings.use_tabs, width: settings.tab_width.clamp(1, 16) };
    ed.doc.indent = if settings.detect_indent {
        encoding::detect_indent(text).map_or(fallback, |i| Indent { width: if i.use_tabs { fallback.width } else { i.width }, ..i })
    } else {
        fallback
    };
}

/// The bytes to write for `ed`, after the save-time clean-ups the settings ask for. Returns them and how many chars
/// the encoding could not hold.
pub fn bytes_for_save(ed: &mut EditorDoc, settings: &Settings) -> (Vec<u8>, usize) {
    if settings.trim_on_save {
        ed.doc.trim_trailing_whitespace();
    }
    if settings.final_newline_on_save {
        let buffer = ed.doc.buffer();
        if buffer.len_bytes() > 0 && !buffer.line(buffer.len_lines() - 1).is_empty() {
            let end = buffer.end();
            let sels = ed.doc.selections().to_vec();
            let primary = ed.doc.primary_index();
            ed.doc.replace_ranges(vec![((end, end), "\n".to_owned())]);
            ed.doc.set_selections(sels, primary);
        }
    }
    encoding::encode(&ed.doc.text(), ed.encoding, ed.line_ending)
}

/// File dialog filters: all files, then one per language with its extensions.
pub fn open_filters(set: &SyntaxSet) -> Vec<(String, Vec<String>)> {
    let mut out = vec![("All files".to_owned(), vec!["*".to_owned()])];
    for (_, syntax) in set.iter() {
        let exts = syntax.extensions();
        if !exts.is_empty() {
            out.push((syntax.name.clone(), exts));
        }
    }
    out
}

/// Loads the user's own language definitions (`languages/*.json` in the settings folder) into `set`.
pub fn load_user_languages(set: &mut SyntaxSet) -> Vec<String> {
    let mut errors = Vec::new();
    let Some(dir) = crate::platform::languages_dir() else { return errors };
    let Ok(entries) = std::fs::read_dir(&dir) else { return errors };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    paths.sort();
    for path in paths {
        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|json| carrot_core::Syntax::from_json(&json)) {
            Ok(syntax) => set.add(syntax),
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    errors
}
