//! Carrot Code: a lightweight text editor with lite's core and Notepad++'s tabs, on the Craft UI framework.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod commands;
#[cfg(any(target_os = "linux", test))]
mod dbusmenu;
mod dialogs;
mod editor;
mod files;
mod find;
mod fonts;
#[cfg(target_os = "linux")]
mod global_menu;
mod menus;
mod platform;
mod prefs;
mod qr;
mod settings;
mod ui;
mod watch;
mod workspace;

use craft::behavior::placement::Defaults;
use craft::ui::shell::app::AppSpec;

const APP_ID: &str = "carrotcode";
const TITLE: &str = "Carrot Code";

fn spec() -> AppSpec {
    use craft::host::target::Backend;
    use craft::window::Prefix;
    use craft::window::policy::{TitleBarPref, decide_for};
    // The app draws its own title bar with the menus in it, on every platform, as the other Craft apps do.
    let frame = decide_for(Prefix::new("CARROT"), Backend::from_env(), TitleBarPref::Integrated);
    AppSpec::new(APP_ID, TITLE, Defaults::new([1180.0, 780.0], [480.0, 320.0])).frame(frame)
}

/// Keeps the items AppKit adds to every Edit menu (Writing Tools, AutoFill, Start Dictation, Emoji & Symbols) out of
/// the app's. AppKit reads these app preferences when it installs its text services, so they are set before the
/// window and the menus exist.
#[cfg(target_os = "macos")]
fn configure_macos_menus() {
    use objc2_foundation::{NSUserDefaults, ns_string};
    let defaults = NSUserDefaults::standardUserDefaults();
    defaults.setBool_forKey(true, ns_string!("NSDisabledDictationMenuItem"));
    defaults.setBool_forKey(true, ns_string!("NSDisabledCharacterPaletteMenuItem"));
    // The system insertion menu holds both AutoFill and Writing Tools.
    defaults.setBool_forKey(false, ns_string!("NSAutoFillSystemInsertMenuEnabled"));
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    #[cfg(target_os = "macos")]
    configure_macos_menus();
    let paths: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(std::path::PathBuf::from).collect();
    // Registered before the event loop starts, so the event that launched the app from Finder is caught too. The
    // registration lives until `run` returns.
    #[cfg(target_os = "macos")]
    let (_apple_events, inbox) = fmv_macos_events::Registration::install();
    let make = move |ctx: &egui::Context| {
        #[allow(unused_mut)]
        let mut app = app::CarrotApp::new(ctx, paths);
        #[cfg(target_os = "macos")]
        {
            let ctx = ctx.clone();
            inbox.set_wake(move || ctx.request_repaint());
            app.apple_events = Some(inbox);
        }
        app
    };
    if let Err(error) = craft::ui::shell::app::run(spec(), make) {
        eprintln!("Carrot Code could not start: {error}");
        std::process::exit(1);
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    use wasm_bindgen::JsCast as _;
    wasm_bindgen_futures::spawn_local(async {
        let document = web_sys::window().and_then(|w| w.document());
        let canvas = document.as_ref().and_then(|d| d.get_element_by_id("carrotcode")).and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok());
        let Some(canvas) = canvas else {
            web_sys::console::error_1(&"Carrot Code: the page has no canvas with id carrotcode".into());
            return;
        };
        let result = craft::ui::shell::app::start_web(canvas, spec(), |ctx| app::CarrotApp::new(ctx, Vec::new())).await;
        if let Some(loading) = document.as_ref().and_then(|d| d.get_element_by_id("loading")) {
            match result {
                Ok(_) => loading.remove(),
                Err(e) => loading.set_text_content(Some(&format!("Carrot Code could not start: {e:?}"))),
            }
        }
    });
}
