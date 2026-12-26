//! Fetches a web page and extracts a clean, sanitized article from it.

use crate::net::Fetcher;
use anyhow::{Context, Result};
use dom_smoothie::dom_query::Document;
use dom_smoothie::Readability;

pub struct Parsed {
    pub title: String,
    pub author: Option<String>,
    pub site_name: Option<String>,
    pub excerpt: Option<String>,
    pub image_url: Option<String>,
    pub published_at: Option<String>,
    pub content_html: String,
    pub content_text: String,
    pub word_count: i64,
}

pub async fn fetch_html(http: &Fetcher, url: &str) -> Result<(String, String)> {
    let mut url = url.to_string();
    // Follows HTML "meta refresh" redirects, which the HTTP client does not see.
    for _ in 0..3 {
        let resp = http
            .get(&url)?
            .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
            .header("Accept-Language", "en-US,en;q=0.9")
            .send()
            .await
            .context("request failed")?;
        let resp = resp.error_for_status().context("the site returned an error")?;
        let final_url = resp.url().to_string();
        let body = resp.text().await.context("could not read the page")?;
        match meta_refresh(&body, &final_url) {
            Some(next) if next != final_url => url = next,
            _ => return Ok((final_url, body)),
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

pub fn sanitize(html: &str) -> String {
    ammonia::Builder::default()
        .add_tags(["figure", "figcaption", "picture", "source", "video", "audio"])
        .add_tag_attributes("source", ["src", "srcset", "type"])
        .add_tag_attributes("video", ["src", "controls", "poster"])
        .add_tag_attributes("audio", ["src", "controls"])
        .link_rel(Some("noopener noreferrer"))
        .clean(html)
        .to_string()
}

/// What is inside `<body>`. A document without one, such as a piece of HTML, gives all of its content, but not
/// what belongs in the head: the sanitizer would keep the text of `<title>`.
pub fn body_of(html: &str) -> String {
    Document::from(html).select("body").inner_html().to_string()
}

pub fn html_to_text(html: &str) -> String {
    let doc = Document::from(html);
    let text = doc.select("body").text().to_string();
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
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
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
    let excerpt = article
        .excerpt
        .filter(|e| !e.trim().is_empty())
        .or_else(|| Some(excerpt_of(&content_text, 280)));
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
