//! The editor's code face, Monaspace Neon (SIL Open Font License, `assets/fonts/Monaspace-LICENSE.txt`), as its own
//! monospace family beside the interface fonts the framework installs.

use craft::ui::fonts::{Emoji, Family, FontRef, I18nScripts, UiFonts};

/// The family the text area draws in.
pub const EDITOR: &str = "carrot-editor";

static MONASPACE_NEON: &[u8] = include_bytes!("../assets/fonts/MonaspaceNeon-Regular.ttf");

/// Installs the interface fonts with the editor's face. The face stays first in every UI language; glyphs it lacks
/// fall back to egui's monospace faces and the framework's script fonts.
pub fn install(ctx: &egui::Context) {
    let data = egui::FontData::from_static(MONASPACE_NEON);
    // Emoji in monochrome (Noto Emoji), after the system fonts, so every platform shows them.
    let mut emoji = Emoji::default();
    emoji.monochrome = craft::ui::fonts::noto_emoji();
    UiFonts::new(&I18nScripts)
        .app_face("Monaspace Neon", data, &[FontRef::named(EDITOR)])
        .family(Family::named(EDITOR).monospaced())
        .emoji(emoji)
        .install(ctx);
}
