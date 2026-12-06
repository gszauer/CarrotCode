//! Encoding › QR: a document's text as QR codes, and back.
//!
//! Text is cut into pieces that each fill one QR code at most (the largest symbol, version 40, at medium error
//! correction: 2331 bytes in byte mode), cut only between characters. Each code is a black-and-white PNG; several go
//! in a zip, named so that their order is the name order. Reading takes a PNG (every code in it, top to bottom, left
//! to right) or a zip (every PNG in it, in natural name order) and joins the codes' contents.
//!
//! The zip support is what these files need: writing stores the PNGs (already compressed); reading takes stored and
//! deflated entries, as zips made by Finder or Explorer have, without encryption or ZIP64.

use qrcodegen::{QrCode, QrCodeEcc, QrSegment, Version};
use std::cmp::Ordering;
use std::io::Cursor;

/// The most bytes one code holds: version 40, medium error correction, byte mode.
const CHUNK: usize = 2331;
/// Pixels per module, and the quiet zone around a code, in modules.
const SCALE: usize = 8;
const BORDER: usize = 4;

/// Whether a file by this name is read as QR codes (a PNG image or a zip of them).
pub fn is_qr_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".png") || lower.ends_with(".zip")
}

/// `text` as PNG images of QR codes, in order: one, or more when it does not fit one code.
pub fn encode(text: &str) -> Result<Vec<Vec<u8>>, String> {
    chunks(text).into_iter().map(|piece| encode_one(piece.as_bytes()).and_then(|code| png_of(&code))).collect()
}

/// `text` cut into pieces of at most [`CHUNK`] bytes, each ending on a character boundary. Empty text is one empty piece.
fn chunks(text: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while rest.len() > CHUNK {
        let mut cut = CHUNK;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        let (piece, tail) = rest.split_at(cut);
        pieces.push(piece);
        rest = tail;
    }
    pieces.push(rest);
    pieces
}

fn encode_one(bytes: &[u8]) -> Result<QrCode, String> {
    let segments = [QrSegment::make_bytes(bytes)];
    QrCode::encode_segments_advanced(&segments, QrCodeEcc::Medium, Version::MIN, Version::MAX, None, true)
        .map_err(|_| "the text is too long for one QR code".to_owned())
}

/// `code` as a 1-bit greyscale PNG, black modules on white with the standard quiet zone.
fn png_of(code: &QrCode) -> Result<Vec<u8>, String> {
    let modules = code.size() as usize + 2 * BORDER;
    let side = modules * SCALE;
    let stride = side.div_ceil(8);
    let mut pixels = vec![0u8; stride * side];
    for y in 0..side {
        for x in 0..side {
            let (mx, my) = ((x / SCALE) as i32 - BORDER as i32, (y / SCALE) as i32 - BORDER as i32);
            // A set bit is white.
            if !code.get_module(mx, my) {
                pixels[y * stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, side as u32, side as u32);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::One);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&pixels).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

/// The contents of the QR codes in the file `name` (a PNG, or a zip of PNGs), joined in order, and how many codes
/// there were.
pub fn decode_file(name: &str, bytes: &[u8]) -> Result<(Vec<u8>, usize), String> {
    if name.to_ascii_lowercase().ends_with(".zip") {
        let mut images: Vec<(String, Vec<u8>)> = read_zip(bytes)?
            .into_iter()
            .filter(|(entry, _)| {
                let file = entry.rsplit('/').next().unwrap_or(entry);
                entry.to_ascii_lowercase().ends_with(".png") && !entry.starts_with("__MACOSX/") && !file.starts_with("._")
            })
            .collect();
        if images.is_empty() {
            return Err("the zip has no PNG images in it".to_owned());
        }
        images.sort_by(|a, b| natural_cmp(&a.0, &b.0));
        let mut joined = Vec::new();
        let mut count = 0;
        for (entry, image) in &images {
            let codes = decode_png(image).map_err(|e| format!("{entry}: {e}"))?;
            count += codes.len();
            codes.into_iter().for_each(|code| joined.extend(code));
        }
        Ok((joined, count))
    } else {
        let codes = decode_png(bytes)?;
        let count = codes.len();
        Ok((codes.concat(), count))
    }
}

/// The contents of every QR code in the PNG image `bytes`, top to bottom, then left to right.
fn decode_png(bytes: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| format!("not a readable PNG image ({e})"))?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("the PNG image is too large")?];
    let info = reader.next_frame(&mut buf).map_err(|e| format!("not a readable PNG image ({e})"))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let channels = info.color_type.samples();
    // Each pixel's lightness, over white where it is transparent.
    let luma = |x: usize, y: usize| -> u8 {
        let p = &buf[y * info.line_size + x * channels..][..channels];
        let (grey, alpha) = match p {
            [g] => (*g as u32, 255),
            [g, a] => (*g as u32, *a as u32),
            [r, g, b] => ((*r as u32 * 299 + *g as u32 * 587 + *b as u32 * 114) / 1000, 255),
            [r, g, b, a] => ((*r as u32 * 299 + *g as u32 * 587 + *b as u32 * 114) / 1000, *a as u32),
            _ => (255, 255),
        };
        ((grey * alpha + 255 * (255 - alpha)) / 255) as u8
    };
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(w, h, luma);
    let mut grids = image.detect_grids();
    if grids.is_empty() {
        return Err("no QR code was found in the image".to_owned());
    }
    // Reading order: rows of codes top to bottom, each row left to right.
    let corner = |g: &rqrr::Grid<_>| {
        let x = g.bounds.iter().map(|p| p.x).min().unwrap_or(0);
        let y = g.bounds.iter().map(|p| p.y).min().unwrap_or(0);
        (x, y)
    };
    grids.sort_by(|a, b| {
        let ((ax, ay), (bx, by)) = (corner(a), corner(b));
        // Codes whose tops are within a module or so of each other share a row.
        if (ay - by).abs() <= (SCALE as i32) * 2 { ax.cmp(&bx) } else { ay.cmp(&by) }
    });
    grids
        .iter()
        .map(|grid| {
            let mut out = Vec::new();
            grid.decode_to(&mut out).map_err(|e| format!("a QR code could not be read ({e:?})"))?;
            Ok(out)
        })
        .collect()
}

/// Compares names with their runs of digits as numbers: `qr-2` before `qr-10`.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let da = a.iter().take_while(|c| c.is_ascii_digit()).count();
                let db = b.iter().take_while(|c| c.is_ascii_digit()).count();
                let (na, nb) = (trim_zeros(&a[..da]), trim_zeros(&b[..db]));
                let by_value = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
                if by_value != Ordering::Equal {
                    return by_value;
                }
                (a, b) = (&a[da..], &b[db..]);
            }
            (Some(x), Some(y)) => {
                let by_char = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
                if by_char != Ordering::Equal {
                    return by_char;
                }
                (a, b) = (&a[1..], &b[1..]);
            }
        }
    }
}

fn trim_zeros(digits: &[u8]) -> &[u8] {
    let start = digits.iter().position(|d| *d != b'0').unwrap_or(digits.len());
    &digits[start..]
}

// ---- Zip ----

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
/// General purpose flag: names are UTF-8.
const UTF8_NAMES: u16 = 0x0800;
/// 1980-01-01, the earliest DOS date, for every entry.
const DOS_DATE: u16 = (1 << 5) | 1;

/// A zip of `entries` (name, bytes), stored without compression.
pub fn write_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = out.len() as u32;
        let crc = crc32fast::hash(data);
        let fields = |out: &mut Vec<u8>| {
            out.extend(20u16.to_le_bytes()); // version needed: 2.0
            out.extend(UTF8_NAMES.to_le_bytes());
            out.extend(0u16.to_le_bytes()); // stored
            out.extend(0u16.to_le_bytes()); // time
            out.extend(DOS_DATE.to_le_bytes());
            out.extend(crc.to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(0u16.to_le_bytes()); // extra field
        };
        out.extend(LOCAL.to_le_bytes());
        fields(&mut out);
        out.extend(name.as_bytes());
        out.extend(data);

        central.extend(CENTRAL.to_le_bytes());
        central.extend(20u16.to_le_bytes()); // version made by
        fields(&mut central);
        central.extend(0u16.to_le_bytes()); // comment
        central.extend(0u16.to_le_bytes()); // disk
        central.extend(0u16.to_le_bytes()); // internal attributes
        central.extend(0u32.to_le_bytes()); // external attributes
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let central_at = out.len() as u32;
    out.extend(&central);
    out.extend(END.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(central_at.to_le_bytes());
    out.extend(0u16.to_le_bytes()); // comment
    out
}

/// The files in the zip `bytes` (name, contents), in the zip's order; folders are left out.
pub fn read_zip(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let bad = || "not a readable zip file".to_owned();
    let u16_at = |at: usize| bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize).ok_or_else(bad);
    let u32_at = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or_else(bad);
    // The end record is the last thing in the file, before a comment of up to 64 KB.
    let lowest = bytes.len().saturating_sub(22 + 0xFFFF);
    let end = (lowest..=bytes.len().saturating_sub(22)).rev().find(|&at| u32_at(at).ok() == Some(END as usize)).ok_or_else(bad)?;
    let count = u16_at(end + 10)?;
    let mut at = u32_at(end + 16)?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if u32_at(at)? != CENTRAL as usize {
            return Err(bad());
        }
        let flags = u16_at(at + 8)?;
        let method = u16_at(at + 10)?;
        let crc = u32_at(at + 16)? as u32;
        let (packed, size) = (u32_at(at + 20)?, u32_at(at + 24)?);
        let (name_len, extra_len, comment_len) = (u16_at(at + 28)?, u16_at(at + 30)?, u16_at(at + 32)?);
        let local = u32_at(at + 42)?;
        let name_bytes = bytes.get(at + 46..at + 46 + name_len).ok_or_else(bad)?;
        let name = String::from_utf8_lossy(name_bytes).into_owned();
        at += 46 + name_len + extra_len + comment_len;
        if name.ends_with('/') {
            continue;
        }
        if flags & 1 != 0 {
            return Err(format!("{name} is encrypted"));
        }
        if packed == 0xFFFF_FFFF || size == 0xFFFF_FFFF {
            return Err("large (ZIP64) zip files are not supported".to_owned());
        }
        if u32_at(local)? != LOCAL as usize {
            return Err(bad());
        }
        let start = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
        let data = bytes.get(start..start + packed).ok_or_else(bad)?;
        let contents = match method {
            0 => data.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec(data).map_err(|_| format!("{name} could not be uncompressed"))?,
            _ => return Err(format!("{name} uses a compression method that is not supported")),
        };
        if contents.len() != size || crc32fast::hash(&contents) != crc {
            return Err(format!("{name} is damaged"));
        }
        entries.push((name, contents));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_all(pngs: &[Vec<u8>]) -> Vec<u8> {
        pngs.iter().flat_map(|png| decode_png(png).unwrap().concat()).collect()
    }

    #[test]
    fn short_text_is_one_code_and_reads_back() {
        let text = "fn main() {\n    println!(\"héllo, 世界\");\n}\n";
        let pngs = encode(text).unwrap();
        assert_eq!(pngs.len(), 1);
        assert_eq!(decode_all(&pngs), text.as_bytes());
        let (bytes, count) = decode_file("code.png", &pngs[0]).unwrap();
        assert_eq!((bytes.as_slice(), count), (text.as_bytes(), 1));
    }

    #[test]
    fn empty_text_is_one_empty_code() {
        let pngs = encode("").unwrap();
        assert_eq!(pngs.len(), 1);
        assert_eq!(decode_all(&pngs), b"");
    }

    #[test]
    fn long_text_splits_between_characters_and_reads_back_through_a_zip() {
        // Three-byte characters around every cut, so a cut inside one would show.
        let text: String = (0..6000).map(|i| if i % 7 == 0 { "€\n".to_owned() } else { format!("{}", i % 10) }).collect();
        assert!(text.len() > 2 * CHUNK);
        let pieces = chunks(&text);
        assert!(pieces.iter().all(|p| p.len() <= CHUNK));
        assert_eq!(pieces.concat(), text);
        let pngs = encode(&text).unwrap();
        assert_eq!(pngs.len(), pieces.len());
        let entries: Vec<(String, Vec<u8>)> = pngs.into_iter().enumerate().map(|(i, png)| (format!("doc-{:03}.png", i + 1), png)).collect();
        // Stored in reverse, to show reading sorts by name.
        let reversed: Vec<_> = entries.iter().rev().cloned().collect();
        let (bytes, count) = decode_file("codes.zip", &write_zip(&reversed)).unwrap();
        assert_eq!(count, entries.len());
        assert_eq!(String::from_utf8(bytes).unwrap(), text);
    }

    #[test]
    fn zip_reads_stored_and_deflated_entries() {
        let entries = vec![("a.txt".to_owned(), b"alpha".to_vec()), ("dir/b.txt".to_owned(), vec![7u8; 1000])];
        assert_eq!(read_zip(&write_zip(&entries)).unwrap(), entries);

        // Rewrite the second entry as deflated, as Finder and Explorer write them.
        let data = &entries[1].1;
        let packed = miniz_oxide::deflate::compress_to_vec(data, 6);
        let mut zip = Vec::new();
        let name = b"b.txt";
        zip.extend(LOCAL.to_le_bytes());
        zip.extend([20, 0, 0, 0, 8, 0, 0, 0, 0x21, 0]);
        zip.extend(crc32fast::hash(data).to_le_bytes());
        zip.extend((packed.len() as u32).to_le_bytes());
        zip.extend((data.len() as u32).to_le_bytes());
        zip.extend((name.len() as u16).to_le_bytes());
        zip.extend(0u16.to_le_bytes());
        zip.extend(name);
        zip.extend(&packed);
        let central_at = zip.len() as u32;
        let mut central = Vec::new();
        central.extend(CENTRAL.to_le_bytes());
        central.extend([20, 0, 20, 0, 0, 0, 8, 0, 0, 0, 0x21, 0]);
        central.extend(crc32fast::hash(data).to_le_bytes());
        central.extend((packed.len() as u32).to_le_bytes());
        central.extend((data.len() as u32).to_le_bytes());
        central.extend((name.len() as u16).to_le_bytes());
        central.extend([0; 12]);
        central.extend(0u32.to_le_bytes());
        central.extend(name);
        zip.extend(&central);
        zip.extend(END.to_le_bytes());
        zip.extend([0, 0, 0, 0, 1, 0, 1, 0]);
        zip.extend((central.len() as u32).to_le_bytes());
        zip.extend(central_at.to_le_bytes());
        zip.extend([0, 0]);
        assert_eq!(read_zip(&zip).unwrap(), vec![("b.txt".to_owned(), data.clone())]);
    }

    #[test]
    fn damaged_zip_is_refused() {
        let mut zip = write_zip(&[("a.txt".to_owned(), b"alpha".to_vec())]);
        let at = zip.windows(5).position(|w| w == b"alpha").unwrap();
        zip[at] = b'A';
        assert!(read_zip(&zip).unwrap_err().contains("damaged"));
        assert!(read_zip(b"not a zip").is_err());
    }

    #[test]
    fn several_codes_in_one_image_read_in_order() {
        // Two codes side by side in one image: left first.
        let (a, b) = (encode_one(b"left").unwrap(), encode_one(b"right").unwrap());
        let (sa, sb) = (a.size() as usize + 2 * BORDER, b.size() as usize + 2 * BORDER);
        let (w, h) = ((sa + sb) * SCALE, sa.max(sb) * SCALE);
        let dark = |code: &QrCode, x: usize, y: usize| code.get_module((x / SCALE) as i32 - BORDER as i32, (y / SCALE) as i32 - BORDER as i32);
        let mut pixels = vec![255u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let on = if x < sa * SCALE { dark(&a, x, y) } else { dark(&b, x - sa * SCALE, y) };
                if on {
                    pixels[y * w + x] = 0;
                }
            }
        }
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, w as u32, h as u32);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
        assert_eq!(decode_png(&png).unwrap(), vec![b"left".to_vec(), b"right".to_vec()]);
    }

    #[test]
    fn names_sort_with_numbers_as_numbers() {
        let mut names = vec!["qr-10.png", "qr-2.png", "QR-1.png", "qr-002.png"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, vec!["QR-1.png", "qr-2.png", "qr-002.png", "qr-10.png"]);
        assert!(is_qr_name("Codes.ZIP") && is_qr_name("a.png") && !is_qr_name("a.txt"));
    }
}
