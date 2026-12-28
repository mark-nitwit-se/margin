//! Discussions on Hacker News, with all their comments. The article extraction keeps only the post at the top.
//!
//! `parse` reads the HTML of an item page as the site sends it, and `article` writes one text from it: the story, then each comment
//! with its author and date, and the replies in a `<blockquote>`. `read` puts the pages of a long discussion together. A page that
//! does not look like an item page gives nothing, and then the ordinary extraction has its turn.
//!
//! A client can send any HTML under the address of an item, so what comes out must never be much larger than what went in: see
//! `MOST_COMMENTS`, `MOST_TEXT`, `rows` and `author`.

use crate::fetch::classify_fetch_error;
use crate::fetch::{self, Body};
use crate::net::Fetcher;
use crate::parser::{self, Parsed};
use crate::parser::{escape, SafeHtml};
use dom_smoothie::dom_query::{Document, NodeRef, Selection};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{timeout_at, Instant};
use url::Url;

const HOST: &str = "news.ycombinator.com";
const SITE: &str = "Hacker News";
/// The most pages of one discussion.
const MOST_PAGES: usize = 10;
/// The pauses before a further page, and before its second and third attempt. The site stops clients that ask too fast.
#[cfg(not(test))]
const PAUSES: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(15)];
#[cfg(test)]
const PAUSES: [Duration; 3] = [Duration::from_millis(10); 3];
/// The time for all further pages together. There is one worker, and this must not hold it up for long.
#[cfg(not(test))]
const MAX_TIME: Duration = Duration::from_secs(120);
#[cfg(test)]
const MAX_TIME: Duration = Duration::from_secs(4);
/// The most comments of one discussion, and the most bytes of HTML in them. The largest ones of the site have some thousand comments.
const MOST_COMMENTS: usize = 20_000;
const MOST_TEXT: usize = 5 * 1024 * 1024;
/// The longest name, in characters. The site allows 15. It stands beside each reply that is too deep, so a long one would come out often.
const LONGEST_NAME: usize = 40;
/// Replies go in at most so many quotes. A deeper one says whom it answers. A phone has no room for more.
const DEEPEST: usize = 8;

/// The URL and the id of the item, if this is the address of an item page.
fn item(address: &str) -> Option<(Url, String)> {
    let url =
        Url::parse(address).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str() == Some(HOST) && u.path() == "/item")?;
    let id = url.query_pairs().find(|(name, _)| name == "id")?.1.into_owned();
    (!id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())).then_some((url, id))
}

/// The address of a page of this item: the host, the path and the id, with the scheme and the port of the address that was saved. A user
/// name and a password are left out. Nothing of it comes from a page, so no page can send the server elsewhere.
fn page_address(url: &Url, id: &str, page: usize) -> String {
    let mut url = url.clone();
    // These two work for every address with a host.
    let _ = (url.set_username(""), url.set_password(None));
    url.set_fragment(None);
    url.set_query(Some(&if page > 1 { format!("id={id}&p={page}") } else { format!("id={id}") }));
    url.into()
}

/// The number of the page in the address.
fn page_number(url: &Url) -> usize {
    url.query_pairs().find(|(name, _)| name == "p").and_then(|(_, n)| n.parse().ok()).unwrap_or(1)
}

/// The address where the discussion of an item page begins.
pub fn first_page(address: &str) -> Option<String> {
    item(address).map(|(url, id)| page_address(&url, &id, 1))
}

#[derive(Debug, Default)]
struct Thread {
    title: String,
    /// The address of the story, if it is not only a text.
    link: Option<String>,
    points: Option<String>,
    author: Option<String>,
    /// As the site writes it, in UTC: `2006-10-09T18:21:51`.
    date: Option<String>,
    /// HTML that is not sanitized yet.
    text: String,
    /// The page of a single comment: the story that it belongs to, as its name and address.
    on: Option<(String, String)>,
    comments: Vec<Comment>,
    /// The number of the next page.
    next: Option<usize>,
    /// Not all comments of this page are here, because there was no room for more.
    cut: bool,
}

/// How much can still come from the comments.
#[derive(Debug, Clone, Copy)]
struct Room {
    comments: usize,
    text: usize,
}

const ALL_ROOM: Room = Room { comments: MOST_COMMENTS, text: MOST_TEXT };

impl Room {
    /// What these comments leave.
    fn after(comments: &[Comment]) -> Room {
        Room {
            comments: MOST_COMMENTS.saturating_sub(comments.len()),
            text: MOST_TEXT.saturating_sub(comments.iter().map(|c| c.text.len()).sum()),
        }
    }
}

#[derive(Debug)]
struct Comment {
    id: String,
    depth: usize,
    author: Option<String>,
    date: Option<String>,
    /// What the site says about it, such as `[dead]`.
    marks: Vec<&'static str>,
    /// HTML that is not sanitized yet.
    text: String,
}

/// The one line of the text of these elements.
fn line(found: &Selection) -> Option<String> {
    let text = found.text().split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

fn author(head: &Selection) -> Option<String> {
    line(&head.select(r#"a[href^="user?id="]"#).first()).map(|name| name.chars().take(LONGEST_NAME).collect())
}

/// The title has the time, and in newer pages the seconds since 1970 after it.
fn date(head: &Selection) -> Option<String> {
    let title = head.select(".age").first().attr("title")?;
    let time = title.split_whitespace().next()?;
    chrono::NaiveDateTime::parse_from_str(time, "%Y-%m-%dT%H:%M:%S").ok().map(|_| time.to_string())
}

/// The text of a post or a comment. The site puts no paragraph around the first one, or around what follows some code.
fn paragraphs(text: &NodeRef, base: &Url) -> String {
    let (mut out, mut open) = (String::new(), false);
    for child in text.children() {
        let block = child.node_name().is_some_and(|tag| matches!(&*tag, "p" | "pre"));
        if !block && !open && child.text().trim().is_empty() {
            continue;
        }
        if block || !open {
            out.push_str(if open { "</p>" } else { "" });
            out.push_str(if block { "" } else { "<p>" });
            open = !block;
        }
        // Relative links would go to this server.
        for link in Selection::from(child).select("a[href]").iter().chain(Some(Selection::from(child)).filter(|s| s.is("a[href]"))) {
            if let Some(to) = link.attr("href").and_then(|href| base.join(&href).ok()) {
                link.set_attr("href", to.as_str());
            }
        }
        if !(block && child.text().trim().is_empty()) {
            out.push_str(&child.html());
        }
    }
    out.push_str(if open { "</p>" } else { "" });
    out
}

/// The text of a comment, or what the site shows in its place, such as `[flagged]`.
fn comment_text(cell: &Selection, base: &Url) -> String {
    cell.select(".reply").remove();
    match cell.select(".commtext").nodes().first() {
        Some(text) => paragraphs(text, base),
        None => line(&cell.select(".comment").first()).map(|t| format!("<p>{}</p>", escape(&t))).unwrap_or_default(),
    }
}

/// The rows of the comments, in one walk over the page. A row in another one, or in the text of a comment, is part of that: the site
/// has none, and to write each with all that is in it would give the same text again and again.
fn rows(doc: &Document) -> Vec<NodeRef<'_>> {
    let mut found = vec![];
    let mut next = Some(doc.root());
    while let Some(node) = next {
        let row = node.has_name("tr") && node.has_class("comtr");
        if row {
            found.push(node);
        }
        let inside = if row || node.has_class("commtext") { None } else { node.first_child() };
        // Else the next node that is not in this one.
        next = inside.or_else(|| {
            let mut up = Some(node);
            loop {
                match up?.next_sibling() {
                    Some(sibling) => return Some(sibling),
                    None => up = up?.parent(),
                }
            }
        });
    }
    found
}

/// Reads an item page. Nothing if this is another page, such as one that says to slow down.
fn parse(html: &str, address: &str, room: Room) -> Option<Thread> {
    // Relative links are made from the short address. What else is in `address` must not come out with each of them.
    let (url, id) = item(address)?;
    let base = Url::parse(&page_address(&url, &id, 1)).ok()?;
    let doc = Document::from(html);
    let top = doc.select("table.fatitem").first();
    let row = top.select("tr.athing").first();
    let mut thread = Thread::default();
    let story = row.select(".titleline > a").first();
    let head = if let Some(title) = line(&story) {
        thread.title = title;
        // A post without a link has its own address here.
        thread.link = story
            .attr("href")
            .and_then(|href| base.join(&href).ok())
            .filter(|to| matches!(to.scheme(), "http" | "https") && item(to.as_str()).is_none())
            .map(Into::into);
        thread.text = top.select(".toptext").nodes().first().map(|t| paragraphs(t, &base)).unwrap_or_default();
        top.select(".subtext").first()
    } else if !row.select(".commtext").is_empty() {
        // The page of one comment and its replies.
        let page = line(&doc.select("title").first()).unwrap_or_default();
        thread.title = page.strip_suffix(&format!(" | {SITE}")).unwrap_or(&page).to_string();
        let on = row.select(".onstory").first().select("a").first();
        thread.on = line(&on).zip(on.attr("href").and_then(|href| base.join(&href).ok()).map(Into::into));
        thread.text = comment_text(&row, &base);
        row.select(".comhead").first()
    } else {
        return None;
    };
    (thread.points, thread.author, thread.date) = (line(&head.select(".score")), author(&head), date(&head));

    let mut left = room;
    for row in rows(&doc).into_iter().map(Selection::from) {
        let indent = row.select("td.ind").first();
        // Older pages have only the width of an empty image.
        let depth = indent
            .attr("indent")
            .and_then(|n| n.parse().ok())
            .or_else(|| indent.select("img").attr("width")?.parse::<usize>().ok().map(|w| w / 40));
        let head = row.select(".comhead").first();
        let (author, date) = (author(&head), date(&head));
        head.select(".navs, .onstory").remove();
        let says = head.text();
        let text = comment_text(&row, &base);
        if left.comments == 0 || text.len() > left.text {
            thread.cut = true;
            break;
        }
        left = Room { comments: left.comments - 1, text: left.text - text.len() };
        thread.comments.push(Comment {
            id: row.attr("id").map(|id| id.to_string()).unwrap_or_default(),
            depth: depth.unwrap_or(0),
            author,
            date,
            marks: ["[dead]", "[flagged]"].into_iter().filter(|mark| says.contains(mark)).collect(),
            text,
        });
    }
    let more = doc.select("a.morelink").attr("href").and_then(|href| base.join(&href).ok());
    thread.next = more.and_then(|to| to.query_pairs().find(|(name, _)| name == "p")?.1.parse().ok());
    Some(thread)
}

/// `9 Oct 2006`. The site shows times such as "3 hours ago", which say nothing in a copy.
fn day(date: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(date, "%Y-%m-%dT%H:%M:%S").map(|d| d.format("%-d %b %Y").to_string()).unwrap_or_default()
}

/// What the text of a discussion can have. The site itself has only paragraphs, links, italics and code.
fn only_text(html: &str) -> SafeHtml {
    let clean = ammonia::Builder::empty()
        .tags(["p", "a", "i", "em", "b", "strong", "pre", "code", "br", "blockquote", "h2"].into())
        .tag_attributes([("a", ["href"].into())].into())
        .generic_attributes(Default::default())
        .clean(html)
        .to_string();
    parser::sanitize(&clean)
}

/// Writes the discussion as an article. `before` is the address of the first page if the text begins with a later one, and `goes_on`
/// that of the first page that is not in it, or not as a whole.
fn article(thread: Thread, before: Option<String>, goes_on: Option<String>) -> Parsed {
    let mut html = String::new();
    if let Some(address) = before {
        html += &format!("<p><em><a href=\"{}\">Earlier comments are at {SITE}.</a></em></p>", escape(&address));
    }
    if let Some(link) = &thread.link {
        let short = link.split_once("://").map_or(link.as_str(), |(_, rest)| rest).trim_end_matches('/');
        html += &format!("<p>Link: <a href=\"{}\">{}</a></p>", escape(link), escape(&parser::excerpt_of(short, 100)));
    }
    if let Some((name, address)) = &thread.on {
        html += &format!("<p>A comment on <a href=\"{}\">{}</a></p>", escape(address), escape(name));
    }
    let by = thread.author.as_ref().map(|a| format!("by <strong>{}</strong>", escape(a)));
    let on = thread.date.as_deref().map(|d| format!("on {}", day(d)));
    let about: Vec<String> = [thread.points.as_deref().map(escape), by, on].into_iter().flatten().collect();
    if !about.is_empty() {
        html += &format!("<p>{}</p>", about.join(" "));
    }
    html += &thread.text;
    let count = thread.comments.len();
    html += &match count {
        0 => "<h2>No comments</h2>".to_string(),
        1 => "<h2>1 comment</h2>".to_string(),
        n => format!("<h2>{n} comments</h2>"),
    };

    // The authors from the top down to the comment before this one.
    let mut above: Vec<Option<&str>> = vec![];
    let mut open = 0;
    for c in &thread.comments {
        above.truncate(c.depth);
        let quotes = above.len().min(DEEPEST);
        if quotes > open {
            // Never more than one: a comment is at most one deeper than the one before it.
            html += "<blockquote>";
        }
        html += &"</blockquote>".repeat(open.saturating_sub(quotes));
        open = quotes;
        let mut head = c.author.as_ref().map(|a| format!("<strong>{}</strong>", escape(a))).unwrap_or_default();
        let to = above.last().copied().flatten().filter(|_| above.len() > DEEPEST).map(|to| format!("to {}", escape(to)));
        for part in to.into_iter().chain(c.date.as_deref().map(day)).chain(c.marks.iter().map(|m| m.to_string())) {
            head += if head.is_empty() { "" } else { " · " };
            head += &part;
        }
        if !head.is_empty() {
            html += &format!("<p>{head}</p>");
        }
        html += &c.text;
        above.push(c.author.as_deref());
    }
    html += &"</blockquote>".repeat(open);
    if let Some(address) = goes_on {
        html += &format!("<p><em><a href=\"{}\">The discussion goes on at {SITE}.</a></em></p>", escape(&address));
    }

    let content_html = only_text(&html);
    let content_text = parser::html_to_text(&content_html);
    let first = std::iter::once(&thread.text)
        .chain(thread.comments.iter().map(|c| &c.text))
        .map(|t| parser::html_to_text(t))
        .find(|t| !t.is_empty());
    Parsed {
        word_count: content_text.split_whitespace().count() as i64,
        title: thread.title,
        author: thread.author,
        site_name: Some(SITE.into()),
        excerpt: first.map(|t| parser::excerpt_of(&t, 280)),
        image_url: None,
        published_at: thread.date.map(|d| format!("{d}Z")),
        content_html,
        content_text,
    }
}

/// Parsing is CPU work. It runs off the async threads.
async fn parse_page(html: Arc<String>, address: String, room: Room) -> Option<Thread> {
    tokio::task::spawn_blocking(move || parse(&html, &address, room)).await.ok().flatten()
}

/// Fetches a further page, with a new attempt if it does not come or is another page, such as one that says to slow down. The log gets
/// no address, because a client can have sent the first page.
async fn further_page(http: &Fetcher, address: &str, room: Room) -> Option<Thread> {
    for pause in PAUSES {
        tokio::time::sleep(pause).await;
        match fetch::fetch(http, address).await {
            Ok(fetch::Fetched { url, body: Body::Html(html) }) => match parse_page(Arc::new(html), url, room).await {
                Some(thread) => return Some(thread),
                None => tracing::warn!("a further page of a discussion was another page"),
            },
            Ok(_) => tracing::warn!("a further page of a discussion was another page"),
            Err(e) => tracing::warn!("a further page of a discussion could not be read: {}", classify_fetch_error(&e).0),
        }
    }
    None
}

/// Reads the page of an item, and the further pages of a long discussion if there is a way to fetch them. Whatever goes wrong with
/// those, what is here by then counts. Nothing if `address` or the page is not one of an item.
pub async fn read(http: Option<&Fetcher>, address: &str, html: Arc<String>) -> Option<Parsed> {
    let (url, id) = item(address)?;
    let first = page_number(&url);
    let mut thread = parse_page(html, address.to_string(), ALL_ROOM).await?;
    let mut seen: HashSet<String> = HashSet::new();
    thread.comments.retain(|c| c.id.is_empty() || seen.insert(c.id.clone()));

    let until = Instant::now() + MAX_TIME;
    let mut pages = 1;
    // The page where the text goes on.
    let mut next = if thread.cut { Some(first) } else { thread.next };
    while let (Some(page), Some(http), false) = (next, http, thread.cut || pages == MOST_PAGES) {
        let page_url = page_address(&url, &id, page);
        let Ok(Some(more)) = timeout_at(until, further_page(http, &page_url, Room::after(&thread.comments))).await else { break };
        let before = thread.comments.len();
        thread.comments.extend(more.comments.into_iter().filter(|c| c.id.is_empty() || seen.insert(c.id.clone())));
        thread.cut = more.cut;
        pages += 1;
        // Always forward, and never for nothing.
        next = if more.cut { Some(page) } else { more.next.filter(|n| *n > page && thread.comments.len() > before) };
    }
    let before = (first > 1).then(|| page_address(&url, &id, 1));
    let goes_on = next.map(|page| page_address(&url, &id, page));
    tokio::task::spawn_blocking(move || article(thread, before, goes_on)).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORY: &str = include_str!("fixtures/hn_story.html");
    const ASK: &str = include_str!("fixtures/hn_ask.html");
    const ADDRESS: &str = "https://news.ycombinator.com/item?id=101";

    #[test]
    fn addresses_of_items() {
        for (address, first) in [
            ("https://news.ycombinator.com/item?id=8863", Some("https://news.ycombinator.com/item?id=8863")),
            ("http://news.ycombinator.com/item?p=3&id=8863#9224", Some("http://news.ycombinator.com/item?id=8863")),
            ("https://user:pw@news.ycombinator.com:8443/item?id=8863", Some("https://news.ycombinator.com:8443/item?id=8863")),
            ("https://news.ycombinator.com/item", None),
            ("https://news.ycombinator.com/item?id=", None),
            ("https://news.ycombinator.com/item?id=8863x", None),
            ("https://news.ycombinator.com/user?id=8863", None),
            ("https://news.ycombinator.com/", None),
            ("https://news.ycombinator.com.example.com/item?id=1", None),
            ("https://example.com/item?id=1&host=news.ycombinator.com", None),
            ("https://news.ycombinator.com@example.com/item?id=1", None),
            ("ftp://news.ycombinator.com/item?id=1", None),
        ] {
            assert_eq!(first_page(address).as_deref(), first, "{address}");
        }
    }

    #[test]
    fn a_story_with_nested_comments() {
        let thread = parse(STORY, ADDRESS, ALL_ROOM).unwrap();
        assert_eq!(
            (thread.title.as_str(), thread.link.as_deref(), thread.next),
            ("Tide tables & how to read them", Some("https://tides.example.com/tables?a=1&b=2"), None)
        );
        let shape: Vec<_> = thread.comments.iter().map(|c| (c.id.as_str(), c.depth, c.author.as_deref(), c.marks.concat())).collect();
        assert_eq!(
            shape,
            [
                ("102", 0, Some("pilot"), String::new()),
                ("103", 1, Some("keeper"), String::new()),
                ("104", 2, Some("newcomer"), String::new()),
                ("105", 1, Some("spammer"), "[dead]".into()),
                ("106", 0, None, String::new()),
                ("107", 1, Some("ferry"), String::new()),
            ]
        );
        let page = article(thread, None, None);
        assert_eq!(
            page.content_html.replace("<blockquote>", "\n<blockquote>").replace("</blockquote>", "</blockquote>\n"),
            "<p>Link: <a href=\"https://tides.example.com/tables?a=1&amp;b=2\" rel=\"noopener noreferrer\">tides.example.com/tables?a=1&amp;b=2</a></p>\
<p>57 points by <strong>harbour</strong> on 9 Oct 2006</p><h2>6 comments</h2>\
<p><strong>pilot</strong> · 9 Oct 2006</p><p>Read the <i>datum</i> first.</p><p>Then see <a href=\"https://charts.example.com/a?b=1&amp;c=2\" rel=\"noopener noreferrer\">https://charts.example.com/a?b=1...</a></p>\
<pre><code>  height = datum + tide\n</code></pre><p>\nAfter the code.</p>\n\
<blockquote><p><strong>keeper</strong> · 9 Oct 2006</p><p>&gt; first\nSecond, <a href=\"https://news.ycombinator.com/item?id=90\" rel=\"noopener noreferrer\">after this</a>.</p>\n\
<blockquote><p><strong>newcomer</strong> · 10 Oct 2006</p><p>Why?</p></blockquote>\n\
<p><strong>spammer</strong> · 10 Oct 2006 · [dead]</p><p>Buy my charts</p></blockquote>\n\
<p>11 Oct 2006</p><p>[deleted]</p>\n\
<blockquote><p><strong>ferry</strong> · 11 Oct 2006</p><p>I agree.</p></blockquote>\n"
        );
        assert_eq!(
            (page.title.as_str(), page.author.as_deref(), page.site_name.as_deref()),
            ("Tide tables & how to read them", Some("harbour"), Some("Hacker News"))
        );
        assert_eq!(
            (page.excerpt.as_deref().unwrap().split(". ").next(), page.published_at.as_deref()),
            (Some("Read the datum first"), Some("2006-10-09T18:21:51Z"))
        );
        assert_eq!(page.word_count, page.content_text.split_whitespace().count() as i64);
        assert!(crate::import::parse_date(page.published_at.as_deref().unwrap()).is_some());
        // The reader gets what `sanitize` lets through, and nothing is lost there.
        assert_eq!(parser::sanitize(&page.content_html), page.content_html);
    }

    #[test]
    fn a_text_post_with_more_pages() {
        let address = "https://news.ycombinator.com/item?id=201";
        let thread = parse(ASK, address, ALL_ROOM).unwrap();
        assert_eq!(
            (thread.title.as_str(), thread.link.as_deref(), thread.next, thread.comments.len()),
            ("Ask HN: How do you keep notes?", None, Some(2), 1)
        );
        let page = article(thread, None, Some(page_address(&Url::parse(address).unwrap(), "201", 2)));
        assert!(
            page.content_html.starts_with(
                "<p>12 points by <strong>writer</strong> on 2 Jan 2025</p><p>I lose mine.</p><p>What works for you?</p><h2>1 comment</h2>"
            ),
            "{}",
            page.content_html
        );
        assert!(page.content_html.ends_with("<p><em><a href=\"https://news.ycombinator.com/item?id=201&amp;p=2\" rel=\"noopener noreferrer\">The discussion goes on at Hacker News.</a></em></p>"), "{}", page.content_html);
        assert_eq!(page.excerpt.as_deref(), Some("I lose mine. What works for you?"));
    }

    #[test]
    fn the_page_of_one_comment() {
        let html = r##"<html><head><title>Read the datum first. | Hacker News</title></head><body><table class="fatitem"><tr class="athing" id="102"><td class="ind"></td><td class="default">
            <span class="comhead"><a href="user?id=pilot" class="hnuser">pilot</a> <span class="age" title="2006-10-09T19:51:01 1160423461"><a href="item?id=102">x</a></span>
            <span class="navs"> | <a href="item?id=101">parent</a><span class="onstory"> | on: <a href="item?id=101">Tide tables</a></span></span></span>
            <div class="comment"><div class="commtext c00">Read the datum first.</div></div></td></tr></table>
            <table class="comment-tree"><tr class="athing comtr" id="103"><td><table><tr><td class="ind"><img src="s.gif" width="0"></td><td class="default"><span class="comhead"><a href="user?id=k">k</a></span>
            <div class="comment"><span class="commtext">Yes<div class="reply">reply</div></span></div></td></tr></table></td></tr></table></body></html>"##;
        let page = article(parse(html, "https://news.ycombinator.com/item?id=102", ALL_ROOM).unwrap(), None, None);
        assert_eq!((page.title.as_str(), page.author.as_deref()), ("Read the datum first.", Some("pilot")));
        assert_eq!(
            page.content_html.as_str(),
            "<p>A comment on <a href=\"https://news.ycombinator.com/item?id=101\" rel=\"noopener noreferrer\">Tide tables</a></p><p>by <strong>pilot</strong> on 9 Oct 2006</p>\
<p>Read the datum first.</p><h2>1 comment</h2><p><strong>k</strong></p><p>Yes</p>"
        );
    }

    #[test]
    fn other_pages_are_no_thread() {
        for html in [
            "",
            "Sorry.",
            "<html><body>Sorry, we're not able to serve your requests this quickly.</body></html>",
            "<form action=\"login\"><b>Login</b></form>",
            "<table class=\"fatitem\"><tr class=\"athing\"></tr></table>",
        ] {
            assert!(parse(html, ADDRESS, ALL_ROOM).is_none(), "{html}");
        }
        assert!(parse(STORY, "https://example.com/item?id=101", ALL_ROOM).is_none());
    }

    /// A page that only looks like one of the site, with everything that must not come through.
    #[test]
    fn a_hostile_page() {
        let row = |id: usize, depth: &str, text: &str| {
            format!(
                r#"<tr class="athing comtr" id="{id}"><td><table><tr><td class="ind" indent="{depth}"></td><td><span class="comhead"><a href="user?id=x">&lt;b onclick=x&gt;x</a></span><div class="comment"><div class="commtext">{text}</div></div></td></tr></table></td></tr>"#
            )
        };
        let mut rows = row(1, "99999999999999999999999", "<script>steal()</script><img src=x onerror=steal()><p onclick=steal() style=\"x\">a</p></blockquote></blockquote><iframe src=\"https://e.example.com\"></iframe>");
        rows += &row(2, "4000000000", "<a href=\"javascript:steal()\">j</a><a href=\"data:text/html,x\">d</a><a href=\"//e.example.com/x\" onclick=\"steal()\" target=\"_top\">e</a>");
        for n in 3..5_000 {
            rows += &row(n, &n.to_string(), "deep");
        }
        let html = format!(
            r#"<title>x</title><table class="fatitem"><tr class="athing"><td><span class="titleline"><a href="javascript:steal()">&lt;script&gt;T</a></span></td></tr></table><table>{rows}</table><a class="morelink" href="https://e.example.com/?p=7">More</a>"#
        );
        let thread = parse(&html, ADDRESS, ALL_ROOM).unwrap();
        assert_eq!((thread.link.as_deref(), thread.comments.len()), (None, 4_999));
        let page = article(thread, None, None);
        for bad in ["steal", "<script", "<img", "<iframe", "onclick=\"", "<b ", "style", "target", "javascript", "data:"] {
            assert!(!page.content_html.contains(bad), "{bad}: {}", &page.content_html[..600]);
        }
        assert!(page.content_html.contains("href=\"https://e.example.com/x\"") && page.content_html.contains("&lt;b onclick=x&gt;x"));
        assert_eq!(page.content_html.matches("<blockquote>").count(), DEEPEST);
        assert!(page.content_html.contains(" · to &lt;b onclick=x&gt;x</p>"));
    }

    fn item_page(inside: &str) -> String {
        format!(
            r#"<title>x</title><table class="fatitem"><tr class="athing"><td><span class="titleline"><a href="item?id=101">T</a></span></td></tr></table>{inside}"#
        )
    }

    /// Input that would come out many times over if each row was written with all that is in it.
    #[test]
    fn what_comes_out_is_never_much_more_than_what_went_in() {
        let long = "n".repeat(300_000);
        let replies = |n: usize| {
            (0..n)
                .map(|i| {
                    format!(r#"<tr class="comtr" id="{i}"><td class="ind" indent="{i}"></td><td><div class="commtext">r</div></td></tr>"#)
                })
                .collect::<String>()
        };
        let deep =
            r#"<tr class="comtr"><td class="ind" indent="8"></td><td><span class="comhead"><a href="user?id=x">NAME</a></span></td></tr>"#
                .replace("NAME", &long);
        let after_it = r#"<tr class="comtr"><td class="ind" indent="9"></td><td><div class="commtext">r</div></td></tr>"#.repeat(3_000);
        // The HTML parser itself is slow for deep elements that are no tables, whatever the page is, so there are fewer of those.
        for (name, inside, comments) in [
            ("rows in rows", r#"<table><tr class=comtr><td><div class=commtext>text"#.repeat(20_000), 1),
            ("rows in rows without a text", r#"<table><tr class=comtr><td><div class=comment>text"#.repeat(20_000), 1),
            ("elements in elements", format!("<table><tr class=comtr><td>{}", "<div class=comment>text".repeat(4_000)), 1),
            ("texts in texts", format!("<table><tr class=comtr><td>{}", "<div class=commtext>text".repeat(4_000)), 1),
            ("a long name that is answered often", format!("<table>{}{deep}{after_it}", replies(8)), 3_009),
        ] {
            let (started, html) = (std::time::Instant::now(), item_page(&inside));
            let thread = parse(&html, ADDRESS, ALL_ROOM).unwrap();
            assert_eq!((thread.comments.len(), thread.cut), (comments, false), "{name}");
            let page = article(thread, None, None);
            assert!(page.content_html.len() < 2 * html.len(), "{name}: {} from {}", page.content_html.len(), html.len());
            // Some seconds in a build without optimisation at most. Without the rules these take minutes, or all the memory.
            assert!(started.elapsed() < Duration::from_secs(30), "{name}: {:?}", started.elapsed());
        }
        // The long address of a page does not come out with each link.
        let html = item_page(&format!("<table><tr class=comtr><td><div class=commtext>{}", "<a href=\"\">x</a>".repeat(5_000)));
        let thread = parse(&html, &format!("{ADDRESS}&x={long}"), ALL_ROOM).unwrap();
        assert!(thread.comments[0].text.len() < 6 * html.len());
    }

    #[test]
    fn a_discussion_has_a_limit() {
        let row = |n: usize, text: &str| format!(r#"<tr class="comtr" id="{n}"><td><div class="commtext">{text}</div></td></tr>"#);
        let html = item_page(&format!("<table>{}", (0..MOST_COMMENTS + 5).map(|n| row(n, "x")).collect::<String>()));
        let thread = parse(&html, ADDRESS, ALL_ROOM).unwrap();
        assert_eq!((thread.comments.len(), thread.cut), (MOST_COMMENTS, true));
        assert_eq!(Room::after(&thread.comments).comments, 0);
        let html = item_page(&format!("<table>{}", (0..7).map(|n| row(n, &"x".repeat(1024 * 1024))).collect::<String>()));
        let thread = parse(&html, ADDRESS, ALL_ROOM).unwrap();
        assert_eq!((thread.comments.len(), thread.cut), (4, true));
        // What the first pages have counts for the next one.
        assert_eq!(parse(&html, ADDRESS, Room::after(&thread.comments)).unwrap().comments.len(), 0);
        assert_eq!(parse(&html, ADDRESS, Room { comments: 2, text: MOST_TEXT }).unwrap().comments.len(), 2);
    }

    /// The site under its own name, with these pages.
    async fn site(answer: impl Fn(&str) -> String + Send + Sync + 'static) -> (Fetcher, String) {
        let port = crate::net::tests::site(answer).await;
        (crate::net::tests::with_public_name(HOST, port), format!("http://{HOST}:{port}/item?id=201"))
    }

    fn page_of(n: usize, more: bool) -> String {
        let body = ASK
            .replace("id=\"202\"", &format!("id=\"{}\"", 300 + n))
            .replace("Paper.", &format!("Comment of page {n}."))
            .replace("p=2", &format!("p={}", n + 1));
        crate::net::tests::page("text/html", &if more { body } else { body.replace("morelink", "x") })
    }

    fn number(path: &str) -> usize {
        path.split_once("&p=").map_or(1, |(_, n)| n.parse().unwrap())
    }

    async fn read_all(http: &Fetcher, address: &str) -> Parsed {
        let Body::Html(html) = fetch::fetch(http, address).await.unwrap().body else { panic!() };
        read(Some(http), address, Arc::new(html)).await.unwrap()
    }

    #[tokio::test]
    async fn further_pages() {
        let comments = |page: &Parsed| page.content_html.matches("Comment of page").count();
        let goes_on = |page: &Parsed| page.content_html.contains("goes on at Hacker News");
        let (http, address) = site(|path| page_of(number(path), number(path) < 3)).await;
        let page = read_all(&http, &address).await;
        assert_eq!((comments(&page), goes_on(&page)), (3, false));
        assert!(page.content_html.contains("<h2>3 comments</h2>"));
        // The page of a client, when the site did not answer: nothing is fetched.
        let Body::Html(html) = fetch::fetch(&http, &address).await.unwrap().body else { panic!() };
        let page = read(None, &address, Arc::new(html)).await.unwrap();
        assert_eq!((comments(&page), goes_on(&page)), (1, true));
        // Never more than ten.
        let (http, address) = site(|path| page_of(number(path), true)).await;
        let page = read_all(&http, &address).await;
        assert_eq!((comments(&page), goes_on(&page)), (10, true));
        assert!(page.content_html.contains("id=201&amp;p=11"));
        // The site stops answering, or sends another page: three attempts.
        let ends = [
            "HTTP/1.1 503 Slow down\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
            crate::net::tests::page("text/html", "Sorry."),
            crate::net::tests::page("text/html", "%PDF-1.7"),
        ];
        for (end, fails) in ends.iter().flat_map(|end| [(end.clone(), 2), (end.clone(), 9)]) {
            let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = asked.clone();
            let (http, address) = site(move |path| match number(path) {
                3 if count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < fails => end.clone(),
                n => page_of(n, n < 4),
            })
            .await;
            let page = read_all(&http, &address).await;
            assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 3);
            assert_eq!((comments(&page), goes_on(&page)), if fails == 2 { (4, false) } else { (2, true) });
            assert_eq!(page.content_html.contains("id=201&amp;p=3"), fails > 2);
        }
        // The same page again and again.
        let (http, address) = site(|_| page_of(1, true)).await;
        assert_eq!(comments(&read_all(&http, &address).await), 1);
    }

    /// A page that never ends holds the job up for the time of all pages, and not for longer.
    #[tokio::test]
    async fn a_further_page_that_hangs() {
        let port = crate::net::tests::slow_site(|path| match number(path) {
            1 => (page_of(1, true).into_bytes(), vec![], Duration::ZERO),
            _ => (b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<p>".to_vec(), b" ".to_vec(), Duration::from_millis(100)),
        })
        .await;
        let http = crate::net::tests::with_public_name(HOST, port);
        let started = Instant::now();
        let page = read_all(&http, &format!("http://{HOST}:{port}/item?id=201")).await;
        assert!(page.content_html.contains("Comment of page 1.") && page.content_html.contains("id=201&amp;p=2"));
        assert!(started.elapsed() >= MAX_TIME && started.elapsed() < MAX_TIME + Duration::from_secs(3), "{:?}", started.elapsed());
    }

    /// The browser of a user can be on a later page.
    #[tokio::test]
    async fn a_later_page_from_a_client() {
        let address = "https://news.ycombinator.com/item?id=201&p=2";
        let page = read(None, address, Arc::new(ASK.replace("p=2", "p=3"))).await.unwrap();
        assert!(page.content_html.starts_with("<p><em><a href=\"https://news.ycombinator.com/item?id=201\" rel=\"noopener noreferrer\">Earlier comments are at Hacker News.</a></em></p><p>12 points"), "{}", page.content_html);
        assert!(page.content_html.contains("id=201&amp;p=3\""));
        // Cut on this page: the rest of it is there.
        let rows = r#"<tr class="comtr"><td><div class="commtext">x</div></td></tr>"#.repeat(MOST_COMMENTS + 1);
        let page = read(None, address, Arc::new(item_page(&format!("<table>{rows}")))).await.unwrap();
        assert!(page
            .content_html
            .ends_with("id=201&amp;p=2\" rel=\"noopener noreferrer\">The discussion goes on at Hacker News.</a></em></p>"));
        assert!(!read(None, "https://news.ycombinator.com/item?id=201", Arc::new(ASK.into()))
            .await
            .unwrap()
            .content_html
            .contains("Earlier"));
    }
}
