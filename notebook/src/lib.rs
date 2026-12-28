//! The Notebook of a document as a Markdown file: its text, and the name of the file. The server uses it for the export of all
//! highlights, and the command line tool for `margin export`. Pure functions, without a file or a network.

pub mod template;

use chrono::{DateTime, Utc};
use serde_json::json;
use std::collections::HashSet;
use template::Template;
use unicode_normalization::UnicodeNormalization;

/// What a Markdown file says about a document.
#[derive(Default)]
pub struct Document {
    pub title: String,
    pub url: Option<String>,
    pub author: Option<String>,
    pub site_name: Option<String>,
    pub note: Option<String>,
    pub tags: Vec<String>,
    pub published_at: Option<String>,
    pub saved_at: DateTime<Utc>,
}

#[derive(Default)]
pub struct Highlight {
    pub text: String,
    pub note: Option<String>,
    /// Of a highlight in the text of a PDF too.
    pub page: Option<i64>,
    pub tags: Vec<String>,
    pub color: String,
    /// The address of a highlighted image.
    pub image: Option<String>,
    pub created_at: DateTime<Utc>,
}

// ---------------------------------------------------------------- Markdown

/// The Notebook of a document as Markdown. The web app has the same rule for one document: `notebookMarkdown` in
/// `app/src/lib/highlight.ts`. Change both together.
fn notebook_markdown(title: &str, url: Option<&str>, note: Option<&str>, highlights: &[Highlight]) -> String {
    let some = |text: Option<&str>| text.filter(|t| !t.is_empty()).map(str::to_string);
    let mut out = format!("# {title}\n\n");
    if let Some(url) = some(url) {
        out += &format!("Source: {url}\n\n");
    }
    if let Some(note) = some(note) {
        out += &format!("{note}\n\n");
    }
    for h in highlights {
        out += &format!("{}\n\n", markdown_quote(h));
        if let Some(note) = some(h.note.as_deref()) {
            out += &format!("{note}\n\n");
        }
        let tags = markdown_tags(&h.tags);
        if !tags.is_empty() {
            out += &format!("{tags}\n\n");
        }
    }
    out
}

/// The page of a highlight, such as `p. 3`. Empty if it has none.
fn page_label(h: &Highlight) -> String {
    h.page.filter(|p| *p != 0).map(|p| format!("p. {p}")).unwrap_or_default()
}

/// The words of a highlight, or its image, as a quote with the page.
fn markdown_quote(h: &Highlight) -> String {
    let mut text = h.image.as_deref().map_or_else(|| h.text.clone(), |address| markdown_image(&h.text, address));
    let page = page_label(h);
    if !page.is_empty() {
        text += &format!(" ({page})");
    }
    // The mark goes before every line, or the quote ends at the first line break.
    let lines = text.replace("\r\n", "\n").replace('\r', "\n");
    lines.split('\n').map(|line| if line.is_empty() { ">".to_string() } else { format!("> {line}") }).collect::<Vec<_>>().join("\n")
}

/// Tags in one line, such as `#rust #long-read`.
fn markdown_tags(tags: &[String]) -> String {
    let mut seen = HashSet::new();
    tags.iter().filter_map(|t| markdown_tag(t)).filter(|t| seen.insert(t.clone())).collect::<Vec<_>>().join(" ")
}

/// The template of a user.
pub struct OwnFormat {
    template: Template,
    /// The template has its own properties at the top.
    properties: bool,
}

impl OwnFormat {
    /// Nothing if there is no template, or one with a mistake.
    pub fn read(source: &str) -> Option<OwnFormat> {
        let source = template::unix_lines(source);
        if template::is_blank(&source) {
            return None;
        }
        let properties = source.lines().next().is_some_and(|line| line.trim_end() == "---");
        Some(OwnFormat { template: Template::parse(&source).ok()?, properties })
    }
}

/// The whole Markdown file of a document. With a template that gives too much text it has the built-in format.
pub fn markdown_file(own: Option<&OwnFormat>, d: &Document, highlights: &[Highlight]) -> String {
    match own.and_then(|own| Some((own.properties, from_template(&own.template, d, highlights, template::MAX_OUTPUT)?))) {
        Some((true, text)) => text,
        Some((false, text)) => front_matter(d) + "\n" + &text,
        None => front_matter(d) + "\n" + &notebook_markdown(&d.title, d.url.as_deref(), d.note.as_deref(), highlights),
    }
}

/// The Notebook in the format of the user, or nothing if it is longer than `limit`. `notebookFromTemplate` in
/// `app/src/lib/template.ts` gives the same values.
fn from_template(template: &Template, d: &Document, highlights: &[Highlight], limit: usize) -> Option<String> {
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    let day = |time: DateTime<Utc>| time.format("%Y-%m-%d").to_string();
    // A page or a feed can give anything as its date. Only the day of a date that looks like one.
    let published = text(&d.published_at);
    let is_day = |s: &str| s.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    let published = published.get(..10).filter(|s| is_day(s)).unwrap_or(&published).to_string();
    let document = [
        d.title.clone(),
        text(&d.author),
        text(&d.url),
        text(&d.site_name),
        day(d.saved_at),
        published,
        markdown_tags(&d.tags),
        text(&d.note),
        highlights.len().to_string(),
    ];
    let marks: Vec<template::HighlightValues> = highlights
        .iter()
        .map(|h| {
            [h.text.clone(), markdown_quote(h), text(&h.note), markdown_tags(&h.tags), h.color.clone(), page_label(h), day(h.created_at)]
        })
        .collect();
    template.render(&document, &marks, limit)
}

/// An image in Markdown, with the address of the original site. Its description is on one line, and nothing in it or in the address ends the
/// image too early. U+FEFF is white space here, because it is in JavaScript. `markdownImage` in `app/src/lib/highlight.ts` has the same rule, and `markdown_images.json` the cases for the tests of
/// both.
fn markdown_image(text: &str, address: &str) -> String {
    let mut caption = String::new();
    for c in text.split(|c: char| c.is_whitespace() || c == '\u{feff}').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ").chars() {
        if matches!(c, '\\' | '[' | ']') {
            caption.push('\\');
        }
        caption.push(c);
    }
    let mut out = format!("![{caption}](");
    for c in address.chars() {
        match c {
            ' ' => out += "%20",
            '(' => out += "%28",
            ')' => out += "%29",
            '<' => out += "%3C",
            '>' => out += "%3E",
            '\\' => out += "%5C",
            _ => out.push(c),
        }
    }
    out + ")"
}

/// A tag as one word with a `#`, which Obsidian reads: spaces and signs that end a tag there become a `-`, one for several
/// of them. None if only signs are left: `#` alone would be a heading. `markdownTag` in `app/src/lib/highlight.ts` has the
/// same rule, and `markdown_tags.json` the cases for the tests of both.
fn markdown_tag(tag: &str) -> Option<String> {
    let ends = |c: char| {
        c.is_whitespace()
            || (c.is_ascii_punctuation() && !matches!(c, '-' | '_' | '/'))
            || matches!(c, '\u{feff}' | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{205e}')
    };
    let word = tag.split(ends).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-");
    word.contains(|c| !matches!(c, '-' | '_' | '/')).then(|| format!("#{word}"))
}

/// The properties at the top of a Markdown file, in YAML. Obsidian shows them.
fn front_matter(d: &Document) -> String {
    let mut out = format!("---\ntitle: {}\n", yaml(&d.title));
    for (name, value) in [("url", &d.url), ("author", &d.author)] {
        if let Some(value) = value.as_deref().filter(|v| !v.is_empty()) {
            out += &format!("{name}: {}\n", yaml(value));
        }
    }
    out += &format!("saved: {}\n", d.saved_at.format("%Y-%m-%d"));
    if !d.tags.is_empty() {
        out += &format!("tags: [{}]\n", d.tags.iter().map(|t| yaml(t)).collect::<Vec<_>>().join(", "));
    }
    out + "---\n"
}

/// Text in double quotes for YAML. That is JSON, with the characters escaped too that YAML does not allow or reads as the
/// end of a line.
fn yaml(text: &str) -> String {
    let mut out = String::new();
    for c in json!(text).to_string().chars() {
        match c {
            '\u{7f}'..='\u{9f}' | '\u{2028}' | '\u{2029}' | '\u{feff}' | '\u{fffe}' | '\u{ffff}' => out += &format!("\\u{:04x}", c as u32),
            _ => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------- file names

/// The longest name of a file, without its ending. File systems count bytes (255 on most), and a character can have 4.
const MAX_NAME: usize = 100;
const MAX_NAME_BYTES: usize = 200;

/// A title as the name of a file, without the ending. It works on Windows, macOS and Linux.
pub fn file_name(title: &str) -> String {
    let clean = |c: char| match c {
        '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
        // Marks for the direction of the text can make a name look like another one.
        '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}' => ' ',
        c if c.is_control() => ' ',
        c => c,
    };
    let text: String = title.nfc().map(clean).collect();
    let mut name = String::new();
    for c in text.split_whitespace().collect::<Vec<_>>().join(" ").trim_start_matches(['.', ' ']).chars().take(MAX_NAME) {
        if name.len() + c.len_utf8() > MAX_NAME_BYTES {
            break;
        }
        name.push(c);
    }
    // The end can be the first half of a joined emoji.
    let name = name.trim_end_matches(['.', ' ', '\u{200d}']);
    if name.is_empty() {
        return "Untitled".into();
    }
    // Windows has devices with these names, also with something after a dot.
    let stem = name.split('.').next().unwrap_or("").trim_end().to_lowercase();
    let port = |p: &str| {
        stem.strip_prefix(p).is_some_and(|n| n.chars().count() == 1 && n.chars().all(|c| matches!(c, '0'..='9' | '¹' | '²' | '³')))
    };
    if matches!(stem.as_str(), "con" | "prn" | "aux" | "nul" | "conin$" | "conout$") || port("com") || port("lpt") {
        return format!("_{name}");
    }
    name.to_string()
}

/// Equal for two names that are one file on macOS or Windows, where capitals do not count. First to capitals, because some
/// small letters have the same capital, such as `σ` and `ς`. An accent of its own is the same as one in its letter.
pub fn same_file(name: &str) -> String {
    name.to_uppercase().to_lowercase().nfc().collect()
}

/// Gives each file of a ZIP a name of its own.
pub struct Names {
    ending: &'static str,
    /// See `same_file`.
    taken: HashSet<String>,
}

impl Names {
    pub fn new(ending: &'static str) -> Names {
        Names { ending, taken: HashSet::new() }
    }

    /// The name for a document. The second one with a title gets a part of its id, which stays the same in the next export.
    pub fn next(&mut self, title: &str, id: &str) -> String {
        let name = file_name(title);
        let short: String = id.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
        let candidates = [name.clone(), format!("{name} ({short})")].into_iter().chain((2..).map(|n| format!("{name} ({short} {n})")));
        for candidate in candidates {
            if self.taken.insert(same_file(&candidate)) {
                return format!("{candidate}.{}", self.ending);
            }
        }
        unreachable!("the numbers do not end")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn text(v: &Value) -> Option<String> {
        v.as_str().map(str::to_string)
    }

    fn time(v: &Value) -> DateTime<Utc> {
        v.as_str().unwrap_or("2026-01-05T23:30:00.000Z").parse().unwrap()
    }

    fn list(v: &Value) -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(text).collect()
    }

    fn document(v: &Value) -> Document {
        Document {
            title: text(&v["title"]).unwrap_or_else(|| "T".into()),
            url: text(&v["url"]),
            author: text(&v["author"]),
            site_name: text(&v["site_name"]),
            note: text(&v["note"]),
            tags: list(&v["tags"]),
            published_at: text(&v["published_at"]),
            saved_at: time(&v["saved_at"]),
            ..Document::default()
        }
    }

    fn highlight(v: &Value) -> Highlight {
        Highlight {
            text: text(&v["text"]).unwrap(),
            note: text(&v["note"]),
            page: v["page"].as_i64().or(v["text_page"].as_i64()),
            tags: list(&v["tags"]),
            color: text(&v["color"]).unwrap_or_else(|| "yellow".into()),
            image: text(&v["image"]),
            created_at: time(&v["created_at"]),
            ..Highlight::default()
        }
    }

    #[test]
    fn tags_in_markdown() {
        let cases: Vec<(String, Option<String>)> = serde_json::from_str(include_str!("markdown_tags.json")).unwrap();
        for (tag, expected) in cases {
            assert_eq!(markdown_tag(&tag), expected, "{tag:?}");
        }
    }

    #[test]
    fn images_in_markdown() {
        let cases: Vec<(String, String, String)> = serde_json::from_str(include_str!("markdown_images.json")).unwrap();
        for (text, address, expected) in cases {
            assert_eq!(markdown_image(&text, &address), expected);
        }
    }

    #[test]
    fn templates() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("template_cases.json")).unwrap();
        assert!(cases.len() >= 25);
        for case in cases {
            let name = &case["name"];
            let source = case["template"].as_str().unwrap();
            let expected_problem = &case["problem"];
            let blank = case["blank"] == true;
            assert_eq!(template::is_blank(source), blank, "{name}");
            assert_eq!(OwnFormat::read(source).is_some(), !blank && expected_problem.is_null(), "{name}");
            let template = match Template::parse(source) {
                Ok(template) => template,
                Err(p) => {
                    assert_eq!(&json!([p.line, p.position, p.message]), expected_problem, "{name}");
                    continue;
                }
            };
            assert!(expected_problem.is_null(), "{name}: no problem was found");
            let d = document(&case["document"]);
            let highlights: Vec<Highlight> = case["highlights"].as_array().into_iter().flatten().map(highlight).collect();
            let limit = case["limit"].as_u64().map_or(template::MAX_OUTPUT, |n| n as usize);
            assert_eq!(from_template(&template, &d, &highlights, limit), text(&case["output"]), "{name}");
            if case["built_in"] == true {
                assert_eq!(notebook_markdown(&d.title, d.url.as_deref(), d.note.as_deref(), &highlights), case["output"], "{name}");
            }
        }
    }

    #[test]
    fn the_line_ends_do_not_matter() {
        for (source, properties) in
            [("---\ra: 1\r---\r", true), ("---\r\na: 1", true), ("--- \n", true), ("a\r---\r", false), ("----\n", false)]
        {
            assert_eq!(OwnFormat::read(source).unwrap().properties, properties, "{source:?}");
        }
        // Each line end is one character of the length.
        assert!(OwnFormat::read(&"a\r\n".repeat(template::MAX_LENGTH / 2)).is_some());
        assert!(OwnFormat::read(&"a\r\n".repeat(template::MAX_LENGTH / 2 + 1)).is_none());
    }

    #[test]
    fn a_template_has_a_limit() {
        assert!(Template::parse(&"a".repeat(template::MAX_LENGTH)).is_ok());
        // Two units each in JavaScript.
        assert!(Template::parse(&"\u{1f600}".repeat(template::MAX_LENGTH / 2)).is_ok());
        assert_eq!(
            Template::parse(&("\u{1f600}".repeat(template::MAX_LENGTH / 2) + "a")).err().unwrap().message,
            "The template is longer than 8000 characters."
        );
    }

    /// The most sections that fit, and a document with many highlights: the time must not explode.
    #[test]
    fn a_heavy_template_ends_soon() {
        let started = std::time::Instant::now();
        let loops = Template::parse(&"{{#highlights}}{{/highlights}}".repeat(266)).unwrap();
        let marks: Vec<Highlight> = (0..10_000).map(|i| Highlight { text: format!("words {i}"), ..Default::default() }).collect();
        assert_eq!(from_template(&loops, &Document::default(), &marks, template::MAX_OUTPUT).as_deref(), Some(""));
        let all = Template::parse(&format!("{{{{#highlights}}}}{}{{{{/highlights}}}}", "{{quote}}".repeat(880))).unwrap();
        assert_eq!(from_template(&all, &Document::default(), &marks, template::MAX_OUTPUT), None);
        let deep = Template::parse(&format!("{}x{}", "{{^url}}".repeat(490), "{{/url}}".repeat(490))).unwrap();
        assert_eq!(from_template(&deep, &Document::default(), &[], template::MAX_OUTPUT).as_deref(), Some("x"));
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }
}
