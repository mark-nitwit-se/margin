//! Text and metadata from uploaded PDFs, for search, word counts and excerpts.
//!
//! `pdf-extract` panics on many things that it does not expect. So a file that it cannot read in one go is read again
//! page by page, and a panic costs only the rest of that page. Some known problems are repaired before that.

use crate::reflow::{Limits, Piece, Recorder};
use pdf_extract::{dictionary, Dictionary, Document, MediaBox, Object, ObjectId, OutputDev, OutputError, PlainTextOutput, Stream, Transform};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};

pub struct PdfText {
    /// The title from the document information dictionary, if it has a usable one.
    pub title: Option<String>,
    /// The text with runs of white space collapsed to one space.
    pub text: String,
    pub pages: usize,
    /// The pages that gave no text, or only a part of it, because the reader failed on them. A page with nothing to read,
    /// such as a scan, is not one of them.
    pub failed_pages: usize,
    /// Where the text is on each page, for `reflow::reflow`.
    pub pieces: Vec<Vec<Piece>>,
    /// The height of each page as it is shown, in points. 0 if it is not known.
    pub heights: Vec<u32>,
    /// There was more text than `pieces` can have.
    pub cut: bool,
}

/// Reads the text of a PDF. This is CPU work and the parser can panic, loop or use a lot of memory on
/// unusual files, so the server calls it only in a child process (`margin-server extract-pdf`, see jobs.rs).
pub fn extract(bytes: &[u8]) -> anyhow::Result<PdfText> {
    let mut doc = Document::load_mem(&shorten_numbers(bytes))?;
    if doc.is_encrypted() {
        // Many PDFs are "encrypted" with an empty user password only to set permissions.
        doc.decrypt("")?;
    }
    let title = info_title(&doc);
    repair_fonts(&mut doc);
    let pages: Vec<ObjectId> = doc.page_iter().collect();
    let heights = pages.iter().map(|page| shown_height(&doc, *page)).collect();
    let mut recorder = Recorder::default();
    let (raw, complete) = read(&doc, &mut recorder);
    let mut cut = recorder.full;
    let (raw, failed_pages, mut pieces) = if complete {
        (raw, 0, recorder.into_pages())
    } else {
        drop(recorder);
        let read = read_page_by_page(&mut doc, &pages);
        cut = read.3;
        (read.0, read.1, read.2)
    };
    pieces.resize(pages.len(), vec![]);
    Ok(PdfText { title, text: collapse(&raw), pages: pages.len(), failed_pages, pieces, heights, cut })
}

/// Writes the plain text, and notes where each character is.
struct Both<'a> {
    plain: PlainTextOutput<&'a mut String>,
    recorder: &'a mut Recorder,
    /// The left and the top edge of the page.
    corner: (f64, f64),
}

impl OutputDev for Both<'_> {
    fn begin_page(&mut self, number: u32, media: &MediaBox, art: Option<(f64, f64, f64, f64)>) -> Result<(), OutputError> {
        self.recorder.begin_page(media.urx - media.llx, media.ury - media.lly);
        self.corner = (media.llx, media.ury);
        self.plain.begin_page(number, media, art)
    }
    fn end_page(&mut self) -> Result<(), OutputError> {
        self.recorder.finish_page();
        self.plain.end_page()
    }
    fn output_character(&mut self, at: &Transform, width: f64, spacing: f64, size: f64, text: &str) -> Result<(), OutputError> {
        let along = (at.m11 * size, at.m12 * size);
        let height = at.m21.hypot(at.m22) * size.abs();
        self.recorder.character((at.m31 - self.corner.0, at.m32), self.corner.1, along, height, width, text);
        self.plain.output_character(at, width, spacing, size, text)
    }
    fn begin_word(&mut self) -> Result<(), OutputError> {
        self.plain.begin_word()
    }
    fn end_word(&mut self) -> Result<(), OutputError> {
        self.plain.end_word()
    }
    fn end_line(&mut self) -> Result<(), OutputError> {
        self.plain.end_line()
    }
}

/// The text of all pages, and whether the reader came to the end. If not, this is the text before the problem.
fn read(doc: &Document, recorder: &mut Recorder) -> (String, bool) {
    let mut raw = String::new();
    let mut out = Both { plain: PlainTextOutput::new(&mut raw), recorder, corner: (0.0, 0.0) };
    let done = catch_unwind(AssertUnwindSafe(|| pdf_extract::output_doc(doc, &mut out)));
    (raw, matches!(done, Ok(Ok(()))))
}

/// The height of a page as a viewer shows it, in points, or 0.
fn shown_height(doc: &Document, page: ObjectId) -> u32 {
    let entry = |key: &[u8]| {
        let mut dict = doc.get_dictionary(page).ok()?;
        // What a page does not say comes from the page tree. A tree can be a circle.
        for _ in 0..50 {
            if let Ok(found) = dict.get_deref(key, doc) {
                return Some(found);
            }
            dict = dict.get_deref(b"Parent", doc).ok()?.as_dict().ok()?;
        }
        None
    };
    let edges = |key: &[u8]| {
        let list = entry(key)?.as_array().ok()?;
        let n: Vec<f32> = list.iter().filter_map(|o| doc.dereference(o).ok()?.1.as_float().ok()).collect();
        <[f32; 4]>::try_from(n).ok()
    };
    let Some(media) = edges(b"MediaBox") else { return 0 };
    let size = |a: usize| {
        let of = |b: [f32; 4]| (b[a].min(b[a + 2]), b[a].max(b[a + 2]));
        let (low, high) = of(media);
        // Only the part of it that is on the page counts.
        let part = edges(b"CropBox").map(of).map(|(l, h)| h.min(high) - l.max(low)).filter(|s| *s > 0.0);
        part.unwrap_or(high - low)
    };
    let sideways = entry(b"Rotate").and_then(|r| r.as_i64().ok()).is_some_and(|r| r % 180 != 0);
    size(if sideways { 0 } else { 1 }).round().clamp(0.0, 1e6) as u32
}

/// One page that was read alone.
struct Page {
    text: String,
    /// The reader came to the end.
    complete: bool,
    pieces: Vec<Piece>,
    /// What is left of the limits after it.
    left: Limits,
    /// There was more text on it than the limits allow.
    cut: bool,
}

/// Reads each page alone, and returns the text, how many pages failed, where the text is, and if that is not all. The page
/// tree of the document is not usable after this.
fn read_page_by_page(doc: &mut Document, pages: &[ObjectId]) -> (String, usize, Vec<Vec<Piece>>, bool) {
    let mut left = Limits::default();
    // The first page with text that is not kept. What comes after it is not kept either.
    let mut cut = usize::MAX;
    let mut read: Vec<(Page, Limits)> = vec![];
    for (i, page) in pages.iter().enumerate() {
        let before = if cut == usize::MAX { left } else { Limits::NONE };
        let found = read_page(doc, *page, before);
        if found.cut {
            cut = cut.min(i);
        }
        left = found.left;
        read.push((found, before));
    }
    if read.iter().any(|(page, _)| !page.complete) {
        // A font that the reader cannot use must not hide the text in the other fonts of the page.
        mute_bad_fonts(doc);
        for (i, page) in pages.iter().enumerate() {
            let (old, before) = &mut read[i];
            if old.complete {
                continue;
            }
            // With what the first attempt took, and what is left now.
            let limits = if i > cut { Limits::NONE } else { left.plus(before.minus(old.left)) };
            let again = read_page(doc, *page, limits);
            if again.text.trim().len() > old.text.trim().len() {
                if i <= cut {
                    left = again.left;
                    cut = if again.cut { i } else { cut };
                }
                *old = Page { complete: false, ..again };
            }
        }
    }
    let failed = read.iter().filter(|(page, _)| !page.complete).count();
    let (mut texts, mut pieces) = (vec![], vec![]);
    for (i, (page, _)) in read.into_iter().enumerate() {
        texts.push(page.text);
        pieces.push(if i > cut { vec![] } else { page.pieces });
    }
    (texts.join("\n"), failed, pieces, cut != usize::MAX)
}

/// Reads one page. It makes the page the only one of the document: to look for a page by its number, the reader goes
/// through the whole page tree each time. The page still knows its parent, from which it can inherit.
fn read_page(doc: &mut Document, page: ObjectId, limits: Limits) -> Page {
    let root = doc.catalog().and_then(|c| c.get(b"Pages")).and_then(Object::as_reference);
    match root.and_then(|root| doc.get_dictionary_mut(root)) {
        Ok(root) => root.set("Kids", vec![Object::Reference(page)]),
        Err(_) => return Page { text: String::new(), complete: false, pieces: vec![], left: limits, cut: false },
    }
    let mut recorder = Recorder::new(limits);
    let (text, complete) = read(doc, &mut recorder);
    recorder.finish_page();
    let (left, cut) = (recorder.left(), recorder.full);
    Page { text, complete, pieces: recorder.into_pages().into_iter().flatten().collect(), left, cut }
}

// ---------------------------------------------------------------- repairs

/// The digits of the largest 32-bit float. Real numbers in a PDF are never this long.
const LONG_NUMBER: usize = 39;

/// Makes whole numbers that are too long for the parser shorter, without a change of the length of the file. Keynote
/// writes the largest 64-bit float, 309 digits, as "no limit". The parser would drop the object with such a number.
/// Only a number between the other values of an object is changed, not a line of digits in the data of a stream.
fn shorten_numbers(bytes: &[u8]) -> Cow<'_, [u8]> {
    let mut out = Cow::Borrowed(bytes);
    // A run of this length has a digit in at least one of these places.
    let mut i = LONG_NUMBER - 1;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += LONG_NUMBER;
            continue;
        }
        let start = bytes[..i].iter().rposition(|b| !b.is_ascii_digit()).map_or(0, |p| p + 1);
        let end = bytes[i..].iter().position(|b| !b.is_ascii_digit()).map_or(bytes.len(), |p| i + p);
        let before = start.checked_sub(1).map(|p| bytes[p]);
        let after = bytes.get(end);
        if end - start >= LONG_NUMBER && matches!(before, Some(b' ' | b'[' | b'-')) && matches!(after, Some(b' ' | b']' | b'/' | b'>' | b'\r' | b'\n')) {
            let number = &mut out.to_mut()[start..end];
            number.fill(b'0');
            let tail = number.len() - 5;
            number[tail..].fill(b'9');
        }
        i = end + LONG_NUMBER;
    }
    out
}

/// Repairs what makes the reader panic, or lose the text, on fonts that other programs can read.
fn repair_fonts(doc: &mut Document) {
    let mut cmaps = BTreeSet::new();
    let mut widths = vec![];
    for (id, object) in &doc.objects {
        let Object::Dictionary(font) = object else { continue };
        if let Ok(cmap) = font.get(b"ToUnicode").and_then(Object::as_reference) {
            cmaps.insert(cmap);
        }
        if let Some(new) = repaired_widths(doc, font) {
            widths.push((*id, new));
        }
    }
    for (id, (first, last, list)) in widths {
        if let Ok(font) = doc.get_dictionary_mut(id) {
            font.set("FirstChar", first);
            font.set("LastChar", last);
            font.set("Widths", list);
        }
    }
    for id in cmaps {
        let Ok(stream) = doc.get_object_mut(id).and_then(Object::as_stream_mut) else { continue };
        if let Some(cmap) = stream.get_plain_content().ok().and_then(|c| cmap_sections(&c)) {
            stream.set_plain_content(cmap);
        }
    }
}

/// The first and last character of a font and the list of widths, if the reader would panic on what the font says.
fn repaired_widths(doc: &Document, font: &Dictionary) -> Option<(i64, i64, Vec<Object>)> {
    let first = font.get_deref(b"FirstChar", doc).ok()?.as_i64().ok()?;
    let last = font.get_deref(b"LastChar", doc).ok()?.as_i64().ok()?;
    let list = font.get_deref(b"Widths", doc).ok()?.as_array().ok()?;
    if font.get_deref(b"Subtype", doc).ok()?.as_name().ok()? == b"Type3" {
        // The text can have characters that a Type 3 font does not draw, such as a space. They have no width.
        let mut all = vec![Object::Integer(0); 256];
        for (code, width) in (usize::try_from(first).ok()?..256).zip(list) {
            all[code] = width.clone();
        }
        return Some((0, 255, all));
    }
    // The list is what counts.
    let end = first + list.len() as i64 - 1;
    (end != last).then(|| (first, end, list.clone()))
}

/// Only the tables of a character map, without its header. The parser stops without an error at the first thing that it
/// does not know, and then the font has no characters: calibre writes a name without its slash in the header.
/// Nothing if there are no tables, or if one has no end.
fn cmap_sections(cmap: &[u8]) -> Option<Vec<u8>> {
    let find = |from: usize, word: &[u8]| cmap[from..].windows(word.len()).position(|w| w == word).map(|p| from + p);
    let mut out = vec![];
    let mut at = 0;
    while let Some(begin) = find(at, b"begin") {
        at = begin + 5;
        let Some(kind) = ["codespacerange", "bfchar", "bfrange", "cidchar", "cidrange"].iter().find(|k| cmap[at..].starts_with(k.as_bytes())) else { continue };
        let before = cmap[..begin].trim_ascii_end();
        let digits = before.iter().rev().take_while(|b| b.is_ascii_digit()).count();
        let end_word = format!("end{kind}");
        let end = find(at, end_word.as_bytes())? + end_word.len();
        out.extend(&before[before.len() - digits..]);
        out.push(b' ');
        out.extend(&cmap[begin..end]);
        out.push(b'\n');
        at = end;
    }
    (!out.is_empty()).then_some(out)
}

/// Replaces each font that makes the reader panic by one that has no characters.
fn mute_bad_fonts(doc: &mut Document) {
    let fonts: Vec<ObjectId> = doc
        .objects
        .iter()
        .filter(|(_, o)| o.as_dict().is_ok_and(|d| d.has_type(b"Font") && !d.get(b"Subtype").and_then(Object::as_name).is_ok_and(|s| s.starts_with(b"CIDFont"))))
        .map(|(id, _)| *id)
        .collect();
    // A page that shows every character of one font.
    let all: String = (0..=255).map(|c| format!("{c:02x}")).collect();
    let content = doc.add_object(Stream::new(Dictionary::new(), format!("BT /F 1 Tf <{all}> Tj ET").into_bytes()));
    for font in fonts {
        let page = doc.add_object(dictionary! {
            "Type" => "Page",
            "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
            "Contents" => content,
        });
        if !read_page(doc, page, Limits::NONE).complete {
            let descendant = dictionary! { "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "None", "FontDescriptor" => Dictionary::new() };
            let mute = dictionary! {
                "Type" => "Font",
                "Subtype" => "Type0",
                "BaseFont" => "None",
                "Encoding" => "Identity-H",
                "DescendantFonts" => vec![Object::Dictionary(descendant)],
            };
            doc.set_object(font, mute);
        }
    }
}

// ---------------------------------------------------------------- title and excerpt

fn info_title(doc: &Document) -> Option<String> {
    let info = doc.trailer.get(b"Info").ok()?;
    let (_, info) = doc.dereference(info).ok()?;
    let title = info.as_dict().ok()?.get(b"Title").ok()?;
    let (_, title) = doc.dereference(title).ok()?;
    clean_title(title)
}

fn clean_title(obj: &Object) -> Option<String> {
    let title = pdf_extract::decode_text_string(obj).ok()?;
    let title = collapse(&title.replace('\0', ""));
    (!title.is_empty()).then_some(title)
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first `max` characters, cut at a word boundary.
pub fn excerpt(text: &str, max: usize) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    if text.chars().count() <= max {
        return Some(text.to_string());
    }
    let cut: String = text.chars().take(max).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > max / 2 => &cut[..i],
        _ => cut.as_str(),
    };
    Some(format!("{}…", cut.trim_end_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdf_extract::StringFormat;

    #[test]
    fn excerpt_cuts_at_a_word() {
        assert_eq!(excerpt("", 10), None);
        assert_eq!(excerpt("short text", 280).as_deref(), Some("short text"));
        assert_eq!(excerpt("one two three four", 12).as_deref(), Some("one two…"));
    }

    #[test]
    fn titles_are_decoded_and_blank_titles_ignored() {
        let utf16: Vec<u8> = [0xFE, 0xFF].into_iter().chain("Über".encode_utf16().flat_map(|u| u.to_be_bytes())).collect();
        assert_eq!(clean_title(&Object::String(utf16, StringFormat::Hexadecimal)).as_deref(), Some("Über"));
        assert_eq!(clean_title(&Object::String(b"  A  paper ".to_vec(), StringFormat::Literal)).as_deref(), Some("A paper"));
        assert_eq!(clean_title(&Object::String(b"   ".to_vec(), StringFormat::Literal)), None);
    }

    const HELVETICA: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";
    /// Has no `BaseFont`, which the reader does not accept.
    const BAD_FONT: &str = "<< /Type /Font /Subtype /TrueType >>";

    /// A PDF with these pages. The fonts are `/F0`, `/F1` and so on. `more` has objects from number 1000 on.
    fn pdf(fonts: &[&str], pages: &[&str], more: &[&str]) -> Vec<u8> {
        let names: String = (0..fonts.len()).map(|n| format!("/F{n} {} 0 R ", 100 + n)).collect();
        let kids: String = (0..pages.len()).map(|n| format!("{} 0 R ", 200 + n)).collect();
        let mut objects = vec![
            (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
            (2, format!("<< /Type /Pages /Count {} /Kids [{kids}] /MediaBox [0 0 600 800] /Resources << /Font << {names} >> /XObject << /X 1000 0 R >> >> >>", pages.len())),
        ];
        objects.extend(fonts.iter().enumerate().map(|(n, f)| (100 + n, f.to_string())));
        for (n, page) in pages.iter().enumerate() {
            objects.push((200 + n, format!("<< /Type /Page /Parent 2 0 R /Contents {} 0 R >>", 500 + n)));
            objects.push((500 + n, stream("", page)));
        }
        objects.extend(more.iter().enumerate().map(|(n, o)| (1000 + n, o.to_string())));
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut table = "xref\n0 1\n0000000000 65535 f \n".to_string();
        for (n, object) in &objects {
            table += &format!("{n} 1\n{:010} 00000 n \n", out.len());
            out.extend(format!("{n} 0 obj\n{object}\nendobj\n").bytes());
        }
        let start = out.len();
        out.extend(format!("{table}trailer\n<< /Size 2000 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n").bytes());
        out
    }

    fn stream(entries: &str, content: &str) -> String {
        format!("<< {entries} /Length {} >>\nstream\n{content}\nendstream", content.len())
    }

    /// The text, the pages and the pages that failed.
    fn text(pdf: Vec<u8>) -> (String, usize, usize) {
        let t = extract(&pdf).unwrap();
        (t.text, t.pages, t.failed_pages)
    }

    #[test]
    fn a_normal_pdf_is_read_in_one_go() {
        let file = pdf(&[HELVETICA], &["BT /F0 12 Tf 50 700 Td (One two) Tj 0 -40 Td (three.) Tj ET", "BT /F0 12 Tf 50 700 Td (Page two) Tj ET", ""], &[]);
        assert_eq!(text(file), ("One two three. Page two".into(), 3, 0));
    }

    /// The HTML of the text view, from the bytes of a PDF.
    fn article(pdf: Vec<u8>) -> String {
        let t = extract(&pdf).unwrap();
        crate::reflow::reflow(t.pieces, &t.heights, t.cut, 10_000).unwrap().html.replace('\n', "")
    }

    #[test]
    fn the_places_of_the_text() {
        let widths = format!("<< /Type /Font /Subtype /TrueType /BaseFont /X /Encoding /WinAnsiEncoding /FirstChar 32 /LastChar 126 /Widths [{}] >>", "500 ".repeat(95));
        let page = "BT /F0 10 Tf 50 700 Td (Two words) Tj 0 -12 Td (go on here) Tj 0 -40 Td (Next one.) Tj ET BT 0 10 -10 0 20 300 Tm /F0 1 Tf (arXiv) Tj ET";
        // The right page after a bad one, which is read alone.
        assert_eq!(
            article(pdf(&[&widths], &[page, "/X Do", page], &[])),
            "<span data-page=\"1\" data-height=\"800\"></span><p>Two words go on here</p><p>Next one.</p><span data-page=\"2\" data-height=\"800\" data-empty=\"1\"></span>\
             <span data-page=\"3\" data-height=\"800\"></span><p>Two words go on here</p><p>Next one.</p>"
        );
    }

    #[test]
    fn the_height_of_a_page_as_it_is_shown() {
        let height = |entries: &str| {
            let mut doc = Document::with_version("1.4");
            let tree = doc.add_object(Dictionary::new());
            let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => tree });
            let mut dict = Dictionary::new();
            for part in entries.split(';').filter(|p| !p.is_empty()) {
                let (key, value) = part.split_once(' ').unwrap();
                let numbers: Vec<Object> = value.split(' ').map(|n| Object::Integer(n.parse().unwrap())).collect();
                dict.set(key, if numbers.len() == 1 { numbers[0].clone() } else { Object::Array(numbers) });
            }
            doc.set_object(tree, dict);
            shown_height(&doc, page)
        };
        assert_eq!(height("MediaBox 0 0 600 800"), 800);
        assert_eq!(height("MediaBox 0 0 600 800;Rotate 90"), 600);
        assert_eq!(height("MediaBox 0 0 600 800;CropBox 10 100 590 900"), 700);
        assert_eq!(height("MediaBox 0 800 600 0"), 800);
        assert_eq!(height(""), 0);
    }

    #[test]
    fn a_bad_page_does_not_take_the_others_along() {
        let bad = "BT /F0 12 Tf 50 700 Td (before) Tj ET /X Do BT /F0 12 Tf 50 600 Td (after) Tj ET";
        let good = "BT /F0 12 Tf 50 700 Td (good) Tj ET";
        // `/X` does not exist.
        assert_eq!(text(pdf(&[HELVETICA], &[good, bad, good], &[])), ("good before good".into(), 3, 1));
    }

    #[test]
    fn a_page_that_is_read_twice_keeps_its_place_when_the_text_is_cut() {
        let bad = "BT /F1 12 Tf 50 700 Td (x) Tj ET BT /F0 12 Tf 50 600 Td (body text) Tj ET";
        let mut doc = Document::load_mem(&pdf(&[HELVETICA, BAD_FONT], &[bad, bad], &[])).unwrap();
        let pages: Vec<ObjectId> = doc.page_iter().collect();
        let (text, failed, pieces, cut) = read_page_by_page(&mut doc, &pages);
        assert_eq!((collapse(&text).as_str(), failed, cut), ("body text body text", 2, false));
        assert!(pieces.iter().all(|p| !p.is_empty()));
        // Room for one page only.
        let few = read_page(&mut doc, pages[0], Limits { text: 4, pieces: 10 });
        assert!(few.cut && few.text.contains("body text"));
    }

    #[test]
    fn text_far_outside_of_the_page_is_left_out() {
        let page = "BT /F0 12 Tf 50 700 Td (Here) Tj ET BT /F0 12 Tf 1000000000 700 Td (far) Tj ET BT /F0 12 Tf 50 -99999 Td (below) Tj ET";
        assert_eq!(article(pdf(&[HELVETICA], &[page], &[])), "<span data-page=\"1\" data-height=\"800\"></span><p>Here</p>");
        // The search still has it.
        assert!(text(pdf(&[HELVETICA], &[page], &[])).0.contains("far"));
    }

    #[test]
    fn a_bad_font_does_not_hide_the_other_text_of_the_page() {
        let page = "BT /F1 12 Tf 50 700 Td (header) Tj ET BT /F0 12 Tf 50 600 Td (body text) Tj ET";
        assert_eq!(text(pdf(&[HELVETICA, BAD_FONT], &[page, page], &[])), ("body text body text".into(), 2, 2));
        assert_eq!(text(pdf(&[BAD_FONT], &["BT /F0 12 Tf 50 600 Td (x) Tj ET"], &[])), (String::new(), 1, 1));
    }

    #[test]
    fn a_type_3_font_without_all_widths() {
        let font = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] /CharProcs << >> \
            /Encoding << /Type /Encoding /Differences [65 /A /B] >> /FirstChar 65 /LastChar 66 /Widths [1 1] >>";
        assert_eq!(text(pdf(&[font], &["BT /F0 12 Tf 50 700 Td (A0B) Tj ET"], &[])), ("A0B".into(), 1, 0));
    }

    #[test]
    fn a_character_map_with_a_bad_header() {
        let font = "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /ToUnicode 1000 0 R /DescendantFonts \
            [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /X /FontDescriptor << >> >>] >>";
        let cmap = |name: &str| {
            let map = format!("/CIDInit /ProcSet findresource begin\nbegincmap\n/CMapName {name} def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
                1 beginbfchar\n<0003> <0048>\nendbfchar\n1 beginbfrange\n<0004> <0005> <0069>\nendbfrange\nendcmap\n");
            stream("", &map)
        };
        for name in ["/Some-Name-cmap", "Some-Name-cmap"] {
            assert_eq!(text(pdf(&[font], &["BT /F0 12 Tf 50 700 Td <000300040005> Tj ET"], &[&cmap(name)])), ("Hij".into(), 1, 0), "{name}");
        }
        assert_eq!(cmap_sections(b"begincmap endcmap"), None);
        assert_eq!(cmap_sections(b"1 beginbfchar <00> <0041>"), None);
    }

    #[test]
    fn numbers_that_are_too_long() {
        let long = "1".repeat(309);
        let form = stream(&format!("/Type /XObject /Subtype /Form /BBox [-{long} -{long} {long} {long}]"), "BT /F0 12 Tf 50 700 Td (inside) Tj ET");
        assert_eq!(text(pdf(&[HELVETICA], &["/X Do"], &[&form])), ("inside".into(), 1, 0));

        let short = format!("[{}]", "1".repeat(38));
        let line = format!("stream\n{long}\nendstream ({long}) <{long}> {long}.5 ");
        for same in [short.as_str(), line.as_str(), long.as_str(), ""] {
            assert!(matches!(shorten_numbers(same.as_bytes()), Cow::Borrowed(_)), "{same}");
        }
        for n in 39..120 {
            let s = format!("[{} 7]", "1".repeat(n));
            assert_eq!(String::from_utf8_lossy(&shorten_numbers(s.as_bytes())), format!("[{}99999 7]", "0".repeat(n - 5)));
        }
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(std::panic::catch_unwind(|| extract(b"%PDF-1.4 this is not a pdf")).map(|r| r.is_err()).unwrap_or(true));
    }
}
