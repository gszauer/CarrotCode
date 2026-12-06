//! The colours of the text area. The surface follows the app theme; the syntax colours are lite's for dark themes
//! and a light set chosen for contrast on light ones.

use carrot_core::TokenKind;
use egui::Color32;

#[derive(Clone, Debug, PartialEq)]
pub struct EditorTheme {
    pub dark: bool,
    pub background: Color32,
    pub text: Color32,
    pub gutter: Color32,
    pub line_number: Color32,
    pub line_number_active: Color32,
    pub current_line: Color32,
    pub selection: Color32,
    pub selection_inactive: Color32,
    pub caret: Color32,
    pub whitespace: Color32,
    pub indent_guide: Color32,
    pub indent_guide_active: Color32,
    pub bracket: Color32,
    pub find_match: Color32,
    pub find_match_border: Color32,
    pub occurrence: Color32,
    pub dirty_line: Color32,
    pub saved_line: Color32,
    pub scrollbar: Color32,
    pub scrollbar_hover: Color32,
    pub ruler: Color32,
    pub popup: Color32,
    pub popup_border: Color32,
    pub popup_selected: Color32,
    syntax: [Color32; 10],
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

impl EditorTheme {
    /// The theme over the app's surface `background`, text colour `text` and accent.
    pub fn new(dark: bool, background: Color32, text: Color32, accent: Color32) -> Self {
        let syntax = if dark {
            // lite's default colours.
            [hex(0xe1e1e6), hex(0xe1e1e6), hex(0x7a7e83), hex(0xE58AC9), hex(0xF77483), hex(0xFFA94D), hex(0xFFA94D), hex(0xF7C95C), hex(0x93DDFA), hex(0x93DDFA)]
        } else {
            [hex(0x24292f), hex(0x24292f), hex(0x6a737d), hex(0xa626a4), hex(0xb3261e), hex(0x8a5a00), hex(0x0b6bcb), hex(0x2a7a3b), hex(0x0b6bcb), hex(0x3b5bdb)]
        };
        let syntax = {
            let mut s = syntax;
            // Plain text and symbols follow the theme's own text colour.
            s[0] = text;
            s[1] = text;
            s
        };
        let gutter = if dark { mix(background, Color32::BLACK, 0.12) } else { mix(background, Color32::BLACK, 0.035) };
        let current_line = if dark { mix(background, Color32::WHITE, 0.045) } else { mix(background, Color32::BLACK, 0.04) };
        let selection = if dark { mix(background, accent, 0.38) } else { mix(background, accent, 0.25) };
        EditorTheme {
            dark,
            background,
            text,
            gutter,
            line_number: mix(gutter, text, 0.45),
            line_number_active: mix(gutter, text, 0.9),
            current_line,
            selection,
            selection_inactive: mix(background, selection, 0.55),
            caret: if dark { hex(0x93DDFA) } else { accent },
            whitespace: mix(background, text, 0.28),
            indent_guide: mix(background, text, 0.12),
            indent_guide_active: mix(background, text, 0.3),
            bracket: mix(background, text, 0.22),
            find_match: if dark { Color32::from_rgba_unmultiplied(255, 196, 0, 70) } else { Color32::from_rgba_unmultiplied(255, 200, 0, 110) },
            find_match_border: if dark { hex(0xd9a400) } else { hex(0xc79100) },
            occurrence: mix(background, text, if dark { 0.14 } else { 0.1 }),
            dirty_line: hex(0xe8a33d),
            saved_line: hex(0x3fa56a),
            scrollbar: mix(background, text, 0.18),
            scrollbar_hover: mix(background, text, 0.32),
            ruler: mix(background, text, 0.1),
            popup: if dark { mix(background, Color32::WHITE, 0.06) } else { Color32::WHITE },
            popup_border: mix(background, text, 0.25),
            popup_selected: selection,
            syntax,
        }
    }

    pub fn token(&self, kind: TokenKind) -> Color32 {
        self.syntax[TokenKind::ALL.iter().position(|k| *k == kind).unwrap_or(0)]
    }
}
