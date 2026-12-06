//! What differs between the desktop and the browser: files and their dialogs, where settings live, the clipboard,
//! and showing a file in the system's file manager.

use crate::editor::DiskStamp;
use std::path::{Path, PathBuf};

/// The Open command's shortcut, for the browser to catch itself (see `set_open_shortcut`): the key's
/// `KeyboardEvent.code` and its modifiers, `cmd` being ⌘ on a Mac and Ctrl elsewhere.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub struct OpenKey {
    pub code: &'static str,
    pub cmd: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub mac: bool,
}

/// A file the user opened: its name, its path on the desktop, and its bytes.
pub struct OpenedFile {
    pub name: String,
    pub path: Option<PathBuf>,
    pub bytes: Vec<u8>,
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use super::*;

    /// Where settings and the session live: `CARROT_CONFIG_DIR` when set (a test run that must not touch the user's
    /// own), else the platform's app config folder.
    fn store_dir() -> Option<PathBuf> {
        if let Some(dir) = std::env::var_os("CARROT_CONFIG_DIR") {
            return Some(PathBuf::from(dir));
        }
        directories::ProjectDirs::from("com", "gabormakesgames", "CarrotCode").map(|d| d.config_dir().to_path_buf())
    }

    pub fn load_store(key: &str) -> Option<String> {
        std::fs::read_to_string(store_dir()?.join(format!("{key}.json"))).ok()
    }

    pub fn save_store(key: &str, value: &str) {
        let Some(dir) = store_dir() else { return };
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        // Write beside, then rename, so a crash never leaves half a file.
        let tmp = dir.join(format!("{key}.json.tmp"));
        if std::fs::write(&tmp, value).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join(format!("{key}.json")));
        }
    }

    /// Where the user's own language definitions go.
    pub fn languages_dir() -> Option<PathBuf> {
        Some(store_dir()?.join("languages"))
    }

    fn backup_path(id: u64) -> Option<PathBuf> {
        Some(store_dir()?.join("backup").join(format!("{id}.txt")))
    }

    /// The unsaved text of document `id`, as the session snapshot keeps it.
    pub fn load_backup(id: u64) -> Option<String> {
        std::fs::read_to_string(backup_path(id)?).ok()
    }

    pub fn save_backup(id: u64, text: &str) {
        let Some(path) = backup_path(id) else { return };
        if let Some(dir) = path.parent()
            && std::fs::create_dir_all(dir).is_ok()
        {
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    pub fn remove_backup(id: u64) {
        if let Some(path) = backup_path(id) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Removes the backups of documents not in `keep` (left by a run that ended early).
    pub fn prune_backups(keep: &[u64]) {
        let Some(dir) = store_dir().map(|d| d.join("backup")) else { return };
        let Ok(entries) = std::fs::read_dir(&dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let id = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<u64>().ok());
            if id.is_some_and(|id| !keep.contains(&id)) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    pub fn read(path: &Path) -> Result<Vec<u8>, String> {
        std::fs::read(path).map_err(|e| e.to_string())
    }

    pub fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
        std::fs::write(path, bytes).map_err(|e| e.to_string())
    }

    pub fn stamp(path: &Path) -> Option<DiskStamp> {
        let meta = std::fs::metadata(path).ok()?;
        Some(DiskStamp { modified: meta.modified().ok(), len: meta.len() })
    }

    pub fn exists(path: &Path) -> bool {
        path.exists()
    }

    pub fn is_read_only(path: &Path) -> bool {
        std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly())
    }

    fn dialog(dir: Option<&Path>) -> rfd::FileDialog {
        let mut d = rfd::FileDialog::new();
        if let Some(dir) = dir {
            d = d.set_directory(dir);
        }
        d
    }

    /// Asks for files to open. The desktop dialog blocks until it closes.
    pub fn pick_open(dir: Option<&Path>, filters: &[(String, Vec<String>)]) -> Vec<OpenedFile> {
        let mut d = dialog(dir).set_title("Open");
        for (name, exts) in filters {
            d = d.add_filter(name, exts);
        }
        d.pick_files()
            .unwrap_or_default()
            .into_iter()
            .map(|path| {
                let bytes = std::fs::read(&path).unwrap_or_default();
                OpenedFile { name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), path: Some(path), bytes }
            })
            .collect()
    }

    /// Asks where to save, suggesting `name`.
    pub fn pick_save(dir: Option<&Path>, name: &str) -> Option<PathBuf> {
        dialog(dir).set_title("Save As").set_file_name(name).save_file()
    }

    pub fn clipboard_text() -> Option<String> {
        arboard::Clipboard::new().ok()?.get_text().ok()
    }

    /// Shows the file in Finder, Explorer or the Linux file manager.
    pub fn reveal(path: &Path) {
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
        #[cfg(target_os = "windows")]
        let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(dir) = path.parent() {
            let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
        }
    }

    /// Opens a terminal or the default app is out of scope; the web has no such thing either.
    pub fn download(_name: &str, _bytes: &[u8]) {}

    pub fn take_opened() -> Vec<OpenedFile> {
        Vec::new()
    }

    pub fn start_open(_accept: &str) {}

    pub fn set_unsaved_guard(_on: bool) {}
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use wasm_bindgen::JsCast as _;
    use wasm_bindgen::prelude::Closure;

    thread_local! {
        static INBOX: RefCell<Vec<OpenedFile>> = const { RefCell::new(Vec::new()) };
        static UNSAVED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static OPEN_KEY: std::cell::Cell<Option<OpenKey>> = const { std::cell::Cell::new(None) };
        static OPEN_KEY_LISTENING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn storage() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok()?
    }

    pub fn load_store(key: &str) -> Option<String> {
        storage()?.get_item(&format!("carrotcode.{key}")).ok()?
    }

    pub fn save_store(key: &str, value: &str) {
        if let Some(s) = storage() {
            let _ = s.set_item(&format!("carrotcode.{key}"), value);
        }
    }

    pub fn languages_dir() -> Option<PathBuf> {
        None
    }

    pub fn load_backup(id: u64) -> Option<String> {
        load_store(&format!("backup.{id}"))
    }

    pub fn save_backup(id: u64, text: &str) {
        save_store(&format!("backup.{id}"), text);
    }

    pub fn remove_backup(id: u64) {
        if let Some(s) = storage() {
            let _ = s.remove_item(&format!("carrotcode.backup.{id}"));
        }
    }

    /// Removes the backups of documents not in `keep`.
    pub fn prune_backups(keep: &[u64]) {
        let Some(s) = storage() else { return };
        let len = s.length().unwrap_or(0);
        let keys: Vec<String> = (0..len).filter_map(|i| s.key(i).ok().flatten()).collect();
        for key in keys {
            let id = key.strip_prefix("carrotcode.backup.").and_then(|id| id.parse::<u64>().ok());
            if id.is_some_and(|id| !keep.contains(&id)) {
                let _ = s.remove_item(&key);
            }
        }
    }

    pub fn read(_path: &Path) -> Result<Vec<u8>, String> {
        Err("The browser cannot read files by path; use File › Open.".to_owned())
    }

    pub fn write(_path: &Path, _bytes: &[u8]) -> Result<(), String> {
        Err("The browser cannot write files by path.".to_owned())
    }

    pub fn stamp(_path: &Path) -> Option<DiskStamp> {
        None
    }

    pub fn exists(_path: &Path) -> bool {
        false
    }

    pub fn is_read_only(_path: &Path) -> bool {
        false
    }

    pub fn pick_open(_dir: Option<&Path>, _filters: &[(String, Vec<String>)]) -> Vec<OpenedFile> {
        start_open("");
        Vec::new()
    }

    pub fn pick_save(_dir: Option<&Path>, _name: &str) -> Option<PathBuf> {
        None
    }

    pub fn clipboard_text() -> Option<String> {
        None
    }

    pub fn reveal(_path: &Path) {}

    /// Starts the browser's file chooser; the files arrive through [`take_opened`] in a later frame.
    ///
    /// Safari opens the chooser only from inside a click's or key press's own event handler: a menu pick calls this
    /// from the pass the click runs (eframe runs the app inside `pointerup`), and the Open shortcut from
    /// [`set_open_shortcut`]'s key listener. The input is in the page while it is used, which Safari also wants.
    pub fn start_open(accept: &str) {
        let Some(document) = web_sys::window().and_then(|w| w.document()) else { return };
        let Some(body) = document.body() else { return };
        // A chooser the user cancelled leaves its input behind, as no change event comes.
        if let Ok(old) = document.query_selector_all("input[data-carrot-open]") {
            for i in 0..old.length() {
                if let Some(node) = old.item(i)
                    && let Some(parent) = node.parent_node()
                {
                    let _ = parent.remove_child(&node);
                }
            }
        }
        let Ok(input) = document.create_element("input") else { return };
        let Ok(input) = input.dyn_into::<web_sys::HtmlInputElement>() else { return };
        input.set_type("file");
        input.set_multiple(true);
        let _ = input.set_attribute("data-carrot-open", "");
        let _ = input.set_attribute("aria-hidden", "true");
        // Out of sight but laid out: Safari will not open the chooser of an input that is not rendered.
        let _ = input.style().set_css_text("position:fixed;left:-1000px;top:0;width:1px;height:1px;opacity:0");
        if !accept.is_empty() {
            input.set_accept(accept);
        }
        if body.append_child(&input).is_err() {
            return;
        }
        let target = input.clone();
        let on_change = Closure::<dyn FnMut()>::new(move || {
            target.remove();
            let Some(files) = target.files() else { return };
            for i in 0..files.length() {
                let Some(file) = files.get(i) else { continue };
                let name = file.name();
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok(buffer) = wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await {
                        let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
                        INBOX.with(|inbox| inbox.borrow_mut().push(OpenedFile { name, path: None, bytes }));
                    }
                });
            }
        });
        input.set_onchange(Some(on_change.as_ref().unchecked_ref()));
        on_change.forget();
        input.click();
    }

    pub fn take_opened() -> Vec<OpenedFile> {
        INBOX.with(|inbox| std::mem::take(&mut *inbox.borrow_mut()))
    }

    /// Catches the Open shortcut in the browser's own key handler and opens the chooser there, since egui runs a frame
    /// for a key press only later, where Safari no longer opens it. `None` while Open is unavailable (a dialog is up).
    /// The key then never reaches egui, so Open does not run twice.
    pub fn set_open_shortcut(key: Option<OpenKey>) {
        OPEN_KEY.with(|k| k.set(key));
        if OPEN_KEY_LISTENING.with(|l| l.replace(true)) {
            return;
        }
        let Some(window) = web_sys::window() else { return };
        let handler = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(|e: web_sys::KeyboardEvent| {
            let Some(k) = OPEN_KEY.with(|k| k.get()) else { return };
            // On a Mac cmd is ⌘ and ctrl the Control key; elsewhere cmd is Ctrl and there is no ⌘ in chords.
            let (cmd, ctrl, stray) = if k.mac { (e.meta_key(), e.ctrl_key(), false) } else { (e.ctrl_key(), false, e.meta_key()) };
            // A letter matches the character typed, as egui matches it (so a non-US layout's O is still O); any other
            // key matches its position.
            let key_matches = match k.code.strip_prefix("Key") {
                Some(letter) => e.key().eq_ignore_ascii_case(letter),
                None => e.code() == k.code,
            };
            if e.repeat() || stray || !key_matches || cmd != k.cmd || ctrl != k.ctrl || e.alt_key() != k.alt || e.shift_key() != k.shift {
                return;
            }
            e.prevent_default();
            e.stop_immediate_propagation();
            start_open("");
        });
        // Capture on the window: before eframe's listener on the document sees the key.
        let _ = window.add_event_listener_with_callback_and_bool("keydown", handler.as_ref().unchecked_ref(), true);
        handler.forget();
    }

    /// Offers `bytes` as a download named `name`: the browser's Save.
    pub fn download(name: &str, bytes: &[u8]) {
        let Some(document) = web_sys::window().and_then(|w| w.document()) else { return };
        let array = js_sys::Uint8Array::from(bytes);
        let parts = js_sys::Array::of1(&array);
        let options = web_sys::BlobPropertyBag::new();
        options.set_type("application/octet-stream");
        let Ok(blob) = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options) else { return };
        let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else { return };
        if let Ok(a) = document.create_element("a")
            && let Ok(a) = a.dyn_into::<web_sys::HtmlAnchorElement>()
        {
            a.set_href(&url);
            a.set_download(name);
            a.click();
        }
        let _ = web_sys::Url::revoke_object_url(&url);
    }

    /// Asks the browser to warn before the page closes while there is unsaved work.
    pub fn set_unsaved_guard(on: bool) {
        if UNSAVED.with(|u| u.replace(on)) == on {
            return;
        }
        let Some(window) = web_sys::window() else { return };
        if on {
            let handler = Closure::<dyn FnMut(web_sys::BeforeUnloadEvent)>::new(|e: web_sys::BeforeUnloadEvent| {
                e.prevent_default();
                e.set_return_value("unsaved");
            });
            window.set_onbeforeunload(Some(handler.as_ref().unchecked_ref()));
            handler.forget();
        } else {
            window.set_onbeforeunload(None);
        }
    }
}

pub use imp::*;
