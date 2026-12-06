//! Reading and writing files: the character sets of Notepad++'s Encoding menu that matter today, line endings, and
//! the indentation a file already uses.

use crate::document::Indent;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// Windows-1252, which Notepad++ calls ANSI on Western systems.
    Windows1252,
    Latin1,
}

impl Encoding {
    pub const ALL: [Encoding; 6] = [Encoding::Utf8, Encoding::Utf8Bom, Encoding::Utf16Le, Encoding::Utf16Be, Encoding::Windows1252, Encoding::Latin1];

    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8-BOM",
            Encoding::Utf16Le => "UTF-16 LE BOM",
            Encoding::Utf16Be => "UTF-16 BE BOM",
            Encoding::Windows1252 => "ANSI (Windows-1252)",
            Encoding::Latin1 => "ISO-8859-1",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    pub const ALL: [LineEnding; 3] = [LineEnding::CrLf, LineEnding::Lf, LineEnding::Cr];

    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Lf => "Unix (LF)",
            LineEnding::CrLf => "Windows (CR LF)",
            LineEnding::Cr => "Macintosh (CR)",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
            LineEnding::Cr => "\r",
        }
    }

    /// The platform's own line ending, for new documents.
    pub fn native() -> LineEnding {
        if cfg!(windows) { LineEnding::CrLf } else { LineEnding::Lf }
    }
}

/// A file's text with `\n` line breaks, and how the file wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub text: String,
    pub encoding: Encoding,
    pub line_ending: LineEnding,
    /// The file mixed line endings; they were all read as breaks.
    pub mixed_endings: bool,
    /// Some bytes were not valid in the encoding and were replaced.
    pub lossy: bool,
}

/// Reads `bytes`: a byte-order mark picks UTF-8 or UTF-16; else valid UTF-8 is UTF-8, text with the zero bytes of
/// UTF-16 is UTF-16, and anything else is Windows-1252.
pub fn decode(bytes: &[u8]) -> Decoded {
    let (raw, encoding, lossy) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let text = String::from_utf8_lossy(rest);
        let lossy = matches!(text, std::borrow::Cow::Owned(_));
        (text.into_owned(), Encoding::Utf8Bom, lossy)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (text, lossy) = decode_utf16(rest, true);
        (text, Encoding::Utf16Le, lossy)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (text, lossy) = decode_utf16(rest, false);
        (text, Encoding::Utf16Be, lossy)
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        (text.to_owned(), Encoding::Utf8, false)
    } else if let Some(little) = looks_like_utf16(bytes) {
        let (text, lossy) = decode_utf16(bytes, little);
        (text, if little { Encoding::Utf16Le } else { Encoding::Utf16Be }, lossy)
    } else {
        (bytes.iter().map(|b| windows_1252(*b)).collect(), Encoding::Windows1252, false)
    };
    let (text, line_ending, mixed_endings) = normalize_endings(&raw);
    Decoded { text, encoding, line_ending, mixed_endings, lossy }
}

/// Writes `text` (with `\n` breaks) in `encoding` with `ending`. Chars the encoding lacks become `?`; returns how
/// many did.
pub fn encode(text: &str, encoding: Encoding, ending: LineEnding) -> (Vec<u8>, usize) {
    let text = if ending == LineEnding::Lf { std::borrow::Cow::Borrowed(text) } else { std::borrow::Cow::Owned(text.replace('\n', ending.as_str())) };
    let mut missing = 0;
    let bytes = match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
        Encoding::Utf16Le => [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect(),
        Encoding::Utf16Be => [0xFE, 0xFF].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect(),
        Encoding::Windows1252 | Encoding::Latin1 => text
            .chars()
            .map(|c| {
                let byte = if encoding == Encoding::Latin1 { (c as u32 <= 0xFF).then_some(c as u8) } else { to_windows_1252(c) };
                byte.unwrap_or_else(|| {
                    missing += 1;
                    b'?'
                })
            })
            .collect(),
    };
    (bytes, missing)
}

/// Re-reads `bytes` in a chosen encoding (Encoding › Character sets).
pub fn decode_as(bytes: &[u8], encoding: Encoding) -> Decoded {
    let (raw, lossy) = match encoding {
        Encoding::Utf8 | Encoding::Utf8Bom => {
            let rest = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
            let text = String::from_utf8_lossy(rest);
            let lossy = matches!(text, std::borrow::Cow::Owned(_));
            (text.into_owned(), lossy)
        }
        Encoding::Utf16Le => decode_utf16(bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes), true),
        Encoding::Utf16Be => decode_utf16(bytes.strip_prefix(&[0xFE, 0xFF]).unwrap_or(bytes), false),
        Encoding::Windows1252 => (bytes.iter().map(|b| windows_1252(*b)).collect(), false),
        Encoding::Latin1 => (bytes.iter().map(|b| *b as char).collect(), false),
    };
    let (text, line_ending, mixed_endings) = normalize_endings(&raw);
    Decoded { text, encoding, line_ending, mixed_endings, lossy }
}

fn decode_utf16(bytes: &[u8], little: bool) -> (String, bool) {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| if little { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
    let mut lossy = bytes.len() % 2 == 1;
    let text = char::decode_utf16(units)
        .map(|r| {
            r.unwrap_or_else(|_| {
                lossy = true;
                char::REPLACEMENT_CHARACTER
            })
        })
        .collect();
    (text, lossy)
}

/// UTF-16 without a byte-order mark: most of the high (or low) bytes of the first units are zero.
fn looks_like_utf16(bytes: &[u8]) -> Option<bool> {
    let sample = &bytes[..bytes.len().min(4096) & !1];
    if sample.len() < 4 {
        return None;
    }
    let units = sample.len() / 2;
    let zero_odd = sample.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
    let zero_even = sample.iter().step_by(2).filter(|b| **b == 0).count();
    if zero_odd * 10 > units * 4 && zero_even * 10 < units {
        Some(true)
    } else if zero_even * 10 > units * 4 && zero_odd * 10 < units {
        Some(false)
    } else {
        None
    }
}

/// Converts every line ending to `\n` and reports the most common one and whether they were mixed.
fn normalize_endings(raw: &str) -> (String, LineEnding, bool) {
    let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                crlf += 1;
                i += 1;
            }
            b'\r' => cr += 1,
            b'\n' => lf += 1,
            _ => {}
        }
        i += 1;
    }
    let kinds = [lf, crlf, cr].iter().filter(|n| **n > 0).count();
    let ending = if crlf >= lf && crlf >= cr && crlf > 0 {
        LineEnding::CrLf
    } else if cr > lf {
        LineEnding::Cr
    } else if lf > 0 {
        LineEnding::Lf
    } else {
        LineEnding::native()
    };
    let text = if crlf + cr == 0 { raw.to_owned() } else { raw.replace("\r\n", "\n").replace('\r', "\n") };
    (text, ending, kinds > 1)
}

const CP1252_HIGH: [u16; 32] = [
    0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x008D, 0x017D, 0x008F,
    0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x009D, 0x017E, 0x0178,
];

fn windows_1252(b: u8) -> char {
    match b {
        0x80..=0x9F => char::from_u32(CP1252_HIGH[(b - 0x80) as usize] as u32).unwrap_or('?'),
        _ => b as char,
    }
}

fn to_windows_1252(c: char) -> Option<u8> {
    let code = c as u32;
    if code < 0x80 || (0xA0..=0xFF).contains(&code) {
        return Some(code as u8);
    }
    CP1252_HIGH.iter().position(|&u| u as u32 == code).map(|i| 0x80 + i as u8)
}

/// The indentation the text mostly uses, if it shows one (lite-xl's detectindent): tabs, or the most common step of
/// space indents between neighbouring lines.
pub fn detect_indent(text: &str) -> Option<Indent> {
    let (mut tabs, mut spaces) = (0usize, 0usize);
    let mut steps = [0usize; 9];
    let mut prev = 0usize;
    let mut in_block_comment = false;
    for line in text.lines().take(2000) {
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() {
            continue;
        }
        // A `*` that continues a block comment sits one space in; it says nothing.
        if trimmed.starts_with("/*") {
            in_block_comment = !trimmed.contains("*/");
        } else if in_block_comment {
            if trimmed.contains("*/") {
                in_block_comment = false;
            }
            continue;
        }
        let lead = &line[..line.len() - trimmed.len()];
        if lead.starts_with('\t') {
            tabs += 1;
            prev = 0;
            continue;
        }
        let n = lead.len();
        if n > 0 {
            spaces += 1;
        }
        let step = n.abs_diff(prev);
        if (2..=8).contains(&step) {
            steps[step] += 1;
        }
        prev = n;
    }
    if tabs > spaces && tabs > 0 {
        return Some(Indent { use_tabs: true, width: 4 });
    }
    let (width, count) = steps.iter().enumerate().max_by_key(|(w, c)| (**c, usize::MAX - *w))?;
    (*count > 0 && spaces > 0).then_some(Indent { use_tabs: false, width })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_and_crlf_round_trip() {
        let d = decode(b"a\r\nb\r\n");
        assert_eq!(d.text, "a\nb\n");
        assert_eq!((d.encoding, d.line_ending, d.mixed_endings), (Encoding::Utf8, LineEnding::CrLf, false));
        assert_eq!(encode(&d.text, d.encoding, d.line_ending).0, b"a\r\nb\r\n");
    }

    #[test]
    fn boms_pick_the_encoding_and_come_back_on_save() {
        let bytes = encode("hé\n", Encoding::Utf16Le, LineEnding::Lf).0;
        let d = decode(&bytes);
        assert_eq!((d.text.as_str(), d.encoding), ("hé\n", Encoding::Utf16Le));
        let bom = encode("x", Encoding::Utf8Bom, LineEnding::Lf).0;
        assert_eq!(decode(&bom).encoding, Encoding::Utf8Bom);
    }

    #[test]
    fn invalid_utf8_falls_back_to_windows_1252() {
        let d = decode(&[b'a', 0x80, 0xE9]);
        assert_eq!(d.text, "a€é");
        assert_eq!(d.encoding, Encoding::Windows1252);
        assert_eq!(encode(&d.text, d.encoding, LineEnding::Lf).0, vec![b'a', 0x80, 0xE9]);
    }

    #[test]
    fn mixed_endings_are_reported() {
        let d = decode(b"a\nb\r\nc\r\n");
        assert!(d.mixed_endings);
        assert_eq!(d.line_ending, LineEnding::CrLf);
        assert_eq!(d.text, "a\nb\nc\n");
    }

    #[test]
    fn indentation_is_detected() {
        assert_eq!(detect_indent("a\n  b\n    c\n  d\n"), Some(Indent { use_tabs: false, width: 2 }));
        assert_eq!(detect_indent("a\n\tb\n\t\tc\n"), Some(Indent { use_tabs: true, width: 4 }));
        assert_eq!(detect_indent("a\nb\n"), None);
    }
}
