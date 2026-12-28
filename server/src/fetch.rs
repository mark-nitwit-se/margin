//! Fetches what is at the address of a page: the HTML of a page, or a PDF.
//!
//! The first bytes decide what an answer is, because sites give wrong types. A page is held in memory, up to `MAX_PAGE`. A PDF is not:
//! the caller chooses if it is downloaded at all, and it goes to the disk as it arrives. What is neither never becomes the text of a
//! document.

use crate::blobs::{self, Incoming};
use crate::net::{self, Fetcher};
use anyhow::{Context, Result};
use dom_smoothie::dom_query::Document;
use std::path::Path;
use std::time::Duration;
use tokio::time::{timeout_at, Instant};

/// The largest page. Compressed answers count with their real size.
pub const MAX_PAGE: usize = 20 * 1024 * 1024;
/// The largest feed, with the same way to count. Feeds with full articles or years of episodes have a few MB. Many feeds are read one
/// after the other, and the parser needs several times the size in memory, so this is less than for a page.
pub const MAX_FEED: usize = 10 * 1024 * 1024;
/// The time for a page.
const PAGE_TIME: Duration = Duration::from_secs(30);
/// The largest PDF from a link. An upload can be larger: there the user has the file, and sees how long it takes.
pub const MAX_PDF: u64 = 100 * 1024 * 1024;
/// A download of a PDF ends when fewer than `LEAST` bytes came in one `WINDOW`, and after `PDF_TIME` in any case. There is one worker,
/// and a slow site must not hold it up for long.
const LEAST: u64 = 100 * 1024;
#[cfg(not(test))]
const WINDOW: Duration = Duration::from_secs(15);
#[cfg(test)]
const WINDOW: Duration = Duration::from_secs(1);
#[cfg(not(test))]
const PDF_TIME: Duration = Duration::from_secs(600);
#[cfg(test)]
const PDF_TIME: Duration = Duration::from_millis(3500);
/// No PDF is fetched when the disk of the data folder has less space than this. The database can be on the same disk.
const LEAST_SPACE: u64 = 2 * 1024 * 1024 * 1024;

/// Why an answer is of no use, apart from the errors of the connection and of the site.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unusable {
    PageTooLarge,
    FeedTooLarge,
    PdfTooLarge,
    /// Neither a page nor a PDF, such as an image or a ZIP file.
    NoPage,
    TooSlow,
    /// A PDF that came too slowly. Another attempt would take as long again.
    PdfTooSlow,
    /// The disk of this server is almost full.
    NoSpace,
    /// The PDF ended before its time, or it could not be written here.
    Broken,
}

impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unusable::PageTooLarge => write!(f, "This page is too large. Margin reads pages up to {} MB.", MAX_PAGE / (1024 * 1024)),
            Unusable::FeedTooLarge => {
                write!(f, "What is at this address is too large for a feed. Margin reads feeds up to {} MB.", MAX_FEED / (1024 * 1024))
            }
            Unusable::PdfTooLarge => write!(
                f,
                "This PDF is larger than {} MB, so Margin does not fetch it. Download it yourself and upload the file.",
                MAX_PDF / (1024 * 1024)
            ),
            Unusable::NoPage => f.write_str("This address is a file that Margin cannot read. It reads web pages and PDFs."),
            Unusable::TooSlow => f.write_str("The site took too long to answer."),
            Unusable::PdfTooSlow => {
                f.write_str("The site sent this PDF too slowly, so Margin stopped. Download it yourself and upload the file.")
            }
            Unusable::NoSpace => f.write_str("Margin did not fetch this PDF, because the disk of the server is almost full."),
            Unusable::Broken => f.write_str("Margin could not store the PDF."),
        }
    }
}

impl std::error::Error for Unusable {}

impl Unusable {
    /// A new attempt soon can help.
    pub fn can_pass(self) -> bool {
        matches!(self, Unusable::TooSlow | Unusable::Broken)
    }

    /// It says something of this moment, and not of what is at the address.
    pub fn is_of_now(self) -> bool {
        self.can_pass() || matches!(self, Unusable::PdfTooSlow | Unusable::NoSpace)
    }
}

/// True for the start of a PDF file.
pub fn is_pdf(bytes: &[u8]) -> bool {
    bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes).trim_ascii_start().starts_with(b"%PDF-")
}

/// True if this is not text: it begins with something else than a tag, and near its start there is a NUL, or more than a tenth is no
/// text. That is a control character that no text has (those of the MIME sniffing standard of browsers), or a byte that is not valid
/// UTF-8, also one that was replaced already. A few of them say nothing: old texts have some, and so has one in another encoding.
pub fn is_binary(bytes: &[u8]) -> bool {
    let start = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes).trim_ascii_start();
    if is_pdf(bytes) || start.starts_with(b"<") {
        return is_pdf(bytes);
    }
    let start = String::from_utf8_lossy(&start[..start.len().min(1445)]);
    let odd = start.chars().filter(|c| matches!(c, '\0'..='\x08' | '\x0b' | '\x0e'..='\x1a' | '\x1c'..='\x1f' | '\u{fffd}')).count();
    start.contains('\0') || (odd > 3 && odd * 10 > start.chars().count())
}

/// If there is space for a PDF from a link. Where a system does not say it, there is.
pub fn has_space(data_dir: &Path) -> bool {
    free_space(data_dir).is_none_or(|free| free >= LEAST_SPACE)
}

/// The bytes that this process can still write to the disk of a folder.
#[cfg(unix)]
fn free_space(folder: &Path) -> Option<u64> {
    let disk = rustix::fs::statvfs(folder).ok()?;
    disk.f_bavail.checked_mul(disk.f_frsize)
}

#[cfg(not(unix))]
fn free_space(_: &Path) -> Option<u64> {
    None
}

pub enum Body {
    Html(String),
    Pdf(PdfAnswer),
}

pub struct Fetched {
    /// The address that answered.
    pub url: String,
    pub body: Body,
}

/// A PDF whose first bytes are here. The rest comes with `save`, and never if this value is dropped.
pub struct PdfAnswer {
    head: Vec<u8>,
    rest: reqwest::Response,
    until: Instant,
}

impl PdfAnswer {
    /// Downloads the PDF to a temporary file.
    pub async fn save(mut self, data_dir: &Path) -> Result<Incoming> {
        // Only to save the traffic: this is the length of what is not here yet. The size that counts is that of what arrives.
        if self.rest.content_length().is_some_and(|n| n + self.head.len() as u64 > MAX_PDF) {
            return Err(Unusable::PdfTooLarge.into());
        }
        let failed = |e: blobs::WriteError| match e {
            blobs::WriteError::TooLarge => Unusable::PdfTooLarge,
            blobs::WriteError::Disk(e) => {
                tracing::error!("could not write a PDF: {e}");
                Unusable::Broken
            }
        };
        let mut file = Incoming::create(data_dir, MAX_PDF).map_err(|e| failed(e.into()))?;
        file = file.write_async(self.head).await.map_err(failed)?;
        let (mut window, mut came) = (Instant::now() + WINDOW, 0);
        loop {
            // No piece is lost when the time comes first.
            match timeout_at(window.min(self.until), self.rest.chunk()).await {
                Ok(chunk) => {
                    let Some(chunk) = chunk? else { return Ok(file) };
                    came += chunk.len() as u64;
                    file = file.write_async(chunk).await.map_err(failed)?;
                }
                Err(_) if Instant::now() >= self.until => return Err(Unusable::PdfTooSlow.into()),
                Err(_) => {}
            }
            // Also while pieces come all the time.
            let now = Instant::now();
            if now >= self.until || (now >= window && came < LEAST) {
                return Err(Unusable::PdfTooSlow.into());
            }
            if now >= window {
                (window, came) = (now + WINDOW, 0);
            }
        }
    }
}

/// Fetches an address. Follows HTML "meta refresh" redirects too, which the HTTP client does not see.
pub async fn fetch(http: &Fetcher, url: &str) -> Result<Fetched> {
    let mut url = url.to_string();
    for _ in 0..3 {
        let started = Instant::now();
        let request = http
            .get(&url)?
            // For the whole answer, and never the first to come: a page has less time (below), and a PDF has its own rule (`save`).
            .timeout(PDF_TIME + PAGE_TIME)
            .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
            .header("Accept-Language", "en-US,en;q=0.9");
        let page_end = started + PAGE_TIME;
        let mut resp = timeout_at(page_end, request.send()).await.map_err(|_| Unusable::TooSlow)?.context("request failed")?;
        resp = resp.error_for_status().context("the site returned an error")?;
        let final_url = resp.url().to_string();
        let says_pdf = resp
            .headers()
            .get("content-type")
            .and_then(|t| t.to_str().ok())
            .is_some_and(|t| t.to_ascii_lowercase().starts_with(blobs::PDF));
        let mut bytes = vec![];
        let mut known = false;
        loop {
            // The start of a PDF can take too long already.
            let late = |_| if is_pdf(&bytes) { Unusable::PdfTooSlow } else { Unusable::TooSlow };
            let chunk = timeout_at(page_end, resp.chunk()).await.map_err(late)?.context("could not read the page")?;
            let end = chunk.is_none();
            bytes.extend_from_slice(&chunk.unwrap_or_default());
            // A piece can be shorter than what the check needs.
            if !known && (end || bytes.len() >= 2048) {
                // Readers accept something before the start of a PDF. What only says that it is a PDF is often a page with an error.
                let later = || bytes.windows(5).take(1024).any(|w| w == b"%PDF-");
                if is_pdf(&bytes) || (says_pdf && later()) {
                    return Ok(Fetched {
                        url: final_url,
                        body: Body::Pdf(PdfAnswer { head: bytes, rest: resp, until: started + PDF_TIME }),
                    });
                }
                if is_binary(&bytes) {
                    return Err(Unusable::NoPage.into());
                }
                known = true;
            }
            if bytes.len() > MAX_PAGE {
                return Err(Unusable::PageTooLarge.into());
            }
            if end {
                break;
            }
        }
        let html = String::from_utf8_lossy(&bytes).into_owned();
        match meta_refresh(&html, &final_url) {
            Some(next) if next != final_url => url = next,
            _ => return Ok(Fetched { url: final_url, body: Body::Html(html) }),
        }
    }
    anyhow::bail!("too many redirects")
}

fn meta_refresh(html: &str, base: &str) -> Option<String> {
    if html.len() > 20_000 {
        return None;
    }
    let doc = Document::from(html);
    let content = doc.select(r#"meta[http-equiv="refresh" i]"#).attr("content")?.to_string();
    let idx = content.to_lowercase().find("url=")?;
    let target = content[idx + 4..].trim().trim_matches(['"', '\'']);
    url::Url::parse(base).ok()?.join(target).ok().map(|u| u.to_string())
}

/// Turns a fetch error into a sentence for the user, and says whether a new attempt can help.
pub fn classify_fetch_error(e: &anyhow::Error) -> (String, bool) {
    if let Some(refused) = net::refused(e) {
        return (refused.to_string(), false);
    }
    if let Some(unusable) = e.downcast_ref::<Unusable>() {
        return (unusable.to_string(), unusable.can_pass());
    }
    if let Some(re) = e.downcast_ref::<reqwest::Error>() {
        if let Some(status) = re.status() {
            let code = status.as_u16();
            return match code {
                429 => ("The site asked Margin to slow down (429). Try again later.".into(), true),
                500..=599 => (format!("The site had a problem ({code}). Try again later."), true),
                404 | 410 => (format!("The page was not found ({code})."), false),
                401 | 403 => (format!("The site did not let Margin read this page ({code})."), false),
                _ => (format!("The site returned an error ({code})."), false),
            };
        }
        if re.is_timeout() {
            return ("The site took too long to answer.".into(), true);
        }
        if re.is_connect() {
            return ("Margin could not connect to the site.".into(), true);
        }
        return ("Margin could not download the page.".into(), true);
    }
    ("Margin could not download the page.".into(), false)
}

/// A title for a PDF from its address: the name of the file, as for an upload.
pub fn file_title(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let name = url.path_segments()?.rfind(|s| !s.is_empty())?;
    let name = percent_encoding::percent_decode_str(name).decode_utf8_lossy().into_owned();
    Some(blobs::title_of_file(&name)).filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_a_page_and_what_is_not() {
        for (bytes, pdf, binary) in [
            (&b"%PDF-1.7\n%\xe2\xe3"[..], true, true),
            (b"\xef\xbb\xbf \r\n%PDF-1.4", true, true),
            (b"%PDF", false, false),
            (b"<p>%PDF-1.7 is how a PDF begins</p>", false, false),
            (b"PK\x03\x04\x14\x00", false, true),
            (b"\x89PNG\r\n\x1a\n\0\0", false, true),
            (b"<html>\x01\0</html>", false, false),
            (b"  <!doctype html>", false, false),
            (b"Plain text\twith\x0c a page break\r\n and \x1b[1m", false, false),
            (b"caf\xe9", false, false),
            (b"", false, false),
            (b"\x1f\x8b\x08\x01\x02\x03\x04", false, true),
        ] {
            assert_eq!((is_pdf(bytes), is_binary(bytes)), (pdf, binary), "{}", String::from_utf8_lossy(bytes));
        }
    }

    #[test]
    fn a_text_can_have_a_few_odd_characters() {
        let text = |odd: usize, all: usize| [vec![8; odd], vec![b'x'; all - odd]].concat();
        for (bytes, binary) in [
            (text(1, 5), false),
            (text(3, 5), false),
            (text(10, 100), false),
            (text(11, 100), true),
            // What comes later does not count.
            ([vec![b'x'; 1445], vec![0; 100]].concat(), false),
            ([vec![b'x'; 1444], vec![0; 100]].concat(), true),
            // A text with accents in Latin-1, and a file that a client turned into text, without its NUL characters.
            (b"Le caf\xe9 est ferm\xe9 le soir, \xe0 cause de la mar\xe9e haute et du vent fort.".to_vec(), false),
            ("\u{fffd}PNG\r\n\x1a\n\rIHDR\u{fffd}\u{fffd}\u{fffd}\x08\u{fffd}abc".into(), true),
        ] {
            assert_eq!(is_binary(&bytes), binary, "{}", String::from_utf8_lossy(&bytes[..bytes.len().min(80)]));
        }
    }

    #[test]
    fn the_space_of_a_disk() {
        let here = std::env::temp_dir();
        assert_eq!(free_space(&here).is_some(), cfg!(unix));
        assert_eq!(has_space(&here), free_space(&here).is_none_or(|n| n >= LEAST_SPACE));
        // Nothing is known, so the download decides.
        assert!(has_space(&here.join("not there").join("at all")));
    }

    #[test]
    fn titles_from_addresses() {
        for (url, title) in [
            ("https://x.example.com/files/Annual_Report-2025.pdf?dl=1#p", Some("Annual Report 2025")),
            ("https://x.example.com/a%20b%2Fc.PDF", Some("a b/c")),
            ("https://x.example.com/pdf/1706.03762v7", Some("1706.03762v7")),
            ("https://x.example.com/papers/", Some("papers")),
            ("https://x.example.com/", None),
            ("https://x.example.com/.pdf", None),
        ] {
            assert_eq!(file_title(url).as_deref(), title, "{url}");
        }
    }
}
