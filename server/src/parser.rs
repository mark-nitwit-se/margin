//! Extracts a clean, sanitized article from a web page.

use crate::db;
use anyhow::Result;
use dom_smoothie::dom_query::{Document, NodeRef};
use dom_smoothie::Readability;

pub struct Parsed {
    pub title: String,
    pub author: Option<String>,
    pub site_name: Option<String>,
    pub excerpt: Option<String>,
    pub image_url: Option<String>,
    pub published_at: Option<String>,
    pub content_html: SafeHtml,
    pub content_text: String,
    pub word_count: i64,
}

/// HTML that can be stored and shown: only `sanitize` and `sanitize_pdf_text` make it. It has no NUL character, so it needs no `db::clean`.
#[derive(Debug, Clone, PartialEq)]
pub struct SafeHtml(String);

impl SafeHtml {
    fn new(clean: String) -> SafeHtml {
        SafeHtml(db::clean(clean))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::ops::Deref for SafeHtml {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SafeHtml {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub fn sanitize(html: &str) -> SafeHtml {
    let clean = ammonia::Builder::default()
        .add_tags(["figure", "figcaption", "picture", "source", "video", "audio"])
        .add_tag_attributes("source", ["src", "srcset", "type"])
        .add_tag_attributes("video", ["src", "controls", "poster"])
        .add_tag_attributes("audio", ["src", "controls"])
        .link_rel(Some("noopener noreferrer"))
        .clean(html)
        .to_string();
    SafeHtml::new(clean)
}

/// The same for the text that Margin made of a PDF (reflow.rs). It has only what is in there: paragraphs, headings and lists, and the
/// marks of the pages, whose attributes can be numbers only.
pub fn sanitize_pdf_text(html: &str) -> SafeHtml {
    let marks = ["data-page", "data-height", "data-empty", "data-last"];
    let clean = ammonia::Builder::empty()
        .generic_attributes(Default::default())
        .tags(["p", "h2", "h3", "h4", "ul", "ol", "li", "sup", "span"].into())
        .add_tag_attributes("ol", ["start"])
        .add_tag_attributes("span", marks)
        .attribute_filter(|_, _, value| {
            (!value.is_empty() && value.len() <= 7 && value.bytes().all(|b| b.is_ascii_digit())).then(|| value.into())
        })
        .clean(html)
        .to_string();
    SafeHtml::new(clean)
}

/// What a browser has as the text content of the HTML from `sanitize_pdf_text`. The offsets of highlights are into this, in UTF-16
/// units. That HTML has no other `<` and no other entities.
pub fn pdf_text_content(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find(['<', '&']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with('<') {
            rest = rest.find('>').map_or("", |end| &rest[end + 1..]);
            continue;
        }
        let known =
            [("&amp;", '&'), ("&lt;", '<'), ("&gt;", '>'), ("&nbsp;", '\u{a0}')].into_iter().find(|(name, _)| rest.starts_with(name));
        let (name, c) = known.unwrap_or(("&", '&'));
        out.push(c);
        rest = &rest[name.len()..];
    }
    out.push_str(rest);
    out
}

/// What is inside `<body>`. A document without one, such as a piece of HTML, gives all of its content, but not
/// what belongs in the head: the sanitizer would keep the text of `<title>`.
pub fn body_of(html: &str) -> String {
    Document::from(html).select("body").inner_html().to_string()
}

/// Elements that a browser shows apart from the text around them. The words on both sides of an edge are different words.
fn separates_words(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "body"
            | "br"
            | "caption"
            | "center"
            | "dd"
            | "details"
            | "dialog"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "legend"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "option"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "ul"
    )
}

/// The text of a page for search, excerpts and word counts, with single spaces. There is a space between two blocks, also
/// when the HTML has none, and never one inside a word that has inline elements in it. The offsets of highlights do not
/// come from this text: the browser counts them in the page itself.
pub fn html_to_text(html: &str) -> String {
    let doc = Document::from(html);
    let Some(body) = doc.body() else { return String::new() };
    let mut text = String::new();
    let edge = |node: &NodeRef, text: &mut String| {
        if node.node_name().is_some_and(|tag| separates_words(&tag)) {
            text.push(' ');
        }
    };
    // Not recursive: a page can have very deep nesting.
    let mut node = body;
    'walk: loop {
        if node.is_text() {
            text.push_str(&node.text());
        }
        edge(&node, &mut text);
        if let Some(child) = node.first_child() {
            node = child;
            continue;
        }
        // The end of this element, and of each one that ends with it.
        loop {
            edge(&node, &mut text);
            if node.id == body.id {
                break 'walk;
            }
            if let Some(next) = node.next_sibling() {
                node = next;
                break;
            }
            match node.parent() {
                Some(parent) => node = parent,
                None => break 'walk,
            }
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn first_image(html: &str) -> Option<String> {
    let doc = Document::from(html);
    doc.select("img").attr("src").map(|s| s.to_string())
}

pub fn excerpt_of(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max).collect();
    format!("{}…", cut.trim_end())
}

pub fn host_of(url: &str) -> Option<String> {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
}

/// Finds an RSS or Atom link in an HTML page.
pub fn discover_feed(html: &str, base: &str) -> Option<String> {
    let doc = Document::from(html);
    let sel = doc.select(r#"link[rel="alternate"][type="application/rss+xml"], link[rel="alternate"][type="application/atom+xml"], link[rel="alternate"][type="application/feed+json"]"#);
    let href = sel.attr("href")?.to_string();
    url::Url::parse(base).ok()?.join(&href).ok().map(|u| u.to_string())
}

pub fn parse_article(html: &str, url: &str) -> Result<Parsed> {
    let mut readability = Readability::new(html, Some(url), None).map_err(|e| anyhow::anyhow!("{e}"))?;
    let article = readability.parse().map_err(|e| anyhow::anyhow!("{e}"))?;
    let content_html = sanitize(&article.content);
    let content_text = html_to_text(&content_html);
    let word_count = content_text.split_whitespace().count() as i64;
    let excerpt = article.excerpt.filter(|e| !e.trim().is_empty()).or_else(|| Some(excerpt_of(&content_text, 280)));
    Ok(Parsed {
        title: if article.title.trim().is_empty() { url.to_string() } else { article.title.trim().to_string() },
        author: article.byline.map(|b| b.trim().to_string()).filter(|b| !b.is_empty()),
        site_name: article.site_name.filter(|s| !s.trim().is_empty()).or_else(|| host_of(url)),
        excerpt,
        image_url: article.image.filter(|s| s.starts_with("http")),
        published_at: article.published_time,
        content_html,
        content_text,
        word_count,
    })
}

/// Makes a text safe between tags and in an attribute with double quotes. The only way for a text to get on the page.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_of_a_pdf_has_only_what_margin_puts_in_it() {
        let made = "<span data-page=\"12\" data-height=\"842\"></span><h2>A &amp; b</h2><p>x<sup>1</sup> <span data-page=\"13\"></span>y</p><ol start=\"3\"><li>z</li></ol>";
        assert_eq!(sanitize_pdf_text(made).as_str(), made);
        for (bad, good) in [
            ("<p onclick=\"x()\" class=\"a\" style=\"color:red\" id=\"b\">x</p>", "<p>x</p>"),
            ("<span data-page=\"1 onload\" data-height=\"\" data-x=\"1\" title=\"1\">x</span>", "<span>x</span>"),
            ("<span data-page=\"12345678\"></span>", "<span></span>"),
            ("<p data-page=\"1\">x</p>", "<p>x</p>"),
            ("<a href=\"https://x.example.com\">x</a><img src=\"https://x.example.com/1.png\"><b>y</b>", "xy"),
            ("<script>alert(1)</script><!-- c -->x", "x"),
        ] {
            assert_eq!(sanitize_pdf_text(bad).as_str(), good, "{bad}");
        }
        let text = "a < b & c > d\u{a0}e \"x\" 'y' &amp; é 😀";
        let html = sanitize_pdf_text(&format!(
            "<span data-page=\"1\" data-empty=\"1\"></span><h2>One</h2>\n<p>{}<sup>2</sup></p>",
            text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        ));
        assert_eq!(pdf_text_content(&html), format!("One\n{text}2"));
        // Pages from the web get no marks.
        assert_eq!(sanitize("<p><span data-page=\"3\">x</span></p><hr data-page=\"3\">").as_str(), "<p><span>x</span></p><hr>");
    }

    #[test]
    fn blocks_are_separate_words() {
        for (html, text) in [
            ("<h2>Heading one</h2><p>First paragraph.</p>", "Heading one First paragraph."),
            ("<p>one</p><p>two</p>three<div>four</div>five", "one two three four five"),
            ("one<br>two<br/>three<hr>four", "one two three four"),
            ("<ul><li>one<ul><li>two</li><li>three</li></ul></li><li>four</li></ul>five", "one two three four five"),
            ("<table><thead><tr><th>a</th><th>b</th></tr></thead><tbody><tr><td>1</td><td>2</td></tr></tbody></table>", "a b 1 2"),
            (
                "<figure><img src=\"x\"><figcaption>caption</figcaption></figure><blockquote>quote</blockquote><pre>code</pre>",
                "caption quote code",
            ),
            ("<dl><dt>term</dt><dd>meaning</dd></dl><section>s</section><article>a</article>", "term meaning s a"),
            // A block inside an inline element.
            ("<a href=\"x\"><h3>title</h3><p>text</p></a>", "title text"),
            ("", ""),
        ] {
            assert_eq!(html_to_text(html), text, "{html}");
        }
    }

    #[test]
    fn inline_elements_do_not_cut_words() {
        assert_eq!(html_to_text("<p>un<b>believ</b>able</p>"), "unbelievable");
        assert_eq!(
            html_to_text("<p>a<i>b<a href=\"x\">c</a></i>d, <span>e</span>\n  <em>f</em><!-- x -->g<sup>2</sup></p>"),
            "abcd, e fg2"
        );
        assert_eq!(html_to_text("caf&eacute;&nbsp;&amp; bar"), "café & bar");
    }

    #[test]
    fn deep_nesting_is_not_a_problem() {
        let html = format!("{}x{}y", "<div>".repeat(5_000), "</div>".repeat(5_000));
        assert_eq!(html_to_text(&html), "x y");
    }

    #[test]
    fn an_article_counts_each_word() {
        let html = format!(
            "<html><head><title>T</title></head><body><article><h2>Heading one</h2><p>First {}</p><p>Last</p></article></body></html>",
            "word ".repeat(200)
        );
        let page = parse_article(&html, "https://x.example.com/a").unwrap();
        assert!(page.content_text.contains("one First") && page.content_text.ends_with("word Last"), "{}", page.content_text);
        assert_eq!(page.word_count, 204);
    }
}
