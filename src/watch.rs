//! Notices files changed on disk without waking the UI: a thread looks at the open files' modification stamps every
//! two seconds and asks for a frame only when one differs from what the documents last read or wrote. The UI then
//! runs its own check (`CarrotApp::check_disk`), which decides between reloading and asking.

use crate::editor::DiskStamp;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Shared {
    files: Mutex<Vec<(PathBuf, Option<DiskStamp>)>>,
    changed: AtomicBool,
}

#[derive(Default)]
pub struct DiskWatch {
    shared: Arc<Shared>,
    started: bool,
    /// The file list last handed to the thread, to hand it a new one only when it changed.
    key: u64,
}

impl DiskWatch {
    /// Watches `files` (path and the stamp the document knows), starting the thread on first use.
    pub fn watch(&mut self, ctx: &egui::Context, files: Vec<(PathBuf, Option<DiskStamp>)>) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for (path, stamp) in &files {
            path.hash(&mut h);
            stamp.map(|s| (s.len, s.modified)).hash(&mut h);
        }
        let key = h.finish();
        if key != self.key || !self.started {
            self.key = key;
            if let Ok(mut held) = self.shared.files.lock() {
                *held = files;
            }
        }
        if !self.started && !cfg!(target_arch = "wasm32") {
            self.started = true;
            let shared = Arc::clone(&self.shared);
            let ctx = ctx.clone();
            let _ = std::thread::Builder::new().name("carrot-disk-watch".into()).spawn(move || {
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    let files = shared.files.lock().map(|f| f.clone()).unwrap_or_default();
                    let differs = files.iter().any(|(path, known)| crate::platform::stamp(path) != *known);
                    if differs && !shared.changed.swap(true, Ordering::Relaxed) {
                        ctx.request_repaint();
                    }
                }
            });
        }
    }

    /// Whether a file changed since the last call.
    pub fn take_changed(&self) -> bool {
        self.shared.changed.swap(false, Ordering::Relaxed)
    }
}
