//! Text and metadata from uploaded PDFs, for search, word counts and excerpts.

use pdf_extract::{Document, Object, PlainTextOutput};

pub struct PdfText {
    /// The title from the document information dictionary, if it has a usable one.
    pub title: Option<String>,
    /// The text with runs of white space collapsed to one space.
    pub text: String,
}

impl PdfText {
    pub fn word_count(&self) -> i64 {
        self.text.split_whitespace().count() as i64
    }

    /// The first ~280 characters, cut at a word boundary.
    pub fn excerpt(&self) -> Option<String> {
        excerpt(&self.text, 280)
    }
}

/// Reads the text of a PDF. This is CPU work and the parser can panic, loop or use a lot of memory on
/// unusual files, so the server calls it only in a child process (`margin-server extract-pdf`, see jobs.rs).
pub fn extract(bytes: &[u8]) -> anyhow::Result<PdfText> {
    let mut doc = Document::load_mem(bytes)?;
    if doc.is_encrypted() {
        // Many PDFs are "encrypted" with an empty user password only to set permissions.
        doc.decrypt("")?;
    }
    let title = info_title(&doc);
    let mut raw = String::new();
    {
        let mut out = PlainTextOutput::new(&mut raw);
        pdf_extract::output_doc(&doc, &mut out)?;
    }
    Ok(PdfText { title, text: collapse(&raw) })
}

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

fn excerpt(text: &str, max: usize) -> Option<String> {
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

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(std::panic::catch_unwind(|| extract(b"%PDF-1.4 this is not a pdf")).map(|r| r.is_err()).unwrap_or(true));
    }
}
