//! Reads the export files of other read-later apps and feed readers.
//!
//! The format is found from the content, not only from the file name. Parsing is pure: bytes in, a list of
//! links and feeds out, with no database and no network, so that each format can be tested on its own.
//! A row that cannot be read is counted and skipped. One bad row never fails the whole file.

use crate::{address, exports};
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use std::collections::{HashMap, HashSet};
use std::io::Read;

/// The largest file that the server accepts.
pub const MAX_FILE: usize = 50 * 1024 * 1024;
/// The most entries of a ZIP file that are looked at, and the most bytes read from all of them.
const MAX_ZIP_ENTRIES: usize = 1000;
const MAX_ZIP_TOTAL: u64 = 200 * 1024 * 1024;
/// The largest ZIP file with saved content. The tests use a small limit, so that they do not have to write 2 GB.
pub const MAX_CONTENT: u64 = if cfg!(test) { 256 * 1024 } else { 2 * 1024 * 1024 * 1024 };
/// The most entries of a content ZIP that are looked at. The pages of later ones are fetched from the web.
pub const MAX_CONTENT_ENTRIES: usize = 50_000;

pub const SUPPORTED: &str =
    "OPML (feeds), a CSV export of Margin, Pocket (ZIP, CSV or HTML), Instapaper CSV, Raindrop.io CSV, Readwise Reader CSV, a CSV with a url column, browser bookmarks (HTML), or a text file with one link per line";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Opml,
    Pocket,
    Instapaper,
    Raindrop,
    Readwise,
    /// The CSV of `exports.rs`.
    Margin,
    Csv,
    Bookmarks,
    Text,
}

impl Format {
    /// In the order of the enum.
    const ALL: [Format; 9] = [
        Format::Opml,
        Format::Pocket,
        Format::Instapaper,
        Format::Raindrop,
        Format::Readwise,
        Format::Margin,
        Format::Csv,
        Format::Bookmarks,
        Format::Text,
    ];

    /// The format with this `id`, as an import has it in the database.
    pub fn of(id: &str) -> Option<Format> {
        Self::ALL.into_iter().find(|f| f.id() == id)
    }

    pub fn id(self) -> &'static str {
        match self {
            Format::Opml => "opml",
            Format::Pocket => "pocket",
            Format::Instapaper => "instapaper",
            Format::Raindrop => "raindrop",
            Format::Readwise => "readwise",
            Format::Margin => "margin",
            Format::Csv => "csv",
            Format::Bookmarks => "bookmarks",
            Format::Text => "text",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Opml => "OPML",
            Format::Pocket => "Pocket",
            Format::Instapaper => "Instapaper",
            Format::Raindrop => "Raindrop.io",
            Format::Readwise => "Readwise Reader",
            Format::Margin => "Margin",
            Format::Csv => "CSV",
            Format::Bookmarks => "Browser bookmarks",
            Format::Text => "List of links",
        }
    }
}

/// Where a link goes. `Unread` goes to the location that the user chooses for the import.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Unread,
    Inbox,
    Later,
    Shortlist,
    Archive,
}

impl Place {
    pub fn location(self) -> Option<&'static str> {
        match self {
            Place::Unread => None,
            Place::Inbox => Some("inbox"),
            Place::Later => Some("later"),
            Place::Shortlist => Some("shortlist"),
            Place::Archive => Some("archive"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub url: String,
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub note: Option<String>,
    pub saved_at: Option<DateTime<Utc>>,
    pub place: Place,
    pub image: Option<String>,
    /// The id of the document in the other app. The names in the content ZIP of Readwise Reader end with it.
    pub source_id: Option<String>,
    /// How much of the document is read, from 0 to 1.
    pub progress: Option<f64>,
    pub seen: Option<bool>,
}

impl Item {
    fn new(url: String) -> Self {
        Item {
            url,
            title: None,
            tags: vec![],
            note: None,
            saved_at: None,
            place: Place::Unread,
            image: None,
            source_id: None,
            progress: None,
            seen: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FeedItem {
    pub url: String,
    pub title: Option<String>,
    pub folder: Option<String>,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub format: Option<Format>,
    pub items: Vec<Item>,
    pub feeds: Vec<FeedItem>,
    /// Rows with no address that Margin can save.
    pub invalid: usize,
    /// Rows whose address came earlier in the same file.
    pub duplicates: usize,
    /// Rows that are not saved links, such as the feed items and books of a Readwise Reader export.
    pub ignored: usize,
}

impl Parsed {
    fn push_item(&mut self, seen: &mut HashSet<String>, raw_url: &str, f: impl FnOnce(&mut Item)) {
        let Some(url) = clean_url(raw_url) else {
            self.invalid += 1;
            return;
        };
        if !seen.insert(address::key(&url)) {
            self.duplicates += 1;
            return;
        }
        let mut item = Item::new(url);
        f(&mut item);
        item.title = item.title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        item.note = item.note.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        item.image = item.image.and_then(|i| clean_url(&i));
        let mut tags: Vec<String> = vec![];
        for t in item.tags.drain(..) {
            let t = t.trim().to_lowercase();
            if !t.is_empty() && !tags.contains(&t) {
                tags.push(t);
            }
        }
        item.tags = tags;
        self.items.push(item);
    }
}

/// An absolute http(s) address, or nothing.
fn clean_url(raw: &str) -> Option<String> {
    let s = raw.trim().trim_matches('"').trim();
    if !(s.starts_with("http://") || s.starts_with("https://") || s.starts_with("HTTP://") || s.starts_with("HTTPS://")) {
        return None;
    }
    let u = url::Url::parse(s).ok()?;
    u.host_str()?;
    // The text as the user saved it, so that it matches a document saved by hand.
    Some(s.to_string())
}

/// Reads an export file. Fails only when the file is in no format that Margin knows.
pub fn parse(bytes: &[u8], filename: &str) -> Result<Parsed, String> {
    if bytes.starts_with(b"PK\x03\x04") {
        return parse_zip(bytes, MAX_ZIP_TOTAL);
    }
    let text = decode(bytes);
    let mut out = Parsed::default();
    let mut seen = HashSet::new();
    let format = parse_text(&text, filename, &mut out, &mut seen)?;
    out.format = Some(format);
    Ok(out)
}

fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

fn unknown() -> String {
    format!("Margin does not know the format of this file. Use one of these: {SUPPORTED}.")
}

fn parse_text(text: &str, filename: &str, out: &mut Parsed, seen: &mut HashSet<String>) -> Result<Format, String> {
    // First, because a title or a note near the start can have any text in it, such as `<opml`.
    if is_margin_csv(text) {
        return parse_csv(text, out, seen).ok_or_else(unknown);
    }
    let head: String = text.chars().take(4096).collect::<String>().to_lowercase();
    let name = filename.to_lowercase();
    if head.contains("<opml") || (name.ends_with(".opml") && head.contains("<outline")) {
        parse_opml(text, out);
        return Ok(Format::Opml);
    }
    if head.trim_start().starts_with('<')
        && (head.contains("<html") || head.contains("<!doctype") || head.contains("<a ") || head.contains("<dl"))
    {
        let pocket = head.contains("pocket export") || head.contains("time_added");
        let n = parse_html_links(text, out, seen);
        if n == 0 && out.invalid == 0 {
            return Err(unknown());
        }
        return Ok(if pocket { Format::Pocket } else { Format::Bookmarks });
    }
    if let Some(format) = parse_csv(text, out, seen) {
        return Ok(format);
    }
    if parse_lines(text, out, seen) {
        return Ok(Format::Text);
    }
    Err(unknown())
}

// ---------------------------------------------------------------- content ZIP (Readwise Reader)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentKind {
    Html,
    Pdf,
}

/// Says that a ZIP with content came without its list of links.
pub const CONTENT_ALONE: &str =
    "This ZIP file has the content of a Readwise Reader export. Choose it together with the CSV export of Readwise Reader.";

/// The id and the kind of an entry in the content ZIP of Readwise Reader: `Library/<title> (<id>).html`, or `.pdf`.
/// Anything else, such as an EPUB file, gives nothing.
pub fn content_entry(name: &str) -> Option<(&str, ContentKind)> {
    // The files with file attributes that macOS adds have the same names. The database cannot store NUL.
    if name.starts_with("__MACOSX/") || name.rsplit('/').next()?.starts_with("._") || name.contains('\0') {
        return None;
    }
    let (stem, ext) = name.rsplit_once('.')?;
    let kind = match ext.to_ascii_lowercase().as_str() {
        "html" => ContentKind::Html,
        "pdf" => ContentKind::Pdf,
        _ => return None,
    };
    let (_, id) = stem.strip_suffix(')')?.rsplit_once(" (")?;
    (id.len() == 26 && id.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())).then_some((id, kind))
}

/// The entry name for each id. A document with two entries gets the PDF, which is the original file.
pub fn content_entries<S: AsRef<str>>(names: impl Iterator<Item = S>) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    for name in names.take(MAX_CONTENT_ENTRIES) {
        let name = name.as_ref();
        if let Some((id, kind)) = content_entry(name) {
            if kind == ContentKind::Pdf || !out.contains_key(id) {
                out.insert(id.to_string(), name.to_string());
            }
        }
    }
    out
}

/// True if the start of a file looks like the content ZIP of Readwise Reader. For a file that is too large to read whole.
pub fn starts_like_content(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024 * 1024)];
    if !head.starts_with(b"PK\x03\x04") {
        return false;
    }
    // Each entry has a header of 30 bytes with the length of the name at byte 26, and then the name.
    head.windows(30).enumerate().filter(|(_, w)| w.starts_with(b"PK\x03\x04")).any(|(i, w)| {
        let len = u16::from_le_bytes([w[26], w[27]]) as usize;
        head.get(i + 30..i + 30 + len).is_some_and(|n| content_entry(&String::from_utf8_lossy(n)).is_some())
    })
}

// ---------------------------------------------------------------- ZIP (Pocket)

fn parse_zip(bytes: &[u8], max_total: u64) -> Result<Parsed, String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|_| "Margin could not open this ZIP file.".to_string())?;
    let mut out = Parsed::default();
    let mut seen = HashSet::new();
    let mut total: u64 = 0;
    let mut formats = vec![];
    if zip.file_names().take(MAX_ZIP_ENTRIES).flatten().any(|n| content_entry(&n).is_some()) {
        return Err(CONTENT_ALONE.into());
    }
    for i in 0..zip.len().min(MAX_ZIP_ENTRIES) {
        let Ok(entry) = zip.by_index(i) else { continue };
        if entry.is_dir() {
            continue;
        }
        let Ok(name) = entry.name().map(|n| n.to_lowercase()) else { continue };
        // Pocket puts the highlights in annotations/*.json. Margin reads only the lists of links.
        if !(name.ends_with(".csv")
            || name.ends_with(".html")
            || name.ends_with(".htm")
            || name.ends_with(".opml")
            || name.ends_with(".txt"))
        {
            continue;
        }
        if name.starts_with("__macosx/") || name.rsplit('/').next().is_some_and(|n| n.starts_with("._")) {
            continue;
        }
        // Read at most what is left of the budget, whatever size the entry claims, so that a ZIP bomb stops early.
        let left = max_total.saturating_sub(total);
        if left == 0 {
            break;
        }
        let mut data = vec![];
        if entry.take(left + 1).read_to_end(&mut data).is_err() {
            continue;
        }
        total += data.len() as u64;
        if total > max_total {
            return Err("The files in this ZIP file are too large.".into());
        }
        let text = decode(&data);
        if let Ok(f) = parse_text(&text, &name, &mut out, &mut seen) {
            formats.push(f);
        }
    }
    if formats.is_empty() {
        return Err(unknown());
    }
    // Pocket CSV files have no mark of their own beyond their columns, so the first format found names the file.
    out.format = Some(if formats.contains(&Format::Pocket) { Format::Pocket } else { formats[0] });
    Ok(out)
}

// ---------------------------------------------------------------- CSV

fn norm_header(h: &str) -> String {
    h.trim().trim_start_matches('\u{feff}').to_lowercase().replace(['_', '-'], " ")
}

struct Cols {
    names: Vec<String>,
}

impl Cols {
    fn find(&self, names: &[&str]) -> Option<usize> {
        names.iter().find_map(|n| self.names.iter().position(|h| h == n))
    }
    fn has(&self, name: &str) -> bool {
        self.names.iter().any(|h| h == name)
    }
    /// True for the CSV that Margin exports: it has all of its columns. Files from before there was a furthest place have no
    /// column for it.
    fn is_margin(&self) -> bool {
        exports::COLUMNS.iter().filter(|c| **c != "furthest_progress").all(|c| self.has(&norm_header(c)))
    }
}

fn get<'a>(rec: &'a csv::StringRecord, i: Option<usize>) -> &'a str {
    i.and_then(|i| rec.get(i)).map(str::trim).unwrap_or("")
}

/// The same for a cell with text. Margin puts a mark before a text that a spreadsheet would run as a formula. In the file
/// of another app, such a mark belongs to the text.
fn get_text(rec: &csv::StringRecord, i: Option<usize>, format: Format) -> String {
    if format == Format::Margin {
        exports::read_text_cell(get(rec, i))
    } else {
        get(rec, i).to_string()
    }
}

fn opt(s: &str) -> Option<String> {
    Some(s.trim().to_string()).filter(|s| !s.is_empty())
}

/// True if the first line is the header of the CSV that Margin exports.
fn is_margin_csv(text: &str) -> bool {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let names = [',', ';', '\t']
        .map(|separator| Cols { names: first.split(separator).map(|name| norm_header(name.trim().trim_matches('"'))).collect() });
    names.iter().any(Cols::is_margin)
}

/// Reads a CSV file with a column of addresses. Returns `None` when the text is not such a file.
fn parse_csv(text: &str, out: &mut Parsed, seen: &mut HashSet<String>) -> Option<Format> {
    let first = text.lines().find(|l| !l.trim().is_empty())?;
    let delim = if first.matches('\t').count() > first.matches(',').count() {
        b'\t'
    } else if first.matches(';').count() > first.matches(',').count() {
        b';'
    } else {
        b','
    };
    let mut rdr = csv::ReaderBuilder::new().delimiter(delim).flexible(true).has_headers(true).from_reader(text.as_bytes());
    let cols = Cols { names: rdr.headers().ok()?.iter().map(norm_header).collect() };
    let url = cols.find(&["url", "link", "href", "address", "uri"])?;

    let format = if cols.is_margin() {
        Format::Margin
    } else if cols.has("time added") && cols.has("title") && (cols.has("status") || cols.has("tags")) {
        Format::Pocket
    } else if cols.has("selection") && cols.has("folder") {
        Format::Instapaper
    } else if cols.has("excerpt") && cols.has("folder") && (cols.has("cover") || cols.has("highlights")) {
        Format::Raindrop
    } else if cols.has("document tags") || (cols.has("saved date") && cols.has("location")) {
        Format::Readwise
    } else {
        Format::Csv
    };

    let title = cols.find(&["title", "name"]);
    let tags = cols.find(&["tags", "document tags", "tag", "labels"]);
    let note = cols.find(&["note", "notes", "description", "comment"]);
    let date =
        cols.find(&["time added", "saved date", "saved", "saved at", "created", "created at", "date", "timestamp", "added", "date added"]);
    let place = cols.find(&["location", "status", "folder", "state"]);
    let image = cols.find(&["cover", "image", "image url"]);
    let selection = cols.find(&["selection"]);
    let folder = cols.find(&["folder"]);
    let favorite = cols.find(&["favorite", "starred", "favourite"]);
    // Only Readwise Reader and Margin have these. The same words in another file can mean something else.
    let own = |name: &str, known: &[Format]| if known.contains(&format) { cols.find(&[name]) } else { None };
    let (progress, seen_flag) =
        (own("reading progress", &[Format::Readwise, Format::Margin]), own("seen", &[Format::Readwise, Format::Margin]));
    // The id leads to the content ZIP, which only Readwise Reader has.
    let source_id = own("id", &[Format::Readwise]);

    for rec in rdr.records() {
        let Ok(rec) = rec else {
            out.invalid += 1;
            continue;
        };
        if rec.iter().all(|f| f.trim().is_empty()) {
            continue;
        }
        let raw_url = get_text(&rec, Some(url), format);
        let mut row_tags: Vec<String> = match format {
            Format::Margin => exports::read_tags_cell(&get_text(&rec, tags, format)),
            Format::Pocket => split_tags(get(&rec, tags), "|"),
            _ => split_tags(get(&rec, tags), ",|;"),
        };
        let mut row_place = Place::Unread;
        let mut row_note = opt(&get_text(&rec, note, format));
        let mut skip = false;
        match format {
            Format::Pocket => {
                row_place = if get(&rec, cols.find(&["status"])).eq_ignore_ascii_case("archive") { Place::Archive } else { Place::Unread };
            }
            Format::Instapaper => {
                let f = get(&rec, folder);
                match f.to_lowercase().as_str() {
                    "" | "unread" => {}
                    "archive" => row_place = Place::Archive,
                    "starred" => row_tags.push("favorite".into()),
                    _ => row_tags.push(f.to_string()),
                }
                row_note = opt(get(&rec, selection));
            }
            Format::Raindrop => {
                let f = get(&rec, folder);
                if !f.is_empty() && !f.eq_ignore_ascii_case("unsorted") {
                    row_tags.push(f.to_string());
                }
                if get(&rec, favorite).eq_ignore_ascii_case("true") {
                    row_tags.push("favorite".into());
                }
            }
            Format::Readwise | Format::Margin | Format::Csv => {
                match place_of(get(&rec, place)) {
                    Some(p) => row_place = p,
                    None => skip = true,
                }
                if matches!(get(&rec, favorite).to_lowercase().as_str(), "true" | "yes" | "1") {
                    row_tags.push("favorite".into());
                }
            }
            _ => {}
        }
        // Readwise Reader gives uploaded books an address of its own: `private://read/<id>`.
        if format == Format::Readwise && raw_url.to_lowercase().starts_with("private://") {
            skip = true;
        }
        if skip {
            out.ignored += 1;
            continue;
        }
        let row_title = opt(&get_text(&rec, title, format));
        let row_date = parse_date(get(&rec, date));
        let row_image = opt(get(&rec, image));
        let row_id = opt(get(&rec, source_id));
        let row_progress = get(&rec, progress).parse::<f64>().ok().filter(|p| p.is_finite()).map(|p| p.clamp(0.0, 1.0));
        let row_seen = match get(&rec, seen_flag).to_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        };
        out.push_item(seen, &raw_url, |it| {
            it.title = row_title;
            it.tags = row_tags;
            it.note = row_note;
            it.saved_at = row_date;
            it.place = row_place;
            it.image = row_image;
            it.source_id = row_id;
            it.progress = row_progress;
            it.seen = row_seen;
        });
    }
    Some(format)
}

/// The place for a location or status word. `None` means a row to leave out, such as a feed item.
fn place_of(v: &str) -> Option<Place> {
    Some(match v.trim().to_lowercase().as_str() {
        "inbox" => Place::Inbox,
        "later" => Place::Later,
        "shortlist" => Place::Shortlist,
        "archive" | "archived" | "read" | "done" => Place::Archive,
        "feed" => return None,
        _ => Place::Unread,
    })
}

/// Splits a list of tags. Accepts `a|b`, `a, b`, `a;b`, and lists such as `["a", "b"]` or `['a', 'b']`.
fn split_tags(v: &str, seps: &str) -> Vec<String> {
    let v = v.trim();
    if v.is_empty() {
        return vec![];
    }
    let (inner, seps) = match v.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        Some(inner) => (inner, ","),
        None => (v, seps),
    };
    inner
        .split(|c| seps.contains(c))
        .map(|t| t.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

/// Reads a date: Unix seconds or milliseconds, RFC 3339, or common forms such as `2024-01-31 10:00:00`.
pub fn parse_date(v: &str) -> Option<DateTime<Utc>> {
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    if let Ok(n) = v.parse::<f64>() {
        if n <= 0.0 {
            return None;
        }
        let secs = if n > 1e11 { n / 1000.0 } else { n };
        return Utc.timestamp_opt(secs as i64, 0).single();
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(v) {
        return Some(d.with_timezone(&Utc));
    }
    for f in ["%Y-%m-%d %H:%M:%S%.f%:z", "%Y-%m-%d %H:%M:%S%:z", "%Y-%m-%d %H:%M:%S%#z", "%Y-%m-%dT%H:%M:%S%.f%#z"] {
        if let Ok(d) = DateTime::parse_from_str(v, f) {
            return Some(d.with_timezone(&Utc));
        }
    }
    if let Ok(d) = DateTime::parse_from_rfc2822(v) {
        return Some(d.with_timezone(&Utc));
    }
    for f in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M", "%Y/%m/%d %H:%M:%S"] {
        if let Ok(d) = NaiveDateTime::parse_from_str(v, f) {
            return Some(Utc.from_utc_datetime(&d));
        }
    }
    for f in ["%Y-%m-%d", "%Y/%m/%d"] {
        if let Ok(d) = NaiveDate::parse_from_str(v, f) {
            return Some(Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0)?));
        }
    }
    None
}

// ---------------------------------------------------------------- plain text

/// One address per line. Returns false when no line is an address, so that the file is not a list of links.
fn parse_lines(text: &str, out: &mut Parsed, seen: &mut HashSet<String>) -> bool {
    let before = (out.items.len(), out.duplicates);
    let mut invalid = 0;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if clean_url(line).is_some() {
            out.push_item(seen, line, |_| {});
        } else {
            invalid += 1;
        }
    }
    if (out.items.len(), out.duplicates) == before {
        return false;
    }
    out.invalid += invalid;
    true
}

// ---------------------------------------------------------------- tags of XML and HTML

/// A small, forgiving reader of tags. OPML files and HTML exports in the wild are often not well formed
/// (a bare `&`, a tag that is not closed), and a strict XML parser would refuse them.
#[derive(Debug, PartialEq)]
enum Tok {
    Open { name: String, attrs: Vec<(String, String)>, closed: bool },
    Close(String),
    Text(String),
}

fn tokens(s: &str) -> Vec<Tok> {
    let mut out = vec![];
    let mut rest = s;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            out.push(Tok::Text(rest.to_string()));
            break;
        };
        if lt > 0 {
            out.push(Tok::Text(rest[..lt].to_string()));
        }
        rest = &rest[lt..];
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map(|i| &r[i + 3..]).unwrap_or("");
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            rest = rest.find('>').map(|i| &rest[i + 1..]).unwrap_or("");
            continue;
        }
        let Some(end) = tag_end(rest) else {
            out.push(Tok::Text(rest.to_string()));
            break;
        };
        let inner = &rest[1..end];
        rest = &rest[end + 1..];
        if let Some(name) = inner.strip_prefix('/') {
            out.push(Tok::Close(name.trim().to_lowercase()));
            continue;
        }
        let closed = inner.trim_end().ends_with('/');
        let inner = inner.trim_end().trim_end_matches('/');
        let name_end = inner.find(|c: char| c.is_whitespace()).unwrap_or(inner.len());
        let name = inner[..name_end].to_lowercase();
        if name.is_empty() || !name.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            out.push(Tok::Text(format!("<{inner}>")));
            continue;
        }
        out.push(Tok::Open { name, attrs: attrs(&inner[name_end..]), closed });
    }
    out
}

/// The index of the `>` that ends the tag at the start of `s`, outside quoted values.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in s.char_indices().skip(1) {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some(i),
            None => {}
        }
    }
    None
}

fn attrs(s: &str) -> Vec<(String, String)> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == '/') {
            i += 1;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '=' {
            i += 1;
        }
        let name: String = chars[start..i].iter().collect::<String>().to_lowercase();
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < chars.len() && chars[i] == '=' {
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
                let q = chars[i];
                i += 1;
                let vs = i;
                while i < chars.len() && chars[i] != q {
                    i += 1;
                }
                value = chars[vs..i.min(chars.len())].iter().collect();
                i += 1;
            } else {
                let vs = i;
                while i < chars.len() && !chars[i].is_whitespace() {
                    i += 1;
                }
                value = chars[vs..i].iter().collect();
            }
        }
        if !name.is_empty() {
            out.push((name, unescape(&value)));
        }
    }
    out
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
}

/// Decodes the character references that exports use. A bare `&` stays as it is.
fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|e| *e <= 10);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ if name.starts_with("#x") || name.starts_with("#X") => u32::from_str_radix(&name[2..], 16).ok().and_then(char::from_u32),
                _ if name.starts_with('#') => name[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            };
            c.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn text_of(s: &str) -> String {
    unescape(s).split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------- OPML

fn parse_opml(text: &str, out: &mut Parsed) {
    let mut seen = HashSet::new();
    // The titles of the outlines that are open. A feed goes in the folder of the nearest one.
    let mut stack: Vec<Option<String>> = vec![];
    for tok in tokens(text) {
        match tok {
            Tok::Open { name, attrs, closed } if name == "outline" => {
                let title = attr(&attrs, "title").or(attr(&attrs, "text")).map(text_of).filter(|t| !t.is_empty());
                if let Some(raw) = attr(&attrs, "xmlurl") {
                    let raw = raw.trim();
                    let raw = raw.strip_prefix("feed://").map(|r| format!("http://{r}")).unwrap_or_else(|| raw.to_string());
                    match clean_url(&raw) {
                        Some(url) if seen.insert(url.clone()) => {
                            let folder = stack.iter().rev().flatten().next().cloned();
                            out.feeds.push(FeedItem { url, title: title.clone(), folder });
                        }
                        Some(_) => out.duplicates += 1,
                        None => out.invalid += 1,
                    }
                    if !closed {
                        stack.push(None);
                    }
                } else if !closed {
                    stack.push(title);
                }
            }
            Tok::Close(name) if name == "outline" => {
                stack.pop();
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- HTML (Pocket and browser bookmarks)

/// Reads the links of an HTML export: Pocket's `ril_export.html` (lists under the headings "Unread" and
/// "Read Archive") or a browser bookmarks file (`<DT><A HREF ADD_DATE TAGS>`). Returns the number of links.
fn parse_html_links(text: &str, out: &mut Parsed, seen: &mut HashSet<String>) -> usize {
    let before = out.items.len() + out.duplicates;
    let mut archive = false;
    let mut heading: Option<String> = None;
    let mut link: Option<Vec<(String, String)>> = None;
    let mut link_text = String::new();
    for tok in tokens(text) {
        match tok {
            Tok::Open { name, .. } if matches!(name.as_str(), "h1" | "h2" | "h3") => heading = Some(String::new()),
            Tok::Close(name) if matches!(name.as_str(), "h1" | "h2" | "h3") => {
                if let Some(h) = heading.take() {
                    let h = h.trim().to_lowercase();
                    archive = h.contains("archive") || h == "read";
                }
            }
            Tok::Open { name, attrs, closed } if name == "a" => {
                if closed {
                    continue;
                }
                link = Some(attrs);
                link_text.clear();
            }
            Tok::Close(name) if name == "a" => {
                let Some(attrs) = link.take() else { continue };
                let Some(href) = attr(&attrs, "href") else { continue };
                if href.starts_with('#') || href.starts_with("javascript:") || href.starts_with("place:") {
                    continue;
                }
                let title = text_of(&link_text);
                let date = attr(&attrs, "time_added").or(attr(&attrs, "add_date")).and_then(parse_date);
                let tags = split_tags(attr(&attrs, "tags").unwrap_or(""), ",");
                let place = if archive { Place::Archive } else { Place::Unread };
                out.push_item(seen, href, |it| {
                    it.title = Some(title).filter(|t| t != href);
                    it.saved_at = date;
                    it.tags = tags;
                    it.place = place;
                });
            }
            Tok::Text(t) => {
                if let Some(h) = heading.as_mut() {
                    h.push_str(&t);
                }
                if link.is_some() {
                    link_text.push_str(&t);
                }
            }
            _ => {}
        }
    }
    out.items.len() + out.duplicates - before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str, name: &str) -> Parsed {
        parse(s.as_bytes(), name).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn urls(p: &Parsed) -> Vec<&str> {
        p.items.iter().map(|i| i.url.as_str()).collect()
    }

    #[test]
    fn every_format_is_found_by_its_id() {
        for (i, f) in Format::ALL.into_iter().enumerate() {
            assert_eq!((f as usize, Format::of(f.id())), (i, Some(f)));
        }
        // `Text` is the last one of the enum.
        assert_eq!(Format::ALL.len(), Format::Text as usize + 1);
        assert_eq!(Format::of("other"), None);
    }

    #[test]
    fn opml_with_folders_and_broken_markup() {
        let s = r#"<?xml version="1.0" encoding="UTF-8"?>
<opml version="2.0"><head><title>Subscriptions & more</title></head>
<body>
  <outline text="Tech" title="Tech">
    <outline type="rss" text="Rust Blog" title="Rust Blog" xmlUrl="https://blog.rust-lang.org/feed.xml" htmlUrl="https://blog.rust-lang.org/"/>
    <outline text="Nested"><outline text="Deep &amp; feed" xmlUrl="https://deep.example.com/rss?a=1&b=2"/></outline>
  </outline>
  <outline text="No folder" xmlurl='http://plain.example.org/atom'/>
  <outline text="Again" xmlUrl="https://blog.rust-lang.org/feed.xml"/>
  <outline text="Bad" xmlUrl="not a url"/>
  <outline text="Podcast" xmlUrl="feed://pod.example.com/feed">
  </outline>
</body></opml>"#;
        let r = p(s, "subs.xml");
        assert_eq!(r.format, Some(Format::Opml));
        let feeds: Vec<(&str, Option<&str>, Option<&str>)> =
            r.feeds.iter().map(|f| (f.url.as_str(), f.title.as_deref(), f.folder.as_deref())).collect();
        assert_eq!(
            feeds,
            vec![
                ("https://blog.rust-lang.org/feed.xml", Some("Rust Blog"), Some("Tech")),
                ("https://deep.example.com/rss?a=1&b=2", Some("Deep & feed"), Some("Nested")),
                ("http://plain.example.org/atom", Some("No folder"), None),
                ("http://pod.example.com/feed", Some("Podcast"), None),
            ]
        );
        assert_eq!((r.duplicates, r.invalid), (1, 1));
        assert!(r.items.is_empty());
    }

    #[test]
    fn pocket_csv_with_bom_crlf_and_extra_column() {
        let s = "\u{feff}title,url,time_added,cursor,tags,status\r\n\
                 \"Hello, world\",https://a.example.com/1,1700000000,x,rust|Machine Learning,unread\r\n\
                 Old one,https://a.example.com/2,1600000000,x,,archive\r\n\
                 \r\n\
                 Dup,https://a.example.com/1,1700000001,x,,unread\r\n\
                 No url,,1700000000,x,,unread\r\n\
                 Ftp,ftp://files.example.com/x,1700000000,x,,unread\r\n";
        let r = p(s, "part_000000.csv");
        assert_eq!(r.format, Some(Format::Pocket));
        assert_eq!(urls(&r), vec!["https://a.example.com/1", "https://a.example.com/2"]);
        let a = &r.items[0];
        assert_eq!(a.title.as_deref(), Some("Hello, world"));
        assert_eq!(a.tags, vec!["rust", "machine learning"]);
        assert_eq!(a.place, Place::Unread);
        assert_eq!(a.saved_at, Utc.timestamp_opt(1_700_000_000, 0).single());
        assert_eq!(r.items[1].place, Place::Archive);
        assert_eq!((r.duplicates, r.invalid), (1, 2));
    }

    #[test]
    fn pocket_zip_reads_every_csv_and_skips_other_files() {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(vec![]);
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o: zip::write::SimpleFileOptions = Default::default();
            z.start_file("part_000000.csv", o).unwrap();
            z.write_all(b"title,url,time_added,tags,status\nA,https://z.example.com/a,1700000000,,unread\n").unwrap();
            z.start_file("part_000001.csv", o).unwrap();
            z.write_all(
                b"title,url,time_added,tags,status\nB,https://z.example.com/b,1700000000,x,archive\nA,https://z.example.com/a,1,,unread\n",
            )
            .unwrap();
            z.start_file("annotations/part_000000.json", o).unwrap();
            z.write_all(b"[]").unwrap();
            z.start_file("__MACOSX/._part_000000.csv", o).unwrap();
            z.write_all(b"\0\0junk").unwrap();
            z.finish().unwrap();
        }
        let r = parse(buf.get_ref(), "pocket.zip").unwrap();
        assert_eq!(r.format, Some(Format::Pocket));
        assert_eq!(urls(&r), vec!["https://z.example.com/a", "https://z.example.com/b"]);
        assert_eq!(r.items[1].place, Place::Archive);
        assert_eq!(r.duplicates, 1);
    }

    #[test]
    fn a_zip_bomb_is_refused() {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(vec![]);
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o: zip::write::SimpleFileOptions =
                zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            z.start_file("big.csv", o).unwrap();
            let chunk = vec![b'a'; 1024 * 1024];
            for _ in 0..4 {
                z.write_all(&chunk).unwrap();
            }
            z.finish().unwrap();
        }
        assert!(buf.get_ref().len() < 64 * 1024, "the test ZIP is small");
        // The same rule as the real limit, with a smaller budget so that the test stays fast.
        assert!(parse_zip(buf.get_ref(), 3 * 1024 * 1024).is_err());
        assert!(parse_zip(buf.get_ref(), 5 * 1024 * 1024).is_err_and(|e| !e.contains("too large")));
    }

    #[test]
    fn pocket_html() {
        let s = r#"<!DOCTYPE html><html><head><title>Pocket Export</title></head><body>
<h1>Unread</h1>
<ul>
<li><a href="https://p.example.com/1" time_added="1500000000" tags="news,long read">First &amp; best</a></li>
<li><a href="https://p.example.com/2" time_added="1500000001" tags="">https://p.example.com/2</a></li>
</ul>
<h1>Read Archive</h1>
<ul>
<li><a href="https://p.example.com/3" time_added="1400000000" tags="old">Third</a></li>
</ul></body></html>"#;
        let r = p(s, "ril_export.html");
        assert_eq!(r.format, Some(Format::Pocket));
        assert_eq!(urls(&r).len(), 3);
        assert_eq!(r.items[0].title.as_deref(), Some("First & best"));
        assert_eq!(r.items[0].tags, vec!["news", "long read"]);
        assert_eq!(r.items[1].title, None);
        assert_eq!((r.items[0].place, r.items[2].place), (Place::Unread, Place::Archive));
        assert_eq!(r.items[2].saved_at, Utc.timestamp_opt(1_400_000_000, 0).single());
    }

    #[test]
    fn browser_bookmarks() {
        let s = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<TITLE>Bookmarks</TITLE><H1>Bookmarks</H1>
<DL><p>
<DT><H3>Folder</H3>
<DL><p><DT><A HREF="https://b.example.com/" ADD_DATE="1600000000" TAGS="x">B site</A>
</DL><p>
<DT><A HREF="javascript:void(0)">Bookmarklet</A>
</DL>"#;
        let r = p(s, "bookmarks.html");
        assert_eq!(r.format, Some(Format::Bookmarks));
        assert_eq!(urls(&r), vec!["https://b.example.com/"]);
        assert_eq!(r.items[0].tags, vec!["x"]);
    }

    #[test]
    fn instapaper_csv_both_variants() {
        let old = "URL,Title,Selection,Folder,Timestamp\n\
                   https://i.example.com/1,One,,Unread,1650000000\n\
                   https://i.example.com/2,Two,\"A quote, with a comma\",Archive,1650000001\n\
                   https://i.example.com/3,Three,,Starred,1650000002\n\
                   https://i.example.com/4,Four,,Cooking,1650000003\n\
                   instapaper-private://email/abc,Private,,Unread,1650000004\n";
        let r = p(old, "instapaper-export.csv");
        assert_eq!(r.format, Some(Format::Instapaper));
        assert_eq!(urls(&r).len(), 4);
        assert_eq!(r.invalid, 1);
        assert_eq!(r.items[0].place, Place::Unread);
        assert_eq!(r.items[1].place, Place::Archive);
        assert_eq!(r.items[1].note.as_deref(), Some("A quote, with a comma"));
        assert_eq!(r.items[2].tags, vec!["favorite"]);
        assert_eq!(r.items[3].tags, vec!["cooking"]);

        let new = "URL,Title,Selection,Folder,Timestamp,Tags\n\
                   https://i.example.com/5,Five,,Unread,1650000005,\"[\"\"web dev\"\", \"\"css\"\"]\"\n\
                   https://i.example.com/6,Six,,Archive,1650000006,\n";
        let r = p(new, "instapaper-export.csv");
        assert_eq!(r.format, Some(Format::Instapaper));
        assert_eq!(r.items[0].tags, vec!["web dev", "css"]);
        assert_eq!(r.items[1].place, Place::Archive);
    }

    #[test]
    fn raindrop_csv() {
        let s = "id,title,note,excerpt,url,folder,tags,created,cover,highlights,favorite\n\
                 1,Rain,My note,An excerpt,https://r.example.com/1,Reading,\"design, ux\",2023-05-01T10:20:30.000Z,https://r.example.com/c.jpg,,true\n\
                 2,Drop,,,https://r.example.com/2,Unsorted,,2023-05-02T00:00:00Z,,,false\n";
        let r = p(s, "export.csv");
        assert_eq!(r.format, Some(Format::Raindrop));
        let a = &r.items[0];
        assert_eq!(a.note.as_deref(), Some("My note"));
        assert_eq!(a.tags, vec!["design", "ux", "reading", "favorite"]);
        assert_eq!(a.image.as_deref(), Some("https://r.example.com/c.jpg"));
        assert_eq!(a.saved_at.unwrap().to_rfc3339(), "2023-05-01T10:20:30+00:00");
        assert!(r.items[1].tags.is_empty());
    }

    #[test]
    fn readwise_reader_csv() {
        let s = "Title,URL,ID,Document tags,Saved date,Reading progress,Location,Seen\n\
                 A,https://rw.example.com/a,1,\"['ai', 'long read']\",2024-02-03 04:05:06+00:00,0.5,later,True\n\
                 B,https://rw.example.com/b,2,,2024-02-03 04:05:06+00:00,0,new,False\n\
                 C,https://rw.example.com/c,3,,2024-02-03 04:05:06+00:00,1,archive,True\n\
                 D,https://rw.example.com/d,4,,2024-02-03 04:05:06+00:00,0,feed,False\n";
        let r = p(s, "reader.csv");
        assert_eq!(r.format, Some(Format::Readwise));
        assert_eq!(urls(&r).len(), 3);
        assert_eq!(r.ignored, 1);
        assert_eq!(r.items[0].tags, vec!["ai", "long read"]);
        assert_eq!(r.items[0].place, Place::Later);
        assert_eq!(r.items[1].place, Place::Unread);
        assert_eq!(r.items[2].place, Place::Archive);
        assert_eq!(r.items[0].saved_at.unwrap().to_rfc3339(), "2024-02-03T04:05:06+00:00");
    }

    #[test]
    fn readwise_reader_csv_as_it_really_is() {
        let s = "Title,URL,ID,Document tags,Saved date,Reading progress,Location,Seen\n\
                 The Best Org,https://www.example.com/a,01jj2ee77j04atdj5pccdzq6dn,\"['strategy', 'engineering']\",2025-01-20 18:08:46.321000+00:00,0.9095582025220608,archive,True\n\
                 New,https://www.example.com/b,01jj2ee77j04atdj5pccdzq6d1,[],2025-01-20 18:08:46+00:00,0,new,False\n\
                 Short,https://www.example.com/c,01jj2ee77j04atdj5pccdzq6d2,,2025-01-20 18:08:46+00:00,7,shortlist,\n\
                 Odd,https://www.example.com/d,01jj2ee77j04atdj5pccdzq6d3,,2025-01-20 18:08:46+00:00,NaN,later,maybe\n\
                 A book,private://read/01jj2ee77j04atdj5pccdzq6d4,01jj2ee77j04atdj5pccdzq6d4,,2025-01-20 18:08:46+00:00,0,new,False\n\
                 Item,https://www.example.com/e,01jj2ee77j04atdj5pccdzq6d5,,2025-01-20 18:08:46+00:00,0,feed,False\n\
                 Again,https://www.example.com/a,01jj2ee77j04atdj5pccdzq6d6,,2025-01-20 18:08:46+00:00,0,new,False\n\
                 No address,,01jj2ee77j04atdj5pccdzq6d7,,2025-01-20 18:08:46+00:00,0,new,False\n";
        let r = p(s, "export.csv");
        assert_eq!(r.format, Some(Format::Readwise));
        assert_eq!((r.items.len(), r.ignored, r.duplicates, r.invalid), (4, 2, 1, 1));
        let a = &r.items[0];
        assert_eq!(
            (a.source_id.as_deref(), a.progress, a.seen),
            (Some("01jj2ee77j04atdj5pccdzq6dn"), Some(0.9095582025220608), Some(true))
        );
        assert_eq!((a.tags.join(" "), a.place), ("strategy engineering".into(), Place::Archive));
        assert_eq!(a.saved_at.unwrap().to_rfc3339(), "2025-01-20T18:08:46.321+00:00");
        assert_eq!((r.items[1].progress, r.items[1].seen), (Some(0.0), Some(false)));
        assert_eq!((r.items[2].progress, r.items[2].seen, r.items[2].place), (Some(1.0), None, Place::Shortlist));
        assert_eq!((r.items[3].progress, r.items[3].seen), (None, None));

        // The same columns in a file of another app are not used.
        let r = p("url,id,reading progress,seen\nhttps://o.example.com/1,5,0.5,false\nprivate://read/x,6,0,false\n", "other.csv");
        assert_eq!((r.format, r.ignored, r.invalid), (Some(Format::Csv), 0, 1));
        assert_eq!((&r.items[0].source_id, r.items[0].progress, r.items[0].seen), (&None, None, None));
    }

    /// The export of Margin got a column for the furthest place later. A file from before that is still one of Margin.
    #[test]
    fn an_older_export_of_margin() {
        let old = "url,title,author,site_name,category,location,tags,seen,reading_progress,word_count,saved_at,published_at,note,id\n\
                   https://o.example.com/1,'=One,,,article,later,,true,0.25,5,2026-01-01T00:00:00Z,,,x\n";
        for s in [old.to_string(), old.replace("reading_progress,", "reading_progress,furthest_progress,").replace("0.25,", "0.25,0.5,")] {
            let r = p(&s, "margin-documents.csv");
            assert_eq!((r.format, r.items.len()), (Some(Format::Margin), 1), "{s}");
            assert_eq!((r.items[0].title.as_deref(), r.items[0].progress), (Some("=One"), Some(0.25)), "{s}");
        }
    }

    const ID: &str = "01jj2ee77j04atdj5pccdzq6dn";

    #[test]
    fn names_in_a_content_zip() {
        use ContentKind::{Html, Pdf};
        for (name, kind) in [
            (format!("Library/The Best Org ({ID}).html"), Html),
            (format!("Feed/An item ({ID}).HTML"), Html),
            (format!("Library/Paper (final) v1.2 ({ID}).pdf"), Pdf),
            (format!("Reader/Library/ÅÄÖ 日本 ({ID}).Pdf"), Pdf),
            (format!(" ({ID}).html"), Html),
        ] {
            assert_eq!(content_entry(&name), Some((ID, kind)), "{name}");
        }
        for name in [
            format!("Library/Book ({ID}).epub"),
            format!("Library/No space({ID}).html"),
            format!("Library/No brackets {ID}.html"),
            format!("Library/Upper ({}).html", ID.to_uppercase()),
            format!("Library/Long ({ID}0).html"),
            "Library/Short (01jj2ee77j).html".into(),
            "Library/Letters (ååååååååååååå).html".into(),
            format!("Library/After ({ID}) x.html"),
            format!("Library/Dir ({ID}).html/"),
            format!("__MACOSX/Library/._A ({ID}).html"),
            format!("Library/._A ({ID}).html"),
            format!("Library/N\0 ({ID}).html"),
            "part_000000.csv".into(),
            String::new(),
        ] {
            assert_eq!(content_entry(&name), None, "{name}");
        }
        let (html, pdf) = (format!("Library/A ({ID}).html"), format!("Library/A ({ID}).pdf"));
        for names in [[&html, &pdf], [&pdf, &html]] {
            assert_eq!(content_entries(names.iter()), HashMap::from([(ID.to_string(), pdf.clone())]));
        }
    }

    #[test]
    fn a_content_zip_alone_says_what_is_missing() {
        use std::io::Write;
        let zip_of = |names: &[String]| {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
            for n in names {
                z.start_file(n.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
                // Without the check, this page would be read as a list of bookmarks.
                z.write_all(b"<html><body><a href=\"https://x.example.com\">x</a></body></html>").unwrap();
            }
            z.finish().unwrap().into_inner()
        };
        let content = zip_of(&[format!("Library/Book ({ID}).epub"), format!("Library/A ({ID}).html")]);
        assert_eq!(parse(&content, "content.zip").unwrap_err(), CONTENT_ALONE);
        assert!(starts_like_content(&content) && starts_like_content(&content[..content.len() / 2]));
        let pocket = zip_of(&["ril_export.html".into()]);
        assert!(parse(&pocket, "pocket.zip").is_ok() && !starts_like_content(&pocket));
        assert!(!starts_like_content(b"PK\x03\x04") && !starts_like_content(b""));
    }

    #[test]
    fn generic_csv_with_other_names_and_dates() {
        let s = "Link;Name;Notes;Date;Status;Tags\n\
                 https://g.example.com/1;One;a note;1700000000000;read;x;\n\
                 https://g.example.com/2;Two;;2024-01-31;unread;\n\
                 https://g.example.com/3;Three;;garbage;Archived;\n";
        let r = p(s, "links.csv");
        assert_eq!(r.format, Some(Format::Csv));
        assert_eq!(urls(&r).len(), 3);
        assert_eq!(r.items[0].saved_at, Utc.timestamp_opt(1_700_000_000, 0).single());
        assert_eq!(r.items[0].place, Place::Archive);
        assert_eq!(r.items[0].note.as_deref(), Some("a note"));
        assert_eq!(r.items[1].saved_at.unwrap().to_rfc3339(), "2024-01-31T00:00:00+00:00");
        assert_eq!(r.items[1].place, Place::Unread);
        assert_eq!(r.items[2].saved_at, None);
        assert_eq!(r.items[2].place, Place::Archive);
    }

    #[test]
    fn plain_text() {
        let s = "https://t.example.com/1\n\n  https://t.example.com/2  \nnot a link\nhttps://t.example.com/1\nmailto:a@b.c\n";
        let r = p(s, "links.txt");
        assert_eq!(r.format, Some(Format::Text));
        assert_eq!(urls(&r), vec!["https://t.example.com/1", "https://t.example.com/2"]);
        assert_eq!((r.invalid, r.duplicates), (2, 1));
    }

    #[test]
    fn unknown_files_are_refused() {
        assert!(parse(b"just some words\nand more", "notes.txt").is_err());
        assert!(parse(b"name,age\nbob,3\n", "people.csv").is_err());
        assert!(parse(b"%PDF-1.4 ...", "x.pdf").is_err());
        let e = parse(b"", "empty.txt").unwrap_err();
        assert!(e.contains("OPML"), "{e}");
    }

    #[test]
    fn dates() {
        assert_eq!(parse_date("1700000000"), Utc.timestamp_opt(1_700_000_000, 0).single());
        assert_eq!(parse_date("1700000000123"), Utc.timestamp_opt(1_700_000_000, 0).single());
        assert!(parse_date("2024-01-31T10:00:00+02:00").is_some());
        assert!(parse_date("2024-01-31 10:00:00").is_some());
        assert!(parse_date("Wed, 31 Jan 2024 10:00:00 +0000").is_some());
        assert_eq!(parse_date("0"), None);
        assert_eq!(parse_date("soon"), None);
    }
}
